//! Rust-only host inventory. No credentials or connection state cross this boundary.
use std::{
    collections::HashMap,
    fs, io,
    net::IpAddr,
    path::{Path, PathBuf},
    time::Duration,
};

use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use workspace_core::ssh_keepalive::Keepalive;

use super::{Environment, Protocol};

#[path = "store/notes.rs"]
pub(super) mod notes;

const APP_ID: i64 = 0x4d525749;
const SCHEMA_VERSION: i64 = 5;
pub(super) const MAX_HOSTS: i64 = 20_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Profile {
    pub name: String,
    pub address: String,
    pub port: u16,
    pub protocol: Protocol,
    pub environment: Environment,
    pub tags: String,
}

impl Profile {
    pub fn validate(&mut self) -> Result<(), &'static str> {
        self.name = self.name.trim().into();
        if self.name.is_empty() || !valid_metadata(&self.name, 120) {
            return Err("Enter a host name of 1 to 120 bytes without control characters.");
        }
        let address = self.address.trim();
        self.address = if let Ok(ip) = address.parse::<IpAddr>() {
            ip.to_string()
        } else if address.len() <= 253
            && address.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            })
        {
            address.to_ascii_lowercase()
        } else {
            return Err("Enter a hostname or IP address without a URL, username, or port.");
        };
        if self.port == 0 {
            return Err("Enter a port from 1 to 65535.");
        }
        if !valid_metadata(&self.tags, 240) {
            return Err("Tags can use up to 240 bytes without control characters.");
        }
        self.tags = self
            .tags
            .split(',')
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        if self.tags.len() > 240 {
            return Err("Tags can use up to 240 bytes.");
        }
        Ok(())
    }
}

fn valid_metadata(text: &str, limit: usize) -> bool {
    text.len() <= limit && !text.chars().any(char::is_control)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Host {
    pub id: String,
    pub revision: i64,
    pub favorite: bool,
    pub profile: Profile,
    pub options: ConnectionOptions,
}

pub(super) enum Change {
    Insert(Profile),
    Update {
        id: String,
        revision: i64,
        profile: Profile,
    },
    SetFavorite {
        id: String,
        revision: i64,
        favorite: bool,
    },
    Delete {
        id: String,
        revision: i64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConflictPolicy {
    Skip,
    Overwrite,
    KeepBoth,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ImportResult {
    pub added: usize,
    pub updated: usize,
    pub skipped: usize,
}

#[derive(Clone)]
pub(super) struct ImportRow {
    pub(super) id: String,
    pub(super) profile: Profile,
    pub(super) favorite: bool,
    pub(super) expected: Option<Host>,
    pub(super) options: Option<ConnectionOptions>,
}

type Failure = &'static str;

const OPEN_ERROR: Failure =
    "Couldn’t open the Rust host inventory. Check local storage permissions and retry.";
const READ_ERROR: Failure = "Couldn’t read the Rust host inventory.";
const WRITE_ERROR: Failure =
    "Couldn’t save the change to the Rust host inventory. Retry when storage is available.";
const STALE: Failure =
    "This host changed in another window. Cancel the edit and reload the inventory.";
const UNSUPPORTED: Failure = "The inventory belongs to a different application or schema version.";

pub(super) fn path() -> Option<PathBuf> {
    dirs::data_local_dir().map(|base| {
        base.join("Mac Remote Workspace Rust")
            .join("inventory.sqlite3")
    })
}

fn prepare_path(path: &Path) -> io::Result<()> {
    let directory = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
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
    builder.create(directory)?;
    let dir = fs::symlink_metadata(directory)?;
    validate_path_item(&dir, true)?;
    if let Err(error) = file.open(path)
        && error.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(error);
    }
    validate_path_item(&fs::symlink_metadata(path)?, false)
}

fn validate_path_item(metadata: &fs::Metadata, directory: bool) -> io::Result<()> {
    if (directory && !metadata.is_dir()) || (!directory && !metadata.is_file()) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.mode() & 0o077 != 0 || (!directory && metadata.nlink() != 1) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    Ok(())
}

fn connect(path: &Path, access: OpenFlags) -> Result<Connection, Failure> {
    let directory = path.parent().ok_or(OPEN_ERROR)?;
    // macOS exposes the temp directory through /var, an OS-owned symlink.
    let canonical = directory.canonicalize().map_err(|_| OPEN_ERROR)?;
    let filename = path.file_name().ok_or(OPEN_ERROR)?;
    let connection = Connection::open_with_flags(
        canonical.join(filename),
        access | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|_| OPEN_ERROR)?;
    connection
        .busy_timeout(Duration::from_secs(2))
        .map_err(|_| OPEN_ERROR)?;
    connection
        .pragma_update(None, "foreign_keys", true)
        .map_err(|_| OPEN_ERROR)?;
    Ok(connection)
}

fn open(path: &Path) -> Result<Connection, Failure> {
    prepare_path(path).map_err(|_| OPEN_ERROR)?;
    let mut connection = connect(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| OPEN_ERROR)?;
    let app_id: i64 = tx
        .pragma_query_value(None, "application_id", |row| row.get(0))
        .map_err(|_| OPEN_ERROR)?;
    let version: i64 = tx
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|_| OPEN_ERROR)?;
    match (app_id, version) {
        (APP_ID, 1..=SCHEMA_VERSION) => {}
        (0, 0)
            if tx
                .query_row("SELECT count(*) FROM sqlite_schema", [], |row| {
                    row.get::<_, i64>(0)
                })
                .map_err(|_| OPEN_ERROR)?
                == 0 =>
        {
            tx.execute_batch(
                "CREATE TABLE hosts (
                    id TEXT PRIMARY KEY NOT NULL DEFAULT (
                        lower(hex(randomblob(4))) || '-' || lower(hex(randomblob(2))) || '-4' ||
                        substr(lower(hex(randomblob(2))), 2) || '-' ||
                        substr('89ab', 1 + (random() & 3), 1) || substr(lower(hex(randomblob(2))), 2) ||
                        '-' || lower(hex(randomblob(6)))
                    ) CHECK(length(id) = 36),
                    revision INTEGER NOT NULL DEFAULT 1 CHECK(revision > 0),
                    name TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 120),
                    address TEXT NOT NULL CHECK(length(address) BETWEEN 1 AND 253),
                    port INTEGER NOT NULL CHECK(port BETWEEN 1 AND 65535),
                    protocol TEXT NOT NULL CHECK(protocol IN ('SSH', 'RDP')),
                    environment TEXT NOT NULL CHECK(environment IN ('Development', 'Staging', 'Production')),
                    tags TEXT NOT NULL CHECK(length(tags) <= 240)
                ) STRICT;",
            ).map_err(|_| OPEN_ERROR)?;
            tx.pragma_update(None, "application_id", APP_ID)
                .map_err(|_| OPEN_ERROR)?;
        }
        _ => return Err(UNSUPPORTED),
    }
    if version < 2 {
        tx.execute_batch(
            "ALTER TABLE hosts ADD COLUMN favorite INTEGER NOT NULL DEFAULT 0 CHECK(favorite IN (0, 1));",
        )
        .map_err(|_| OPEN_ERROR)?;
    }
    if version < 3 {
        tx.execute_batch(
            "ALTER TABLE hosts ADD COLUMN identity_path TEXT;
             ALTER TABLE hosts ADD COLUMN proxy_jump TEXT;",
        )
        .map_err(|_| OPEN_ERROR)?;
    }
    if version < 4 {
        tx.execute_batch(
            "ALTER TABLE hosts ADD COLUMN ssh_keepalive_seconds INTEGER NOT NULL DEFAULT 15
             CHECK(ssh_keepalive_seconds IN (0, 15, 60));",
        )
        .map_err(|_| OPEN_ERROR)?;
    }
    if version < 5 {
        notes::migrate(&tx)?;
    }
    if version < SCHEMA_VERSION {
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)
            .map_err(|_| OPEN_ERROR)?;
    }
    tx.commit().map_err(|_| OPEN_ERROR)?;
    Ok(connection)
}

fn read(connection: &Connection) -> Result<Vec<Host>, Failure> {
    let mut stmt = connection
        .prepare("SELECT id, revision, name, address, port, protocol, environment, tags, favorite, identity_path, proxy_jump, ssh_keepalive_seconds FROM hosts ORDER BY name COLLATE NOCASE, id LIMIT ?1")
        .map_err(|_| READ_ERROR)?;
    let rows = stmt
        .query_map([MAX_HOSTS + 1], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get(7)?,
                row.get::<_, i64>(8)?,
                row.get::<_, Option<String>>(9)?.map(PathBuf::from),
                row.get(10)?,
                row.get::<_, u16>(11)?,
            ))
        })
        .map_err(|_| READ_ERROR)?;
    let mut records = Vec::new();
    for row in rows {
        let (
            id,
            revision,
            name,
            address,
            port,
            protocol,
            environment,
            tags,
            favorite,
            identity_path,
            proxy_jump,
            keepalive_seconds,
        ) = row.map_err(|_| READ_ERROR)?;
        let favorite = match favorite {
            0 => false,
            1 => true,
            _ => return Err(READ_ERROR),
        };
        let profile = Profile {
            name,
            address,
            port,
            tags,
            protocol: Protocol::parse(&protocol).ok_or(READ_ERROR)?,
            environment: Environment::parse(&environment).ok_or(READ_ERROR)?,
        };
        profile.clone().validate().map_err(|_| READ_ERROR)?;
        records.push(Host {
            id,
            revision,
            favorite,
            profile,
            options: ConnectionOptions {
                identity_path,
                proxy_jump,
                keepalive: Keepalive::from_interval_seconds(keepalive_seconds).ok_or(READ_ERROR)?,
            },
        });
    }
    if records.len() > MAX_HOSTS as usize {
        return Err("The inventory exceeds the supported host limit.");
    }
    Ok(records)
}

pub(super) fn load(path: &Path) -> Result<Vec<Host>, Failure> {
    read(&open(path)?)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ConnectionOptions {
    pub identity_path: Option<PathBuf>,
    pub proxy_jump: Option<String>,
    pub keepalive: Keepalive,
}

fn apply_options(tx: &Connection, id: &str, options: &ConnectionOptions) -> Result<(), Failure> {
    let identity = options
        .identity_path
        .as_ref()
        .map(|path| {
            path.to_str()
                .filter(|value| {
                    path.is_absolute()
                        && value.len() <= 4096
                        && !value.contains(['%', '$'])
                        && !value.chars().any(char::is_control)
                })
                .ok_or("Enter an absolute SSH key file path without tokens.")
        })
        .transpose()?;
    if let Some(proxy) = &options.proxy_jump {
        workspace_core::tunnel::ProxyJumpChain::parse(proxy, "destination")?;
    }
    if tx
        .execute(
            "UPDATE hosts SET identity_path=?1, proxy_jump=?2, ssh_keepalive_seconds=?3 WHERE id=?4",
            params![identity, options.proxy_jump, options.keepalive.interval_seconds(), id],
        )
        .map_err(|_| WRITE_ERROR)?
        != 1
    {
        return Err(STALE);
    }
    Ok(())
}

pub(super) fn read_snapshot(path: &Path) -> Result<Vec<Host>, Failure> {
    let file = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(OPEN_ERROR),
    };
    let directory =
        fs::symlink_metadata(path.parent().ok_or(OPEN_ERROR)?).map_err(|_| OPEN_ERROR)?;
    validate_path_item(&directory, true).map_err(|_| OPEN_ERROR)?;
    validate_path_item(&file, false).map_err(|_| OPEN_ERROR)?;
    let connection = connect(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let app_id: i64 = connection
        .pragma_query_value(None, "application_id", |row| row.get(0))
        .map_err(|_| OPEN_ERROR)?;
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|_| OPEN_ERROR)?;
    if app_id != APP_ID || version != SCHEMA_VERSION {
        return Err(UNSUPPORTED);
    }
    read(&connection)
}

pub(super) fn write(path: &Path, change: Change) -> Result<(Vec<Host>, Option<String>), Failure> {
    write_with_options(path, change, None)
}

pub(super) fn write_with_options(
    path: &Path,
    change: Change,
    options: Option<&ConnectionOptions>,
) -> Result<(Vec<Host>, Option<String>), Failure> {
    let mut connection = open(path)?;
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| WRITE_ERROR)?;
    let target = match change {
        Change::Insert(mut profile) => {
            profile.validate()?;
            let count: i64 = tx
                .query_row("SELECT count(*) FROM hosts", [], |row| row.get(0))
                .map_err(|_| WRITE_ERROR)?;
            if count >= MAX_HOSTS {
                return Err("The inventory reached the supported host limit.");
            }
            Some(
                tx.query_row(
                    "INSERT INTO hosts (name, address, port, protocol, environment, tags)
                    VALUES (?1, ?2, ?3, ?4, ?5, ?6) RETURNING id",
                    params![
                        profile.name,
                        profile.address,
                        profile.port,
                        profile.protocol.label(),
                        profile.environment.label(),
                        profile.tags
                    ],
                    |row| row.get(0),
                )
                .map_err(|_| WRITE_ERROR)?,
            )
        }
        Change::Update {
            id,
            revision,
            mut profile,
        } => {
            profile.validate()?;
            update_profile(&tx, &id, revision, &profile, None)?;
            Some(id)
        }
        Change::SetFavorite {
            id,
            revision,
            favorite,
        } => {
            if tx
                .execute(
                    "UPDATE hosts SET favorite=?1, revision=revision+1 WHERE id=?2 AND revision=?3",
                    params![i64::from(favorite), id, revision],
                )
                .map_err(|_| WRITE_ERROR)?
                != 1
            {
                return Err(STALE);
            }
            Some(id)
        }
        Change::Delete { id, revision } => {
            if tx
                .execute(
                    "DELETE FROM hosts WHERE id=?1 AND revision=?2",
                    params![id, revision],
                )
                .map_err(|_| WRITE_ERROR)?
                != 1
            {
                return Err(STALE);
            }
            None
        }
    };
    if let (Some(id), Some(options)) = (&target, options) {
        apply_options(&tx, id, options)?;
    }
    let records = read(&tx)?;
    tx.commit().map_err(|_| WRITE_ERROR)?;
    Ok((records, target))
}

fn update_profile(
    connection: &Connection,
    id: &str,
    revision: i64,
    profile: &Profile,
    favorite: Option<bool>,
) -> Result<(), Failure> {
    // Notes belong to the saved connection profile, never a different endpoint.
    // Preserve the note until the user explicitly clears it.
    notes::guard_rebind(connection, id, revision, profile)?;
    let changed = connection
        .execute(
            "UPDATE hosts SET name=?1, address=?2, port=?3, protocol=?4, environment=?5,
                tags=?6, favorite=COALESCE(?7, favorite), revision=revision+1
             WHERE id=?8 AND revision=?9",
            params![
                profile.name,
                profile.address,
                profile.port,
                profile.protocol.label(),
                profile.environment.label(),
                profile.tags,
                favorite,
                id,
                revision,
            ],
        )
        .map_err(|_| WRITE_ERROR)?;
    if changed != 1 {
        return Err(STALE);
    }
    Ok(())
}

/// Compatibility wrapper for existing metadata import callers.
pub(super) fn import(
    path: &Path,
    rows: Vec<ImportRow>,
    policy: ConflictPolicy,
) -> Result<(Vec<Host>, ImportResult), Failure> {
    import_batch(path, rows, policy)
}

/// Imports all rows in one immediate transaction. Any validation or SQLite
/// failure rolls back the entire batch; callers never observe a partial import.
pub(super) fn import_batch(
    path: &Path,
    rows: Vec<ImportRow>,
    policy: ConflictPolicy,
) -> Result<(Vec<Host>, ImportResult), Failure> {
    let mut connection = open(path)?;
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| WRITE_ERROR)?;
    let current = read(&tx)?;
    let current_by_id: HashMap<_, _> = current
        .iter()
        .map(|host| (host.id.as_str(), host))
        .collect();
    if rows
        .iter()
        .any(|row| current_by_id.get(row.id.as_str()).copied() != row.expected.as_ref())
    {
        return Err("The inventory changed after preview. Preview the import again.");
    }
    let additions = if policy == ConflictPolicy::KeepBoth {
        rows.len()
    } else {
        rows.iter().filter(|row| row.expected.is_none()).count()
    };
    if current.len() + additions > MAX_HOSTS as usize {
        return Err("The import exceeds the supported host limit.");
    }
    let mut result = ImportResult::default();
    for mut row in rows {
        row.profile.validate()?;
        let options = row
            .options
            .or_else(|| row.expected.as_ref().map(|host| host.options.clone()));
        let insert_id = match (row.expected, policy) {
            (Some(_), ConflictPolicy::Skip) => {
                result.skipped += 1;
                continue;
            }
            (Some(existing), ConflictPolicy::Overwrite) => {
                update_profile(
                    &tx,
                    &row.id,
                    existing.revision,
                    &row.profile,
                    Some(row.favorite),
                )?;
                if let Some(options) = options.as_ref() {
                    apply_options(&tx, &row.id, options)?;
                }
                result.updated += 1;
                continue;
            }
            (Some(_), ConflictPolicy::KeepBoth) => {
                const SUFFIX: &str = " (Imported)";
                let name = &mut row.profile.name;
                name.truncate(name.floor_char_boundary(120 - SUFFIX.len()));
                name.push_str(SUFFIX);
                None
            }
            (None, _) => Some(row.id),
        };
        let profile = row.profile;
        let protocol = profile.protocol.label();
        let environment = profile.environment.label();
        let inserted: String = if let Some(id) = insert_id {
            tx.query_row(
                "INSERT INTO hosts (id, name, address, port, protocol, environment, tags, favorite)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) RETURNING id",
                params![
                    id,
                    profile.name,
                    profile.address,
                    profile.port,
                    protocol,
                    environment,
                    profile.tags,
                    row.favorite
                ],
                |row| row.get(0),
            )
        } else {
            tx.query_row(
                "INSERT INTO hosts (name, address, port, protocol, environment, tags, favorite)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) RETURNING id",
                params![
                    profile.name,
                    profile.address,
                    profile.port,
                    protocol,
                    environment,
                    profile.tags,
                    row.favorite
                ],
                |row| row.get(0),
            )
        }
        .map_err(|_| WRITE_ERROR)?;
        if let Some(options) = options.as_ref() {
            apply_options(&tx, &inserted, options)?;
        }
        result.added += 1;
    }
    let hosts = if result.added + result.updated == 0 {
        current
    } else {
        read(&tx)?
    };
    tx.commit().map_err(|_| WRITE_ERROR)?;
    Ok((hosts, result))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Profile {
        Profile {
            name: "Môi trường".into(),
            address: "Lab.EXAMPLE.test".into(),
            port: 22,
            protocol: Protocol::Ssh,
            environment: Environment::Production,
            tags: " api, blue ".into(),
        }
    }

    #[test]
    fn reopen_preserves_identity_and_rejects_stale_writes() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("private").join("inventory.sqlite3");
        assert!(load(&path).unwrap().is_empty());
        let (_, id) = write(&path, Change::Insert(sample())).unwrap();
        let mut stored = load(&path).unwrap().pop().unwrap();
        let id = id.unwrap();
        assert_eq!(stored.id, id);
        assert_eq!(stored.profile.address, "lab.example.test");
        assert_eq!(stored.profile.tags, "api, blue");
        let stale = stored.clone();
        stored.profile.port = 2222;
        write(
            &path,
            Change::Update {
                id: stored.id,
                revision: stored.revision,
                profile: stored.profile,
            },
        )
        .unwrap();
        assert_eq!(
            write(
                &path,
                Change::Update {
                    id: stale.id.clone(),
                    revision: stale.revision,
                    profile: stale.profile.clone(),
                },
            )
            .err(),
            Some(STALE)
        );
        assert_eq!(
            write(
                &path,
                Change::Delete {
                    id: id.clone(),
                    revision: stale.revision
                }
            )
            .err(),
            Some(STALE)
        );
        let current = load(&path).unwrap().pop().unwrap();
        assert_eq!(current.id, id);
        assert_eq!(current.profile.port, 2222);
        assert!(
            write(
                &path,
                Change::Delete {
                    id,
                    revision: current.revision
                }
            )
            .unwrap()
            .0
            .is_empty()
        );
        assert!(load(&path).unwrap().is_empty());
    }

    #[test]
    fn v2_upgrade_adds_key_path_and_proxy_jump_without_secret_columns() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("private").join("inventory.sqlite3");
        let (hosts, _) = write(&path, Change::Insert(sample())).unwrap();
        let connection = Connection::open(&path).unwrap();
        connection.execute_batch("DROP TABLE host_notes; ALTER TABLE hosts DROP COLUMN identity_path; ALTER TABLE hosts DROP COLUMN proxy_jump; ALTER TABLE hosts DROP COLUMN ssh_keepalive_seconds; PRAGMA user_version=2;").unwrap();
        drop(connection);
        assert_eq!(load(&path).unwrap(), hosts);
        assert_eq!(
            load(&path).unwrap()[0].options,
            ConnectionOptions::default()
        );
        let connection = Connection::open(&path).unwrap();
        let columns: Vec<String> = connection
            .prepare("PRAGMA table_info(hosts)")
            .unwrap()
            .query_map([], |row| row.get(1))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert!(columns.contains(&"identity_path".into()));
        assert!(columns.contains(&"proxy_jump".into()));
        assert!(!columns.iter().any(|column| column.contains("secret")));
    }

    #[test]
    fn connection_options_store_only_path_proxy_and_keepalive_metadata() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("private").join("inventory.sqlite3");
        let (_, id) = write(&path, Change::Insert(sample())).unwrap();
        let host = load(&path).unwrap().pop().unwrap();
        assert_eq!(id.as_deref(), Some(host.id.as_str()));
        let options = ConnectionOptions {
            identity_path: Some(root.path().join("id_ed25519")),
            proxy_jump: Some("jump.example.test:22".into()),
            keepalive: Keepalive::Off,
        };
        let change = || Change::Update {
            id: host.id.clone(),
            revision: host.revision,
            profile: host.profile.clone(),
        };
        let mut invalid = options.clone();
        invalid.proxy_jump = Some("hop:0".into());
        assert!(write_with_options(&path, change(), Some(&invalid)).is_err());
        assert_eq!(load(&path).unwrap(), vec![host.clone()]);
        let (hosts, _) = write_with_options(&path, change(), Some(&options)).unwrap();
        assert_eq!(hosts[0].options, options);
        assert_eq!(hosts[0].revision, host.revision + 1);
        write(
            &path,
            Change::SetFavorite {
                id: host.id,
                revision: hosts[0].revision,
                favorite: true,
            },
        )
        .unwrap();
        assert_eq!(load(&path).unwrap()[0].options, options);
        // An edit that carries no options (metadata import, favorites) keeps them.
        let current = load(&path).unwrap().pop().unwrap();
        write(
            &path,
            Change::Update {
                id: current.id,
                revision: current.revision,
                profile: current.profile,
            },
        )
        .unwrap();
        assert_eq!(load(&path).unwrap()[0].options, options);
    }

    #[test]
    fn v3_upgrade_defaults_existing_profiles_and_round_trips_each_keepalive() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("private").join("inventory.sqlite3");
        let (records, _) = write(&path, Change::Insert(sample())).unwrap();
        let original = records[0].clone();
        let connection = open(&path).unwrap();
        connection
            .execute_batch(
                "DROP TABLE host_notes; ALTER TABLE hosts DROP COLUMN ssh_keepalive_seconds; PRAGMA user_version=3;",
            )
            .unwrap();
        drop(connection);
        assert_eq!(load(&path).unwrap(), vec![original]);
        for keepalive in Keepalive::ALL {
            let host = load(&path).unwrap().pop().unwrap();
            let options = ConnectionOptions {
                keepalive,
                ..host.options.clone()
            };
            write_with_options(
                &path,
                Change::Update {
                    id: host.id,
                    revision: host.revision,
                    profile: host.profile,
                },
                Some(&options),
            )
            .unwrap();
            assert_eq!(read_snapshot(&path).unwrap()[0].options, options);
        }
        let connection = open(&path).unwrap();
        assert!(
            connection
                .execute("UPDATE hosts SET ssh_keepalive_seconds=99", [])
                .is_err()
        );
    }

    #[test]
    fn v1_upgrade_preserves_records_and_favorite_writes_use_revision() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("private").join("inventory.sqlite3");
        let (records, _) = write(&path, Change::Insert(sample())).unwrap();
        let original = &records[0];
        assert!(!original.favorite);

        let connection = open(&path).unwrap();
        connection
            .execute_batch("DROP TABLE host_notes; ALTER TABLE hosts DROP COLUMN favorite; ALTER TABLE hosts DROP COLUMN identity_path; ALTER TABLE hosts DROP COLUMN proxy_jump; ALTER TABLE hosts DROP COLUMN ssh_keepalive_seconds; PRAGMA user_version=1;")
            .unwrap();
        drop(connection);

        let upgraded = load(&path).unwrap();
        let host = &upgraded[0];
        assert_eq!(host.id, original.id);
        assert_eq!(host.revision, original.revision);
        assert_eq!(host.profile, original.profile);
        assert!(!host.favorite);
        assert_eq!(
            open(&path)
                .unwrap()
                .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                .unwrap(),
            SCHEMA_VERSION
        );

        let (records, target) = write(
            &path,
            Change::SetFavorite {
                id: host.id.clone(),
                revision: host.revision,
                favorite: true,
            },
        )
        .unwrap();
        assert_eq!(target.as_ref(), Some(&host.id));
        let favorite = &records[0];
        assert!(favorite.favorite);
        assert_eq!(favorite.revision, host.revision + 1);
        assert_eq!(
            write(
                &path,
                Change::SetFavorite {
                    id: host.id.clone(),
                    revision: host.revision,
                    favorite: false,
                },
            )
            .err(),
            Some(STALE)
        );

        let mut profile = favorite.profile.clone();
        profile.port = 2222;
        write(
            &path,
            Change::Update {
                id: favorite.id.clone(),
                revision: favorite.revision,
                profile,
            },
        )
        .unwrap();
        let edited = load(&path).unwrap().pop().unwrap();
        assert!(edited.favorite);
        assert_eq!(edited.profile.port, 2222);
        assert_eq!(edited.revision, favorite.revision + 1);

        let (records, _) = write(
            &path,
            Change::SetFavorite {
                id: edited.id,
                revision: edited.revision,
                favorite: false,
            },
        )
        .unwrap();
        assert!(!records[0].favorite);
    }

    #[test]
    fn failed_upgrade_leaves_schema_version_unchanged() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("private").join("inventory.sqlite3");
        let connection = open(&path).unwrap();
        connection.pragma_update(None, "user_version", 1).unwrap();
        assert_eq!(load(&path).err(), Some(OPEN_ERROR));
        assert_eq!(
            connection
                .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                .unwrap(),
            1
        );
    }

    #[cfg(unix)]
    #[test]
    fn rejects_public_directory_or_symlinked_database() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("private");
        let path = directory.join("inventory.sqlite3");
        let target = root.path().join("unrelated");
        fs::create_dir(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(load(&path).err(), Some(OPEN_ERROR));
        assert!(!path.exists());
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(&target, b"must stay unchanged").unwrap();
        symlink(&target, &path).unwrap();
        assert_eq!(load(&path).err(), Some(OPEN_ERROR));
        assert_eq!(fs::read(&target).unwrap(), b"must stay unchanged");
    }

    #[test]
    fn invalid_profiles_and_future_schema_fail_without_mutating_inventory() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("private").join("inventory.sqlite3");
        for address in [
            "--option",
            "ssh://host.test",
            "user@host.test",
            "host.test:22",
            "",
        ] {
            let profile = Profile {
                address: address.into(),
                ..sample()
            };
            assert!(write(&path, Change::Insert(profile)).is_err());
        }
        assert!(
            write(
                &path,
                Change::Insert(Profile {
                    port: 0,
                    ..sample()
                })
            )
            .is_err()
        );
        assert!(load(&path).unwrap().is_empty());
        let connection = open(&path).unwrap();
        connection
            .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();
        assert_eq!(load(&path).err(), Some(UNSUPPORTED));
        assert_eq!(
            connection
                .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                .unwrap(),
            SCHEMA_VERSION + 1
        );
    }
}
