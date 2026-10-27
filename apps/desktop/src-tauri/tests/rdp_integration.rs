use mrw_desktop_lib::adapters::rdp::{rdp_uri, RdpLauncher};
use mrw_desktop_lib::adapters::{keychain::InMemorySecretStore, MemoryEventSink};
use mrw_desktop_lib::domain::{
    AppError, AppErrorCode, AuthMethod, ConnectionProfileInput, Environment, HostInput, Protocol,
    WorkspaceInput,
};
use mrw_desktop_lib::{repository::SqliteRepository, services::AppService};
use std::sync::{Arc, Mutex};

struct RecordingLauncher {
    available: bool,
    endpoints: Mutex<Vec<String>>,
}
impl RdpLauncher for RecordingLauncher {
    fn available(&self) -> bool {
        self.available
    }
    fn launch(&self, endpoint: &str) -> Result<(), AppError> {
        self.endpoints.lock().unwrap().push(endpoint.to_string());
        Ok(())
    }
}

#[test]
fn tc014_sec_t06_rdp_launch_is_metadata_only_and_never_an_ssh_session() {
    let dir = tempfile::tempdir().unwrap();
    let repo = SqliteRepository::open_and_migrate(dir.path().join("db.sqlite")).unwrap();
    let mut service = AppService::new(
        repo,
        Arc::new(InMemorySecretStore::new()),
        Arc::new(MemoryEventSink::new()),
    );
    let launcher = Arc::new(RecordingLauncher {
        available: true,
        endpoints: Mutex::new(vec![]),
    });
    service.rdp_launcher = launcher.clone();
    let workspace = service
        .workspace_upsert(WorkspaceInput {
            id: None,
            expected_version: None,
            name: "RDP test".into(),
            color: None,
        })
        .unwrap();
    let host = service
        .host_upsert(HostInput {
            id: None,
            expected_version: None,
            workspace_id: workspace.id,
            group_id: None,
            display_name: "Windows".into(),
            address: "127.0.0.1".into(),
            environment: Environment::Development,
        })
        .unwrap();
    let mut input = ConnectionProfileInput {
        id: None,
        expected_version: None,
        host_id: host.id,
        protocol: Protocol::Rdp,
        port: 3389,
        username: "Administrator".into(),
        auth_method: AuthMethod::External,
        credential_ref_id: None,
        private_key_grant_id: None,
    };
    let profile = service.profile_upsert(input.clone()).unwrap();
    assert_eq!(profile.protocol, Protocol::Rdp);
    let result = service.rdp_launch_external(profile.id.clone()).unwrap();
    assert_eq!(result.status, "launched");
    assert!(!result.operation_id.is_empty());
    assert_eq!(*launcher.endpoints.lock().unwrap(), vec!["127.0.0.1:3389"]);
    assert!(service.session_list(None).unwrap().is_empty());
    assert_eq!(
        service.ssh_connect(profile.id.clone()).unwrap_err().code,
        AppErrorCode::InvalidInput
    );
    input.credential_ref_id = Some("must-not-read-keychain".into());
    assert_eq!(
        service.profile_upsert(input.clone()).unwrap_err().code,
        AppErrorCode::InvalidInput
    );
    input.credential_ref_id = None;
    input.auth_method = AuthMethod::Password;
    assert_eq!(
        service.profile_upsert(input).unwrap_err().code,
        AppErrorCode::InvalidInput
    );
    service.rdp_launcher = Arc::new(RecordingLauncher {
        available: false,
        endpoints: Mutex::new(vec![]),
    });
    assert_eq!(
        service.rdp_launch_external(profile.id).unwrap_err().code,
        AppErrorCode::RdpClientMissing
    );
    assert_eq!(
        service
            .rdp_launch_external("missing".into())
            .unwrap_err()
            .code,
        AppErrorCode::NotFound
    );
}

#[test]
fn sec_t06_rdp_uri_rejects_injection_and_handles_ipv6() {
    assert_eq!(
        rdp_uri("127.0.0.1:3389").unwrap(),
        "rdp://full%20address=s%3A127.0.0.1%3A3389"
    );
    assert_eq!(
        rdp_uri("[::1]:3389").unwrap(),
        "rdp://full%20address=s%3A%5B%3A%3A1%5D%3A3389"
    );
    for endpoint in [
        "host:0",
        "host:65536",
        "host:3389&password=s:secret",
        "host\n:3389",
        "-bad:3389",
        "host:3389/evil",
    ] {
        assert!(rdp_uri(endpoint).is_err(), "accepted {endpoint}");
    }
}

#[test]
fn tc017_rdp_migration_preserves_profiles_and_dependent_rows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db.sqlite");
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch(include_str!("../migrations/0001_initial.sql"))
        .unwrap();
    conn.execute_batch("PRAGMA user_version=1;
        INSERT INTO workspaces(id,name) VALUES('w','Existing');
        INSERT INTO hosts(id,workspace_id,display_name,address,environment) VALUES('h','w','Existing','localhost','development');
        INSERT INTO credential_refs(id,label,kind,keychain_item_id) VALUES('c','Existing','password','opaque');
        INSERT INTO connection_profiles(id,host_id,protocol,port,username,auth_method,credential_ref_id) VALUES('p','h','ssh',22,'deploy','password','c');
        INSERT INTO recent_sessions(id,connection_profile_id,status) VALUES('s','p','closed');
        INSERT INTO transfer_jobs(id,connection_profile_id,direction,local_path,remote_path,conflict_policy,status) VALUES('t','p','upload','/tmp/local','/tmp/test','rename','completed');
    ").unwrap();
    drop(conn);
    let repo = SqliteRepository::open_and_migrate(&path).unwrap();
    let conn = repo.connect().unwrap();
    for table in [
        "connection_profiles",
        "recent_sessions",
        "transfer_jobs",
        "credential_refs",
    ] {
        assert_eq!(
            conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
    }
    assert_eq!(
        conn.query_row("PRAGMA foreign_keys", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert!(!conn
        .prepare("PRAGMA foreign_key_check")
        .unwrap()
        .exists([])
        .unwrap());
    assert_eq!(
        repo.get_profile_details("p")
            .unwrap()
            .keychain_item_id
            .as_deref(),
        Some("opaque")
    );
    conn.execute(
        "UPDATE recent_sessions SET status='connected' WHERE id='s'",
        [],
    )
    .unwrap();
    assert!(
        repo.delete_profile("p").is_err(),
        "live-session deletion guard must survive migration"
    );
    let backup = rusqlite::Connection::open(path.with_extension("sqlite.bak-v1")).unwrap();
    assert_eq!(
        backup
            .query_row("SELECT count(*) FROM connection_profiles", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "Opens installed Windows App against an unused loopback port; run explicitly"]
fn native_windows_app_launcher_loopback_smoke() {
    use mrw_desktop_lib::adapters::rdp::MacOsRdpLauncher;
    let launcher = MacOsRdpLauncher;
    assert!(
        launcher.available(),
        "Windows App must be installed for this smoke test"
    );
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = listener.local_addr().unwrap().to_string();
    drop(listener);
    launcher
        .launch(&endpoint)
        .expect("macOS should accept the RDP URL in Windows App");
}
