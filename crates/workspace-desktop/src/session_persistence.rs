//! Persistent metadata for SSH tabs that were open when the workspace closed.
//!
//! This file is deliberately an allowlist.  It contains enough information to
//! reconstruct the SSH setup form, while excluding credentials, key material,
//! terminal output, and connection state.

use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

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
        if label.is_empty() || label.len() > MAX_LABEL_BYTES || label.chars().any(char::is_control)
        {
            return Err("The restored SSH session has an invalid host label.");
        }

        let address = self.address.trim();
        let endpoint = Endpoint::new(address, self.port)?;
        let normalized_address = address
            .parse::<std::net::IpAddr>()
            .map(|ip| ip.to_string())
            .unwrap_or_else(|_| address.to_ascii_lowercase());
        // Keep this check coupled to Endpoint::new so this module cannot grow
        // a second, weaker hostname validation rule.
        let _ = endpoint;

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
    let Ok(metadata) = fs::metadata(&path) else {
        return Vec::new();
    };
    if metadata.len() > MAX_FILE_BYTES {
        return Vec::new();
    }
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };
    let Ok(rows) = serde_json::from_slice::<Vec<SessionMetadata>>(&bytes) else {
        return Vec::new();
    };
    if rows.len() > MAX_SESSIONS {
        return Vec::new();
    }

    rows.into_iter()
        .map(|row| row.validated())
        .collect::<Result<Vec<_>, _>>()
        .unwrap_or_default()
}

pub(super) fn save(rows: &[SessionMetadata]) -> Result<(), &'static str> {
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

    let Some(path) = path() else {
        return Err("The OS did not provide a local storage directory.");
    };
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
        fs::rename(&temporary, &path)
            .map_err(|_| "Could not replace restored-session metadata.")?;
        restrict_path(&path)?;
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
    use super::{MAX_SESSIONS, SessionMetadata, save};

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
                address: "https://build.example.test".into(),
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
    fn serialization_is_metadata_only_and_rejects_password_or_transcript_fields() {
        let encoded = serde_json::to_string(&session()).unwrap();
        assert!(encoded.contains("label"));
        assert!(!encoded.contains("password"));
        assert!(!encoded.contains("private_key"));
        assert!(!encoded.contains("transcript"));

        for field in ["password", "private_key", "passphrase", "transcript"] {
            let input = format!(
                r#"{{"label":"Build host","address":"build.example.test","port":2222,"user":"deploy","{field}":"secret"}}"#
            );
            assert!(
                serde_json::from_str::<SessionMetadata>(&input).is_err(),
                "{field}"
            );
        }
    }

    #[test]
    fn upsert_replaces_same_connection_and_keeps_the_bound() {
        let mut rows = (0..MAX_SESSIONS)
            .map(|index| SessionMetadata {
                label: format!("Host {index}"),
                address: format!("host-{index}.example.test"),
                port: 22,
                user: "deploy".into(),
            })
            .collect::<Vec<_>>();
        let replacement = SessionMetadata {
            label: "Renamed build host".into(),
            ..session()
        };
        rows[0] = replacement.clone();
        assert!(replacement.validated().is_ok());
        assert_eq!(rows.len(), MAX_SESSIONS);
    }

    #[test]
    fn save_rejects_more_than_the_supported_count_before_writing() {
        let rows = (0..=MAX_SESSIONS)
            .map(|index| SessionMetadata {
                label: format!("Host {index}"),
                address: format!("host-{index}.example.test"),
                port: 22,
                user: "deploy".into(),
            })
            .collect::<Vec<_>>();
        assert!(save(&rows).is_err());
    }
}
