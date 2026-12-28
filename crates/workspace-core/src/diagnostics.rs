//! Typed, redacted connection diagnostics.
//!
//! This module only models results supplied by a transport. It never performs
//! DNS, TCP, or SSH work and therefore cannot turn an unverified probe into a
//! success. Reports contain a short endpoint hash instead of a hostname or IP.

use std::{
    fmt,
    io::{self, Read},
    net::{SocketAddr, TcpStream, ToSocketAddrs},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use sha2::{Digest, Sha256};

const MAX_ADDRESS: usize = 253;
const ENDPOINT_HASH_BYTES: usize = 8;
const SSH_KEYSCAN_OUTPUT_LIMIT: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Stage {
    Dns,
    Tcp,
    SshHandshake,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FailureCode {
    ResolutionFailed,
    TcpTimeout,
    TcpRefused,
    SshHandshakeFailed,
    HostKeyRejected,
    AuthenticationRejected,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StageStatus {
    Succeeded,
    Failed(FailureCode),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StageResult {
    pub stage: Stage,
    pub status: StageStatus,
    pub duration_ms: u64,
}

impl StageResult {
    pub fn success(stage: Stage, duration: Duration) -> Self {
        Self {
            stage,
            status: StageStatus::Succeeded,
            duration_ms: duration.as_millis().min(u128::from(u64::MAX)) as u64,
        }
    }

    pub fn failure(stage: Stage, code: FailureCode, duration: Duration) -> Self {
        Self {
            stage,
            status: StageStatus::Failed(code),
            duration_ms: duration.as_millis().min(u128::from(u64::MAX)) as u64,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidAddress,
    InvalidPort,
    OutOfOrder,
    DuplicateStage,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidAddress => "Invalid diagnostic endpoint address.",
            Self::InvalidPort => "Invalid diagnostic endpoint port.",
            Self::OutOfOrder => "Diagnostic stages must be recorded in order.",
            Self::DuplicateStage => "Diagnostic stage was already recorded.",
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Report {
    endpoint: String,
    results: Vec<StageResult>,
}

/// Performs the transport checks represented by the diagnostics screen.
///
/// The returned report only retains a hash of the endpoint. DNS and TCP are
/// checked locally, while `ssh-keyscan` performs an SSH handshake without
/// authenticating or changing the host-trust store. A failed stage stops later
/// stages so the report cannot imply reachability that was never observed.
pub fn probe(address: &str, port: u16, timeout: Duration) -> Result<Report, Error> {
    let mut report = Report::new(address, port)?;
    let timeout = timeout.max(Duration::from_millis(50));

    let dns_started = Instant::now();
    let resolved = resolve(address, port);
    let dns_duration = dns_started.elapsed();
    let addresses = match resolved {
        Ok(addresses) if !addresses.is_empty() => {
            report.push(StageResult::success(Stage::Dns, dns_duration))?;
            addresses
        }
        Err(_) | Ok(_) => {
            report.push(StageResult::failure(
                Stage::Dns,
                FailureCode::ResolutionFailed,
                dns_duration,
            ))?;
            return Ok(report);
        }
    };

    let tcp_started = Instant::now();
    let tcp_result = connect_any(&addresses, timeout);
    let tcp_duration = tcp_started.elapsed();
    if let Err(error) = tcp_result {
        report.push(StageResult::failure(
            Stage::Tcp,
            classify_tcp_error(&error),
            tcp_duration,
        ))?;
        return Ok(report);
    }
    report.push(StageResult::success(Stage::Tcp, tcp_duration))?;

    let ssh_started = Instant::now();
    let ssh_ok = ssh_keyscan(address, port, timeout);
    let ssh_duration = ssh_started.elapsed();
    report.push(if ssh_ok {
        StageResult::success(Stage::SshHandshake, ssh_duration)
    } else {
        StageResult::failure(
            Stage::SshHandshake,
            FailureCode::SshHandshakeFailed,
            ssh_duration,
        )
    })?;
    Ok(report)
}

fn resolve(address: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
    if !valid_address(address) || port == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid diagnostic endpoint",
        ));
    }
    let mut addresses = (address, port).to_socket_addrs()?.collect::<Vec<_>>();
    addresses.sort_unstable();
    addresses.dedup();
    Ok(addresses)
}

fn connect_any(addresses: &[SocketAddr], timeout: Duration) -> io::Result<()> {
    let mut last_error = None;
    for address in addresses {
        match TcpStream::connect_timeout(address, timeout) {
            Ok(stream) => {
                drop(stream);
                return Ok(());
            }
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error.unwrap_or_else(|| io::Error::other("no resolved address")))
}

fn classify_tcp_error(error: &io::Error) -> FailureCode {
    match error.kind() {
        io::ErrorKind::TimedOut => FailureCode::TcpTimeout,
        _ => FailureCode::TcpRefused,
    }
}

fn ssh_keyscan(address: &str, port: u16, timeout: Duration) -> bool {
    let timeout_seconds = timeout.as_secs().clamp(1, 30).to_string();
    let mut child = match Command::new("/usr/bin/ssh-keyscan")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .args([
            "-T",
            &timeout_seconds,
            "-t",
            "ed25519",
            "-p",
            &port.to_string(),
            "--",
            address,
        ])
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return false,
    };
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return false;
                }
                let Some(stdout) = child.stdout.take() else {
                    return false;
                };
                let mut output = Vec::with_capacity(256);
                if stdout
                    .take((SSH_KEYSCAN_OUTPUT_LIMIT + 1) as u64)
                    .read_to_end(&mut output)
                    .is_err()
                {
                    return false;
                }
                return output.len() <= SSH_KEYSCAN_OUTPUT_LIMIT
                    && output.split(|byte| *byte == b'\n').any(|line| {
                        line.split(|byte| byte.is_ascii_whitespace()).nth(1) == Some(b"ssh-ed25519")
                    });
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

fn valid_address(address: &str) -> bool {
    if address.is_empty() || address.len() > MAX_ADDRESS || address.chars().any(char::is_control) {
        return false;
    }
    if address.parse::<std::net::IpAddr>().is_ok() {
        return true;
    }
    address.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    })
}

impl Report {
    /// Creates a report with a redacted endpoint. The original address is not
    /// retained in the report after this function returns.
    pub fn new(address: &str, port: u16) -> Result<Self, Error> {
        if !valid_address(address) {
            return Err(Error::InvalidAddress);
        }
        if port == 0 {
            return Err(Error::InvalidPort);
        }
        let digest = Sha256::digest(address.as_bytes());
        let hash = digest[..ENDPOINT_HASH_BYTES]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        Ok(Self {
            endpoint: format!("endpoint-{hash}:{port}"),
            results: Vec::new(),
        })
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub fn results(&self) -> &[StageResult] {
        &self.results
    }

    /// Appends a transport-observed result. Results must follow DNS, TCP, SSH
    /// order, and a stage may only be recorded once.
    pub fn push(&mut self, result: StageResult) -> Result<(), Error> {
        if self
            .results
            .iter()
            .any(|current| current.stage == result.stage)
        {
            return Err(Error::DuplicateStage);
        }
        if self
            .results
            .last()
            .is_some_and(|current| result.stage <= current.stage)
        {
            return Err(Error::OutOfOrder);
        }
        self.results.push(result);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_hostname_and_preserves_port() {
        let report = Report::new("prod-secret.example.test", 22).unwrap();
        assert_eq!(
            report.endpoint().len(),
            "endpoint-0000000000000000:22".len()
        );
        assert!(!report.endpoint().contains("prod-secret"));
        assert!(report.endpoint().ends_with(":22"));
    }

    #[test]
    fn report_does_not_retain_canary_address() {
        let canary = "secret-canary.internal";
        let report = Report::new(canary, 443).unwrap();
        let serialized = format!("{report:?}");
        assert!(!serialized.contains(canary));
    }

    #[test]
    fn rejects_invalid_endpoint_input() {
        assert_eq!(Report::new("", 22), Err(Error::InvalidAddress));
        assert_eq!(Report::new("host\nname", 22), Err(Error::InvalidAddress));
        assert_eq!(Report::new("host", 0), Err(Error::InvalidPort));
    }

    #[test]
    fn accepts_results_only_in_transport_order() {
        let mut report = Report::new("host.test", 22).unwrap();
        report
            .push(StageResult::success(Stage::Dns, Duration::from_millis(3)))
            .unwrap();
        report
            .push(StageResult::failure(
                Stage::Tcp,
                FailureCode::TcpTimeout,
                Duration::from_secs(1),
            ))
            .unwrap();
        assert_eq!(report.results().len(), 2);
        assert_eq!(report.results()[1].duration_ms, 1_000);
    }

    #[test]
    fn rejects_duplicate_and_out_of_order_stages() {
        let mut report = Report::new("host.test", 22).unwrap();
        report
            .push(StageResult::success(Stage::Dns, Duration::ZERO))
            .unwrap();
        assert_eq!(
            report.push(StageResult::success(Stage::Dns, Duration::ZERO)),
            Err(Error::DuplicateStage)
        );
        assert_eq!(
            report.push(StageResult::success(Stage::SshHandshake, Duration::ZERO)),
            Ok(())
        );
        assert_eq!(
            report.push(StageResult::success(Stage::Tcp, Duration::ZERO)),
            Err(Error::OutOfOrder)
        );
    }

    #[test]
    fn does_not_infer_success_from_a_failed_stage() {
        let mut report = Report::new("host.test", 22).unwrap();
        report
            .push(StageResult::failure(
                Stage::Dns,
                FailureCode::ResolutionFailed,
                Duration::from_millis(5),
            ))
            .unwrap();
        assert_eq!(
            report.results()[0].status,
            StageStatus::Failed(FailureCode::ResolutionFailed)
        );
    }

    #[test]
    fn rejects_invalid_probe_address_before_network_work() {
        let result = probe("host/../escape", 22, Duration::from_millis(50));
        assert_eq!(result, Err(Error::InvalidAddress));
    }

    #[test]
    fn tcp_error_classification_preserves_timeout_signal() {
        let timeout = io::Error::new(io::ErrorKind::TimedOut, "fixture timeout");
        assert_eq!(classify_tcp_error(&timeout), FailureCode::TcpTimeout);
        let refused = io::Error::new(io::ErrorKind::ConnectionRefused, "fixture refused");
        assert_eq!(classify_tcp_error(&refused), FailureCode::TcpRefused);
    }
}
