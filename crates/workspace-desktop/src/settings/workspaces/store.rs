//! Transactional local sidecar. The main inventory remains the sole source of
//! host identity; this store contains only workspace IDs, view metadata and
//! explicit memberships, never host records or credentials.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use workspace_core::workspaces::{
    Catalog, Change, Membership, ProfileId, Snapshot, ViewFilter, Workspace, WorkspaceId,
};

const APP_ID: i64 = 0x4d525743;
const DB_SCHEMA: i64 = 1;
const DOCUMENT_SCHEMA: u32 = 1;
const MAX_BYTES: usize = 4 * 1024 * 1024;
const INVALID: &str = "The workspace catalog has an invalid or unsupported schema.";
const STORAGE: &str = "Could not access the local workspace catalog.";
const STALE: &str = "The workspace catalog changed. Reload it before continuing.";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    schema_version: u32,
    revision: u64,
    next_id: u32,
    selected: Option<u32>,
    workspaces: Vec<WorkspaceRow>,
    memberships: Vec<MemberRow>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkspaceRow {
    id: u32,
    name: String,
    archived: bool,
    query: String,
    favorites_only: bool,
    members_only: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MemberRow {
    profile_id: String,
    workspace_id: u32,
}

fn encode(catalog: &Catalog) -> Result<Vec<u8>, &'static str> {
    let snapshot = catalog.snapshot();
    let document = Document {
        schema_version: DOCUMENT_SCHEMA,
        revision: snapshot.revision,
        next_id: snapshot.next_id,
        selected: snapshot.selected.map(WorkspaceId::value),
        workspaces: snapshot
            .workspaces
            .into_iter()
            .map(|workspace| WorkspaceRow {
                id: workspace.id.value(),
                name: workspace.name,
                archived: workspace.archived,
                query: workspace.filter.query,
                favorites_only: workspace.filter.favorites_only,
                members_only: workspace.filter.members_only,
            })
            .collect(),
        memberships: snapshot
            .memberships
            .into_iter()
            .map(|member| MemberRow {
                profile_id: member.profile.as_str().to_owned(),
                workspace_id: member.workspace.value(),
            })
            .collect(),
    };
    let bytes = serde_json::to_vec(&document).map_err(|_| INVALID)?;
    if bytes.len() > MAX_BYTES {
        return Err(INVALID);
    }
    Ok(bytes)
}

fn decode(bytes: &[u8]) -> Result<Catalog, &'static str> {
    if bytes.len() > MAX_BYTES {
        return Err(INVALID);
    }
    // Serde structs also accept positional arrays. Demand named fields;
    // re-parse against the strict schema to reject duplicates and unknowns.
    let shape: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    if !shape.is_object()
        || ["workspaces", "memberships"].iter().any(|field| {
            !shape
                .get(field)
                .and_then(serde_json::Value::as_array)
                .is_some_and(|rows| rows.iter().all(serde_json::Value::is_object))
        })
    {
        return Err(INVALID);
    }
    let document: Document = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    if document.schema_version != DOCUMENT_SCHEMA {
        return Err(INVALID);
    }
    let workspaces = document
        .workspaces
        .into_iter()
        .map(|row| {
            Ok(Workspace {
                id: WorkspaceId::from_value(row.id)?,
                name: row.name,
                archived: row.archived,
                filter: ViewFilter {
                    query: row.query,
                    favorites_only: row.favorites_only,
                    members_only: row.members_only,
                },
            })
        })
        .collect::<Result<Vec<_>, &'static str>>()?;
    let memberships = document
        .memberships
        .into_iter()
        .map(|row| {
            Ok(Membership {
                profile: ProfileId::parse(&row.profile_id)?,
                workspace: WorkspaceId::from_value(row.workspace_id)?,
            })
        })
        .collect::<Result<Vec<_>, &'static str>>()?;
    Catalog::restore(Snapshot {
        revision: document.revision,
        next_id: document.next_id,
        selected: document.selected.map(WorkspaceId::from_value).transpose()?,
        workspaces,
        memberships,
    })
}

/// Reject an assignment reviewed against another revision of the same ID.
pub(super) fn verify_inventory_review(
    change: &Change,
    reviewed: &BTreeMap<ProfileId, i64>,
    current: &BTreeMap<ProfileId, i64>,
) -> Result<BTreeSet<ProfileId>, &'static str> {
    let profiles = match change {
        Change::MoveProfiles { profiles, .. } | Change::RemoveMissing(profiles) => profiles,
        _ => return Ok(BTreeSet::new()),
    };
    if profiles
        .iter()
        .any(|row| reviewed.get(&row.profile) != current.get(&row.profile))
    {
        return Err(
            "A selected saved profile changed. Reload Hosts and review the workspace move again.",
        );
    }
    Ok(current.keys().cloned().collect())
}

fn path() -> Result<PathBuf, &'static str> {
    dirs::data_local_dir()
        .map(|base| {
            base.join("Mac Remote Workspace Rust")
                .join("workspaces.sqlite3")
        })
        .ok_or(STORAGE)
}

pub(super) fn load() -> Result<Catalog, &'static str> {
    load_at(&path()?)
}

pub(super) fn apply(
    expected: u64,
    change: Change,
    inventory: &BTreeSet<ProfileId>,
) -> Result<Catalog, &'static str> {
    apply_at(&path()?, expected, change, inventory)
}

pub(super) fn export(destination: &Path, catalog: &Catalog) -> Result<(), &'static str> {
    let bytes = encode(catalog)?;
    let parent = destination.parent().ok_or(STORAGE)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|_| STORAGE)?;
    temp.write_all(&bytes).map_err(|_| STORAGE)?;
    temp.as_file().sync_all().map_err(|_| STORAGE)?;
    temp.persist_noclobber(destination)
        .map_err(|_| "Could not export workspace metadata. Choose a new, unused filename.")?;
    Ok(())
}

fn validate_path(path: &Path, is_directory: bool) -> Result<(), &'static str> {
    let metadata = fs::symlink_metadata(path).map_err(|_| STORAGE)?;
    if (is_directory && !metadata.is_dir()) || (!is_directory && !metadata.is_file()) {
        return Err(STORAGE);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.mode() & 0o077 != 0 || (!is_directory && metadata.nlink() != 1) {
            return Err(STORAGE);
        }
    }
    Ok(())
}

fn prepare_path(path: &Path) -> Result<(), &'static str> {
    let parent = path.parent().ok_or(STORAGE)?;
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    let mut file = fs::OpenOptions::new();
    file.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        builder.mode(0o700);
        file.mode(0o600);
    }
    builder.create(parent).map_err(|_| STORAGE)?;
    validate_path(parent, true)?;
    if let Err(error) = file.open(path)
        && error.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(STORAGE);
    }
    validate_path(path, false)
}

fn open(path: &Path, flags: OpenFlags) -> Result<Connection, &'static str> {
    let directory = path.parent().ok_or(STORAGE)?;
    validate_path(directory, true)?;
    validate_path(path, false)?;
    let canonical = directory
        .canonicalize()
        .map_err(|_| STORAGE)?
        .join(path.file_name().ok_or(STORAGE)?);
    let connection = Connection::open_with_flags(
        canonical,
        flags | OpenFlags::SQLITE_OPEN_NOFOLLOW | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|_| STORAGE)?;
    connection
        .busy_timeout(Duration::from_secs(2))
        .map_err(|_| STORAGE)?;
    connection
        .pragma_update(None, "foreign_keys", true)
        .map_err(|_| STORAGE)?;
    Ok(connection)
}

fn versions(connection: &Connection) -> Result<(i64, i64), &'static str> {
    Ok((
        connection
            .pragma_query_value(None, "application_id", |row| row.get(0))
            .map_err(|_| STORAGE)?,
        connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(|_| STORAGE)?,
    ))
}

fn read(connection: &Connection) -> Result<Catalog, &'static str> {
    let (revision, bytes): (i64, Vec<u8>) = connection
        .query_row(
            "SELECT revision, payload FROM catalog WHERE id = 1 AND length(payload) <= ?1",
            [MAX_BYTES as i64],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|_| INVALID)?;
    let catalog = decode(&bytes)?;
    if u64::try_from(revision).ok() != Some(catalog.revision()) {
        return Err(INVALID);
    }
    Ok(catalog)
}

fn load_at(path: &Path) -> Result<Catalog, &'static str> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Catalog::default()),
        Ok(_) => {}
        _ => return Err(STORAGE),
    }
    let connection = open(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    match versions(&connection)? {
        (APP_ID, DB_SCHEMA) => read(&connection),
        (0, 0)
            if connection
                .query_row("SELECT count(*) FROM sqlite_schema", [], |row| {
                    row.get::<_, i64>(0)
                })
                .map_err(|_| STORAGE)?
                == 0 =>
        {
            Ok(Catalog::default())
        }
        _ => Err(INVALID),
    }
}

fn apply_at(
    path: &Path,
    expected: u64,
    change: Change,
    inventory: &BTreeSet<ProfileId>,
) -> Result<Catalog, &'static str> {
    prepare_path(path)?;
    let mut connection = open(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| STORAGE)?;
    match versions(&tx)? {
        (APP_ID, DB_SCHEMA) => {}
        (0, 0)
            if tx
                .query_row("SELECT count(*) FROM sqlite_schema", [], |row| {
                    row.get::<_, i64>(0)
                })
                .map_err(|_| STORAGE)?
                == 0 =>
        {
            // First launch of grouping metadata is independent of the legacy
            // inventory: no default assignment by tag, address, or folder.
            tx.execute_batch(
                "CREATE TABLE catalog (
                id INTEGER PRIMARY KEY CHECK(id=1),
                revision INTEGER NOT NULL CHECK(revision>=0),
                payload BLOB NOT NULL CHECK(length(payload)<=4194304)
            ) STRICT;",
            )
            .map_err(|_| STORAGE)?;
            tx.execute(
                "INSERT INTO catalog (id, revision, payload) VALUES (1, 0, ?1)",
                [encode(&Catalog::default())?],
            )
            .map_err(|_| STORAGE)?;
            tx.pragma_update(None, "application_id", APP_ID)
                .map_err(|_| STORAGE)?;
            tx.pragma_update(None, "user_version", DB_SCHEMA)
                .map_err(|_| STORAGE)?;
        }
        _ => return Err(INVALID),
    }
    let mut catalog = read(&tx)?;
    if catalog.revision() != expected {
        return Err(STALE);
    }
    catalog.apply(change, inventory)?;
    let revision = i64::try_from(catalog.revision()).map_err(|_| INVALID)?;
    tx.execute(
        "UPDATE catalog SET revision=?1, payload=?2 WHERE id=1",
        params![revision, encode(&catalog)?],
    )
    .map_err(|_| STORAGE)?;
    tx.commit().map_err(|_| STORAGE)?;
    Ok(catalog)
}

#[cfg(test)]
mod tests {
    use super::*;
    use workspace_core::workspaces::{Direction, ProfileMove};

    fn profile() -> ProfileId {
        ProfileId::parse("11111111-1111-4111-8111-111111111111").unwrap()
    }

    #[test]
    fn stale_profile_revision_and_removed_or_reappearing_identity_fail_closed() {
        let id = profile();
        let other = ProfileId::parse("22222222-2222-4222-8222-222222222222").unwrap();
        let reviewed = BTreeMap::from([(id.clone(), 2), (other.clone(), 1)]);
        let move_one = Change::MoveProfiles {
            profiles: vec![ProfileMove {
                profile: id.clone(),
                expected: None,
            }],
            destination: Some(WorkspaceId::from_value(1).unwrap()),
        };
        assert!(
            verify_inventory_review(
                &move_one,
                &reviewed,
                &BTreeMap::from([(id.clone(), 2), (other, 9)])
            )
            .is_ok()
        );
        assert!(
            verify_inventory_review(&move_one, &reviewed, &BTreeMap::from([(id.clone(), 3)]))
                .is_err()
        );
        assert!(verify_inventory_review(&move_one, &reviewed, &BTreeMap::new()).is_err());
        let remove_missing = Change::RemoveMissing(vec![ProfileMove {
            profile: id.clone(),
            expected: Some(WorkspaceId::from_value(1).unwrap()),
        }]);
        assert!(
            verify_inventory_review(
                &remove_missing,
                &BTreeMap::new(),
                &BTreeMap::from([(id, 3)])
            )
            .is_err()
        );
    }

    #[test]
    fn migration_from_ungrouped_inventory_and_revisioned_operations_round_trip() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("private/workspaces.sqlite3");
        let inventory = BTreeSet::from([profile()]);
        assert_eq!(load_at(&path).unwrap(), Catalog::default());
        let mut catalog =
            apply_at(&path, 0, Change::Create("Customer A".into()), &inventory).unwrap();
        let id = catalog.workspaces()[0].id;
        assert!(catalog.membership(&profile()).is_none());
        let mut update = |change| {
            catalog = apply_at(&path, catalog.revision(), change, &inventory).unwrap();
        };
        update(Change::Create("Customer B".into()));
        update(Change::Rename(id, "Project Alpha".into()));
        update(Change::Reorder(id, Direction::Later));
        update(Change::MoveProfiles {
            profiles: vec![ProfileMove {
                profile: profile(),
                expected: None,
            }],
            destination: Some(id),
        });
        update(Change::Select(Some(id)));
        update(Change::SetFilter(
            id,
            ViewFilter {
                query: "build".into(),
                favorites_only: true,
                members_only: true,
            },
        ));
        assert_eq!(load_at(&path).unwrap(), catalog);
        assert_eq!(catalog.membership(&profile()), Some(id));
        assert_eq!(catalog.selected(), Some(id));
        assert_eq!(catalog.workspaces()[1].id, id);
        let connection = open(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_eq!(versions(&connection).unwrap(), (APP_ID, DB_SCHEMA));
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn rejected_first_operation_leaves_uninitialized_catalog_recoverable() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("private/workspaces.sqlite3");
        let inventory = BTreeSet::new();
        assert!(apply_at(&path, 0, Change::Create("".into()), &inventory).is_err());
        assert_eq!(load_at(&path).unwrap(), Catalog::default());
        assert!(apply_at(&path, 0, Change::Create("Valid".into()), &inventory).is_ok());
    }

    #[test]
    fn refuses_an_unrelated_sqlite_database() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("private/workspaces.sqlite3");
        prepare_path(&path).unwrap();
        let connection = open(&path, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE other (value TEXT); INSERT INTO other VALUES ('sentinel');",
            )
            .unwrap();
        drop(connection);
        assert!(load_at(&path).is_err());
        assert!(apply_at(&path, 0, Change::Create("Unsafe".into()), &BTreeSet::new()).is_err());
        let connection = open(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_eq!(versions(&connection).unwrap(), (0, 0));
        let value: String = connection
            .query_row("SELECT value FROM other", [], |row| row.get(0))
            .unwrap();
        assert_eq!(value, "sentinel");
    }

    #[test]
    fn stale_and_invalid_writes_leave_original_catalog_unchanged() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("private/workspaces.sqlite3");
        let inventory = BTreeSet::new();
        let first = apply_at(&path, 0, Change::Create("First".into()), &inventory).unwrap();
        assert_eq!(
            apply_at(&path, 0, Change::Create("Stale".into()), &inventory),
            Err(STALE)
        );
        assert!(
            apply_at(
                &path,
                first.revision(),
                Change::MoveProfiles {
                    profiles: vec![ProfileMove {
                        profile: profile(),
                        expected: None
                    }],
                    destination: Some(first.workspaces()[0].id),
                },
                &inventory
            )
            .is_err()
        );
        assert_eq!(load_at(&path).unwrap(), first);
    }

    #[test]
    fn future_schema_and_unrelated_database_are_not_overwritten() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("private/workspaces.sqlite3");
        let first = apply_at(&path, 0, Change::Create("First".into()), &BTreeSet::new()).unwrap();
        let connection = open(&path, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
        connection.pragma_update(None, "user_version", 99).unwrap();
        drop(connection);
        assert!(load_at(&path).is_err());
        assert!(
            apply_at(
                &path,
                first.revision(),
                Change::Create("Second".into()),
                &BTreeSet::new()
            )
            .is_err()
        );
        let connection = open(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_eq!(versions(&connection).unwrap(), (APP_ID, 99));
        assert_eq!(read(&connection).unwrap(), first);
    }

    #[test]
    fn export_is_secret_free_nonclobbering_and_round_trips() {
        let root = tempfile::tempdir().unwrap();
        let destination = root.path().join("catalog.json");
        let mut catalog = Catalog::default();
        catalog
            .apply(Change::Create("Customer".into()), &BTreeSet::new())
            .unwrap();
        let id = catalog.workspaces()[0].id;
        catalog
            .apply(
                Change::MoveProfiles {
                    profiles: vec![ProfileMove {
                        profile: profile(),
                        expected: None,
                    }],
                    destination: Some(id),
                },
                &BTreeSet::from([profile()]),
            )
            .unwrap();
        export(&destination, &catalog).unwrap();
        assert_eq!(decode(&fs::read(&destination).unwrap()).unwrap(), catalog);
        let mut doc: serde_json::Value =
            serde_json::from_slice(&fs::read(&destination).unwrap()).unwrap();
        assert!(doc["memberships"][0].as_object().unwrap().len() == 2);
        assert_eq!(doc["memberships"][0]["profile_id"], profile().as_str());
        for field in [
            "password",
            "credential_ref",
            "trusted_key",
            "endpoint",
            "command",
            "terminal_output",
        ] {
            doc["memberships"][0][field] = serde_json::json!("synthetic-canary");
            assert!(decode(&serde_json::to_vec(&doc).unwrap()).is_err());
            doc["memberships"][0].as_object_mut().unwrap().remove(field);
        }
        assert!(export(&destination, &Catalog::default()).is_err());
        assert_eq!(decode(&fs::read(&destination).unwrap()).unwrap(), catalog);
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlinked_catalog_path_and_leaves_target_intact() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("private/workspaces.sqlite3");
        let target = root.path().join("target.sqlite3");
        let original =
            apply_at(&path, 0, Change::Create("First".into()), &BTreeSet::new()).unwrap();
        fs::rename(&path, &target).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        let bytes = fs::read(&target).unwrap();
        assert!(load_at(&path).is_err());
        assert!(
            apply_at(
                &path,
                original.revision(),
                Change::Create("Second".into()),
                &BTreeSet::new()
            )
            .is_err()
        );
        assert_eq!(fs::read(&target).unwrap(), bytes);
    }
}
