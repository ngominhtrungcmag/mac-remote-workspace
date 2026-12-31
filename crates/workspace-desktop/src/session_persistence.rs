//! Persistent metadata for SSH tabs that were open when the workspace closed.
//!
//! This file is deliberately an allowlist.  It contains enough information to
//! reconstruct the SSH setup form, while excluding credentials, key material,
//! terminal output, and connection state.

use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::de::{self, MapAccess, Visitor};
use workspace_core::ssh::{Endpoint, validate_user};

pub(super) const MAX_SESSIONS: usize = 100;
const MAX_FILE_BYTES: u64 = 64 * 1024;
const MAX_LABEL_BYTES: usize = 120;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SessionMetadata {
    pub(super) label: String,
    pub(super) address: String,
    pub(super) port: u16,
    pub(super) user: String,
}

impl SessionMetadata {
    /// Return a normalized, allowlisted copy suitable for persistence.
    pub(super) fn validated(&self) -> Result<Self, &'static str> {
        let label = self.label.trim();
        if label.is_empty()
            || label.len() > MAX_LABEL_BYTES
            || self.label.chars().any(char::is_control)
        {
            return Err("The restored SSH session has an invalid host label.");
        }

        if self.address.chars().any(char::is_control) {
            return Err("The restored SSH session has an invalid host address.");
        }
        let address = self.address.trim();
        Endpoint::new(address, self.port)?;
        let normalized_address = address
            .parse::<std::net::IpAddr>()
            .map(|ip| ip.to_string())
            .unwrap_or_else(|_| address.to_ascii_lowercase());
        if self.user.chars().any(char::is_control) {
            return Err("The restored SSH session has an invalid SSH user.");
        }
        let user = self.user.trim();
        if !user.is_empty() {
            validate_user(user)?;
        }

        Ok(Self {
            label: label.to_owned(),
            address: normalized_address,
            port: self.port,
            user: user.to_owned(),
        })
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(super) fn same_connection(&self, other: &Self) -> bool {
        self.address == other.address && self.port == other.port && self.user == other.user
    }
}

struct RestoreRow(SessionMetadata);

impl<'de> serde::Deserialize<'de> for RestoreRow {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct RowVisitor;

        impl<'de> Visitor<'de> for RowVisitor {
            type Value = RestoreRow;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("an SSH session metadata object")
            }

            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<RestoreRow, M::Error> {
                serde::Deserialize::deserialize(de::value::MapAccessDeserializer::new(map))
                    .map(RestoreRow)
            }
        }

        // A derived struct also accepts positional arrays. On disk every value
        // must come from a named field in the allowlist.
        deserializer.deserialize_map(RowVisitor)
    }
}

fn path() -> Option<PathBuf> {
    dirs::data_local_dir().map(|dir| {
        dir.join("Mac Remote Workspace Rust")
            .join("restored_sessions.json")
    })
}

pub(super) fn load() -> Vec<SessionMetadata> {
    let Some(path) = path() else {
        return Vec::new();
    };
    load_from(&path)
}

fn load_from(path: &Path) -> Vec<SessionMetadata> {
    let Ok(metadata) = fs::metadata(path) else {
        return Vec::new();
    };
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return Vec::new();
    }
    let Ok(file) = File::open(path) else {
        return Vec::new();
    };
    let mut bytes = Vec::new();
    // Also bound the actual read in case the file grew since the metadata check.
    if file
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 > MAX_FILE_BYTES
    {
        return Vec::new();
    }
    let Ok(rows) = serde_json::from_slice::<Vec<RestoreRow>>(&bytes) else {
        return Vec::new();
    };
    if rows.len() > MAX_SESSIONS {
        return Vec::new();
    }

    rows.into_iter()
        .map(|RestoreRow(row)| row.validated())
        .collect::<Result<Vec<_>, _>>()
        .unwrap_or_default()
}

pub(super) fn save(rows: &[SessionMetadata]) -> Result<(), &'static str> {
    let Some(path) = path() else {
        return Err("The OS did not provide a local storage directory.");
    };
    save_to(&path, rows)
}

fn save_to(path: &Path, rows: &[SessionMetadata]) -> Result<(), &'static str> {
    if rows.len() > MAX_SESSIONS {
        return Err("Too many restored SSH sessions.");
    }
    let rows: Vec<_> = rows
        .iter()
        .map(SessionMetadata::validated)
        .collect::<Result<_, _>>()?;
    let data =
        serde_json::to_vec(&rows).map_err(|_| "Could not serialize restored SSH sessions.")?;
    if data.len() as u64 > MAX_FILE_BYTES {
        return Err("Restored SSH session metadata is too large.");
    }

    let parent = path
        .parent()
        .ok_or("Could not determine the restored-session directory.")?;
    fs::create_dir_all(parent).map_err(|_| "Could not create the restored-session directory.")?;
    restrict_directory(parent)?;

    let suffix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let temporary = parent.join(format!(".restored_sessions.{suffix}.tmp"));
    let result = (|| {
        let mut file = OpenOptions::new();
        file.write(true).create_new(true);
        restrict_file(&mut file);
        let mut file = file
            .open(&temporary)
            .map_err(|_| "Could not create restored-session metadata.")?;
        file.write_all(&data)
            .map_err(|_| "Could not write restored-session metadata.")?;
        file.sync_all()
            .map_err(|_| "Could not flush restored-session metadata.")?;
        fs::rename(&temporary, path).map_err(|_| "Could not replace restored-session metadata.")?;
        restrict_path(path)?;
        sync_directory(parent)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn upsert(
    rows: &mut Vec<SessionMetadata>,
    session: SessionMetadata,
) -> Result<(), &'static str> {
    let session = session.validated()?;
    rows.retain(|row| !row.same_connection(&session));
    if rows.len() >= MAX_SESSIONS {
        rows.remove(0);
    }
    rows.push(session);
    save(rows)
}

#[cfg(unix)]
fn restrict_directory(path: &std::path::Path) -> Result<(), &'static str> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
        .map_err(|_| "Could not restrict the restored-session directory.")
}

#[cfg(not(unix))]
fn restrict_directory(_: &std::path::Path) -> Result<(), &'static str> {
    Ok(())
}

#[cfg(unix)]
fn restrict_file(options: &mut OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;
    options.mode(0o600);
}

#[cfg(not(unix))]
fn restrict_file(_: &mut OpenOptions) {}

#[cfg(unix)]
fn restrict_path(path: &std::path::Path) -> Result<(), &'static str> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .map_err(|_| "Could not restrict restored-session metadata.")
}

#[cfg(not(unix))]
fn restrict_path(_: &std::path::Path) -> Result<(), &'static str> {
    Ok(())
}

#[cfg(unix)]
fn sync_directory(path: &std::path::Path) -> Result<(), &'static str> {
    fs::File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|_| "Could not flush the restored-session directory.")
}

#[cfg(not(unix))]
fn sync_directory(_: &std::path::Path) -> Result<(), &'static str> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{MAX_FILE_BYTES, MAX_SESSIONS, SessionMetadata, load_from, save_to};
    use std::fs;

    const LEGACY_ROW: &str =
        r#"{"label":"Build host","address":"BUILD.EXAMPLE.TEST","port":2222,"user":"deploy"}"#;

    fn session() -> SessionMetadata {
        SessionMetadata {
            label: "Build host".into(),
            address: "BUILD.EXAMPLE.TEST".into(),
            port: 2222,
            user: "deploy".into(),
        }
    }

    #[test]
    fn validation_normalizes_allowlisted_connection_metadata() {
        let normalized = session().validated().unwrap();
        assert_eq!(normalized.label, "Build host");
        assert_eq!(normalized.address, "build.example.test");
        assert_eq!(normalized.port, 2222);
        assert_eq!(normalized.user, "deploy");
    }

    #[test]
    fn invalid_metadata_is_rejected() {
        for row in [
            SessionMetadata {
                label: "bad\nlabel".into(),
                ..session()
            },
            SessionMetadata {
                label: "Build host\n".into(),
                ..session()
            },
            SessionMetadata {
                address: "https://build.example.test".into(),
                ..session()
            },
            SessionMetadata {
                address: "\tbuild.example.test".into(),
                ..session()
            },
            SessionMetadata {
                user: "deploy; cat secret".into(),
                ..session()
            },
        ] {
            assert!(row.validated().is_err());
        }
    }

    #[test]
    fn existing_metadata_round_trips_with_only_allowlisted_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("restored_sessions.json");
        let ipv6_row =
            r#"{"user":"","port":22,"address":"2001:0DB8:0:0:0:0:0:1","label":" Máy chủ "}"#;
        fs::write(&path, format!("[{LEGACY_ROW},{ipv6_row}]")).unwrap();

        let expected = serde_json::json!([
            {"label": "Build host", "address": "build.example.test", "port": 2222, "user": "deploy"},
            {"label": "Máy chủ", "address": "2001:db8::1", "port": 22, "user": ""}
        ]);
        let restored = load_from(&path);
        assert_eq!(restored.len(), 2);
        save_to(&path, &restored).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved, expected);
        assert_eq!(load_from(&path), restored);
    }

    #[test]
    fn restore_rejects_unknown_secret_or_live_session_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("restored_sessions.json");
        let row_fields = LEGACY_ROW.strip_suffix('}').unwrap();
        for (field, value) in [
            ("password", r#""canary""#),
            ("private_key", r#""canary""#),
            ("passphrase", r#""canary""#),
            ("credential_ref", r#""canary""#),
            ("transcript", r#"["canary"]"#),
            ("command", r#""canary""#),
            ("connected", "true"),
            ("auto_login", "true"),
        ] {
            fs::write(
                &path,
                format!(r#"[{LEGACY_ROW},{row_fields},"{field}":{value}}}]"#),
            )
            .unwrap();
            assert!(load_from(&path).is_empty(), "restored field {field}");
        }
    }

    #[test]
    fn restore_fails_closed_on_malformed_rows_and_invalid_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("restored_sessions.json");
        let row_fields = LEGACY_ROW.strip_suffix('}').unwrap();
        let malformed_rows = [
            r#"["Build host","build.example.test",2222,"deploy"]"#.into(),
            r#"{"label":"Build host","address":"build.example.test","port":2222}"#.into(),
            format!(r#"{row_fields},"user":"alternate"}}"#),
            LEGACY_ROW.replace("2222", "0"),
            LEGACY_ROW.replace("2222", "65536"),
            LEGACY_ROW.replace("2222", r#""2222""#),
            LEGACY_ROW.replace("BUILD.EXAMPLE.TEST", "user:canary@build.example.test"),
            LEGACY_ROW.replace("BUILD.EXAMPLE.TEST", r#"build.example.test\n"#),
            LEGACY_ROW.replace("Build host", r#"Build host\t"#),
            LEGACY_ROW.replace("deploy", "deploy; echo canary"),
        ];
        for row in malformed_rows {
            fs::write(&path, format!("[{LEGACY_ROW},{row}]")).unwrap();
            assert!(load_from(&path).is_empty(), "restored malformed row {row}");
        }

        fs::write(&path, format!("[{LEGACY_ROW},")).unwrap();
        assert!(load_from(&path).is_empty());
    }

    #[test]
    fn restore_respects_file_and_session_count_limits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("restored_sessions.json");
        assert!(load_from(&path).is_empty());
        assert!(load_from(dir.path()).is_empty());

        let mut bytes = format!("[{LEGACY_ROW}]").into_bytes();
        bytes.resize(MAX_FILE_BYTES as usize, b' ');
        fs::write(&path, &bytes).unwrap();
        assert_eq!(load_from(&path).len(), 1);
        bytes.push(b' ');
        fs::write(&path, bytes).unwrap();
        assert!(load_from(&path).is_empty());

        for (count, expected) in [(MAX_SESSIONS, MAX_SESSIONS), (MAX_SESSIONS + 1, 0)] {
            let rows = vec![LEGACY_ROW; count].join(",");
            fs::write(&path, format!("[{rows}]")).unwrap();
            assert_eq!(load_from(&path).len(), expected);
        }
    }

    #[test]
    fn rejected_save_keeps_existing_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("restored_sessions.json");
        let existing = format!("[{LEGACY_ROW}]");
        fs::write(&path, &existing).unwrap();

        assert!(save_to(&path, &vec![session(); MAX_SESSIONS + 1]).is_err());
        let malformed = SessionMetadata {
            address: "ssh://user:canary@build.example.test".into(),
            ..session()
        };
        assert!(save_to(&path, &[session(), malformed]).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), existing);
    }
}
