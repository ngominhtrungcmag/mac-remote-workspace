//! Bounded OpenSSH SFTP operations with explicit host-key configuration.

use crate::ssh::{self, ProxyJumpEndpoint};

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
    timeout: Duration,
    download_idle_timeout: Duration,
    progress: Option<ProgressTarget>,
    identity_file: Option<PathBuf>,
    proxy_jumps: Vec<ProxyJumpEndpoint>,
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
            timeout: DEFAULT_TIMEOUT,
            download_idle_timeout: DOWNLOAD_IDLE_TIMEOUT,
            progress: None,
            identity_file: None,
            proxy_jumps: Vec::new(),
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
    pub fn with_proxy_jumps(mut self, jumps: &[ProxyJumpEndpoint]) -> Result<Self, Error> {
        if jumps.is_empty() || jumps.len() > 8 {
            return Err(Error::InvalidEndpoint);
        }
        self.proxy_jumps = jumps.to_vec();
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
    }

    pub fn list(&self, path: &str) -> Result<Vec<RemoteEntry>, Error> {
        let path = sanitize_remote_path(path)?;
        self.list_directory(&path)
    }

    fn list_directory(&self, path: &str) -> Result<Vec<RemoteEntry>, Error> {
        let output = self.batch(&format!("ls -lna {}", quote(path)))?;
        parse_listing(&output, path)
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
            timeout: self.timeout,
            download_idle_timeout: self.download_idle_timeout,
            progress: None,
            identity_file: self.identity_file.clone(),
            proxy_jumps: self.proxy_jumps.clone(),
            #[cfg(test)]
            bandwidth_limit_kbit: self.bandwidth_limit_kbit,
        }
    }

    fn independent(&self, timeout: Duration) -> Self {
        let mut client = self.with_cancellation(Arc::default());
        client.inherited_cancellation = None;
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

    fn write_proxy_config(&self) -> Result<tempfile::NamedTempFile, Error> {
        let mut file = tempfile::NamedTempFile::new().map_err(|_| Error::Local)?;
        let mut config = format!(
            "Host *\\n  UserKnownHostsFile {}\\n  GlobalKnownHostsFile none\\n  StrictHostKeyChecking yes\\n",
            self.known_hosts.display()
        );
        if let Some(identity) = &self.identity_file {
            config.push_str(&format!(
                "  IdentityFile {}\\n  IdentitiesOnly yes\\n",
                identity.display()
            ));
        }
        for (index, jump) in self.proxy_jumps.iter().enumerate() {
            config.push_str(&format!(
                "Host mrw-jump-{index}\\n  HostName {}\\n  Port {}\\n  User {}\\n",
                jump.host.address(),
                jump.host.port(),
                jump.user
            ));
        }
        file.write_all(config.as_bytes())
            .map_err(|_| Error::Local)?;
        Ok(file)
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
        let config = self.write_proxy_config()?;
        let mut command = Command::new("/usr/bin/sftp");
        command.args([
            "-F",
            config.path().to_str().ok_or(Error::Local)?,
            "-b",
            "-",
            "-P",
            &self.endpoint.port.to_string(),
        ]);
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
            command.args([
                "-i",
                identity.to_str().ok_or(Error::Local)?,
                "-o",
                "IdentitiesOnly=yes",
            ]);
        }
        if !self.proxy_jumps.is_empty() {
            command.args(["-o", "ProxyJump=mrw-jump-0"]);
        }
        command.args(["--", &destination]);
        let agent_socket = self.agent_socket.as_ref().ok_or(Error::Process)?;
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", "/dev/null")
            .env("LC_ALL", "C")
            .env("SSH_AUTH_SOCK", agent_socket);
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
        const MAX_QUEUE: usize = 256;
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
        .find(|entry| entry.name.rsplit('/').next() == Some(name)))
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

pub fn parse_listing(output: &str, directory: &str) -> Result<Vec<RemoteEntry>, Error> {
    let directory = if directory == "." {
        ".".to_owned()
    } else {
        sanitize_remote_path(directory)?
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
        if line.chars().any(char::is_control) {
            return Err(Error::InvalidListing);
        }
        let fields = line.split_whitespace().collect::<Vec<_>>();
        if fields.len() < 9 {
            return Err(Error::InvalidListing);
        }
        let permissions = fields[0];
        if permissions.is_empty()
            || !matches!(
                permissions.as_bytes()[0],
                b'-' | b'd' | b'l' | b'b' | b'c' | b'p' | b's'
            )
        {
            return Err(Error::InvalidListing);
        }
        let size = fields[4].parse().map_err(|_| Error::InvalidListing)?;
        let raw_name = fields[8..].join(" ");
        let kind = match permissions.as_bytes()[0] {
            b'-' => EntryKind::File,
            b'd' => EntryKind::Directory,
            b'l' => EntryKind::Symlink,
            _ => EntryKind::Other,
        };
        let name = if kind == EntryKind::Symlink {
            raw_name
                .split_once(" -> ")
                .map(|(name, _)| name.to_owned())
                .unwrap_or(raw_name)
        } else {
            raw_name
        };
        if matches!(name.rsplit('/').next(), Some("." | "..")) {
            continue;
        }
        let path = if directory == "/" {
            format!("/{name}")
        } else {
            format!("{directory}/{name}")
        };
        entries.push(RemoteEntry {
            name,
            path,
            kind,
            size,
        });
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn listing_normalizes_symlink_name_without_target() {
        let rows = parse_listing(
            "lrwxr-xr-x 1 user staff 7 Jan 01 00:00 shortcut -> /tmp/target\n",
            "/home",
        )
        .unwrap();
        assert_eq!(rows[0].kind, EntryKind::Symlink);
        assert_eq!(rows[0].name, "shortcut");
        assert_eq!(rows[0].path, "/home/shortcut");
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
