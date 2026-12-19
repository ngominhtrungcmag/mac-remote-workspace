//! Direct SSH through the system OpenSSH client and a Rust-managed host-key store.

use std::{
    env, fs,
    io::{self, Read, Write},
    net::IpAddr,
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use portable_pty::CommandBuilder;

use crate::terminal::Terminal;

const KEY_TYPE: &str = "ssh-ed25519";
const KEY_LIMIT: usize = 1024;
const STORAGE_ERROR: &str = "Could not access the Rust SSH host-key store.";
const KEY_ERROR: &str = "Could not read a valid ED25519 host key from the SSH server.";
const CHANGED: &str = "The server host key changed. Verify the new key before reconnecting.";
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
}

#[derive(Clone)]
pub struct HostKey {
    endpoint: Endpoint,
    entry: String,
    fingerprint: String,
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

/// Call only after the user verifies the fingerprint independently and explicitly approves it.
pub fn accept(store: &Path, candidate: &HostKey) -> Result<(), &'static str> {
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
            match read_entry(store, &candidate.endpoint)? {
                Some(entry) if entry == key.entry => Ok(()),
                _ => Err(CHANGED),
            }
        }
        Err(_) => Err(STORAGE_ERROR),
    }
}

/// Starts OpenSSH only with a strictly pinned host key and an existing local agent socket.
pub fn connect(
    store: &Path,
    endpoint: &Endpoint,
    user: &str,
    cancelled: Arc<AtomicBool>,
) -> Result<Terminal, &'static str> {
    validate_user(user)?;
    if cancelled.load(Ordering::Relaxed) {
        return Err("SSH connection cancelled.");
    }
    let (key, stored) = inspect(store, endpoint)?;
    if cancelled.load(Ordering::Relaxed) {
        return Err("SSH connection cancelled.");
    }
    match stored {
        Some(entry) if entry == key.entry => {}
        Some(_) => return Err(CHANGED),
        None => return Err(ACCEPT_FIRST),
    }
    let agent = env::var_os("SSH_AUTH_SOCK")
        .filter(|socket| Path::new(socket).is_absolute())
        .filter(|socket| {
            fs::metadata(socket).is_ok_and(|metadata| metadata.file_type().is_socket())
        })
        .ok_or("Start an SSH agent and load a key before connecting.")?;
    let home = tempfile::tempdir().map_err(|_| "Could not create an isolated SSH session.")?;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(home.path().join("known_hosts"))
        .and_then(|mut file| file.write_all(key.entry.as_bytes()))
        .map_err(|_| "Could not pin the SSH host key for this session.")?;
    let mut command = ssh_command(endpoint, user, home.path());
    command.env("SSH_AUTH_SOCK", agent);
    Terminal::start_ssh(command, home, cancelled).map_err(|_| "Could not start the SSH terminal.")
}

fn ssh_command(endpoint: &Endpoint, user: &str, home: &Path) -> CommandBuilder {
    let mut command = CommandBuilder::new("/usr/bin/ssh");
    command.env_clear();
    command.cwd(home);
    command.env("HOME", home);
    command.env("PATH", "/usr/bin:/bin");
    command.env("LANG", "C");
    command.env("TERM", "xterm");
    command.env("SSH_ASKPASS_REQUIRE", "never");
    command.args(["-F", "/dev/null", "-tt", "-e", "none"]);
    for option in [
        "BatchMode=yes",
        "CanonicalizeHostname=no",
        "CheckHostIP=no",
        "ClearAllForwardings=yes",
        "ConnectionAttempts=1",
        "ConnectTimeout=6",
        "ControlMaster=no",
        "ControlPath=none",
        "ForwardAgent=no",
        "ForwardX11=no",
        "GlobalKnownHostsFile=none",
        "GSSAPIAuthentication=no",
        "HostKeyAlgorithms=ssh-ed25519",
        "HostbasedAuthentication=no",
        "IdentityAgent=SSH_AUTH_SOCK",
        "IdentityFile=none",
        "KbdInteractiveAuthentication=no",
        "PasswordAuthentication=no",
        "PermitLocalCommand=no",
        "PreferredAuthentications=publickey",
        "ServerAliveCountMax=2",
        "ServerAliveInterval=15",
        "StrictHostKeyChecking=yes",
        "UpdateHostKeys=no",
        "UserKnownHostsFile=./known_hosts",
        "VerifyHostKeyDNS=no",
    ] {
        command.args(["-o", option]);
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
    use std::io::Seek;

    let mut input = tempfile::tempfile()?;
    input.write_all(entry.as_bytes())?;
    input.rewind()?;
    let output = limited_output(
        Command::new("/usr/bin/ssh-keygen")
            .args(["-l", "-E", "sha256", "-f", "-"])
            .stdin(input),
        deadline,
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

fn limited_output(command: &mut Command, deadline: Instant) -> io::Result<String> {
    let mut child = command
        .env_clear()
        .env("LANG", "C")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stdout = child.stdout.take().expect("piped stdout");
    let result = (|| {
        let fd = stdout.as_raw_fd();
        // Poll the single child with a byte limit and a wall-clock deadline.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut output = Vec::new();
        let mut buffer = [0; KEY_LIMIT + 1];
        let mut eof = false;
        loop {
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
    fn uses_only_managed_strict_pins_and_local_agent() {
        let endpoint = Endpoint::new("localhost", 2200).unwrap();
        let command = ssh_command(&endpoint, "operator", Path::new("/example"));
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
    #[ignore = "requires an explicitly configured disposable loopback sshd and SSH agent"]
    fn loopback_agent_pty() {
        let port = env::var("MRW_RUST_TEST_SSH_PORT").unwrap().parse().unwrap();
        let user = env::var("MRW_RUST_TEST_SSH_USER").unwrap();
        let endpoint = Endpoint::new("127.0.0.1", port).unwrap();
        let parent = tempfile::tempdir().unwrap();
        let store = parent.path().join("host-keys");
        let start = || connect(&store, &endpoint, &user, Arc::new(AtomicBool::new(false)));
        let HostTrust::Unknown(candidate) = probe(&store, &endpoint).unwrap() else {
            panic!("expected explicit trust on first use");
        };
        assert!(candidate.fingerprint().starts_with("SHA256:"));
        assert_eq!(start().err(), Some(ACCEPT_FIRST));
        assert!(!store.exists());
        accept(&store, &candidate).unwrap();
        assert!(matches!(
            probe(&store, &endpoint).unwrap(),
            HostTrust::Trusted
        ));

        let terminal = start().unwrap();
        terminal.send(b"echo rust-ssh-fixture-ok; exit\r").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let frame = terminal.snapshot(0).unwrap();
            if !frame.status.active() {
                assert!(
                    frame
                        .lines
                        .iter()
                        .any(|line| line.trim() == "rust-ssh-fixture-ok"),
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
        assert_eq!(accept(&store, &candidate), Err(CHANGED));
        assert_eq!(fs::read_to_string(entry).unwrap(), modified);
    }
}
