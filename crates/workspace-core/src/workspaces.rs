//! Local, secret-free grouping of saved inventory profiles. A catalog operation
//! never starts a session, accesses a credential, or changes a profile itself.

use std::collections::{BTreeMap, BTreeSet};

pub const MAX_WORKSPACES: usize = 200;
pub const MAX_MEMBERSHIPS: usize = 20_000;
const MAX_TEXT: usize = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct WorkspaceId(u32);

impl WorkspaceId {
    pub fn from_value(value: u32) -> Result<Self, &'static str> {
        if value == 0 {
            Err("Invalid workspace identifier.")
        } else {
            Ok(Self(value))
        }
    }

    pub fn value(self) -> u32 {
        self.0
    }
}

/// Exactly the inventory's stable UUID, never an address, name or row index.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ProfileId(String);

impl ProfileId {
    pub fn parse(value: &str) -> Result<Self, &'static str> {
        if value.len() == 36
            && value.bytes().enumerate().all(|(index, b)| {
                if matches!(index, 8 | 13 | 18 | 23) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit() && !b.is_ascii_uppercase()
                }
            })
        {
            Ok(Self(value.to_owned()))
        } else {
            Err("Invalid saved profile identifier.")
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ViewFilter {
    pub query: String,
    pub favorites_only: bool,
    pub members_only: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workspace {
    pub id: WorkspaceId,
    pub name: String,
    pub archived: bool,
    pub filter: ViewFilter,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Membership {
    pub profile: ProfileId,
    pub workspace: WorkspaceId,
}

/// Immutable snapshot for versioned storage/export adapters. The validated
/// Catalog is constructed through restore(), never by deserializing internals.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub revision: u64,
    pub next_id: u32,
    pub selected: Option<WorkspaceId>,
    pub workspaces: Vec<Workspace>,
    pub memberships: Vec<Membership>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileMove {
    pub profile: ProfileId,
    pub expected: Option<WorkspaceId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Earlier,
    Later,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Create(String),
    Rename(WorkspaceId, String),
    Reorder(WorkspaceId, Direction),
    Archive(WorkspaceId, bool),
    Select(Option<WorkspaceId>),
    SetFilter(WorkspaceId, ViewFilter),
    /// Apply all selected IDs or none, using the exact reviewed memberships.
    MoveProfiles {
        profiles: Vec<ProfileMove>,
        destination: Option<WorkspaceId>,
    },
    /// Stale references are retained until the user explicitly discards them.
    RemoveMissing(Vec<ProfileMove>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Catalog {
    revision: u64,
    next_id: u32,
    selected: Option<WorkspaceId>,
    workspaces: Vec<Workspace>,
    memberships: BTreeMap<ProfileId, WorkspaceId>,
}

impl Default for Catalog {
    fn default() -> Self {
        Self {
            revision: 0,
            next_id: 1,
            selected: None,
            workspaces: Vec::new(),
            memberships: BTreeMap::new(),
        }
    }
}

impl Catalog {
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn selected(&self) -> Option<WorkspaceId> {
        self.selected
    }
    pub fn workspaces(&self) -> &[Workspace] {
        &self.workspaces
    }
    pub fn workspace(&self, id: WorkspaceId) -> Option<&Workspace> {
        self.workspaces.iter().find(|workspace| workspace.id == id)
    }
    pub fn membership(&self, profile: &ProfileId) -> Option<WorkspaceId> {
        self.memberships.get(profile).copied()
    }
    pub fn missing_profiles(&self, inventory: &BTreeSet<ProfileId>) -> Vec<ProfileMove> {
        self.memberships
            .iter()
            .filter(|(profile, _)| !inventory.contains(*profile))
            .map(|(profile, workspace)| ProfileMove {
                profile: profile.clone(),
                expected: Some(*workspace),
            })
            .collect()
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            revision: self.revision,
            next_id: self.next_id,
            selected: self.selected,
            workspaces: self.workspaces.clone(),
            memberships: self
                .memberships
                .iter()
                .map(|(profile, workspace)| Membership {
                    profile: profile.clone(),
                    workspace: *workspace,
                })
                .collect(),
        }
    }

    pub fn restore(snapshot: Snapshot) -> Result<Self, &'static str> {
        if snapshot.workspaces.len() > MAX_WORKSPACES
            || snapshot.memberships.len() > MAX_MEMBERSHIPS
            || snapshot.revision > i64::MAX as u64
            || snapshot.next_id == 0
        {
            return Err("Invalid workspace catalog limits.");
        }
        let mut ids = BTreeSet::new();
        let mut names = BTreeSet::new();
        for workspace in &snapshot.workspaces {
            if !ids.insert(workspace.id)
                || workspace.id.value() >= snapshot.next_id
                || normalized_name(&workspace.name)? != workspace.name
                || !names.insert(workspace.name.to_lowercase())
            {
                return Err("Duplicate or invalid workspace identity.");
            }
            validate_filter(&workspace.filter)?;
        }
        if let Some(selected) = snapshot.selected
            && !snapshot
                .workspaces
                .iter()
                .any(|workspace| workspace.id == selected && !workspace.archived)
        {
            return Err("Selected workspace is unavailable.");
        }
        let mut memberships = BTreeMap::new();
        for member in snapshot.memberships {
            if !ids.contains(&member.workspace)
                || memberships
                    .insert(member.profile, member.workspace)
                    .is_some()
            {
                return Err("Invalid or repeated workspace membership.");
            }
        }
        Ok(Self {
            revision: snapshot.revision,
            next_id: snapshot.next_id,
            selected: snapshot.selected,
            workspaces: snapshot.workspaces,
            memberships,
        })
    }

    /// One typed metadata mutation. Any invalid/stale batch leaves self intact.
    pub fn apply(
        &mut self,
        change: Change,
        inventory: &BTreeSet<ProfileId>,
    ) -> Result<(), &'static str> {
        let mut next = self.clone();
        match change {
            Change::Create(name) => {
                if next.workspaces.len() == MAX_WORKSPACES {
                    return Err("Workspace limit reached.");
                }
                let name = next.unique_name(name, None)?;
                let id = WorkspaceId::from_value(next.next_id)?;
                next.next_id = next
                    .next_id
                    .checked_add(1)
                    .ok_or("Workspace identifier limit reached.")?;
                next.workspaces.push(Workspace {
                    id,
                    name,
                    archived: false,
                    filter: ViewFilter::default(),
                });
            }
            Change::Rename(id, name) => {
                let name = next.unique_name(name, Some(id))?;
                next.workspace_mut(id)?.name = name;
            }
            Change::Reorder(id, direction) => {
                let index = next
                    .workspaces
                    .iter()
                    .position(|workspace| workspace.id == id)
                    .ok_or("Workspace no longer exists.")?;
                let target = match direction {
                    Direction::Earlier => index.checked_sub(1),
                    Direction::Later => index.checked_add(1).filter(|i| *i < next.workspaces.len()),
                };
                if let Some(target) = target {
                    next.workspaces.swap(index, target);
                }
            }
            Change::Archive(id, archived) => {
                next.workspace_mut(id)?.archived = archived;
                if archived && next.selected == Some(id) {
                    next.selected = None;
                }
                // Memberships deliberately stay associated with the archived ID.
            }
            Change::Select(id) => {
                if let Some(id) = id {
                    next.require_active(id)?;
                }
                next.selected = id;
            }
            Change::SetFilter(id, filter) => {
                validate_filter(&filter)?;
                next.require_active(id)?;
                next.workspace_mut(id)?.filter = filter;
            }
            Change::MoveProfiles {
                profiles,
                destination,
            } => {
                if let Some(id) = destination {
                    next.require_active(id)?;
                }
                next.validate_moves(&profiles, inventory, false)?;
                for row in profiles {
                    if let Some(id) = destination {
                        next.memberships.insert(row.profile, id);
                    } else {
                        next.memberships.remove(&row.profile);
                    }
                }
            }
            Change::RemoveMissing(profiles) => {
                next.validate_moves(&profiles, inventory, true)?;
                for row in profiles {
                    next.memberships.remove(&row.profile);
                }
            }
        }
        if next.memberships.len() > MAX_MEMBERSHIPS {
            return Err("Workspace membership limit reached.");
        }
        if next != *self {
            next.revision = next
                .revision
                .checked_add(1)
                .filter(|revision| *revision <= i64::MAX as u64)
                .ok_or("Workspace revision limit reached.")?;
            *self = next;
        }
        Ok(())
    }

    fn workspace_mut(&mut self, id: WorkspaceId) -> Result<&mut Workspace, &'static str> {
        self.workspaces
            .iter_mut()
            .find(|workspace| workspace.id == id)
            .ok_or("Workspace no longer exists.")
    }

    fn require_active(&self, id: WorkspaceId) -> Result<(), &'static str> {
        if self
            .workspace(id)
            .is_some_and(|workspace| !workspace.archived)
        {
            Ok(())
        } else {
            Err("Choose an active workspace.")
        }
    }

    fn unique_name(
        &self,
        name: String,
        own_id: Option<WorkspaceId>,
    ) -> Result<String, &'static str> {
        let name = normalized_name(&name)?;
        if self.workspaces.iter().any(|workspace| {
            Some(workspace.id) != own_id && workspace.name.to_lowercase() == name.to_lowercase()
        }) {
            return Err("A workspace already uses that name.");
        }
        Ok(name)
    }

    fn validate_moves(
        &self,
        profiles: &[ProfileMove],
        inventory: &BTreeSet<ProfileId>,
        missing: bool,
    ) -> Result<(), &'static str> {
        if profiles.is_empty() || profiles.len() > MAX_MEMBERSHIPS {
            return Err("Select one or more profiles.");
        }
        let mut seen = BTreeSet::new();
        for row in profiles {
            if !seen.insert(&row.profile) || self.membership(&row.profile) != row.expected {
                return Err("Workspace membership changed. Review the selection again.");
            }
            if inventory.contains(&row.profile) == missing || (missing && row.expected.is_none()) {
                return Err("Saved profile availability changed. Review the selection again.");
            }
        }
        Ok(())
    }
}

fn normalized_name(name: &str) -> Result<String, &'static str> {
    if name.chars().any(char::is_control) {
        return Err("Workspace names cannot contain control characters.");
    }
    let name = name.trim();
    if name.is_empty() || name.len() > MAX_TEXT {
        return Err("Enter a workspace name between 1 and 120 bytes.");
    }
    Ok(name.to_owned())
}

fn validate_filter(filter: &ViewFilter) -> Result<(), &'static str> {
    if filter.query.len() > MAX_TEXT || filter.query.chars().any(char::is_control) {
        Err("Workspace search must be at most 120 bytes without control characters.")
    } else {
        Ok(())
    }
}
