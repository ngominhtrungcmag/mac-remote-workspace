use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, BufWriter, Read, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::{Environment, Protocol, store};
pub(crate) use store::{ConflictPolicy, ImportResult};

const FORMAT: &str = "mac-remote-workspace-rust-inventory";
const VERSION: u32 = 1;
const MAX_BYTES: u64 = 32 * 1024 * 1024;
const INVALID: &str = "Choose a valid Remote Workspace inventory JSON file.";
const OVERSIZED: &str = "The inventory JSON exceeds the 32 MiB limit.";
const READ_ERROR: &str = "Couldn’t read the selected inventory file.";
const WRITE_ERROR: &str = "Couldn’t save the inventory JSON. Check the destination and retry.";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    format: String,
    schema_version: u32,
    hosts: Vec<MetadataHost>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MetadataHost {
    id: String,
    name: String,
    address: String,
    port: u16,
    protocol: String,
    environment: String,
    tags: String,
    favorite: bool,
}

#[derive(Clone)]
pub(crate) struct Preview {
    rows: Vec<store::ImportRow>,
    summary: Summary,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Summary {
    pub total: usize,
    pub new: usize,
    pub duplicates: usize,
}

impl Preview {
    pub(crate) fn summary(&self) -> Summary {
        self.summary
    }
}

pub(crate) fn preview(source: &Path) -> Result<Preview, &'static str> {
    preview_at(&inventory_path()?, source)
}

pub(crate) fn apply(
    preview: Preview,
    policy: ConflictPolicy,
) -> Result<(Vec<store::Host>, ImportResult), &'static str> {
    store::import(&inventory_path()?, preview.rows, policy)
}

pub(crate) fn export(destination: &Path) -> Result<usize, &'static str> {
    export_at(&inventory_path()?, destination)
}

fn inventory_path() -> Result<PathBuf, &'static str> {
    store::path().ok_or("The OS did not provide a local inventory directory.")
}

fn preview_at(database: &Path, source: &Path) -> Result<Preview, &'static str> {
    if !fs::symlink_metadata(source)
        .map_err(|_| READ_ERROR)?
        .is_file()
    {
        return Err(READ_ERROR);
    }
    let file = File::open(source).map_err(|_| READ_ERROR)?;
    let attributes = file.metadata().map_err(|_| READ_ERROR)?;
    if !attributes.is_file() {
        return Err(READ_ERROR);
    }
    if attributes.len() > MAX_BYTES {
        return Err(OVERSIZED);
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| READ_ERROR)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(OVERSIZED);
    }
    let document: Document = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    if document.format != FORMAT || document.schema_version != VERSION {
        return Err("This inventory format or schema version isn’t supported.");
    }
    if document.hosts.len() > store::MAX_HOSTS as usize {
        return Err("The import exceeds the supported host limit.");
    }
    let existing = store::read_snapshot(database)?;
    let existing_by_id: HashMap<_, _> = existing
        .iter()
        .map(|host| (host.id.as_str(), host))
        .collect();
    let mut unique = HashSet::with_capacity(document.hosts.len());
    let mut rows = Vec::with_capacity(document.hosts.len());
    let mut duplicates = 0;
    for incoming in &document.hosts {
        if !valid_id(&incoming.id) || !unique.insert(incoming.id.as_str()) {
            return Err("The file has an invalid or repeated profile identifier.");
        }
        let mut profile = store::Profile {
            name: incoming.name.clone(),
            address: incoming.address.clone(),
            port: incoming.port,
            protocol: Protocol::parse(&incoming.protocol).ok_or(INVALID)?,
            environment: Environment::parse(&incoming.environment).ok_or(INVALID)?,
            tags: incoming.tags.clone(),
        };
        profile.validate()?;
        let expected = existing_by_id
            .get(incoming.id.as_str())
            .map(|host| (*host).clone());
        duplicates += usize::from(expected.is_some());
        rows.push(store::ImportRow {
            options: None,
            id: incoming.id.clone(),
            profile,
            favorite: incoming.favorite,
            expected,
        });
    }
    let summary = Summary {
        total: rows.len(),
        new: rows.len() - duplicates,
        duplicates,
    };
    Ok(Preview { rows, summary })
}

fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()
            }
        })
}

fn export_at(database: &Path, destination: &Path) -> Result<usize, &'static str> {
    let records = store::read_snapshot(database)?;
    if records.iter().any(|host| !valid_id(&host.id)) {
        return Err("The current inventory has an invalid profile identifier.");
    }
    let count = records.len();
    let document = Document {
        format: FORMAT.into(),
        schema_version: VERSION,
        hosts: records
            .into_iter()
            .map(|host| MetadataHost {
                id: host.id,
                name: host.profile.name,
                address: host.profile.address,
                port: host.profile.port,
                protocol: host.profile.protocol.label().into(),
                environment: host.profile.environment.label().into(),
                tags: host.profile.tags,
                favorite: host.favorite,
            })
            .collect(),
    };
    let directory = match destination.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let mut temporary = tempfile::NamedTempFile::new_in(directory).map_err(|_| WRITE_ERROR)?;
    {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        serde_json::to_writer(&mut writer, &document).map_err(|_| WRITE_ERROR)?;
        writer.write_all(b"\n").map_err(|_| WRITE_ERROR)?;
        writer.flush().map_err(|_| WRITE_ERROR)?;
    }
    temporary.as_file().sync_all().map_err(|_| WRITE_ERROR)?;
    temporary.persist_noclobber(destination).map_err(|error| {
        if error.error.kind() == io::ErrorKind::AlreadyExists {
            "A file already exists at the export destination. Choose a new file name."
        } else {
            WRITE_ERROR
        }
    })?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn database(root: &Path, name: &str) -> PathBuf {
        root.join(name).join("inventory.sqlite3")
    }

    fn sample(name: &str, address: &str) -> store::Profile {
        store::Profile {
            name: name.into(),
            address: address.into(),
            port: 3389,
            protocol: Protocol::Rdp,
            environment: Environment::Staging,
            tags: "primary, hộp thử".into(),
        }
    }

    fn insert(database: &Path, name: &str, address: &str) -> store::Host {
        let (hosts, id) =
            store::write(database, store::Change::Insert(sample(name, address))).unwrap();
        hosts
            .into_iter()
            .find(|host| Some(&host.id) == id.as_ref())
            .unwrap()
    }

    #[test]
    fn local_host_note_is_not_in_inventory_export() {
        let root = tempfile::tempdir().unwrap();
        let source = database(root.path(), "source");
        let file = root.path().join("inventory.json");
        let host = insert(&source, "Fixture", "192.0.2.10");
        store::notes::save(&source, &host, "note-canary-never-export").unwrap();
        assert_eq!(export_at(&source, &file).unwrap(), 1);
        assert!(
            !fs::read_to_string(&file)
                .unwrap()
                .contains("note-canary-never-export")
        );
        let json: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert!(json["hosts"][0].get("note").is_none());
    }

    #[test]
    fn round_trip_preserves_allowlisted_fields_and_does_not_overwrite_export() {
        let root = tempfile::tempdir().unwrap();
        let source = database(root.path(), "source");
        let target = database(root.path(), "target");
        let file = root.path().join("inventory.json");
        let original = insert(&source, "Máy thử", "192.0.2.10");
        let (marked, _) = store::write(
            &source,
            store::Change::SetFavorite {
                id: original.id.clone(),
                revision: original.revision,
                favorite: true,
            },
        )
        .unwrap();
        assert_eq!(export_at(&source, &file).unwrap(), 1);
        let contents = fs::read(&file).unwrap();
        assert!(export_at(&source, &file).is_err());
        assert_eq!(fs::read(&file).unwrap(), contents);
        let json: serde_json::Value = serde_json::from_slice(&contents).unwrap();
        let fields: HashSet<_> = json["hosts"][0]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            fields,
            HashSet::from([
                "id",
                "name",
                "address",
                "port",
                "protocol",
                "environment",
                "tags",
                "favorite"
            ])
        );

        let review = preview_at(&target, &file).unwrap();
        assert_eq!(
            review.summary(),
            Summary {
                total: 1,
                new: 1,
                duplicates: 0
            }
        );
        assert!(!target.exists());
        let (hosts, result) = store::import(&target, review.rows, ConflictPolicy::Skip).unwrap();
        assert_eq!(
            result,
            ImportResult {
                added: 1,
                ..ImportResult::default()
            }
        );
        assert_eq!(hosts[0].id, marked[0].id);
        assert_eq!(hosts[0].profile, marked[0].profile);
        assert!(hosts[0].favorite);
        assert_eq!(hosts[0].revision, 1);
    }

    #[test]
    fn conflicts_are_skipped_updated_or_copied_and_stale_review_cannot_apply() {
        let root = tempfile::tempdir().unwrap();
        let target = database(root.path(), "inventory");
        let file = root.path().join("inventory.json");
        let original = insert(&target, "Máy ảo", "192.0.2.10");
        export_at(&target, &file).unwrap();
        let mut imported: Document = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        imported.hosts[0].name = "ệ".repeat(40);
        imported.hosts[0].favorite = true;
        fs::write(&file, serde_json::to_vec(&imported).unwrap()).unwrap();

        let review = preview_at(&target, &file).unwrap();
        assert_eq!(
            review.summary(),
            Summary {
                total: 1,
                new: 0,
                duplicates: 1
            }
        );
        let (unchanged, skipped) =
            store::import(&target, review.clone().rows, ConflictPolicy::Skip).unwrap();
        assert_eq!(skipped.skipped, 1);
        assert_eq!(unchanged, std::slice::from_ref(&original));
        let (copied, copy_result) =
            store::import(&target, review.clone().rows, ConflictPolicy::KeepBoth).unwrap();
        assert_eq!(copy_result.added, 1);
        let copy = copied.iter().find(|host| host.id != original.id).unwrap();
        assert!(copy.profile.name.ends_with(" (Imported)"));
        assert!(copy.profile.name.len() <= 120);
        let (updated, update_result) =
            store::import(&target, review.clone().rows, ConflictPolicy::Overwrite).unwrap();
        assert_eq!(update_result.updated, 1);
        let changed = updated.iter().find(|host| host.id == original.id).unwrap();
        assert_eq!(changed.revision, original.revision + 1);
        assert_eq!(changed.profile.name, imported.hosts[0].name);
        assert!(changed.favorite);
        assert!(store::import(&target, review.rows, ConflictPolicy::Overwrite).is_err());
        assert_eq!(store::load(&target).unwrap(), updated);
    }

    #[test]
    fn malformed_extra_fields_duplicates_and_oversized_files_are_rejected() {
        let root = tempfile::tempdir().unwrap();
        let target = database(root.path(), "inventory");
        let file = root.path().join("inventory.json");
        let original = insert(&target, "One", "192.0.2.10");
        export_at(&target, &file).unwrap();
        let mut json: serde_json::Value =
            serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        let second = json["hosts"][0].clone();
        json["hosts"].as_array_mut().unwrap().push(second);
        fs::write(&file, serde_json::to_vec(&json).unwrap()).unwrap();
        assert!(preview_at(&target, &file).is_err());
        json["hosts"].as_array_mut().unwrap().pop();
        json["hosts"][0]["credential"] = "canary".into();
        fs::write(&file, serde_json::to_vec(&json).unwrap()).unwrap();
        assert_eq!(preview_at(&target, &file).err(), Some(INVALID));
        fs::write(&file, b"{malformed").unwrap();
        assert_eq!(preview_at(&target, &file).err(), Some(INVALID));
        File::create(&file).unwrap().set_len(MAX_BYTES + 1).unwrap();
        assert_eq!(preview_at(&target, &file).err(), Some(OVERSIZED));
        assert_eq!(store::load(&target).unwrap(), [original]);
    }

    #[test]
    fn a_database_error_rolls_back_every_row() {
        let root = tempfile::tempdir().unwrap();
        let source = database(root.path(), "source");
        let target = database(root.path(), "target");
        let file = root.path().join("inventory.json");
        insert(&source, "First", "192.0.2.10");
        insert(&source, "Second", "192.0.2.11");
        export_at(&source, &file).unwrap();
        let review = preview_at(&target, &file).unwrap();
        store::load(&target).unwrap();
        let connection = rusqlite::Connection::open(&target).unwrap();
        connection
            .execute_batch(
                "CREATE TRIGGER reject_second BEFORE INSERT ON hosts
             WHEN NEW.name = 'Second' BEGIN SELECT RAISE(ABORT, 'test'); END;",
            )
            .unwrap();
        assert!(store::import(&target, review.rows, ConflictPolicy::Skip).is_err());
        assert!(store::load(&target).unwrap().is_empty());
    }
}
