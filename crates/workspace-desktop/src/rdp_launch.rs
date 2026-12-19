//! Endpoint-only handoff to the platform RDP client (FR-016, TC-014, SEC-T06).

use std::net::{Ipv4Addr, Ipv6Addr};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchError {
    InvalidEndpoint,
    #[cfg(not(target_os = "macos"))]
    UnsupportedPlatform,
    #[cfg(target_os = "macos")]
    ClientNotFound,
    #[cfg(target_os = "macos")]
    HandoffFailed,
    #[cfg(target_os = "macos")]
    TimedOut,
}

impl LaunchError {
    pub fn message(self) -> &'static str {
        match self {
            Self::InvalidEndpoint => "Enter a valid RDP host address and a port from 1 to 65535.",
            #[cfg(not(target_os = "macos"))]
            Self::UnsupportedPlatform => "Open your RDP client and enter the endpoint manually.",
            #[cfg(target_os = "macos")]
            Self::ClientNotFound => {
                "Windows App was not found. Install it or enter the endpoint in your RDP client."
            }
            #[cfg(target_os = "macos")]
            Self::HandoffFailed => {
                "Couldn’t open Windows App. Check that it is installed or enter the endpoint manually."
            }
            #[cfg(target_os = "macos")]
            Self::TimedOut => {
                "Windows App did not confirm the handoff in time. Check Windows App before retrying."
            }
        }
    }
}

pub fn endpoint(address: &str, port: u16) -> Result<String, LaunchError> {
    if port == 0 || address.is_empty() || address.len() > 253 {
        return Err(LaunchError::InvalidEndpoint);
    }

    if address.contains(':') {
        let ipv6 = address
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(address)
            .parse::<Ipv6Addr>()
            .map_err(|_| LaunchError::InvalidEndpoint)?;
        return Ok(format!("[{ipv6}]:{port}"));
    }
    if address
        .bytes()
        .all(|byte| byte.is_ascii_digit() || byte == b'.')
    {
        let ipv4 = address
            .parse::<Ipv4Addr>()
            .map_err(|_| LaunchError::InvalidEndpoint)?;
        return Ok(format!("{ipv4}:{port}"));
    }
    if !address.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    }) {
        return Err(LaunchError::InvalidEndpoint);
    }
    Ok(format!("{}:{port}", address.to_ascii_lowercase()))
}

#[cfg(target_os = "macos")]
pub async fn launch(address: &str, port: u16) -> Result<(), LaunchError> {
    macos::handoff(address, port).await
}

#[cfg(not(target_os = "macos"))]
pub async fn launch(address: &str, port: u16) -> Result<(), LaunchError> {
    let _ = endpoint(address, port)?;
    Err(LaunchError::UnsupportedPlatform)
}

#[cfg(target_os = "macos")]
mod macos {
    use std::time::Duration;

    use smol::{
        Timer, future,
        io::AsyncReadExt,
        process::{Command, Stdio},
    };

    use super::{LaunchError, endpoint};

    const TIMEOUT: Duration = Duration::from_secs(5);
    const ERROR_LIMIT: u64 = 1024;
    const BUNDLE_ID: &str = "com.microsoft.rdc.macos";

    pub(super) async fn handoff(address: &str, port: u16) -> Result<(), LaunchError> {
        run(command(address, port)?, TIMEOUT).await
    }

    fn command(address: &str, port: u16) -> Result<Command, LaunchError> {
        let encoded_endpoint = endpoint(address, port)?
            .replace(':', "%3A")
            .replace('[', "%5B")
            .replace(']', "%5D");
        let mut command = Command::new("/usr/bin/open");
        command.args([
            "-b",
            BUNDLE_ID,
            &format!("rdp://full%20address=s%3A{encoded_endpoint}"),
        ]);
        Ok(command)
    }

    async fn run(mut command: Command, timeout: Duration) -> Result<(), LaunchError> {
        let mut child = command
            .env_clear()
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .reap_on_drop(true)
            .spawn()
            .map_err(|_| LaunchError::HandoffFailed)?;
        let mut stderr = child
            .stderr
            .take()
            .ok_or(LaunchError::HandoffFailed)?
            .take(ERROR_LIMIT);

        future::or(
            async {
                Timer::after(timeout).await;
                Err(LaunchError::TimedOut)
            },
            async {
                let mut error = Vec::new();
                stderr
                    .read_to_end(&mut error)
                    .await
                    .map_err(|_| LaunchError::HandoffFailed)?;
                drop(stderr);
                let status = child
                    .status()
                    .await
                    .map_err(|_| LaunchError::HandoffFailed)?;
                if status.success() {
                    return Ok(());
                }

                // shortcut: open emits text rather than a distinct status for missing apps, use a structured Launch Services error if this diagnostic changes.
                if error.starts_with(b"LSCopyApplicationURLsForBundleIdentifier() failed")
                    || error.starts_with(b"Unable to find application with bundle identifier")
                {
                    return Err(LaunchError::ClientNotFound);
                }
                Err(LaunchError::HandoffFailed)
            },
        )
        .await
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn passes_the_fixed_client_and_only_an_encoded_endpoint() {
            let command = command("[2001:db8::1]", 3390).unwrap();
            assert_eq!(command.get_program(), "/usr/bin/open");
            assert_eq!(
                command.get_args().collect::<Vec<_>>(),
                [
                    "-b",
                    BUNDLE_ID,
                    "rdp://full%20address=s%3A%5B2001%3Adb8%3A%3A1%5D%3A3390"
                ],
            );
            let command = super::command("Example.Test", 3389).unwrap();
            assert_eq!(
                command.get_args().last().unwrap(),
                "rdp://full%20address=s%3Aexample.test%3A3389"
            );
        }

        #[test]
        fn classifies_handoff_success_failure_missing_client_and_timeout() {
            assert_eq!(
                smol::block_on(run(Command::new("/usr/bin/true"), TIMEOUT)),
                Ok(())
            );
            assert_eq!(
                smol::block_on(run(Command::new("/usr/bin/false"), TIMEOUT)),
                Err(LaunchError::HandoffFailed)
            );
            let mut missing = Command::new("/bin/sh");
            missing.args([
                "-c",
                "printf '%s\n' 'LSCopyApplicationURLsForBundleIdentifier() failed' >&2; exit 1",
            ]);
            assert_eq!(
                smol::block_on(run(missing, TIMEOUT)),
                Err(LaunchError::ClientNotFound)
            );
            let mut slow = Command::new("/bin/sleep");
            slow.arg("2");
            assert_eq!(
                smol::block_on(run(slow, Duration::from_millis(10))),
                Err(LaunchError::TimedOut)
            );
        }
    }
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
        assert_eq!(
            endpoint("example.test", 0),
            Err(LaunchError::InvalidEndpoint)
        );
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn valid_endpoints_report_manual_fallback_on_other_platforms() {
        assert_eq!(
            smol::block_on(launch("example.test", 3389)),
            Err(LaunchError::UnsupportedPlatform),
        );
    }
}
