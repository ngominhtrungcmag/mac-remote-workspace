use std::{
    cell::Cell,
    env,
    io::{Read, Write},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use mrw_feasibility::{ConnectionOutcome, TrustDecision, connect_with_policy};
use ssh2::{OpenFlags, OpenType};
use uuid::Uuid;

#[derive(Debug, PartialEq, Eq)]
enum CancellationProbeEvent {
    Progress { written: usize, total: usize },
    Ready,
    NativeWriteStarted,
    NativeWriteReturned { failed: bool, cancelled: bool },
    Completed,
    Cancelled,
    Failed,
}

enum CancellationProbeControl {
    Cancel,
}

struct LoopbackProxy {
    address: SocketAddr,
    stalled: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
    proxy_thread: Option<JoinHandle<()>>,
}

impl LoopbackProxy {
    fn new(upstream: SocketAddr, delay: Duration) -> Self {
        assert!(
            upstream.ip().is_loopback(),
            "proxy upstream must use loopback"
        );
        let listener = TcpListener::bind("127.0.0.1:0").expect("proxy bind failed");
        let address = listener.local_addr().expect("proxy address unavailable");

        let stalled = Arc::new(AtomicBool::new(false));
        let stopping = Arc::new(AtomicBool::new(false));
        let proxy_stopping = Arc::clone(&stopping);
        let proxy_stalled = Arc::clone(&stalled);
        let proxy_thread = thread::spawn(move || {
            let Ok((client, _)) = listener.accept() else {
                return;
            };
            if proxy_stopping.load(Ordering::Acquire) {
                return;
            }
            let Ok(server) = TcpStream::connect_timeout(&upstream, Duration::from_secs(2)) else {
                return;
            };
            let _ = client.set_nodelay(true);
            let _ = server.set_nodelay(true);
            let Ok(client_reader) = client.try_clone() else {
                return;
            };
            let Ok(server_reader) = server.try_clone() else {
                return;
            };

            let forward_stalled = Arc::clone(&proxy_stalled);
            let forward_stopping = Arc::clone(&proxy_stopping);
            let forward = thread::spawn(move || {
                relay(
                    client_reader,
                    server,
                    delay,
                    Some(forward_stalled),
                    forward_stopping,
                )
            });
            let reverse_stopping = Arc::clone(&proxy_stopping);
            let reverse =
                thread::spawn(move || relay(server_reader, client, delay, None, reverse_stopping));
            let _ = forward.join();
            let _ = reverse.join();
        });

        Self {
            address,
            stalled,
            stopping,
            proxy_thread: Some(proxy_thread),
        }
    }

    fn stall_client_to_server(&self, stalled: bool) {
        self.stalled.store(stalled, Ordering::Release);
    }
}

impl Drop for LoopbackProxy {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Release);
        let _ = TcpStream::connect_timeout(&self.address, Duration::from_millis(100));
        if let Some(proxy_thread) = self.proxy_thread.take() {
            let _ = proxy_thread.join();
        }
    }
}

struct CancellationWorkerGuard {
    worker: Option<JoinHandle<()>>,
    cancelled: Arc<AtomicBool>,
    stalled: Arc<AtomicBool>,
    start_tx: std::sync::mpsc::Sender<()>,
    cleanup_tx: std::sync::mpsc::Sender<()>,
}

impl CancellationWorkerGuard {
    fn join(mut self) -> thread::Result<()> {
        self.worker
            .take()
            .expect("cancellation worker already joined")
            .join()
    }
}

impl Drop for CancellationWorkerGuard {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            self.cancelled.store(true, Ordering::Release);
            self.stalled.store(false, Ordering::Release);
            let _ = self.start_tx.send(());
            let _ = self.cleanup_tx.send(());
            let _ = worker.join();
        }
    }
}

fn relay(
    mut from: TcpStream,
    mut to: TcpStream,
    delay: Duration,
    stalled: Option<Arc<AtomicBool>>,
    stopping: Arc<AtomicBool>,
) {
    let _ = from.set_read_timeout(Some(Duration::from_millis(100)));
    let _ = to.set_write_timeout(Some(Duration::from_secs(1)));
    let mut buffer = [0; 16 * 1024];

    while !stopping.load(Ordering::Acquire) {
        match from.read(&mut buffer) {
            Ok(0) => {
                let _ = to.shutdown(Shutdown::Write);
                return;
            }
            Ok(length) => {
                while stalled
                    .as_ref()
                    .is_some_and(|stalled| stalled.load(Ordering::Acquire))
                    && !stopping.load(Ordering::Acquire)
                {
                    thread::sleep(Duration::from_millis(5));
                }
                if stopping.load(Ordering::Acquire) {
                    return;
                }
                if !delay.is_zero() {
                    thread::sleep(delay);
                }
                if stopping.load(Ordering::Acquire) || to.write_all(&buffer[..length]).is_err() {
                    return;
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => return,
        }
    }
}

struct Fixture {
    address: SocketAddr,
    user: String,
    allowed_key: PathBuf,
    rejected_key: PathBuf,
    root: PathBuf,
}

impl Fixture {
    fn from_environment() -> Self {
        let address: SocketAddr = env::var("MRW_FIXTURE_ADDR")
            .expect("run tests/integration/ssh-sftp/run-local.sh")
            .parse()
            .expect("fixture address must parse");
        assert!(address.ip().is_loopback(), "fixture must use loopback");
        Self {
            address,
            user: env::var("MRW_FIXTURE_USER").expect("fixture user missing"),
            allowed_key: env::var_os("MRW_FIXTURE_ALLOWED_KEY")
                .expect("fixture client key missing")
                .into(),
            rejected_key: env::var_os("MRW_FIXTURE_REJECTED_KEY")
                .expect("fixture rejected key missing")
                .into(),
            root: env::var_os("MRW_FIXTURE_ROOT")
                .expect("fixture root missing")
                .into(),
        }
    }

    fn connect(
        &self,
        phase: &'static str,
        decision: TrustDecision<'_>,
        key: &Path,
        attempts: &Cell<usize>,
    ) -> ConnectionOutcome {
        connect_with_policy(self.address, decision, |session| {
            attempts.set(attempts.get() + 1);
            session.userauth_pubkey_file(&self.user, None, key, None)
        })
        .unwrap_or_else(|error| panic!("loopback SSH connection failed during {phase}: {error:?}"))
    }
}

#[test]
fn unknown_rejected_and_mismatched_host_keys_never_reach_authentication() {
    let fixture = Fixture::from_environment();
    let attempts = Cell::new(0);

    let fingerprint = match fixture.connect(
        "unknown",
        TrustDecision::Unknown,
        &fixture.allowed_key,
        &attempts,
    ) {
        ConnectionOutcome::NeedApproval { fingerprint } => fingerprint,
        _ => panic!("unknown host did not require approval"),
    };
    assert!(
        fingerprint.starts_with("SHA256:"),
        "host fingerprint format invalid"
    );
    assert_eq!(attempts.get(), 0, "unknown host reached authentication");

    assert!(matches!(
        fixture.connect(
            "rejected",
            TrustDecision::Reject,
            &fixture.allowed_key,
            &attempts
        ),
        ConnectionOutcome::Rejected { .. }
    ));
    assert_eq!(attempts.get(), 0, "rejected host reached authentication");

    assert!(matches!(
        fixture.connect(
            "mismatch",
            TrustDecision::Known("SHA256:old-host-key"),
            &fixture.allowed_key,
            &attempts,
        ),
        ConnectionOutcome::Mismatch { .. }
    ));
    assert_eq!(attempts.get(), 0, "mismatched host reached authentication");

    let outcome = fixture.connect(
        "trusted",
        TrustDecision::Known(&fingerprint),
        &fixture.allowed_key,
        &attempts,
    );
    assert_eq!(
        attempts.get(),
        1,
        "trusted host did not reach authentication once"
    );
    let session = match outcome {
        ConnectionOutcome::Authenticated { session, .. } => session,
        ConnectionOutcome::AuthFailed { error_code, .. } => {
            panic!("fixture public key authentication failed: {error_code:?}")
        }
        _ => panic!("fixture public key authentication was blocked"),
    };

    let mut channel = session
        .channel_session()
        .expect("session channel unavailable");
    channel
        .request_pty("xterm-256color", None, Some((80, 24, 0, 0)))
        .expect("server rejected PTY request");
    channel
        .request_pty_size(132, 40, None, None)
        .expect("server rejected PTY resize request");
    channel.shell().expect("server rejected shell request");
    channel
        .write_all(b"stty size\nprintf 'MRW_PTY_RESULT\\n'\nexit\n")
        .expect("could not write fixture PTY input");
    let mut output = Vec::new();
    channel
        .read_to_end(&mut output)
        .expect("could not read fixture PTY output");
    let output = String::from_utf8_lossy(&output);
    let lines = output.lines().map(str::trim).collect::<Vec<_>>();
    assert!(
        lines.contains(&"40 132"),
        "PTY resize was not reflected by the server"
    );
    assert!(
        lines.contains(&"MRW_PTY_RESULT"),
        "PTY result line not returned"
    );
    channel.wait_close().expect("PTY close failed");
}

#[test]
fn rejected_public_key_is_reported_as_authentication_failure() {
    let fixture = Fixture::from_environment();
    let attempts = Cell::new(0);
    let fingerprint = match fixture.connect(
        "unknown",
        TrustDecision::Unknown,
        &fixture.allowed_key,
        &attempts,
    ) {
        ConnectionOutcome::NeedApproval { fingerprint } => fingerprint,
        _ => panic!("fixture host did not produce a trust challenge"),
    };
    assert_eq!(
        attempts.get(),
        0,
        "trust discovery attempted authentication"
    );

    assert!(matches!(
        fixture.connect(
            "rejected-key",
            TrustDecision::Known(&fingerprint),
            &fixture.rejected_key,
            &attempts,
        ),
        ConnectionOutcome::AuthFailed { .. }
    ));
    assert_eq!(attempts.get(), 1, "auth failure was not attempted");
}

#[test]
fn ssh2_keeps_ten_authenticated_pty_sessions_open() {
    let fixture = Fixture::from_environment();
    let attempts = Cell::new(0);
    let fingerprint = match fixture.connect(
        "unknown",
        TrustDecision::Unknown,
        &fixture.allowed_key,
        &attempts,
    ) {
        ConnectionOutcome::NeedApproval { fingerprint } => fingerprint,
        _ => panic!("fixture host did not require initial trust"),
    };

    let mut channels = Vec::with_capacity(10);
    for _ in 0..10 {
        let session = match fixture.connect(
            "concurrent PTY sessions",
            TrustDecision::Known(&fingerprint),
            &fixture.allowed_key,
            &attempts,
        ) {
            ConnectionOutcome::Authenticated { session, .. } => session,
            ConnectionOutcome::AuthFailed { error_code, .. } => {
                panic!("fixture public key authentication failed: {error_code:?}")
            }
            _ => panic!("trusted PTY session was blocked"),
        };
        let mut channel = session
            .channel_session()
            .expect("session channel unavailable");
        channel
            .request_pty("xterm-256color", None, Some((80, 24, 0, 0)))
            .expect("server rejected PTY request");
        channel.shell().expect("server rejected shell request");
        channels.push(channel);
    }

    assert_eq!(attempts.get(), 10, "not all SSH sessions authenticated");
    for (index, mut channel) in channels.into_iter().enumerate() {
        let marker = format!("MRW_SESSION_{index}");
        writeln!(channel, "printf '{marker}\\n'; exit").expect("PTY input failed");
        let mut output = Vec::new();
        channel
            .read_to_end(&mut output)
            .expect("PTY output read failed");
        assert!(
            String::from_utf8_lossy(&output)
                .lines()
                .any(|line| line.trim() == marker),
            "PTY session {index} did not return its marker"
        );
        channel.wait_close().expect("PTY close failed");
    }
}

#[test]
fn sftp_roundtrip_and_exclusive_create_preserve_existing_file() {
    let fixture = Fixture::from_environment();
    let attempts = Cell::new(0);
    let fingerprint = match fixture.connect(
        "unknown",
        TrustDecision::Unknown,
        &fixture.allowed_key,
        &attempts,
    ) {
        ConnectionOutcome::NeedApproval { fingerprint } => fingerprint,
        _ => panic!("fixture SFTP host did not require initial trust"),
    };
    assert_eq!(
        attempts.get(),
        0,
        "SFTP trust discovery attempted authentication"
    );
    let outcome = fixture.connect(
        "trusted SFTP",
        TrustDecision::Known(&fingerprint),
        &fixture.allowed_key,
        &attempts,
    );
    let session = match outcome {
        ConnectionOutcome::Authenticated { session, .. } => session,
        ConnectionOutcome::AuthFailed { error_code, .. } => {
            panic!("fixture SFTP authentication failed: {error_code:?}")
        }
        _ => panic!("fixture SFTP authentication was blocked"),
    };
    let sftp = session.sftp().expect("SFTP subsystem unavailable");
    let remote_dir = fixture.root.join(format!("sftp-{}", Uuid::new_v4()));
    sftp.mkdir(&remote_dir, 0o700).expect("SFTP mkdir failed");
    let target = remote_dir.join("conflict.txt");
    let mut file = sftp
        .open_mode(
            &target,
            OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUSIVE,
            0o600,
            OpenType::File,
        )
        .expect("SFTP exclusive create failed");
    file.write_all(b"original fixture bytes")
        .expect("SFTP write failed");
    drop(file);

    assert!(
        sftp.open_mode(
            &target,
            OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUSIVE,
            0o600,
            OpenType::File,
        )
        .is_err(),
        "SFTP exclusive create overwrote an existing path"
    );

    let mut file = sftp.open(&target).expect("SFTP read open failed");
    let mut contents = Vec::new();
    file.read_to_end(&mut contents).expect("SFTP read failed");
    assert_eq!(
        contents, b"original fixture bytes",
        "collision changed the existing file"
    );
    let entries = sftp
        .readdir(&remote_dir)
        .expect("SFTP directory listing failed");
    assert!(
        entries
            .iter()
            .any(|(path, _)| path.file_name().is_some_and(|name| name == "conflict.txt")),
        "SFTP listing did not return the fixture file"
    );
    assert_eq!(
        attempts.get(),
        1,
        "trusted SFTP host did not authenticate once"
    );
}

#[test]
fn sftp_streams_and_verifies_a_100_mib_file() {
    const FILE_SIZE: usize = 100 * 1024 * 1024;
    const CHUNK_SIZE: usize = 64 * 1024;

    let fixture = Fixture::from_environment();
    let attempts = Cell::new(0);
    let fingerprint = match fixture.connect(
        "unknown",
        TrustDecision::Unknown,
        &fixture.allowed_key,
        &attempts,
    ) {
        ConnectionOutcome::NeedApproval { fingerprint } => fingerprint,
        _ => panic!("fixture host did not require initial trust"),
    };
    let session = match fixture.connect(
        "large SFTP transfer",
        TrustDecision::Known(&fingerprint),
        &fixture.allowed_key,
        &attempts,
    ) {
        ConnectionOutcome::Authenticated { session, .. } => session,
        ConnectionOutcome::AuthFailed { error_code, .. } => {
            panic!("fixture public key authentication failed: {error_code:?}")
        }
        _ => panic!("trusted SFTP host was blocked"),
    };
    let sftp = session.sftp().expect("SFTP subsystem unavailable");
    let remote_dir = fixture.root.join(format!("large-sftp-{}", Uuid::new_v4()));
    sftp.mkdir(&remote_dir, 0o700).expect("SFTP mkdir failed");
    let target = remote_dir.join("payload.bin");
    let mut remote = sftp
        .open_mode(
            &target,
            OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUSIVE,
            0o600,
            OpenType::File,
        )
        .expect("SFTP exclusive create failed");
    let chunk = vec![0x5a; CHUNK_SIZE];
    let mut written = 0;
    while written < FILE_SIZE {
        let length = (FILE_SIZE - written).min(CHUNK_SIZE);
        remote
            .write_all(&chunk[..length])
            .expect("SFTP payload write failed");
        written += length;
    }
    drop(remote);

    assert_eq!(
        sftp.stat(&target).expect("SFTP stat failed").size,
        Some(FILE_SIZE as u64),
        "SFTP payload size did not match"
    );
    let mut remote = sftp.open(&target).expect("SFTP read open failed");
    let mut received = vec![0; CHUNK_SIZE];
    let mut read = 0;
    while read < FILE_SIZE {
        let length = (FILE_SIZE - read).min(CHUNK_SIZE);
        remote
            .read_exact(&mut received[..length])
            .expect("SFTP payload read failed");
        assert_eq!(
            &received[..length],
            &chunk[..length],
            "SFTP payload bytes differed at offset {read}"
        );
        read += length;
    }
    assert_eq!(read, FILE_SIZE, "SFTP payload was incomplete");
}

#[test]
fn sftp_stat_measures_controlled_100ms_round_trip() {
    use std::time::Instant;

    const ONE_WAY_DELAY: Duration = Duration::from_millis(50);

    let fixture = Fixture::from_environment();
    let attempts = Cell::new(0);
    let fingerprint = match fixture.connect(
        "unknown",
        TrustDecision::Unknown,
        &fixture.allowed_key,
        &attempts,
    ) {
        ConnectionOutcome::NeedApproval { fingerprint } => fingerprint,
        _ => panic!("unknown host did not require initial trust"),
    };
    let proxy = LoopbackProxy::new(fixture.address, ONE_WAY_DELAY);
    let outcome = connect_with_policy(
        proxy.address,
        TrustDecision::Known(&fingerprint),
        |session| session.userauth_pubkey_file(&fixture.user, None, &fixture.allowed_key, None),
    )
    .expect("delayed loopback SSH connection failed");
    let session = match outcome {
        ConnectionOutcome::Authenticated { session, .. } => session,
        ConnectionOutcome::AuthFailed { error_code, .. } => {
            panic!("delayed fixture authentication failed: {error_code:?}")
        }
        _ => panic!("trusted delayed fixture host was blocked"),
    };
    let sftp = session.sftp().expect("delayed SFTP subsystem unavailable");

    let started = Instant::now();
    sftp.stat(&fixture.root)
        .expect("SFTP stat over delayed proxy failed");
    let elapsed = started.elapsed();
    println!("sftp_stat_rtt_ms={}", elapsed.as_millis());
    assert!(
        (Duration::from_millis(90)..=Duration::from_millis(300)).contains(&elapsed),
        "50ms one-way delay should produce approximately 100ms SFTP RTT, got {elapsed:?}"
    );
}

#[test]
fn sftp_cancel_bounds_blocked_native_write_and_preserves_destination() {
    use std::{
        sync::mpsc::{self, TryRecvError},
        time::Instant,
    };

    const WRITE_BYTES: usize = 16 * 1024 * 1024;
    const NATIVE_IO_TIMEOUT_MS: u32 = 500;
    const NATIVE_RETURN_DEADLINE: Duration = Duration::from_millis(1200);
    const CANCEL_DEADLINE: Duration = Duration::from_secs(2);

    let fixture = Fixture::from_environment();
    let attempts = Cell::new(0);
    let fingerprint = match fixture.connect(
        "unknown",
        TrustDecision::Unknown,
        &fixture.allowed_key,
        &attempts,
    ) {
        ConnectionOutcome::NeedApproval { fingerprint } => fingerprint,
        _ => panic!("unknown host did not require initial trust"),
    };
    let setup_session = match fixture.connect(
        "cancel setup",
        TrustDecision::Known(&fingerprint),
        &fixture.allowed_key,
        &attempts,
    ) {
        ConnectionOutcome::Authenticated { session, .. } => session,
        _ => panic!("trusted fixture host was blocked"),
    };
    let sftp = setup_session.sftp().expect("SFTP subsystem unavailable");
    let remote_dir = fixture.root.join(format!("cancel-{}", Uuid::new_v4()));
    sftp.mkdir(&remote_dir, 0o700).expect("SFTP mkdir failed");

    let destination = remote_dir.join("destination.bin");
    let mut original = sftp
        .open_mode(
            &destination,
            OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUSIVE,
            0o600,
            OpenType::File,
        )
        .expect("could not create fixture destination");
    original
        .write_all(b"original destination bytes")
        .expect("could not seed fixture destination");
    drop(original);

    let temp_path = remote_dir.join(format!(".upload-{}.part", Uuid::new_v4()));
    let temp_path_for_worker = temp_path.clone();
    let proxy = LoopbackProxy::new(fixture.address, Duration::ZERO);
    let address = proxy.address;
    let user = fixture.user.clone();
    let key = fixture.allowed_key.clone();
    let fingerprint_for_worker = fingerprint.clone();
    let cancelled = Arc::new(AtomicBool::new(false));
    let worker_cancelled = Arc::clone(&cancelled);
    let (start_tx, start_rx) = mpsc::channel();
    let (cleanup_tx, cleanup_rx) = mpsc::channel();
    let (event_tx, event_rx) = mpsc::channel();

    let worker = thread::spawn(move || {
        let outcome = connect_with_policy(
            address,
            TrustDecision::Known(&fingerprint_for_worker),
            |session| session.userauth_pubkey_file(&user, None, &key, None),
        )
        .expect("cancellation worker could not connect through the proxy");
        let session = match outcome {
            ConnectionOutcome::Authenticated { session, .. } => session,
            _ => panic!("cancellation worker authentication failed"),
        };
        session.set_timeout(NATIVE_IO_TIMEOUT_MS);
        let sftp = session.sftp().expect("worker SFTP initialization failed");
        let mut temp = sftp
            .open_mode(
                &temp_path_for_worker,
                OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUSIVE,
                0o600,
                OpenType::File,
            )
            .expect("worker could not create its exclusive temp file");
        event_tx
            .send(CancellationProbeEvent::Ready)
            .expect("cancellation test stopped receiving events");
        start_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("test did not start the native write");
        event_tx
            .send(CancellationProbeEvent::NativeWriteStarted)
            .expect("cancellation test stopped receiving events");

        let write_failed = temp.write_all(&vec![0x7b; WRITE_BYTES]).is_err();
        let cancellation_requested = worker_cancelled.load(Ordering::Acquire);
        event_tx
            .send(CancellationProbeEvent::NativeWriteReturned {
                failed: write_failed,
                cancelled: cancellation_requested,
            })
            .expect("cancellation test stopped receiving events");
        cleanup_rx
            .recv_timeout(CANCEL_DEADLINE)
            .expect("test did not release the proxy for cleanup");
        drop(temp);

        let temp_removed = sftp.unlink(&temp_path_for_worker).is_ok();
        let terminal = if cancellation_requested && write_failed && temp_removed {
            CancellationProbeEvent::Cancelled
        } else if !cancellation_requested && !write_failed {
            CancellationProbeEvent::Completed
        } else {
            CancellationProbeEvent::Failed
        };
        let _ = event_tx.send(terminal);
    });
    let worker = CancellationWorkerGuard {
        worker: Some(worker),
        cancelled: Arc::clone(&cancelled),
        stalled: Arc::clone(&proxy.stalled),
        start_tx,
        cleanup_tx,
    };

    assert_eq!(
        event_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("worker did not open its temporary file"),
        CancellationProbeEvent::Ready
    );
    proxy.stall_client_to_server(true);
    worker
        .start_tx
        .send(())
        .expect("worker stopped before starting its native write");
    assert_eq!(
        event_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("worker did not enter its native write"),
        CancellationProbeEvent::NativeWriteStarted
    );
    thread::sleep(Duration::from_millis(100));
    assert!(
        matches!(event_rx.try_recv(), Err(TryRecvError::Empty)),
        "blocked native write reported a terminal state before cancellation"
    );
    assert!(
        !worker
            .worker
            .as_ref()
            .expect("worker already joined")
            .is_finished(),
        "worker finished while the proxy was holding SSH traffic"
    );

    let cancel_started = Instant::now();
    cancelled.store(true, Ordering::Release);
    let returned_before_release = event_rx.recv_timeout(NATIVE_RETURN_DEADLINE).ok();
    let native_return_elapsed = cancel_started.elapsed();
    proxy.stall_client_to_server(false);
    worker
        .cleanup_tx
        .send(())
        .expect("worker stopped before cleanup");

    let terminal = loop {
        let remaining = CANCEL_DEADLINE.saturating_sub(cancel_started.elapsed());
        let event = event_rx
            .recv_timeout(remaining)
            .expect("cancelled worker did not finish within 2 seconds");
        match event {
            CancellationProbeEvent::NativeWriteReturned { .. } => {}
            terminal @ (CancellationProbeEvent::Completed
            | CancellationProbeEvent::Cancelled
            | CancellationProbeEvent::Failed) => break terminal,
            event => panic!("unexpected cancellation event after native write: {event:?}"),
        }
    };
    println!(
        "blocked_native_write_return_ms={}",
        native_return_elapsed.as_millis()
    );
    println!(
        "cancel_to_worker_exit_ms={}",
        cancel_started.elapsed().as_millis()
    );
    assert!(
        cancel_started.elapsed() <= CANCEL_DEADLINE,
        "worker cancellation exceeded its 2 second deadline"
    );
    while !worker
        .worker
        .as_ref()
        .expect("worker already joined")
        .is_finished()
        && cancel_started.elapsed() < CANCEL_DEADLINE
    {
        thread::yield_now();
    }
    assert!(
        worker
            .worker
            .as_ref()
            .expect("worker already joined")
            .is_finished(),
        "worker thread did not stop within the cancellation deadline"
    );
    worker.join().expect("cancellation worker panicked");

    assert_eq!(
        returned_before_release,
        Some(CancellationProbeEvent::NativeWriteReturned {
            failed: true,
            cancelled: true,
        }),
        "the in-flight native write must time out while its network path remains blocked"
    );
    assert!(
        native_return_elapsed <= NATIVE_RETURN_DEADLINE,
        "native write did not return within its configured timeout bound"
    );
    assert_ne!(terminal, CancellationProbeEvent::Completed);
    assert_eq!(terminal, CancellationProbeEvent::Cancelled);
    assert!(
        matches!(event_rx.try_recv(), Err(TryRecvError::Disconnected)),
        "cancelled job emitted another event, including success"
    );
    assert!(
        sftp.stat(&temp_path).is_err(),
        "cancelled worker left its owned temp file behind"
    );

    let mut original = sftp
        .open(&destination)
        .expect("original destination disappeared");
    let mut contents = Vec::new();
    original
        .read_to_end(&mut contents)
        .expect("could not verify original destination");
    assert_eq!(contents, b"original destination bytes");
    sftp.unlink(&destination)
        .expect("could not remove probe destination");
    sftp.rmdir(&remote_dir)
        .expect("could not remove probe directory");
}

#[test]
fn sftp_cancel_stops_worker_at_chunk_boundary_and_preserves_destination() {
    use std::sync::mpsc::{self, TryRecvError};

    const CHUNK_SIZE: usize = 64 * 1024;
    const TOTAL_BYTES: usize = 16 * 1024 * 1024;
    const CANCEL_DEADLINE: Duration = Duration::from_secs(2);

    let fixture = Fixture::from_environment();
    let attempts = Cell::new(0);
    let fingerprint = match fixture.connect(
        "unknown",
        TrustDecision::Unknown,
        &fixture.allowed_key,
        &attempts,
    ) {
        ConnectionOutcome::NeedApproval { fingerprint } => fingerprint,
        _ => panic!("unknown host did not require initial trust"),
    };
    let setup_session = match fixture.connect(
        "cancel setup",
        TrustDecision::Known(&fingerprint),
        &fixture.allowed_key,
        &attempts,
    ) {
        ConnectionOutcome::Authenticated { session, .. } => session,
        _ => panic!("trusted fixture host was blocked"),
    };
    let sftp = setup_session.sftp().expect("SFTP subsystem unavailable");
    let remote_dir = fixture
        .root
        .join(format!("chunk-cancel-{}", Uuid::new_v4()));
    sftp.mkdir(&remote_dir, 0o700).expect("SFTP mkdir failed");

    let destination = remote_dir.join("destination.bin");
    let mut original = sftp
        .open_mode(
            &destination,
            OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUSIVE,
            0o600,
            OpenType::File,
        )
        .expect("could not create fixture destination");
    original
        .write_all(b"original destination bytes")
        .expect("could not seed fixture destination");
    drop(original);

    let temp_path = remote_dir.join(format!(".upload-{}.part", Uuid::new_v4()));
    let temp_path_for_worker = temp_path.clone();
    let address = fixture.address;
    let user = fixture.user.clone();
    let key = fixture.allowed_key.clone();
    let fingerprint_for_worker = fingerprint.clone();
    let (control_tx, control_rx) = mpsc::channel();
    let (event_tx, event_rx) = mpsc::channel();

    let worker = thread::spawn(move || {
        let outcome = connect_with_policy(
            address,
            TrustDecision::Known(&fingerprint_for_worker),
            |session| session.userauth_pubkey_file(&user, None, &key, None),
        )
        .expect("chunk cancellation worker could not connect to fixture");
        let session = match outcome {
            ConnectionOutcome::Authenticated { session, .. } => session,
            _ => panic!("chunk cancellation worker authentication failed"),
        };
        let sftp = session.sftp().expect("worker SFTP initialization failed");
        let mut temp = sftp
            .open_mode(
                &temp_path_for_worker,
                OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUSIVE,
                0o600,
                OpenType::File,
            )
            .expect("worker could not create its exclusive temp file");
        temp.write_all(&vec![0x7b; CHUNK_SIZE])
            .expect("worker could not write its first chunk");
        event_tx
            .send(CancellationProbeEvent::Progress {
                written: CHUNK_SIZE,
                total: TOTAL_BYTES,
            })
            .expect("cancellation test stopped receiving progress");

        let cancelled = matches!(
            control_rx.recv_timeout(Duration::from_secs(5)),
            Ok(CancellationProbeControl::Cancel)
        );
        drop(temp);
        let temp_removed = sftp.unlink(&temp_path_for_worker).is_ok();
        let terminal = if cancelled && temp_removed {
            CancellationProbeEvent::Cancelled
        } else {
            CancellationProbeEvent::Failed
        };
        let _ = event_tx.send(terminal);
    });

    assert_eq!(
        event_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("transfer did not enter its running state"),
        CancellationProbeEvent::Progress {
            written: CHUNK_SIZE,
            total: TOTAL_BYTES,
        }
    );
    assert!(!worker.is_finished(), "worker finished before cancellation");
    assert!(
        matches!(event_rx.try_recv(), Err(TryRecvError::Empty)),
        "worker reported a terminal state before cancellation"
    );
    assert_eq!(
        sftp.stat(&temp_path)
            .expect("worker temp file is not visible")
            .size,
        Some(CHUNK_SIZE as u64),
        "worker did not leave a partial temp file before cancellation"
    );

    let control_deadline = std::time::Instant::now();
    control_tx
        .send(CancellationProbeControl::Cancel)
        .expect("worker stopped before receiving cancellation");
    let terminal = event_rx
        .recv_timeout(CANCEL_DEADLINE)
        .expect("worker did not stop within the cancellation deadline");
    while !worker.is_finished() && control_deadline.elapsed() < CANCEL_DEADLINE {
        thread::yield_now();
    }
    assert!(
        worker.is_finished(),
        "worker thread did not stop within the cancellation deadline"
    );
    worker.join().expect("chunk cancellation worker panicked");
    assert_ne!(terminal, CancellationProbeEvent::Completed);
    assert_eq!(terminal, CancellationProbeEvent::Cancelled);
    assert!(
        matches!(event_rx.try_recv(), Err(TryRecvError::Disconnected)),
        "cancelled job emitted another event, including success"
    );
    assert!(
        sftp.stat(&temp_path).is_err(),
        "cancelled worker left its owned temp file behind"
    );

    let mut original = sftp
        .open(&destination)
        .expect("original destination disappeared");
    let mut contents = Vec::new();
    original
        .read_to_end(&mut contents)
        .expect("could not verify original destination");
    assert_eq!(contents, b"original destination bytes");
    sftp.unlink(&destination)
        .expect("could not remove probe destination");
    sftp.rmdir(&remote_dir)
        .expect("could not remove probe directory");
}

#[test]
fn encrypted_private_key_authenticates_with_passphrase_and_rejects_wrong_passphrase() {
    let fixture = Fixture::from_environment();
    let encrypted_key: PathBuf = env::var_os("MRW_FIXTURE_ENCRYPTED_KEY")
        .expect("fixture encrypted key missing")
        .into();
    let passphrase = env::var("MRW_FIXTURE_KEY_PASSPHRASE").expect("fixture passphrase missing");

    let attempts = Cell::new(0);
    let fingerprint = match fixture.connect(
        "unknown",
        TrustDecision::Unknown,
        &fixture.allowed_key,
        &attempts,
    ) {
        ConnectionOutcome::NeedApproval { fingerprint } => fingerprint,
        _ => panic!("unknown host did not require initial trust"),
    };

    let wrong_pass_result = connect_with_policy(
        fixture.address,
        TrustDecision::Known(&fingerprint),
        |session| {
            attempts.set(attempts.get() + 1);
            session.userauth_pubkey_file(
                &fixture.user,
                None,
                &encrypted_key,
                Some("wrong-passphrase"),
            )
        },
    );
    assert!(
        !matches!(
            wrong_pass_result,
            Ok(ConnectionOutcome::Authenticated { .. })
        ),
        "wrong passphrase must not authenticate"
    );

    let right_pass_outcome = connect_with_policy(
        fixture.address,
        TrustDecision::Known(&fingerprint),
        |session| {
            attempts.set(attempts.get() + 1);
            session.userauth_pubkey_file(&fixture.user, None, &encrypted_key, Some(&passphrase))
        },
    )
    .expect("encrypted key auth with valid passphrase failed");
    assert!(
        matches!(right_pass_outcome, ConnectionOutcome::Authenticated { .. }),
        "encrypted private key with correct passphrase did not authenticate"
    );
}

#[test]
fn ssh_agent_authenticates_using_disposable_fixture_agent() {
    let fixture = Fixture::from_environment();
    let agent_sock: PathBuf = env::var_os("MRW_FIXTURE_AGENT_SOCK")
        .expect("fixture agent sock missing")
        .into();

    let attempts = Cell::new(0);
    let fingerprint = match fixture.connect(
        "unknown",
        TrustDecision::Unknown,
        &fixture.allowed_key,
        &attempts,
    ) {
        ConnectionOutcome::NeedApproval { fingerprint } => fingerprint,
        _ => panic!("unknown host did not require initial trust"),
    };

    // Temporarily set SSH_AUTH_SOCK to the disposable fixture socket in this serial test suite.
    let previous_sock = env::var_os("SSH_AUTH_SOCK");
    // SAFETY: tests in this binary run serially (--test-threads=1 in run-local.sh).
    unsafe {
        env::set_var("SSH_AUTH_SOCK", &agent_sock);
    }
    let outcome = connect_with_policy(
        fixture.address,
        TrustDecision::Known(&fingerprint),
        |session| {
            let mut agent = session.agent()?;
            agent.connect()?;
            agent.list_identities()?;
            let identities = agent.identities()?;
            let identity = identities.first().expect("disposable ssh-agent has no key");
            agent.userauth(&fixture.user, identity)
        },
    );
    unsafe {
        if let Some(prev) = previous_sock {
            env::set_var("SSH_AUTH_SOCK", prev);
        } else {
            env::remove_var("SSH_AUTH_SOCK");
        }
    }

    let outcome = outcome.expect("disposable ssh-agent authentication failed");
    assert!(
        matches!(outcome, ConnectionOutcome::Authenticated { .. }),
        "disposable ssh-agent identity did not authenticate"
    );
}

#[test]
fn password_auth_boundary_blocks_oversized_username_before_ffi() {
    use mrw_feasibility::{MAX_SSH_USERNAME_BYTES, SpikeError, authenticate_with_password};

    let fixture = Fixture::from_environment();
    let attempts = Cell::new(0);
    let fingerprint = match fixture.connect(
        "unknown",
        TrustDecision::Unknown,
        &fixture.allowed_key,
        &attempts,
    ) {
        ConnectionOutcome::NeedApproval { fingerprint } => fingerprint,
        _ => panic!("unknown host did not require initial trust"),
    };

    let outcome = fixture.connect(
        "trusted-session-for-boundary-check",
        TrustDecision::Known(&fingerprint),
        &fixture.allowed_key,
        &attempts,
    );
    let session = match outcome {
        ConnectionOutcome::Authenticated { session, .. } => session,
        _ => panic!("expected authenticated session"),
    };

    let oversized_user = "a".repeat(MAX_SSH_USERNAME_BYTES + 64);
    let err = authenticate_with_password(&session, &oversized_user, "ephemeral-secret");
    assert!(
        matches!(err, Err(SpikeError::InvalidCredentials(_))),
        "oversized username was not blocked at the Rust boundary before libssh2 FFI"
    );
}

#[test]
fn sftp_unrecovered_disconnect_exits_within_deadline_and_reconciles_stale_temp() {
    use std::{sync::mpsc, time::Instant};

    const WRITE_BYTES: usize = 16 * 1024 * 1024;
    const NATIVE_IO_TIMEOUT_MS: u32 = 500;
    const OUTAGE_DEADLINE: Duration = Duration::from_secs(2);

    let fixture = Fixture::from_environment();
    let attempts = Cell::new(0);
    let fingerprint = match fixture.connect(
        "unknown",
        TrustDecision::Unknown,
        &fixture.allowed_key,
        &attempts,
    ) {
        ConnectionOutcome::NeedApproval { fingerprint } => fingerprint,
        _ => panic!("unknown host did not require initial trust"),
    };
    let setup_session = match fixture.connect(
        "outage setup",
        TrustDecision::Known(&fingerprint),
        &fixture.allowed_key,
        &attempts,
    ) {
        ConnectionOutcome::Authenticated { session, .. } => session,
        _ => panic!("trusted fixture host was blocked"),
    };
    let sftp = setup_session.sftp().expect("SFTP subsystem unavailable");
    let remote_dir = fixture.root.join(format!("outage-{}", Uuid::new_v4()));
    sftp.mkdir(&remote_dir, 0o700).expect("SFTP mkdir failed");

    let destination = remote_dir.join("destination.bin");
    let mut original = sftp
        .open_mode(
            &destination,
            OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUSIVE,
            0o600,
            OpenType::File,
        )
        .expect("could not create fixture destination");
    original
        .write_all(b"preserved across permanent outage")
        .expect("could not seed fixture destination");
    drop(original);

    let temp_path = remote_dir.join(format!(".upload-{}.part", Uuid::new_v4()));
    let temp_path_for_worker = temp_path.clone();
    let proxy = LoopbackProxy::new(fixture.address, Duration::ZERO);
    let address = proxy.address;
    let user = fixture.user.clone();
    let key = fixture.allowed_key.clone();
    let fingerprint_for_worker = fingerprint.clone();
    let (start_tx, start_rx) = mpsc::channel();
    let (event_tx, event_rx) = mpsc::channel();

    let worker = thread::spawn(move || {
        let outcome = connect_with_policy(
            address,
            TrustDecision::Known(&fingerprint_for_worker),
            |session| session.userauth_pubkey_file(&user, None, &key, None),
        )
        .expect("outage worker could not connect through proxy");
        let session = match outcome {
            ConnectionOutcome::Authenticated { session, .. } => session,
            _ => panic!("outage worker authentication failed"),
        };
        session.set_timeout(NATIVE_IO_TIMEOUT_MS);
        let sftp = session.sftp().expect("worker SFTP initialization failed");
        let mut temp = sftp
            .open_mode(
                &temp_path_for_worker,
                OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUSIVE,
                0o600,
                OpenType::File,
            )
            .expect("worker could not create its exclusive temp file");
        event_tx.send(CancellationProbeEvent::Ready).unwrap();
        start_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        event_tx
            .send(CancellationProbeEvent::NativeWriteStarted)
            .unwrap();

        let write_failed = temp.write_all(&vec![0x42; WRITE_BYTES]).is_err();
        drop(temp);
        // Remote remains unreachable, so unlink over the dead session also fails or times out boundedly.
        let _ = sftp.unlink(&temp_path_for_worker);
        let terminal = if write_failed {
            CancellationProbeEvent::Failed
        } else {
            CancellationProbeEvent::Completed
        };
        let _ = event_tx.send(terminal);
    });

    assert_eq!(
        event_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        CancellationProbeEvent::Ready
    );
    proxy.stall_client_to_server(true);
    start_tx.send(()).unwrap();
    assert_eq!(
        event_rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        CancellationProbeEvent::NativeWriteStarted
    );

    // Permanently sever the proxy without recovery.
    let outage_started = Instant::now();
    drop(proxy);

    let terminal = event_rx
        .recv_timeout(OUTAGE_DEADLINE)
        .expect("worker hung on permanent network outage");
    assert_eq!(terminal, CancellationProbeEvent::Failed);
    assert!(
        outage_started.elapsed() <= OUTAGE_DEADLINE,
        "worker exceeded permanent outage exit deadline"
    );
    worker.join().expect("outage worker panicked");

    // Verify destination bytes are untouched and reconcile leftover .part file on reconnect.
    let mut check_dest = sftp.open(&destination).expect("destination missing");
    let mut contents = Vec::new();
    check_dest.read_to_end(&mut contents).unwrap();
    assert_eq!(contents, b"preserved across permanent outage");

    if sftp.stat(&temp_path).is_ok() {
        sftp.unlink(&temp_path)
            .expect("reconnect reconciliation could not remove stale temp file");
    }
    assert!(sftp.stat(&temp_path).is_err());
    sftp.unlink(&destination).unwrap();
    sftp.rmdir(&remote_dir).unwrap();
}

mod publickey_malformed_packet_tests {
    use std::{
        ffi::{CStr, CString, c_void},
        os::unix::ffi::OsStrExt,
        os::{
            fd::AsRawFd,
            raw::{c_int, c_uint, c_ulong},
        },
        ptr,
        sync::{
            Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        time::{Duration, Instant},
    };

    use base64::{Engine as _, engine::general_purpose::STANDARD_NO_PAD};

    use super::Fixture;

    #[link(name = "ssh2")]
    unsafe extern "C" {
        fn libssh2_publickey_init(session: *mut libssh2_sys::LIBSSH2_SESSION) -> *mut c_void;
        fn libssh2_publickey_list_fetch(
            pkey: *mut c_void,
            num_keys: *mut c_ulong,
            pkey_list: *mut *mut c_void,
        ) -> c_int;
        fn libssh2_publickey_shutdown(pkey: *mut c_void) -> c_int;
    }

    static ALLOCATIONS: Mutex<Vec<(usize, usize, usize)>> = Mutex::new(Vec::new());
    static INVALID_FREES: AtomicUsize = AtomicUsize::new(0);
    static NEXT_ALLOCATION_ID: AtomicUsize = AtomicUsize::new(1);

    fn take_allocation(allocation: *mut c_void) -> Option<(usize, usize)> {
        let mut allocations = ALLOCATIONS.lock().unwrap();
        let index = allocations
            .iter()
            .position(|(pointer, _, _)| *pointer == allocation as usize)?;
        let (_, size, allocation_id) = allocations.swap_remove(index);
        Some((size, allocation_id))
    }

    fn remember(allocation: *mut c_void, size: usize, allocation_id: usize) {
        let mut allocations = ALLOCATIONS.lock().unwrap();
        // A raw OpenSSL free can leave a stale record; malloc reuses the address only after it is freed.
        allocations.retain(|(pointer, _, _)| *pointer != allocation as usize);
        allocations.push((allocation as usize, size, allocation_id));
    }

    extern "C" fn tracked_alloc(size: usize, _: *mut *mut c_void) -> *mut c_void {
        let size = size.max(1);
        let allocation = unsafe { libc::malloc(size).cast::<u8>() };
        if allocation.is_null() {
            return ptr::null_mut();
        }
        unsafe { ptr::write_bytes(allocation, 0xA5, size) };
        remember(
            allocation.cast(),
            size,
            NEXT_ALLOCATION_ID.fetch_add(1, Ordering::Relaxed),
        );
        allocation.cast()
    }

    extern "C" fn tracked_realloc(
        allocation: *mut c_void,
        size: usize,
        abstract_: *mut *mut c_void,
    ) -> *mut c_void {
        if allocation.is_null() {
            return tracked_alloc(size, abstract_);
        }
        if size == 0 {
            tracked_free(allocation, abstract_);
            return ptr::null_mut();
        }

        let Some((old_size, old_allocation_id)) = take_allocation(allocation) else {
            INVALID_FREES.fetch_add(1, Ordering::Relaxed);
            return ptr::null_mut();
        };
        let resized = unsafe { libc::realloc(allocation, size).cast::<u8>() };
        if resized.is_null() {
            remember(allocation, old_size, old_allocation_id);
            return ptr::null_mut();
        }
        if size > old_size {
            unsafe { ptr::write_bytes(resized.add(old_size), 0xA5, size - old_size) };
        }
        remember(
            resized.cast(),
            size,
            NEXT_ALLOCATION_ID.fetch_add(1, Ordering::Relaxed),
        );
        resized.cast()
    }

    extern "C" fn tracked_free(allocation: *mut c_void, _: *mut *mut c_void) {
        if allocation.is_null() {
            return;
        }
        if take_allocation(allocation).is_some() {
            unsafe { libc::free(allocation) };
        } else {
            INVALID_FREES.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn list_fetch_until_complete(
        session: *mut libssh2_sys::LIBSSH2_SESSION,
        pkey: *mut c_void,
    ) -> c_int {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut num_keys = 0;
        let mut key_list = ptr::null_mut();
        loop {
            let result =
                unsafe { libssh2_publickey_list_fetch(pkey, &mut num_keys, &mut key_list) };
            if result != libssh2_sys::LIBSSH2_ERROR_EAGAIN {
                return result;
            }
            assert!(Instant::now() < deadline, "publickey list fetch timed out");
            unsafe { libssh2_sys::libssh2_session_block_directions(session) };
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn set_publickey_mode(fixture: &Fixture, mode: &str) {
        std::fs::write(fixture.root.join("publickey-mode"), mode)
            .expect("could not set publickey fixture mode");
    }

    fn assert_publickey_mode_seen(fixture: &Fixture, expected: &str) {
        let modes = std::fs::read_to_string(fixture.root.join("publickey-mode.seen"))
            .expect("publickey fixture did not record its mode");
        assert_eq!(modes.lines().last(), Some(expected));
    }

    fn assert_no_publickey_allocations_remain(allocation_floor: usize) {
        let retained = ALLOCATIONS
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, _, allocation_id)| *allocation_id >= allocation_floor)
            .copied()
            .collect::<Vec<_>>();
        assert!(
            retained.is_empty(),
            "publickey-stage allocations remained after teardown: {retained:?}"
        );
    }

    fn session_last_error(session: *mut libssh2_sys::LIBSSH2_SESSION) -> String {
        let mut message = ptr::null_mut();
        unsafe {
            libssh2_sys::libssh2_session_last_error(session, &mut message, ptr::null_mut(), 0);
            if message.is_null() {
                String::from("no libssh2 error message")
            } else {
                CStr::from_ptr(message).to_string_lossy().into_owned()
            }
        }
    }

    #[test]
    fn malformed_publickey_packets_reject_and_release_stage_allocations() {
        let fixture = Fixture::from_environment();
        let expected_fingerprint = std::env::var("MRW_FIXTURE_HOST_FINGERPRINT")
            .expect("fixture host fingerprint missing");
        let address = fixture.address;
        assert!(address.ip().is_loopback(), "fixture must use loopback");
        assert!(ALLOCATIONS.lock().unwrap().is_empty(), "allocator reused");

        let stream = std::net::TcpStream::connect_timeout(&address, Duration::from_secs(5))
            .expect("could not connect to loopback SSH fixture");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("could not set fixture socket read timeout");
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .expect("could not set fixture socket write timeout");

        assert_eq!(unsafe { libssh2_sys::libssh2_init(0) }, 0);
        INVALID_FREES.store(0, Ordering::Relaxed);
        let session = unsafe {
            libssh2_sys::libssh2_session_init_ex(
                Some(tracked_alloc),
                Some(tracked_free),
                Some(tracked_realloc),
                ptr::null_mut(),
            )
        };
        assert!(!session.is_null(), "could not initialize libssh2 session");
        unsafe {
            libssh2_sys::libssh2_session_set_blocking(session, 1);
            libssh2_sys::libssh2_session_set_timeout(session, 5_000);
        }

        assert_eq!(
            unsafe { libssh2_sys::libssh2_session_handshake(session, stream.as_raw_fd()) },
            0,
            "SSH handshake with the loopback fixture failed"
        );
        let hostkey_hash = unsafe {
            libssh2_sys::libssh2_hostkey_hash(session, libssh2_sys::LIBSSH2_HOSTKEY_HASH_SHA256)
        };
        assert!(
            !hostkey_hash.is_null(),
            "fixture did not provide a host key hash"
        );
        let actual_fingerprint = format!(
            "SHA256:{}",
            STANDARD_NO_PAD.encode(unsafe { std::slice::from_raw_parts(hostkey_hash.cast(), 32) })
        );
        assert_eq!(
            actual_fingerprint, expected_fingerprint,
            "fixture host key mismatch"
        );

        let username = CString::new(fixture.user.as_str()).expect("fixture username contains NUL");
        let private_key = CString::new(fixture.allowed_key.as_os_str().as_bytes())
            .expect("fixture key path contains NUL");
        assert_eq!(
            unsafe {
                libssh2_sys::libssh2_userauth_publickey_fromfile_ex(
                    session,
                    username.as_ptr(),
                    c_uint::try_from(username.as_bytes().len()).expect("username is too long"),
                    ptr::null(),
                    private_key.as_ptr(),
                    ptr::null(),
                )
            },
            0,
            "fixture public-key authentication failed after host-key verification"
        );

        // shortcut: leak-check post-auth allocations because OpenSSL frees auth buffers directly; expand if auth-stage leak attribution is needed.
        let publickey_allocation_floor = NEXT_ALLOCATION_ID.load(Ordering::Relaxed);

        set_publickey_mode(&fixture, "v1");
        let pkey = unsafe { libssh2_publickey_init(session) };
        assert!(
            !pkey.is_null(),
            "fixture publickey subsystem did not initialize"
        );
        assert_publickey_mode_seen(&fixture, "v1");

        for (expected_error, malformed_case) in [
            (
                libssh2_sys::LIBSSH2_ERROR_OUT_OF_BOUNDARY,
                "oversized comment length",
            ),
            (
                libssh2_sys::LIBSSH2_ERROR_BUFFER_TOO_SMALL,
                "truncated comment bytes",
            ),
        ] {
            assert_eq!(
                list_fetch_until_complete(session, pkey),
                -1,
                "{malformed_case} was not rejected"
            );
            let actual_error = unsafe { libssh2_sys::libssh2_session_last_errno(session) };
            assert_eq!(
                actual_error,
                expected_error,
                "{malformed_case}: {}",
                session_last_error(session)
            );
            assert_eq!(
                INVALID_FREES.load(Ordering::Relaxed),
                0,
                "{malformed_case} reached cleanup with an invalid allocation"
            );
        }

        assert_eq!(
            unsafe { libssh2_publickey_shutdown(pkey) },
            0,
            "could not cleanly close the fixture publickey subsystem"
        );

        set_publickey_mode(&fixture, "v2");
        let pkey = unsafe { libssh2_publickey_init(session) };
        assert!(
            !pkey.is_null(),
            "fixture publickey v2 subsystem did not initialize"
        );
        assert_publickey_mode_seen(&fixture, "v2");
        for (expected_error, malformed_case) in [
            (
                libssh2_sys::LIBSSH2_ERROR_OUT_OF_BOUNDARY,
                "too many v2 attributes",
            ),
            (
                libssh2_sys::LIBSSH2_ERROR_BUFFER_TOO_SMALL,
                "truncated v2 attribute value",
            ),
            (
                libssh2_sys::LIBSSH2_ERROR_OUT_OF_BOUNDARY,
                "oversized publickey frame",
            ),
        ] {
            assert_eq!(
                list_fetch_until_complete(session, pkey),
                -1,
                "{malformed_case} was not rejected"
            );
            let actual_error = unsafe { libssh2_sys::libssh2_session_last_errno(session) };
            assert_eq!(
                actual_error,
                expected_error,
                "{malformed_case}: {}",
                session_last_error(session)
            );
            assert_eq!(
                INVALID_FREES.load(Ordering::Relaxed),
                0,
                "{malformed_case} reached cleanup with an invalid allocation"
            );
        }

        assert_eq!(
            unsafe { libssh2_publickey_shutdown(pkey) },
            0,
            "could not cleanly close the v2 fixture publickey subsystem"
        );
        assert_eq!(unsafe { libssh2_sys::libssh2_session_free(session) }, 0);
        assert_eq!(
            INVALID_FREES.load(Ordering::Relaxed),
            0,
            "libssh2 attempted an invalid free during session cleanup"
        );
        assert_no_publickey_allocations_remain(publickey_allocation_floor);
    }
}
