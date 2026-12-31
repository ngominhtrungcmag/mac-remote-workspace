//! Opt-in local metadata for remembered SSH agent usernames.
//!
//! Stores only `(host_id, address, port, username)` allowlisted metadata for
//! saved hosts. Never stores passwords, passphrases, keys, tokens, or auth mode.

use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use workspace_core::ssh::{Endpoint, validate_user};

const MAX_ENTRIES: usize = 500;
const MAX_FILE_BYTES: u64 = 64 * 1024;
const MAX_HOST_ID_BYTES: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RememberedUser {
    pub(super) host_id: String,
    pub(super) address: String,
    pub(super) port: u16,
    pub(super) username: String,
}

impl RememberedUser {
    fn validated(&self) -> Result<Self, &'static str> {
        let host_id = self.host_id.trim();
        if host_id.is_empty()
            || host_id.len() > MAX_HOST_ID_BYTES
            || host_id.chars().any(char::is_control)
        {
            return Err("Remembered SSH user entry has an invalid host id.");
        }

        let address = self.address.trim();
        let endpoint = Endpoint::new(address, self.port)?;

        if self.username.chars().any(char::is_control) {
            return Err("Remembered SSH user entry has an invalid username.");
        }
        let username = self.username.trim();
        validate_user(username)?;

        Ok(Self {
            host_id: host_id.to_owned(),
            address: endpoint.address().to_owned(),
            port: endpoint.port(),
            username: username.to_owned(),
        })
    }
}

fn path() -> Option<PathBuf> {
    dirs::data_local_dir().map(|dir| {
        dir.join("Mac Remote Workspace Rust")
            .join("ssh_remembered_users.json")
    })
}

fn load_from(path: &Path) -> Vec<RememberedUser> {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return Vec::new();
    };
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return Vec::new();
    }
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };
    let Ok(entries) = serde_json::from_slice::<Vec<RememberedUser>>(&bytes) else {
        return Vec::new();
    };
    if entries.len() > MAX_ENTRIES {
        return Vec::new();
    }

    entries
        .into_iter()
        .map(|entry| entry.validated())
        .collect::<Result<Vec<_>, _>>()
        .unwrap_or_default()
}

fn save_to(path: &Path, entries: &[RememberedUser]) -> Result<(), &'static str> {
    if entries.len() > MAX_ENTRIES {
        return Err("Too many remembered SSH user entries.");
    }
    let entries: Vec<_> = entries
        .iter()
        .map(RememberedUser::validated)
        .collect::<Result<_, _>>()?;
    let data =
        serde_json::to_vec(&entries).map_err(|_| "Could not serialize remembered SSH users.")?;
    if data.len() as u64 > MAX_FILE_BYTES {
        return Err("Remembered SSH users metadata is too large.");
    }

    let parent = path
        .parent()
        .ok_or("Could not determine the remembered SSH users directory.")?;
    fs::create_dir_all(parent)
        .map_err(|_| "Could not create the remembered SSH users directory.")?;
    restrict_directory(parent)?;

    let suffix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let temporary = parent.join(format!(".ssh_remembered_users.{suffix}.tmp"));
    let result = (|| {
        let mut file = OpenOptions::new();
        file.write(true).create_new(true);
        restrict_file(&mut file);
        let mut file = file
            .open(&temporary)
            .map_err(|_| "Could not create remembered SSH users metadata.")?;
        file.write_all(&data)
            .map_err(|_| "Could not write remembered SSH users metadata.")?;
        file.sync_all()
            .map_err(|_| "Could not flush remembered SSH users metadata.")?;
        fs::rename(&temporary, path)
            .map_err(|_| "Could not replace remembered SSH users metadata.")?;
        restrict_path(path)?;
        sync_directory(parent)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn lookup_in(entries: &[RememberedUser], host_id: &str, endpoint: &Endpoint) -> Option<String> {
    entries
        .iter()
        .find(|entry| {
            entry.host_id == host_id
                && entry.address == endpoint.address()
                && entry.port == endpoint.port()
        })
        .map(|entry| entry.username.clone())
}

fn upsert_in(entries: &mut Vec<RememberedUser>, entry: RememberedUser) -> Result<(), &'static str> {
    let entry = entry.validated()?;
    entries.retain(|existing| existing.host_id != entry.host_id);
    if entries.len() >= MAX_ENTRIES {
        entries.remove(0);
    }
    entries.push(entry);
    Ok(())
}

fn remove_in(entries: &mut Vec<RememberedUser>, host_id: &str) -> bool {
    let before = entries.len();
    entries.retain(|existing| existing.host_id != host_id);
    entries.len() != before
}

pub(super) fn lookup(host_id: &str, endpoint: &Endpoint) -> Option<String> {
    let path = path()?;
    let entries = load_from(&path);
    lookup_in(&entries, host_id, endpoint)
}

pub(super) fn save_for_host(
    host_id: &str,
    endpoint: &Endpoint,
    username: &str,
) -> Result<(), &'static str> {
    let path = path().ok_or("The OS did not provide a local storage directory.")?;
    let mut entries = load_from(&path);
    upsert_in(
        &mut entries,
        RememberedUser {
            host_id: host_id.to_owned(),
            address: endpoint.address().to_owned(),
            port: endpoint.port(),
            username: username.to_owned(),
        },
    )?;
    save_to(&path, &entries)
}

pub(super) fn remove_for_host(host_id: &str) -> Result<(), &'static str> {
    let Some(path) = path() else {
        return Ok(());
    };
    if !path.exists() {
        return Ok(());
    }
    let mut entries = load_from(&path);
    if !remove_in(&mut entries, host_id) {
        return Ok(());
    }
    save_to(&path, &entries)
}

#[cfg(unix)]
fn restrict_directory(path: &Path) -> Result<(), &'static str> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
        .map_err(|_| "Could not restrict the remembered SSH users directory.")
}

#[cfg(not(unix))]
fn restrict_directory(_: &Path) -> Result<(), &'static str> {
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
fn restrict_path(path: &Path) -> Result<(), &'static str> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .map_err(|_| "Could not restrict remembered SSH users metadata.")
}

#[cfg(not(unix))]
fn restrict_path(_: &Path) -> Result<(), &'static str> {
    Ok(())
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> Result<(), &'static str> {
    fs::File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|_| "Could not flush the remembered SSH users directory.")
}

#[cfg(not(unix))]
fn sync_directory(_: &Path) -> Result<(), &'static str> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint(address: &str, port: u16) -> Endpoint {
        Endpoint::new(address, port).unwrap()
    }

    #[test]
    fn save_load_and_lookup_require_exact_host_id_and_endpoint() {
        let dir = tempfile::tempdir().unwrap();
        let store_dir = dir.path().join("restricted");
        let path = store_dir.join("ssh_remembered_users.json");

        let ep = endpoint("PROD.EXAMPLE.TEST", 2222);
        let mut entries = Vec::new();
        upsert_in(
            &mut entries,
            RememberedUser {
                host_id: "host-1".into(),
                address: ep.address().into(),
                port: ep.port(),
                username: "deploy".into(),
            },
        )
        .unwrap();
        save_to(&path, &entries).unwrap();

        let loaded = load_from(&path);
        assert_eq!(lookup_in(&loaded, "host-1", &ep).as_deref(), Some("deploy"));
        assert_eq!(lookup_in(&loaded, "host-2", &ep), None);
        assert_eq!(
            lookup_in(&loaded, "host-1", &endpoint("other.example.test", 2222)),
            None
        );
        assert_eq!(
            lookup_in(&loaded, "host-1", &endpoint("prod.example.test", 22)),
            None
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = fs::metadata(&store_dir).unwrap().permissions().mode() & 0o777;
            let file_mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(file_mode, 0o600);
        }
    }

    #[test]
    fn account_switch_and_opt_out_survive_reload_without_enabling_restore_login() {
        use crate::ssh_ui::plan_initial_login;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("users.json");
        let ep = endpoint("server.example.test", 2222);
        let reload = || lookup_in(&load_from(&path), "saved", &ep);
        assert!(!plan_initial_login(true, true, reload(), false).auto_connect);

        for user in ["operator", "deploy"] {
            let mut entries = load_from(&path);
            upsert_in(
                &mut entries,
                RememberedUser {
                    host_id: "saved".into(),
                    address: ep.address().into(),
                    port: ep.port(),
                    username: user.into(),
                },
            )
            .unwrap();
            save_to(&path, &entries).unwrap();
            let selected = plan_initial_login(true, true, reload(), false);
            assert_eq!(selected.username, user);
            assert!(selected.auto_connect && selected.remember_username);
            let retry = plan_initial_login(false, true, reload(), false);
            assert_eq!(retry.username, user);
            assert!(!retry.auto_connect);
            let restored = plan_initial_login(false, false, reload(), false);
            assert!(restored.username.is_empty() && !restored.auto_connect);
        }

        let mut entries = load_from(&path);
        assert_eq!(entries.len(), 1);
        assert!(remove_in(&mut entries, "saved"));
        save_to(&path, &entries).unwrap();
        assert_eq!(reload(), None);
        assert!(!plan_initial_login(true, true, reload(), false).auto_connect);
    }

    #[test]
    fn rejects_secret_fields_and_invalid_metadata() {
        for field in ["password", "passphrase", "secret", "private_key"] {
            let payload = format!(
                r#"[{{"host_id":"host-1","address":"10.0.0.1","port":22,"username":"ops","{field}":"nope"}}]"#
            );
            assert!(serde_json::from_str::<Vec<RememberedUser>>(&payload).is_err());
        }

        for invalid in [
            RememberedUser {
                host_id: "".into(),
                address: "10.0.0.1".into(),
                port: 22,
                username: "ops".into(),
            },
            RememberedUser {
                host_id: "bad\nid".into(),
                address: "10.0.0.1".into(),
                port: 22,
                username: "ops".into(),
            },
            RememberedUser {
                host_id: "host-1".into(),
                address: "https://10.0.0.1".into(),
                port: 22,
                username: "ops".into(),
            },
            RememberedUser {
                host_id: "host-1".into(),
                address: "10.0.0.1".into(),
                port: 0,
                username: "ops".into(),
            },
            RememberedUser {
                host_id: "host-1".into(),
                address: "10.0.0.1".into(),
                port: 22,
                username: "ops;rm -rf /".into(),
            },
        ] {
            assert!(invalid.validated().is_err());
        }
    }

    #[test]
    fn upsert_replaces_by_host_id_enforces_cap_and_remove_forgets_only_target() {
        let mut entries = Vec::new();
        for index in 0..MAX_ENTRIES {
            upsert_in(
                &mut entries,
                RememberedUser {
                    host_id: format!("host-{index}"),
                    address: "10.0.0.1".into(),
                    port: 22,
                    username: "ops".into(),
                },
            )
            .unwrap();
        }
        assert_eq!(entries.len(), MAX_ENTRIES);

        // Adding one more evicts the oldest entry.
        upsert_in(
            &mut entries,
            RememberedUser {
                host_id: "host-extra".into(),
                address: "10.0.0.2".into(),
                port: 22,
                username: "admin".into(),
            },
        )
        .unwrap();
        assert_eq!(entries.len(), MAX_ENTRIES);
        assert_eq!(
            lookup_in(&entries, "host-0", &endpoint("10.0.0.1", 22)),
            None
        );

        // Updating an existing host_id replaces its endpoint and username.
        upsert_in(
            &mut entries,
            RememberedUser {
                host_id: "host-extra".into(),
                address: "10.0.0.3".into(),
                port: 2222,
                username: "deploy".into(),
            },
        )
        .unwrap();
        assert_eq!(
            lookup_in(&entries, "host-extra", &endpoint("10.0.0.3", 2222)).as_deref(),
            Some("deploy")
        );
        assert_eq!(
            lookup_in(&entries, "host-extra", &endpoint("10.0.0.2", 22)),
            None
        );

        assert!(remove_in(&mut entries, "host-extra"));
        assert!(!remove_in(&mut entries, "host-extra"));
        assert_eq!(
            lookup_in(&entries, "host-1", &endpoint("10.0.0.1", 22)).as_deref(),
            Some("ops")
        );
    }
}
