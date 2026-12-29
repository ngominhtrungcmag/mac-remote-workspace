//! Bounded OpenSSH SFTP operations with explicit host-key configuration.

use std::{
    ffi::OsString,
    fs,
    io::{Read, Write},
    net::IpAddr,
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
        })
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
        let output = self.batch(&format!("ls -lna {}", quote(&path)))?;
        parse_listing(&output, &path)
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
        if local.exists() && policy == ConflictPolicy::Reject {
            return Err(Error::Collision);
        }
        let parent = local.parent().ok_or(Error::Local)?;
        fs::create_dir_all(parent).map_err(|_| Error::Local)?;
        let stage = unique_path(parent, ".mrw-download");
        let result = self.run_batch(
            &format!(
                "get {} {}",
                quote(&remote),
                quote(stage.to_str().ok_or(Error::Local)?)
            ),
            BatchLimit::Download(&stage, self.download_idle_timeout),
        );
        if result.is_err() {
            let _ = fs::remove_file(&stage);
            return result.map(|_| ());
        }
        if let Ok(meta) = fs::metadata(&stage) {
            self.report_progress(Some(meta.len()), Some(meta.len()));
        }
        commit_download_stage(&stage, local, policy)
    }

    pub fn upload(&self, local: &Path, remote: &str, policy: ConflictPolicy) -> Result<(), Error> {
        let remote = sanitize_remote_path(remote)?;
        let metadata = fs::metadata(local).map_err(|_| Error::Local)?;
        if !metadata.is_file() {
            return Err(Error::Local);
        }
        self.report_progress(None, Some(metadata.len()));
        if policy == ConflictPolicy::Reject && remote_exists(self, &remote)? {
            return Err(Error::Collision);
        }
        let stage = format!("{}.mrw-upload-{}", remote, unique_suffix());
        let script = upload_script(local, &stage, &remote, policy)?;
        let result = self.run_batch(&script, BatchLimit::Upload);
        if result.is_err() {
            let _ = self.batch(&format!("rm {}", quote(&stage)));
        }
        result.map(|_| ())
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

    pub fn rename(&self, from: &str, to: &str, policy: ConflictPolicy) -> Result<(), Error> {
        let from = mutable_remote_path(from)?;
        let to = mutable_remote_path(to)?;
        if from == to {
            return Ok(());
        }
        if policy == ConflictPolicy::Reject && remote_exists(self, &to)? {
            return Err(Error::Collision);
        }
        // OpenSSH's rename is atomic on the server. The existence check protects the
        // normal case, while the server still owns the final rename operation.
        self.batch(&format!("rename {} {}", quote(&from), quote(&to)))
            .map(|_| ())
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
        let mut command = Command::new("/usr/bin/sftp");
        command.args([
            "-F",
            "/dev/null",
            "-b",
            "-",
            "-P",
            &self.endpoint.port.to_string(),
        ]);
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
        command.args([
            "-o",
            &format!("UserKnownHostsFile={}", self.known_hosts.display()),
            "--",
            &destination,
        ]);
        let agent_socket = self.agent_socket.as_ref().ok_or(Error::Process)?;
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", "/dev/null")
            .env("LC_ALL", "C")
            .env("SSH_AUTH_SOCK", agent_socket);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|_| Error::Process)?;
        let mut stdin = child.stdin.take().ok_or(Error::Process)?;
        stdin
            .write_all(format!("{}\nquit\n", script).as_bytes())
            .map_err(|_| Error::Process)?;
        drop(stdin);
        let stdout = child.stdout.take().ok_or(Error::Process)?;
        let stderr = child.stderr.take().ok_or(Error::Process)?;
        let out = thread::spawn(|| read_bounded(stdout));
        let err = thread::spawn(|| read_bounded(stderr));
        let mut deadline = BatchDeadline::new(limit, Instant::now());
        let mut interrupted = None;
        loop {
            if self.is_cancelled() {
                let _ = child.kill();
                interrupted = Some(Error::Cancelled);
                break;
            }
            if child.try_wait().map_err(|_| Error::Process)?.is_some() {
                break;
            }
            let previous_bytes = deadline.bytes;
            let expired = deadline.expired(Instant::now());
            if deadline.bytes != previous_bytes {
                self.report_progress(Some(deadline.bytes), None);
            }
            if expired {
                let _ = child.kill();
                interrupted = Some(Error::Timeout);
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let status = child.wait().map_err(|_| Error::Process)?;
        let stdout = out.join().map_err(|_| Error::Process)??;
        let stderr = err.join().map_err(|_| Error::Process)??;
        if let Some(error) = interrupted {
            let _ = (stdout, stderr);
            return Err(error);
        }
        if !status.success() {
            let _ = stderr;
            return Err(Error::Remote);
        }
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
    let (parent, name) = match remote.rsplit_once('/') {
        Some(("", name)) => ("/", name),
        Some((parent, name)) => (parent, name),
        None => (".", remote),
    };
    Ok(client
        .list(parent)?
        .into_iter()
        .any(|entry| entry.name == name || entry.name.ends_with(&format!("/{name}"))))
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

fn upload_script(
    local: &Path,
    stage: &str,
    destination: &str,
    policy: ConflictPolicy,
) -> Result<String, Error> {
    let local = local.to_str().ok_or(Error::Local)?;
    let commit = match policy {
        ConflictPolicy::Reject => {
            // OpenSSH sftp has no rename-no-replace primitive. Linking the
            // staged file publishes it atomically without clobbering an
            // existing destination. Servers/filesystems that do not support
            // hard links fail safely and leave the destination untouched.
            format!(
                "ln {} {}\nrm {}",
                quote(stage),
                quote(destination),
                quote(stage)
            )
        }
        ConflictPolicy::Replace => format!("rename {} {}", quote(stage), quote(destination)),
    };
    Ok(format!("put {} {}\n{commit}", quote(local), quote(stage)))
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
        || path
            .bytes()
            .any(|byte| byte == 0 || byte == b'\r' || byte == b'\n')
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
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .to_string()
}
fn unique_path(parent: &Path, prefix: &str) -> PathBuf {
    parent.join(format!("{}-{}", prefix, unique_suffix()))
}

pub fn parse_listing(output: &str, directory: &str) -> Result<Vec<RemoteEntry>, Error> {
    let directory = sanitize_remote_path(directory)?;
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
        let reject = upload_script(
            Path::new("/tmp/local file"),
            "/tmp/.mrw-upload-stage",
            "/tmp/remote file",
            ConflictPolicy::Reject,
        )
        .unwrap();
        assert!(reject.contains("put \"/tmp/local file\" \"/tmp/.mrw-upload-stage\""));
        assert!(reject.contains("ln \"/tmp/.mrw-upload-stage\" \"/tmp/remote file\""));
        assert!(!reject.contains("rename \"/tmp/.mrw-upload-stage\""));

        let replace = upload_script(
            Path::new("/tmp/local"),
            "/tmp/stage",
            "/tmp/remote",
            ConflictPolicy::Replace,
        )
        .unwrap();
        assert!(replace.contains("rename \"/tmp/stage\" \"/tmp/remote\""));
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
