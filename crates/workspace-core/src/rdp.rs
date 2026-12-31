//! Pure policy and framing primitives for the Rust RDP session boundary.
//!
//! This module deliberately does not open a network connection or load a FreeRDP
//! library. The transport/helper layer must consume these checked values.

use std::{net::IpAddr, path::Path, time::Duration};

use sha2::{Digest, Sha256};

pub mod files;
pub mod remote_app;
#[cfg(target_os = "macos")]
pub mod snapshot;

pub const MAX_HELPER_MESSAGE: usize = 1024 * 1024;
pub const MAX_FRAME_DIMENSION: u32 = 16_384;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Endpoint {
    pub address: String,
    pub port: u16,
}

impl Endpoint {
    pub fn new(address: &str, port: u16) -> Result<Self, &'static str> {
        let input = address;
        let address = address.trim();
        if port == 0 || address.is_empty() || address.len() > 253 || input != address {
            return Err("Invalid RDP endpoint.");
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
            return Err("Invalid RDP endpoint.");
        }
        Ok(Self {
            address: address.to_ascii_lowercase(),
            port,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConnectionOptions {
    pub endpoint: Endpoint,
    pub username: String,
    pub width: u32,
    pub height: u32,
    pub scale_percent: u16,
}

impl ConnectionOptions {
    pub fn new(endpoint: Endpoint, username: &str) -> Result<Self, &'static str> {
        if username.is_empty()
            || username.len() > 128
            || username.starts_with('-')
            || !username.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b'@')
            })
        {
            return Err("Invalid RDP username.");
        }
        Ok(Self {
            endpoint,
            username: username.to_owned(),
            width: 1280,
            height: 800,
            scale_percent: 100,
        })
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if self.width == 0
            || self.height == 0
            || self.width > MAX_FRAME_DIMENSION
            || self.height > MAX_FRAME_DIMENSION
            || !(50..=300).contains(&self.scale_percent)
        {
            return Err("Invalid RDP display geometry.");
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CertificateFingerprint(pub [u8; 32]);

impl CertificateFingerprint {
    pub fn sha256(certificate_der: &[u8]) -> Self {
        Self(Sha256::digest(certificate_der).into())
    }

    pub fn hex(self) -> String {
        self.0.iter().map(|byte| format!("{byte:02x}")).collect()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CertificateTrust {
    Unknown {
        observed: CertificateFingerprint,
    },
    Trusted {
        fingerprint: CertificateFingerprint,
    },
    Mismatch {
        expected: CertificateFingerprint,
        observed: CertificateFingerprint,
    },
}

impl CertificateTrust {
    /// Authentication is permitted only after the observed certificate matches
    /// the already trusted fingerprint. Unknown certificates require an
    /// explicit trust decision, while mismatches are always rejected here.
    pub fn allows_connection(&self) -> bool {
        matches!(self, Self::Trusted { .. })
    }
}

pub fn evaluate_certificate(
    expected: Option<CertificateFingerprint>,
    observed: CertificateFingerprint,
) -> CertificateTrust {
    match expected {
        None => CertificateTrust::Unknown { observed },
        Some(expected) if expected == observed => CertificateTrust::Trusted {
            fingerprint: observed,
        },
        Some(expected) => CertificateTrust::Mismatch { expected, observed },
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RedirectionPolicy {
    pub clipboard: bool,
    pub audio: bool,
    pub microphone: bool,
    pub folders: bool,
}

impl RedirectionPolicy {
    pub fn with_clipboard(mut self, enabled: bool) -> Self {
        self.clipboard = enabled;
        self
    }

    pub fn with_audio(mut self, enabled: bool) -> Self {
        self.audio = enabled;
        self
    }

    pub fn with_microphone(mut self, enabled: bool) -> Self {
        self.microphone = enabled;
        self
    }

    pub fn with_folders(mut self, enabled: bool) -> Self {
        self.folders = enabled;
        self
    }

    pub fn folder_allowed(&self, path: &Path) -> bool {
        self.folders
            && path.is_absolute()
            && path
                .components()
                .all(|component| !matches!(component, std::path::Component::ParentDir))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReconnectPolicy {
    pub max_attempts: u8,
    pub initial_delay: Duration,
    pub max_delay: Duration,
}

impl Default for ReconnectPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 3,
            initial_delay: Duration::from_millis(250),
            max_delay: Duration::from_secs(8),
        }
    }
}

impl ReconnectPolicy {
    pub fn delay(&self, attempt: u8) -> Option<Duration> {
        if attempt >= self.max_attempts {
            return None;
        }
        let multiplier = 1u32.checked_shl(attempt.into()).unwrap_or(u32::MAX);
        Some(
            self.initial_delay
                .saturating_mul(multiplier)
                .min(self.max_delay),
        )
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReconnectController {
    policy: ReconnectPolicy,
    generation: u64,
    attempt: u8,
}

impl ReconnectController {
    pub fn new(policy: ReconnectPolicy) -> Self {
        Self {
            policy,
            generation: 0,
            attempt: 0,
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn disconnect(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.attempt = 0;
    }

    pub fn next(&mut self, generation: u64, cancelled: bool) -> Option<Duration> {
        if cancelled || generation != self.generation {
            return None;
        }
        let delay = self.policy.delay(self.attempt)?;
        self.attempt = self.attempt.saturating_add(1);
        Some(delay)
    }

    /// Input is intentionally not stored here. A reconnect starts with a clean input state.
    pub fn accepts_input(&self, generation: u64) -> bool {
        generation == self.generation
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HelperMessage {
    pub tag: u8,
    pub body: Vec<u8>,
}

impl HelperMessage {
    pub fn new(tag: u8, body: Vec<u8>) -> Result<Self, &'static str> {
        if body.len() > MAX_HELPER_MESSAGE - 1 {
            return Err("RDP helper message is too large.");
        }
        Ok(Self { tag, body })
    }

    pub fn encode(&self) -> Result<Vec<u8>, &'static str> {
        let length = self
            .body
            .len()
            .checked_add(1)
            .ok_or("RDP helper message is too large.")?;
        if length > MAX_HELPER_MESSAGE || length > u32::MAX as usize {
            return Err("RDP helper message is too large.");
        }
        let mut output = Vec::with_capacity(length + 4);
        output.extend_from_slice(&(length as u32).to_be_bytes());
        output.push(self.tag);
        output.extend_from_slice(&self.body);
        Ok(output)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, &'static str> {
        if bytes.len() < 5 {
            return Err("RDP helper message is truncated.");
        }
        let length = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
        if length == 0 || length > MAX_HELPER_MESSAGE || length + 4 != bytes.len() {
            return Err("Invalid RDP helper message length.");
        }
        Self::new(bytes[4], bytes[5..].to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_endpoint_options_and_geometry() {
        let endpoint = Endpoint::new("RDP.EXAMPLE.TEST", 3389).unwrap();
        let mut options = ConnectionOptions::new(endpoint, "qa_user").unwrap();
        assert_eq!(options.endpoint.address, "rdp.example.test");
        options.width = MAX_FRAME_DIMENSION + 1;
        assert!(options.validate().is_err());
        assert!(
            ConnectionOptions::new(Endpoint::new("example.test", 3389).unwrap(), "-o").is_err()
        );
        for invalid in [
            "",
            " host.example.test",
            "host..example.test",
            "host/../x",
            "[::1]",
        ] {
            assert!(
                Endpoint::new(invalid, 3389).is_err(),
                "accepted {invalid:?}"
            );
        }
        assert!(Endpoint::new("::1", 3389).is_ok());
        assert!(Endpoint::new("host.example.test", 0).is_err());
    }

    #[test]
    fn certificate_trust_distinguishes_unknown_trusted_and_mismatch() {
        let one = CertificateFingerprint::sha256(b"one");
        let two = CertificateFingerprint::sha256(b"two");
        assert!(matches!(
            evaluate_certificate(None, one),
            CertificateTrust::Unknown { .. }
        ));
        assert!(matches!(
            evaluate_certificate(Some(one), one),
            CertificateTrust::Trusted { .. }
        ));
        assert!(matches!(
            evaluate_certificate(Some(one), two),
            CertificateTrust::Mismatch { .. }
        ));
        assert!(!evaluate_certificate(None, one).allows_connection());
        assert!(evaluate_certificate(Some(one), one).allows_connection());
        assert!(!evaluate_certificate(Some(one), two).allows_connection());
        assert_eq!(one.hex().len(), 64);
    }

    #[test]
    fn policy_defaults_deny_and_folder_path_is_constrained() {
        let policy = RedirectionPolicy::default();
        assert!(!policy.clipboard && !policy.audio && !policy.microphone && !policy.folders);
        // "/tmp" has no drive on Windows, so it is not absolute there.
        let folder = std::env::temp_dir();
        assert!(!policy.folder_allowed(&folder));
        assert!(policy.with_folders(true).folder_allowed(&folder));
        assert!(
            !policy
                .with_folders(true)
                .folder_allowed(&folder.join("..").join("etc"))
        );
    }

    #[test]
    fn reconnect_is_bounded_cancelled_and_has_no_replay_state() {
        let mut controller = ReconnectController::new(ReconnectPolicy {
            max_attempts: 2,
            ..Default::default()
        });
        let generation = controller.generation();
        assert_eq!(
            controller.next(generation, false),
            Some(Duration::from_millis(250))
        );
        assert_eq!(
            controller.next(generation, false),
            Some(Duration::from_millis(500))
        );
        assert_eq!(controller.next(generation, false), None);
        controller.disconnect();
        assert!(!controller.accepts_input(generation));
        assert_eq!(controller.next(controller.generation(), true), None);
    }

    #[test]
    fn helper_messages_are_length_bounded_and_round_trip() {
        let message = HelperMessage::new(7, vec![1, 2, 3]).unwrap();
        let bytes = message.encode().unwrap();
        assert_eq!(HelperMessage::decode(&bytes), Ok(message));
        assert!(HelperMessage::decode(&[0, 0, 0, 2, 1]).is_err());
        assert!(HelperMessage::new(1, vec![0; MAX_HELPER_MESSAGE]).is_err());
    }
}
