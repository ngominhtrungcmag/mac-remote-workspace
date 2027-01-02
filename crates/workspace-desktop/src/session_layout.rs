//! Private, disconnected saved-SSH layout. Recent connections remain a separate
//! four-field history format; no live terminal state or credentials belong here.
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

use crate::{
    home::{Host, Protocol},
    panes::{Axis, Panes},
    session_persistence::{MAX_SESSIONS, SessionMetadata},
    terminal_ui::{Session, Tabs},
};
use workspace_core::tunnel::ProxyJumpChain;

const VERSION: u32 = 1;
const MAX_BYTES: u64 = 512 * 1024;
const MAX_SLOT: u32 = (MAX_SESSIONS as u32) * 2;
const INVALID: &str = "The saved terminal layout has an invalid or unsupported format.";
type Slot = u32;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LayoutTab {
    pub slot: Slot,
    pub session: SessionMetadata,
    pub profile_id: String,
    pub revision: i64,
    pub environment: String,
    pub proxy_jump: Option<String>,
    pub pinned: bool,
}

impl LayoutTab {
    fn from_session(slot: Slot, session: &Session, pinned: bool) -> Option<Self> {
        let host = session.retry_host.as_ref()?;
        if host.revision <= 0 || host.profile.protocol != Protocol::Ssh {
            return None;
        }
        Some(Self {
            slot,
            session: SessionMetadata {
                label: host.profile.name.clone(),
                address: host.profile.address.clone(),
                port: host.profile.port,
                user: session.ssh_user.clone()?,
            },
            profile_id: host.id.clone(),
            revision: host.revision,
            environment: host.profile.environment.label().into(),
            proxy_jump: host.options.proxy_jump.clone(),
            pinned,
        })
    }

    /// Never fall back to a matching address or another account/profile.
    pub(super) fn matching_host<'a>(&self, hosts: &'a [Host]) -> Option<&'a Host> {
        hosts.iter().find(|host| {
            host.id == self.profile_id
                && host.revision == self.revision
                && host.profile.protocol == Protocol::Ssh
                && host.profile.address == self.session.address
                && host.profile.port == self.session.port
                && host.profile.environment.label() == self.environment
                && host.options.proxy_jump == self.proxy_jump
        })
    }

    fn validate(&mut self) -> Result<(), &'static str> {
        self.session = self.session.validated()?;
        let valid_id = self.profile_id.len() == 36
            && self.profile_id.bytes().enumerate().all(|(index, byte)| {
                if matches!(index, 8 | 13 | 18 | 23) {
                    byte == b'-'
                } else {
                    byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()
                }
            });
        if self.slot == 0
            || self.slot > MAX_SLOT
            || !valid_id
            || self.revision <= 0
            || self.session.user.is_empty()
            || !matches!(
                self.environment.as_str(),
                "Development" | "Staging" | "Production"
            )
        {
            return Err(INVALID);
        }
        if let Some(route) = &self.proxy_jump
            && (route.len() > 2048
                || route.chars().any(char::is_control)
                || ProxyJumpChain::parse(route, &self.session.user).is_err())
        {
            return Err(INVALID);
        }
        Ok(())
    }
}

/// Recheck the profile from the fresh inventory, not the UI's cached list.
#[cfg(any(test, target_os = "macos", target_os = "linux"))]
pub(super) fn guarded_inventory(
    expected: Option<&Host>,
    hosts: Result<Vec<Host>, &'static str>,
) -> Result<Vec<Host>, &'static str> {
    let hosts = hosts?;
    if let Some(expected) = expected
        && !hosts.iter().any(|host| {
            host.id == expected.id
                && host.revision == expected.revision
                && host.profile == expected.profile
                && host.options == expected.options
        })
    {
        return Err(
            "The saved layout profile changed. Cancel and reopen it from Hosts before connecting.",
        );
    }
    Ok(hosts)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LayoutSplit {
    pub first: Slot,
    pub second: Slot,
    pub side_by_side: bool,
    pub first_permille: u16,
}

impl LayoutSplit {
    fn axis(self) -> Axis {
        if self.side_by_side {
            Axis::Horizontal
        } else {
            Axis::Vertical
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Layout {
    schema_version: u32,
    tabs: Vec<LayoutTab>,
    split: Option<LayoutSplit>,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            schema_version: VERSION,
            tabs: Vec::new(),
            split: None,
        }
    }
}

impl Layout {
    fn validate(&mut self) -> Result<(), &'static str> {
        if self.schema_version != VERSION || self.tabs.len() > MAX_SESSIONS {
            return Err(INVALID);
        }
        let mut seen = HashSet::new();
        let mut unpinned = false;
        for tab in &mut self.tabs {
            tab.validate()?;
            if !seen.insert(tab.slot) || (unpinned && tab.pinned) {
                return Err(INVALID);
            }
            unpinned |= !tab.pinned;
        }
        if let Some(pair) = self.split
            && (pair.first == pair.second
                || !seen.contains(&pair.first)
                || !seen.contains(&pair.second)
                || !(200..=800).contains(&pair.first_permille))
        {
            return Err(INVALID);
        }
        Ok(())
    }

    fn decode(bytes: &[u8]) -> Result<Self, &'static str> {
        // Serde structs also accept positional arrays; require named objects
        // at every object boundary. Re-decode with the strict derived schema
        // so duplicate fields and unknown fields are rejected.
        let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        let rows = value
            .get("tabs")
            .and_then(serde_json::Value::as_array)
            .ok_or(INVALID)?;
        if !value.is_object()
            || rows.iter().any(|tab| {
                !tab.is_object() || !tab.get("session").is_some_and(serde_json::Value::is_object)
            })
            || !value
                .get("split")
                .is_some_and(|split| split.is_null() || split.is_object())
        {
            return Err(INVALID);
        }
        let mut layout: Self = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        layout.validate()?;
        Ok(layout)
    }

    fn load(path: &Path) -> Result<Self, &'static str> {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_file() && metadata.len() <= MAX_BYTES => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            _ => return Err(INVALID),
        };
        if !private_file(&metadata)
            || !path.parent().is_some_and(|parent| {
                fs::symlink_metadata(parent)
                    .is_ok_and(|info| info.is_dir() && private_directory(&info))
            })
        {
            return Err(INVALID);
        }
        let file = fs::File::open(path).map_err(|_| INVALID)?;
        if !file
            .metadata()
            .is_ok_and(|info| info.is_file() && private_file(&info))
        {
            return Err(INVALID);
        }
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| INVALID)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(INVALID);
        }
        Self::decode(&bytes)
    }

    fn save(&self, path: &Path) -> Result<(), &'static str> {
        let mut validated = self.clone();
        validated.validate()?;
        let bytes = serde_json::to_vec(&validated).map_err(|_| INVALID)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(INVALID);
        }
        let error = "Could not save the disconnected terminal layout.";
        let parent = path.parent().ok_or(error)?;
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(parent).map_err(|_| error)?;
        if !fs::symlink_metadata(parent).is_ok_and(|m| m.is_dir() && private_directory(&m)) {
            return Err(error);
        }
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_file() && private_file(&metadata) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(error),
        }
        Self::load(path)?;
        let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|_| error)?;
        file.write_all(&bytes).map_err(|_| error)?;
        file.as_file().sync_all().map_err(|_| error)?;
        file.persist(path).map_err(|_| error)?;
        #[cfg(unix)]
        fs::File::open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(|_| error)?;
        Ok(())
    }
}

#[cfg(unix)]
fn private_directory(info: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    info.mode() & 0o077 == 0
}

#[cfg(unix)]
fn private_file(info: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    private_directory(info) && info.nlink() == 1
}

#[cfg(not(unix))]
fn private_directory(_: &fs::Metadata) -> bool {
    true
}
#[cfg(not(unix))]
fn private_file(_: &fs::Metadata) -> bool {
    true
}

fn path() -> Option<PathBuf> {
    dirs::data_local_dir().map(|dir| {
        dir.join("Mac Remote Workspace Rust")
            .join("terminal_layout.json")
    })
}

/// A loaded document has no PTYs. This runtime-only mapping is populated
/// exclusively after the user starts a new SSH connection for a saved row.
#[derive(Default)]
pub(super) struct RestoreLayout {
    saved: Layout,
    attached: HashMap<Slot, u64>,
    pub error: Option<&'static str>,
}

impl RestoreLayout {
    pub(super) fn load() -> Self {
        let result = path().ok_or(INVALID).and_then(|path| Layout::load(&path));
        match result {
            Ok(saved) => Self {
                saved,
                ..Self::default()
            },
            Err(error) => Self {
                error: Some(error),
                ..Self::default()
            },
        }
    }

    pub(super) fn pending(&self) -> impl Iterator<Item = &LayoutTab> {
        self.saved
            .tabs
            .iter()
            .filter(|tab| !self.attached.contains_key(&tab.slot))
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(super) fn pending_slot(&self, slot: Slot) -> Option<&LayoutTab> {
        self.pending().find(|tab| tab.slot == slot)
    }

    pub(super) fn pending_split(&self) -> Option<LayoutSplit> {
        self.saved.split.filter(|pair| {
            !self.attached.contains_key(&pair.first) || !self.attached.contains_key(&pair.second)
        })
    }

    pub(super) fn discard(&mut self, slot: Slot) {
        if self.attached.contains_key(&slot) {
            return;
        }
        self.saved.tabs.retain(|tab| tab.slot != slot);
        if self
            .saved
            .split
            .is_some_and(|pair| pair.first == slot || pair.second == slot)
        {
            self.saved.split = None;
        }
    }

    pub(super) fn closed(&mut self, id: u64) {
        if let Some(slot) = self
            .attached
            .iter()
            .find_map(|(&slot, &tab)| (tab == id).then_some(slot))
        {
            self.attached.remove(&slot);
            self.discard(slot);
        }
    }

    /// Restore only this new tab's placement. Existing user-created splits
    /// and the currently focused terminal are never overridden.
    pub(super) fn attach<T>(&mut self, slot: Slot, id: u64, tabs: &mut Tabs<T>, panes: &mut Panes) {
        let Some(index) = self
            .saved
            .tabs
            .iter()
            .position(|tab| tab.slot == slot && !self.attached.contains_key(&slot))
        else {
            return;
        };
        let pinned = self.saved.tabs[index].pinned;
        let before = self.saved.tabs[index + 1..]
            .iter()
            .filter(|tab| tab.pinned == pinned)
            .find_map(|tab| {
                self.attached
                    .get(&tab.slot)
                    .copied()
                    .filter(|peer| tabs.is_pinned(*peer) == pinned)
            });
        tabs.place_restored(id, pinned, before);
        self.attached.insert(slot, id);
        if let Some(pair) = self.saved.split
            && (slot == pair.first || slot == pair.second)
            && let (Some(&first), Some(&second)) = (
                self.attached.get(&pair.first),
                self.attached.get(&pair.second),
            )
            && tabs.get(first).is_some()
            && tabs.get(second).is_some()
            && panes.any_pair().is_none()
        {
            panes.restore_pair(
                first,
                second,
                pair.axis(),
                f32::from(pair.first_permille) / 1000.,
            );
        }
    }

    pub(super) fn save(&self, tabs: &Tabs<Session>, panes: &Panes) -> Result<(), &'static str> {
        // Do not destroy a corrupt/future-version file merely by quitting.
        if self.error.is_some() {
            return Err(INVALID);
        }
        self.snapshot(tabs, panes)?.save(&path().ok_or(INVALID)?)
    }

    fn snapshot(&self, tabs: &Tabs<Session>, panes: &Panes) -> Result<Layout, &'static str> {
        self.snapshot_rows(
            tabs.iter().filter_map(|(id, session)| {
                LayoutTab::from_session(1, session, tabs.is_pinned(id)).map(|tab| (id, tab))
            }),
            panes.any_pair(),
        )
    }

    fn snapshot_rows(
        &self,
        live: impl Iterator<Item = (u64, LayoutTab)>,
        pair: Option<(u64, u64, Axis, f32)>,
    ) -> Result<Layout, &'static str> {
        let mut snapshot = Layout::default();
        let mut used: HashSet<Slot> = self.saved.tabs.iter().map(|tab| tab.slot).collect();
        let mut live_slots = HashMap::new();
        for (id, mut tab) in live {
            let slot = self
                .attached
                .iter()
                .find_map(|(&slot, &tab)| (tab == id).then_some(slot))
                .or_else(|| (1..=MAX_SLOT).find(|slot| !used.contains(slot)))
                .ok_or(INVALID)?;
            tab.slot = slot;
            used.insert(slot);
            live_slots.insert(id, slot);
            snapshot.tabs.push(tab);
        }
        // Retain pending rows in their saved pin group, before the next saved
        // live neighbour if one still exists. Keep actual live tab order.
        for (index, pending) in self.saved.tabs.iter().enumerate() {
            if self.attached.contains_key(&pending.slot) {
                continue;
            }
            let before = self.saved.tabs[index + 1..]
                .iter()
                .filter(|tab| tab.pinned == pending.pinned)
                .find_map(|tab| {
                    snapshot
                        .tabs
                        .iter()
                        .position(|row| row.slot == tab.slot && row.pinned == pending.pinned)
                });
            let destination = before.unwrap_or_else(|| {
                if pending.pinned {
                    snapshot
                        .tabs
                        .iter()
                        .position(|tab| !tab.pinned)
                        .unwrap_or(snapshot.tabs.len())
                } else {
                    snapshot.tabs.len()
                }
            });
            snapshot.tabs.insert(destination, pending.clone());
        }
        snapshot.split = if let Some((first, second, axis, ratio)) = pair {
            live_slots
                .get(&first)
                .zip(live_slots.get(&second))
                .map(|(&first, &second)| LayoutSplit {
                    first,
                    second,
                    side_by_side: axis == Axis::Horizontal,
                    first_permille: (ratio * 1000.).round() as u16,
                })
        } else {
            self.pending_split().filter(|pair| {
                snapshot.tabs.iter().any(|tab| tab.slot == pair.first)
                    && snapshot.tabs.iter().any(|tab| tab.slot == pair.second)
            })
        };
        snapshot.validate()?;
        Ok(snapshot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::home::{ConnectionOptions, Environment, Profile};

    const PROFILE: &str = "12345678-1234-4234-8234-1234567890ab";

    fn row(slot: Slot, pinned: bool) -> LayoutTab {
        LayoutTab {
            slot,
            session: SessionMetadata {
                label: "Synthetic".into(),
                address: "synthetic.example.test".into(),
                port: 2222,
                user: "operator".into(),
            },
            profile_id: PROFILE.into(),
            revision: 2,
            environment: "Production".into(),
            proxy_jump: Some("gateway.example.test:22".into()),
            pinned,
        }
    }

    fn layout() -> Layout {
        Layout {
            schema_version: VERSION,
            // Two duplicates are distinct slots, not endpoint-deduplicated history.
            tabs: vec![row(1, true), row(2, true), row(3, false)],
            split: Some(LayoutSplit {
                first: 1,
                second: 3,
                side_by_side: false,
                first_permille: 650,
            }),
        }
    }

    #[test]
    fn versioned_layout_round_trips_order_pins_profiles_and_split() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("private/terminal_layout.json");
        let expected = layout();
        expected.save(&path).unwrap();
        assert_eq!(Layout::load(&path).unwrap(), expected);
        let json: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(json["schema_version"], 1);
        assert_eq!(json["tabs"][0]["profile_id"], PROFILE);
        assert_eq!(json["tabs"][0]["pinned"], true);
        assert_eq!(json["split"]["first_permille"], 650);
        assert_eq!(json["tabs"][0].as_object().unwrap().len(), 7);
        assert_eq!(json["tabs"][0]["session"].as_object().unwrap().len(), 4);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
            assert_eq!(
                fs::metadata(path.parent().unwrap()).unwrap().mode() & 0o777,
                0o700
            );
        }
    }

    #[test]
    fn rejects_foreign_versions_and_unsafe_or_dangling_fields() {
        let base = serde_json::to_value(layout()).unwrap();
        for (field, value) in [
            ("password", serde_json::json!("synthetic-canary")),
            ("terminal_output", serde_json::json!("synthetic-canary")),
            ("auto_connect", serde_json::json!(true)),
            ("credential_ref", serde_json::json!("synthetic-canary")),
            ("identity_path", serde_json::json!("synthetic-canary")),
        ] {
            let mut value_doc = base.clone();
            value_doc["tabs"][0][field] = value;
            assert!(Layout::decode(&serde_json::to_vec(&value_doc).unwrap()).is_err());
        }
        for pointer in [
            "/schema_version",
            "/tabs/1/slot",
            "/split/second",
            "/split/first_permille",
            "/tabs/0/revision",
        ] {
            let mut value_doc = base.clone();
            *value_doc.pointer_mut(pointer).unwrap() = serde_json::json!(0);
            assert!(Layout::decode(&serde_json::to_vec(&value_doc).unwrap()).is_err());
        }
        let mut doc = base.clone();
        doc["tabs"][0]["session"]["transcript"] = serde_json::json!(["canary"]);
        assert!(Layout::decode(&serde_json::to_vec(&doc).unwrap()).is_err());
        let mut doc = base.clone();
        doc["tabs"][0]["session"] =
            serde_json::json!(["Synthetic", "synthetic.example.test", 2222, "operator"]);
        assert!(Layout::decode(&serde_json::to_vec(&doc).unwrap()).is_err());
        let mut doc = base.clone();
        doc["tabs"][1]["slot"] = serde_json::json!(1);
        assert!(Layout::decode(&serde_json::to_vec(&doc).unwrap()).is_err());
        let mut doc = base.clone();
        doc["tabs"][0]["pinned"] = serde_json::json!(false);
        assert!(Layout::decode(&serde_json::to_vec(&doc).unwrap()).is_err());
        let mut doc = base;
        doc["tabs"][0]["proxy_jump"] = serde_json::json!("user;command@host");
        assert!(Layout::decode(&serde_json::to_vec(&doc).unwrap()).is_err());
    }

    #[test]
    fn keeps_unknown_layout_on_disk_instead_of_overwriting() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("private/terminal_layout.json");
        let initial = layout();
        initial.save(&path).unwrap();
        let future = serde_json::json!({"schema_version": 99, "tabs": [], "split": null});
        let bytes = serde_json::to_vec(&future).unwrap();
        fs::write(&path, &bytes).unwrap();
        assert!(Layout::load(&path).is_err());
        assert!(initial.save(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn matching_requires_current_profile_id_revision_endpoint_route_and_environment() {
        let row = row(1, true);
        let mut host = Host {
            id: PROFILE.into(),
            revision: 2,
            favorite: false,
            profile: Profile {
                name: row.session.label.clone(),
                address: row.session.address.clone(),
                port: row.session.port,
                protocol: Protocol::Ssh,
                environment: Environment::Production,
                tags: String::new(),
            },
            options: ConnectionOptions {
                proxy_jump: row.proxy_jump.clone(),
                ..Default::default()
            },
        };
        assert!(row.matching_host(std::slice::from_ref(&host)).is_some());
        let expected = host.clone();
        assert!(guarded_inventory(Some(&expected), Ok(vec![host.clone()])).is_ok());
        assert!(guarded_inventory(Some(&expected), Ok(vec![])).is_err());
        assert!(row.matching_host(&[]).is_none());
        host.id = "00000000-0000-4000-8000-000000000000".into();
        assert!(row.matching_host(std::slice::from_ref(&host)).is_none());
        host.id = PROFILE.into();
        host.revision += 1;
        assert!(row.matching_host(std::slice::from_ref(&host)).is_none());
        host.revision = 2;
        host.options.proxy_jump = None;
        assert!(row.matching_host(std::slice::from_ref(&host)).is_none());
        host.options.proxy_jump = row.proxy_jump.clone();
        host.profile.environment = Environment::Development;
        assert!(row.matching_host(std::slice::from_ref(&host)).is_none());
        assert!(guarded_inventory(Some(&expected), Ok(vec![host.clone()])).is_err());
        // Ordinary non-layout SSH setup keeps its existing plan/review behavior.
        assert!(guarded_inventory(None, Ok(vec![host])).is_ok());
    }

    #[test]
    fn pending_slots_open_disconnected_and_manual_success_restores_order_pair_not_focus() {
        let mut restore = RestoreLayout {
            saved: layout(),
            ..Default::default()
        };
        let mut tabs = Tabs::default();
        let mut panes = Panes::default();
        assert_eq!(restore.pending().count(), 3);
        assert!(tabs.selected().is_none());
        assert!(panes.any_pair().is_none());
        let unrelated = tabs.push(0, true);
        let third = tabs.push(3, false);
        restore.attach(3, third, &mut tabs, &mut panes);
        assert!(panes.any_pair().is_none());
        let second = tabs.push(2, false);
        restore.attach(2, second, &mut tabs, &mut panes);
        let first = tabs.push(1, false);
        restore.attach(1, first, &mut tabs, &mut panes);
        assert_eq!(
            tabs.iter().map(|(_, row)| *row).collect::<Vec<_>>(),
            [1, 2, 0, 3]
        );
        assert!(tabs.is_pinned(first) && tabs.is_pinned(second) && !tabs.is_pinned(third));
        assert_eq!(tabs.selected(), Some(unrelated));
        assert_eq!(panes.any_pair(), Some((first, third, Axis::Vertical, 0.65)));
        assert_eq!(restore.pending().count(), 0);
    }

    #[test]
    fn an_existing_live_split_is_not_overwritten_by_background_restore() {
        let mut restore = RestoreLayout {
            saved: layout(),
            ..Default::default()
        };
        let mut tabs = Tabs::default();
        let mut panes = Panes::default();
        let a = tabs.push(0, true);
        let b = tabs.push(0, false);
        panes.split(a, b, Axis::Horizontal);
        let first = tabs.push(1, false);
        let third = tabs.push(3, false);
        restore.attach(1, first, &mut tabs, &mut panes);
        restore.attach(3, third, &mut tabs, &mut panes);
        assert_eq!(panes.any_pair(), Some((a, b, Axis::Horizontal, 0.5)));
        assert_eq!(tabs.selected(), Some(a));
    }

    #[test]
    fn snapshot_remaps_live_pair_and_preserves_remaining_slot() {
        let restore = RestoreLayout {
            saved: layout(),
            attached: HashMap::from([(1, 10), (3, 30)]),
            error: None,
        };
        let live = vec![
            (10, row(99, true)),
            (30, row(98, false)),
            (40, row(97, false)),
        ];
        let snapshot = restore
            .snapshot_rows(live.into_iter(), Some((30, 10, Axis::Horizontal, 0.4)))
            .unwrap();
        assert_eq!(
            snapshot.tabs.iter().map(|r| r.slot).collect::<Vec<_>>(),
            [1, 2, 3, 4]
        );
        let split = snapshot.split.unwrap();
        assert_eq!((split.first, split.second), (3, 1));
        assert_eq!(split.first_permille, 400);
        assert!(split.side_by_side);

        // Splitting a local/unsaved terminal cannot become a remembered SSH pair.
        let snapshot = restore
            .snapshot_rows(
                [(10, row(99, true)), (30, row(98, false))].into_iter(),
                Some((10, 999, Axis::Horizontal, 0.5)),
            )
            .unwrap();
        assert!(snapshot.split.is_none());
    }

    #[test]
    fn connecting_a_third_slot_does_not_resurrect_a_manually_cleared_split() {
        let mut restore = RestoreLayout {
            saved: layout(),
            ..Default::default()
        };
        let mut tabs = Tabs::default();
        let mut panes = Panes::default();
        let first = tabs.push(1, true);
        let third = tabs.push(3, false);
        restore.attach(1, first, &mut tabs, &mut panes);
        restore.attach(3, third, &mut tabs, &mut panes);
        assert!(panes.any_pair().is_some());
        panes.clear();
        let second = tabs.push(2, false);
        restore.attach(2, second, &mut tabs, &mut panes);
        assert!(panes.any_pair().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinked_layout_without_touching_its_target() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("private/terminal_layout.json");
        let target = directory.path().join("target.json");
        let expected = layout();
        expected.save(&path).unwrap();
        fs::rename(&path, &target).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        let bytes = fs::read(&target).unwrap();
        assert!(Layout::load(&path).is_err());
        assert!(expected.save(&path).is_err());
        assert_eq!(fs::read(&target).unwrap(), bytes);
    }

    #[test]
    fn pending_slots_survive_a_second_quit_and_discard_removes_the_pair() {
        let mut restore = RestoreLayout {
            saved: layout(),
            ..Default::default()
        };
        let tabs = Tabs::<Session>::default();
        let panes = Panes::default();
        assert_eq!(restore.snapshot(&tabs, &panes).unwrap(), layout());
        restore.discard(1);
        let snapshot = restore.snapshot(&tabs, &panes).unwrap();
        assert_eq!(
            snapshot.tabs.iter().map(|row| row.slot).collect::<Vec<_>>(),
            [2, 3]
        );
        assert!(snapshot.split.is_none());
    }
}
