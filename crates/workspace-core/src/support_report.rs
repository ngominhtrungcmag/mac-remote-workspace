//! Local, allowlisted support metadata, not a diagnostics log.
//!
//! In particular this API takes no inventory, diagnostics Report, endpoint,
//! activity, environment values, transcript, paths, credentials or screenshots.
//! No network, OS probes, filesystem, clipboard, or arbitrary prose are needed.

use std::fmt::Write as _;

/// A category explicitly chosen by the person preparing the report.
/// It describes their report, not a measured transport result.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Category {
    Dns,
    Tcp,
    SshHandshake,
    HostTrust,
    Authentication,
    Terminal,
    Files,
    Tunnel,
    RemoteDesktop,
    Inventory,
    Other,
}

impl Category {
    const fn code(self) -> &'static str {
        match self {
            Self::Dns => "dns",
            Self::Tcp => "tcp",
            Self::SshHandshake => "ssh-handshake",
            Self::HostTrust => "host-trust",
            Self::Authentication => "authentication",
            Self::Terminal => "terminal",
            Self::Files => "sftp-files",
            Self::Tunnel => "ssh-tunnel",
            Self::RemoteDesktop => "remote-desktop",
            Self::Inventory => "inventory-settings",
            Self::Other => "other-or-unknown",
        }
    }
}

/// Bundle version metadata is optional and may be malformed (e.g. a standalone
/// binary). Accept only three bounded numeric components and a numeric build
/// number. Never keep or reproduce the original strings.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BundleVersion {
    version: Option<[u16; 3]>,
    build: Option<u32>,
}

impl BundleVersion {
    pub fn parse(version: Option<&str>, build: Option<&str>) -> Self {
        Self {
            version: version.and_then(parse_version),
            build: build.and_then(parse_build),
        }
    }
}

fn parse_version(value: &str) -> Option<[u16; 3]> {
    if value.len() > 17 {
        return None;
    }
    let mut pieces = value.split('.');
    let mut version = [0; 3];
    for part in &mut version {
        let digits = pieces.next()?;
        if digits.is_empty() || digits.len() > 5 || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *part = digits.parse().ok()?;
    }
    pieces.next().is_none().then_some(version)
}

fn parse_build(value: &str) -> Option<u32> {
    if value.is_empty() || value.len() > 10 || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

/// The stable, exact text previewed and offered for explicit copying. English
/// field names are intentional: they stay consistent across the two UI locales
/// and with the issue template. Platform flags describe compiled code paths,
/// not installed helpers, configured accounts or actual connectivity.
pub fn render(category: Category, bundle: BundleVersion) -> String {
    fn included(enabled: bool) -> &'static str {
        if enabled { "included" } else { "not included" }
    }

    let mut report = String::new();
    let _ = writeln!(report, "Remote Workspace support report v1");
    let _ = writeln!(report, "Selected problem: {}", category.code());
    let _ = writeln!(report, "Package version: {}", env!("CARGO_PKG_VERSION"));
    match bundle.version {
        Some([major, minor, patch]) => {
            let _ = writeln!(report, "Bundle version: {major}.{minor}.{patch}");
        }
        None => {
            let _ = writeln!(report, "Bundle version: unavailable");
        }
    }
    match bundle.build {
        Some(build) => {
            let _ = writeln!(report, "Bundle build: {build}");
        }
        None => {
            let _ = writeln!(report, "Bundle build: unavailable");
        }
    }
    let _ = writeln!(report, "Target OS: {}", std::env::consts::OS);
    let _ = writeln!(report, "Target architecture: {}", std::env::consts::ARCH);
    let _ = writeln!(
        report,
        "Debug assertions: {}",
        if cfg!(debug_assertions) { "on" } else { "off" }
    );
    let _ = writeln!(
        report,
        "SSH / SFTP / SSH tunnels: {}",
        included(cfg!(any(target_os = "macos", target_os = "linux")))
    );
    let _ = writeln!(
        report,
        "macOS native RDP / serial / AI bridge: {}",
        included(cfg!(target_os = "macos"))
    );
    let _ = writeln!(report, "Capabilities are compile-time flags only.");
    let _ = writeln!(
        report,
        "Problem category is self-reported; no checks were run."
    );
    report
}
