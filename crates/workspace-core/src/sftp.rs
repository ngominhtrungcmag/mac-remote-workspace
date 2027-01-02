//! Bounded OpenSSH SFTP operations with explicit host-key configuration.

#![allow(unsafe_code, reason = "OpenSSH child process group cleanup")]

pub mod metadata;
pub mod plan;

use crate::{ssh, tunnel::ProxyJumpChain};

use std::{
    ffi::OsString,
    fs,
    io::{Read, Write},
    net::IpAddr,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const OUTPUT_LIMIT: usize = 4 * 1024 * 1024;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
const DOWNLOAD_IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(3);

enum BatchLimit<'a> {
    Fixed(Duration),
    Download(&'a Path, Duration),
    Upload,
}

struct BatchDeadline<'a> {
    limit: BatchLimit<'a>,
    last_progress: Instant,
    bytes: u64,
}

impl<'a> BatchDeadline<'a> {
    fn new(limit: BatchLimit<'a>, now: Instant) -> Self {
        Self {
            limit,
            last_progress: now,
            bytes: 0,
        }
    }

    fn expired(&mut self, now: Instant) -> bool {
        let timeout = match self.limit {
            BatchLimit::Fixed(timeout) => timeout,
            BatchLimit::Download(stage, timeout) => {
                if let Some(bytes) = fs::metadata(stage)
                    .ok()
                    .map(|meta| meta.len())
                    .filter(|bytes| *bytes > self.bytes)
                {
                    self.bytes = bytes;
                    self.last_progress = now;
                }
                timeout
            }
            BatchLimit::Upload => return false,
        };
        now.duration_since(self.last_progress) >= timeout
    }
}
const MAX_REMOTE_PATH_BYTES: usize = 4096;
const MAX_QUEUE: usize = 256;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Endpoint {
    pub address: String,
    pub port: u16,
}

impl Endpoint {
    pub fn new(address: &str, port: u16) -> Result<Self, Error> {
        if port == 0 {
            return Err(Error::InvalidEndpoint);
        }
        let valid = address.parse::<IpAddr>().is_ok()
            || (!address.is_empty()
                && address.len() <= 253
                && address.split('.').all(|label| {
                    !label.is_empty()
                        && label.len() <= 63
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                        && label
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                }));
        if !valid {
            return Err(Error::InvalidEndpoint);
        }
        Ok(Self {
            address: address.to_ascii_lowercase(),
            port,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RemoteEntry {
    pub name: String,
    pub path: String,
    pub kind: EntryKind,
    pub size: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EntryKind {
    File,
    Directory,
    Symlink,
    Other,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConflictPolicy {
    Reject,
    Replace,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransferKind {
    Download,
    Upload,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransferStatus {
    Queued,
    Running,
    Succeeded,
    Failed(Error),
    Cancelled,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TransferSnapshot {
    pub id: u64,
    pub kind: TransferKind,
    pub source: String,
    pub destination: String,
    pub status: TransferStatus,
    /// Observed local staging bytes for downloads; OpenSSH batch does not expose upload bytes.
    pub bytes_transferred: Option<u64>,
    /// Expected source size when available. Download size is confirmed upon completion.
    pub total_bytes: Option<u64>,
}

struct ProgressTarget {
    jobs: Arc<Mutex<Vec<TransferSnapshot>>>,
    id: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidEndpoint,
    InvalidUser,
    InvalidPath,
    InvalidListing,
    Collision,
    Cancelled,
    Timeout,
    OutputLimit,
    Process,
    Remote,
    Local,
    /// Remote staging could not be confirmed clean; the final path was not removed.
    Cleanup,
    /// No-clobber rename is available only for ordinary files with hard-link support.
    UnsupportedRename,
}

pub struct SftpClient {
    endpoint: Endpoint,
    user: String,
    known_hosts: PathBuf,
    agent_socket: Option<OsString>,
    cancelled: Arc<AtomicBool>,
    inherited_cancellation: Option<Arc<AtomicBool>>,
    review_cancellation: Option<Arc<AtomicBool>>,
    timeout: Duration,
    download_idle_timeout: Duration,
    progress: Option<ProgressTarget>,
    identity_file: Option<PathBuf>,
    proxy_route: Option<(PathBuf, ProxyJumpChain)>,
    #[cfg(test)]
    bandwidth_limit_kbit: Option<u32>,
}

impl SftpClient {
    pub fn new(
        endpoint: Endpoint,
        user: &str,
        known_hosts: impl Into<PathBuf>,
    ) -> Result<Self, Error> {
        if user.is_empty()
            || user.len() > 64
            || user.starts_with('-')
            || !user
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        {
            return Err(Error::InvalidUser);
        }
        Ok(Self {
            endpoint,
            user: user.into(),
            known_hosts: known_hosts.into(),
            agent_socket: std::env::var_os("SSH_AUTH_SOCK"),
            cancelled: Arc::new(AtomicBool::new(false)),
            inherited_cancellation: None,
            review_cancellation: None,
            timeout: DEFAULT_TIMEOUT,
            download_idle_timeout: DOWNLOAD_IDLE_TIMEOUT,
            progress: None,
            identity_file: None,
            proxy_route: None,
            #[cfg(test)]
            bandwidth_limit_kbit: None,
        })
    }

    /// Use a validated key path; key bytes stay owned by OpenSSH.
    pub fn with_identity_file(mut self, path: &Path) -> Result<Self, Error> {
        self.identity_file = Some(ssh::validate_identity_file(path).map_err(|_| Error::Local)?);
        Ok(self)
    }

    /// Configure already-trusted jump endpoints; the managed known-hosts file
    /// remains the authority for every hop and the destination.
    pub fn with_proxy_jumps(mut self, store: &Path, chain: &ProxyJumpChain) -> Result<Self, Error> {
        chain.argument().map_err(|_| Error::InvalidEndpoint)?;
        self.proxy_route = Some((store.to_owned(), chain.clone()));
        Ok(self)
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout.max(Duration::from_millis(50));
        self
    }
    /// Configure the download idle limit separately from the short-command limit.
    pub fn with_download_idle_timeout(mut self, timeout: Duration) -> Self {
        self.download_idle_timeout = timeout.max(Duration::from_millis(50));
        self
    }

    /// Compare the already-open client's immutable route to fresh metadata.
    /// This reads no private key, makes no network request, and does not grant trust.
    pub fn matches_metadata_route(
        &self,
        endpoint: &Endpoint,
        user: &str,
        identity: Option<&Path>,
        chain: Option<&ProxyJumpChain>,
    ) -> bool {
        let actual = self.proxy_route.as_ref().map(|(_, route)| route);
        let equal_hops = match (actual, chain) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                a.hops().len() == b.hops().len()
                    && a.hops()
                        .iter()
                        .zip(b.hops())
                        .all(|(x, y)| x.host == y.host && x.port == y.port && x.user == y.user)
            }
            _ => false,
        };
        self.endpoint == *endpoint
            && self.user == user
            && self.identity_file.as_deref() == identity
            && equal_hops
            && !self.is_cancelled()
    }

    pub fn cancellation(&self) -> Arc<AtomicBool> {
        self.cancelled.clone()
    }
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
            || self
                .inherited_cancellation
                .as_ref()
                .is_some_and(|token| token.load(Ordering::Acquire))
            || self
                .review_cancellation
                .as_ref()
                .is_some_and(|token| token.load(Ordering::Acquire))
    }

    pub fn list(&self, path: &str) -> Result<Vec<RemoteEntry>, Error> {
        let path = sanitize_remote_path(path)?;
        self.list_directory(&path)
    }

    fn list_directory(&self, path: &str) -> Result<Vec<RemoteEntry>, Error> {
        parse_listing(&self.list_directory_output(path)?, path)
    }

    /// Read the same bounded listing, retaining the reported metadata. This is
    /// one explicit listing command, not a second stat/probe for each row.
    pub fn list_detailed(&self, path: &str) -> Result<Vec<metadata::ListedEntry>, Error> {
        let path = sanitize_remote_path(path)?;
        parse_detailed_listing(&self.list_directory_output(&path)?, &path)
    }

    /// Cancel just this browsing observation, not transfers sharing the client.
    pub fn list_detailed_with_cancellation(
        &self,
        path: &str,
        cancellation: Arc<AtomicBool>,
    ) -> Result<Vec<metadata::ListedEntry>, Error> {
        self.with_cancellation(cancellation).list_detailed(path)
    }

    fn list_directory_output(&self, path: &str) -> Result<String, Error> {
        // `cd` first so names print bare, including relative and home directories.
        let script = if path == "." {
            "ls -lna".to_owned()
        } else {
            format!("cd {}\nls -lna", quote(path))
        };
        self.batch(&script)
    }

    pub fn download(
        &self,
        remote: &str,
        local: &Path,
        policy: ConflictPolicy,
    ) -> Result<(), Error> {
        let remote = sanitize_remote_path(remote)?;
        if local.as_os_str().is_empty() || local.file_name().is_none() {
            return Err(Error::Local);
        }
        let local = std::path::absolute(local).map_err(|_| Error::Local)?;
        if local.exists() && policy == ConflictPolicy::Reject {
            return Err(Error::Collision);
        }
        let parent = local.parent().ok_or(Error::Local)?;
        fs::create_dir_all(parent).map_err(|_| Error::Local)?;
        let staging = tempfile::Builder::new()
            .prefix(".mrw-download-")
            .tempdir_in(parent)
            .map_err(|_| Error::Local)?;
        let stage = staging.path().join("payload");
        let result = self.run_batch(
            &format!("get {} {}", quote(&remote), quote_local(&stage)?),
            BatchLimit::Download(&stage, self.download_idle_timeout),
        );
        result?;
        if self.is_cancelled() {
            return Err(Error::Cancelled);
        }
        if let Ok(meta) = fs::metadata(&stage) {
            self.report_progress(Some(meta.len()), Some(meta.len()));
        }
        commit_download_stage(&stage, &local, policy)
    }

    pub fn upload(&self, local: &Path, remote: &str, policy: ConflictPolicy) -> Result<(), Error> {
        let remote = mutable_remote_path(remote)?;
        let metadata = fs::metadata(local).map_err(|_| Error::Local)?;
        if !metadata.is_file() {
            return Err(Error::Local);
        }
        self.report_progress(None, Some(metadata.len()));
        if policy == ConflictPolicy::Reject && remote_exists(self, &remote)? {
            return Err(Error::Collision);
        }
        let stage = match remote.rsplit_once('/') {
            Some((parent, _)) => format!("{parent}/.mrw-upload-{}", unique_suffix()),
            None => format!(".mrw-upload-{}", unique_suffix()),
        };
        let put = format!("put {} {}", quote_local(local)?, quote(&stage));
        if self.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let result = self.run_batch(&put, BatchLimit::Upload).and_then(|_| {
            if self.is_cancelled() {
                return Err(Error::Cancelled);
            }
            // Publication is a short commit step. Do not interrupt it midway and
            // then claim a cancellation even though the destination was published.
            self.independent(self.timeout)
                .batch(&upload_commit(&stage, &remote, policy))
                .map(|_| ())
        });
        if result.is_err() || policy == ConflictPolicy::Reject {
            self.cleanup_upload_stage(&stage)?;
        }
        result
    }

    /// Remove one remote file or directory after the caller has selected its kind.
    /// Recursive deletion is deliberately unsupported to avoid accidental tree removal.
    pub fn delete(&self, path: &str, kind: EntryKind) -> Result<(), Error> {
        let path = mutable_remote_path(path)?;
        let command = match kind {
            EntryKind::Directory => format!("rmdir {}", quote(&path)),
            EntryKind::File | EntryKind::Symlink | EntryKind::Other => {
                format!("rm {}", quote(&path))
            }
        };
        self.batch(&command).map(|_| ())
    }

    pub fn delete_file(&self, path: &str) -> Result<(), Error> {
        self.delete(path, EntryKind::File)
    }

    pub fn delete_directory(&self, path: &str) -> Result<(), Error> {
        self.delete(path, EntryKind::Directory)
    }

    /// Replace delegates to server rename. Reject uses a no-clobber hard link
    /// followed by unlink, not an atomic move. If unlink fails, both names may
    /// remain; callers should refresh the listing. The source must not be edited
    /// or replaced by another writer during the operation.
    pub fn rename(&self, from: &str, to: &str, policy: ConflictPolicy) -> Result<(), Error> {
        let from = mutable_remote_path(from)?;
        let to = mutable_remote_path(to)?;
        if from == to {
            return Ok(());
        }
        if policy == ConflictPolicy::Replace {
            return self
                .batch(&format!("rename {} {}", quote(&from), quote(&to)))
                .map(|_| ());
        }
        match remote_entry(self, &from)? {
            Some(entry) if entry.kind == EntryKind::File => {}
            Some(_) => return Err(Error::UnsupportedRename),
            None => return Err(Error::Remote),
        }
        if remote_exists(self, &to)? {
            return Err(Error::Collision);
        }
        if self.is_cancelled() {
            return Err(Error::Cancelled);
        }
        self.rename_file_no_replace(&from, &to)
    }

    fn rename_file_no_replace(&self, from: &str, to: &str) -> Result<(), Error> {
        // Existing destination (even one created after preflight) makes ln
        // fail before rm is reached. Never fall back to a replacing rename.
        let script = format!("ln {} {}\nrm {}", quote(from), quote(to), quote(from));
        self.independent(self.timeout).batch(&script).map(|_| ())
    }

    pub fn mkdir(&self, path: &str) -> Result<(), Error> {
        let path = mutable_remote_path(path)?;
        self.batch(&format!("mkdir {}", quote(&path))).map(|_| ())
    }

    fn with_cancellation(&self, cancellation: Arc<AtomicBool>) -> Self {
        Self {
            endpoint: self.endpoint.clone(),
            user: self.user.clone(),
            known_hosts: self.known_hosts.clone(),
            agent_socket: self.agent_socket.clone(),
            cancelled: cancellation,
            inherited_cancellation: Some(self.cancelled.clone()),
            review_cancellation: self.review_cancellation.clone(),
            timeout: self.timeout,
            download_idle_timeout: self.download_idle_timeout,
            progress: None,
            identity_file: self.identity_file.clone(),
            proxy_route: self.proxy_route.clone(),
            #[cfg(test)]
            bandwidth_limit_kbit: self.bandwidth_limit_kbit,
        }
    }

    fn independent(&self, timeout: Duration) -> Self {
        let mut client = self.with_cancellation(Arc::default());
        client.inherited_cancellation = None;
        client.review_cancellation = None;
        client.timeout = timeout;
        client
    }

    fn cleanup_upload_stage(&self, stage: &str) -> Result<(), Error> {
        let mut client = self.independent(CLEANUP_TIMEOUT);
        let started = Instant::now();
        if client.batch(&format!("rm {}", quote(stage))).is_ok() {
            return Ok(());
        }
        // Cancellation may have happened before the server created the stage.
        client.timeout = CLEANUP_TIMEOUT.saturating_sub(started.elapsed());
        if client.timeout.is_zero() {
            return Err(Error::Cleanup);
        }
        match remote_exists(&client, stage) {
            Ok(false) => Ok(()),
            _ => Err(Error::Cleanup),
        }
    }

    fn report_progress(&self, bytes_transferred: Option<u64>, total_bytes: Option<u64>) {
        if let Some(target) = &self.progress {
            update_snapshot(&target.jobs, target.id, |job| {
                job.bytes_transferred = bytes_transferred.or(job.bytes_transferred);
                job.total_bytes = total_bytes.or(job.total_bytes);
            });
        }
    }

    fn batch(&self, script: &str) -> Result<String, Error> {
        self.run_batch(script, BatchLimit::Fixed(self.timeout))
    }

    fn run_batch(&self, script: &str, limit: BatchLimit<'_>) -> Result<String, Error> {
        if self.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let destination = format!("{}@{}", self.user, self.endpoint.address);
        let route_dir = self
            .proxy_route
            .as_ref()
            .map(|_| ssh::transport_directory())
            .transpose()
            .map_err(|_| Error::Local)?;
        let route = if let Some((dir, (store, chain))) =
            route_dir.as_ref().zip(self.proxy_route.as_ref())
        {
            let endpoint = ssh::Endpoint::new(&self.endpoint.address, self.endpoint.port)
                .map_err(|_| Error::InvalidEndpoint)?;
            Some(
                ssh::prepare_jump_route(dir.path(), store, &endpoint, chain)
                    .map_err(|_| Error::Remote)?,
            )
        } else {
            None
        };
        let mut command = Command::new("/usr/bin/sftp");
        command.arg("-F").arg(
            route
                .as_ref()
                .map_or(Path::new("/dev/null"), |route| &route.config),
        );
        command.args(["-b", "-", "-P", &self.endpoint.port.to_string()]);
        #[cfg(test)]
        if let Some(limit) = self.bandwidth_limit_kbit {
            command.args(["-l", &limit.to_string()]);
        }
        for option in [
            "BatchMode=yes",
            "ConnectTimeout=30",
            "PasswordAuthentication=no",
            "KbdInteractiveAuthentication=no",
            "IdentityAgent=SSH_AUTH_SOCK",
            "IdentityFile=none",
            "GlobalKnownHostsFile=none",
            "StrictHostKeyChecking=yes",
            "ClearAllForwardings=yes",
            "PermitLocalCommand=no",
        ] {
            command.args(["-o", option]);
        }
        if let Some(identity) = &self.identity_file {
            let identity = ssh::validate_identity_file(identity).map_err(|_| Error::Local)?;
            command
                .arg("-i")
                .arg(identity)
                .args(["-o", "IdentitiesOnly=yes"]);
        }
        if let Some(route) = &route {
            command.args(["-J", &route.argument]);
        } else {
            command.args(["-o", &ssh::known_hosts_option(&self.known_hosts)]);
        }
        command.args(["--", &destination]);
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", "/dev/null")
            // UTF-8 names print as-is; every other category (messages, dates) stays C.
            .env(
                "LC_CTYPE",
                if cfg!(target_os = "macos") {
                    "en_US.UTF-8"
                } else {
                    "C.UTF-8"
                },
            );
        if let Some(agent) = &self.agent_socket {
            command.env("SSH_AUTH_SOCK", agent);
        } else if self.identity_file.is_none() || route.is_some() {
            return Err(Error::Process);
        }
        // sftp starts ssh as a child; interrupt the whole group before joining
        // pipe readers or performing any cleanup on a fresh connection.
        command
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|_| Error::Process)?;
        let mut stdin = child.stdin.take().expect("piped stdin");
        let input = format!("{script}\nquit\n");
        let writer = thread::spawn(move || stdin.write_all(input.as_bytes()));
        let stdout = child.stdout.take().ok_or(Error::Process)?;
        let stderr = child.stderr.take().ok_or(Error::Process)?;
        let out = thread::spawn(|| read_bounded(stdout));
        let err = thread::spawn(|| read_bounded(stderr));
        let mut deadline = BatchDeadline::new(limit, Instant::now());
        let result = loop {
            if self.is_cancelled() {
                break Err(Error::Cancelled);
            }
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) => {}
                Err(_) => break Err(Error::Process),
            }
            let previous_bytes = deadline.bytes;
            let expired = deadline.expired(Instant::now());
            if deadline.bytes != previous_bytes {
                self.report_progress(Some(deadline.bytes), None);
            }
            if expired {
                break Err(Error::Timeout);
            }
            thread::sleep(Duration::from_millis(10));
        };
        if result.is_err() {
            // SAFETY: this still-owned child was started in a new group with PGID = PID.
            unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
            let _ = child.wait();
        }
        let written = writer.join();
        let stdout = out.join();
        let stderr = err.join();
        let status = result?;
        let stdout = stdout.map_err(|_| Error::Process)??;
        let _ = stderr.map_err(|_| Error::Process)??;
        if !status.success() {
            return Err(Error::Remote);
        }
        written
            .map_err(|_| Error::Process)?
            .map_err(|_| Error::Process)?;
        String::from_utf8(stdout).map_err(|_| Error::Remote)
    }
}

fn mutable_remote_path(path: &str) -> Result<String, Error> {
    let path = sanitize_remote_path(path)?;
    if path == "/" || path == "." || path == ".." {
        return Err(Error::InvalidPath);
    }
    Ok(path)
}

/// A bounded-in-memory queue that executes SFTP transfers off the UI thread.
/// Each job has an independent cancellation token and exposes snapshots for presentation.
pub struct TransferQueue {
    next_id: AtomicU64,
    jobs: Arc<Mutex<Vec<TransferSnapshot>>>,
    cancellations: Arc<Mutex<std::collections::HashMap<u64, Arc<AtomicBool>>>>,
    running: Arc<AtomicBool>,
    reviewed_ids: Mutex<std::collections::HashSet<u64>>,
}

impl Default for TransferQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl TransferQueue {
    pub fn new() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            jobs: Arc::new(Mutex::new(Vec::new())),
            cancellations: Arc::new(Mutex::new(std::collections::HashMap::new())),
            running: Arc::new(AtomicBool::new(false)),
            reviewed_ids: Mutex::new(std::collections::HashSet::new()),
        }
    }

    pub fn snapshot(&self) -> Vec<TransferSnapshot> {
        self.jobs
            .lock()
            .expect("transfer queue lock poisoned")
            .clone()
    }

    pub fn enqueue_download(
        &self,
        client: Arc<SftpClient>,
        remote: &str,
        local: &Path,
        policy: ConflictPolicy,
    ) -> Result<u64, Error> {
        let remote = sanitize_remote_path(remote)?;
        let local = local.to_str().ok_or(Error::Local)?.to_owned();
        self.enqueue(client, TransferKind::Download, remote, local, policy)
    }

    pub fn enqueue_upload(
        &self,
        client: Arc<SftpClient>,
        local: &Path,
        remote: &str,
        policy: ConflictPolicy,
    ) -> Result<u64, Error> {
        let local = local.to_str().ok_or(Error::Local)?.to_owned();
        let remote = sanitize_remote_path(remote)?;
        self.enqueue(client, TransferKind::Upload, local, remote, policy)
    }

    /// Submit one consumed review as an atomic no-clobber batch. The caller's
    /// guard is a local immutable connection/saved-route check, never a remote
    /// command. It is checked before reserving and before each worker starts,
    /// and again after private staging, before sending any remote upload.
    pub fn enqueue_reviewed_uploads(
        &self,
        client: Arc<SftpClient>,
        batch: plan::ReviewedBatch,
        review_cancellation: Arc<AtomicBool>,
        guard: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Result<Vec<u64>, Error> {
        if batch.scope.endpoint != client.endpoint
            || batch.scope.username != client.user
            || client.is_cancelled()
            || review_cancellation.load(Ordering::Acquire)
            || !guard()
        {
            return Err(Error::Cancelled);
        }
        if batch.jobs.is_empty() || batch.jobs.len() > plan::MAX_PLAN_ITEMS {
            return Err(Error::InvalidPath);
        }
        let mut rows = Vec::with_capacity(batch.jobs.len());
        for item in batch.jobs {
            let source = item.source().to_str().ok_or(Error::Local)?.to_owned();
            let destination = mutable_remote_path(&item.destination)?;
            if destination != item.destination {
                return Err(Error::InvalidPath);
            }
            rows.push((item, source, destination));
        }
        let count = rows.len();
        let mut jobs = self.jobs.lock().expect("transfer queue lock poisoned");
        if jobs
            .len()
            .checked_add(count)
            .is_none_or(|total| total > MAX_QUEUE)
        {
            return Err(Error::OutputLimit);
        }
        // All enqueue paths hold the jobs lock while reserving IDs.
        let first = self.next_id.load(Ordering::Relaxed);
        let next = first.checked_add(count as u64).ok_or(Error::OutputLimit)?;
        self.next_id.store(next, Ordering::Relaxed);
        let mut cancellations = self
            .cancellations
            .lock()
            .expect("transfer queue lock poisoned");
        let mut reviewed_ids = self
            .reviewed_ids
            .lock()
            .expect("transfer queue lock poisoned");
        let mut work = Vec::with_capacity(count);
        let mut ids = Vec::with_capacity(count);
        for (offset, (item, source, destination)) in rows.into_iter().enumerate() {
            let id = first + offset as u64;
            let token = Arc::new(AtomicBool::new(false));
            jobs.push(TransferSnapshot {
                id,
                kind: TransferKind::Upload,
                source,
                destination,
                status: TransferStatus::Queued,
                bytes_transferred: None,
                total_bytes: Some(item.size()),
            });
            cancellations.insert(id, token.clone());
            work.push((id, item, token));
            reviewed_ids.insert(id);
            ids.push(id);
        }
        drop(reviewed_ids);
        drop(cancellations);
        drop(jobs);
        let snapshots = self.jobs.clone();
        let tokens = self.cancellations.clone();
        let running = self.running.clone();
        let spawned = thread::Builder::new()
            .name("reviewed-upload-batch".into())
            .spawn(move || {
                for (id, item, token) in work {
                    let canceled = || {
                        token.load(Ordering::Acquire)
                            || review_cancellation.load(Ordering::Acquire)
                            || client.is_cancelled()
                    };
                    // Preserve existing one-subprocess queue concurrency. One
                    // batch owns one worker rather than a waiting thread per file.
                    let acquired = loop {
                        if canceled() {
                            break false;
                        }
                        if !running.swap(true, Ordering::AcqRel) {
                            break true;
                        }
                        thread::sleep(Duration::from_millis(30));
                    };
                    let result = if !acquired || canceled() || !guard() {
                        Err(Error::Cancelled)
                    } else {
                        update_transfer(&snapshots, id, TransferStatus::Running);
                        // Copy actual reviewed bytes first. Local copy progress
                        // is not remote progress and is intentionally not shown.
                        item.local.stage(canceled).and_then(|stage| {
                            if canceled() || !guard() {
                                return Err(Error::Cancelled);
                            }
                            let mut operation = client.with_cancellation(token.clone());
                            operation.review_cancellation = Some(review_cancellation.clone());
                            operation.progress = Some(ProgressTarget {
                                jobs: snapshots.clone(),
                                id,
                            });
                            operation.upload(
                                stage.path(),
                                &item.destination,
                                ConflictPolicy::Reject,
                            )
                        })
                    };
                    let status = match result {
                        Ok(()) => TransferStatus::Succeeded,
                        Err(Error::Cancelled) => TransferStatus::Cancelled,
                        Err(error) => TransferStatus::Failed(error),
                    };
                    update_snapshot(&snapshots, id, |row| {
                        row.status = status;
                        if status == TransferStatus::Succeeded {
                            row.bytes_transferred = Some(item.size());
                            row.total_bytes = Some(item.size());
                        }
                    });
                    if acquired {
                        running.store(false, Ordering::Release);
                    }
                    tokens
                        .lock()
                        .expect("transfer queue lock poisoned")
                        .remove(&id);
                }
            });
        if spawned.is_err() {
            {
                let mut tokens = self
                    .cancellations
                    .lock()
                    .expect("transfer queue lock poisoned");
                for id in &ids {
                    tokens.remove(id);
                }
            }
            for id in &ids {
                update_transfer(&self.jobs, *id, TransferStatus::Failed(Error::Local));
            }
            return Err(Error::Local);
        }
        Ok(ids)
    }

    /// Reviewed batches never expose a replace/replay capability, including
    /// the interval before their IDs have been delivered back to the UI.
    pub fn is_reviewed(&self, id: u64) -> bool {
        self.reviewed_ids
            .lock()
            .expect("transfer queue lock poisoned")
            .contains(&id)
    }

    pub fn cancel(&self, id: u64) -> bool {
        let Some(token) = self
            .cancellations
            .lock()
            .expect("transfer queue lock poisoned")
            .get(&id)
            .cloned()
        else {
            return false;
        };
        token.store(true, Ordering::Release);
        true
    }

    fn enqueue(
        &self,
        client: Arc<SftpClient>,
        kind: TransferKind,
        source: String,
        destination: String,
        policy: ConflictPolicy,
    ) -> Result<u64, Error> {
        let mut jobs = self.jobs.lock().expect("transfer queue lock poisoned");
        if jobs.len() >= MAX_QUEUE {
            return Err(Error::OutputLimit);
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let token = Arc::new(AtomicBool::new(false));
        jobs.push(TransferSnapshot {
            id,
            kind,
            source: source.clone(),
            destination: destination.clone(),
            status: TransferStatus::Queued,
            bytes_transferred: None,
            total_bytes: None,
        });
        drop(jobs);
        self.cancellations
            .lock()
            .expect("transfer queue lock poisoned")
            .insert(id, token.clone());
        let jobs = self.jobs.clone();
        let cancellations = self.cancellations.clone();
        let running = self.running.clone();
        thread::spawn(move || {
            // Keep one SFTP subprocess active at a time. This preserves ordering and
            // prevents several transfers from racing over the same destination.
            loop {
                if token.load(Ordering::Acquire) {
                    update_transfer(&jobs, id, TransferStatus::Cancelled);
                    cancellations
                        .lock()
                        .expect("transfer queue lock poisoned")
                        .remove(&id);
                    return;
                }
                if !running.swap(true, Ordering::AcqRel) {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            update_transfer(&jobs, id, TransferStatus::Running);
            let mut operation_client = client.with_cancellation(token.clone());
            operation_client.progress = Some(ProgressTarget {
                jobs: jobs.clone(),
                id,
            });
            let result = match kind {
                TransferKind::Download => operation_client.download(
                    Path::new(&source).to_str().unwrap_or_default(),
                    Path::new(&destination),
                    policy,
                ),
                TransferKind::Upload => {
                    operation_client.upload(Path::new(&source), &destination, policy)
                }
            };
            let status = match result {
                Ok(()) => TransferStatus::Succeeded,
                Err(Error::Cancelled) => TransferStatus::Cancelled,
                Err(error) => TransferStatus::Failed(error),
            };
            update_transfer(&jobs, id, status);
            running.store(false, Ordering::Release);
            cancellations
                .lock()
                .expect("transfer queue lock poisoned")
                .remove(&id);
        });
        Ok(id)
    }

    /// Request cancellation for every queued or running transfer and wait for
    /// workers to publish a terminal status. This is used during app shutdown
    /// so no SFTP child process is left behind.
    pub fn cancel_all_and_wait(&self, timeout: Duration) -> bool {
        let tokens = self
            .cancellations
            .lock()
            .expect("transfer queue lock poisoned")
            .values()
            .cloned()
            .collect::<Vec<_>>();
        for token in tokens {
            token.store(true, Ordering::Release);
        }
        let deadline = Instant::now() + timeout;
        loop {
            let drained = self
                .jobs
                .lock()
                .expect("transfer queue lock poisoned")
                .iter()
                .all(|job| {
                    matches!(
                        job.status,
                        TransferStatus::Succeeded
                            | TransferStatus::Failed(_)
                            | TransferStatus::Cancelled
                    )
                });
            if drained {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

fn update_transfer(jobs: &Mutex<Vec<TransferSnapshot>>, id: u64, status: TransferStatus) {
    update_snapshot(jobs, id, |job| job.status = status);
}

fn update_snapshot(
    jobs: &Mutex<Vec<TransferSnapshot>>,
    id: u64,
    update: impl FnOnce(&mut TransferSnapshot),
) {
    if let Some(job) = jobs
        .lock()
        .expect("transfer queue lock poisoned")
        .iter_mut()
        .find(|job| job.id == id)
    {
        update(job);
    }
}

fn remote_exists(client: &SftpClient, remote: &str) -> Result<bool, Error> {
    remote_entry(client, remote).map(|entry| entry.is_some())
}

fn remote_entry(client: &SftpClient, remote: &str) -> Result<Option<RemoteEntry>, Error> {
    let (parent, name) = match remote.rsplit_once('/') {
        Some(("", name)) => ("/", name),
        Some((parent, name)) => (parent, name),
        None => (".", remote),
    };
    Ok(client
        .list_directory(parent)?
        .into_iter()
        .find(|entry| entry.name == name))
}

fn commit_download_stage(
    stage: &Path,
    destination: &Path,
    policy: ConflictPolicy,
) -> Result<(), Error> {
    let result = match policy {
        ConflictPolicy::Replace => fs::rename(stage, destination).map_err(|_| Error::Local),
        ConflictPolicy::Reject => {
            // The stage is created in the destination directory. A hard link is
            // an atomic no-replace publication on the same filesystem, so a
            // concurrent creator cannot be overwritten between the existence
            // check and the final publication.
            fs::hard_link(stage, destination)
                .map_err(|error| {
                    if error.kind() == std::io::ErrorKind::AlreadyExists {
                        Error::Collision
                    } else {
                        Error::Local
                    }
                })
                .and_then(|_| fs::remove_file(stage).map_err(|_| Error::Local))
        }
    };
    if result.is_err() {
        let _ = fs::remove_file(stage);
    }
    result
}

fn upload_commit(stage: &str, destination: &str, policy: ConflictPolicy) -> String {
    // Linking the staged file publishes it without clobbering an existing
    // destination. Servers/filesystems without hard-link support fail safely.
    let verb = match policy {
        ConflictPolicy::Reject => "ln",
        ConflictPolicy::Replace => "rename",
    };
    format!("{verb} {} {}", quote(stage), quote(destination))
}

fn quote_local(path: &Path) -> Result<String, Error> {
    let path = std::path::absolute(path).map_err(|_| Error::Local)?;
    let path = path.to_str().ok_or(Error::Local)?;
    if path.chars().any(char::is_control) || path.contains(['*', '?', '[', ']', '\\']) {
        return Err(Error::Local);
    }
    Ok(quote(path))
}

fn read_bounded<R: Read>(reader: R) -> Result<Vec<u8>, Error> {
    let mut data = Vec::new();
    reader
        .take((OUTPUT_LIMIT + 1) as u64)
        .read_to_end(&mut data)
        .map_err(|_| Error::Process)?;
    if data.len() > OUTPUT_LIMIT {
        Err(Error::OutputLimit)
    } else {
        Ok(data)
    }
}

pub fn sanitize_remote_path(path: &str) -> Result<String, Error> {
    if path.is_empty()
        || path.len() > MAX_REMOTE_PATH_BYTES
        || path.starts_with('-')
        // OpenSSH applies globbing to some quoted path operands. Reject
        // ambiguous operands rather than acting on a different file.
        || path.chars().any(char::is_control)
        || path.contains(['*', '?', '[', ']', '\\'])
    {
        return Err(Error::InvalidPath);
    }
    let mut clean = path.to_owned();
    // A path containing a parent traversal component can escape the directory
    // selected by the caller. SFTP already supports absolute and relative paths,
    // so rejecting only the traversal component preserves both forms safely.
    if clean
        .split('/')
        .any(|component| component == ".." || component == ".")
    {
        return Err(Error::InvalidPath);
    }
    while clean.len() > 1 && clean.ends_with('/') {
        clean.pop();
    }
    Ok(clean)
}

fn quote(path: &str) -> String {
    format!("\"{}\"", path.replace('\\', "\\\\").replace('"', "\\\""))
}

fn unique_suffix() -> String {
    static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "{}-{now}-{}",
        std::process::id(),
        NEXT_STAGE.fetch_add(1, Ordering::Relaxed)
    )
}

/// Parses `sftp ls -lna` output. `name` is the bare file name. An entry whose
/// name cannot be represented safely has an empty `path`, so every operation on
/// it fails with `InvalidPath` instead of touching a different file.
pub fn parse_listing(output: &str, directory: &str) -> Result<Vec<RemoteEntry>, Error> {
    parse_listing_rows(output, directory)
}

/// Metadata is only the server-reported listing observation, not verified ACLs,
/// owner identities, canonical symlink targets or a fresh stat of the target.
pub fn parse_detailed_listing(
    output: &str,
    directory: &str,
) -> Result<Vec<metadata::ListedEntry>, Error> {
    parse_listing_rows(output, directory)
}

// Keep legacy transport preflights allocation-light; only the detailed view
// constructs extra metadata strings. Both share exactly one name/path parser.
trait ListingRow {
    fn from_fields(entry: RemoteEntry, fields: [&str; 8]) -> Self;
    fn item(&self) -> &RemoteEntry;
    fn item_mut(&mut self) -> &mut RemoteEntry;
}
impl ListingRow for RemoteEntry {
    fn from_fields(entry: RemoteEntry, _fields: [&str; 8]) -> Self {
        entry
    }
    fn item(&self) -> &RemoteEntry {
        self
    }
    fn item_mut(&mut self) -> &mut RemoteEntry {
        self
    }
}
impl ListingRow for metadata::ListedEntry {
    fn from_fields(entry: RemoteEntry, fields: [&str; 8]) -> Self {
        Self {
            entry,
            metadata: metadata::Metadata::from_columns(fields),
        }
    }
    fn item(&self) -> &RemoteEntry {
        &self.entry
    }
    fn item_mut(&mut self) -> &mut RemoteEntry {
        &mut self.entry
    }
}
fn parse_listing_rows<T: ListingRow>(output: &str, directory: &str) -> Result<Vec<T>, Error> {
    let directory = if directory == "." {
        ".".to_owned()
    } else {
        sanitize_remote_path(directory)?
    };
    let prefix = if directory == "/" {
        "/".to_owned()
    } else {
        format!("{directory}/")
    };
    if output
        .chars()
        .any(|character| character == '\r' || character == '\0')
    {
        return Err(Error::InvalidListing);
    }
    let mut entries = Vec::new();
    for line in output.lines() {
        if line.is_empty()
            || line.starts_with("sftp>")
            || line.starts_with("total ")
            || line.starts_with("Changing to:")
        {
            continue;
        }
        // Eight columns, then exactly one space; the rest is the name, verbatim.
        let mut rest = line;
        let mut fields = [""; 8];
        for field in &mut fields {
            rest = rest.trim_start_matches(' ');
            let end = rest.find(' ').ok_or(Error::InvalidListing)?;
            (*field, rest) = rest.split_at(end);
        }
        let printed = rest
            .strip_prefix(' ')
            .filter(|name| !name.is_empty())
            .ok_or(Error::InvalidListing)?;
        let kind = match fields[0].as_bytes().first() {
            Some(b'-') => EntryKind::File,
            Some(b'd') => EntryKind::Directory,
            Some(b'l') => EntryKind::Symlink,
            Some(b'b' | b'c' | b'p' | b's') => EntryKind::Other,
            _ => return Err(Error::InvalidListing),
        };
        let size = fields[4].parse().map_err(|_| Error::InvalidListing)?;

        let bytes = decode_octal(printed);
        let bytes = bytes.strip_prefix(prefix.as_bytes()).unwrap_or(&bytes);
        if matches!(bytes, b"." | b"..") {
            continue;
        }
        // The server is untrusted: a name is one path component.
        if bytes.is_empty() || bytes.contains(&b'/') {
            return Err(Error::InvalidListing);
        }
        let (name, path) = match std::str::from_utf8(bytes) {
            Ok(name) if !name.chars().any(char::is_control) => {
                let path = match directory.as_str() {
                    "." => name.to_owned(),
                    _ => format!("{prefix}{name}"),
                };
                (name.to_owned(), path)
            }
            _ => {
                let printed = printed.strip_prefix(&prefix).unwrap_or(printed);
                let shown = printed
                    .chars()
                    .map(|ch| {
                        if ch.is_control() {
                            ch.escape_default().to_string()
                        } else {
                            ch.to_string()
                        }
                    })
                    .collect();
                (shown, String::new())
            }
        };
        entries.push(T::from_fields(
            RemoteEntry {
                name,
                path,
                kind,
                size,
            },
            fields,
        ));
    }
    // sftp does not escape a literal backslash, so a file named "\303\251" and
    // one named "é" can decode alike. Neither is safe to act on then.
    let mut seen = std::collections::HashSet::new();
    let repeated: std::collections::HashSet<String> = entries
        .iter()
        .filter(|entry| !seen.insert(entry.item().name.as_str()))
        .map(|entry| entry.item().name.clone())
        .collect();
    for entry in &mut entries {
        if repeated.contains(&entry.item().name) {
            entry.item_mut().path.clear();
        }
    }
    Ok(entries)
}

/// Turns the `\ooo` escapes sftp prints for unprintable bytes back into bytes.
fn decode_octal(printed: &str) -> Vec<u8> {
    let mut rest = printed.as_bytes();
    let mut bytes = Vec::with_capacity(rest.len());
    while let Some((&first, tail)) = rest.split_first() {
        match rest {
            [
                b'\\',
                a @ b'0'..=b'3',
                b @ b'0'..=b'7',
                c @ b'0'..=b'7',
                tail @ ..,
            ] => {
                bytes.push((a - b'0') * 64 + (b - b'0') * 8 + (c - b'0'));
                rest = tail;
            }
            _ => {
                bytes.push(first);
                rest = tail;
            }
        }
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    // Keep the module name under tests::loopback_ for run-ssh-fixture.sh.
    mod loopback_reviewed;

    #[test]
    fn download_deadline_moves_only_when_staging_grows() {
        let temp = tempfile::tempdir().unwrap();
        let stage = temp.path().join("payload");
        let start = Instant::now();
        let idle = Duration::from_secs(2);
        let mut deadline = BatchDeadline::new(BatchLimit::Download(&stage, idle), start);
        for second in 1..=5 {
            fs::write(&stage, vec![0; second]).unwrap();
            assert!(!deadline.expired(start + Duration::from_secs(second as u64)));
        }
        assert!(deadline.expired(start + Duration::from_secs(7)));
        assert!(BatchDeadline::new(BatchLimit::Fixed(idle), start).expired(start + idle));
        assert!(!BatchDeadline::new(BatchLimit::Upload, start).expired(start + idle * 100));
    }

    #[test]
    fn paths_reject_batch_injection_and_trim_slashes() {
        assert_eq!(sanitize_remote_path("/var/tmp///").unwrap(), "/var/tmp");
        assert_eq!(sanitize_remote_path("/x\ny"), Err(Error::InvalidPath));
        assert_eq!(sanitize_remote_path(""), Err(Error::InvalidPath));
        assert_eq!(
            sanitize_remote_path("/var/tmp/../secret"),
            Err(Error::InvalidPath)
        );
        assert_eq!(sanitize_remote_path("/var/./tmp"), Err(Error::InvalidPath));
        assert_eq!(sanitize_remote_path("../secret"), Err(Error::InvalidPath));
        assert_eq!(
            sanitize_remote_path(&"x".repeat(MAX_REMOTE_PATH_BYTES + 1)),
            Err(Error::InvalidPath)
        );
    }

    #[test]
    fn listing_preserves_unicode_and_spaces() {
        let rows = parse_listing("drwxr-xr-x 2 user staff 4096 Jan 01 00:00 Dữ liệu\n-rw-r--r-- 1 user staff 7 Jan 01 00:00 report final.txt\n", "/home").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].kind, EntryKind::Directory);
        assert_eq!(rows[1].name, "report final.txt");
    }

    // Lines captured from macOS OpenSSH `sftp -b` against its own sftp-server.
    const UTF8_OUTPUT: &str = concat!(
        "sftp> ls -lna \"/srv/thư mục  a\"\n",
        "-rw-r--r--    ? 502      0               1 Dec 29 23:42 /srv/thư mục  a/ lead trail \n",
        "drwxr-xr-x    ? 502      0             352 Dec 29 23:42 /srv/thư mục  a/.\n",
        "drwx------    ? 502      0              96 Dec 29 23:42 /srv/thư mục  a/..\n",
        "-rw-r--r--    ? 502      0               1 Dec 29 23:42 /srv/thư mục  a/Tệp  nhiều   cách.txt\n",
        "-rw-r--r--    ? 502      0               1 Dec 29 23:42 /srv/thư mục  a/a -> b\n",
        "lrwxr-xr-x    ? 502      0               6 Dec 29 23:42 /srv/thư mục  a/liên kết\n",
        "-rw-r--r--    ? 502      0               0 Jan  1  2020 /srv/thư mục  a/old\n",
    );

    fn names_and_paths(rows: &[RemoteEntry]) -> Vec<(&str, &str)> {
        rows.iter()
            .map(|row| (row.name.as_str(), row.path.as_str()))
            .collect()
    }

    #[test]
    fn listing_of_a_subfolder_keeps_bare_names_exactly() {
        let rows = parse_listing(UTF8_OUTPUT, "/srv/thư mục  a").unwrap();
        assert_eq!(
            names_and_paths(&rows),
            [
                (" lead trail ", "/srv/thư mục  a/ lead trail "),
                (
                    "Tệp  nhiều   cách.txt",
                    "/srv/thư mục  a/Tệp  nhiều   cách.txt"
                ),
                ("a -> b", "/srv/thư mục  a/a -> b"),
                ("liên kết", "/srv/thư mục  a/liên kết"),
                ("old", "/srv/thư mục  a/old"),
            ]
        );
        assert_eq!(rows[3].kind, EntryKind::Symlink);
    }

    #[test]
    fn listing_accepts_bare_names_at_any_directory() {
        let output = "-rw-r--r--    ? 502      0               1 Dec 29 23:42  lead\n";
        for (directory, path) in [("/", "/ lead"), (".", " lead"), ("/a b", "/a b/ lead")] {
            let rows = parse_listing(output, directory).unwrap();
            assert_eq!(names_and_paths(&rows), [(" lead", path)]);
        }
    }

    #[test]
    fn listing_decodes_octal_names_and_prefix() {
        let line = |name: &str| format!("-rw-r--r--    ? 502      0  1 Dec 29 23:42 {name}\n");
        let escaped =
            line("/srv/th\\306\\260 m\\341\\273\\245c/T\\341\\273\\207p  nhi\\341\\273\\201u.txt");
        let rows = parse_listing(&escaped, "/srv/thư mục").unwrap();
        assert_eq!(
            names_and_paths(&rows),
            [("Tệp  nhiều.txt", "/srv/thư mục/Tệp  nhiều.txt")]
        );
    }

    #[test]
    fn listing_shows_unrepresentable_names_without_making_them_operable() {
        let line = |name: &str| format!("-rw-r--r-- 1 u g 1 Jan 1 00:00 {name}\n");
        // Invalid UTF-8, a control character, and two rows that decode alike.
        let output = [
            line("caf\\351"),
            line("tab\there"),
            line("é"),
            line("\\303\\251"),
        ]
        .concat();
        let rows = parse_listing(&output, "/d").unwrap();
        assert_eq!(
            names_and_paths(&rows),
            [("caf\\351", ""), ("tab\\there", ""), ("é", ""), ("é", "")]
        );
        for row in rows {
            assert_eq!(sanitize_remote_path(&row.path), Err(Error::InvalidPath));
        }
    }

    #[test]
    fn listing_rejects_names_that_leave_the_directory() {
        for name in ["/etc/passwd", "sub/file", "/d/sub/file", "x\\057y"] {
            let output = format!("-rw-r--r-- 1 u g 1 Jan 1 00:00 {name}\n");
            assert_eq!(
                parse_listing(&output, "/d"),
                Err(Error::InvalidListing),
                "{name}"
            );
        }
    }

    #[test]
    fn listing_rejects_control_or_malformed_rows() {
        assert_eq!(
            parse_listing("-rw-r--r-- 1 u g 3 Jan 1 00:00 bad\nname\n", "/"),
            Err(Error::InvalidListing)
        );
        assert_eq!(
            parse_listing("-rw-r--r-- 1 u g 3 Jan 1 00:00 bad\r\n", "/"),
            Err(Error::InvalidListing)
        );
    }

    #[test]
    fn parses_macos_sftp_listing() {
        let output = "sftp> ls -lna \\\"/\\\"\ndrwxr-xr-x    ? 0        0             736 Dec 12 09:54 /.\ndrwxr-xr-x    ? 0        0             736 Dec 12 09:54 /..\nlrwxr-xr-x    ? 0        0              80 Dec 12 09:54 /.VolumeIcon.icns\n";
        for line in output.lines() {
            if !line.starts_with("sftp>") {
                assert!(parse_listing(line, "/").is_ok(), "{line:?}");
            }
        }
        assert_eq!(parse_listing(output, "/").unwrap().len(), 1);
    }

    #[test]
    fn endpoint_and_user_are_strict() {
        assert!(Endpoint::new("example.test", 22).is_ok());
        assert!(Endpoint::new("ssh://example.test", 22).is_err());
        assert!(
            SftpClient::new(Endpoint::new("example.test", 22).unwrap(), "-o", "/tmp/kh").is_err()
        );
    }

    #[test]
    fn mutations_reject_root_and_control_names_before_spawning_sftp() {
        let client = SftpClient::new(
            Endpoint::new("example.test", 22).unwrap(),
            "agent",
            "/tmp/known_hosts",
        )
        .unwrap();
        assert_eq!(
            client.delete("/", EntryKind::Directory),
            Err(Error::InvalidPath)
        );
        assert_eq!(client.mkdir("/"), Err(Error::InvalidPath));
        assert_eq!(
            client.rename("/a", "/b\n", ConflictPolicy::Reject),
            Err(Error::InvalidPath)
        );
        assert_eq!(client.rename("/a", "/a", ConflictPolicy::Reject), Ok(()));
    }

    #[test]
    fn transfer_snapshot_is_typed_and_queue_ids_are_monotonic() {
        let queue = TransferQueue::new();
        let client = Arc::new(
            SftpClient::new(
                Endpoint::new("example.test", 22).unwrap(),
                "agent",
                "/tmp/known_hosts",
            )
            .unwrap(),
        );
        let first = queue
            .enqueue_upload(
                client.clone(),
                Path::new("/tmp/missing"),
                "/tmp/missing",
                ConflictPolicy::Reject,
            )
            .unwrap();
        let second = queue
            .enqueue_upload(
                client,
                Path::new("/tmp/missing-2"),
                "/tmp/missing-2",
                ConflictPolicy::Reject,
            )
            .unwrap();
        assert!(second > first);
        let snapshots = queue.snapshot();
        assert_eq!(snapshots.len(), 2);
        assert_eq!(snapshots[0].kind, TransferKind::Upload);
        assert_eq!(snapshots[0].bytes_transferred, None);
        assert_eq!(snapshots[0].total_bytes, None);
        update_snapshot(&queue.jobs, second, |job| job.bytes_transferred = Some(17));
        assert_eq!(queue.snapshot()[0].bytes_transferred, None);
        assert_eq!(queue.snapshot()[1].bytes_transferred, Some(17));
        assert!(matches!(
            snapshots[0].status,
            TransferStatus::Queued | TransferStatus::Running | TransferStatus::Failed(_)
        ));
        let _ = queue.cancel(first);
    }

    #[test]
    fn upload_commit_policy_is_explicit_and_safe() {
        assert_eq!(
            upload_commit(
                "/tmp/.mrw-upload-stage",
                "/tmp/remote file",
                ConflictPolicy::Reject
            ),
            "ln \"/tmp/.mrw-upload-stage\" \"/tmp/remote file\""
        );
        assert_eq!(
            upload_commit("/tmp/stage", "/tmp/remote", ConflictPolicy::Replace),
            "rename \"/tmp/stage\" \"/tmp/remote\""
        );
        assert_eq!(quote_local(Path::new("bad\nname")), Err(Error::Local));
        assert_eq!(
            sanitize_remote_path("/folder/name*"),
            Err(Error::InvalidPath)
        );
    }

    #[test]
    #[ignore = "requires run-ssh-fixture.sh's disposable sshd and agent"]
    fn loopback_sftp_transfer_lifecycle() {
        let socket = PathBuf::from(std::env::var_os("SSH_AUTH_SOCK").unwrap());
        let sandbox = socket.parent().unwrap();
        assert!(
            sandbox
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("mrw-native-ssh-fixture.")
        );
        let temp = tempfile::tempdir_in(sandbox).unwrap();
        let port = std::env::var("MRW_RUST_TEST_SSH_PORT")
            .unwrap()
            .parse()
            .unwrap();
        let user = std::env::var("MRW_RUST_TEST_SSH_USER").unwrap();
        let mut client = SftpClient::new(
            Endpoint::new("127.0.0.1", port).unwrap(),
            &user,
            sandbox.join("known_hosts"),
        )
        .unwrap()
        .with_timeout(Duration::from_secs(1))
        .with_download_idle_timeout(Duration::from_secs(12));
        client.bandwidth_limit_kbit = Some(512);
        let client = Arc::new(client);
        let payload = vec![0x5a; 256 * 1024];
        let remote = temp.path().join("remote");
        let local = temp.path().join("download");
        fs::write(&remote, &payload).unwrap();

        let started = Instant::now();
        client
            .download(remote.to_str().unwrap(), &local, ConflictPolicy::Reject)
            .unwrap();
        assert!(started.elapsed() > client.timeout);
        assert_eq!(fs::read(local).unwrap(), payload);
        let target = temp.path().join("uploaded");
        let started = Instant::now();
        client
            .upload(&remote, target.to_str().unwrap(), ConflictPolicy::Replace)
            .unwrap();
        assert!(started.elapsed() > client.timeout);
        assert_eq!(fs::read(target).unwrap(), payload);

        let large = temp.path().join("large");
        fs::write(&large, vec![0x3b; 2 * 1024 * 1024]).unwrap();
        let queue = TransferQueue::new();
        let destination = temp.path().join("cancelled");
        let id = queue
            .enqueue_upload(
                client.clone(),
                &large,
                destination.to_str().unwrap(),
                ConflictPolicy::Replace,
            )
            .unwrap();
        wait_for(|| {
            fs::read_dir(temp.path()).unwrap().flatten().any(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".mrw-upload-")
                    && entry.metadata().is_ok_and(|m| m.len() > 0)
            })
        });
        assert!(queue.cancel(id));
        assert!(queue.cancel_all_and_wait(Duration::from_secs(8)));
        assert_eq!(queue.snapshot()[0].status, TransferStatus::Cancelled);
        assert_eq!(queue.snapshot()[0].total_bytes, Some(2 * 1024 * 1024));
        assert!(!destination.exists());
        assert_no_staging(temp.path());

        let id = queue
            .enqueue_download(
                client,
                large.to_str().unwrap(),
                &destination,
                ConflictPolicy::Reject,
            )
            .unwrap();
        wait_for(|| {
            queue.snapshot()[1]
                .bytes_transferred
                .is_some_and(|bytes| bytes > 0)
        });
        assert!(queue.cancel(id));
        assert!(queue.cancel_all_and_wait(Duration::from_secs(8)));
        assert_eq!(queue.snapshot()[1].status, TransferStatus::Cancelled);
        assert!(!destination.exists());
        assert_no_staging(temp.path());
    }

    #[test]
    #[ignore = "requires run-ssh-fixture.sh's disposable sshd and agent"]
    fn loopback_sftp_rename_reject_preserves_both_paths_on_collision() {
        let socket = PathBuf::from(std::env::var_os("SSH_AUTH_SOCK").unwrap());
        let sandbox = socket.parent().unwrap();
        assert!(
            sandbox
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("mrw-native-ssh-fixture.")
        );
        let temp = tempfile::tempdir_in(sandbox).unwrap();
        let port = std::env::var("MRW_RUST_TEST_SSH_PORT")
            .unwrap()
            .parse()
            .unwrap();
        let user = std::env::var("MRW_RUST_TEST_SSH_USER").unwrap();
        let client = SftpClient::new(
            Endpoint::new("127.0.0.1", port).unwrap(),
            &user,
            sandbox.join("known_hosts"),
        )
        .unwrap();
        let source = temp.path().join("source");
        let destination = temp.path().join("destination");
        let from = source.to_str().unwrap();
        let to = destination.to_str().unwrap();
        fs::write(&source, b"original").unwrap();
        assert!(!remote_exists(&client, to).unwrap());
        fs::write(&destination, b"new destination").unwrap();
        assert_eq!(client.rename_file_no_replace(from, to), Err(Error::Remote));
        assert_eq!(fs::read(&source).unwrap(), b"original");
        assert_eq!(fs::read(&destination).unwrap(), b"new destination");
        assert_eq!(
            client.rename(from, to, ConflictPolicy::Reject),
            Err(Error::Collision)
        );
        fs::remove_file(&destination).unwrap();
        client.rename(from, to, ConflictPolicy::Reject).unwrap();
        assert!(!source.exists());
        assert_eq!(fs::read(&destination).unwrap(), b"original");
        let link = temp.path().join("symlink");
        std::os::unix::fs::symlink(&destination, &link).unwrap();
        assert_eq!(
            client.rename(link.to_str().unwrap(), from, ConflictPolicy::Reject),
            Err(Error::UnsupportedRename)
        );
        assert_eq!(
            client.rename(temp.path().to_str().unwrap(), from, ConflictPolicy::Reject),
            Err(Error::UnsupportedRename)
        );
    }

    #[test]
    #[ignore = "requires run-ssh-fixture.sh's disposable sshd and agent"]
    fn loopback_sftp_operates_on_listed_paths_with_spaces_and_unicode() {
        let socket = PathBuf::from(std::env::var_os("SSH_AUTH_SOCK").unwrap());
        let sandbox = socket.parent().unwrap();
        assert!(
            sandbox
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("mrw-native-ssh-fixture.")
        );
        let temp = tempfile::tempdir_in(sandbox).unwrap();
        let client = SftpClient::new(
            Endpoint::new(
                "127.0.0.1",
                std::env::var("MRW_RUST_TEST_SSH_PORT")
                    .unwrap()
                    .parse()
                    .unwrap(),
            )
            .unwrap(),
            &std::env::var("MRW_RUST_TEST_SSH_USER").unwrap(),
            sandbox.join("known_hosts"),
        )
        .unwrap();
        let folder = temp.path().join("Thư mục  có dấu ");
        fs::create_dir(&folder).unwrap();
        let file = " Báo cáo  tổng hợp ";
        fs::write(folder.join(file), b"payload").unwrap();
        fs::write(folder.join("Báo cáo tổng hợp"), b"neighbor").unwrap();
        fs::create_dir(folder.join("con")).unwrap();
        std::os::unix::fs::symlink(folder.join("con"), folder.join("lối tắt -> x")).unwrap();

        let find = |directory: &str, name: &str| {
            client
                .list(directory)
                .unwrap()
                .into_iter()
                .find(|entry| entry.name == name)
                .unwrap_or_else(|| panic!("{name:?} missing from {directory:?}"))
        };
        let parent = find(temp.path().to_str().unwrap(), "Thư mục  có dấu ");
        assert_eq!(parent.kind, EntryKind::Directory);
        let entry = find(&parent.path, file);
        assert_eq!(entry.path, folder.join(file).to_str().unwrap());

        let local = temp.path().join("tải về");
        client
            .download(&entry.path, &local, ConflictPolicy::Reject)
            .unwrap();
        assert_eq!(fs::read(&local).unwrap(), b"payload");

        let renamed = format!("{}/ đổi  tên ", parent.path);
        client
            .rename(&entry.path, &renamed, ConflictPolicy::Reject)
            .unwrap();
        let entry = find(&parent.path, " đổi  tên ");
        assert_eq!(fs::read(&entry.path).unwrap(), b"payload");
        client.delete(&entry.path, entry.kind).unwrap();
        assert!(!folder.join(" đổi  tên ").exists());

        // Removing a link to a directory removes the link, never its target.
        let link = find(&parent.path, "lối tắt -> x");
        assert_eq!(link.kind, EntryKind::Symlink);
        client.delete(&link.path, link.kind).unwrap();
        assert!(fs::symlink_metadata(&link.path).is_err());

        let child = find(&parent.path, "con");
        assert!(client.list(&child.path).unwrap().is_empty());
        client.delete(&child.path, child.kind).unwrap();
        assert!(!folder.join("con").exists());
        assert_eq!(
            fs::read(folder.join("Báo cáo tổng hợp")).unwrap(),
            b"neighbor"
        );
    }

    fn wait_for(mut condition: impl FnMut() -> bool) {
        let limit = Instant::now() + Duration::from_secs(8);
        while !condition() {
            assert!(Instant::now() < limit, "fixture did not make progress");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn assert_no_staging(path: &Path) {
        assert!(
            fs::read_dir(path)
                .unwrap()
                .flatten()
                .all(|entry| !entry.file_name().to_string_lossy().starts_with(".mrw-"))
        );
    }

    #[test]
    fn cleanup_uses_a_fresh_bounded_cancellation_scope() {
        let parent = SftpClient::new(
            Endpoint::new("127.0.0.1", 22).unwrap(),
            "qa",
            "/tmp/known_hosts",
        )
        .unwrap();
        let child = parent.with_cancellation(Arc::default());
        child.cancel();
        parent.cancel();
        let cleanup = child.independent(CLEANUP_TIMEOUT);
        assert!(child.is_cancelled());
        assert!(!cleanup.is_cancelled());
        assert_eq!(cleanup.timeout, CLEANUP_TIMEOUT);
        assert_eq!(cleanup.known_hosts, child.known_hosts);
    }

    #[test]
    fn local_reject_commit_is_atomic_and_never_clobbers() {
        let directory = tempfile::tempdir().unwrap();
        let stage = directory.path().join(".mrw-stage");
        let destination = directory.path().join("destination");
        fs::write(&stage, b"new").unwrap();
        fs::write(&destination, b"old").unwrap();
        assert_eq!(
            commit_download_stage(&stage, &destination, ConflictPolicy::Reject),
            Err(Error::Collision)
        );
        assert_eq!(fs::read(&destination).unwrap(), b"old");
        assert!(!stage.exists());
    }

    #[test]
    fn derived_client_keeps_parent_cancellation() {
        let client = SftpClient::new(
            Endpoint::new("example.test", 22).unwrap(),
            "agent",
            "/tmp/known_hosts",
        )
        .unwrap();
        let child = client.with_cancellation(Arc::new(AtomicBool::new(false)));
        assert!(!child.is_cancelled());
        client.cancel();
        assert!(child.is_cancelled());
    }
}
