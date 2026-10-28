use crate::adapters::keychain::SecretStore;
use crate::adapters::EventSink;
use crate::domain::{
    sanitize_terminal_output, validate_ssh_credentials, AppError, AppErrorCode, AuthMethod,
    ConnectSessionResponse, Id, NotificationEvent, NotificationSeverity, SessionStatus,
    SessionStatusChangedEvent, SshOutputEvent, TrustChallengeEvent, TrustDecisionChoice,
    TrustDecisionRequest,
};
use crate::repository::{ResolvedProfileDetails, SqliteRepository};
use crate::security::now_epoch_secs;
use base64::{
    engine::general_purpose::STANDARD, engine::general_purpose::STANDARD_NO_PAD, Engine as _,
};
use ssh2::{HashType, HostKeyType, Session};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use uuid::Uuid;

pub const MAX_CONCURRENT_SSH_SESSIONS: usize = 10;
const TRUST_CHALLENGE_TTL_SECS: u64 = 120;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const RECONNECT_BACKOFF_CAP_MS: u64 = 8_000;

pub enum SessionCommand {
    Write(Vec<u8>),
    Resize { cols: u32, rows: u32 },
    Disconnect,
}

struct PendingTrustChallenge {
    endpoint: String,
    port: u16,
    key_algorithm: String,
    fingerprint_sha256: String,
    expires_at_epoch: u64,
    decision_tx: mpsc::Sender<TrustDecisionChoice>,
}

struct ActiveSessionHandle {
    pub session_id: Id,
    pub profile_id: Id,
    pub status: SessionStatus,
    pub verified_fingerprint: Option<(String, String)>, // (algorithm, fingerprint)
    pub command_tx: mpsc::Sender<SessionCommand>,
    pub cancelled: Arc<AtomicBool>,
    pub worker: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct BackoffState {
    consecutive_failures: u32,
    next_allowed_at: Option<Instant>,
}

pub struct SessionRegistry {
    sessions: Mutex<HashMap<Id, ActiveSessionHandle>>,
    challenges: Mutex<HashMap<Id, PendingTrustChallenge>>,
    backoff: Mutex<HashMap<Id, BackoffState>>,
}

impl Default for SessionRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionRegistry {
    pub fn new() -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            challenges: Mutex::new(HashMap::new()),
            backoff: Mutex::new(HashMap::new()),
        }
    }

    pub fn active_session_count(&self) -> usize {
        let guard = self.sessions.lock().unwrap();
        guard.values().filter(|s| s.status.is_live()).count()
    }

    pub fn get_session_profile_and_fingerprint(
        &self,
        session_id: &str,
    ) -> Result<(Id, Option<(String, String)>), AppError> {
        let guard = self.sessions.lock().unwrap();
        let Some(handle) = guard.get(session_id) else {
            return Err(AppError::new(
                AppErrorCode::SessionNotFound,
                "SSH session is not active",
                false,
            ));
        };
        if handle.status != SessionStatus::Connected {
            return Err(AppError::new(
                AppErrorCode::SessionNotFound,
                "SSH session is not in connected state",
                false,
            ));
        }
        Ok((
            handle.profile_id.clone(),
            handle.verified_fingerprint.clone(),
        ))
    }

    pub fn get_verified_fingerprint_for_profile(
        &self,
        profile_id: &str,
    ) -> Option<(String, String)> {
        let guard = self.sessions.lock().unwrap();
        guard
            .values()
            .find(|s| s.profile_id == profile_id && s.status == SessionStatus::Connected)
            .and_then(|s| s.verified_fingerprint.clone())
    }

    /// Enforces exponential reconnect storm prevention per profile (FR-027, TC-024).
    pub fn check_reconnect_backoff(&self, profile_id: &str) -> Result<(), AppError> {
        let guard = self.backoff.lock().unwrap();
        if let Some(state) = guard.get(profile_id) {
            if let Some(deadline) = state.next_allowed_at {
                if Instant::now() < deadline {
                    return Err(AppError::new(
                        AppErrorCode::Conflict,
                        "Reconnect throttled by exponential backoff; please wait a moment before retrying",
                        true,
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn record_connect_result(
        &self,
        profile_id: &str,
        succeeded: bool,
        retryable_failure: bool,
    ) {
        let mut guard = self.backoff.lock().unwrap();
        let entry = guard.entry(profile_id.to_string()).or_default();
        if succeeded {
            entry.consecutive_failures = 0;
            entry.next_allowed_at = None;
        } else if retryable_failure {
            entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
            let shift = entry.consecutive_failures.min(6);
            let delay_ms = (200u64 << shift).min(RECONNECT_BACKOFF_CAP_MS);
            entry.next_allowed_at = Some(Instant::now() + Duration::from_millis(delay_ms));
        } else {
            // Non-retryable failure (e.g. AUTH_FAILED or HOST_KEY_MISMATCH): do not auto-retry.
            entry.next_allowed_at = None;
        }
    }

    pub fn connect(
        self: &Arc<Self>,
        repo: SqliteRepository,
        secret_store: Arc<dyn SecretStore>,
        sink: Arc<dyn EventSink>,
        profile_id: &str,
    ) -> Result<ConnectSessionResponse, AppError> {
        self.check_reconnect_backoff(profile_id)?;

        {
            let mut guard = self.sessions.lock().unwrap();
            // Reap finished sessions first.
            guard.retain(|_, h| h.status.is_live());
            if guard.len() >= MAX_CONCURRENT_SSH_SESSIONS {
                return Err(AppError::new(
                    AppErrorCode::Conflict,
                    "Maximum concurrent SSH session limit (10) reached",
                    false,
                ));
            }
        }

        let details = repo.get_ssh_profile_details(profile_id)?;
        let session_id = Uuid::new_v4().to_string();
        let operation_id = Uuid::new_v4().to_string();

        repo.create_session_record(&session_id, profile_id, SessionStatus::Resolving)?;

        let (cmd_tx, cmd_rx) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));

        let registry_clone = Arc::clone(self);
        let session_id_clone = session_id.clone();
        let cancelled_clone = Arc::clone(&cancelled);
        let operation_id_clone = operation_id.clone();

        let worker = thread::spawn(move || {
            run_ssh_session_worker(
                registry_clone,
                repo,
                secret_store,
                sink,
                session_id_clone,
                operation_id_clone,
                details,
                cmd_rx,
                cancelled_clone,
            );
        });

        self.sessions.lock().unwrap().insert(
            session_id.clone(),
            ActiveSessionHandle {
                session_id: session_id.clone(),
                profile_id: profile_id.to_string(),
                status: SessionStatus::Resolving,
                verified_fingerprint: None,
                command_tx: cmd_tx,
                cancelled,
                worker: Some(worker),
            },
        );

        Ok(ConnectSessionResponse {
            session_id,
            operation_id,
            status: SessionStatus::Resolving,
        })
    }

    pub fn resolve_trust_decision(
        &self,
        repo: &SqliteRepository,
        request: TrustDecisionRequest,
    ) -> Result<(), AppError> {
        let now = now_epoch_secs();
        let challenge = {
            let mut guard = self.challenges.lock().unwrap();
            guard.retain(|_, c| c.expires_at_epoch > now);
            guard.remove(&request.request_id)
        };

        let Some(challenge) = challenge else {
            return Err(AppError::new(
                AppErrorCode::PermissionDenied,
                "Host trust challenge is missing, expired, or already resolved",
                false,
            ));
        };

        if request.decision == TrustDecisionChoice::TrustAndSave {
            repo.save_trusted_host_key(
                &challenge.endpoint,
                challenge.port,
                &challenge.key_algorithm,
                &challenge.fingerprint_sha256,
            )?;
        }

        let _ = challenge.decision_tx.send(request.decision);
        Ok(())
    }

    pub fn write(&self, session_id: &str, bytes: Vec<u8>) -> Result<usize, AppError> {
        if bytes.len() > 256 * 1024 {
            return Err(AppError::new(
                AppErrorCode::InvalidInput,
                "Terminal write chunk exceeds 256 KiB bound",
                false,
            ));
        }
        let len = bytes.len();
        let guard = self.sessions.lock().unwrap();
        let Some(handle) = guard.get(session_id) else {
            return Err(AppError::new(
                AppErrorCode::SessionNotFound,
                "SSH session not found",
                false,
            ));
        };
        if handle.status != SessionStatus::Connected {
            return Err(AppError::new(
                AppErrorCode::SessionNotFound,
                "SSH session is not connected",
                false,
            ));
        }
        handle
            .command_tx
            .send(SessionCommand::Write(bytes))
            .map_err(|_| {
                AppError::new(
                    AppErrorCode::SessionNotFound,
                    "SSH session worker has closed",
                    false,
                )
            })?;
        Ok(len)
    }

    pub fn resize(&self, session_id: &str, columns: u32, rows: u32) -> Result<(), AppError> {
        if !(10..=500).contains(&columns) || !(2..=250).contains(&rows) {
            return Err(AppError::new(
                AppErrorCode::InvalidInput,
                "Terminal dimensions must be between 10..500 columns and 2..250 rows",
                false,
            ));
        }
        let guard = self.sessions.lock().unwrap();
        let Some(handle) = guard.get(session_id) else {
            return Err(AppError::new(
                AppErrorCode::SessionNotFound,
                "SSH session not found",
                false,
            ));
        };
        if handle.status != SessionStatus::Connected {
            return Err(AppError::new(
                AppErrorCode::SessionNotFound,
                "SSH session is not connected",
                false,
            ));
        }
        handle
            .command_tx
            .send(SessionCommand::Resize {
                cols: columns,
                rows,
            })
            .map_err(|_| {
                AppError::new(
                    AppErrorCode::SessionNotFound,
                    "SSH session worker has closed",
                    false,
                )
            })
    }

    /// Idempotent disconnect (D07, D08).
    pub fn disconnect(&self, repo: &SqliteRepository, session_id: &str) -> Result<(), AppError> {
        let mut handle_opt = {
            let mut guard = self.sessions.lock().unwrap();
            guard.remove(session_id)
        };
        if let Some(ref mut handle) = handle_opt {
            handle.cancelled.store(true, Ordering::Release);
            let _ = handle.command_tx.send(SessionCommand::Disconnect);
            if let Some(worker) = handle.worker.take() {
                let _ = worker.join();
            }
            let _ = repo.update_session_status(session_id, SessionStatus::Closed, None);
        }
        Ok(())
    }

    pub fn shutdown_all(&self, repo: &SqliteRepository) {
        let handles: Vec<ActiveSessionHandle> = {
            let mut guard = self.sessions.lock().unwrap();
            guard.drain().map(|(_, v)| v).collect()
        };
        for mut handle in handles {
            handle.cancelled.store(true, Ordering::Release);
            let _ = handle.command_tx.send(SessionCommand::Disconnect);
            if let Some(worker) = handle.worker.take() {
                let _ = worker.join();
            }
            let _ = repo.update_session_status(&handle.session_id, SessionStatus::Closed, None);
        }
    }

    fn set_internal_status(
        &self,
        session_id: &str,
        status: SessionStatus,
        verified_fingerprint: Option<(String, String)>,
    ) {
        let mut guard = self.sessions.lock().unwrap();
        if let Some(handle) = guard.get_mut(session_id) {
            handle.status = status;
            if verified_fingerprint.is_some() {
                handle.verified_fingerprint = verified_fingerprint;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_ssh_session_worker(
    registry: Arc<SessionRegistry>,
    repo: SqliteRepository,
    secret_store: Arc<dyn SecretStore>,
    sink: Arc<dyn EventSink>,
    session_id: Id,
    operation_id: Id,
    details: ResolvedProfileDetails,
    cmd_rx: mpsc::Receiver<SessionCommand>,
    cancelled: Arc<AtomicBool>,
) {
    let transition = |status: SessionStatus, error: Option<AppError>| {
        let err_code = error.as_ref().map(|e| e.code);
        registry.set_internal_status(&session_id, status, None);
        let _ = repo.update_session_status(&session_id, status, err_code);
        sink.emit_session_status(SessionStatusChangedEvent {
            session_id: session_id.clone(),
            status,
            error: error.clone(),
        });
        if let Some(err) = error {
            sink.emit_notification(NotificationEvent {
                severity: NotificationSeverity::Error,
                code: err.code,
                operation_id: Some(operation_id.clone()),
            });
        }
    };

    transition(SessionStatus::Resolving, None);

    let socket_addr = match resolve_endpoint(&details.address, details.port) {
        Ok(addr) => addr,
        Err(err) => {
            registry.record_connect_result(&details.profile_id, false, err.retryable);
            transition(SessionStatus::Failed, Some(err));
            return;
        }
    };

    if cancelled.load(Ordering::Acquire) {
        transition(SessionStatus::Closed, None);
        return;
    }

    transition(SessionStatus::Connecting, None);
    let stream = match TcpStream::connect_timeout(&socket_addr, CONNECT_TIMEOUT) {
        Ok(s) => s,
        Err(e) => {
            let code = if e.kind() == std::io::ErrorKind::TimedOut {
                AppErrorCode::TcpTimeout
            } else {
                AppErrorCode::TcpRefused
            };
            let err = AppError::new(
                code,
                format!("Could not connect to {}:{}", details.address, details.port),
                true,
            )
            .with_operation(&operation_id);
            registry.record_connect_result(&details.profile_id, false, true);
            transition(SessionStatus::Failed, Some(err));
            return;
        }
    };

    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let mut session = match Session::new() {
        Ok(s) => s,
        Err(_) => {
            let err = AppError::new(
                AppErrorCode::SshNegotiationFailed,
                "Could not initialize SSH session",
                false,
            );
            transition(SessionStatus::Failed, Some(err));
            return;
        }
    };
    session.set_timeout(5_000);
    session.set_tcp_stream(stream);
    if session.handshake().is_err() {
        let err = AppError::new(
            AppErrorCode::SshNegotiationFailed,
            "SSH protocol handshake failed",
            true,
        )
        .with_operation(&operation_id);
        registry.record_connect_result(&details.profile_id, false, true);
        transition(SessionStatus::Failed, Some(err));
        return;
    }

    // STEP 1: Strict Host Key Verification BEFORE any credential retrieval or authentication (FR-006, SEC-T03)
    transition(SessionStatus::VerifyingHost, None);
    let Some((key_algorithm, fingerprint)) = extract_host_key(&session) else {
        let err = AppError::new(
            AppErrorCode::SshNegotiationFailed,
            "Remote server did not provide a verifiable host key",
            false,
        );
        transition(SessionStatus::Failed, Some(err));
        return;
    };

    let known = match repo.get_trusted_host_key(&details.address, details.port, &key_algorithm) {
        Ok(k) => k,
        Err(err) => {
            transition(SessionStatus::Failed, Some(err));
            return;
        }
    };

    match known {
        Some(expected_fp) if expected_fp != fingerprint => {
            // HARD STOP ON MISMATCH — never retrieve credentials or invoke authentication!
            let _ = repo.record_audit_event(
                "ssh.host_key_mismatch",
                "host",
                Some(&details.host_id),
                "denied",
                Some(AppErrorCode::HostKeyMismatch),
            );
            let err = AppError::new(
                AppErrorCode::HostKeyMismatch,
                format!(
                    "Host key mismatch for {}:{} ({}). Expected {}, received {}. Connection blocked.",
                    details.address, details.port, key_algorithm, expected_fp, fingerprint
                ),
                false,
            )
            .with_operation(&operation_id);
            registry.record_connect_result(&details.profile_id, false, false);
            transition(SessionStatus::Failed, Some(err));
            return;
        }
        None => {
            // Unknown host key: issue live nonce challenge and wait for explicit user decision (TC-004).
            let request_id = Uuid::new_v4().to_string();
            let expires_at_epoch = now_epoch_secs() + TRUST_CHALLENGE_TTL_SECS;
            let (decision_tx, decision_rx) = mpsc::channel();
            {
                let mut guard = registry.challenges.lock().unwrap();
                guard.insert(
                    request_id.clone(),
                    PendingTrustChallenge {
                        endpoint: details.address.clone(),
                        port: details.port,
                        key_algorithm: key_algorithm.clone(),
                        fingerprint_sha256: fingerprint.clone(),
                        expires_at_epoch,
                        decision_tx,
                    },
                );
            }
            sink.emit_trust_challenge(TrustChallengeEvent {
                request_id: request_id.clone(),
                session_id: session_id.clone(),
                profile_id: details.profile_id.clone(),
                endpoint: details.address.clone(),
                port: details.port,
                key_algorithm: key_algorithm.clone(),
                fingerprint_sha256: fingerprint.clone(),
                expires_at: format!("{expires_at_epoch}Z"),
            });

            let deadline = Instant::now() + Duration::from_secs(TRUST_CHALLENGE_TTL_SECS);
            let decision = loop {
                if cancelled.load(Ordering::Acquire) || Instant::now() >= deadline {
                    break TrustDecisionChoice::Reject;
                }
                match decision_rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(decision) => break decision,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break TrustDecisionChoice::Reject,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
            };
            registry.challenges.lock().unwrap().remove(&request_id);
            if cancelled.load(Ordering::Acquire) {
                transition(SessionStatus::Closed, None);
                return;
            }

            if decision == TrustDecisionChoice::Reject {
                let _ = repo.record_audit_event(
                    "ssh.trust_rejected",
                    "host",
                    Some(&details.host_id),
                    "denied",
                    Some(AppErrorCode::HostKeyUnknown),
                );
                let err = AppError::new(
                    AppErrorCode::HostKeyUnknown,
                    "Host key was not trusted by the user; authentication aborted",
                    false,
                )
                .with_operation(&operation_id);
                registry.record_connect_result(&details.profile_id, false, false);
                transition(SessionStatus::Failed, Some(err));
                return;
            }
        }
        Some(_) => {}
    }

    // STEP 2: Authenticate only after host identity is verified (FR-005, TC-006)
    transition(SessionStatus::Authenticating, None);
    if let Err(err) = authenticate_session(&session, &details, secret_store.as_ref()) {
        let _ = repo.record_audit_event(
            "ssh.auth_failed",
            "connection_profile",
            Some(&details.profile_id),
            "failure",
            Some(err.code),
        );
        registry.record_connect_result(&details.profile_id, false, false);
        transition(
            SessionStatus::Failed,
            Some(err.with_operation(&operation_id)),
        );
        return;
    }

    // STEP 3: Open interactive PTY shell channel (FR-007, TC-007)
    let mut channel = match session.channel_session() {
        Ok(c) => c,
        Err(_) => {
            let err = AppError::new(
                AppErrorCode::SshNegotiationFailed,
                "Could not open SSH session channel",
                true,
            );
            transition(SessionStatus::Failed, Some(err));
            return;
        }
    };
    if channel
        .request_pty("xterm-256color", None, Some((80, 24, 0, 0)))
        .is_err()
        || channel.shell().is_err()
    {
        let err = AppError::new(
            AppErrorCode::SshNegotiationFailed,
            "Remote server rejected PTY shell request",
            false,
        );
        transition(SessionStatus::Failed, Some(err));
        return;
    }

    registry.record_connect_result(&details.profile_id, true, false);
    registry.set_internal_status(
        &session_id,
        SessionStatus::Connected,
        Some((key_algorithm, fingerprint)),
    );
    let _ = repo.update_session_status(&session_id, SessionStatus::Connected, None);
    let _ = repo.record_audit_event(
        "ssh.connected",
        "connection_profile",
        Some(&details.profile_id),
        "success",
        None,
    );
    sink.emit_session_status(SessionStatusChangedEvent {
        session_id: session_id.clone(),
        status: SessionStatus::Connected,
        error: None,
    });

    // Set short blocking timeout on session so the worker loop interleaves reads and commands smoothly.
    session.set_timeout(50);
    let mut sequence: u64 = 0;
    let mut read_buf = [0u8; 8192];

    while !cancelled.load(Ordering::Acquire) {
        // Process pending commands from UI
        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd {
                SessionCommand::Write(bytes) => {
                    session.set_timeout(2_000);
                    if channel.write_all(&bytes).is_err() || channel.flush().is_err() {
                        let err = AppError::new(
                            AppErrorCode::TransferInterrupted,
                            "SSH channel write interrupted",
                            true,
                        );
                        transition(SessionStatus::Interrupted, Some(err));
                        return;
                    }
                    session.set_timeout(50);
                }
                SessionCommand::Resize { cols, rows } => {
                    session.set_timeout(1_000);
                    let _ = channel.request_pty_size(cols, rows, None, None);
                    session.set_timeout(50);
                }
                SessionCommand::Disconnect => {
                    transition(SessionStatus::Closing, None);
                    let _ = channel.close();
                    let _ = channel.wait_close();
                    transition(SessionStatus::Closed, None);
                    return;
                }
            }
        }

        match channel.read(&mut read_buf) {
            Ok(0) => {
                if channel.eof() {
                    let _ = channel.close();
                    let _ = channel.wait_close();
                    transition(SessionStatus::Closed, None);
                    return;
                }
            }
            Ok(n) => {
                sequence = sequence.saturating_add(1);
                let safe_bytes = sanitize_terminal_output(&read_buf[..n]);
                let base64_chunk = STANDARD.encode(&safe_bytes);
                sink.emit_ssh_output(SshOutputEvent {
                    session_id: session_id.clone(),
                    sequence,
                    base64_chunk,
                });
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                if cancelled.load(Ordering::Acquire) {
                    transition(SessionStatus::Closed, None);
                } else {
                    let err = AppError::new(
                        AppErrorCode::TransferInterrupted,
                        "SSH connection interrupted",
                        true,
                    );
                    transition(SessionStatus::Interrupted, Some(err));
                }
                return;
            }
        }
    }

    let _ = channel.close();
    let _ = channel.wait_close();
    transition(SessionStatus::Closed, None);
}

pub fn resolve_endpoint(address: &str, port: u16) -> Result<SocketAddr, AppError> {
    let target = format!("{}:{port}", address.trim());
    target
        .to_socket_addrs()
        .map_err(|_| {
            AppError::new(
                AppErrorCode::DnsResolutionFailed,
                format!("DNS resolution failed for {}", address.trim()),
                true,
            )
        })?
        .next()
        .ok_or_else(|| {
            AppError::new(
                AppErrorCode::DnsResolutionFailed,
                format!("No socket address resolved for {}", address.trim()),
                true,
            )
        })
}

pub fn extract_host_key(session: &Session) -> Option<(String, String)> {
    let (_, key_type) = session.host_key()?;
    let algorithm = match key_type {
        HostKeyType::Rsa => "ssh-rsa",
        HostKeyType::Dss => "ssh-dss",
        HostKeyType::Ecdsa256 => "ecdsa-sha2-nistp256",
        HostKeyType::Ecdsa384 => "ecdsa-sha2-nistp384",
        HostKeyType::Ecdsa521 => "ecdsa-sha2-nistp521",
        HostKeyType::Ed25519 => "ssh-ed25519",
        HostKeyType::Unknown => "unknown",
    };
    let digest = session.host_key_hash(HashType::Sha256)?;
    let fingerprint = format!("SHA256:{}", STANDARD_NO_PAD.encode(digest));
    Some((algorithm.to_string(), fingerprint))
}

pub fn authenticate_session(
    session: &Session,
    details: &ResolvedProfileDetails,
    secret_store: &dyn SecretStore,
) -> Result<(), AppError> {
    match details.auth_method {
        AuthMethod::External => {
            return Err(AppError::new(
                AppErrorCode::InvalidInput,
                "External authentication cannot be used for SSH",
                false,
            ))
        }
        AuthMethod::Password => {
            let Some(ref keychain_id) = details.keychain_item_id else {
                return Err(AppError::new(
                    AppErrorCode::CredentialUnavailable,
                    "Password profile has no bound credential reference",
                    false,
                ));
            };
            let secret = secret_store.get_secret(keychain_id)?;
            validate_ssh_credentials(&details.username, secret.as_slice())?;
            let password_str = secret.as_str()?;
            session
                .userauth_password(&details.username, password_str)
                .map_err(|_| {
                    AppError::new(
                        AppErrorCode::AuthFailed,
                        "SSH password authentication rejected by remote server",
                        false,
                    )
                })?;
        }
        AuthMethod::PrivateKey => {
            let Some(ref key_path_str) = details.private_key_path else {
                return Err(AppError::new(
                    AppErrorCode::InvalidInput,
                    "Private key path is missing on connection profile",
                    false,
                ));
            };
            let key_path = Path::new(key_path_str);
            if !key_path.exists() {
                return Err(AppError::new(
                    AppErrorCode::LocalPermissionDenied,
                    "Configured SSH private key file does not exist",
                    false,
                ));
            }
            let passphrase_secret = if let Some(ref keychain_id) = details.keychain_item_id {
                Some(secret_store.get_secret(keychain_id)?)
            } else {
                None
            };
            let passphrase_str = match passphrase_secret.as_ref() {
                Some(sec) => {
                    validate_ssh_credentials(&details.username, sec.as_slice())?;
                    Some(sec.as_str()?)
                }
                None => None,
            };
            session
                .userauth_pubkey_file(&details.username, None, key_path, passphrase_str)
                .map_err(|_| {
                    AppError::new(
                        AppErrorCode::AuthFailed,
                        "SSH private-key authentication rejected (verify key or passphrase)",
                        false,
                    )
                })?;
        }
        AuthMethod::SshAgent => {
            let mut agent = session.agent().map_err(|_| {
                AppError::new(
                    AppErrorCode::AuthFailed,
                    "Could not initialize SSH agent client",
                    false,
                )
            })?;
            agent.connect().map_err(|_| {
                AppError::new(
                    AppErrorCode::AuthFailed,
                    "Could not connect to local SSH agent (SSH_AUTH_SOCK)",
                    false,
                )
            })?;
            agent.list_identities().map_err(|_| {
                AppError::new(
                    AppErrorCode::AuthFailed,
                    "Could not list identities from SSH agent",
                    false,
                )
            })?;
            let identities = agent.identities().map_err(|_| {
                AppError::new(
                    AppErrorCode::AuthFailed,
                    "Could not read identities from SSH agent",
                    false,
                )
            })?;
            if identities.is_empty() {
                return Err(AppError::new(
                    AppErrorCode::AuthFailed,
                    "Local SSH agent has no loaded identities",
                    false,
                ));
            }
            let mut authenticated = false;
            for identity in identities {
                if agent.userauth(&details.username, &identity).is_ok() && session.authenticated() {
                    authenticated = true;
                    break;
                }
            }
            if !authenticated {
                return Err(AppError::new(
                    AppErrorCode::AuthFailed,
                    "SSH agent authentication rejected for all available agent identities",
                    false,
                ));
            }
        }
    }

    if !session.authenticated() {
        return Err(AppError::new(
            AppErrorCode::AuthFailed,
            "SSH authentication did not succeed",
            false,
        ));
    }
    Ok(())
}
