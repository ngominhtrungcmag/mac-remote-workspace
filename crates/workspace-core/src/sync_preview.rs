//! Offline, review-only three-way metadata merge. No backend or inventory writes.
use crate::backup::{self, BackupError, BackupMetadata, BackupPreferences, BackupProfile};
use ring::digest;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MergeKind {
    Unchanged,
    LocalChanged,
    IncomingChanged,
    Converged,
    Conflict,
    /// Incoming omitted an unchanged local record. Must be reviewed explicitly.
    IncomingDeletion,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Choice {
    KeepLocal,
    UseIncoming,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum ReviewTarget {
    Profile(String),
    Preferences,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SyncError {
    Backup(BackupError),
    StaleReview,
    MissingChoice,
    UnexpectedChoice,
    DuplicateChoice,
}

impl From<BackupError> for SyncError {
    fn from(error: BackupError) -> Self {
        Self::Backup(error)
    }
}

pub struct ProfileReview<'a> {
    pub id: &'a str,
    pub base: Option<&'a BackupProfile>,
    pub local: Option<&'a BackupProfile>,
    pub incoming: Option<&'a BackupProfile>,
    pub kind: MergeKind,
}

pub struct PreferencesReview {
    pub base: Option<BackupPreferences>,
    pub local: Option<BackupPreferences>,
    pub incoming: Option<BackupPreferences>,
    pub kind: MergeKind,
}

fn classify<T: Eq>(base: Option<T>, local: Option<T>, incoming: Option<T>) -> MergeKind {
    if local == incoming {
        if local == base {
            MergeKind::Unchanged
        } else {
            MergeKind::Converged
        }
    } else if incoming == base {
        MergeKind::LocalChanged
    } else if local == base {
        if incoming.is_none() {
            MergeKind::IncomingDeletion
        } else {
            MergeKind::IncomingChanged
        }
    } else {
        MergeKind::Conflict
    }
}

fn requires_choice(kind: MergeKind) -> bool {
    matches!(kind, MergeKind::Conflict | MergeKind::IncomingDeletion)
}

fn choose<T>(
    kind: MergeKind,
    local: Option<T>,
    incoming: Option<T>,
    choice: Option<Choice>,
) -> Result<Option<T>, SyncError> {
    match (kind, choice) {
        (kind, Some(Choice::KeepLocal)) if requires_choice(kind) => Ok(local),
        (kind, Some(Choice::UseIncoming)) if requires_choice(kind) => Ok(incoming),
        (kind, None) if requires_choice(kind) => Err(SyncError::MissingChoice),
        (_, Some(_)) => Err(SyncError::UnexpectedChoice),
        (MergeKind::IncomingChanged, None) => Ok(incoming),
        (_, None) => Ok(local),
    }
}

fn by_id(snapshot: &BackupMetadata) -> BTreeMap<&str, &BackupProfile> {
    snapshot
        .profiles()
        .iter()
        .map(|p| (p.id.as_str(), p))
        .collect()
}

fn normalize(snapshot: &BackupMetadata) -> Result<BackupMetadata, SyncError> {
    // Validate original before rebuilding: serde's public Deserialize can construct
    // metadata not passed through new/open; never silently deduplicate such input.
    snapshot.validate()?;
    let profiles = by_id(snapshot).into_values().cloned().collect();
    Ok(BackupMetadata::new(profiles, snapshot.preferences())?)
}

fn fingerprint(archive: &[u8]) -> digest::Digest {
    digest::digest(&digest::SHA256, archive)
}

/// Private snapshots bind the review to the exact authenticated archive bytes
/// and semantic local snapshot. Caller must supply the last *agreed* common base;
/// authentication proves integrity, not freshness, ancestry or peer identity.
pub struct SyncReview {
    base: BackupMetadata,
    local: BackupMetadata,
    incoming: BackupMetadata,
    base_fingerprint: digest::Digest,
    incoming_fingerprint: digest::Digest,
}

pub fn preview(
    base_archive: &[u8],
    incoming_archive: &[u8],
    password: &[u8],
    local: &BackupMetadata,
) -> Result<SyncReview, SyncError> {
    let base = normalize(&backup::open(base_archive, password)?)?;
    let incoming = normalize(&backup::open(incoming_archive, password)?)?;
    Ok(SyncReview {
        base,
        local: normalize(local)?,
        incoming,
        base_fingerprint: fingerprint(base_archive),
        incoming_fingerprint: fingerprint(incoming_archive),
    })
}

/// Immutable reviewed candidate, not a commit. Rollback is the prior local
/// snapshot. Removed IDs are derived tombstone candidates, not persisted
/// tombstones; no future sync round is authorized by this object.
pub struct ReviewedMerge {
    candidate: BackupMetadata,
    rollback: BackupMetadata,
    removed_ids: Vec<String>,
}

impl ReviewedMerge {
    pub fn candidate(&self) -> &BackupMetadata {
        &self.candidate
    }
    pub fn removed_ids(&self) -> &[String] {
        &self.removed_ids
    }
    /// Explicitly export two independent authenticated archives in memory only.
    /// Neither archive is written/imported; caller must stage a real transaction
    /// and verify freshness again before any future store mutation.
    pub fn export_archives(
        &self,
        current_local: &BackupMetadata,
        password: &[u8],
    ) -> Result<(Vec<u8>, Vec<u8>), SyncError> {
        if normalize(current_local)? != self.rollback {
            return Err(SyncError::StaleReview);
        }
        let rollback = backup::seal(&self.rollback, password)?;
        let candidate = backup::seal(&self.candidate, password)?;
        Ok((candidate, rollback))
    }
}

impl SyncReview {
    pub fn rows(&self) -> Vec<ProfileReview<'_>> {
        let base = by_id(&self.base);
        let local = by_id(&self.local);
        let incoming = by_id(&self.incoming);
        let ids: BTreeSet<_> = base
            .keys()
            .chain(local.keys())
            .chain(incoming.keys())
            .copied()
            .collect();
        ids.into_iter()
            .map(|id| {
                let b = base.get(id).copied();
                let l = local.get(id).copied();
                let i = incoming.get(id).copied();
                ProfileReview {
                    id,
                    base: b,
                    local: l,
                    incoming: i,
                    kind: classify(b, l, i),
                }
            })
            .collect()
    }

    pub fn preferences(&self) -> PreferencesReview {
        let base = self.base.preferences();
        let local = self.local.preferences();
        let incoming = self.incoming.preferences();
        PreferencesReview {
            base,
            local,
            incoming,
            kind: classify(base, local, incoming),
        }
    }

    /// Every conflict or incoming deletion requires exactly one explicit choice.
    /// A record is atomic: never combine one side's host with the other's route.
    /// Re-check exact source archive bytes and current local content to prevent
    /// a stale review approving changed input. This still performs no writes.
    pub fn review(
        &self,
        base_archive: &[u8],
        incoming_archive: &[u8],
        current_local: &BackupMetadata,
        choices: &[(ReviewTarget, Choice)],
    ) -> Result<ReviewedMerge, SyncError> {
        if base_archive.len() > backup::MAX_ARCHIVE_BYTES
            || incoming_archive.len() > backup::MAX_ARCHIVE_BYTES
            || fingerprint(base_archive).as_ref() != self.base_fingerprint.as_ref()
            || fingerprint(incoming_archive).as_ref() != self.incoming_fingerprint.as_ref()
            || normalize(current_local)? != self.local
        {
            return Err(SyncError::StaleReview);
        }
        if choices.len() > backup::MAX_PROFILES * 3 + 1 {
            return Err(SyncError::UnexpectedChoice);
        }
        let mut decisions = BTreeMap::new();
        for (target, choice) in choices {
            if decisions.insert(target.clone(), *choice).is_some() {
                return Err(SyncError::DuplicateChoice);
            }
        }
        let mut profiles = Vec::new();
        let mut removed_ids = Vec::new();
        for row in self.rows() {
            let selected = choose(
                row.kind,
                row.local,
                row.incoming,
                decisions.remove(&ReviewTarget::Profile(row.id.to_owned())),
            )?;
            if let Some(profile) = selected {
                profiles.push(profile.clone());
            } else if row.base.is_some() || row.local.is_some() {
                removed_ids.push(row.id.to_owned());
            }
        }
        let prefs = self.preferences();
        let preferences = choose(
            prefs.kind,
            prefs.local,
            prefs.incoming,
            decisions.remove(&ReviewTarget::Preferences),
        )?;
        if !decisions.is_empty() {
            return Err(SyncError::UnexpectedChoice);
        }
        let candidate = BackupMetadata::new(profiles, preferences)?;
        Ok(ReviewedMerge {
            candidate,
            rollback: self.local.clone(),
            removed_ids,
        })
    }
}
