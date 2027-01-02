pub mod ai;
pub mod context;
pub mod diagnostics;
pub mod fixtures;
pub mod frame;
pub mod geometry;
pub mod importers;
pub mod linux;
pub mod macos;
pub mod mcp;
pub mod metrics;
pub mod quick_connect;
pub mod rdp;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod sftp;
pub mod shell_history;
pub mod snippets;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod ssh;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub mod ssh {
    use std::net::IpAddr;

    pub struct Endpoint;

    impl Endpoint {
        pub fn new(address: &str, port: u16) -> Result<Self, &'static str> {
            if port == 0
                || address.is_empty()
                || address.len() > 253
                || address.chars().any(char::is_control)
            {
                return Err("Enter a valid SSH endpoint.");
            }
            if address.parse::<IpAddr>().is_err()
                && !address.split('.').all(|label| {
                    !label.is_empty()
                        && label.len() <= 63
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                        && label
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                })
            {
                return Err("Enter a valid SSH endpoint.");
            }
            Ok(Self)
        }
    }

    pub fn validate_user(user: &str) -> Result<(), &'static str> {
        if user.is_empty()
            || user.len() > 64
            || user.starts_with('-')
            || !user
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        {
            Err("Enter a valid SSH user.")
        } else {
            Ok(())
        }
    }
}
pub mod ssh_config;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod ssh_effective;
pub mod ssh_keepalive;
pub mod terminal;
pub mod tunnel;
pub mod vault;
pub mod windows;

#[cfg(test)]
mod trust;
