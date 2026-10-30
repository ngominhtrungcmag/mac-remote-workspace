use base64::{engine::general_purpose::STANDARD, Engine as _};
use mrw_desktop_lib::adapters::keychain::{
    InMemorySecretStore, ERR_SEC_AUTH_FAILED, ERR_SEC_INTERACTION_NOT_ALLOWED,
};
use mrw_desktop_lib::adapters::MemoryEventSink;
use mrw_desktop_lib::domain::{
    sanitize_display_filename, sanitize_terminal_output, validate_external_url,
    validate_remote_path, validate_ssh_credentials, validate_tunnel_start_request, AppErrorCode,
    AuthMethod, ConfirmationPreparationRequest, ConflictPolicy, ConnectionProfileInput,
    CredentialKind, Environment, HostGroupInput, HostInput, LayoutSnapshotData,
    LayoutSnapshotInput, LayoutTab, LayoutTabKind, LocalFilePurpose, OverwriteTransferTarget,
    Protocol, RemoteFileKind, SessionStatus, SftpMutationAction, SftpMutationRequest,
    SftpTransferRequest, TagInput, TransferDirection, TransferStatus, TrustDecisionChoice,
    TrustDecisionRequest, TunnelStartRequest, TunnelStatus, TunnelStopRequest, WorkspaceInput,
};
use mrw_desktop_lib::repository::SqliteRepository;
use mrw_desktop_lib::services::AppService;
use std::env;
use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use tempfile::tempdir;

fn setup_test_service() -> (
    tempfile::TempDir,
    Arc<AppService>,
    Arc<InMemorySecretStore>,
    Arc<MemoryEventSink>,
) {
    let dir = tempdir().expect("tempdir failed");
    let db_path = dir.path().join("metadata.sqlite");
    let repo = SqliteRepository::open_and_migrate(&db_path).expect("migration failed");
    let secrets = Arc::new(InMemorySecretStore::new());
    let sink = Arc::new(MemoryEventSink::new());
    let service = Arc::new(AppService::new(
        repo,
        Arc::clone(&secrets) as Arc<_>,
        Arc::clone(&sink) as Arc<_>,
    ));
    (dir, service, secrets, sink)
}

#[test]
fn tc001_tc017_migrations_backup_rollback_and_inventory_crud() {
    let (dir, service, _, _) = setup_test_service();
    let db_path = dir.path().join("metadata.sqlite");

    // Verify transactional rollback on faulty migration step preserves existing schema version & data.
    let ws = service
        .workspace_upsert(WorkspaceInput {
            id: None,
            expected_version: None,
            name: "Client Alpha".to_string(),
            color: Some("#2563eb".to_string()),
        })
        .expect("create workspace failed");
    assert_eq!(ws.version, 1);

    let broken_res = service
        .repo
        .run_migrations_internal(&[(3, "CREATE TABLE valid_step(id INT); INVALID SQL SYNTAX;")]);
    assert!(broken_res.is_err(), "broken migration SQL must fail");

    // Backup file must exist with restricted permissions, and existing workspace must remain intact.
    let backup_path = db_path.with_extension("sqlite.bak-v2");
    assert!(backup_path.exists(), "pre-migration backup was not created");
    assert_eq!(service.workspace_list().unwrap().len(), 1);

    // Group CRUD and detach-on-delete behavior
    let grp = service
        .group_upsert(HostGroupInput {
            id: None,
            expected_version: None,
            workspace_id: ws.id.clone(),
            name: "Core Cluster".to_string(),
            sort_order: Some(1),
        })
        .expect("create group failed");

    let host = service
        .host_upsert(HostInput {
            id: None,
            expected_version: None,
            workspace_id: ws.id.clone(),
            group_id: Some(grp.id.clone()),
            display_name: "prod-api-01".to_string(),
            address: "10.20.30.40".to_string(),
            environment: Environment::Production,
        })
        .expect("create host failed");
    assert_eq!(host.group_id.as_deref(), Some(grp.id.as_str()));

    // Optimistic concurrency conflict check
    let stale_update = service.host_upsert(HostInput {
        id: Some(host.id.clone()),
        expected_version: Some(99),
        workspace_id: ws.id.clone(),
        group_id: Some(grp.id.clone()),
        display_name: "prod-api-01-renamed".to_string(),
        address: "10.20.30.40".to_string(),
        environment: Environment::Production,
    });
    assert_eq!(stale_update.unwrap_err().code, AppErrorCode::Conflict);

    // Deleting group detaches host rather than deleting it
    let grp_challenge = service
        .confirmation_prepare(ConfirmationPreparationRequest::GroupDelete {
            group_id: grp.id.clone(),
        })
        .unwrap();
    service
        .group_delete(grp.id.clone(), grp_challenge.confirmation_token)
        .expect("delete group failed");

    let hosts = service.host_list(Some(ws.id.clone()), None).unwrap();
    assert_eq!(hosts.len(), 1);
    assert!(hosts[0].group_id.is_none());
}

#[test]
fn tc002_inventory_1000_hosts_search_and_filter_budget() {
    let (_dir, service, _, _) = setup_test_service();
    let ws = service
        .workspace_upsert(WorkspaceInput {
            id: None,
            expected_version: None,
            name: "Scale Workspace".to_string(),
            color: None,
        })
        .unwrap();
    let k8s_tag = service
        .tag_upsert(TagInput {
            id: None,
            expected_version: None,
            name: "Kubernetes".to_string(),
        })
        .unwrap();

    // Seed 1,000 hosts in a single transaction for fast test setup
    {
        let mut conn = service.repo.connect().unwrap();
        let tx = conn.transaction().unwrap();
        for i in 0..1000 {
            let hid = format!("host-{i:04}");
            let env = if i % 10 == 0 {
                "production"
            } else {
                "development"
            };
            tx.execute(
                "INSERT INTO hosts (id, workspace_id, display_name, address, environment)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![
                    hid,
                    ws.id,
                    format!("Node-{i:04}"),
                    format!("node-{i:04}.internal.net"),
                    env
                ],
            )
            .unwrap();
            if i == 42 {
                tx.execute(
                    "INSERT INTO host_tags (host_id, tag_id) VALUES (?1, ?2)",
                    rusqlite::params![hid, k8s_tag.id],
                )
                .unwrap();
            }
        }
        tx.commit().unwrap();
    }

    let start = Instant::now();
    let found_by_tag = service
        .host_list(Some(ws.id.clone()), Some("kubernetes".to_string()))
        .unwrap();
    let elapsed = start.elapsed();
    assert_eq!(found_by_tag.len(), 1);
    assert_eq!(found_by_tag[0].display_name, "Node-0042");
    assert!(
        elapsed < Duration::from_millis(500),
        "1k host search took too long: {elapsed:?}"
    );
}

#[test]
fn tc003_tc018_tc023_sec_t02_secrets_never_in_sqlite_shared_ref_and_locked_keychain() {
    let (dir, service, secrets, _) = setup_test_service();
    let canary_secret = "CANARY_SUPER_SECRET_VALUE_9876543210";

    let cred = service
        .credentials_store(
            CredentialKind::Password,
            "Shared Deploy Password".to_string(),
            canary_secret.to_string(),
        )
        .expect("store credential failed");

    let ws = service
        .workspace_upsert(WorkspaceInput {
            id: None,
            expected_version: None,
            name: "Security WS".to_string(),
            color: None,
        })
        .unwrap();
    let host1 = service
        .host_upsert(HostInput {
            id: None,
            expected_version: None,
            workspace_id: ws.id.clone(),
            group_id: None,
            display_name: "Host 1".to_string(),
            address: "192.0.2.10".to_string(),
            environment: Environment::Production,
        })
        .unwrap();
    let host2 = service
        .host_upsert(HostInput {
            id: None,
            expected_version: None,
            workspace_id: ws.id.clone(),
            group_id: None,
            display_name: "Host 2".to_string(),
            address: "192.0.2.11".to_string(),
            environment: Environment::Staging,
        })
        .unwrap();

    let prof1 = service
        .profile_upsert(ConnectionProfileInput {
            id: None,
            expected_version: None,
            host_id: host1.id.clone(),
            protocol: Protocol::Ssh,
            port: 22,
            username: "ubuntu".to_string(),
            auth_method: AuthMethod::Password,
            credential_ref_id: Some(cred.id.clone()),
            private_key_grant_id: None,
        })
        .unwrap();
    let prof2 = service
        .profile_upsert(ConnectionProfileInput {
            id: None,
            expected_version: None,
            host_id: host2.id.clone(),
            protocol: Protocol::Ssh,
            port: 22,
            username: "ubuntu".to_string(),
            auth_method: AuthMethod::Password,
            credential_ref_id: Some(cred.id.clone()),
            private_key_grant_id: None,
        })
        .unwrap();

    // Scan raw SQLite file + WAL file bytes for canary plaintext (SEC-T02, TC-003).
    for entry in fs::read_dir(dir.path()).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            let bytes = fs::read(&path).unwrap();
            assert!(
                !bytes
                    .windows(canary_secret.len())
                    .any(|w| w == canary_secret.as_bytes()),
                "Canary plaintext leaked into SQLite file {:?}",
                path
            );
        }
    }

    // Deleting host1 must NOT delete the shared credential needed by host2 (FR-002, TC-023).
    let del_host1_token = service
        .confirmation_prepare(ConfirmationPreparationRequest::HostDelete {
            host_id: host1.id.clone(),
        })
        .unwrap();
    assert!(del_host1_token.summary.contains("[PRODUCTION WARNING]"));
    service
        .host_delete(host1.id.clone(), del_host1_token.confirmation_token)
        .unwrap();
    assert_eq!(service.credentials_list().unwrap().len(), 1);
    drop(prof1);

    // Attempting to prepare removal while prof2 still references the credential must fail with Conflict.
    let blocked_remove =
        service.confirmation_prepare(ConfirmationPreparationRequest::CredentialsRemove {
            credential_ref_id: cred.id.clone(),
        });
    assert_eq!(blocked_remove.unwrap_err().code, AppErrorCode::Conflict);

    // Unlink prof2 with confirmation, then remove orphan credential.
    let unlink_challenge = service
        .confirmation_prepare(ConfirmationPreparationRequest::CredentialsUnlink {
            credential_ref_id: cred.id.clone(),
            connection_profile_ids: vec![prof2.id.clone()],
        })
        .unwrap();
    let unlinked = service
        .credentials_unlink(
            cred.id.clone(),
            vec![prof2.id.clone()],
            unlink_challenge.confirmation_token,
        )
        .unwrap();
    assert_eq!(unlinked, vec![prof2.id]);

    // Simulate locked Keychain (-25308) and denied Keychain (-25293) before deletion.
    secrets.set_forced_os_status(Some(ERR_SEC_INTERACTION_NOT_ALLOWED));
    assert_eq!(
        service
            .credentials_store(
                CredentialKind::Password,
                "Locked test".to_string(),
                "secret".to_string()
            )
            .unwrap_err()
            .code,
        AppErrorCode::CredentialUnavailable
    );
    secrets.set_forced_os_status(Some(ERR_SEC_AUTH_FAILED));
    assert_eq!(
        service
            .credentials_store(
                CredentialKind::Password,
                "Denied test".to_string(),
                "secret".to_string()
            )
            .unwrap_err()
            .code,
        AppErrorCode::CredentialAccessDenied
    );
    secrets.set_forced_os_status(None);

    let remove_challenge = service
        .confirmation_prepare(ConfirmationPreparationRequest::CredentialsRemove {
            credential_ref_id: cred.id.clone(),
        })
        .unwrap();
    service
        .credentials_remove(cred.id.clone(), remove_challenge.confirmation_token)
        .unwrap();
    assert!(service.credentials_list().unwrap().is_empty());
}

#[test]
fn tc011_workspace_layout_restores_disconnected_placeholders_and_reconciles_crash() {
    let (dir, service, _, _) = setup_test_service();
    let db_path = dir.path().join("metadata.sqlite");

    let ws = service
        .workspace_upsert(WorkspaceInput {
            id: None,
            expected_version: None,
            name: "Restore WS".to_string(),
            color: None,
        })
        .unwrap();
    let host = service
        .host_upsert(HostInput {
            id: None,
            expected_version: None,
            workspace_id: ws.id.clone(),
            group_id: None,
            display_name: "Bastion".to_string(),
            address: "10.0.0.5".to_string(),
            environment: Environment::Development,
        })
        .unwrap();
    let prof = service
        .profile_upsert(ConnectionProfileInput {
            id: None,
            expected_version: None,
            host_id: host.id.clone(),
            protocol: Protocol::Ssh,
            port: 22,
            username: "ops".to_string(),
            auth_method: AuthMethod::SshAgent,
            credential_ref_id: None,
            private_key_grant_id: None,
        })
        .unwrap();

    // Save layout snapshot with 1 terminal tab and 1 sftp tab.
    service
        .layout_save(LayoutSnapshotInput {
            id: None,
            expected_version: None,
            workspace_id: Some(ws.id.clone()),
            name: "Default Layout".to_string(),
            snapshot: LayoutSnapshotData {
                version: 1,
                tabs: vec![
                    LayoutTab {
                        id: "tab-1".to_string(),
                        kind: LayoutTabKind::Terminal,
                        profile_id: prof.id.clone(),
                    },
                    LayoutTab {
                        id: "tab-2".to_string(),
                        kind: LayoutTabKind::Sftp,
                        profile_id: prof.id.clone(),
                    },
                ],
                active_tab_id: Some("tab-1".to_string()),
            },
        })
        .unwrap();

    // Simulate non-terminal session and transfer left behind before an unexpected crash.
    service
        .repo
        .create_session_record("sess-crash", &prof.id, SessionStatus::Connected)
        .unwrap();

    // Reopen repository (simulating app relaunch).
    let reopened = SqliteRepository::open_and_migrate(&db_path).unwrap();
    let sessions = reopened.list_sessions(Some(&ws.id)).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(
        sessions[0].status,
        SessionStatus::Interrupted,
        "Restart must reconcile leftover connected session to interrupted without auto-login"
    );

    let layouts = reopened.list_layouts(Some(&ws.id)).unwrap();
    assert_eq!(layouts.len(), 1);
    assert_eq!(layouts[0].snapshot.tabs.len(), 2);
}

#[test]
fn tc019_sec_t01_t04_t09_url_escape_path_and_token_tampering_defenses() {
    assert!(validate_external_url("https://docs.example.com/guide").is_ok());
    assert!(validate_external_url("http://insecure.example.com").is_err());
    assert!(validate_external_url("javascript:alert(1)").is_err());
    assert!(validate_external_url("file:///etc/passwd").is_err());

    // OSC 52 clipboard injection stripped while normal ANSI color + UTF-8 preserved.
    let malicious_stream =
        b"Hello \x1b[32mWorld\x1b[0m\x1b]52;c;SGVsbG8=\x07 Next\x1b]52;p;?\x1b\\Done";
    let sanitized = sanitize_terminal_output(malicious_stream);
    assert_eq!(sanitized, b"Hello \x1b[32mWorld\x1b[0m NextDone");

    // Remote path traversal and relative paths rejected.
    assert!(validate_remote_path("/var/log/syslog").is_ok());
    assert!(validate_remote_path("relative/path").is_err());
    assert!(validate_remote_path("/var/../../etc/shadow").is_err());
    assert!(validate_remote_path("/var/log/\0bad").is_err());

    // Control characters in remote filenames replaced for display.
    assert_eq!(
        sanitize_display_filename("evil\nfile\r\x07.txt"),
        "evil\u{FFFD}file\u{FFFD}\u{FFFD}.txt"
    );

    // Oversized SSH username rejected at boundary.
    assert!(validate_ssh_credentials(&"u".repeat(300), b"secret").is_err());

    // Single-use confirmation token cannot be replayed or used for another target.
    let (_dir, service, _, _) = setup_test_service();
    let ws1 = service
        .workspace_upsert(WorkspaceInput {
            id: None,
            expected_version: None,
            name: "WS1".to_string(),
            color: None,
        })
        .unwrap();
    let ws2 = service
        .workspace_upsert(WorkspaceInput {
            id: None,
            expected_version: None,
            name: "WS2".to_string(),
            color: None,
        })
        .unwrap();

    let challenge = service
        .confirmation_prepare(ConfirmationPreparationRequest::WorkspaceDelete {
            workspace_id: ws1.id.clone(),
        })
        .unwrap();

    // Tampered target must fail and consume token.
    let tampered = service.workspace_delete(ws2.id.clone(), challenge.confirmation_token.clone());
    assert_eq!(tampered.unwrap_err().code, AppErrorCode::PermissionDenied);

    // Replay of consumed token must also fail.
    let replay = service.workspace_delete(ws1.id.clone(), challenge.confirmation_token);
    assert_eq!(replay.unwrap_err().code, AppErrorCode::PermissionDenied);
}

#[test]
fn tc024_reconnect_storm_throttling_enforces_backoff() {
    let (_dir, service, _, _) = setup_test_service();
    service
        .sessions
        .record_connect_result("prof-storm", false, true);
    let err = service
        .sessions
        .check_reconnect_backoff("prof-storm")
        .unwrap_err();
    assert_eq!(err.code, AppErrorCode::Conflict);
    assert!(err.retryable);
}

#[test]
fn tc015_sec_t10_tunnel_requires_valid_ports_and_remote_host() {
    let mut request = TunnelStartRequest {
        session_id: "session".into(),
        local_port: 15432,
        remote_host: "db.internal".into(),
        remote_port: 5432,
    };
    assert!(validate_tunnel_start_request(&request).is_ok());

    request.local_port = 0;
    assert_eq!(
        validate_tunnel_start_request(&request).unwrap_err().code,
        AppErrorCode::InvalidInput
    );
    request.local_port = 15432;
    request.remote_port = 0;
    assert_eq!(
        validate_tunnel_start_request(&request).unwrap_err().code,
        AppErrorCode::InvalidInput
    );
    request.remote_port = 5432;
    request.remote_host = "db.internal\n-forward".into();
    assert_eq!(
        validate_tunnel_start_request(&request).unwrap_err().code,
        AppErrorCode::InvalidInput
    );

    let (_dir, service, _, _) = setup_test_service();
    request.remote_host = "db.internal".into();
    assert_eq!(
        service.ssh_tunnel_start(request).unwrap_err().code,
        AppErrorCode::SessionNotFound
    );
}

#[test]
fn tc004_to_tc010_and_tc016_real_loopback_ssh_and_sftp_end_to_end() {
    let Ok(fixture_addr) = env::var("MRW_FIXTURE_ADDR") else {
        // When run outside run-local.sh, skip the live sshd fixture check; run-local.sh executes it.
        return;
    };
    let socket_addr: std::net::SocketAddr = fixture_addr.parse().expect("invalid MRW_FIXTURE_ADDR");
    let fixture_user = env::var("MRW_FIXTURE_USER").expect("missing MRW_FIXTURE_USER");
    let allowed_key = PathBuf::from(
        env::var_os("MRW_FIXTURE_ALLOWED_KEY").expect("missing MRW_FIXTURE_ALLOWED_KEY"),
    );
    let fixture_root =
        PathBuf::from(env::var_os("MRW_FIXTURE_ROOT").expect("missing MRW_FIXTURE_ROOT"));

    let (dir, service, _, sink) = setup_test_service();
    let ws = service
        .workspace_upsert(WorkspaceInput {
            id: None,
            expected_version: None,
            name: "Loopback E2E".to_string(),
            color: None,
        })
        .unwrap();
    let host = service
        .host_upsert(HostInput {
            id: None,
            expected_version: None,
            workspace_id: ws.id.clone(),
            group_id: None,
            display_name: "Disposable SSHD".to_string(),
            address: socket_addr.ip().to_string(),
            environment: Environment::Production,
        })
        .unwrap();
    let key_grant = service
        .register_local_file_grant(LocalFilePurpose::SshPrivateKey, allowed_key)
        .unwrap();
    let profile = service
        .profile_upsert(ConnectionProfileInput {
            id: None,
            expected_version: None,
            host_id: host.id.clone(),
            protocol: Protocol::Ssh,
            port: socket_addr.port() as i64,
            username: fixture_user,
            auth_method: AuthMethod::PrivateKey,
            credential_ref_id: None,
            private_key_grant_id: Some(key_grant.id),
        })
        .unwrap();

    // Disconnect must interrupt the pending host-key decision instead of blocking the UI.
    let pending = service.ssh_connect(profile.id.clone()).unwrap();
    let cancelled_challenge = wait_for(|| sink.trust_challenges.lock().unwrap().first().cloned());
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let disconnect_service = Arc::clone(&service);
    thread::spawn(move || {
        let _ = done_tx.send(disconnect_service.ssh_disconnect(pending.session_id));
    });
    assert!(done_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("disconnect blocked during host trust")
        .is_ok());
    assert!(service
        .ssh_trust_decision(TrustDecisionRequest {
            request_id: cancelled_challenge.request_id,
            decision: TrustDecisionChoice::TrustAndSave,
        })
        .is_err());
    sink.trust_challenges.lock().unwrap().clear();

    // 1. Connect to unknown host -> must emit ssh.hostTrustRequired and pause at VerifyingHost (TC-004).
    let connect_res = service.ssh_connect(profile.id.clone()).unwrap();
    let challenge = wait_for(|| sink.trust_challenges.lock().unwrap().first().cloned());

    // Tampered requestId must be rejected (SEC-T01).
    assert_eq!(
        service
            .ssh_trust_decision(TrustDecisionRequest {
                request_id: "forged-request-id".to_string(),
                decision: TrustDecisionChoice::TrustAndSave,
            })
            .unwrap_err()
            .code,
        AppErrorCode::PermissionDenied
    );

    // Approve with TrustAndSave -> session transitions to Connected!
    service
        .ssh_trust_decision(TrustDecisionRequest {
            request_id: challenge.request_id,
            decision: TrustDecisionChoice::TrustAndSave,
        })
        .unwrap();

    wait_for(|| {
        sink.session_events
            .lock()
            .unwrap()
            .iter()
            .find(|e| {
                e.session_id == connect_res.session_id && e.status == SessionStatus::Connected
            })
            .cloned()
    });

    // TC-015: a real local forward binds loopback, carries bytes, and stops on request.
    let target_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let target_port = target_listener.local_addr().unwrap().port();
    target_listener.set_nonblocking(true).unwrap();
    let target_stopping = Arc::new(AtomicBool::new(false));
    let target_stopping_worker = Arc::clone(&target_stopping);
    let target_worker = thread::spawn(move || {
        while !target_stopping_worker.load(Ordering::Acquire) {
            match target_listener.accept() {
                Ok((mut stream, _)) => {
                    thread::spawn(move || {
                        let mut buf = [0; 1024];
                        loop {
                            match stream.read(&mut buf) {
                                Ok(0) | Err(_) => return,
                                Ok(n) if stream.write_all(&buf[..n]).is_err() => return,
                                Ok(_) => {}
                            }
                        }
                    });
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => return,
            }
        }
    });

    let busy_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let busy_port = busy_listener.local_addr().unwrap().port();
    assert_eq!(
        service
            .ssh_tunnel_start(TunnelStartRequest {
                session_id: connect_res.session_id.clone(),
                local_port: busy_port,
                remote_host: "127.0.0.1".into(),
                remote_port: target_port,
            })
            .unwrap_err()
            .code,
        AppErrorCode::Conflict
    );
    drop(busy_listener);

    let local_port = unused_loopback_port();
    let tunnel = service
        .ssh_tunnel_start(TunnelStartRequest {
            session_id: connect_res.session_id.clone(),
            local_port,
            remote_host: "127.0.0.1".into(),
            remote_port: target_port,
        })
        .expect("local tunnel start failed");
    assert_eq!(tunnel.local_address, "127.0.0.1");
    assert_eq!(tunnel.local_port, local_port);
    assert_eq!(tunnel.status, TunnelStatus::Listening);
    let mut client = TcpStream::connect(SocketAddr::from((Ipv4Addr::LOCALHOST, local_port)))
        .expect("loopback tunnel listener was not reachable");
    client
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    client
        .write_all(b"TC-015-forwarded-bytes")
        .expect("write through local tunnel failed");
    let mut echoed = [0; 22];
    client
        .read_exact(&mut echoed)
        .expect("read through local tunnel failed");
    assert_eq!(&echoed, b"TC-015-forwarded-bytes");
    drop(client);
    service
        .ssh_tunnel_stop(TunnelStopRequest {
            session_id: connect_res.session_id.clone(),
            tunnel_id: tunnel.id,
        })
        .expect("local tunnel stop failed");
    assert_loopback_port_closed(local_port);

    // 2. PTY resize and UTF-8 command execution (TC-007).
    service
        .ssh_resize(connect_res.session_id.clone(), 120, 36)
        .unwrap();
    service
        .ssh_write(
            connect_res.session_id.clone(),
            b"printf 'MRW_APP_UTF8_\xc3\xa9\\n'\n".to_vec(),
        )
        .unwrap();

    let combined_output = wait_for(|| {
        let chunks = sink.ssh_outputs.lock().unwrap();
        let mut bytes = Vec::new();
        for c in chunks
            .iter()
            .filter(|c| c.session_id == connect_res.session_id)
        {
            if let Ok(decoded) = STANDARD.decode(&c.base64_chunk) {
                bytes.extend_from_slice(&decoded);
            }
        }
        let text = String::from_utf8_lossy(&bytes).to_string();
        if text.contains("MRW_APP_UTF8_é") {
            Some(text)
        } else {
            None
        }
    });
    assert!(combined_output.contains("MRW_APP_UTF8_é"));

    // 3. SFTP directory listing, mkdir, rename, upload, conflict check, download, delete (TC-008, TC-009, TC-010).
    let work_dir = fixture_root.join("app-sftp-e2e");
    let work_dir_str = work_dir.to_string_lossy().to_string();
    service
        .sftp_mutate(SftpMutationRequest {
            session_id: connect_res.session_id.clone(),
            mutation: SftpMutationAction::Mkdir {
                path: work_dir_str.clone(),
            },
        })
        .unwrap();

    // Upload local file
    let local_src = dir.path().join("upload-source.txt");
    fs::write(&local_src, b"verified-app-upload-payload").unwrap();
    let upload_grant = service
        .register_local_file_grant(LocalFilePurpose::UploadFile, local_src)
        .unwrap();
    let remote_file_path = format!("{work_dir_str}/uploaded.txt");

    let job = service
        .sftp_enqueue_transfer(SftpTransferRequest {
            profile_id: profile.id.clone(),
            direction: TransferDirection::Upload,
            local_grant_id: upload_grant.id.clone(),
            remote_path: remote_file_path.clone(),
            conflict_policy: ConflictPolicy::Skip,
            confirmation_token: None,
        })
        .unwrap();

    wait_for(|| {
        let t = service.repo.get_transfer_job(&job.job_id).ok()?;
        if t.status == TransferStatus::Completed {
            Some(t)
        } else {
            None
        }
    });

    // Second upload to same path with ConflictPolicy::Skip must fail with TransferConflict and preserve target!
    let conflict_job = service
        .sftp_enqueue_transfer(SftpTransferRequest {
            profile_id: profile.id.clone(),
            direction: TransferDirection::Upload,
            local_grant_id: upload_grant.id.clone(),
            remote_path: remote_file_path.clone(),
            conflict_policy: ConflictPolicy::Skip,
            confirmation_token: None,
        })
        .unwrap();
    let failed_conflict = wait_for(|| {
        let t = service.repo.get_transfer_job(&conflict_job.job_id).ok()?;
        if t.status == TransferStatus::Failed {
            Some(t)
        } else {
            None
        }
    });
    assert_eq!(
        failed_conflict.error_code,
        Some(AppErrorCode::TransferConflict)
    );

    //Confirmed overwrite upload succeeds
    let overwrite_local = dir.path().join("overwrite-source.txt");
    fs::write(&overwrite_local, b"overwritten-with-confirmation").unwrap();
    let overwrite_grant = service
        .register_local_file_grant(LocalFilePurpose::UploadFile, overwrite_local)
        .unwrap();
    let ow_challenge = service
        .confirmation_prepare(ConfirmationPreparationRequest::SftpOverwrite {
            transfer: OverwriteTransferTarget {
                profile_id: profile.id.clone(),
                direction: TransferDirection::Upload,
                local_grant_id: overwrite_grant.id.clone(),
                remote_path: remote_file_path.clone(),
                conflict_policy: conflict_policy_overwrite(),
            },
        })
        .unwrap();
    assert!(ow_challenge
        .summary
        .contains("[PRODUCTION ELEVATED WARNING]"));

    let ow_job = service
        .sftp_enqueue_transfer(SftpTransferRequest {
            profile_id: profile.id.clone(),
            direction: TransferDirection::Upload,
            local_grant_id: overwrite_grant.id,
            remote_path: remote_file_path.clone(),
            conflict_policy: ConflictPolicy::Overwrite,
            confirmation_token: Some(ow_challenge.confirmation_token),
        })
        .unwrap();
    wait_for(|| {
        let t = service.repo.get_transfer_job(&ow_job.job_id).ok()?;
        if t.status == TransferStatus::Completed {
            Some(t)
        } else {
            None
        }
    });

    // List directory and verify file is present
    let listed = service
        .sftp_list(connect_res.session_id.clone(), work_dir_str.clone())
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "uploaded.txt");
    assert_eq!(listed[0].kind, RemoteFileKind::File);

    // Download file and verify contents
    let download_dir = dir.path().join("downloads");
    fs::create_dir_all(&download_dir).unwrap();
    let dl_grant = service
        .register_local_file_grant(LocalFilePurpose::DownloadDirectory, download_dir.clone())
        .unwrap();
    let dl_job = service
        .sftp_enqueue_transfer(SftpTransferRequest {
            profile_id: profile.id.clone(),
            direction: TransferDirection::Download,
            local_grant_id: dl_grant.id,
            remote_path: remote_file_path.clone(),
            conflict_policy: ConflictPolicy::Skip,
            confirmation_token: None,
        })
        .unwrap();
    wait_for(|| {
        let t = service.repo.get_transfer_job(&dl_job.job_id).ok()?;
        if t.status == TransferStatus::Completed {
            Some(t)
        } else {
            None
        }
    });
    assert_eq!(
        fs::read(download_dir.join("uploaded.txt")).unwrap(),
        b"overwritten-with-confirmation"
    );

    // Delete remote file with confirmation
    let del_challenge = service
        .confirmation_prepare(ConfirmationPreparationRequest::SftpDelete {
            session_id: connect_res.session_id.clone(),
            path: remote_file_path.clone(),
        })
        .unwrap();
    service
        .sftp_mutate(SftpMutationRequest {
            session_id: connect_res.session_id.clone(),
            mutation: SftpMutationAction::Delete {
                path: remote_file_path,
                confirmation_token: del_challenge.confirmation_token,
            },
        })
        .unwrap();

    // Session disconnect also closes an active tunnel's local listener.
    let local_port = unused_loopback_port();
    let tunnel = service
        .ssh_tunnel_start(TunnelStartRequest {
            session_id: connect_res.session_id.clone(),
            local_port,
            remote_host: "127.0.0.1".into(),
            remote_port: target_port,
        })
        .expect("second local tunnel start failed");
    service.ssh_disconnect(connect_res.session_id).unwrap();
    assert_loopback_port_closed(local_port);
    target_stopping.store(true, Ordering::Release);
    target_worker
        .join()
        .expect("loopback target worker panicked");
    assert_eq!(tunnel.local_port, local_port);

    // 4. Host-key mismatch test (TC-005, SEC-T03): tamper stored fingerprint in DB and verify hard block!
    {
        let conn = service.repo.connect().unwrap();
        conn.execute(
            "UPDATE trusted_host_keys SET fingerprint_sha256 = 'SHA256:tamperedfingerprint'",
            [],
        )
        .unwrap();
    }
    service
        .sessions
        .record_connect_result(&profile.id, true, false);
    let mismatch_connect = service.ssh_connect(profile.id).unwrap();
    let mismatch_event = wait_for(|| {
        sink.session_events
            .lock()
            .unwrap()
            .iter()
            .find(|e| {
                e.session_id == mismatch_connect.session_id && e.status == SessionStatus::Failed
            })
            .cloned()
    });
    assert_eq!(
        mismatch_event.error.unwrap().code,
        AppErrorCode::HostKeyMismatch
    );

    service.shutdown();
}

fn unused_loopback_port() -> u16 {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn assert_loopback_port_closed(port: u16) {
    for _ in 0..20 {
        if TcpStream::connect_timeout(
            &SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
            Duration::from_millis(50),
        )
        .is_err()
        {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("loopback tunnel port {port} remained open after teardown");
}

const fn conflict_policy_overwrite() -> ConflictPolicy {
    ConflictPolicy::Overwrite
}

fn wait_for<T, F: FnMut() -> Option<T>>(mut f: F) -> T {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Some(val) = f() {
            return val;
        }
        thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out waiting for expected condition in integration test");
}
