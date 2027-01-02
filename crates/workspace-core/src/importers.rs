//! Read-only importers for third-party host metadata (PuTTY `.reg` and MobaXterm `.mxtsessions`).
//!
//! Embedded passwords, private key bytes, and proxy commands are never imported.

use crate::ssh::{Endpoint, validate_user};
use std::fmt;

pub const MAX_IMPORT_BYTES: usize = 1024 * 1024;
const MAX_NAME_LEN: usize = 128;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImportedProtocol {
    Ssh,
    Rdp,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImportSource {
    Putty,
    MobaXterm,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImportWarning {
    SkippedSecretOrKey,
    SkippedProxyCommand,
    UnsupportedProtocol,
    UnsupportedDirective,
    InvalidEntrySkipped,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImportedHost {
    pub name: String,
    pub hostname: String,
    pub port: u16,
    pub user: Option<String>,
    pub protocol: ImportedProtocol,
    pub source: ImportSource,
    pub warnings: Vec<ImportWarning>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ImportError {
    TooLarge,
    InvalidEncoding,
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge => f.write_str("Import file is larger than the 1 MiB limit."),
            Self::InvalidEncoding => {
                f.write_str("Import file contains invalid control characters.")
            }
        }
    }
}

impl std::error::Error for ImportError {}

fn check_bounds(content: &str) -> Result<(), ImportError> {
    if content.len() > MAX_IMPORT_BYTES {
        return Err(ImportError::TooLarge);
    }
    if content
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(ImportError::InvalidEncoding);
    }
    Ok(())
}

fn validate_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_NAME_LEN || trimmed.chars().any(char::is_control) {
        return None;
    }
    Some(trimmed.to_owned())
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

const fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn push_warning(warnings: &mut Vec<ImportWarning>, warning: ImportWarning) {
    if !warnings.contains(&warning) {
        warnings.push(warning);
    }
}

/// Parses a PuTTY Windows Registry export (`.reg`) for SSH session metadata.
pub fn parse_putty_reg(content: &str) -> Result<Vec<ImportedHost>, ImportError> {
    check_bounds(content)?;
    let mut hosts = Vec::new();
    let mut current_name: Option<String> = None;
    let mut hostname: Option<String> = None;
    let mut port: u16 = 22;
    let mut user: Option<String> = None;
    let mut protocol: Option<String> = None;
    let mut warnings: Vec<ImportWarning> = Vec::new();

    let flush = |hosts: &mut Vec<ImportedHost>,
                 current_name: &mut Option<String>,
                 hostname: &mut Option<String>,
                 port: &mut u16,
                 user: &mut Option<String>,
                 protocol: &mut Option<String>,
                 warnings: &mut Vec<ImportWarning>| {
        if let Some(raw_name) = current_name.take() {
            let is_ssh = protocol
                .as_deref()
                .map(|p| p.eq_ignore_ascii_case("ssh"))
                .unwrap_or(true);
            if is_ssh {
                if let (Some(name), Some(host)) = (validate_name(&raw_name), hostname.take()) {
                    if Endpoint::new(&host, *port).is_ok() {
                        let valid_user = user.take().filter(|u| validate_user(u).is_ok());
                        hosts.push(ImportedHost {
                            name,
                            hostname: host,
                            port: *port,
                            user: valid_user,
                            protocol: ImportedProtocol::Ssh,
                            source: ImportSource::Putty,
                            warnings: std::mem::take(warnings),
                        });
                    }
                }
            }
        }
        *hostname = None;
        *port = 22;
        *user = None;
        *protocol = None;
        warnings.clear();
    };

    const PREFIX: &str = "[HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\";
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            flush(
                &mut hosts,
                &mut current_name,
                &mut hostname,
                &mut port,
                &mut user,
                &mut protocol,
                &mut warnings,
            );
            if let Some(rest) = line.strip_prefix(PREFIX).and_then(|s| s.strip_suffix(']')) {
                if !rest.eq_ignore_ascii_case("Default%20Settings") {
                    current_name = Some(percent_decode(rest));
                }
            }
            continue;
        }
        if current_name.is_none() {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim().trim_matches('"');
        let val = v.trim();
        match key {
            "HostName" => {
                let s = val.trim_matches('"').trim();
                if !s.is_empty() {
                    hostname = Some(s.to_owned());
                }
            }
            "UserName" => {
                let s = val.trim_matches('"').trim();
                if !s.is_empty() {
                    user = Some(s.to_owned());
                }
            }
            "Protocol" => {
                let s = val.trim_matches('"').trim();
                if !s.is_empty() {
                    protocol = Some(s.to_owned());
                }
            }
            "PortNumber" => {
                if let Some(hex) = val.strip_prefix("dword:") {
                    if let Ok(parsed) = u32::from_str_radix(hex.trim(), 16) {
                        if let Ok(p) = u16::try_from(parsed) {
                            if p > 0 {
                                port = p;
                            }
                        }
                    }
                }
            }
            "PublicKeyFile" => {
                let s = val.trim_matches('"').trim();
                if !s.is_empty() {
                    push_warning(&mut warnings, ImportWarning::SkippedSecretOrKey);
                }
            }
            "ProxyTelnetCommand" | "ProxyLocalhost" => {
                let s = val.trim_matches('"').trim();
                if !s.is_empty() {
                    push_warning(&mut warnings, ImportWarning::SkippedProxyCommand);
                }
            }
            _ => {}
        }
    }

    flush(
        &mut hosts,
        &mut current_name,
        &mut hostname,
        &mut port,
        &mut user,
        &mut protocol,
        &mut warnings,
    );
    Ok(hosts)
}

/// Parses a MobaXterm `.mxtsessions` INI file for SSH (`#109#`) and RDP (`#91#`) metadata.
/// Embedded passwords or key paths are stripped and never returned.
pub fn parse_mobaxterm_sessions(content: &str) -> Result<Vec<ImportedHost>, ImportError> {
    check_bounds(content)?;
    let mut hosts = Vec::new();
    let mut in_bookmarks = false;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let section = &line[1..line.len() - 1];
            in_bookmarks = section.starts_with("Bookmarks");
            continue;
        }
        if !in_bookmarks {
            continue;
        }
        let Some((raw_name, raw_val)) = line.split_once('=') else {
            continue;
        };
        let Some(name) = validate_name(raw_name) else {
            continue;
        };
        let mut warnings = Vec::new();
        if let Some(rest) = raw_val.strip_prefix("#109#") {
            // Format: #109#0%<host>%<port>%<user>%...
            let parts: Vec<&str> = rest.split('%').collect();
            if parts.len() >= 3 {
                let host = parts[1].trim();
                let port = parts[2].trim().parse::<u16>().unwrap_or(22);
                let user = parts
                    .get(3)
                    .map(|u| u.trim())
                    .filter(|u| !u.is_empty() && validate_user(u).is_ok())
                    .map(str::to_owned);
                if Endpoint::new(host, port).is_ok() {
                    hosts.push(ImportedHost {
                        name,
                        hostname: host.to_owned(),
                        port,
                        user,
                        protocol: ImportedProtocol::Ssh,
                        source: ImportSource::MobaXterm,
                        warnings,
                    });
                }
            }
        } else if let Some(rest) = raw_val.strip_prefix("#91#") {
            // Format: #91#0%<host>%<port>%<user>%...
            let parts: Vec<&str> = rest.split('%').collect();
            if parts.len() >= 3 {
                let host = parts[1].trim();
                let port = parts[2].trim().parse::<u16>().unwrap_or(3389);
                let user = parts
                    .get(3)
                    .map(|u| u.trim())
                    .filter(|u| !u.is_empty() && !u.chars().any(char::is_control))
                    .map(str::to_owned);
                if Endpoint::new(host, port).is_ok() {
                    push_warning(&mut warnings, ImportWarning::UnsupportedDirective);
                    hosts.push(ImportedHost {
                        name,
                        hostname: host.to_owned(),
                        port,
                        user,
                        protocol: ImportedProtocol::Rdp,
                        source: ImportSource::MobaXterm,
                        warnings,
                    });
                }
            }
        }
    }

    Ok(hosts)
}
