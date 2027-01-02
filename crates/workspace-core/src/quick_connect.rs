//! Strict parser for command-palette quick-connect endpoints.
use std::net::IpAddr;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QuickConnect {
    pub user: Option<String>,
    pub host: String,
    pub port: u16,
}

pub fn parse(input: &str) -> Result<QuickConnect, &'static str> {
    let input = input.trim();
    if input.is_empty() || input.len() > 512 || input.chars().any(char::is_control) {
        return Err("Enter a host in user@host:port form.");
    }
    let (user, endpoint) = input
        .rsplit_once('@')
        .map_or((None, input), |(u, e)| (Some(u), e));
    if let Some(user) = user
        && (user.is_empty()
            || user.len() > 128
            || !user
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')))
    {
        return Err("Invalid username.");
    }
    let (host, port) = if endpoint.starts_with('[') {
        let close = endpoint.find(']').ok_or("Invalid bracketed host.")?;
        let host = &endpoint[1..close];
        let suffix = &endpoint[close + 1..];
        if suffix.is_empty() {
            (host, 22)
        } else {
            let port = suffix.strip_prefix(':').ok_or("Invalid bracketed host.")?;
            (host, parse_port(port)?)
        }
    } else if let Some((host, port)) = endpoint.rsplit_once(':') {
        if host.contains(':') {
            return Err("IPv6 addresses must use brackets.");
        }
        (host, parse_port(port)?)
    } else {
        (endpoint, 22)
    };
    validate_host(host)?;
    Ok(QuickConnect {
        user: user.map(str::to_owned),
        host: host.to_ascii_lowercase(),
        port,
    })
}
fn parse_port(port: &str) -> Result<u16, &'static str> {
    let value = port.parse().map_err(|_| "Invalid port.")?;
    if value == 0 {
        Err("Invalid port.")
    } else {
        Ok(value)
    }
}
fn validate_host(host: &str) -> Result<(), &'static str> {
    if host.is_empty() || host.len() > 253 || host.chars().any(char::is_control) {
        return Err("Invalid host.");
    }
    if host.parse::<IpAddr>().is_ok() {
        return Ok(());
    }
    if host.split('.').any(|part| {
        part.is_empty()
            || part.len() > 63
            || part.starts_with('-')
            || part.ends_with('-')
            || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }) {
        return Err("Invalid host.");
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_forms() {
        assert_eq!(
            parse("deploy@Host.Example:2222").unwrap(),
            QuickConnect {
                user: Some("deploy".into()),
                host: "host.example".into(),
                port: 2222
            }
        );
        assert_eq!(parse("[2001:db8::1]:2200").unwrap().port, 2200);
        assert_eq!(parse("host").unwrap().port, 22);
    }
    #[test]
    fn rejects_unsafe_forms() {
        assert!(parse("ops;id@host:22").is_err());
        assert!(parse("2001:db8::1:22").is_err());
        assert!(parse("host:0").is_err());
        assert!(parse("[2001:db8::1]junk").is_err());
        assert!(parse("[2001:db8::1]:").is_err());
        assert_eq!(parse("[2001:db8::1]").unwrap().port, 22);
    }
}
