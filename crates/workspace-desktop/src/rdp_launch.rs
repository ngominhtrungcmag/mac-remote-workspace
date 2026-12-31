//! One validated target for the saved-PC editor, Quick Connect and clipboard.
use workspace_core::rdp::Endpoint;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchError {
    InvalidEndpoint,
    Unavailable,
}

impl LaunchError {
    pub fn message(self) -> &'static str {
        match self {
            Self::InvalidEndpoint => "Enter a valid RDP host address and a port from 1 to 65535.",
            Self::Unavailable => "Could not open a remote desktop window.",
        }
    }
}

pub(super) struct RdpTarget<'a> {
    pub host: &'a str,
    pub port: u16,
    #[cfg(not(target_os = "windows"))]
    pub endpoint: String,
}

pub(super) fn rdp_target<'a>(
    input: &'a str,
    separate_port: &str,
) -> Result<RdpTarget<'a>, LaunchError> {
    let input = input.trim_matches(' ');
    // Only brackets disambiguate an IPv6 port from the final address segment.
    let (host, port) = match input.rsplit_once(':') {
        Some((host, port))
            if !host.contains(':') || (host.starts_with('[') && host.ends_with(']')) =>
        {
            (host, port)
        }
        _ => (input, separate_port.trim_matches(' ')),
    };
    if port.len() > 5 || !port.bytes().all(|b| b.is_ascii_digit()) {
        return Err(LaunchError::InvalidEndpoint);
    }
    let port = port.parse().map_err(|_| LaunchError::InvalidEndpoint)?;
    #[cfg(target_os = "windows")]
    endpoint(host, port)?;
    #[cfg(not(target_os = "windows"))]
    let endpoint = endpoint(host, port)?;
    let host = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    Ok(RdpTarget {
        host,
        port,
        #[cfg(not(target_os = "windows"))]
        endpoint,
    })
}

pub fn endpoint(address: &str, port: u16) -> Result<String, LaunchError> {
    if address.contains(':') {
        let ipv6 = address
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(address)
            .parse::<std::net::Ipv6Addr>()
            .map_err(|_| LaunchError::InvalidEndpoint)?;
        if port == 0 {
            return Err(LaunchError::InvalidEndpoint);
        }
        return Ok(format!("[{ipv6}]:{port}"));
    }
    if address.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && address.parse::<std::net::Ipv4Addr>().is_err()
    {
        return Err(LaunchError::InvalidEndpoint);
    }
    let host = Endpoint::new(address, port).map_err(|_| LaunchError::InvalidEndpoint)?;
    Ok(format!("{}:{port}", host.address))
}

pub(super) fn open(address: &str, port: u16, _cx: &mut gpui::App) -> Result<(), LaunchError> {
    endpoint(address, port)?;
    #[cfg(target_os = "macos")]
    {
        super::rdp_window::open(address.to_owned(), port, _cx).map_err(|_| LaunchError::Unavailable)
    }
    #[cfg(not(target_os = "macos"))]
    Err(LaunchError::Unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_dns_ipv4_and_bracketed_or_bare_ipv6() {
        for (address, expected) in [
            ("Example.Test", "example.test:3389"),
            ("localhost", "localhost:3389"),
            ("192.0.2.14", "192.0.2.14:3389"),
            ("2001:0db8::1", "[2001:db8::1]:3389"),
            ("[::1]", "[::1]:3389"),
        ] {
            assert_eq!(endpoint(address, 3389).unwrap(), expected);
        }
    }
    #[test]
    fn rejects_injected_urls_bad_labels_and_ambiguous_numeric_hosts() {
        for address in [
            "",
            " test.example",
            "example.test\r\npassword",
            "example.test?user=s:other",
            "example.test%26",
            "example.test/other",
            "user@example.test",
            "example.test:3389",
            "example.test.",
            "example..test",
            "bad_hostname.test",
            "example.-test",
            "example.test-",
            "127.1",
            "127.0.0.01",
            "256.0.0.1",
            "[192.0.2.14]",
            "fe80::1%en0",
        ] {
            assert_eq!(
                endpoint(address, 3389),
                Err(LaunchError::InvalidEndpoint),
                "{address:?}"
            );
        }
        assert!(endpoint("example.test", 0).is_err());
        assert!(endpoint("::1", 0).is_err());
    }
}
