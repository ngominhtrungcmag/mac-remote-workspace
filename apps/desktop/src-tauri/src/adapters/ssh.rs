use crate::adapters::keychain::SecretStore;
use crate::adapters::EventSink;
use crate::domain::{
    sanitize_terminal_output, validate_ssh_credentials, validate_tunnel_start_request, AppError,
    AppErrorCode, AuthMethod, ConnectSessionResponse, Id, NotificationEvent, NotificationSeverity,
    SessionStatus, SessionStatusChangedEvent, SshOutputEvent, TrustChallengeEvent,
    TrustDecisionChoice, TrustDecisionRequest, TunnelStartRequest, TunnelStatus, TunnelStopRequest,
    TunnelSummary,
};
use crate::repository::{ResolvedProfileDetails, SqliteRepository};
use crate::security::now_epoch_secs;
use base64::{
    engine::general_purpose::STANDARD, engine::general_purpose::STANDARD_NO_PAD, Engine as _,
};
use ssh2::{Channel, HashType, HostKeyType, Session};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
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
const MAX_TUNNELS_PER_SESSION: usize = 4;
const MAX_TUNNEL_CONNECTIONS: usize = 8;
const TUNNEL_OPEN_TIMEOUT: Duration = Duration::from_secs(3);
const TUNNEL_IO_TIMEOUT: Duration = Duration::from_millis(100);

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
    pub details: ResolvedProfileDetails,
    pub status: SessionStatus,
    pub verified_fingerprint: Option<(String, String)>, // (algorithm, fingerprint)
    pub command_tx: mpsc::Sender<SessionCommand>,
    pub cancelled: Arc<AtomicBool>,
    pub worker: Option<JoinHandle<()>>,
    pub tunnels: HashMap<Id, ActiveTunnelHandle>,
}

struct ActiveTunnelHandle {
    cancelled: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl ActiveTunnelHandle {
    fn stop(mut self) {
        self.cancelled.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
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
        let session_details = details.clone();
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
                details: session_details,
                status: SessionStatus::Resolving,
                verified_fingerprint: None,
                command_tx: cmd_tx,
                cancelled,
                worker: Some(worker),
                tunnels: HashMap::new(),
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

    pub fn start_tunnel(
        &self,
        repo: &SqliteRepository,
        secret_store: &dyn SecretStore,
        request: TunnelStartRequest,
    ) -> Result<TunnelSummary, AppError> {
        validate_tunnel_start_request(&request)?;
        let remote_host = request.remote_host.trim().to_string();
        let (details, expected_fingerprint) = {
            let guard = self.sessions.lock().unwrap();
            let Some(handle) = guard.get(&request.session_id) else {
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
            if handle.tunnels.len() >= MAX_TUNNELS_PER_SESSION {
                return Err(AppError::new(
                    AppErrorCode::Conflict,
                    "Maximum local tunnel limit (4) reached for this SSH session",
                    false,
                ));
            }
            let Some(expected_fingerprint) = handle.verified_fingerprint.clone() else {
                return Err(AppError::new(
                    AppErrorCode::HostKeyUnknown,
                    "SSH session has no verified host key",
                    false,
                ));
            };
            (handle.details.clone(), expected_fingerprint)
        };

        // Bind before re-authenticating so an occupied port never triggers credential access.
        let listener =
            TcpListener::bind((Ipv4Addr::LOCALHOST, request.local_port)).map_err(|error| {
                match error.kind() {
                    std::io::ErrorKind::AddrInUse => AppError::new(
                        AppErrorCode::Conflict,
                        "The selected local tunnel port is already in use",
                        false,
                    ),
                    std::io::ErrorKind::PermissionDenied => AppError::new(
                        AppErrorCode::LocalPermissionDenied,
                        "The selected local tunnel port could not be bound",
                        false,
                    ),
                    _ => AppError::new(
                        AppErrorCode::UnexpectedInternal,
                        "Could not open the local tunnel listener",
                        false,
                    ),
                }
            })?;
        listener.set_nonblocking(true).map_err(|_| {
            AppError::new(
                AppErrorCode::UnexpectedInternal,
                "Could not configure the local tunnel listener",
                false,
            )
        })?;

        let session = open_tunnel_session(repo, secret_store, &details, &expected_fingerprint)?;
        session.set_timeout(TUNNEL_IO_TIMEOUT.as_millis() as u32);
        let tunnel_id = Uuid::new_v4().to_string();
        let local_addr = listener.local_addr().map_err(|_| {
            AppError::new(
                AppErrorCode::UnexpectedInternal,
                "Could not inspect the local tunnel listener",
                false,
            )
        })?;
        let summary = TunnelSummary {
            id: tunnel_id.clone(),
            session_id: request.session_id.clone(),
            local_address: local_addr.ip().to_string(),
            local_port: local_addr.port(),
            remote_host,
            remote_port: request.remote_port,
            status: TunnelStatus::Listening,
        };
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut guard = self.sessions.lock().unwrap();
        let Some(handle) = guard.get_mut(&request.session_id) else {
            return Err(AppError::new(
                AppErrorCode::SessionNotFound,
                "SSH session closed while starting the tunnel",
                false,
            ));
        };
        if handle.status != SessionStatus::Connected {
            return Err(AppError::new(
                AppErrorCode::SessionNotFound,
                "SSH session closed while starting the tunnel",
                false,
            ));
        }
        if handle.tunnels.len() >= MAX_TUNNELS_PER_SESSION {
            return Err(AppError::new(
                AppErrorCode::Conflict,
                "Maximum local tunnel limit (4) reached for this SSH session",
                false,
            ));
        }

        let worker_cancelled = Arc::clone(&cancelled);
        let worker_session = session.clone();
        let worker_remote_host = summary.remote_host.clone();
        let worker = thread::Builder::new()
            .name(format!("ssh-tunnel-{tunnel_id}"))
            .spawn(move || {
                run_tunnel_listener(
                    listener,
                    worker_session,
                    worker_remote_host,
                    request.remote_port,
                    worker_cancelled,
                );
            })
            .map_err(|_| {
                AppError::new(
                    AppErrorCode::UnexpectedInternal,
                    "Could not start the local tunnel worker",
                    false,
                )
            })?;
        handle.tunnels.insert(
            tunnel_id,
            ActiveTunnelHandle {
                cancelled,
                worker: Some(worker),
            },
        );
        Ok(summary)
    }

    pub fn stop_tunnel(&self, request: TunnelStopRequest) -> Result<(), AppError> {
        let tunnel = {
            let mut guard = self.sessions.lock().unwrap();
            let Some(handle) = guard.get_mut(&request.session_id) else {
                return Err(AppError::new(
                    AppErrorCode::SessionNotFound,
                    "SSH session not found",
                    false,
                ));
            };
            handle.tunnels.remove(&request.tunnel_id).ok_or_else(|| {
                AppError::new(AppErrorCode::NotFound, "Local tunnel not found", false)
            })?
        };
        tunnel.stop();
        Ok(())
    }

    /// Idempotent disconnect (D07, D08).
    pub fn disconnect(&self, repo: &SqliteRepository, session_id: &str) -> Result<(), AppError> {
        let mut handle_opt = {
            let mut guard = self.sessions.lock().unwrap();
            guard.remove(session_id)
        };
        if let Some(ref mut handle) = handle_opt {
            handle.cancelled.store(true, Ordering::Release);
            stop_tunnels(std::mem::take(&mut handle.tunnels).into_values());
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
            stop_tunnels(std::mem::take(&mut handle.tunnels).into_values());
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
        let tunnels = {
            let mut guard = self.sessions.lock().unwrap();
            guard.get_mut(session_id).map_or_else(Vec::new, |handle| {
                handle.status = status;
                if verified_fingerprint.is_some() {
                    handle.verified_fingerprint = verified_fingerprint;
                }
                if status == SessionStatus::Connected {
                    Vec::new()
                } else {
                    std::mem::take(&mut handle.tunnels).into_values().collect()
                }
            })
        };
        stop_tunnels(tunnels);
    }
}

fn stop_tunnels(tunnels: impl IntoIterator<Item = ActiveTunnelHandle>) {
    let mut tunnels: Vec<_> = tunnels.into_iter().collect();
    for tunnel in &tunnels {
        tunnel.cancelled.store(true, Ordering::Release);
    }
    for tunnel in &mut tunnels {
        if let Some(worker) = tunnel.worker.take() {
            let _ = worker.join();
        }
    }
}

fn open_tunnel_session(
    repo: &SqliteRepository,
    secret_store: &dyn SecretStore,
    details: &ResolvedProfileDetails,
    expected_fingerprint: &(String, String),
) -> Result<Session, AppError> {
    let socket_addr = resolve_endpoint(&details.address, details.port)?;
    let stream = TcpStream::connect_timeout(&socket_addr, CONNECT_TIMEOUT).map_err(|error| {
        let code = if error.kind() == std::io::ErrorKind::TimedOut {
            AppErrorCode::TcpTimeout
        } else {
            AppErrorCode::TcpRefused
        };
        AppError::new(
            code,
            format!(
                "Could not connect to {}:{} for the tunnel",
                details.address, details.port
            ),
            true,
        )
    })?;
    let _ = stream.set_read_timeout(Some(CONNECT_TIMEOUT));
    let _ = stream.set_write_timeout(Some(CONNECT_TIMEOUT));

    let mut session = Session::new().map_err(|_| {
        AppError::new(
            AppErrorCode::SshNegotiationFailed,
            "Could not initialize the SSH tunnel session",
            false,
        )
    })?;
    session.set_timeout(CONNECT_TIMEOUT.as_millis() as u32);
    session.set_tcp_stream(stream);
    if session.handshake().is_err() {
        return Err(AppError::new(
            AppErrorCode::SshNegotiationFailed,
            "SSH tunnel handshake failed",
            true,
        ));
    }

    // Re-authenticate only after the new transport matches the active session's verified key.
    let actual_fingerprint = extract_host_key(&session).ok_or_else(|| {
        AppError::new(
            AppErrorCode::SshNegotiationFailed,
            "SSH tunnel server did not provide a verifiable host key",
            false,
        )
    })?;
    if &actual_fingerprint != expected_fingerprint {
        let _ = repo.record_audit_event(
            "ssh.host_key_mismatch",
            "host",
            Some(&details.host_id),
            "denied",
            Some(AppErrorCode::HostKeyMismatch),
        );
        return Err(AppError::new(
            AppErrorCode::HostKeyMismatch,
            "SSH tunnel host key differs from the verified SSH session; forwarding was blocked",
            false,
        ));
    }

    if let Err(error) = authenticate_session(&session, details, secret_store) {
        let _ = repo.record_audit_event(
            "ssh.auth_failed",
            "connection_profile",
            Some(&details.profile_id),
            "failure",
            Some(error.code),
        );
        return Err(error);
    }
    Ok(session)
}

fn run_tunnel_listener(
    listener: TcpListener,
    session: Session,
    remote_host: String,
    remote_port: u16,
    cancelled: Arc<AtomicBool>,
) {
    let active_connections = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let io_gate = Arc::new(Mutex::new(()));
    let mut workers: Vec<JoinHandle<()>> = Vec::new();

    while !cancelled.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((local, _)) => {
                if active_connections.fetch_add(1, Ordering::AcqRel) >= MAX_TUNNEL_CONNECTIONS {
                    active_connections.fetch_sub(1, Ordering::AcqRel);
                    drop(local);
                    continue;
                }
                let mut index = 0;
                while index < workers.len() {
                    if workers[index].is_finished() {
                        let _ = workers.swap_remove(index).join();
                    } else {
                        index += 1;
                    }
                }

                let worker_session = session.clone();
                let worker_host = remote_host.clone();
                let worker_cancelled = Arc::clone(&cancelled);
                let worker_gate = Arc::clone(&io_gate);
                let worker_connections = Arc::clone(&active_connections);
                match thread::Builder::new()
                    .name("ssh-tunnel-connection".into())
                    .spawn(move || {
                        run_tunnel_connection(
                            local,
                            worker_session,
                            worker_host,
                            remote_port,
                            worker_gate,
                            worker_cancelled,
                        );
                        worker_connections.fetch_sub(1, Ordering::AcqRel);
                    }) {
                    Ok(worker) => workers.push(worker),
                    Err(_) => {
                        active_connections.fetch_sub(1, Ordering::AcqRel);
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(20));
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }

    for worker in workers {
        let _ = worker.join();
    }
}

fn run_tunnel_connection(
    local: TcpStream,
    session: Session,
    remote_host: String,
    remote_port: u16,
    io_gate: Arc<Mutex<()>>,
    cancelled: Arc<AtomicBool>,
) {
    let _ = local.set_read_timeout(Some(TUNNEL_IO_TIMEOUT));
    let _ = local.set_write_timeout(Some(Duration::from_secs(1)));
    let originator = local
        .peer_addr()
        .ok()
        .map(|address| (address.ip().to_string(), address.port()));
    let channel_result = {
        let _guard = io_gate.lock().unwrap();
        session.set_timeout(TUNNEL_OPEN_TIMEOUT.as_millis() as u32);
        let result = session.channel_direct_tcpip(
            &remote_host,
            remote_port,
            originator
                .as_ref()
                .map(|(host, port)| (host.as_str(), *port)),
        );
        session.set_timeout(TUNNEL_IO_TIMEOUT.as_millis() as u32);
        result
    };
    let Ok(mut channel) = channel_result else {
        return;
    };
    let Ok(local_reader) = local.try_clone() else {
        let _ = channel.close();
        return;
    };
    let Ok(local_writer) = local.try_clone() else {
        let _ = channel.close();
        return;
    };

    let aborted = Arc::new(AtomicBool::new(false));
    let upload_channel = channel.clone();
    let upload_session = session.clone();
    let upload_gate = Arc::clone(&io_gate);
    let upload_cancelled = Arc::clone(&cancelled);
    let upload_aborted = Arc::clone(&aborted);
    let upload = match thread::Builder::new()
        .name("ssh-tunnel-upload".into())
        .spawn(move || {
            copy_local_to_ssh(
                local_reader,
                upload_channel,
                upload_session,
                upload_gate,
                upload_cancelled,
                upload_aborted,
            )
        }) {
        Ok(worker) => worker,
        Err(_) => {
            let _ = channel.close();
            return;
        }
    };

    let download_session = session.clone();
    let download_channel = channel.clone();
    let download_gate = Arc::clone(&io_gate);
    let download_cancelled = Arc::clone(&cancelled);
    let download_aborted = Arc::clone(&aborted);
    let download = match thread::Builder::new()
        .name("ssh-tunnel-download".into())
        .spawn(move || {
            copy_ssh_to_local(
                download_channel,
                local_writer,
                download_session,
                download_gate,
                download_cancelled,
                download_aborted,
            )
        }) {
        Ok(worker) => worker,
        Err(_) => {
            aborted.store(true, Ordering::Release);
            let _ = local.shutdown(Shutdown::Both);
            let _ = upload.join();
            let _ = channel.close();
            return;
        }
    };
    let _ = upload.join();
    let _ = download.join();
    let _guard = io_gate.lock().unwrap();
    session.set_timeout(TUNNEL_IO_TIMEOUT.as_millis() as u32);
    let _ = channel.close();
    let _ = channel.wait_close();
}

fn copy_local_to_ssh(
    mut local: TcpStream,
    mut channel: Channel,
    session: Session,
    io_gate: Arc<Mutex<()>>,
    cancelled: Arc<AtomicBool>,
    aborted: Arc<AtomicBool>,
) {
    let mut buffer = [0; 8192];
    while !cancelled.load(Ordering::Acquire) && !aborted.load(Ordering::Acquire) {
        match local.read(&mut buffer) {
            Ok(0) => {
                let _guard = io_gate.lock().unwrap();
                session.set_timeout(TUNNEL_IO_TIMEOUT.as_millis() as u32);
                let _ = channel.send_eof();
                return;
            }
            Ok(n) => {
                let mut offset = 0;
                while offset < n
                    && !cancelled.load(Ordering::Acquire)
                    && !aborted.load(Ordering::Acquire)
                {
                    let result = {
                        let _guard = io_gate.lock().unwrap();
                        session.set_timeout(TUNNEL_IO_TIMEOUT.as_millis() as u32);
                        channel.write(&buffer[offset..n])
                    };
                    match result {
                        Ok(0) => {
                            aborted.store(true, Ordering::Release);
                            return;
                        }
                        Ok(written) => offset += written,
                        Err(error)
                            if matches!(
                                error.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) =>
                        {
                            thread::sleep(Duration::from_millis(5))
                        }
                        Err(_) => {
                            aborted.store(true, Ordering::Release);
                            return;
                        }
                    }
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => {
                aborted.store(true, Ordering::Release);
                return;
            }
        }
    }
}

fn copy_ssh_to_local(
    mut channel: Channel,
    mut local: TcpStream,
    session: Session,
    io_gate: Arc<Mutex<()>>,
    cancelled: Arc<AtomicBool>,
    aborted: Arc<AtomicBool>,
) {
    let mut buffer = [0; 8192];
    while !cancelled.load(Ordering::Acquire) && !aborted.load(Ordering::Acquire) {
        let result = {
            let _guard = io_gate.lock().unwrap();
            session.set_timeout(TUNNEL_IO_TIMEOUT.as_millis() as u32);
            let read = channel.read(&mut buffer);
            (read, channel.eof())
        };
        match result {
            (Ok(0), true) => {
                let _ = local.shutdown(Shutdown::Write);
                return;
            }
            (Ok(0), false) => thread::sleep(Duration::from_millis(5)),
            (Ok(n), _) => {
                if local.write_all(&buffer[..n]).is_err() {
                    aborted.store(true, Ordering::Release);
                    return;
                }
            }
            (Err(error), _)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                thread::sleep(Duration::from_millis(5));
            }
            (Err(_), _) => {
                aborted.store(true, Ordering::Release);
                return;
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
