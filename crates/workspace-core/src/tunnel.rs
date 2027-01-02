//! Typed policy for safe SSH local forwarding and ProxyJump.
//!
//! This module only builds argument vectors. Callers must perform host-key
//! verification for every endpoint before spawning OpenSSH. No shell command
//! string is ever produced.

#![allow(unsafe_code, reason = "OpenSSH tunnel child process group cleanup")]

use std::net::IpAddr;

#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

#[cfg(unix)]
use std::os::unix::fs::FileTypeExt;

pub mod rdp_route;

const LOOPBACK: &str = "127.0.0.1";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LoopbackBind {
    Ipv4,
    Ipv6,
}

impl LoopbackBind {
    pub fn address(self) -> &'static str {
        match self {
            Self::Ipv4 => "127.0.0.1",
            Self::Ipv6 => "::1",
        }
    }
}

/// Accepts only the two loopback addresses supported by the tunnel UI.
pub fn validate_loopback_bind(address: &str) -> Result<LoopbackBind, &'static str> {
    match address.trim() {
        "127.0.0.1" => Ok(LoopbackBind::Ipv4),
        "::1" | "[::1]" => Ok(LoopbackBind::Ipv6),
        _ => Err("Tunnel bindings must use 127.0.0.1 or ::1."),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ForwardTarget {
    pub host: String,
    pub port: u16,
}

impl ForwardTarget {
    pub fn new(host: &str, port: u16) -> Result<Self, &'static str> {
        let host = validate_host(host)?;
        if port == 0 {
            return Err("Remote port must be between 1 and 65535.");
        }
        Ok(Self { host, port })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LocalForward {
    pub local_port: u16,
    pub target: ForwardTarget,
}

impl LocalForward {
    pub fn new(local_port: u16, target: ForwardTarget) -> Result<Self, &'static str> {
        if !(1024..=65535).contains(&local_port) {
            return Err("Local tunnel ports must be between 1024 and 65535.");
        }
        Ok(Self { local_port, target })
    }

    /// Returns the single typed `-L` argument. The local bind is always IPv4
    /// loopback and cannot be overridden by user input.
    pub fn argument(&self) -> String {
        self.argument_with_bind(LoopbackBind::Ipv4)
    }

    pub fn argument_with_bind(&self, bind: LoopbackBind) -> String {
        let local = match bind {
            LoopbackBind::Ipv4 => LOOPBACK.to_owned(),
            LoopbackBind::Ipv6 => "[::1]".to_owned(),
        };
        format!(
            "{local}:{}:{}:{}",
            self.local_port,
            format_host(&self.target.host),
            self.target.port
        )
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SshTunnelStatus {
    Running,
    Stopped,
    Failed(String),
}

/// A managed OpenSSH local forward. The worker owns the child process and
/// always reaps it, including when the UI drops the tunnel during shutdown.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[derive(Debug)]
pub struct SshTunnel {
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<SshTunnelStatus>>,
    worker: Option<thread::JoinHandle<()>>,
    _route_dir: Option<tempfile::TempDir>,
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl SshTunnel {
    pub fn start(
        store: &Path,
        ssh_host: &str,
        ssh_port: u16,
        user: &str,
        forward: &LocalForward,
        cancelled: Arc<AtomicBool>,
    ) -> Result<Self, &'static str> {
        Self::start_with_options(
            store, ssh_host, ssh_port, user, forward, None, None, cancelled,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start_with_options(
        store: &Path,
        ssh_host: &str,
        ssh_port: u16,
        user: &str,
        forward: &LocalForward,
        identity_file: Option<&Path>,
        jumps: Option<&ProxyJumpChain>,
        cancelled: Arc<AtomicBool>,
    ) -> Result<Self, &'static str> {
        if cancelled.load(Ordering::Acquire) {
            return Err("SSH tunnel connection cancelled.");
        }
        let host = canonical_host(ssh_host)?;
        let endpoint = crate::ssh::Endpoint::new(&host, ssh_port)?;
        crate::ssh::validate_user(user)?;
        let identity_file = identity_file
            .map(crate::ssh::validate_identity_file)
            .transpose()?;
        if (identity_file.is_none() || jumps.is_some())
            && std::env::var_os("SSH_AUTH_SOCK")
                .filter(|socket| Path::new(socket).is_absolute())
                .is_none_or(|socket| {
                    std::fs::metadata(&socket).is_err_and(|_| true)
                        || !std::fs::metadata(&socket)
                            .is_ok_and(|metadata| metadata.file_type().is_socket())
                })
        {
            return Err(
                "SSH tunnels require an SSH agent; password authentication is not supported.",
            );
        }
        if jumps.is_none() {
            match crate::ssh::probe(store, &endpoint)? {
                crate::ssh::HostTrust::Trusted => {}
                crate::ssh::HostTrust::Unknown(_) => {
                    return Err("Verify and approve the SSH host key before starting a tunnel.");
                }
                crate::ssh::HostTrust::Changed { .. } => {
                    return Err(
                        "The server host key changed. Verify the new key before reconnecting.",
                    );
                }
            }
        }
        if cancelled.load(Ordering::Acquire) {
            return Err("SSH tunnel connection cancelled.");
        }

        let route_dir = if jumps.is_some() {
            Some(
                crate::ssh::transport_directory()
                    .map_err(|_| "Could not create ProxyJump configuration.")?,
            )
        } else {
            None
        };
        let route = match (&route_dir, jumps) {
            (Some(dir), Some(chain)) => Some(crate::ssh::prepare_jump_route(
                dir.path(),
                store,
                &endpoint,
                chain,
            )?),
            _ => None,
        };
        let mut command = std::process::Command::new("/usr/bin/ssh");
        command.args(tunnel_arguments(
            &host,
            ssh_port,
            user,
            store,
            forward,
            identity_file.as_deref(),
            route.as_ref(),
        ));
        command.env_clear();
        command.env("PATH", "/usr/bin:/bin");
        command.env("LANG", "C");
        if let Some(agent) = std::env::var_os("SSH_AUTH_SOCK") {
            command.env("SSH_AUTH_SOCK", agent);
        }
        command.stdin(std::process::Stdio::null());
        command.stdout(std::process::Stdio::null());
        command.stderr(std::process::Stdio::piped());
        use std::os::unix::process::CommandExt;
        command.process_group(0);
        let child = command
            .spawn()
            .map_err(|_| "Could not start the SSH tunnel process.")?;
        let stop = Arc::new(AtomicBool::new(false));
        let status = Arc::new(Mutex::new(SshTunnelStatus::Running));
        let worker_stop = stop.clone();
        let worker_status = status.clone();
        let worker = thread::Builder::new()
            .name("workspace-ssh-tunnel".into())
            .spawn(move || monitor_tunnel(child, worker_stop, worker_status))
            .map_err(|_| "Could not monitor the SSH tunnel process.")?;
        Ok(Self {
            stop,
            status,
            worker: Some(worker),
            _route_dir: route_dir,
        })
    }

    pub fn status(&self) -> SshTunnelStatus {
        self.status.lock().expect("tunnel status lock").clone()
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl Drop for SshTunnel {
    fn drop(&mut self) {
        self.stop();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn monitor_tunnel(
    mut child: std::process::Child,
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<SshTunnelStatus>>,
) {
    loop {
        if stop.load(Ordering::Acquire) {
            // SAFETY: the owned SSH child was started in a new process group.
            unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
            let _ = child.wait();
            *status.lock().expect("tunnel status lock") = SshTunnelStatus::Stopped;
            return;
        }
        match child.try_wait() {
            Ok(Some(exit)) => {
                let detail = child
                    .stderr
                    .take()
                    .and_then(|stderr| {
                        use std::io::Read;
                        let mut bytes = Vec::new();
                        stderr.take(16 * 1024).read_to_end(&mut bytes).ok()?;
                        Some(String::from_utf8_lossy(&bytes).trim().to_owned())
                    })
                    .filter(|message| !message.is_empty());
                let message = detail.unwrap_or_else(|| {
                    format!(
                        "SSH tunnel exited with status {}.",
                        exit.code().unwrap_or(-1)
                    )
                });
                *status.lock().expect("tunnel status lock") = SshTunnelStatus::Failed(message);
                return;
            }
            Ok(None) => thread::sleep(Duration::from_millis(25)),
            Err(error) => {
                // SAFETY: the owned SSH child was started in a new process group.
                unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
                let _ = child.wait();
                *status.lock().expect("tunnel status lock") =
                    SshTunnelStatus::Failed(format!("Could not read SSH tunnel status: {error}"));
                return;
            }
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn tunnel_arguments(
    host: &str,
    ssh_port: u16,
    user: &str,
    store: &Path,
    forward: &LocalForward,
    identity_file: Option<&Path>,
    route: Option<&crate::ssh::JumpRoute>,
) -> Vec<String> {
    let known_hosts = store.join(ssh_port.to_string()).join(host);
    let mut args = vec![
        "-F".into(),
        route
            .map_or("/dev/null", |route| {
                route.config.to_str().unwrap_or("/dev/null")
            })
            .into(),
        "-N".into(),
    ];
    args.extend(["-L".into(), forward.argument()]);
    for option in [
        "BatchMode=yes",
        "CanonicalizeHostname=no",
        "CheckHostIP=no",
        "ClearAllForwardings=no",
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
        "VerifyHostKeyDNS=no",
        "ExitOnForwardFailure=yes",
    ] {
        args.extend(["-o".into(), option.into()]);
    }
    if let Some(identity_file) = identity_file {
        args.extend([
            "-i".into(),
            identity_file.to_string_lossy().into_owned(),
            "-o".into(),
            "IdentitiesOnly=yes".into(),
        ]);
    }
    if let Some(route) = route {
        args.extend(["-J".into(), route.argument.clone()]);
    }
    if route.is_none() {
        args.extend(["-o".into(), crate::ssh::known_hosts_option(&known_hosts)]);
    }
    args.extend([
        "-p".into(),
        ssh_port.to_string(),
        "-l".into(),
        user.into(),
        "--".into(),
        host.into(),
    ]);
    args
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn canonical_host(host: &str) -> Result<String, &'static str> {
    let host = host.trim();
    if let Ok(ip) = host.parse::<IpAddr>() {
        Ok(ip.to_string())
    } else if !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
    {
        Ok(host.to_ascii_lowercase())
    } else {
        Err("Invalid SSH tunnel host.")
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[allow(dead_code)]
fn tunnel_authentication_error(secret: Option<&[u8]>) -> Option<&'static str> {
    secret.map(|_| "SSH tunnels require an SSH agent; password authentication is not supported.")
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DynamicSocks {
    pub local_port: u16,
}

impl DynamicSocks {
    pub fn new(local_port: u16) -> Result<Self, &'static str> {
        if !(1024..=65535).contains(&local_port) {
            return Err("SOCKS ports must be between 1024 and 65535.");
        }
        Ok(Self { local_port })
    }

    pub fn argument(&self) -> String {
        format!("{LOOPBACK}:{}", self.local_port)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProxyJumpHop {
    pub host: String,
    pub port: u16,
    pub user: String,
    trusted: bool,
}

impl ProxyJumpHop {
    pub fn new(host: &str, port: u16, user: &str) -> Result<Self, &'static str> {
        if port == 0 {
            return Err("Jump host port must be between 1 and 65535.");
        }
        let host = validate_host(host)?;
        if user.is_empty()
            || user.len() > 64
            || user.starts_with('-')
            || !user
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        {
            return Err("Invalid jump host user.");
        }
        Ok(Self {
            host,
            port,
            user: user.to_owned(),
            trusted: false,
        })
    }

    pub fn mark_trusted(&mut self) {
        self.trusted = true;
    }

    pub fn is_trusted(&self) -> bool {
        self.trusted
    }

    fn argument(&self) -> String {
        format!("{}@{}:{}", self.user, format_host(&self.host), self.port)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProxyJumpChain {
    hops: Vec<ProxyJumpHop>,
}

impl ProxyJumpChain {
    /// Parses OpenSSH's comma-separated jump addresses. A missing user reuses
    /// the destination login, not the local OS account. A missing port means 22.
    pub fn parse(spec: &str, destination_user: &str) -> Result<Self, &'static str> {
        const INVALID: &str = "Invalid ProxyJump address.";
        if spec.len() > 2048 || spec.chars().any(char::is_control) {
            return Err(INVALID);
        }
        let mut hops = Vec::new();
        for part in spec.split(',').map(str::trim) {
            if hops.len() == 8 {
                return Err("ProxyJump requires between 1 and 8 jump hosts.");
            }
            let (user, address) = part.split_once('@').unwrap_or((destination_user, part));
            let (host, port) = if let Some(ipv6) = address.strip_prefix('[') {
                let (ip, suffix) = ipv6.split_once(']').ok_or(INVALID)?;
                ip.parse::<std::net::Ipv6Addr>().map_err(|_| INVALID)?;
                (
                    ip,
                    if suffix.is_empty() {
                        "22"
                    } else {
                        suffix.strip_prefix(':').ok_or(INVALID)?
                    },
                )
            } else {
                address.split_once(':').unwrap_or((address, "22"))
            };
            if !port.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(INVALID);
            }
            hops.push(ProxyJumpHop::new(
                host,
                port.parse().map_err(|_| INVALID)?,
                user,
            )?);
        }
        Self::new(hops)
    }

    pub fn new(hops: Vec<ProxyJumpHop>) -> Result<Self, &'static str> {
        if hops.is_empty() || hops.len() > 8 {
            return Err("ProxyJump requires between 1 and 8 jump hosts.");
        }
        Ok(Self { hops })
    }

    pub fn hops(&self) -> &[ProxyJumpHop] {
        &self.hops
    }

    /// Marks one hop after its host key was independently verified and
    /// explicitly approved by the user.
    pub fn mark_trusted(&mut self, index: usize) -> Result<(), &'static str> {
        let hop = self.hops.get_mut(index).ok_or("Unknown ProxyJump hop.")?;
        hop.mark_trusted();
        Ok(())
    }

    /// Produces the `-J` value only when every hop passed independent trust.
    pub fn argument(&self) -> Result<String, &'static str> {
        if self.hops.iter().any(|hop| !hop.is_trusted()) {
            return Err("Verify every ProxyJump host key before connecting.");
        }
        Ok(self
            .hops
            .iter()
            .map(ProxyJumpHop::argument)
            .collect::<Vec<_>>()
            .join(","))
    }
}

fn validate_host(host: &str) -> Result<String, &'static str> {
    if host.is_empty() || host.len() > 253 || host.chars().any(char::is_control) {
        return Err("Invalid forwarding host.");
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(ip.to_string());
    }
    if host.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    }) {
        Ok(host.to_ascii_lowercase())
    } else {
        Err("Invalid forwarding host.")
    }
}

fn format_host(host: &str) -> String {
    if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_owned()
    }
}

/// Legacy single-hop forwarding description (not a live RDP route).
///
/// This does not verify SSH host keys, RDP certificates, or account context.
/// Use `rdp_route::RdpTunnelRoute` for a reviewed multi-hop identity model;
/// the transport must still enforce the actual protocol trust before auth.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RdpJumpTunnelConfig {
    jump_host: String,
    jump_port: u16,
    jump_user: String,
    rdp_host: String,
    rdp_port: u16,
    local_port: u16,
}

impl RdpJumpTunnelConfig {
    pub fn new(
        jump_host: &str,
        jump_port: u16,
        jump_user: &str,
        rdp_host: &str,
        rdp_port: u16,
        local_port: u16,
    ) -> Result<Self, &'static str> {
        let jump_host = rdp_route::canonical_host(jump_host)?;
        if jump_port == 0 {
            return Err("Jump host SSH port must be between 1 and 65535.");
        }
        let jump_user = jump_user.trim();
        if jump_user.is_empty()
            || jump_user.len() > 64
            || jump_user.starts_with('-')
            || !jump_user
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            return Err("Enter a valid SSH jump user.");
        }
        let endpoint = rdp_route::original_target(rdp_host, rdp_port)?;
        if endpoint.address == jump_host && endpoint.port == jump_port {
            return Err("RDP tunnel route repeats an endpoint.");
        }
        let target = ForwardTarget::new(&endpoint.address, endpoint.port)?;
        LocalForward::new(local_port, target.clone())?;
        Ok(Self {
            jump_host,
            jump_port,
            jump_user: jump_user.to_owned(),
            rdp_host: target.host,
            rdp_port: target.port,
            local_port,
        })
    }

    /// Original RDP certificate identity; never the loopback transport.
    pub fn original_certificate_endpoint(&self) -> crate::rdp::Endpoint {
        crate::rdp::Endpoint {
            address: self.rdp_host.clone(),
            port: self.rdp_port,
        }
    }

    pub fn jump_identity(&self) -> (&str, u16, &str) {
        (&self.jump_host, self.jump_port, &self.jump_user)
    }

    pub fn local_forward(&self) -> Result<LocalForward, &'static str> {
        LocalForward::new(
            self.local_port,
            ForwardTarget::new(&self.rdp_host, self.rdp_port)?,
        )
    }

    /// Legacy loopback transport endpoint only, never a certificate identity.
    pub const fn rdp_connect_endpoint(&self) -> (&'static str, u16) {
        (LOOPBACK, self.local_port)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_forward_is_loopback_only_and_typed() {
        let target = ForwardTarget::new("Db.Example.Test", 5432).unwrap();
        let forward = LocalForward::new(15432, target).unwrap();
        assert_eq!(forward.argument(), "127.0.0.1:15432:db.example.test:5432");
        assert!(LocalForward::new(1023, forward.target.clone()).is_err());
    }

    #[test]
    fn dynamic_socks_rejects_privileged_port() {
        assert!(DynamicSocks::new(80).is_err());
        assert_eq!(
            DynamicSocks::new(1080).unwrap().argument(),
            "127.0.0.1:1080"
        );
    }

    #[test]
    fn proxy_jump_fails_closed_until_every_hop_is_trusted() {
        let mut chain = ProxyJumpChain::new(vec![
            ProxyJumpHop::new("jump-1.example", 22, "ops").unwrap(),
            ProxyJumpHop::new("2001:db8::2", 2222, "admin").unwrap(),
        ])
        .unwrap();
        assert!(chain.argument().is_err());
        chain.mark_trusted(0).unwrap();
        assert!(chain.argument().is_err());
        chain.mark_trusted(1).unwrap();
        assert_eq!(
            chain.argument().unwrap(),
            "ops@jump-1.example:22,admin@[2001:db8::2]:2222"
        );
    }

    #[test]
    fn loopback_bind_rejects_public_addresses_and_formats_ipv6() {
        assert_eq!(validate_loopback_bind("::1"), Ok(LoopbackBind::Ipv6));
        assert!(validate_loopback_bind("0.0.0.0").is_err());
        let forward =
            LocalForward::new(15432, ForwardTarget::new("db.example", 5432).unwrap()).unwrap();
        assert_eq!(
            forward.argument_with_bind(LoopbackBind::Ipv6),
            "[::1]:15432:db.example:5432"
        );
        let ipv6_target =
            LocalForward::new(15433, ForwardTarget::new("2001:db8::10", 5432).unwrap()).unwrap();
        assert_eq!(
            ipv6_target.argument(),
            "127.0.0.1:15433:[2001:db8::10]:5432"
        );
    }

    #[test]
    fn rejects_shell_like_hosts_and_users() {
        assert!(ForwardTarget::new("host;touch /tmp/pwn", 22).is_err());
        assert!(ProxyJumpHop::new("host.example", 22, "ops;id").is_err());
        assert!(ProxyJumpHop::new("host.example", 22, "-oProxyCommand=x").is_err());
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn tunnel_command_is_pinned_and_has_no_password_authentication() {
        let forward =
            LocalForward::new(15432, ForwardTarget::new("db.internal", 5432).unwrap()).unwrap();
        let args = tunnel_arguments(
            "ssh.example.test",
            2222,
            "operator",
            std::path::Path::new("/private/ssh-host-trust"),
            &forward,
            None,
            None,
        );
        assert!(
            args.windows(2)
                .any(|pair| pair == ["-L", "127.0.0.1:15432:db.internal:5432"])
        );
        assert!(args.iter().any(|arg| arg == "StrictHostKeyChecking=yes"));
        assert!(args.iter().any(|arg| arg == "GlobalKnownHostsFile=none"));
        assert!(args.iter().any(|arg| arg == "PasswordAuthentication=no"));
        assert!(
            args.iter()
                .any(|arg| arg == "PreferredAuthentications=publickey")
        );
        assert!(args.iter().any(|arg| arg == "ExitOnForwardFailure=yes"));
        assert_eq!(
            &args[args.len() - 6..],
            ["-p", "2222", "-l", "operator", "--", "ssh.example.test"]
        );
        assert!(!args.iter().any(|arg| arg.contains("password")));
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn tunnel_start_rejects_password_auth_and_cancellation_before_probe() {
        let forward =
            LocalForward::new(15432, ForwardTarget::new("db.internal", 5432).unwrap()).unwrap();
        let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        assert_eq!(
            SshTunnel::start(
                std::path::Path::new("/missing-trust-store"),
                "127.0.0.1",
                1,
                "operator",
                &forward,
                cancelled,
            )
            .unwrap_err(),
            "SSH tunnel connection cancelled."
        );
        assert_eq!(
            tunnel_authentication_error(Some(b"password")),
            Some("SSH tunnels require an SSH agent; password authentication is not supported.")
        );
    }

    #[test]
    fn rdp_jump_tunnel_config_builds_loopback_forward_and_validates_endpoints() {
        let cfg = RdpJumpTunnelConfig::new(
            "bastion.example.com",
            22,
            "operator",
            "10.20.0.15",
            3389,
            13389,
        )
        .expect("valid rdp jump tunnel");
        let fwd = cfg.local_forward().expect("valid local forward");
        assert_eq!(fwd.local_port, 13389);
        assert_eq!(fwd.target.host, "10.20.0.15");
        assert_eq!(fwd.target.port, 3389);
        assert_eq!(cfg.rdp_connect_endpoint(), ("127.0.0.1", 13389));

        assert!(
            RdpJumpTunnelConfig::new(
                "bastion.example.com",
                22,
                "operator",
                "10.20.0.15",
                3389,
                80
            )
            .is_err()
        );
    }
}
