//! Read-only parser for the metadata subset of OpenSSH configuration.
//! Private key directives and all unknown directives are intentionally ignored.
use std::{fs, io, path::Path};

const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SshConfigEntry {
    pub host: String,
    pub hostname: String,
    pub port: u16,
    pub user: Option<String>,
    pub proxy_jump: Option<String>,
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

/// Parses only `Host`, `HostName`, `Port`, `User`, and `ProxyJump`.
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
    let mut proxy_jump: Option<String> = None;

    let flush = |entries: &mut Vec<SshConfigEntry>,
                 current: &mut Vec<String>,
                 hostname: &mut Option<String>,
                 port: &mut u16,
                 user: &mut Option<String>,
                 proxy_jump: &mut Option<String>| {
        for host in current.drain(..) {
            entries.push(SshConfigEntry {
                hostname: hostname.clone().unwrap_or_else(|| host.clone()),
                host,
                port: *port,
                user: user.clone(),
                proxy_jump: proxy_jump.clone(),
            });
        }
        *hostname = None;
        *port = 22;
        *user = None;
        *proxy_jump = None;
    };

    for raw in content.lines() {
        let line = raw.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        let mut words = line.split_whitespace();
        let key = words.next().unwrap_or_default().to_ascii_lowercase();
        let value = words.collect::<Vec<_>>().join(" ");
        match key.as_str() {
            "host" => {
                flush(
                    &mut entries,
                    &mut current,
                    &mut hostname,
                    &mut port,
                    &mut user,
                    &mut proxy_jump,
                );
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
            "proxyjump" => {
                validate_token(&value, "Invalid SSH config ProxyJump.")?;
                proxy_jump = Some(value);
            }
            // IdentityFile, CertificateFile, AddKeysToAgent, and all other directives are ignored.
            _ => {}
        }
    }
    flush(
        &mut entries,
        &mut current,
        &mut hostname,
        &mut port,
        &mut user,
        &mut proxy_jump,
    );
    Ok(entries)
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
                proxy_jump: Some("bastion".into())
            }]
        );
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
