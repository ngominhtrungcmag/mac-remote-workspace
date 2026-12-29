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
    ProxyCommand,
    /// Advisory only: the row is importable, but shared rules are not imported.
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
    // Parallel to `entries`: the block uses only HostName, Port and User.
    let mut plain = Vec::new();
    // Wildcard or top-level HostName/Port/User could also apply to an alias.
    let mut shared_defaults = false;
    let mut current: Vec<String> = Vec::new();
    let mut hostname: Option<String> = None;
    let mut port: Option<u16> = None;
    let mut user: Option<String> = None;
    let mut options = ImportOptions::default();
    let mut unsupported_context = false;
    let mut concrete_block = true;
    let flush = |entries: &mut Vec<SshConfigEntry>,
                 plain: &mut Vec<bool>,
                 current: &mut Vec<String>,
                 hostname: &mut Option<String>,
                 port: &mut Option<u16>,
                 user: &mut Option<String>,
                 options: &mut ImportOptions| {
        for host in current.drain(..) {
            entries.push(SshConfigEntry {
                hostname: hostname.clone().unwrap_or_else(|| host.clone()),
                host,
                port: port.unwrap_or(22),
                user: user.clone(),
                proxy_jump: options.proxy_jump.clone(),
                identity_file: options.identity_file.clone(),
                warning: options.warning,
            });
            plain.push(!options.extra);
        }
        *hostname = None;
        *port = None;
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
        let shared = !concrete_block || current.is_empty();
        if matches!(key.as_str(), "include" | "match")
            || (shared && matches!(key.as_str(), "proxyjump" | "identityfile" | "proxycommand"))
        {
            unsupported_context = true;
        }
        shared_defaults |= shared && matches!(key.as_str(), "hostname" | "port" | "user");
        options.extra |= !matches!(key.as_str(), "host" | "hostname" | "port" | "user");
        match key.as_str() {
            // Lines after Match belong to it, not to the Host block above.
            "match" => {
                flush(
                    &mut entries,
                    &mut plain,
                    &mut current,
                    &mut hostname,
                    &mut port,
                    &mut user,
                    &mut options,
                );
                concrete_block = false;
            }
            "proxycommand" if !value.eq_ignore_ascii_case("none") => {
                if !current.is_empty() {
                    options.warning = Some(ImportWarning::ProxyCommand);
                }
            }
            "host" => {
                flush(
                    &mut entries,
                    &mut plain,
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
                hostname.get_or_insert(value.to_ascii_lowercase());
            }
            "port" => {
                let parsed: u16 = value
                    .parse()
                    .map_err(|_| ParseError::InvalidValue("Invalid SSH config port."))?;
                if parsed == 0 {
                    return Err(ParseError::InvalidValue("Invalid SSH config port."));
                }
                port.get_or_insert(parsed);
            }
            "user" => {
                validate_token(&value, "Invalid SSH config user.")?;
                user.get_or_insert(value);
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
        &mut plain,
        &mut current,
        &mut hostname,
        &mut port,
        &mut user,
        &mut options,
    );
    let certain = !unsupported_context && !shared_defaults;
    let blocks = entries.clone();
    for entry in &mut entries {
        if entry.warning.is_none()
            && let Some(spec) = &entry.proxy_jump
        {
            match resolve_jump(spec, &blocks, &plain, certain) {
                Some(resolved) => entry.proxy_jump = Some(resolved),
                None => entry.warning = Some(ImportWarning::ProxyAlias),
            }
        }
        if unsupported_context && entry.warning.is_none() {
            entry.warning = Some(ImportWarning::Context);
        }
    }
    Ok(entries)
}

/// Replaces Host aliases in a valid ProxyJump with `[user@]hostname:port`.
/// `None` when a hop names an alias whose meaning is not certain.
fn resolve_jump(
    spec: &str,
    blocks: &[SshConfigEntry],
    plain: &[bool],
    certain: bool,
) -> Option<String> {
    let mut hops = Vec::new();
    for part in spec.split(',').map(str::trim) {
        let (user, address) = match part.split_once('@') {
            Some((user, address)) => (Some(user), address),
            None => (None, part),
        };
        let (name, port) = match address.split_once(':') {
            _ if address.starts_with('[') => (address, None),
            Some((name, port)) => (name, Some(port)),
            None => (address, None),
        };
        let mut matches = blocks
            .iter()
            .zip(plain)
            .filter(|(block, _)| block.host.eq_ignore_ascii_case(name));
        let Some((block, &plain)) = matches.next() else {
            hops.push(part.to_owned());
            continue;
        };
        // OpenSSH matches Host case-sensitively.
        if !certain || !plain || block.host != name || matches.next().is_some() {
            return None;
        }
        let host = if block.hostname.contains(':') {
            format!("[{}]", block.hostname)
        } else {
            block.hostname.to_ascii_lowercase()
        };
        let user = user
            .or(block.user.as_deref())
            .map(|user| format!("{user}@"))
            .unwrap_or_default();
        let port = port.map_or_else(|| block.port.to_string(), str::to_owned);
        hops.push(format!("{user}{host}:{port}"));
    }
    let resolved = hops.join(",");
    ProxyJumpChain::parse(&resolved, "destination")
        .is_ok()
        .then_some(resolved)
}

#[derive(Default)]
struct ImportOptions {
    proxy_jump: Option<String>,
    proxy_seen: bool,
    identity_file: Option<String>,
    identity_seen: bool,
    extra: bool,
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
                "ProxyJump bastion\nHost bastion\nHostName bastion.example.test\nIdentityFile ~/b",
                ImportWarning::ProxyAlias,
            ),
        ] {
            let entries =
                parse_config(&format!("Host dest\nHostName dest.example.test\n{options}")).unwrap();
            assert_eq!(entries[0].warning, Some(expected));
        }
    }

    #[test]
    fn shared_rules_warn_without_blocking_and_proxy_command_blocks_its_row() {
        for shared in [
            "Include ~/.orbstack/ssh/config",
            "Match host x\n ProxyJump elsewhere",
            "Host *\n IdentityFile ~/.ssh/all",
        ] {
            let entries = parse_config(&format!(
                "Host own\n ProxyJump jump.example:2200\n IdentityFile ~/.ssh/own\n{shared}"
            ))
            .unwrap();
            assert_eq!(entries[0].warning, Some(ImportWarning::Context));
            assert_eq!(entries[0].proxy_jump.as_deref(), Some("jump.example:2200"));
            assert_eq!(entries[0].identity_file.as_deref(), Some("~/.ssh/own"));
        }
        let entries = parse_config("Host a\n ProxyCommand nc %h %p\nHost b\n").unwrap();
        assert_eq!(entries[0].warning, Some(ImportWarning::ProxyCommand));
        assert_eq!(entries[1].warning, None);
    }

    #[test]
    fn certain_proxy_jump_aliases_are_resolved() {
        let bastion = "Host bastion\n HostName Jump.Example\n Port 2222\n User ops\n";
        let six = "Host six\n HostName 2001:db8::1\n";
        for (spec, expected) in [
            ("bastion", "ops@jump.example:2222"),
            ("me@bastion:23", "me@jump.example:23"),
            ("six,other.example", "[2001:db8::1]:22,other.example"),
        ] {
            let entries =
                parse_config(&format!("Host dest\n ProxyJump {spec}\n{bastion}{six}")).unwrap();
            assert_eq!(entries[0].warning, None);
            assert_eq!(entries[0].proxy_jump.as_deref(), Some(expected));
        }
    }

    #[test]
    fn uncertain_proxy_jump_aliases_block_the_row() {
        let base = "Host dest\n ProxyJump bastion\nHost bastion\n HostName jump.example\n";
        for extra in [
            " ProxyJump first.example",
            " IdentityFile ~/.ssh/jump",
            " ProxyCommand nc %h %p",
            "Host bastion\n Port 23",
            "Host *\n User someone",
            "Include other",
        ] {
            let entries = parse_config(&format!("{base}{extra}")).unwrap();
            assert_eq!(
                entries[0].warning,
                Some(ImportWarning::ProxyAlias),
                "{extra}"
            );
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
