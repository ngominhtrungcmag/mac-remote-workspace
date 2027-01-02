//! Saved loopback tunnel metadata only. No listeners, credentials or trust
//! decisions are persisted; every start revalidates the inventory snapshot.
use crate::home::{Host, Protocol};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::Duration,
};
use workspace_core::{
    rdp::CertificateFingerprint,
    ssh::{Endpoint, validate_user},
    tunnel::{ForwardTarget, LocalForward, ProxyJumpChain},
};

const MAX_ROWS: usize = 100;
const MAX_PAYLOAD: usize = 8192;
const MAX_DATABASE_BYTES: u64 = 4 * 1024 * 1024;
const APP_ID: i64 = 0x4d525754;
const STORAGE: &str =
    "Could not read or save tunnel rules. Reload when local storage is available.";
const CHANGED: &str =
    "The saved SSH host or route changed. Review the current host and create a new tunnel rule.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SavedTunnel {
    pub mode: ForwardMode,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub local_port: u16,
    pub target_host: String,
    pub target_port: u16,
    pub scope: Scope,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(super) enum ForwardMode {
    Local,
    Dynamic,
    Remote,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) enum Scope {
    Direct,
    Saved {
        host_id: String,
        revision: i64,
        environment: String,
        route: Option<String>,
        identity_path_digest: Option<String>,
    },
}

fn checked_name(value: &str) -> bool {
    !value.is_empty()
        && value.trim() == value
        && value.len() <= 120
        && !value.chars().any(char::is_control)
}

fn same_endpoint(a: &Endpoint, b: &Endpoint) -> bool {
    let canonical = |endpoint: &Endpoint| {
        endpoint
            .address()
            .parse::<std::net::IpAddr>()
            .map(|ip| ip.to_canonical().to_string())
            .unwrap_or_else(|_| endpoint.address().to_owned())
    };
    a.port() == b.port() && canonical(a) == canonical(b)
}

fn route_scope(
    hosts: &[Host],
    id: Option<&str>,
    endpoint: &Endpoint,
    user: &str,
) -> Result<Scope, &'static str> {
    let matched = |host: &&Host| {
        host.profile.protocol == Protocol::Ssh
            && Endpoint::new(&host.profile.address, host.profile.port)
                .is_ok_and(|saved| saved == *endpoint)
    };
    if let Some(id) = id {
        let host = hosts
            .iter()
            .filter(matched)
            .find(|host| host.id == id)
            .ok_or(CHANGED)?;
        let route = host
            .options
            .proxy_jump
            .as_deref()
            .map(|spec| {
                let chain = ProxyJumpChain::parse(spec, user)?;
                let mut hops = Vec::new();
                for hop in chain.hops() {
                    let endpoint = Endpoint::new(&hop.host, hop.port)?;
                    if hops
                        .iter()
                        .any(|previous| same_endpoint(previous, &endpoint))
                    {
                        return Err("ProxyJump route repeats an endpoint.");
                    }
                    hops.push(endpoint);
                }
                if hops.iter().any(|hop| same_endpoint(hop, endpoint)) {
                    return Err("ProxyJump route repeats the destination.");
                }
                Ok::<String, &'static str>(
                    chain
                        .hops()
                        .iter()
                        .map(|hop| crate::route::machine(&hop.user, &hop.host, hop.port))
                        .collect::<Vec<_>>()
                        .join(","),
                )
            })
            .transpose()?;
        let identity_path_digest = host
            .options
            .identity_path
            .as_ref()
            .map(|path| {
                path.to_str()
                    .map(|path| CertificateFingerprint::sha256(path.as_bytes()).hex())
                    .ok_or(CHANGED)
            })
            .transpose()?;
        Ok(Scope::Saved {
            host_id: host.id.clone(),
            revision: host.revision,
            environment: host.profile.environment.label().to_owned(),
            route,
            identity_path_digest,
        })
    } else if hosts.iter().any(|host| {
        host.profile.protocol == Protocol::Ssh
            && Endpoint::new(&host.profile.address, host.profile.port)
                .is_ok_and(|saved| same_endpoint(&saved, endpoint))
    }) {
        // Do not inherit a saved profile's account/route merely by matching an address.
        Err("Open the intended saved SSH host from the host inventory before saving a tunnel.")
    } else {
        Ok(Scope::Direct)
    }
}

impl SavedTunnel {
    pub(super) fn capture(
        name: &str,
        bound_id: Option<&str>,
        endpoint: &Endpoint,
        user: &str,
        forward: &LocalForward,
        hosts: &[Host],
    ) -> Result<Self, &'static str> {
        let profile = Self {
            mode: ForwardMode::Local,
            name: name.to_owned(),
            host: endpoint.address().to_owned(),
            port: endpoint.port(),
            user: user.to_owned(),
            local_port: forward.local_port,
            target_host: forward.target.host.clone(),
            target_port: forward.target.port,
            scope: route_scope(hosts, bound_id, endpoint, user)?,
        };
        profile.validate()?;
        Ok(profile)
    }

    pub(super) fn validate(&self) -> Result<(), &'static str> {
        if !checked_name(&self.name) {
            return Err("Enter a tunnel rule name (1–120 bytes).");
        }
        let endpoint = Endpoint::new(&self.host, self.port)?;
        if endpoint.address() != self.host {
            return Err(STORAGE);
        }
        validate_user(&self.user)?;
        if self.forward()?.target.host != self.target_host {
            return Err(STORAGE);
        }
        if let Scope::Saved {
            host_id,
            revision,
            environment,
            route,
            identity_path_digest,
        } = &self.scope
        {
            if !checked_name(host_id)
                || *revision <= 0
                || !matches!(
                    environment.as_str(),
                    "Development" | "Staging" | "Production"
                )
            {
                return Err(STORAGE);
            }
            if let Some(digest) = identity_path_digest
                && (digest.len() != 64
                    || !digest
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
            {
                return Err(STORAGE);
            }
            if let Some(route) = route {
                ProxyJumpChain::parse(route, &self.user)?;
            }
        }
        Ok(())
    }

    pub(super) fn forward(&self) -> Result<LocalForward, &'static str> {
        if self.mode != ForwardMode::Local {
            return Err("Dynamic and remote forwarding are unavailable.");
        }
        LocalForward::new(
            self.local_port,
            ForwardTarget::new(&self.target_host, self.target_port)?,
        )
    }

    pub(super) fn host_id(&self) -> Option<&str> {
        match &self.scope {
            Scope::Direct => None,
            Scope::Saved { host_id, .. } => Some(host_id),
        }
    }

    pub(super) fn validate_current(&self, hosts: &[Host]) -> Result<(), &'static str> {
        self.validate()?;
        let endpoint = Endpoint::new(&self.host, self.port)?;
        if route_scope(hosts, self.host_id(), &endpoint, &self.user)? != self.scope {
            return Err(CHANGED);
        }
        Ok(())
    }

    pub(super) fn route_label(&self) -> String {
        match &self.scope {
            Scope::Direct => "Direct".to_owned(),
            Scope::Saved {
                environment, route, ..
            } => format!("{environment} · {}", route.as_deref().unwrap_or("Direct")),
        }
    }
}

fn path() -> Result<PathBuf, &'static str> {
    dirs::data_local_dir()
        .map(|base| {
            base.join("Mac Remote Workspace Rust")
                .join("tunnel_rules.sqlite3")
        })
        .ok_or(STORAGE)
}

fn private_item(path: &Path, directory: bool) -> Result<(), &'static str> {
    let metadata = fs::symlink_metadata(path).map_err(|_| STORAGE)?;
    if metadata.mode() & 0o077 != 0
        || (directory && !metadata.is_dir())
        || (!directory
            && (!metadata.is_file()
                || metadata.nlink() != 1
                || metadata.len() > MAX_DATABASE_BYTES))
    {
        return Err(STORAGE);
    }
    Ok(())
}

fn connection(path: &Path) -> Result<Connection, &'static str> {
    let parent = path.parent().ok_or(STORAGE)?;
    let mut builder = fs::DirBuilder::new();
    builder
        .recursive(true)
        .mode(0o700)
        .create(parent)
        .map_err(|_| STORAGE)?;
    private_item(parent, true)?;
    if let Err(error) = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
        && error.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(STORAGE);
    }
    private_item(path, false)?;
    let canonical = parent
        .canonicalize()
        .map_err(|_| STORAGE)?
        .join(path.file_name().ok_or(STORAGE)?);
    let mut connection = Connection::open_with_flags(
        canonical,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|_| STORAGE)?;
    connection
        .busy_timeout(Duration::from_secs(2))
        .map_err(|_| STORAGE)?;
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| STORAGE)?;
    let app_id: i64 = tx
        .pragma_query_value(None, "application_id", |row| row.get(0))
        .map_err(|_| STORAGE)?;
    let version: i64 = tx
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|_| STORAGE)?;
    if app_id == 0 && version == 0 {
        let tables: i64 = tx
            .query_row("SELECT count(*) FROM sqlite_master", [], |row| row.get(0))
            .map_err(|_| STORAGE)?;
        if tables != 0 {
            return Err(STORAGE);
        }
        tx.execute_batch("CREATE TABLE tunnel_rules(local_port INTEGER PRIMARY KEY, payload TEXT NOT NULL CHECK(length(payload) <= 8192));").map_err(|_| STORAGE)?;
        tx.pragma_update(None, "application_id", APP_ID)
            .map_err(|_| STORAGE)?;
        tx.pragma_update(None, "user_version", 1)
            .map_err(|_| STORAGE)?;
    } else if app_id != APP_ID || version != 1 {
        return Err(STORAGE);
    }
    tx.commit().map_err(|_| STORAGE)?;
    Ok(connection)
}

fn encoded(profile: &SavedTunnel) -> Result<String, &'static str> {
    profile.validate()?;
    let payload = serde_json::to_string(profile).map_err(|_| STORAGE)?;
    if payload.len() > MAX_PAYLOAD {
        return Err(STORAGE);
    }
    Ok(payload)
}

fn decoded(port: u16, payload: &str) -> Result<SavedTunnel, &'static str> {
    if payload.len() > MAX_PAYLOAD || !payload.starts_with('{') {
        return Err(STORAGE);
    }
    let profile: SavedTunnel = serde_json::from_str(payload).map_err(|_| STORAGE)?;
    if profile.local_port != port {
        return Err(STORAGE);
    }
    profile.validate()?;
    // Reject positional forms/unknown fields or alternate persisted encodings.
    if encoded(&profile)? != payload {
        return Err(STORAGE);
    }
    Ok(profile)
}

fn load_from(path: &Path) -> Result<Vec<SavedTunnel>, &'static str> {
    let conn = connection(path)?;
    let mut stmt = conn
        .prepare("SELECT local_port, length(CAST(payload AS BLOB)), payload FROM tunnel_rules ORDER BY local_port LIMIT 101")
        .map_err(|_| STORAGE)?;
    let mut rows = stmt.query([]).map_err(|_| STORAGE)?;
    let mut result = Vec::new();
    while let Some(row) = rows.next().map_err(|_| STORAGE)? {
        if result.len() == MAX_ROWS {
            return Err(STORAGE);
        }
        let size: i64 = row.get(1).map_err(|_| STORAGE)?;
        if !(0..=MAX_PAYLOAD as i64).contains(&size) {
            return Err(STORAGE);
        }
        result.push(decoded(
            row.get(0).map_err(|_| STORAGE)?,
            &row.get::<_, String>(2).map_err(|_| STORAGE)?,
        )?);
    }
    Ok(result)
}

fn insert_at(path: &Path, profile: &SavedTunnel) -> Result<(), &'static str> {
    let payload = encoded(profile)?;
    let mut conn = connection(path)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| STORAGE)?;
    let count: i64 = tx
        .query_row("SELECT count(*) FROM tunnel_rules", [], |row| row.get(0))
        .map_err(|_| STORAGE)?;
    if count >= MAX_ROWS as i64 {
        return Err("Too many saved tunnel rules.");
    }
    let changed = tx
        .execute(
            "INSERT OR IGNORE INTO tunnel_rules(local_port,payload) VALUES(?1,?2)",
            params![profile.local_port, payload],
        )
        .map_err(|_| STORAGE)?;
    if changed != 1 {
        return Err("This loopback port already has a saved rule.");
    }
    tx.commit().map_err(|_| STORAGE)
}

fn remove_at(path: &Path, profile: &SavedTunnel) -> Result<(), &'static str> {
    let conn = connection(path)?;
    if conn
        .execute(
            "DELETE FROM tunnel_rules WHERE local_port=?1 AND payload=?2",
            params![profile.local_port, encoded(profile)?],
        )
        .map_err(|_| STORAGE)?
        != 1
    {
        return Err("The saved tunnel was changed or removed in another window. Reload rules.");
    }
    Ok(())
}

pub(super) fn load() -> Result<Vec<SavedTunnel>, &'static str> {
    load_from(&path()?)
}
pub(super) fn insert(profile: &SavedTunnel) -> Result<(), &'static str> {
    let path = path()?;
    load_from(&path)?; // malformed existing metadata must not be hidden by a new row
    insert_at(&path, profile)
}
pub(super) fn remove(profile: &SavedTunnel) -> Result<(), &'static str> {
    remove_at(&path()?, profile)
}
pub(super) fn verify_saved(profile: &SavedTunnel) -> Result<(), &'static str> {
    if load()?.contains(profile) {
        Ok(())
    } else {
        Err("The saved tunnel was changed or removed. Reload rules.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::home::{Environment, Profile};
    use std::os::unix::fs::PermissionsExt;

    fn host(id: &str, route: &str) -> Host {
        let mut host = Host {
            id: id.into(),
            revision: 1,
            favorite: false,
            profile: Profile {
                name: id.into(),
                address: "shared.example.test".into(),
                port: 22,
                protocol: Protocol::Ssh,
                environment: Environment::Development,
                tags: String::new(),
            },
            options: Default::default(),
        };
        host.options.proxy_jump = Some(route.into());
        host.options.identity_path = Some(PathBuf::from("/fixture/key-path"));
        host
    }

    fn profile(hosts: &[Host], id: Option<&str>, port: u16) -> SavedTunnel {
        SavedTunnel::capture(
            "Fixture rule",
            id,
            &Endpoint::new("shared.example.test", 22).unwrap(),
            "qa",
            &LocalForward::new(port, ForwardTarget::new("db.example.test", 5432).unwrap()).unwrap(),
            hosts,
        )
        .unwrap()
    }

    fn fixture_storage() -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let path = temp.path().join("rules.sqlite3");
        (temp, path)
    }

    #[test]
    fn persistent_rules_reopen_metadata_only_and_port_collision_is_rejected() {
        let (_temp, path) = fixture_storage();
        let hosts = vec![host("a", "bastion.example.test")];
        let rule = profile(&hosts, Some("a"), 15432);
        insert_at(&path, &rule).unwrap();
        assert_eq!(load_from(&path).unwrap(), vec![rule.clone()]);
        assert!(insert_at(&path, &profile(&hosts, Some("a"), 15432)).is_err());
        let text = encoded(&rule).unwrap();
        assert!(!text.contains("fixture/key-path"));
        assert!(!text.contains("password"));
        assert!(!text.contains("running"));
        assert!(!text.contains("trusted"));
        assert!(text.contains("qa@bastion.example.test:22"));
        remove_at(&path, &rule).unwrap();
        assert!(load_from(&path).unwrap().is_empty());
    }

    #[test]
    fn precise_saved_account_and_route_are_bound_to_snapshot() {
        let hosts = vec![host("a", "a.example.test"), host("b", "b.example.test")];
        let first = profile(&hosts, Some("a"), 15432);
        let second = profile(&hosts, Some("b"), 15433);
        assert_ne!(first.scope, second.scope);
        assert!(first.validate_current(&hosts).is_ok());
        assert!(first.validate_current(&hosts[1..]).is_err());
        let mut changed = hosts.clone();
        changed[0].options.proxy_jump = Some("other.example.test".into());
        assert!(first.validate_current(&changed).is_err());
        changed = hosts.clone();
        changed[0].options.identity_path = Some(PathBuf::from("/different/fixture"));
        assert!(first.validate_current(&changed).is_err());
        changed = hosts.clone();
        changed[0].revision += 1;
        assert!(first.validate_current(&changed).is_err());
        let mut altered = first.clone();
        altered.user = "other".into();
        assert!(altered.validate_current(&hosts).is_err());
    }

    #[test]
    fn direct_rule_never_implicitly_inherits_saved_host_route() {
        let direct = profile(&[], None, 15432);
        assert!(direct.validate_current(&[]).is_ok());
        assert!(
            direct
                .validate_current(&[host("a", "bastion.example.test")])
                .is_err()
        );
        let mut changed = host("a", "shared.example.test");
        assert!(
            route_scope(
                &[changed.clone()],
                Some("a"),
                &Endpoint::new("shared.example.test", 22).unwrap(),
                "qa"
            )
            .is_err()
        );
        changed.options.proxy_jump = Some("bastion.example.test,bastion.example.test".into());
        assert!(
            route_scope(
                &[changed],
                Some("a"),
                &Endpoint::new("shared.example.test", 22).unwrap(),
                "qa"
            )
            .is_err()
        );
    }

    #[test]
    fn stale_delete_and_noncanonical_or_unknown_metadata_fail_closed() {
        let (_temp, path) = fixture_storage();
        let rule = profile(&[], None, 15432);
        insert_at(&path, &rule).unwrap();
        let mut changed = rule.clone();
        changed.name = "Changed rule".into();
        assert!(remove_at(&path, &changed).is_err());
        let payload = encoded(&rule).unwrap();
        let extra = payload.replacen('{', "{\"password\":\"fixture\",", 1);
        assert!(decoded(rule.local_port, &extra).is_err());
        assert!(decoded(rule.local_port + 1, &payload).is_err());
        assert!(decoded(rule.local_port, "[]").is_err());
        for mode in [ForwardMode::Dynamic, ForwardMode::Remote] {
            let mut unsupported = rule.clone();
            unsupported.mode = mode;
            assert!(unsupported.forward().is_err());
            assert!(insert_at(&path, &unsupported).is_err());
        }
        assert_eq!(load_from(&path).unwrap(), vec![rule]);
    }

    #[test]
    fn symlink_and_world_readable_database_rejected() {
        let (_temp, path) = fixture_storage();
        let rule = profile(&[], None, 15432);
        insert_at(&path, &rule).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(load_from(&path).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let alias = path.with_file_name("alias.sqlite3");
        std::os::unix::fs::symlink(&path, &alias).unwrap();
        assert!(load_from(&alias).is_err());
    }
}
