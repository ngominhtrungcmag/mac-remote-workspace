//! Local-only, bounded metadata. Note text never enters a Host record or a
//! metadata export, connection context, snippet, or Agent request.
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use super::{Failure, Host, OPEN_ERROR, Profile, READ_ERROR, STALE, WRITE_ERROR, open, read};

pub(crate) const LIMIT: usize = 480;
const INVALID: Failure = "Use up to 480 UTF-8 bytes in a single line without control characters.";
const REBIND: Failure =
    "This profile has a local note. Clear the note before changing its address, port, or protocol.";

pub(super) fn migrate(tx: &Connection) -> Result<(), Failure> {
    tx.execute_batch(
        "CREATE TABLE host_notes (
            host_id TEXT PRIMARY KEY NOT NULL REFERENCES hosts(id) ON DELETE CASCADE,
            body TEXT NOT NULL CHECK(length(CAST(body AS BLOB)) BETWEEN 1 AND 480)
        ) STRICT;",
    )
    .map_err(|_| OPEN_ERROR)
}

pub(super) fn guard_rebind(
    tx: &Connection,
    id: &str,
    revision: i64,
    profile: &Profile,
) -> Result<(), Failure> {
    let has_note_on_different_target: bool = tx
        .query_row(
            "SELECT EXISTS(
                SELECT 1 FROM hosts JOIN host_notes ON host_notes.host_id=hosts.id
                WHERE hosts.id=?1 AND hosts.revision=?2
                  AND (hosts.address<>?3 OR hosts.port<>?4 OR hosts.protocol<>?5)
            )",
            params![
                id,
                revision,
                profile.address,
                profile.port,
                profile.protocol.label()
            ],
            |row| row.get(0),
        )
        .map_err(|_| WRITE_ERROR)?;
    if has_note_on_different_target {
        return Err(REBIND);
    }
    Ok(())
}

pub(crate) fn validate(text: &str) -> Result<&str, Failure> {
    if text.len() > LIMIT
        || text
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return Err(INVALID);
    }
    Ok(text.trim())
}

fn read_at(connection: &Connection, expected: &Host) -> Result<String, Failure> {
    let body: Option<Option<String>> = connection
        .query_row(
            "SELECT host_notes.body FROM hosts LEFT JOIN host_notes ON hosts.id=host_notes.host_id
             WHERE hosts.id=?1 AND hosts.revision=?2 AND hosts.address=?3 AND hosts.port=?4
               AND hosts.protocol=?5 AND hosts.environment=?6 AND hosts.identity_path IS ?7
               AND hosts.proxy_jump IS ?8 AND hosts.name=?9 AND hosts.tags=?10 AND hosts.favorite=?11
               AND hosts.ssh_keepalive_seconds=?12",
            params![
                expected.id, expected.revision, expected.profile.address, expected.profile.port,
                expected.profile.protocol.label(), expected.profile.environment.label(),
                expected.options.identity_path.as_deref().and_then(Path::to_str),
                expected.options.proxy_jump, expected.profile.name, expected.profile.tags,
                i64::from(expected.favorite), expected.options.keepalive.interval_seconds()
            ],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| READ_ERROR)?;
    let body = body.ok_or(STALE)?.unwrap_or_default();
    // Do not render invalid or externally corrupted note bytes.
    validate(&body)?;
    Ok(body)
}

pub(crate) fn load(path: &Path, expected: &Host) -> Result<String, Failure> {
    read_at(&open(path)?, expected)
}

/// Exactly one reviewed profile revision. A blank value is an explicit clear
/// (the UI requires separate confirmation for clearing a saved note).
pub(crate) fn save(path: &Path, expected: &Host, text: &str) -> Result<Vec<Host>, Failure> {
    let text = validate(text)?;
    let mut connection = open(path)?;
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| WRITE_ERROR)?;
    let current = read_at(&tx, expected)?;
    let id = expected.id.as_str();
    let revision = expected.revision;
    if current == text {
        return read(&tx);
    }
    if tx
        .execute(
            "UPDATE hosts SET revision=revision+1 WHERE id=?1 AND revision=?2",
            params![id, revision],
        )
        .map_err(|_| WRITE_ERROR)?
        != 1
    {
        return Err(STALE);
    }
    if text.is_empty() {
        tx.execute("DELETE FROM host_notes WHERE host_id=?1", [id])
            .map_err(|_| WRITE_ERROR)?;
    } else {
        tx.execute(
            "INSERT INTO host_notes(host_id,body) VALUES (?1,?2)
             ON CONFLICT(host_id) DO UPDATE SET body=excluded.body",
            params![id, text],
        )
        .map_err(|_| WRITE_ERROR)?;
    }
    let hosts = read(&tx)?;
    tx.commit().map_err(|_| WRITE_ERROR)?;
    Ok(hosts)
}

#[cfg(test)]
mod tests {
    use super::super::super::{Environment, Protocol};
    use super::super::{self as store, Change};
    use super::*;

    fn fixture() -> (tempfile::TempDir, std::path::PathBuf, Host, Host) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("private/inventory.sqlite3");
        let profile = Profile {
            name: "Duplicate".into(),
            address: "lab.example.test".into(),
            port: 22,
            protocol: Protocol::Ssh,
            environment: Environment::Development,
            tags: String::new(),
        };
        let (_, a) = store::write(&path, Change::Insert(profile.clone())).unwrap();
        let (hosts, b) = store::write(&path, Change::Insert(profile)).unwrap();
        let get = |id: Option<String>| {
            hosts
                .iter()
                .find(|host| Some(&host.id) == id.as_ref())
                .unwrap()
                .clone()
        };
        (dir, path, get(a), get(b))
    }

    fn current(hosts: &[Host], id: &str) -> Host {
        hosts.iter().find(|host| host.id == id).unwrap().clone()
    }

    #[test]
    fn v3_migration_preserves_saved_hosts_and_creates_empty_notes() {
        let (_dir, path, a, _) = fixture();
        let old = Connection::open(&path).unwrap();
        old.execute_batch("DROP TABLE host_notes; ALTER TABLE hosts DROP COLUMN ssh_keepalive_seconds; PRAGMA user_version=3;")
            .unwrap();
        drop(old);
        assert_eq!(load(&path, &a).unwrap(), "");
        assert_eq!(current(&store::load(&path).unwrap(), &a.id), a);
    }

    #[test]
    fn v4_lifecycle_migration_preserves_auth_route_and_all_keepalive_options() {
        use workspace_core::ssh_keepalive::Keepalive;
        for keepalive in Keepalive::ALL {
            let (dir, path, a, _) = fixture();
            let options = store::ConnectionOptions {
                identity_path: Some(dir.path().join("key-reference")),
                proxy_jump: Some("jump.example.test".into()),
                keepalive,
            };
            let (hosts, _) = store::write_with_options(
                &path,
                Change::Update {
                    id: a.id.clone(),
                    revision: a.revision,
                    profile: a.profile.clone(),
                },
                Some(&options),
            )
            .unwrap();
            let a = current(&hosts, &a.id);
            assert_eq!(a.options, options);
            let old = Connection::open(&path).unwrap();
            old.execute_batch("DROP TABLE host_notes; PRAGMA user_version=4;")
                .unwrap();
            drop(old);
            assert_eq!(load(&path, &a).unwrap(), "");
            assert_eq!(current(&store::load(&path).unwrap(), &a.id), a);
            let updated = save(&path, &a, "inspection reminder").unwrap();
            let a_new = current(&updated, &a.id);
            assert_eq!(a_new.options, options);
            assert_eq!(a_new.revision, a.revision + 1);
            assert_eq!(load(&path, &a_new).unwrap(), "inspection reminder");
            let new = Connection::open(&path).unwrap();
            assert_eq!(
                new.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                    .unwrap(),
                5
            );
        }
    }

    #[test]
    fn stale_lifecycle_option_cannot_write_to_note() {
        use workspace_core::ssh_keepalive::Keepalive;
        let (_dir, path, a, _) = fixture();
        let options = store::ConnectionOptions {
            keepalive: Keepalive::Off,
            ..a.options.clone()
        };
        let (hosts, _) = store::write_with_options(
            &path,
            Change::Update {
                id: a.id.clone(),
                revision: a.revision,
                profile: a.profile.clone(),
            },
            Some(&options),
        )
        .unwrap();
        let a_new = current(&hosts, &a.id);
        assert_ne!(a.options.keepalive, a_new.options.keepalive);
        assert_eq!(save(&path, &a, "stale"), Err(STALE));
        // Even a same-revision replacement with a different policy cannot
        // accept a stale editor's note.
        let mut stale = a_new.clone();
        stale.options.keepalive = Keepalive::Relaxed;
        assert_eq!(save(&path, &stale, "stale policy"), Err(STALE));
        assert_eq!(load(&path, &a_new).unwrap(), "");
    }

    #[test]
    fn exact_profile_revision_isolation_and_reopen() {
        let (_dir, path, a, b) = fixture();
        let updated = save(&path, &a, "  Kiểm tra trước khi restart  ").unwrap();
        let a_new = current(&updated, &a.id);
        assert_eq!(a_new.revision, a.revision + 1);
        assert_eq!(load(&path, &a_new).unwrap(), "Kiểm tra trước khi restart");
        assert_eq!(load(&path, &b).unwrap(), "");
        assert_eq!(save(&path, &a, "stale overwrite"), Err(STALE));
        assert_eq!(load(&path, &a_new).unwrap(), "Kiểm tra trước khi restart");
        assert_eq!(
            save(&path, &a_new, "Kiểm tra trước khi restart").unwrap(),
            updated
        );
    }

    #[test]
    fn cannot_rebind_a_noted_profile_until_explicitly_cleared() {
        let (_dir, path, a, _) = fixture();
        let a = current(&save(&path, &a, "Maintenance reminder").unwrap(), &a.id);
        let mut renamed = a.profile.clone();
        renamed.name = "New label".into();
        renamed.tags = "example".into();
        let a = current(
            &store::write(
                &path,
                Change::Update {
                    id: a.id.clone(),
                    revision: a.revision,
                    profile: renamed,
                },
            )
            .unwrap()
            .0,
            &a.id,
        );
        assert_eq!(load(&path, &a).unwrap(), "Maintenance reminder");
        let target = Profile {
            port: 2222,
            ..a.profile.clone()
        };
        assert_eq!(
            store::write(
                &path,
                Change::Update {
                    id: a.id.clone(),
                    revision: a.revision,
                    profile: target.clone()
                }
            ),
            Err(REBIND)
        );
        let a = current(&save(&path, &a, "").unwrap(), &a.id);
        assert_eq!(load(&path, &a).unwrap(), "");
        assert!(
            store::write(
                &path,
                Change::Update {
                    id: a.id.clone(),
                    revision: a.revision,
                    profile: target
                }
            )
            .is_ok()
        );
    }

    #[test]
    fn profile_delete_cascades_and_stale_editor_cannot_recreate_note() {
        let (_dir, path, a, b) = fixture();
        let a = current(&save(&path, &a, "canary").unwrap(), &a.id);
        store::write(
            &path,
            Change::Delete {
                id: a.id.clone(),
                revision: a.revision,
            },
        )
        .unwrap();
        assert_eq!(save(&path, &a, "stale"), Err(STALE));
        assert_eq!(load(&path, &b).unwrap(), "");
        let connection = Connection::open(&path).unwrap();
        assert_eq!(
            connection
                .query_row("SELECT count(*) FROM host_notes", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn import_overwrite_cannot_move_note_to_a_different_target() {
        let (_dir, path, a, _) = fixture();
        let a = current(&save(&path, &a, "original note").unwrap(), &a.id);
        let target = Profile {
            protocol: Protocol::Rdp,
            port: 3389,
            ..a.profile.clone()
        };
        let result = store::import_batch(
            &path,
            vec![store::ImportRow {
                id: a.id.clone(),
                profile: target,
                favorite: false,
                expected: Some(a.clone()),
                options: None,
            }],
            store::ConflictPolicy::Overwrite,
        );
        assert_eq!(result, Err(REBIND));
        assert_eq!(load(&path, &a).unwrap(), "original note");
    }

    #[test]
    fn same_uuid_and_revision_different_profile_cannot_accept_stale_note() {
        let (_dir, path, a, _) = fixture();
        store::write(
            &path,
            Change::Delete {
                id: a.id.clone(),
                revision: a.revision,
            },
        )
        .unwrap();
        let mut replacement = a.profile.clone();
        replacement.address = "replacement.example.test".into();
        store::import_batch(
            &path,
            vec![store::ImportRow {
                id: a.id.clone(),
                profile: replacement,
                favorite: false,
                expected: None,
                options: None,
            }],
            store::ConflictPolicy::Skip,
        )
        .unwrap();
        assert_eq!(save(&path, &a, "stale note"), Err(STALE));
    }

    #[test]
    fn validates_utf8_byte_budget_and_rejects_controls_and_multiline() {
        assert!(validate(&"界".repeat(LIMIT / 3)).is_ok());
        assert!(validate(&"界".repeat(LIMIT / 3 + 1)).is_err());
        for text in [
            "a\nb",
            "a\rb",
            "a\tb",
            "a\u{001b}b",
            "a\0b",
            "a\u{2028}b",
            "a\u{2029}b",
        ] {
            assert!(validate(text).is_err());
        }
        let (_dir, path, a, _) = fixture();
        assert_eq!(save(&path, &a, "a\nb"), Err(INVALID));
        assert_eq!(load(&path, &a).unwrap(), "");
    }
}
