use std::{
    net::{SocketAddr, TcpStream},
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::STANDARD_NO_PAD};
use ssh2::{HashType, Session};

const LIBSSH2_ERROR_AUTHENTICATION_FAILED: i32 = -18;
pub const MAX_SSH_USERNAME_BYTES: usize = 256;
pub const MAX_SSH_PASSWORD_BYTES: usize = 1024;

pub const ERR_SEC_USER_CANCELED: i32 = -128;
pub const ERR_SEC_NOT_AVAILABLE: i32 = -25_291;
pub const ERR_SEC_AUTH_FAILED: i32 = -25_293;
pub const ERR_SEC_ITEM_NOT_FOUND: i32 = -25_300;
pub const ERR_SEC_INTERACTION_NOT_ALLOWED: i32 = -25_308;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeychainAccessError {
    NotFound,
    AccessDenied,
    LockedOrUnavailable,
    InvalidInput,
    Unexpected(i32),
}

pub fn classify_keychain_status(os_status: i32) -> KeychainAccessError {
    match os_status {
        ERR_SEC_ITEM_NOT_FOUND => KeychainAccessError::NotFound,
        ERR_SEC_USER_CANCELED | ERR_SEC_AUTH_FAILED => KeychainAccessError::AccessDenied,
        ERR_SEC_INTERACTION_NOT_ALLOWED | ERR_SEC_NOT_AVAILABLE => {
            KeychainAccessError::LockedOrUnavailable
        }
        other => KeychainAccessError::Unexpected(other),
    }
}

#[derive(Debug)]
pub enum SpikeError {
    NonLoopback,
    MissingHostKey,
    InvalidCredentials(&'static str),
    Ssh(ssh2::Error),
    Io(std::io::Error),
}

pub fn validate_ssh_credentials(username: &str, password: &[u8]) -> Result<(), SpikeError> {
    let trimmed = username.trim();
    if trimmed.is_empty() {
        return Err(SpikeError::InvalidCredentials("username must not be empty"));
    }
    if username.len() > MAX_SSH_USERNAME_BYTES {
        return Err(SpikeError::InvalidCredentials(
            "username exceeds maximum safe FFI byte length",
        ));
    }
    if username.bytes().any(|b| b == 0 || b.is_ascii_control()) {
        return Err(SpikeError::InvalidCredentials(
            "username contains disallowed control or NUL byte",
        ));
    }
    if password.is_empty() {
        return Err(SpikeError::InvalidCredentials("password must not be empty"));
    }
    if password.len() > MAX_SSH_PASSWORD_BYTES {
        return Err(SpikeError::InvalidCredentials(
            "password exceeds maximum safe FFI byte length",
        ));
    }
    if password.contains(&0) {
        return Err(SpikeError::InvalidCredentials(
            "password contains disallowed NUL byte",
        ));
    }
    Ok(())
}

pub fn authenticate_with_password(
    session: &Session,
    username: &str,
    password: &str,
) -> Result<(), SpikeError> {
    validate_ssh_credentials(username, password.as_bytes())?;
    session.userauth_password(username, password)?;
    Ok(())
}

impl From<ssh2::Error> for SpikeError {
    fn from(error: ssh2::Error) -> Self {
        Self::Ssh(error)
    }
}

impl From<std::io::Error> for SpikeError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustDecision<'a> {
    Unknown,
    Reject,
    TrustOnce,
    Known(&'a str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustOutcome {
    RequiresApproval,
    Rejected,
    Mismatch,
    Trusted,
}

// shortcut: fingerprint-only trust; bind host, port, and algorithm in the app trust store.
pub fn evaluate_trust(actual: &str, decision: TrustDecision<'_>) -> TrustOutcome {
    match decision {
        TrustDecision::Unknown => TrustOutcome::RequiresApproval,
        TrustDecision::Reject => TrustOutcome::Rejected,
        TrustDecision::TrustOnce => TrustOutcome::Trusted,
        TrustDecision::Known(expected) if expected == actual => TrustOutcome::Trusted,
        TrustDecision::Known(_) => TrustOutcome::Mismatch,
    }
}

pub fn host_fingerprint(session: &Session) -> Option<String> {
    session
        .host_key_hash(HashType::Sha256)
        .map(|digest| format!("SHA256:{}", STANDARD_NO_PAD.encode(digest)))
}

pub enum ConnectionOutcome {
    NeedApproval {
        fingerprint: String,
    },
    Rejected {
        fingerprint: String,
    },
    Mismatch {
        fingerprint: String,
    },
    Authenticated {
        fingerprint: String,
        session: Session,
    },
    AuthFailed {
        fingerprint: String,
        error_code: Option<ssh2::ErrorCode>,
    },
}

pub fn connect_with_policy<F>(
    address: SocketAddr,
    decision: TrustDecision<'_>,
    authenticate: F,
) -> Result<ConnectionOutcome, SpikeError>
where
    F: FnOnce(&Session) -> Result<(), ssh2::Error>,
{
    if !address.ip().is_loopback() {
        return Err(SpikeError::NonLoopback);
    }

    let stream = TcpStream::connect_timeout(&address, Duration::from_secs(5))?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;

    let mut session = Session::new()?;
    session.set_timeout(5_000);
    session.set_tcp_stream(stream);
    session.handshake()?;

    let fingerprint = host_fingerprint(&session).ok_or(SpikeError::MissingHostKey)?;
    match evaluate_trust(&fingerprint, decision) {
        TrustOutcome::RequiresApproval => {
            return Ok(ConnectionOutcome::NeedApproval { fingerprint });
        }
        TrustOutcome::Rejected => return Ok(ConnectionOutcome::Rejected { fingerprint }),
        TrustOutcome::Mismatch => return Ok(ConnectionOutcome::Mismatch { fingerprint }),
        TrustOutcome::Trusted => {}
    }

    let auth_result = authenticate(&session);
    if session.authenticated() {
        Ok(ConnectionOutcome::Authenticated {
            fingerprint,
            session,
        })
    } else if let Err(error) = auth_result {
        if error.code() != ssh2::ErrorCode::Session(LIBSSH2_ERROR_AUTHENTICATION_FAILED) {
            return Err(SpikeError::Ssh(error));
        }
        Ok(ConnectionOutcome::AuthFailed {
            fingerprint,
            error_code: Some(error.code()),
        })
    } else {
        Ok(ConnectionOutcome::AuthFailed {
            fingerprint,
            error_code: None,
        })
    }
}
