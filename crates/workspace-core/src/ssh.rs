//! Direct SSH through the system OpenSSH client and a Rust-managed host-key store.

#![allow(
    unsafe_code,
    reason = "OpenSSH FIFO secret handling, child cleanup and nonblocking I/O"
)]

use std::{
    env,
    ffi::CString,
    fs,
    io::{self, Read, Write},
    net::{IpAddr, TcpListener},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use portable_pty::CommandBuilder;
use sha2::{Digest, Sha256};

use crate::{
    ssh_effective::TerminalPolicy,
    ssh_keepalive::Keepalive,
    terminal::{ScrollbackLimit, Terminal},
    tunnel::ProxyJumpChain,
    tunnel::ProxyJumpChain,
};

const ASKPASS_TIMEOUT: Duration = Duration::from_secs(30);
const KEY_TYPE: &str = "ssh-ed25519";
const KEY_LIMIT: usize = 1024;
const STORAGE_ERROR: &str = "Could not access the Rust SSH host-key store.";
const KEY_ERROR: &str = "Could not read a valid ED25519 host key from the SSH server.";
const CHANGED: &str = "The server host key changed. Verify the new key before reconnecting.";
const HOP_UNTRUSTED: &str = "Verify and approve every ProxyJump host key first.";
const HOP_CHANGED: &str = "A ProxyJump host key changed. Verify the hop before reconnecting.";
const ROUTE_UNREACHABLE: &str = "Could not reach the SSH destination through ProxyJump.";
const CANCELLED: &str = "SSH connection cancelled.";
const PROXY_SCAN_TIMEOUT: Duration = Duration::from_secs(10);
const ACCEPT_FIRST: &str = "Verify and approve the SSH host key before connecting.";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Endpoint {
    address: String,
    port: u16,
}

impl Endpoint {
    pub fn new(address: &str, port: u16) -> Result<Self, &'static str> {
        if port == 0 {
            return Err("Enter a port between 1 and 65535.");
        }
        let address = if let Ok(ip) = address.parse::<IpAddr>() {
            ip.to_string()
        } else if address.len() <= 253
            && address.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            })
        {
            address.to_ascii_lowercase()
        } else {
            return Err("Enter a hostname or IP address without a user or port.");
        };
        Ok(Self { address, port })
    }

    fn known_host(&self) -> String {
        if self.port == 22 {
            self.address.clone()
        } else {
            format!("[{}]:{}", self.address, self.port)
        }
    }

    fn port_dir(&self, store: &Path) -> PathBuf {
        store.join(self.port.to_string())
    }

    /// Returns the Rust-managed known-hosts file used by strict SSH and SFTP clients.
    pub fn known_hosts_file(&self, store: &Path) -> PathBuf {
        self.port_dir(store).join(&self.address)
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

#[derive(Clone)]
pub struct HostKey {
    endpoint: Endpoint,
    entry: String,
    fingerprint: String,
    route: Option<String>,
}

impl HostKey {
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }
}

pub enum HostTrust {
    Trusted,
    Unknown(HostKey),
    Changed { expected: String, observed: String },
}

pub fn validate_user(user: &str) -> Result<(), &'static str> {
    if !user.is_empty()
        && user.len() <= 64
        && !user.starts_with('-')
        && user
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        Ok(())
    } else {
        Err("Enter an SSH user using letters, digits, dots, underscores, or hyphens.")
    }
}

/// Fetches the public host key without authenticating or writing to disk.
pub fn probe(store: &Path, endpoint: &Endpoint) -> Result<HostTrust, &'static str> {
    let (key, stored) = inspect(store, endpoint)?;
    Ok(match stored {
        Some(entry) if entry == key.entry => HostTrust::Trusted,
        Some(entry) => HostTrust::Changed {
            expected: fingerprint(&entry).map_err(|_| STORAGE_ERROR)?,
            observed: key.fingerprint,
        },
        None => HostTrust::Unknown(key),
    })
}

/// Probes a destination over an already trusted ProxyJump chain. The chain
/// is checked hop-by-hop by the same route; no direct destination socket is opened.
pub fn probe_via_proxy(
    store: &Path,
    endpoint: &Endpoint,
    chain: &ProxyJumpChain,
    cancelled: Arc<AtomicBool>,
) -> Result<HostTrust, &'static str> {
    let stored = read_entry(store, endpoint)?;
    let deadline = Instant::now() + PROXY_SCAN_TIMEOUT;
    let entry = scan_through_jump(store, endpoint, chain, &cancelled, deadline)?;
    let observed = fingerprint_until(&entry, deadline, &cancelled).map_err(|_| {
        if cancelled.load(Ordering::Acquire) {
            CANCELLED
        } else {
            KEY_ERROR
        }
    })?;
    Ok(match stored {
        Some(value) if value == entry => HostTrust::Trusted,
        Some(value) => HostTrust::Changed {
            expected: fingerprint_until(&value, deadline, &cancelled).map_err(|_| {
                if cancelled.load(Ordering::Acquire) {
                    CANCELLED
                } else {
                    STORAGE_ERROR
                }
            })?,
            observed,
        },
        None => HostTrust::Unknown(HostKey {
            fingerprint: observed,
            endpoint: endpoint.clone(),
            entry,
            route: Some(chain.argument().map_err(|_| HOP_UNTRUSTED)?),
        }),
    })
}

/// Re-probes on the reviewed route and saves the pin only after explicit approval.
pub fn accept_via_proxy(
    store: &Path,
    candidate: &HostKey,
    chain: &ProxyJumpChain,
    cancelled: Arc<AtomicBool>,
) -> Result<(), &'static str> {
    let argument = chain.argument().map_err(|_| HOP_UNTRUSTED)?;
    if candidate.route.as_deref() != Some(argument.as_str()) {
        return Err("Review the host key again on the selected ProxyJump route.");
    }
    let entry = scan_through_jump(
        store,
        &candidate.endpoint,
        chain,
        &cancelled,
        Instant::now() + PROXY_SCAN_TIMEOUT,
    )?;
    if cancelled.load(Ordering::Acquire) {
        return Err(CANCELLED);
    }
    if entry != candidate.entry {
        return Err(CHANGED);
    }
    write_accepted_entry(store, candidate)
}

/// Call only after independently verifying and explicitly approving the fingerprint.
pub fn accept(store: &Path, candidate: &HostKey) -> Result<(), &'static str> {
    if candidate.route.is_some() {
        return Err("Review the host key again on a direct connection.");
    }
    let (key, stored) = inspect(store, &candidate.endpoint)?;
    if candidate.entry != key.entry {
        return Err(CHANGED);
    }
    if let Some(entry) = stored {
        return if entry == key.entry {
            Ok(())
        } else {
            Err(CHANGED)
        };
    }

    write_accepted_entry(store, candidate)
}

fn write_accepted_entry(store: &Path, key: &HostKey) -> Result<(), &'static str> {
    let directory = key.endpoint.port_dir(store);
    for path in [store, directory.as_path()] {
        match fs::DirBuilder::new().mode(0o700).create(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err(STORAGE_ERROR),
        }
        if !store_exists(path)? {
            return Err(STORAGE_ERROR);
        }
    }
    let mut temp = tempfile::NamedTempFile::new_in(&directory).map_err(|_| STORAGE_ERROR)?;
    temp.write_all(key.entry.as_bytes())
        .map_err(|_| STORAGE_ERROR)?;
    temp.as_file().sync_all().map_err(|_| STORAGE_ERROR)?;
    match temp.persist_noclobber(directory.join(&key.endpoint.address)) {
        Ok(_) => fs::File::open(directory)
            .and_then(|directory| directory.sync_all())
            .map_err(|_| STORAGE_ERROR),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
            match read_entry(store, &key.endpoint)? {
                Some(entry) if entry == key.entry => Ok(()),
                _ => Err(CHANGED),
            }
        }
        Err(_) => Err(STORAGE_ERROR),
    }
}

/// Validate a user-selected private key without opening or copying its contents.
pub fn validate_identity_file(path: &Path) -> Result<PathBuf, &'static str> {
    if fs::symlink_metadata(path).is_ok_and(|meta| meta.is_symlink()) {
        return Err("The SSH key path must not be a symlink.");
    }
    let path = path
        .canonicalize()
        .map_err(|_| "The SSH key file could not be accessed.")?;
    if path
        .to_str()
        .is_none_or(|value| value.contains(['%', '$']) || value.chars().any(char::is_control))
    {
        return Err("The SSH key path contains unsupported characters.");
    }
    let metadata =
        fs::symlink_metadata(&path).map_err(|_| "The SSH key file could not be accessed.")?;
    if !metadata.file_type().is_file() {
        return Err("The SSH key path must be a regular file, not a directory or symlink.");
    }
    #[cfg(unix)]
    if metadata.mode() & 0o077 != 0 {
        return Err("The SSH key file permissions are too broad; use mode 600 or stricter.");
    }
    Ok(path)
}

/// Starts OpenSSH only with a strictly pinned host key and an existing local agent socket.
pub fn connect(
    store: &Path,
    endpoint: &Endpoint,
    user: &str,
    cancelled: Arc<AtomicBool>,
) -> Result<Terminal, &'static str> {
    connect_with_secret_and_options(store, endpoint, user, None, None, None, cancelled)
}

/// Starts SSH with an optional one-shot password/passphrase delivered through
/// an ephemeral FIFO. The secret is never placed in argv or environment.
pub fn connect_with_secret(
    store: &Path,
    endpoint: &Endpoint,
    user: &str,
    secret: Option<&[u8]>,
    cancelled: Arc<AtomicBool>,
) -> Result<Terminal, &'static str> {
    connect_with_secret_and_options(store, endpoint, user, secret, None, None, cancelled)
}

pub fn connect_with_secret_and_options(
    store: &Path,
    endpoint: &Endpoint,
    user: &str,
    secret: Option<&[u8]>,
    identity_file: Option<&Path>,
    jumps: Option<&ProxyJumpChain>,
    cancelled: Arc<AtomicBool>,
) -> Result<Terminal, &'static str> {
    connect_with_policy(
        store,
        endpoint,
        user,
        secret,
        SessionOptions {
            identity_file,
            jumps,
            keepalive: Keepalive::default(),
            scrollback_limit: ScrollbackLimit::default(),
        },
        cancelled,
    )
}

/// All transport options needed to start one manually requested destination session.
#[derive(Default)]
pub struct SessionOptions<'a> {
    pub identity_file: Option<&'a Path>,
    pub jumps: Option<&'a ProxyJumpChain>,
    pub keepalive: Keepalive,
    pub scrollback_limit: ScrollbackLimit,
}

pub fn connect_with_policy(
    store: &Path,
    endpoint: &Endpoint,
    user: &str,
    secret: Option<&[u8]>,
    options: SessionOptions<'_>,
    cancelled: Arc<AtomicBool>,
) -> Result<Terminal, &'static str> {
    let SessionOptions {
        identity_file,
        jumps,
        keepalive,
        scrollback_limit,
    } = options;
    validate_user(user)?;
    let identity_file = identity_file.map(validate_identity_file).transpose()?;
    if let Some(secret) = secret
        && (secret.is_empty() || secret.len() > 64 * 1024 || secret.contains(&0))
    {
        return Err("The SSH credential is invalid.");
    }
    if cancelled.load(Ordering::Relaxed) {
        return Err("SSH connection cancelled.");
    }
    let agent = env::var_os("SSH_AUTH_SOCK")
        .filter(|socket| Path::new(socket).is_absolute())
        .filter(|socket| {
            fs::metadata(socket).is_ok_and(|metadata| metadata.file_type().is_socket())
        });
    if agent.is_none() && (jumps.is_some() || (secret.is_none() && identity_file.is_none())) {
        return Err("Start an SSH agent and load a key before connecting.");
    }
    let home = transport_directory()?;
    let route = if let Some(chain) = jumps {
        Some(prepare_jump_route(home.path(), store, endpoint, chain)?)
    } else {
        let (key, stored) = inspect(store, endpoint)?;
        match stored {
            Some(entry) if entry == key.entry => {}
            Some(_) => return Err(CHANGED),
            None => return Err(ACCEPT_FIRST),
        }
        write_private(&home.path().join("known_hosts"), &key.entry)?;
        None
    };
    if cancelled.load(Ordering::Acquire) {
        return Err("SSH connection cancelled.");
    }
    let askpass = secret
        .map(|secret| prepare_askpass(home.path(), secret))
        .transpose()?;
    let mut command = ssh_command_with_options(
        endpoint,
        user,
        home.path(),
        askpass.is_some(),
        identity_file.as_deref(),
        route.as_ref(),
        keepalive,
    );
    if let Some(agent) = agent {
        command.env("SSH_AUTH_SOCK", agent);
    }
    let terminal = Terminal::start_ssh(command, home, cancelled.clone(), scrollback_limit)
        .map_err(|_| "Could not start the SSH terminal.")?;
    if let Some((fifo, secret)) = askpass {
        thread::Builder::new()
            .name("workspace-ssh-askpass".into())
            .spawn(move || write_askpass(&fifo, secret, &cancelled, ASKPASS_TIMEOUT))
            .map_err(|_| "Could not start the SSH credential worker.")?;
    }
    Ok(terminal)
}

#[cfg(test)]
fn ssh_command(endpoint: &Endpoint, user: &str, home: &Path, askpass: bool) -> CommandBuilder {
    ssh_command_with_options(
        endpoint,
        user,
        home,
        askpass,
        None,
        None,
        Keepalive::default(),
    )
}

fn ssh_command_with_options(
    endpoint: &Endpoint,
    user: &str,
    home: &Path,
    askpass: bool,
    identity_file: Option<&Path>,
    route: Option<&JumpRoute>,
    keepalive: Keepalive,
) -> CommandBuilder {
    let mut command = CommandBuilder::new("/usr/bin/ssh");
    command.env_clear();
    command.cwd(home);
    command.env("HOME", home);
    command.env("PATH", "/usr/bin:/bin");
    command.env("LANG", "C");
    command.env("TERM", "xterm");
    command.env(
        "SSH_ASKPASS_REQUIRE",
        if askpass { "force" } else { "never" },
    );
    if askpass {
        command.env("SSH_ASKPASS", home.join("askpass.sh"));
        command.env("DISPLAY", "workspace");
    }
    command.arg("-F");
    command.arg(route.map_or(Path::new("/dev/null"), |route| &route.config));
    command.args(["-tt", "-e", "none"]);
    let policy = TerminalPolicy::new(identity_file.is_some(), askpass, keepalive);
    for option in policy.directives() {
        command.args(["-o", option]);
    }
    if let Some(identity_file) = identity_file {
        command.arg("-i");
        command.arg(identity_file);
    }
    if let Some(route) = route {
        command.args(["-J", &route.argument]);
    }
    command.args([
        "-p",
        &endpoint.port.to_string(),
        "-l",
        user,
        "--",
        &endpoint.address,
    ]);
    command
}

/// OpenSSH splits this option on spaces and expands `%`, even from argv; the
/// macOS store lives under "Application Support".
pub(crate) fn known_hosts_option(path: &Path) -> String {
    let path = path
        .display()
        .to_string()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!("UserKnownHostsFile=\"{path}\"")
}

pub(crate) struct JumpRoute {
    pub config: PathBuf,
    pub argument: String,
}

pub(crate) fn transport_directory() -> Result<tempfile::TempDir, &'static str> {
    // OpenSSH constructs a subprocess command for -J. Give it a private -F
    // path with a fixed, shell-inert prefix rather than inheriting TMPDIR.
    tempfile::Builder::new()
        .prefix("mrw-ssh-")
        .tempdir_in("/tmp")
        .map_err(|_| "Could not create an isolated SSH session.")
}

fn write_private(path: &Path, data: &str) -> Result<(), &'static str> {
    fs::OpenOptions::new()
        .mode(0o600)
        .write(true)
        .create_new(true)
        .open(path)
        .and_then(|mut file| file.write_all(data.as_bytes()))
        .map_err(|_| STORAGE_ERROR)
}

/// Copies only checked public pins. OpenSSH validates each hop and the final
/// server on the actual route before attempting authentication to that peer.
pub(crate) fn prepare_jump_route(
    home: &Path,
    store: &Path,
    endpoint: &Endpoint,
    chain: &ProxyJumpChain,
) -> Result<JumpRoute, &'static str> {
    let target_pin = read_entry(store, endpoint)?.ok_or(ACCEPT_FIRST)?;
    prepare_hop_route(home, store, chain, target_pin)
}

fn prepare_hop_route(
    home: &Path,
    store: &Path,
    chain: &ProxyJumpChain,
    mut pins: String,
) -> Result<JumpRoute, &'static str> {
    let argument = chain.argument().map_err(|_| HOP_UNTRUSTED)?;
    for hop in chain.hops() {
        let endpoint = Endpoint::new(&hop.host, hop.port)?;
        validate_user(&hop.user)?;
        pins.push_str(&read_entry(store, &endpoint)?.ok_or(HOP_UNTRUSTED)?);
    }
    let known = home.join("known_hosts");
    write_private(&known, &pins)?;
    let config = home.join("ssh_config");
    write_private(
        &config,
        &format!(
            "Host *\n  UserKnownHostsFile {}\n  GlobalKnownHostsFile none\n  StrictHostKeyChecking yes\n  HostKeyAlgorithms ssh-ed25519\n  UpdateHostKeys no\n  VerifyHostKeyDNS no\n  CheckHostIP no\n  BatchMode yes\n  PasswordAuthentication no\n  KbdInteractiveAuthentication no\n  PreferredAuthentications publickey\n  IdentityFile none\n  IdentityAgent SSH_AUTH_SOCK\n  ForwardAgent no\n  ControlMaster no\n  ConnectTimeout 6\n",
            known.display()
        ),
    )?;
    Ok(JumpRoute { config, argument })
}

fn scan_through_jump(
    store: &Path,
    endpoint: &Endpoint,
    chain: &ProxyJumpChain,
    cancelled: &AtomicBool,
    deadline: Instant,
) -> Result<String, &'static str> {
    if cancelled.load(Ordering::Acquire) {
        return Err(CANCELLED);
    }
    let home = transport_directory()?;
    let route = prepare_hop_route(home.path(), store, chain, String::new())?;
    let (last, _) = chain.hops().split_last().ok_or(HOP_UNTRUSTED)?;
    let (host, port) = (&last.host, last.port.to_string());
    let mut command = Command::new("/usr/bin/ssh");
    command.arg("-F").arg(&route.config);
    if let Some((previous, _)) = route.argument.rsplit_once(',') {
        command.args(["-J", previous]);
    }
    let address = if endpoint.address.contains(':') {
        format!("[{}]:{}", endpoint.address, endpoint.port)
    } else {
        format!("{}:{}", endpoint.address, endpoint.port)
    };
    let agent = env::var_os("SSH_AUTH_SOCK")
        .filter(|p| {
            Path::new(p).is_absolute() && fs::metadata(p).is_ok_and(|m| m.file_type().is_socket())
        })
        .ok_or("SSH agent is required for ProxyJump host verification.")?;
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|_| ROUTE_UNREACHABLE)?;
    listener
        .set_nonblocking(true)
        .map_err(|_| ROUTE_UNREACHABLE)?;
    let local = listener.local_addr().map_err(|_| ROUTE_UNREACHABLE)?;
    let local_endpoint = Endpoint::new("127.0.0.1", local.port())?;
    let mut forward = ScanForward(
        command
            .args(["-W", &address, "-p", &port, "-l", &last.user, "--", host])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LC_ALL", "C")
            .env("SSH_AUTH_SOCK", agent)
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| ROUTE_UNREACHABLE)?,
    );
    let mut input = forward.0.stdin.take().expect("piped stdin");
    let mut output = forward.0.stdout.take().expect("piped stdout");
    let mut stderr = forward.0.stderr.take().expect("piped stderr");
    for fd in [input.as_raw_fd(), output.as_raw_fd(), stderr.as_raw_fd()] {
        set_nonblocking(fd).map_err(|_| ROUTE_UNREACHABLE)?;
    }
    let done = AtomicBool::new(false);
    let scanned = thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::Acquire) && Instant::now() < deadline {
                match listener.accept() {
                    Ok((mut socket, _)) => {
                        if socket.set_nonblocking(true).is_ok() {
                            relay_scan(&mut socket, &mut input, &mut output, &done, deadline);
                        }
                        break;
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10))
                    }
                    Err(_) => break,
                }
            }
        });
        let result = limited_output_until(
            Command::new("/usr/bin/ssh-keyscan")
                .stdin(Stdio::null())
                .args([
                    "-T",
                    "3",
                    "-t",
                    "ed25519",
                    "-p",
                    &local.port().to_string(),
                    "127.0.0.1",
                ]),
            deadline,
            cancelled,
        );
        done.store(true, Ordering::Release);
        result
    });
    if cancelled.load(Ordering::Acquire) {
        return Err(CANCELLED);
    }
    // Locale is fixed and only local OpenSSH diagnostic lines are used, never
    // returned verbatim. Ambiguous failures still fail closed.
    let mut diagnostic = [0; 8192];
    let size = stderr.read(&mut diagnostic).unwrap_or(0);
    let text = String::from_utf8_lossy(&diagnostic[..size]);
    if text
        .lines()
        .any(|line| line.trim() == "@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @")
    {
        return Err(HOP_CHANGED);
    }
    let scanned = parse_scan(&scanned.map_err(|_| ROUTE_UNREACHABLE)?, &local_endpoint)
        .map_err(|_| ROUTE_UNREACHABLE)?;
    let public = scanned.split_ascii_whitespace().nth(2).ok_or(KEY_ERROR)?;
    Ok(format!("{} {KEY_TYPE} {public}\n", endpoint.known_host()))
}

struct ScanForward(Child);

impl Drop for ScanForward {
    fn drop(&mut self) {
        // SAFETY: ssh is owned and unwaited, and was spawned as group leader.
        unsafe { libc::kill(-(self.0.id() as libc::pid_t), libc::SIGKILL) };
        let _ = self.0.wait();
    }
}

struct RelayBuffer {
    bytes: [u8; 1024],
    start: usize,
    end: usize,
}

impl Default for RelayBuffer {
    fn default() -> Self {
        Self {
            bytes: [0; 1024],
            start: 0,
            end: 0,
        }
    }
}

impl RelayBuffer {
    fn fill(&mut self, read: &mut impl Read) -> io::Result<()> {
        if self.start == self.end {
            match read.read(&mut self.bytes) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => {
                    self.start = 0;
                    self.end = n;
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn drain(&mut self, write: &mut impl Write) -> io::Result<()> {
        if self.start != self.end {
            match write.write(&self.bytes[self.start..self.end]) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => self.start += n,
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

// ssh-keyscan only accepts TCP. Relay its one connection into the stdio
// channel of ssh -W; all I/O is bounded and no destination auth is performed.
fn relay_scan(
    socket: &mut std::net::TcpStream,
    input: &mut impl Write,
    output: &mut impl Read,
    done: &AtomicBool,
    deadline: Instant,
) {
    let (mut to_hop, mut to_scan) = (RelayBuffer::default(), RelayBuffer::default());
    while !done.load(Ordering::Acquire) && Instant::now() < deadline {
        if to_hop
            .fill(socket)
            .and_then(|()| to_hop.drain(input))
            .and_then(|()| to_scan.fill(output))
            .and_then(|()| to_scan.drain(socket))
            .is_err()
        {
            break;
        }
        thread::sleep(Duration::from_millis(2));
    }
}

struct AskpassSecret(Vec<u8>);

impl Drop for AskpassSecret {
    fn drop(&mut self) {
        for byte in &mut self.0 {
            // SAFETY: each byte is uniquely borrowed and remains allocated until drop completes.
            unsafe { std::ptr::write_volatile(byte, 0) };
        }
    }
}

fn prepare_askpass(home: &Path, secret: &[u8]) -> Result<(PathBuf, AskpassSecret), &'static str> {
    let fifo = home.join("askpass.fifo");
    let path = CString::new(fifo.as_os_str().as_encoded_bytes())
        .map_err(|_| "Invalid SSH credential path.")?;
    // SAFETY: path is a NUL-free path owned by this process and mode is restrictive.
    let result = unsafe { libc::mkfifo(path.as_ptr(), 0o600) };
    if result != 0 {
        return Err("Could not create the SSH credential channel.");
    }
    let script = home.join("askpass.sh");
    fs::write(&script, "#!/bin/sh\n[ \"${SSH_ASKPASS_PROMPT-}\" != confirm ] || exit 1\numask 077\n/bin/mkdir \"$HOME/askpass.used\" 2>/dev/null || exit 1\n/bin/cat \"$HOME/askpass.fifo\" || exit 1\n[ -d \"$HOME/askpass.sent\" ]\n")
        .map_err(|_| "Could not create the SSH credential helper.")?;
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700))
        .map_err(|_| "Could not protect the SSH credential helper.")?;
    Ok((fifo, AskpassSecret(secret.to_vec())))
}

/// Revoke the channel after the one permitted use, timeout or cancellation.
/// The private transport directory is also removed by the terminal owner.
struct RevokeAskpass<'a>(&'a Path);

impl Drop for RevokeAskpass<'_> {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0);
    }
}

fn write_askpass(fifo: &Path, secret: AskpassSecret, cancelled: &AtomicBool, timeout: Duration) {
    let _revoke = RevokeAskpass(fifo);
    let deadline = Instant::now() + timeout;
    let active = || !cancelled.load(Ordering::Acquire) && Instant::now() < deadline;
    let pause = || thread::sleep(Duration::from_millis(10));
    // An already waiting reader must see EOF on expiry/cancellation; try
    // opening once even then, but do not write a credential unless active.
    let mut writer = loop {
        match fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(fifo)
        {
            Ok(file) if file.metadata().is_ok_and(|meta| meta.file_type().is_fifo()) => break file,
            Err(error) if error.raw_os_error() == Some(libc::ENXIO) && active() => pause(),
            Err(error) if error.kind() == io::ErrorKind::Interrupted && active() => continue,
            // Terminal drops its private home on a natural exit (ENOENT).
            _ => return,
        }
    };
    let mut remaining = secret.0.as_slice();
    while !remaining.is_empty()
        && active()
        && fifo
            .symlink_metadata()
            .is_ok_and(|meta| meta.file_type().is_fifo())
    {
        match writer.write(remaining) {
            Ok(0) => return,
            Ok(written) => remaining = &remaining[written..],
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => pause(),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return,
        }
    }
    // The helper checks this non-secret marker after EOF. A cancelled,
    // expired, or incomplete handoff must not report successful askpass.
    if remaining.is_empty() && active() {
        let _ = fs::DirBuilder::new()
            .mode(0o700)
            .create(fifo.with_file_name("askpass.sent"));
    }
}

fn inspect(store: &Path, endpoint: &Endpoint) -> Result<(HostKey, Option<String>), &'static str> {
    let stored = read_entry(store, endpoint)?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let output = limited_output(
        Command::new("/usr/bin/ssh-keyscan")
            .stdin(Stdio::null())
            .args([
                "-T",
                "3",
                "-t",
                "ed25519",
                "-p",
                &endpoint.port.to_string(),
                &endpoint.address,
            ]),
        deadline,
    )
    .map_err(|_| KEY_ERROR)?;
    let entry = parse_scan(&output, endpoint)?;
    let key = HostKey {
        fingerprint: fingerprint_at(&entry, deadline).map_err(|_| KEY_ERROR)?,
        endpoint: endpoint.clone(),
        entry,
        route: None,
    };
    Ok((key, stored))
}

fn parse_scan(output: &str, endpoint: &Endpoint) -> Result<String, &'static str> {
    let mut lines = output.lines().filter(|line| !line.starts_with('#'));
    let host = endpoint.known_host();
    let entry = lines.next().ok_or(KEY_ERROR)?;
    let mut fields = entry.split_ascii_whitespace();
    if fields.next() != Some(host.as_str()) || fields.next() != Some(KEY_TYPE) {
        return Err(KEY_ERROR);
    }
    let public = fields.next().ok_or(KEY_ERROR)?;
    if fields.next().is_some()
        || lines.next().is_some()
        || !public
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'='))
    {
        return Err(KEY_ERROR);
    }
    Ok(format!("{host} {KEY_TYPE} {public}\n"))
}

fn store_exists(store: &Path) -> Result<bool, &'static str> {
    match fs::symlink_metadata(store) {
        Ok(meta) if meta.is_dir() && owned_and_private(&meta) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        _ => Err(STORAGE_ERROR),
    }
}

fn owned_and_private(meta: &fs::Metadata) -> bool {
    // geteuid is side-effect free and returns the process owner.
    meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0
}

fn read_entry(store: &Path, endpoint: &Endpoint) -> Result<Option<String>, &'static str> {
    let directory = endpoint.port_dir(store);
    if !store_exists(store)? || !store_exists(&directory)? {
        return Ok(None);
    }
    let file = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(directory.join(&endpoint.address))
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(STORAGE_ERROR),
    };
    let meta = file.metadata().map_err(|_| STORAGE_ERROR)?;
    if !meta.is_file() || !owned_and_private(&meta) {
        return Err(STORAGE_ERROR);
    }
    let mut entry = String::new();
    file.take((KEY_LIMIT + 1) as u64)
        .read_to_string(&mut entry)
        .map_err(|_| STORAGE_ERROR)?;
    if entry.len() > KEY_LIMIT || parse_scan(&entry, endpoint).as_deref() != Ok(entry.as_str()) {
        return Err(STORAGE_ERROR);
    }
    Ok(Some(entry))
}

fn fingerprint(entry: &str) -> io::Result<String> {
    fingerprint_at(entry, Instant::now() + Duration::from_secs(2))
}

fn fingerprint_at(entry: &str, deadline: Instant) -> io::Result<String> {
    fingerprint_until(entry, deadline, &AtomicBool::new(false))
}

fn fingerprint_until(entry: &str, deadline: Instant, cancelled: &AtomicBool) -> io::Result<String> {
    use std::io::Seek;

    let mut input = tempfile::tempfile()?;
    input.write_all(entry.as_bytes())?;
    input.rewind()?;
    let output = limited_output_until(
        Command::new("/usr/bin/ssh-keygen")
            .args(["-l", "-E", "sha256", "-f", "-"])
            .stdin(input),
        deadline,
        cancelled,
    )?;
    let mut fields = output.split_ascii_whitespace();
    let _bits = fields.next();
    let fingerprint = fields.next().filter(|field| {
        field.strip_prefix("SHA256:").is_some_and(|hash| {
            hash.len() == 43
                && hash
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/'))
        })
    });
    fingerprint
        .map(str::to_owned)
        .ok_or_else(|| io::Error::other("Invalid fingerprint"))
}

/// Computes an OpenSSH-style `SHA256:...` fingerprint from a base64 public key blob.
pub fn openssh_sha256_fingerprint(key_base64: &str) -> Option<String> {
    let bytes = decode_base64(key_base64)?;
    if bytes.is_empty() {
        return None;
    }
    let digest = Sha256::digest(&bytes);
    Some(format!("SHA256:{}", encode_base64_unpadded(&digest)))
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let input = input.trim();
    if input.is_empty() || !input.len().is_multiple_of(4) {
        return None;
    }
    let bytes = input.as_bytes();
    let padding = if bytes.ends_with(b"==") {
        2
    } else if bytes.ends_with(b"=") {
        1
    } else {
        0
    };
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3 - padding);
    let (chunks, _) = bytes.as_chunks::<4>();
    for (idx, chunk) in chunks.iter().enumerate() {
        let is_last = idx + 1 == chunks.len();
        let mut vals = [0u8; 4];
        let mut pad_count = 0usize;
        for (pos, &b) in chunk.iter().enumerate() {
            if b == b'=' {
                if !is_last || pos < 2 || (pos == 2 && chunk[3] != b'=') {
                    return None;
                }
                pad_count += 1;
                vals[pos] = 0;
            } else {
                vals[pos] = match b {
                    b'A'..=b'Z' => b - b'A',
                    b'a'..=b'z' => b - b'a' + 26,
                    b'0'..=b'9' => b - b'0' + 52,
                    b'+' => 62,
                    b'/' => 63,
                    _ => return None,
                };
            }
        }
        out.push((vals[0] << 2) | (vals[1] >> 4));
        if pad_count < 2 {
            out.push((vals[1] << 4) | (vals[2] >> 2));
        }
        if pad_count == 0 {
            out.push((vals[2] << 6) | vals[3]);
        }
    }
    Some(out)
}

fn encode_base64_unpadded(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((bytes.len() * 4).div_ceil(3));
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        }
    }
    out
}

fn set_nonblocking(fd: std::os::fd::RawFd) -> io::Result<()> {
    // SAFETY: fcntl reads/sets flags on a file descriptor owned by the caller.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn limited_output(command: &mut Command, deadline: Instant) -> io::Result<String> {
    limited_output_until(command, deadline, &AtomicBool::new(false))
}

fn limited_output_until(
    command: &mut Command,
    deadline: Instant,
    cancelled: &AtomicBool,
) -> io::Result<String> {
    if cancelled.load(Ordering::Acquire) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let mut child = command
        .env_clear()
        .env("LANG", "C")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stdout = child.stdout.take().expect("piped stdout");
    let result = (|| {
        set_nonblocking(stdout.as_raw_fd())?;
        let mut output = Vec::new();
        let mut buffer = [0; KEY_LIMIT + 1];
        let mut eof = false;
        loop {
            if cancelled.load(Ordering::Acquire) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            if Instant::now() >= deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            if !eof {
                match stdout.read(&mut buffer) {
                    Ok(0) => eof = true,
                    Ok(read) if output.len() + read <= KEY_LIMIT => {
                        output.extend_from_slice(&buffer[..read]);
                        continue;
                    }
                    Ok(_) => return Err(io::Error::other("SSH output limit exceeded")),
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                    Err(error) => return Err(error),
                }
            }
            if eof && let Some(status) = child.try_wait()? {
                return if status.success() {
                    String::from_utf8(output).map_err(io::Error::other)
                } else {
                    Err(io::Error::other("SSH tool exited unsuccessfully"))
                };
            }
            thread::sleep(Duration::from_millis(10));
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::Status;

    /// The forwarding fixture must see actual EOF, not merely a
    /// temporarily unreadable socket. Darwin's accept inherits nonblocking
    /// mode from its listener whereas Linux does not; the caller explicitly
    /// sets the accepted descriptor to nonblocking before invoking this.
    /// Use one absolute deadline, not a timeout restarted by every read.
    fn wait_for_forward_eof(reader: &mut impl Read, timeout: Duration) -> io::Result<()> {
        let deadline = Instant::now() + timeout;
        let mut buffer = [0; 1024];
        let mut drained = 0_u64;
        loop {
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("peer remained open after draining {drained} bytes"),
                ));
            }
            match reader.read(&mut buffer) {
                Ok(0) => return Ok(()),
                Ok(n) => drained = drained.saturating_add(n as u64),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(
                        Duration::from_millis(10)
                            .min(deadline.saturating_duration_since(Instant::now())),
                    );
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn fixture_socket_pair() -> (std::net::TcpStream, std::net::TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let peer = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (accepted, _) = listener.accept().unwrap();
        // Reproduce the Darwin socket state explicitly, even on Linux.
        accepted.set_nonblocking(true).unwrap();
        (accepted, peer)
    }

    #[test]
    fn forward_fixture_waits_for_actual_eof_after_would_block() {
        struct ClosePeerAfterWouldBlock {
            reader: std::net::TcpStream,
            peer: Option<std::net::TcpStream>,
            saw_would_block: bool,
        }
        impl Read for ClosePeerAfterWouldBlock {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                let result = self.reader.read(buffer);
                if result
                    .as_ref()
                    .is_err_and(|e| e.kind() == io::ErrorKind::WouldBlock)
                {
                    self.saw_would_block = true;
                    // No timing assumption: keep the peer open until the
                    // real socket first returns WouldBlock, then close it.
                    drop(self.peer.take());
                }
                result
            }
        }
        let (reader, peer) = fixture_socket_pair();
        let mut relay = ClosePeerAfterWouldBlock {
            reader,
            peer: Some(peer),
            saw_would_block: false,
        };
        wait_for_forward_eof(&mut relay, Duration::from_secs(2)).unwrap();
        assert!(
            relay.saw_would_block,
            "fixture must exercise the nonblocking race"
        );
    }

    #[test]
    fn forward_fixture_rejects_a_peer_that_remains_open() {
        let (reader, peer) = fixture_socket_pair();
        let result = wait_for_forward_eof(&mut &reader, Duration::from_millis(50));
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert!(peer.peer_addr().is_ok());
    }

    #[test]
    fn dropping_scan_forward_closes_pipes_held_by_owned_process_group() {
        // A disposable local group with a descendant holding stdout models
        // the owner/ProxyJump subprocess lifecycle without an SSH endpoint.
        // This is a fixed test fixture, not a user/model-provided command.
        let child = Command::new("/bin/sh")
            .args(["-c", "/bin/sleep 30 & printf ready; wait"])
            .env_clear()
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut forward = ScanForward(child);
        let mut output = forward.0.stdout.take().unwrap();
        set_nonblocking(output.as_raw_fd()).unwrap();
        let mut ready = [0; 5];
        let mut received = 0;
        let deadline = Instant::now() + Duration::from_secs(3);
        while received < ready.len() {
            assert!(Instant::now() < deadline, "forward group did not start");
            match output.read(&mut ready[received..]) {
                Ok(0) => panic!("forward group exited before readiness"),
                Ok(n) => received += n,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("forward group readiness failed: {error}"),
            }
        }
        assert_eq!(&ready, b"ready");
        // Before cleanup, the descendant keeps the pipe open.
        assert_eq!(
            output.read(&mut [0; 1]).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        drop(forward);
        wait_for_forward_eof(&mut output, Duration::from_secs(2)).unwrap();
    }

    #[test]
    fn endpoint_and_user_cannot_be_options_or_ssh_expressions() {
        for invalid in [
            "",
            "-F",
            "[::1]",
            "localhost:22",
            "name@example.com",
            "a b",
            "test..",
        ] {
            assert!(Endpoint::new(invalid, 22).is_err(), "{invalid}");
        }
        for invalid in [
            "-F",
            "name@example.com",
            "file/name",
            "a b",
            "user%h",
            "a\nb",
        ] {
            assert!(validate_user(invalid).is_err(), "{invalid}");
        }
        assert_eq!(
            Endpoint::new("EXAMPLE.COM", 22).unwrap().known_host(),
            "example.com"
        );
        assert_eq!(
            Endpoint::new("::1", 2022).unwrap().known_host(),
            "[::1]:2022"
        );
        assert!(Endpoint::new("localhost", 0).is_err());
    }

    #[test]
    fn scan_only_accepts_one_entry_bound_to_the_requested_endpoint() {
        let endpoint = Endpoint::new("localhost", 2200).unwrap();
        let expected = "[localhost]:2200 ssh-ed25519 AQ==\n";
        assert_eq!(parse_scan(expected, &endpoint).unwrap(), expected);
        assert_eq!(
            parse_scan(
                &format!("# localhost:2200 SSH-2.0-OpenSSH\n{expected}"),
                &endpoint
            )
            .unwrap(),
            expected,
        );
        for bad in [
            "localhost ssh-ed25519 AQ==\n",
            "[localhost]:2200 ssh-rsa AQ==\n",
            "[localhost]:2200 ssh-ed25519 AQ== comment\n",
            "[localhost]:2200 ssh-ed25519 /etc/hostkey#\n",
            "[localhost]:2200 ssh-ed25519 AQ==\n[other]:2200 ssh-ed25519 AQ==\n",
        ] {
            assert!(parse_scan(bad, &endpoint).is_err(), "{bad}");
        }
    }

    #[test]
    fn identity_file_requires_private_regular_file_permissions() {
        let directory = tempfile::tempdir().unwrap();
        let key = directory.path().join("id_ed25519");
        fs::write(&key, b"not-read-by-validator").unwrap();
        fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            validate_identity_file(&key).unwrap(),
            key.canonicalize().unwrap()
        );
        fs::set_permissions(&key, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(validate_identity_file(&key).is_err());
        assert!(validate_identity_file(directory.path()).is_err());
        let link = directory.path().join("link");
        std::os::unix::fs::symlink(&key, &link).unwrap();
        assert!(validate_identity_file(&link).is_err());
    }

    #[test]
    fn keepalive_changes_only_one_strict_transport_option() {
        let endpoint = Endpoint::new("127.0.0.1", 2200).unwrap();
        let home = Path::new("/synthetic");
        let build = |keepalive| {
            ssh_command_with_options(&endpoint, "operator", home, false, None, None, keepalive)
        };
        let baseline = build(Keepalive::Standard);
        for keepalive in Keepalive::ALL {
            let actual = build(keepalive);
            let mut expected = baseline.get_argv().to_vec();
            let index = expected
                .iter()
                .position(|arg| arg == "ServerAliveInterval=15")
                .unwrap();
            expected[index] = keepalive.openssh_interval().into();
            assert_eq!(actual.get_argv(), &expected);
            assert_eq!(
                actual
                    .get_argv()
                    .iter()
                    .filter(|arg| arg.to_string_lossy().starts_with("ServerAliveInterval="))
                    .count(),
                1
            );
            for invariant in [
                "ServerAliveCountMax=2",
                "ConnectionAttempts=1",
                "StrictHostKeyChecking=yes",
                "ControlMaster=no",
                "ForwardAgent=no",
            ] {
                assert!(actual.get_argv().iter().any(|arg| arg == invariant));
            }
        }
    }

    #[test]
    #[ignore = "requires the fixed system OpenSSH executable, config only (no network)"]
    fn system_openssh_interprets_keepalive_presets() {
        let endpoint = Endpoint::new("127.0.0.1", 2200).unwrap();
        let home = tempfile::tempdir().unwrap();
        for keepalive in Keepalive::ALL {
            let built = ssh_command_with_options(
                &endpoint,
                "operator",
                home.path(),
                false,
                None,
                None,
                keepalive,
            );
            let output = Command::new("/usr/bin/ssh")
                .env_clear()
                .env("LANG", "C")
                .current_dir(home.path())
                .arg("-G")
                .args(&built.get_argv()[1..])
                .output()
                .unwrap();
            assert!(output.status.success());
            let config = String::from_utf8(output.stdout).unwrap();
            assert!(config.lines().any(
                |line| line == format!("serveraliveinterval {}", keepalive.interval_seconds())
            ));
            assert!(config.lines().any(|line| line == "serveralivecountmax 2"));
            assert!(config.lines().any(|line| line == "connectionattempts 1"));
            assert!(config.lines().any(|line| matches!(
                line,
                "stricthostkeychecking true" | "stricthostkeychecking yes"
            )));
        }
    }

    #[test]
    fn uses_only_managed_strict_pins_and_local_agent() {
        let endpoint = Endpoint::new("localhost", 2200).unwrap();
        let command = ssh_command(&endpoint, "operator", Path::new("/example"), false);
        let args = command.get_argv();
        assert_eq!(&args[0..3], ["/usr/bin/ssh", "-F", "/dev/null"]);
        assert!(
            args.iter()
                .any(|arg| arg == "UserKnownHostsFile=./known_hosts")
        );
        assert!(args.iter().any(|arg| arg == "GlobalKnownHostsFile=none"));
        assert!(args.iter().any(|arg| arg == "StrictHostKeyChecking=yes"));
        assert!(args.iter().any(|arg| arg == "ClearAllForwardings=yes"));
        assert!(args.iter().any(|arg| arg == "IdentityFile=none"));
        assert!(
            args.iter()
                .any(|arg| arg == "PreferredAuthentications=publickey")
        );
        assert_eq!(
            &args[args.len() - 6..],
            ["-p", "2200", "-l", "operator", "--", "localhost"]
        );
        assert_eq!(
            command.get_env("SSH_ASKPASS_REQUIRE"),
            Some("never".as_ref())
        );
    }

    #[test]
    fn system_openssh_reads_only_generated_authentication_options() {
        let home = tempfile::tempdir().unwrap();
        let key = home.path().join("selected key");
        fs::write(&key, b"synthetic-key-file-not-read").unwrap();
        let ssh_dir = home.path().join(".ssh");
        fs::create_dir(&ssh_dir).unwrap();
        let marker = home.path().join("must-not-exist");
        // Even when a config exists in the test HOME, -F /dev/null excludes
        // it. This command never executes a Match rule or connects to a host.
        fs::write(
            ssh_dir.join("config"),
            format!(
                "Match exec \"touch {}\"\n    ForwardAgent yes\nHost *\n    IdentityFile /unwanted\n",
                marker.display()
            ),
        ).unwrap();
        let endpoint = Endpoint::new("example.test", 2200).unwrap();
        for (selected, askpass) in [(false, false), (false, true), (true, false), (true, true)] {
            let command = ssh_command_with_options(
                &endpoint,
                "operator",
                home.path(),
                askpass,
                selected.then_some(key.as_path()),
                None,
                Keepalive::Relaxed,
            );
            let args = command.get_argv();
            let actual = args
                .windows(2)
                .filter(|pair| pair[0] == "-o")
                .map(|pair| pair[1].to_str().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(
                actual,
                TerminalPolicy::new(selected, askpass, Keepalive::Relaxed)
                    .directives()
                    .into_iter()
                    .collect::<Vec<_>>()
            );
            assert_eq!(&args[..3], ["/usr/bin/ssh", "-F", "/dev/null"]);
            let result = Command::new("/usr/bin/ssh")
                .env_clear()
                .env("HOME", home.path())
                .env("LANG", "C")
                .current_dir(home.path())
                .arg("-G")
                .args(&args[1..])
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "generated options rejected by system OpenSSH"
            );
            let output = String::from_utf8(result.stdout).unwrap();
            for expected in [
                "forwardagent no",
                "kbdinteractiveauthentication no",
                "numberofpasswordprompts 1",
                "serveraliveinterval 60",
                "stricthostkeychecking true",
                if selected {
                    "identitiesonly yes"
                } else {
                    "identitiesonly no"
                },
                if askpass && !selected {
                    "passwordauthentication yes"
                } else {
                    "passwordauthentication no"
                },
            ] {
                // OpenSSH versions print either "true" or "yes" for strict.
                assert!(
                    output.lines().any(|line| line == expected
                        || (expected == "stricthostkeychecking true"
                            && line == "stricthostkeychecking yes")),
                    "{expected}"
                );
            }
            let identities = output
                .lines()
                .filter_map(|line| line.strip_prefix("identityfile "))
                .collect::<Vec<_>>();
            assert!(identities.contains(&"none"));
            assert_eq!(identities.len(), if selected { 2 } else { 1 });
            if selected {
                assert!(identities.contains(&key.to_str().unwrap()));
            }
            assert!(!marker.exists());
        }
    }

    fn start_askpass_helper(home: &Path, confirm: bool) -> Child {
        let mut helper = Command::new(home.join("askpass.sh"));
        helper
            .env_clear()
            .env("HOME", home)
            .arg("Untrusted prompt text is never interpreted")
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if confirm {
            helper.env("SSH_ASKPASS_PROMPT", "confirm");
        }
        helper.spawn().unwrap()
    }

    fn finish_askpass_helper(mut helper: Child) -> std::process::Output {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if helper.try_wait().unwrap().is_some() {
                return helper.wait_with_output().unwrap();
            }
            if Instant::now() >= deadline {
                // SAFETY: this disposable helper is still owned/unwaited
                // and was started as its own process group.
                unsafe { libc::kill(-(helper.id() as libc::pid_t), libc::SIGKILL) };
                let _ = helper.wait();
                panic!("askpass helper did not exit");
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn askpass_rejects_confirm_and_second_invocation_even_before_first_finishes() {
        let home = tempfile::tempdir().unwrap();
        let (fifo, secret) = prepare_askpass(home.path(), b"synthetic-credential").unwrap();
        let confirmation = finish_askpass_helper(start_askpass_helper(home.path(), true));
        assert!(!confirmation.status.success() && confirmation.stdout.is_empty());
        assert!(!home.path().join("askpass.used").exists());

        let first = start_askpass_helper(home.path(), false);
        let deadline = Instant::now() + Duration::from_secs(2);
        while !home.path().join("askpass.used").exists() {
            assert!(
                Instant::now() < deadline,
                "first helper did not claim the channel"
            );
            thread::sleep(Duration::from_millis(5));
        }
        let second = finish_askpass_helper(start_askpass_helper(home.path(), false));
        assert!(!second.status.success() && second.stdout.is_empty());
        // The first reader has exclusive access; the second cannot consume
        // any credential even during the original handoff.
        write_askpass(
            &fifo,
            secret,
            &AtomicBool::new(false),
            Duration::from_secs(2),
        );
        let first = finish_askpass_helper(first);
        assert!(first.status.success() && first.stdout == b"synthetic-credential");
        assert!(!fifo.exists());
        let repeated = finish_askpass_helper(start_askpass_helper(home.path(), false));
        assert!(!repeated.status.success() && repeated.stdout.is_empty());
    }

    #[test]
    fn cancelled_askpass_cannot_report_an_empty_success() {
        let home = tempfile::tempdir().unwrap();
        let (fifo, secret) = prepare_askpass(home.path(), b"synthetic-credential").unwrap();
        let reader = start_askpass_helper(home.path(), false);
        // Hold a disposable writer with no credential bytes to prove the
        // real helper has already opened the FIFO before cancellation.
        let deadline = Instant::now() + Duration::from_secs(2);
        let held = loop {
            match fs::OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
                .open(&fifo)
            {
                Ok(file) => break file,
                Err(error) if error.raw_os_error() == Some(libc::ENXIO) => {
                    assert!(Instant::now() < deadline);
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("fixture FIFO error: {error}"),
            }
        };
        write_askpass(
            &fifo,
            secret,
            &AtomicBool::new(true),
            Duration::from_secs(2),
        );
        assert!(!fifo.exists());
        drop(held);
        let result = finish_askpass_helper(reader);
        assert!(!result.status.success() && result.stdout.is_empty());
        assert!(!home.path().join("askpass.sent").exists());
    }

    #[test]
    fn late_askpass_after_timeout_or_cancel_cannot_read_a_secret() {
        for cancelled in [false, true] {
            let home = tempfile::tempdir().unwrap();
            let (fifo, secret) = prepare_askpass(home.path(), b"synthetic-credential").unwrap();
            write_askpass(
                &fifo,
                secret,
                &AtomicBool::new(cancelled),
                Duration::from_millis(20),
            );
            assert!(!fifo.exists());
            let output = finish_askpass_helper(start_askpass_helper(home.path(), false));
            assert!(!output.status.success() && output.stdout.is_empty());
        }
    }

    #[test]
    fn askpass_fifo_exits_without_reader_on_timeout_cancel_or_cleanup() {
        for scenario in 0..3 {
            let home = tempfile::tempdir().unwrap();
            let (fifo, secret) = prepare_askpass(home.path(), b"fixture-only").unwrap();
            let cancelled = Arc::new(AtomicBool::new(false));
            let token = cancelled.clone();
            let worker_fifo = fifo.clone();
            let (done, completed) = std::sync::mpsc::sync_channel(1);
            let started = Instant::now();
            let worker = thread::spawn(move || {
                write_askpass(
                    &worker_fifo,
                    secret,
                    &token,
                    Duration::from_millis(if scenario == 0 { 80 } else { 5000 }),
                );
                done.send(()).unwrap();
            });
            if scenario != 0 {
                assert!(completed.recv_timeout(Duration::from_millis(30)).is_err());
                if scenario == 1 {
                    cancelled.store(true, Ordering::Release);
                } else {
                    home.close().unwrap();
                }
            }
            completed.recv_timeout(Duration::from_secs(2)).unwrap();
            worker.join().unwrap();
            if scenario == 0 {
                assert!(started.elapsed() >= Duration::from_millis(80));
            }
        }
    }

    #[test]
    fn askpass_uses_fifo_and_never_puts_secret_in_command() {
        let home = tempfile::tempdir().unwrap();
        let (fifo, secret) = prepare_askpass(home.path(), b"canary-password").unwrap();
        assert!(fifo.exists());
        assert_eq!(secret.0, b"canary-password");
        let script = fs::read_to_string(home.path().join("askpass.sh")).unwrap();
        assert!(!script.contains("canary-password"));
        let endpoint = Endpoint::new("localhost", 2200).unwrap();
        let command = ssh_command(&endpoint, "operator", home.path(), true);
        assert_eq!(
            command.get_env("SSH_ASKPASS"),
            Some(home.path().join("askpass.sh").as_os_str())
        );
        assert_eq!(
            command.get_env("SSH_ASKPASS_REQUIRE"),
            Some("force".as_ref())
        );
        assert!(
            command
                .get_argv()
                .iter()
                .any(|arg| arg == "PasswordAuthentication=yes")
        );
        assert!(
            !command
                .get_argv()
                .iter()
                .any(|arg| arg.to_string_lossy().contains("canary-password"))
        );
    }

    #[test]
    fn reject_symbolic_link_and_read_only_exact_endpoint() {
        let parent = tempfile::tempdir().unwrap();
        let store = parent.path().join("host-keys");
        let endpoint = Endpoint::new("localhost", 2200).unwrap();
        assert!(read_entry(&store, &endpoint).unwrap().is_none());
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(endpoint.port_dir(&store))
            .unwrap();
        let source = parent.path().join("elsewhere");
        fs::write(&source, "[localhost]:2200 ssh-ed25519 AQ==\n").unwrap();
        let entry = endpoint.port_dir(&store).join(&endpoint.address);
        std::os::unix::fs::symlink(source, &entry).unwrap();
        assert_eq!(read_entry(&store, &endpoint), Err(STORAGE_ERROR));
        assert!(
            read_entry(&store, &Endpoint::new("localhost", 22).unwrap())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn cancelled_connect_does_not_start_a_probe() {
        let endpoint = Endpoint::new("127.0.0.1", 1).unwrap();
        let store = tempfile::tempdir().unwrap();
        assert_eq!(
            connect(
                store.path(),
                &endpoint,
                "operator",
                Arc::new(AtomicBool::new(true))
            )
            .err(),
            Some("SSH connection cancelled."),
        );
    }

    #[test]
    #[ignore = "requires run-ssh-fixture.sh's disposable sshd and agent"]
    fn loopback_jump_and_selected_identity() {
        use crate::{
            sftp,
            tunnel::{
                ForwardTarget, LocalForward, ProxyJumpChain, ProxyJumpHop, SshTunnel,
                SshTunnelStatus,
            },
        };
        use std::net::{TcpListener, TcpStream};
        let socket = PathBuf::from(env::var_os("SSH_AUTH_SOCK").unwrap());
        let fixture = socket.parent().unwrap();
        assert!(
            fixture
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("mrw-native-ssh-fixture.")
        );
        let port = |name| env::var(name).unwrap().parse::<u16>().unwrap();
        let destination = Endpoint::new("127.0.0.1", port("MRW_RUST_TEST_SSH_PORT")).unwrap();
        let jump = Endpoint::new("127.0.0.1", port("MRW_RUST_TEST_JUMP_PORT")).unwrap();
        let user = env::var("MRW_RUST_TEST_SSH_USER").unwrap();
        let parent = tempfile::tempdir_in(fixture).unwrap();
        // Like the real store, the path has a space.
        let store = parent.path().join("Application Support 100%");
        let HostTrust::Unknown(jump_candidate) = probe(&store, &jump).unwrap() else {
            panic!("expected unknown fixture jump pin")
        };
        accept(&store, &jump_candidate).unwrap();
        let mut chain = ProxyJumpChain::new(vec![
            ProxyJumpHop::new(jump.address(), jump.port(), &user).unwrap(),
        ])
        .unwrap();
        let route_attempt = |chain: &ProxyJumpChain| {
            connect_with_secret_and_options(
                &store,
                &destination,
                &user,
                None,
                None,
                Some(chain),
                Arc::default(),
            )
        };
        assert!(route_attempt(&chain).is_err());
        assert_eq!(
            probe_via_proxy(&store, &destination, &chain, Arc::default()).err(),
            Some(HOP_UNTRUSTED)
        );
        chain.mark_trusted(0).unwrap();
        let jump_log = fixture.join("jump.log");
        let forwarded_scans = || {
            let pattern = format!(
                "target {} port {}",
                destination.address(),
                destination.port()
            );
            fs::read_to_string(&jump_log)
                .unwrap()
                .lines()
                .filter(|line| {
                    line.contains("server_request_direct_tcpip") && line.contains(&pattern)
                })
                .count()
        };
        let before = forwarded_scans();
        let HostTrust::Unknown(destination_candidate) =
            probe_via_proxy(&store, &destination, &chain, Arc::default()).unwrap()
        else {
            panic!("expected unknown destination pin through bastion")
        };
        assert!(read_entry(&store, &destination).unwrap().is_none());
        assert!(accept(&store, &destination_candidate).is_err());
        assert_eq!(
            forwarded_scans(),
            before + 1,
            "probe did not use the bastion"
        );
        accept_via_proxy(&store, &destination_candidate, &chain, Arc::default()).unwrap();
        assert_eq!(
            forwarded_scans(),
            before + 2,
            "approval did not rescan through the bastion"
        );
        let mut two_hops = ProxyJumpChain::new(vec![
            chain.hops()[0].clone(),
            ProxyJumpHop::new(destination.address(), destination.port(), &user).unwrap(),
        ])
        .unwrap();
        assert!(matches!(
            probe_via_proxy(&store, &destination, &chain, Arc::default()),
            Ok(HostTrust::Trusted)
        ));
        two_hops.mark_trusted(1).unwrap();
        // Both servers are disposable. The second hop opens -W back to the
        // first fixture port, exercising a real nested -J without a third daemon.
        assert!(matches!(
            probe_via_proxy(&store, &jump, &two_hops, Arc::default()),
            Ok(HostTrust::Trusted)
        ));
        let terminal = route_attempt(&chain).unwrap();
        terminal
            .send(b"printf '%s\\n' mrw-jump-ready; exit\r")
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while terminal.is_active() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(
            terminal
                .snapshot(0)
                .unwrap()
                .lines
                .iter()
                .any(|line| line.trim() == "mrw-jump-ready")
        );

        let client = || {
            sftp::SftpClient::new(
                sftp::Endpoint::new(destination.address(), destination.port()).unwrap(),
                &user,
                destination.known_hosts_file(&store),
            )
            .unwrap()
            .with_proxy_jumps(&store, &chain)
            .unwrap()
        };
        client().list(parent.path().to_str().unwrap()).unwrap();
        let local = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let forward = LocalForward::new(
            local.port(),
            ForwardTarget::new("127.0.0.1", port("MRW_RUST_TEST_ECHO_PORT")).unwrap(),
        )
        .unwrap();
        let open_tunnel = || {
            SshTunnel::start_with_options(
                &store,
                destination.address(),
                destination.port(),
                &user,
                &forward,
                None,
                Some(&chain),
                Arc::default(),
            )
            .unwrap()
        };
        let tunnel = open_tunnel();
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut stream = loop {
            if let Ok(stream) = TcpStream::connect(local) {
                break stream;
            }
            assert!(
                Instant::now() < deadline && tunnel.status() == SshTunnelStatus::Running,
                "{:?}",
                tunnel.status()
            );
            thread::sleep(Duration::from_millis(20));
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream.write_all(b"hop").unwrap();
        let mut echoed = [0; 3];
        stream.read_exact(&mut echoed).unwrap();
        assert_eq!(&echoed, b"hop");
        drop(stream);
        drop(tunnel);

        let silent = TcpListener::bind("127.0.0.1:0").unwrap();
        silent.set_nonblocking(true).unwrap();
        let silent_endpoint =
            Endpoint::new("127.0.0.1", silent.local_addr().unwrap().port()).unwrap();
        let cancelled = Arc::new(AtomicBool::new(false));
        thread::scope(|scope| {
            let token = cancelled.clone();
            let worker = scope.spawn(|| probe_via_proxy(&store, &silent_endpoint, &chain, token));
            let deadline = Instant::now() + Duration::from_secs(3);
            let connection = loop {
                match silent.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error)
                        if error.kind() == io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(10))
                    }
                    error => panic!("the bastion did not open the scan channel: {error:?}"),
                }
            };
            cancelled.store(true, Ordering::Release);
            assert_eq!(worker.join().unwrap().err(), Some(CANCELLED));
            // Do not rely on OS-specific accept() flag inheritance.
            // Observe the peer until actual EOF; EAGAIN alone neither proves
            // a leaked forward nor a successful close.
            connection.set_nonblocking(true).unwrap();
            wait_for_forward_eof(&mut &connection, Duration::from_secs(2))
                .expect("cancelled forward did not close before deadline");
        });

        // The listener accepts TCP but never speaks SSH. This is a route/scan
        // failure rather than either a hop or a destination key mismatch.
        assert_eq!(
            probe_via_proxy(&store, &silent_endpoint, &chain, Arc::default()).err(),
            Some(ROUTE_UNREACHABLE)
        );

        // Both wrong pins are real Ed25519 keys with the right host field.
        // Validate them before testing so a parser rejection cannot pass the case.
        let jump_pin = read_entry(&store, &jump).unwrap().unwrap();
        let target_pin = read_entry(&store, &destination).unwrap().unwrap();
        let public_key = |pin: &str| pin.split_ascii_whitespace().nth(2).unwrap().to_owned();
        assert_ne!(public_key(&jump_pin), public_key(&target_pin));
        for (endpoint, correct, other, is_hop) in [
            (&jump, &jump_pin, &target_pin, true),
            (&destination, &target_pin, &jump_pin, false),
        ] {
            let wrong = format!(
                "{} {KEY_TYPE} {}\n",
                endpoint.known_host(),
                public_key(other)
            );
            assert!(fingerprint(&wrong).is_ok());
            fs::write(endpoint.known_hosts_file(&store), &wrong).unwrap();
            assert_eq!(
                read_entry(&store, endpoint).unwrap().as_deref(),
                Some(wrong.as_str())
            );
            let trust = probe_via_proxy(&store, &destination, &chain, Arc::default());
            if is_hop {
                assert_eq!(trust.err(), Some(HOP_CHANGED));
            } else {
                assert!(matches!(trust, Ok(HostTrust::Changed { .. })));
                assert_eq!(
                    accept_via_proxy(&store, &destination_candidate, &chain, Arc::default()),
                    Err(CHANGED)
                );
            }

            let terminal = route_attempt(&chain).unwrap();
            let deadline = Instant::now() + Duration::from_secs(8);
            while terminal.is_active() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(20));
            }
            let snapshot = terminal.snapshot(0).unwrap();
            assert!(matches!(
                snapshot.status,
                Status::Exited(255) | Status::Failed(_)
            ));
            assert!(
                snapshot
                    .lines
                    .iter()
                    .any(|line| line.contains("Host key verification failed"))
            );
            assert_eq!(
                client().list(parent.path().to_str().unwrap()),
                Err(sftp::Error::Remote)
            );
            let tunnel = open_tunnel();
            let deadline = Instant::now() + Duration::from_secs(8);
            loop {
                match tunnel.status() {
                    SshTunnelStatus::Failed(detail) => {
                        assert!(detail.contains("Host key verification failed"));
                        break;
                    }
                    SshTunnelStatus::Running if Instant::now() < deadline => {
                        thread::sleep(Duration::from_millis(20))
                    }
                    _ => panic!("wrong pin did not fail the tunnel"),
                }
            }
            assert!(TcpStream::connect(local).is_err());
            fs::write(endpoint.known_hosts_file(&store), correct).unwrap();
        }

        let direct = || {
            sftp::SftpClient::new(
                sftp::Endpoint::new(destination.address(), destination.port()).unwrap(),
                &user,
                destination.known_hosts_file(&store),
            )
            .unwrap()
        };
        direct()
            .with_identity_file(&fixture.join("agent_key"))
            .unwrap()
            .list(parent.path().to_str().unwrap())
            .unwrap();
        assert_eq!(
            direct()
                .with_identity_file(&fixture.join("host_key"))
                .unwrap()
                .list(parent.path().to_str().unwrap()),
            Err(sftp::Error::Remote)
        );
        let direct_tunnel = SshTunnel::start(
            &store,
            destination.address(),
            destination.port(),
            &user,
            &forward,
            Arc::default(),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while TcpStream::connect(local).is_err() {
            assert!(
                Instant::now() < deadline && direct_tunnel.status() == SshTunnelStatus::Running,
                "{:?}",
                direct_tunnel.status()
            );
            thread::sleep(Duration::from_millis(20));
        }
        drop(direct_tunnel);
        let overly_broad = parent.path().join("not-a-key");
        fs::write(&overly_broad, b"placeholder").unwrap();
        fs::set_permissions(&overly_broad, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(direct().with_identity_file(&overly_broad).is_err());
    }

    #[test]
    #[ignore = "requires run-ssh-fixture.sh's disposable sshd and agent"]
    fn loopback_keepalive_presets_keep_explicit_trust_and_manual_input() {
        let agent = PathBuf::from(env::var_os("SSH_AUTH_SOCK").unwrap());
        let fixture = agent.parent().unwrap();
        assert!(
            fixture
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("mrw-native-ssh-fixture.")
        );
        let endpoint = Endpoint::new(
            "127.0.0.1",
            env::var("MRW_RUST_TEST_SSH_PORT").unwrap().parse().unwrap(),
        )
        .unwrap();
        let user = env::var("MRW_RUST_TEST_SSH_USER").unwrap();
        let parent = tempfile::tempdir_in(fixture).unwrap();
        let store = parent.path().join("host-keys");
        for keepalive in Keepalive::ALL {
            let cancelled = Arc::new(AtomicBool::new(false));
            let start = || {
                connect_with_policy(
                    &store,
                    &endpoint,
                    &user,
                    None,
                    SessionOptions {
                        keepalive,
                        ..SessionOptions::default()
                    },
                    cancelled.clone(),
                )
            };
            if !store.exists() {
                assert!(matches!(start(), Err(ACCEPT_FIRST)));
                let HostTrust::Unknown(candidate) = probe(&store, &endpoint).unwrap() else {
                    panic!("expected disposable first-use trust");
                };
                accept(&store, &candidate).unwrap();
            }
            let terminal = start().unwrap();
            let marker = format!("mrw-keepalive-{}", keepalive.interval_seconds());
            terminal
                .send(format!("echo {marker}\r").as_bytes())
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            while !terminal
                .snapshot(0)
                .unwrap()
                .lines
                .iter()
                .any(|line| line.trim() == marker)
            {
                assert!(
                    terminal.is_active() && Instant::now() < deadline,
                    "disposable shell did not answer"
                );
                thread::sleep(Duration::from_millis(20));
            }
            terminal.stop();
            let deadline = Instant::now() + Duration::from_secs(3);
            while terminal.is_active() {
                assert!(Instant::now() < deadline, "disposable session did not stop");
                thread::sleep(Duration::from_millis(20));
            }
            assert!(terminal.send(b"must-not-be-replayed\r").is_err());
            drop(terminal);
        }
    }

    #[test]
    #[ignore = "requires an explicitly configured disposable loopback sshd and SSH agent"]
    fn loopback_agent_pty() {
        use crate::{
            diagnostics::{self, StageStatus},
            tunnel::{ForwardTarget, LocalForward, SshTunnel, SshTunnelStatus},
        };
        use std::net::{TcpListener, TcpStream};
        let port = env::var("MRW_RUST_TEST_SSH_PORT").unwrap().parse().unwrap();
        let user = env::var("MRW_RUST_TEST_SSH_USER").unwrap();
        let endpoint = Endpoint::new("127.0.0.1", port).unwrap();
        let parent = tempfile::tempdir().unwrap();
        let store = parent.path().join("host-keys");
        let report = diagnostics::probe("127.0.0.1", port, Duration::from_secs(3)).unwrap();
        assert_eq!(report.results().len(), 3);
        assert!(
            report
                .results()
                .iter()
                .all(|r| r.status == StageStatus::Succeeded)
        );
        assert!(!format!("{report:?}").contains("127.0.0.1"));
        let echo_port = env::var("MRW_RUST_TEST_ECHO_PORT")
            .unwrap()
            .parse()
            .unwrap();
        let reserved = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let local = reserved.local_addr().unwrap();
        let forward = LocalForward::new(
            local.port(),
            ForwardTarget::new("127.0.0.1", echo_port).unwrap(),
        )
        .unwrap();
        let tunnel = || {
            SshTunnel::start(
                &store,
                "127.0.0.1",
                port,
                &user,
                &forward,
                Arc::new(AtomicBool::new(false)),
            )
        };
        let start = || connect(&store, &endpoint, &user, Arc::new(AtomicBool::new(false)));
        let HostTrust::Unknown(candidate) = probe(&store, &endpoint).unwrap() else {
            panic!("expected explicit trust on first use");
        };
        assert!(candidate.fingerprint().starts_with("SHA256:"));
        assert_eq!(start().err(), Some(ACCEPT_FIRST));
        assert!(tunnel().unwrap_err().contains("approve"));
        assert!(!store.exists());
        accept(&store, &candidate).unwrap();
        assert!(matches!(
            probe(&store, &endpoint).unwrap(),
            HostTrust::Trusted
        ));

        let occupied = tunnel().unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match occupied.status() {
                SshTunnelStatus::Failed(_) => break,
                SshTunnelStatus::Stopped => panic!("occupied tunnel stopped unexpectedly"),
                SshTunnelStatus::Running if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(25));
                }
                status => panic!("occupied tunnel did not fail: {status:?}"),
            }
        }
        drop(occupied);
        drop(reserved);
        let running = tunnel().unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut stream = loop {
            match TcpStream::connect_timeout(&local, Duration::from_millis(100)) {
                Ok(stream) => break stream,
                Err(error) if Instant::now() < deadline => {
                    if let SshTunnelStatus::Failed(message) = running.status() {
                        panic!("tunnel failed before listener became ready: {message}");
                    }
                    assert!(
                        matches!(error.kind(), std::io::ErrorKind::ConnectionRefused),
                        "unexpected tunnel connection error: {error}"
                    );
                    thread::sleep(Duration::from_millis(25));
                }
                Err(error) => panic!("tunnel listener did not become ready: {error}"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let payload = b"mrw-loopback-echo\x00\xff";
        stream.write_all(payload).unwrap();
        let mut echoed = [0; 19];
        stream.read_exact(&mut echoed).unwrap();
        assert_eq!(&echoed, payload);
        drop(stream);
        running.stop();
        drop(running);
        assert!(TcpStream::connect(local).is_err());
        eprintln!(
            "LOOPBACK_OK: redacted DNS/TCP/SSH, occupied port, binary echo, listener cleanup"
        );
        let terminal = start().unwrap();
        terminal.send(b"echo rust-ssh-fixture-ok\r").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !terminal
            .snapshot(0)
            .unwrap()
            .lines
            .iter()
            .any(|line| line.trim() == "rust-ssh-fixture-ok")
        {
            assert!(
                terminal.is_active() && Instant::now() < deadline,
                "SSH shell did not start"
            );
            thread::sleep(Duration::from_millis(20));
        }
        terminal.resize(37, 103);
        terminal
            .send(b"while [ \"$(stty size)\" != '37 103' ]; do sleep 0.1; done; stty size; exit\r")
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let frame = terminal.snapshot(0).unwrap();
            if !frame.status.active() {
                assert!(
                    frame.lines.iter().any(|line| line.trim() == "37 103"),
                    "{:?}",
                    frame.lines
                );
                assert_eq!(frame.status, Status::Exited(0));
                break;
            }
            assert!(Instant::now() < deadline, "{:?}", frame.lines);
            thread::sleep(Duration::from_millis(20));
        }

        let replacement_key = parent.path().join("replacement");
        let status = Command::new("/usr/bin/ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(&replacement_key)
            .status()
            .unwrap();
        assert!(status.success());
        let replacement = fs::read_to_string(replacement_key.with_extension("pub")).unwrap();
        let other = replacement.split_ascii_whitespace().nth(1).unwrap();
        let modified = format!("{} {KEY_TYPE} {other}\n", endpoint.known_host());
        let entry = endpoint.port_dir(&store).join(&endpoint.address);
        fs::write(&entry, &modified).unwrap();
        assert!(matches!(
            probe(&store, &endpoint).unwrap(),
            HostTrust::Changed { .. }
        ));
        assert_eq!(start().err(), Some(CHANGED));
        assert_eq!(tunnel().unwrap_err(), CHANGED);
        assert_eq!(accept(&store, &candidate), Err(CHANGED));
        assert_eq!(fs::read_to_string(entry).unwrap(), modified);
    }

    #[test]
    fn computes_openssh_sha256_fingerprint_for_valid_base64() {
        // SHA256(b"\x00\x00\x00") = 66687aadf862bd776c8fc18b8e9f8e20089714856ee233b3902a591d0d5f2925
        assert_eq!(
            openssh_sha256_fingerprint("AAAA").as_deref(),
            Some("SHA256:cJ6AyISHokEeHuTfufIqhhSS0gxHZRUMDHlKvXD4FHw")
        );
        assert_eq!(openssh_sha256_fingerprint(""), None);
        assert_eq!(openssh_sha256_fingerprint("not-base64!"), None);
        assert_eq!(openssh_sha256_fingerprint("A==="), None);
    }
}
