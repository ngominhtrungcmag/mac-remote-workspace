//! Read-only parser for the metadata subset of OpenSSH configuration.
//! Only the IdentityFile path is imported; private key material is never read.
use crate::tunnel::ProxyJumpChain;
use std::{fs, io, path::Path};

const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SshConfigEntry {
    pub host: String,
    pub hostname: String,
    pub port: u16,
    pub user: Option<String>,
    pub proxy_jump: Option<String>,
    pub identity_file: Option<String>,
    pub warning: Option<ImportWarning>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImportWarning {
    MultipleIdentityFiles,
    IdentityPath,
    ProxySyntax,
    ProxyAlias,
    Context,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ParseError {
    InvalidDirective(String),
    InvalidValue(&'static str),
    TooLarge,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidDirective(value) => write!(f, "invalid SSH config directive: {value}"),
            Self::InvalidValue(value) => f.write_str(value),
            Self::TooLarge => f.write_str("SSH config is larger than the supported limit"),
        }
    }
}
impl std::error::Error for ParseError {}

/// Parses the supported concrete host metadata and flags unsupported routing.
/// Wildcard and negated host patterns are omitted because they are not concrete inventory entries.
pub fn parse_config(content: &str) -> Result<Vec<SshConfigEntry>, ParseError> {
    if content.len() as u64 > MAX_CONFIG_BYTES {
        return Err(ParseError::TooLarge);
    }
    let mut entries = Vec::new();
    let mut current: Vec<String> = Vec::new();
    let mut hostname: Option<String> = None;
    let mut port = 22u16;
    let mut user: Option<String> = None;
    let mut options = ImportOptions::default();
    let mut unsupported_context = false;
    let mut concrete_block = true;
    let flush = |entries: &mut Vec<SshConfigEntry>,
                 current: &mut Vec<String>,
                 hostname: &mut Option<String>,
                 port: &mut u16,
                 user: &mut Option<String>,
                 options: &mut ImportOptions| {
        for host in current.drain(..) {
            entries.push(SshConfigEntry {
                hostname: hostname.clone().unwrap_or_else(|| host.clone()),
                host,
                port: *port,
                user: user.clone(),
                proxy_jump: options.proxy_jump.clone(),
                identity_file: options.identity_file.clone(),
                warning: options.warning,
            });
        }
        *hostname = None;
        *port = 22;
        *user = None;
        *options = ImportOptions::default();
    };

    for raw in content.lines() {
        let line = raw.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        let (key, value) = line
            .split_once(|c: char| c.is_ascii_whitespace() || c == '=')
            .unwrap_or((line, ""));
        let key = key.to_ascii_lowercase();
        let value = value
            .trim()
            .strip_prefix('=')
            .unwrap_or(value.trim())
            .trim()
            .to_owned();
        if matches!(key.as_str(), "include" | "match" | "proxycommand")
            || ((!concrete_block || current.is_empty())
                && matches!(key.as_str(), "proxyjump" | "identityfile"))
        {
            unsupported_context = true;
        }
        match key.as_str() {
            "host" => {
                flush(
                    &mut entries,
                    &mut current,
                    &mut hostname,
                    &mut port,
                    &mut user,
                    &mut options,
                );
                concrete_block = !value
                    .split_whitespace()
                    .any(|host| host.contains(['*', '?', '!']));
                for host in value.split_whitespace() {
                    if host.starts_with('!') || host.contains('*') || host.contains('?') {
                        continue;
                    }
                    validate_token(host, "Invalid Host entry.")?;
                    current.push(host.to_owned());
                }
            }
            "hostname" => {
                validate_host(&value)?;
                hostname = Some(value.to_ascii_lowercase());
            }
            "port" => {
                port = value
                    .parse()
                    .map_err(|_| ParseError::InvalidValue("Invalid SSH config port."))?;
                if port == 0 {
                    return Err(ParseError::InvalidValue("Invalid SSH config port."));
                }
            }
            "user" => {
                validate_token(&value, "Invalid SSH config user.")?;
                user = Some(value);
            }
            // OpenSSH keeps the first value, including "none".
            "proxyjump" if !options.proxy_seen => {
                options.proxy_seen = true;
                if value.eq_ignore_ascii_case("none") {
                    continue;
                }
                if ProxyJumpChain::parse(&value, "destination").is_err() {
                    options.warning = Some(ImportWarning::ProxySyntax);
                }
                options.proxy_jump = Some(value);
            }
            "identityfile" => {
                let path = value
                    .strip_prefix('"')
                    .and_then(|value| value.strip_suffix('"'))
                    .unwrap_or(&value);
                if options.identity_seen {
                    options.warning = Some(ImportWarning::MultipleIdentityFiles);
                } else if !path.eq_ignore_ascii_case("none") {
                    if (!Path::new(path).is_absolute() && !path.starts_with("~/"))
                        || path.contains(['%', '$', '"', '\\', '#'])
                    {
                        options.warning = Some(ImportWarning::IdentityPath);
                    }
                    options.identity_file = Some(path.to_owned());
                }
                options.identity_seen = true;
            }
            _ => {}
        }
    }
    flush(
        &mut entries,
        &mut current,
        &mut hostname,
        &mut port,
        &mut user,
        &mut options,
    );
    let aliases: std::collections::HashSet<_> = entries
        .iter()
        .filter(|entry| {
            !entry.host.eq_ignore_ascii_case(&entry.hostname)
                || entry.port != 22
                || entry.user.is_some()
                || entry.identity_file.is_some()
                || entry.proxy_jump.is_some()
        })
        .map(|entry| entry.host.to_ascii_lowercase())
        .collect();
    for entry in &mut entries {
        if entry.warning.is_none()
            && let Some(chain) = entry
                .proxy_jump
                .as_deref()
                .and_then(|spec| ProxyJumpChain::parse(spec, "destination").ok())
            && chain.hops().iter().any(|hop| aliases.contains(&hop.host))
        {
            entry.warning = Some(ImportWarning::ProxyAlias);
        }
        if unsupported_context && entry.warning.is_none() {
            entry.warning = Some(ImportWarning::Context);
        }
    }
    Ok(entries)
}

#[derive(Default)]
struct ImportOptions {
    proxy_jump: Option<String>,
    proxy_seen: bool,
    identity_file: Option<String>,
    identity_seen: bool,
    warning: Option<ImportWarning>,
}

pub fn read_config(path: &Path) -> io::Result<Vec<SshConfigEntry>> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.file_type().is_file() || metadata.len() > MAX_CONFIG_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "SSH config must be a regular file under 1 MiB",
        ));
    }
    let content = fs::read_to_string(path)?;
    parse_config(&content).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn validate_token(value: &str, message: &'static str) -> Result<(), ParseError> {
    if value.is_empty()
        || value.len() > 253
        || value.chars().any(char::is_control)
        || value.contains('=')
    {
        return Err(ParseError::InvalidValue(message));
    }
    Ok(())
}
fn validate_host(value: &str) -> Result<(), ParseError> {
    validate_token(value, "Invalid SSH config hostname.")?;
    if value.parse::<std::net::IpAddr>().is_ok() {
        return Ok(());
    }
    if value.split('.').any(|label| {
        label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }) {
        return Err(ParseError::InvalidValue("Invalid SSH config hostname."));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_metadata_and_ignores_secrets() {
        let entries = parse_config("Host prod\n HostName PROD.Example\n Port 2222\n User deploy\n IdentityFile ~/.ssh/id_ed25519\n ProxyJump bastion\n").unwrap();
        assert_eq!(
            entries,
            vec![SshConfigEntry {
                host: "prod".into(),
                hostname: "prod.example".into(),
                port: 2222,
                user: Some("deploy".into()),
                proxy_jump: Some("bastion".into()),
                identity_file: Some("~/.ssh/id_ed25519".into()),
                warning: None
            }]
        );
    }
    #[test]
    fn unsupported_connection_metadata_is_visible_in_preview() {
        for (options, expected) in [
            ("IdentityFile ~/.ssh/%h", ImportWarning::IdentityPath),
            (
                "IdentityFile ~/.ssh/a\nIdentityFile ~/.ssh/b",
                ImportWarning::MultipleIdentityFiles,
            ),
            (
                "ProxyJump bastion\nHost bastion\nHostName bastion.example.test",
                ImportWarning::ProxyAlias,
            ),
        ] {
            let entries =
                parse_config(&format!("Host dest\nHostName dest.example.test\n{options}")).unwrap();
            assert_eq!(entries[0].warning, Some(expected));
        }
    }

    #[test]
    fn the_first_proxy_jump_wins() {
        for (options, expected) in [
            ("ProxyJump first\nProxyJump second", Some("first")),
            ("ProxyJump none\nProxyJump second", None),
        ] {
            let entries = parse_config(&format!("Host dest\n{options}")).unwrap();
            assert_eq!(entries[0].proxy_jump.as_deref(), expected);
        }
    }

    #[test]
    fn skips_wildcards_and_rejects_bad_ports() {
        assert!(
            parse_config("Host *\n IdentityFile ~/.ssh/id\n")
                .unwrap()
                .is_empty()
        );
        assert!(parse_config("Host prod\n Port 0\n").is_err());
    }
}
