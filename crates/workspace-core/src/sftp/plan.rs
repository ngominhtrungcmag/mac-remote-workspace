//! Review-first multi-file uploads. Local metadata is captured without reading
//! data; when executing, only a pinned regular file may be copied into a private
//! stage for OpenSSH. No directory recursion, symlink traversal, overwrite or
//! automatic retry/resume is authorized by this plan.
use super::{Endpoint, Error, RemoteEntry, TransferSnapshot, TransferStatus, sanitize_remote_path};
use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

pub const MAX_PLAN_ITEMS: usize = 128;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Scope {
    pub generation: u64,
    pub host_id: Option<String>,
    pub endpoint: Endpoint,
    pub username: String,
    pub environment: String,
    pub remote_directory: String,
}
impl Scope {
    fn valid(&self) -> bool {
        self.remote_directory.starts_with('/')
            && sanitize_remote_path(&self.remote_directory).as_deref()
                == Ok(self.remote_directory.as_str())
            && crate::ssh::validate_user(&self.username).is_ok()
            && Endpoint::new(&self.endpoint.address, self.endpoint.port).as_ref()
                == Ok(&self.endpoint)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ItemStatus {
    Eligible,
    ExistingDestination,
    DuplicateDestination,
    DirectoryUnsupported,
    Symlink,
    Unreadable,
    InvalidPath,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct FileIdentity {
    dev: u64,
    ino: u64,
    size: u64,
    modified_sec: i64,
    modified_nsec: i64,
    changed_sec: i64,
    changed_nsec: i64,
}
impl FileIdentity {
    fn from_meta(meta: &fs::Metadata) -> Option<Self> {
        if !meta.is_file() {
            return None;
        }
        Some(Self {
            dev: meta.dev(),
            ino: meta.ino(),
            size: meta.len(),
            modified_sec: meta.mtime(),
            modified_nsec: meta.mtime_nsec(),
            changed_sec: meta.ctime(),
            changed_nsec: meta.ctime_nsec(),
        })
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct LocalSource {
    path: PathBuf,
    identity: FileIdentity,
}
impl LocalSource {
    fn capture(path: &Path) -> Result<Self, ItemStatus> {
        if !path.is_absolute()
            || path
                .to_str()
                .is_none_or(|s| s.chars().any(char::is_control))
        {
            return Err(ItemStatus::InvalidPath);
        }
        let meta = fs::symlink_metadata(path).map_err(|_| ItemStatus::Unreadable)?;
        if meta.file_type().is_symlink() {
            return Err(ItemStatus::Symlink);
        }
        if meta.is_dir() {
            return Err(ItemStatus::DirectoryUnsupported);
        }
        if !meta.is_file() {
            return Err(ItemStatus::Unreadable);
        }
        // Reject ancestor symlinks and lexical traversal instead of resolving
        // them into a new path outside the reviewed explicit selection.
        if path.canonicalize().map_err(|_| ItemStatus::Unreadable)? != path {
            return Err(ItemStatus::Symlink);
        }
        let identity = FileIdentity::from_meta(&meta).ok_or(ItemStatus::Unreadable)?;
        Ok(Self {
            path: path.to_owned(),
            identity,
        })
    }

    fn revalidate(&self) -> Result<(), Error> {
        (Self::capture(&self.path).ok().as_ref() == Some(self))
            .then_some(())
            .ok_or(Error::Local)
    }

    /// O_NOFOLLOW prevents following a replaced final symlink. An ancestor
    /// race cannot substitute different bytes: compare the opened file's
    /// identity against the reviewed inode before reading. A private stage
    /// lets OpenSSH read a stable path rather than reopening the source.
    pub(super) fn stage(&self, canceled: impl Fn() -> bool) -> Result<PrivateStage, Error> {
        if canceled() {
            return Err(Error::Cancelled);
        }
        self.revalidate()?;
        let mut input = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&self.path)
            .map_err(|_| Error::Local)?;
        let opened = input.metadata().map_err(|_| Error::Local)?;
        if FileIdentity::from_meta(&opened).as_ref() != Some(&self.identity) {
            return Err(Error::Local);
        }
        let directory = tempfile::Builder::new()
            .prefix(".mrw-reviewed-upload-")
            .tempdir()
            .map_err(|_| Error::Local)?;
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700))
            .map_err(|_| Error::Local)?;
        let path = directory.path().join("payload");
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|_| Error::Local)?;
        let mut buffer = [0u8; 64 * 1024];
        let mut copied = 0u64;
        loop {
            if canceled() {
                return Err(Error::Cancelled);
            }
            let count = input.read(&mut buffer).map_err(|_| Error::Local)?;
            if count == 0 {
                break;
            }
            copied = copied.checked_add(count as u64).ok_or(Error::Local)?;
            if copied > self.identity.size {
                return Err(Error::Local);
            }
            output
                .write_all(&buffer[..count])
                .map_err(|_| Error::Local)?;
        }
        output.flush().map_err(|_| Error::Local)?;
        if canceled() {
            return Err(Error::Cancelled);
        }
        if copied != self.identity.size
            || FileIdentity::from_meta(&input.metadata().map_err(|_| Error::Local)?).as_ref()
                != Some(&self.identity)
        {
            return Err(Error::Local);
        }
        // Revalidate the user-selected path too, even though bytes are now
        // safely pinned in the private stage; stale review never uploads.
        self.revalidate()?;
        Ok(PrivateStage {
            _directory: directory,
            path,
        })
    }
}

pub(super) struct PrivateStage {
    _directory: tempfile::TempDir,
    path: PathBuf,
}
impl PrivateStage {
    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}

#[derive(Clone, Debug)]
pub struct Item {
    pub source: PathBuf,
    pub destination: Option<String>,
    pub size: Option<u64>,
    pub status: ItemStatus,
    local: Option<LocalSource>,
}

pub struct UploadPlan {
    scope: Scope,
    items: Vec<Item>,
}

fn destination(scope: &Scope, path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    if name.is_empty() || matches!(name, "." | "..") || name.contains(['/', '\\']) {
        return None;
    }
    let target = if scope.remote_directory == "/" {
        format!("/{name}")
    } else {
        format!("{}/{name}", scope.remote_directory)
    };
    sanitize_remote_path(&target)
        .ok()
        .filter(|clean| *clean == target)
}

impl UploadPlan {
    pub fn review(
        scope: Scope,
        paths: Vec<PathBuf>,
        remote_entries: &[RemoteEntry],
    ) -> Result<Self, Error> {
        if !scope.valid() || paths.is_empty() {
            return Err(Error::InvalidPath);
        }
        if paths.len() > MAX_PLAN_ITEMS {
            return Err(Error::OutputLimit);
        }
        let mut items: Vec<_> = paths
            .into_iter()
            .map(|source| {
                let target = destination(&scope, &source);
                let local = LocalSource::capture(&source);
                let status = if let Err(status) = local.as_ref() {
                    *status
                } else if target.is_none() {
                    ItemStatus::InvalidPath
                } else if target.as_ref().is_some_and(|target| {
                    remote_entries.iter().any(|entry| {
                        entry.path == *target
                            || source.file_name().and_then(|n| n.to_str())
                                == Some(entry.name.as_str())
                    })
                }) {
                    ItemStatus::ExistingDestination
                } else {
                    ItemStatus::Eligible
                };
                let size = local.as_ref().ok().map(|source| source.identity.size);
                Item {
                    source,
                    destination: target,
                    size,
                    status,
                    local: local.ok(),
                }
            })
            .collect();
        let mut counts = HashMap::new();
        for item in &items {
            if let Some(target) = &item.destination {
                *counts.entry(target.clone()).or_insert(0usize) += 1;
            }
        }
        for item in &mut items {
            if item.status == ItemStatus::Eligible
                && item
                    .destination
                    .as_ref()
                    .is_some_and(|d| counts.get(d).is_some_and(|count| *count > 1))
            {
                item.status = ItemStatus::DuplicateDestination;
            }
        }
        Ok(Self { scope, items })
    }
    pub fn scope(&self) -> &Scope {
        &self.scope
    }
    pub fn items(&self) -> &[Item] {
        &self.items
    }
    pub fn default_selection(&self) -> Vec<bool> {
        self.items
            .iter()
            .map(|item| item.status == ItemStatus::Eligible)
            .collect()
    }
    /// Consumes the immutable review. A changed context, blocked selection or
    /// empty confirmation cannot yield another batch. No replace capability is
    /// represented by the resulting type.
    pub fn confirm(self, current: &Scope, selected: &[bool]) -> Result<ReviewedBatch, Error> {
        if self.scope != *current || selected.len() != self.items.len() {
            return Err(Error::Cancelled);
        }
        let mut jobs = Vec::new();
        for (item, selected) in self.items.into_iter().zip(selected) {
            if !selected {
                continue;
            }
            if item.status != ItemStatus::Eligible {
                return Err(Error::Collision);
            }
            let local = item.local.ok_or(Error::Local)?;
            local.revalidate()?;
            jobs.push(ReviewedUpload {
                local,
                destination: item.destination.ok_or(Error::InvalidPath)?,
            });
        }
        if jobs.is_empty() {
            return Err(Error::InvalidPath);
        }
        Ok(ReviewedBatch {
            scope: self.scope,
            jobs,
        })
    }
}

pub struct ReviewedBatch {
    pub(super) scope: Scope,
    pub(super) jobs: Vec<ReviewedUpload>,
}
pub(super) struct ReviewedUpload {
    pub(super) local: LocalSource,
    pub(super) destination: String,
}
impl ReviewedUpload {
    pub(super) fn source(&self) -> &Path {
        &self.local.path
    }
    pub(super) fn size(&self) -> u64 {
        self.local.identity.size
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Progress {
    pub files: usize,
    pub succeeded: usize,
    pub failed: usize,
    pub canceled: usize,
    pub active: usize,
    pub known_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub unknown_progress: usize,
}
impl Progress {
    /// Only actual reported bytes contribute. Unknown uploads remain unknown
    /// until confirmed publication; zero-length files still count on success.
    pub fn from_snapshots(rows: &[TransferSnapshot]) -> Self {
        let mut value = Self {
            files: rows.len(),
            known_bytes: Some(0),
            total_bytes: Some(0),
            ..Default::default()
        };
        let mut any = false;
        for row in rows {
            match row.status {
                TransferStatus::Succeeded => value.succeeded += 1,
                TransferStatus::Failed(_) => value.failed += 1,
                TransferStatus::Cancelled => value.canceled += 1,
                _ => value.active += 1,
            }
            value.total_bytes = value
                .total_bytes
                .zip(row.total_bytes)
                .and_then(|(a, b)| a.checked_add(b));
            if let Some(bytes) = row
                .bytes_transferred
                .filter(|bytes| row.total_bytes.is_none_or(|total| *bytes <= total))
            {
                any = true;
                value.known_bytes = value.known_bytes.and_then(|a| a.checked_add(bytes));
            } else {
                value.unknown_progress += 1;
            }
        }
        if !any {
            value.known_bytes = None;
        }
        value
    }
    pub fn percent(&self) -> Option<u64> {
        let total = self.total_bytes?;
        if total == 0 || self.unknown_progress != 0 {
            return None;
        }
        let bytes = self.known_bytes?;
        (bytes <= total).then_some((u128::from(bytes) * 100 / u128::from(total)) as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sftp::{EntryKind, SftpClient, TransferKind, TransferQueue};
    use sha2::{Digest, Sha256};
    use std::{
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        thread,
        time::{Duration, Instant},
    };

    fn scope() -> Scope {
        Scope {
            generation: 1,
            host_id: Some("fixture".into()),
            endpoint: Endpoint::new("fixture.invalid", 22).unwrap(),
            username: "operator".into(),
            environment: "Development".into(),
            remote_directory: "/reviewed".into(),
        }
    }
    fn fixture() -> (tempfile::TempDir, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let canonical = root.path().canonicalize().unwrap();
        (root, canonical)
    }
    fn entry(name: &str) -> RemoteEntry {
        RemoteEntry {
            name: name.into(),
            path: format!("/reviewed/{name}"),
            kind: EntryKind::File,
            size: 7,
        }
    }

    #[test]
    fn unicode_zero_bytes_folder_symlink_and_destination_collisions_are_explicit() {
        let (_root, path) = fixture();
        let zero = path.join("rỗng.txt");
        fs::write(&zero, []).unwrap();
        let unicode = path.join("tệp ảnh.png");
        fs::write(&unicode, b"bytes").unwrap();
        let folder = path.join("folder");
        fs::create_dir(&folder).unwrap();
        let symlink = path.join("link");
        std::os::unix::fs::symlink(&unicode, &symlink).unwrap();
        let other = path.join("other");
        fs::create_dir(&other).unwrap();
        let a = path.join("same.txt");
        let b = other.join("same.txt");
        fs::write(&a, b"a").unwrap();
        fs::write(&b, b"b").unwrap();
        let plan = UploadPlan::review(
            scope(),
            vec![zero, unicode, folder, symlink, a, b],
            &[entry("tệp ảnh.png")],
        )
        .unwrap();
        let statuses = plan
            .items()
            .iter()
            .map(|item| item.status)
            .collect::<Vec<_>>();
        assert_eq!(
            statuses,
            [
                ItemStatus::Eligible,
                ItemStatus::ExistingDestination,
                ItemStatus::DirectoryUnsupported,
                ItemStatus::Symlink,
                ItemStatus::DuplicateDestination,
                ItemStatus::DuplicateDestination
            ]
        );
        assert_eq!(plan.items()[0].size, Some(0));
        assert_eq!(
            plan.items()[0].destination.as_deref(),
            Some("/reviewed/rỗng.txt")
        );
        assert_eq!(
            plan.default_selection(),
            [true, false, false, false, false, false]
        );
    }

    #[test]
    fn parent_symlink_and_stale_scope_or_local_identity_are_rejected() {
        let (_root, path) = fixture();
        let file = path.join("file");
        fs::write(&file, b"original").unwrap();
        let symlink = path.join("ancestor");
        std::os::unix::fs::symlink(&path, &symlink).unwrap();
        let plan = UploadPlan::review(scope(), vec![symlink.join("file")], &[]).unwrap();
        assert_eq!(plan.items()[0].status, ItemStatus::Symlink);
        let plan = UploadPlan::review(scope(), vec![file.clone()], &[]).unwrap();
        let mut changed = scope();
        changed.generation += 1;
        assert!(matches!(
            plan.confirm(&changed, &[true]),
            Err(Error::Cancelled)
        ));
        for changed in [
            Scope {
                username: "different".into(),
                ..scope()
            },
            Scope {
                host_id: Some("other-profile".into()),
                ..scope()
            },
            Scope {
                remote_directory: "/other".into(),
                ..scope()
            },
            Scope {
                environment: "Production".into(),
                ..scope()
            },
        ] {
            let plan = UploadPlan::review(scope(), vec![file.clone()], &[]).unwrap();
            assert!(matches!(
                plan.confirm(&changed, &[true]),
                Err(Error::Cancelled)
            ));
        }

        let plan = UploadPlan::review(scope(), vec![file.clone()], &[]).unwrap();
        fs::write(&file, b"changed length").unwrap();
        assert!(matches!(plan.confirm(&scope(), &[true]), Err(Error::Local)));
        let plan = UploadPlan::review(scope(), vec![file.clone()], &[]).unwrap();
        let batch = plan.confirm(&scope(), &[true]).unwrap();
        fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(path.join("unreviewed"), &file).unwrap();
        assert!(matches!(
            batch.jobs[0].local.stage(|| false),
            Err(Error::Local)
        ));
    }

    #[test]
    fn private_stage_copies_exact_bytes_and_cancellation_never_produces_a_stage() {
        let (_root, path) = fixture();
        let file = path.join("large.bin");
        let input = (0..200_000).map(|n| (n % 251) as u8).collect::<Vec<_>>();
        fs::write(&file, &input).unwrap();
        let source = LocalSource::capture(&file).unwrap();
        let stage = source.stage(|| false).unwrap();
        assert_eq!(
            Sha256::digest(fs::read(stage.path()).unwrap()),
            Sha256::digest(&input)
        );
        assert_eq!(fs::metadata(stage.path()).unwrap().mode() & 0o077, 0);
        assert_eq!(
            fs::metadata(stage.path().parent().unwrap()).unwrap().mode() & 0o077,
            0
        );
        let staged_path = stage.path().to_owned();
        drop(stage);
        assert!(!staged_path.exists());
        let checks = AtomicUsize::new(0);
        assert!(matches!(
            source.stage(|| checks.fetch_add(1, Ordering::Relaxed) >= 3),
            Err(Error::Cancelled)
        ));
        assert!(checks.load(Ordering::Relaxed) >= 4);
        fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
        let denied = LocalSource::capture(&file).unwrap();
        if fs::File::open(&file).is_err() {
            assert!(matches!(denied.stage(|| false), Err(Error::Local)));
        }
    }

    #[test]
    fn stale_route_guard_and_atomic_capacity_never_start_remote_operations() {
        let (_root, path) = fixture();
        let file = path.join("one");
        fs::write(&file, b"one").unwrap();
        let second = path.join("two");
        fs::write(&second, b"two").unwrap();
        let client = Arc::new(
            SftpClient::new(scope().endpoint, "operator", path.join("no-known-hosts")).unwrap(),
        );
        assert!(client.matches_metadata_route(&scope().endpoint, "operator", None, None));
        assert!(!client.matches_metadata_route(&scope().endpoint, "different", None, None));
        let mut other = scope();
        other.endpoint = Endpoint::new("other.invalid", 22).unwrap();
        assert!(!client.matches_metadata_route(&other.endpoint, "operator", None, None));
        let mut chain =
            crate::tunnel::ProxyJumpChain::parse("ops@jump.invalid:2200", "operator").unwrap();
        chain.mark_trusted(0).unwrap();
        let routed = SftpClient::new(scope().endpoint, "operator", path.join("fixture-only"))
            .unwrap()
            .with_proxy_jumps(&path, &chain)
            .unwrap();
        let same =
            crate::tunnel::ProxyJumpChain::parse("ops@jump.invalid:2200", "operator").unwrap();
        let changed =
            crate::tunnel::ProxyJumpChain::parse("other@jump.invalid:2200", "operator").unwrap();
        assert!(routed.matches_metadata_route(&scope().endpoint, "operator", None, Some(&same)));
        assert!(!routed.matches_metadata_route(
            &scope().endpoint,
            "operator",
            None,
            Some(&changed)
        ));

        let queue = TransferQueue::new();
        let batch = UploadPlan::review(scope(), vec![file.clone()], &[])
            .unwrap()
            .confirm(&scope(), &[true])
            .unwrap();
        assert_eq!(
            queue.enqueue_reviewed_uploads(client.clone(), batch, Arc::default(), || false),
            Err(Error::Cancelled)
        );
        assert!(queue.snapshot().is_empty());
        let batch = UploadPlan::review(scope(), vec![file.clone(), second.clone()], &[])
            .unwrap()
            .confirm(&scope(), &[true, true])
            .unwrap();
        let checks = Arc::new(AtomicUsize::new(0));
        let worker_checks = checks.clone();
        // Only initial reservation is approved; every worker must stop before
        // even staging or touching a real host.
        let ids = queue
            .enqueue_reviewed_uploads(client.clone(), batch, Arc::default(), move || {
                worker_checks.fetch_add(1, Ordering::SeqCst) == 0
            })
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let rows = queue.snapshot();
            if rows
                .iter()
                .all(|row| row.status == TransferStatus::Cancelled)
            {
                break;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(ids.len(), 2);
        assert!(ids.iter().all(|id| queue.is_reviewed(*id)));
        assert!(
            queue
                .snapshot()
                .iter()
                .all(|row| row.bytes_transferred.is_none())
        );
        // Deliberately populate bounded queue snapshots without subprocesses.
        let mut rows = queue.jobs.lock().unwrap();
        while rows.len() < 255 {
            let id = 1000 + rows.len() as u64;
            rows.push(TransferSnapshot {
                id,
                kind: TransferKind::Upload,
                source: "synthetic".into(),
                destination: "/synthetic".into(),
                status: TransferStatus::Succeeded,
                bytes_transferred: Some(0),
                total_bytes: Some(0),
            });
        }
        drop(rows);
        let batch = UploadPlan::review(scope(), vec![file, second], &[])
            .unwrap()
            .confirm(&scope(), &[true, true])
            .unwrap();
        assert_eq!(
            queue.enqueue_reviewed_uploads(client, batch, Arc::default(), || true),
            Err(Error::OutputLimit)
        );
        assert_eq!(queue.snapshot().len(), 255);
    }

    #[test]
    fn aggregate_does_not_invent_bytes_or_percent_for_unknown_and_partial_results() {
        let row = |id, status, bytes, total| TransferSnapshot {
            id,
            kind: TransferKind::Upload,
            source: "fixture".into(),
            destination: "/fixture".into(),
            status,
            bytes_transferred: bytes,
            total_bytes: total,
        };
        let rows = [
            row(1, TransferStatus::Succeeded, Some(100), Some(100)),
            row(2, TransferStatus::Running, None, Some(900)),
            row(3, TransferStatus::Cancelled, None, Some(0)),
            row(4, TransferStatus::Failed(Error::Local), Some(3), Some(10)),
        ];
        let progress = Progress::from_snapshots(&rows);
        assert_eq!(
            (
                progress.succeeded,
                progress.active,
                progress.failed,
                progress.canceled
            ),
            (1, 1, 1, 1)
        );
        assert_eq!(
            (
                progress.known_bytes,
                progress.total_bytes,
                progress.unknown_progress
            ),
            (Some(103), Some(1010), 2)
        );
        assert_eq!(progress.percent(), None);
        let zero = Progress::from_snapshots(&[row(1, TransferStatus::Succeeded, Some(0), Some(0))]);
        assert_eq!(zero.succeeded, 1);
        assert_eq!(zero.percent(), None);
        let full =
            Progress::from_snapshots(&[row(1, TransferStatus::Succeeded, Some(20), Some(20))]);
        assert_eq!(full.percent(), Some(100));
        let impossible =
            Progress::from_snapshots(&[row(1, TransferStatus::Running, Some(11), Some(10))]);
        assert_eq!(impossible.known_bytes, None);
        assert_eq!(impossible.percent(), None);
        let overflow = Progress::from_snapshots(&[
            row(1, TransferStatus::Succeeded, Some(u64::MAX), Some(u64::MAX)),
            row(2, TransferStatus::Succeeded, Some(1), Some(1)),
        ]);
        assert_eq!(overflow.total_bytes, None);
    }
}
