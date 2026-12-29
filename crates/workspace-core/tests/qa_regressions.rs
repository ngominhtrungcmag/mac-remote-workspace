#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn sftp_rejects_batch_injection_and_root_mutations() {
    use workspace_core::sftp::{Endpoint, Error, SftpClient, sanitize_remote_path};

    assert_eq!(
        sanitize_remote_path("/tmp/../secret"),
        Err(Error::InvalidPath)
    );
    assert_eq!(
        sanitize_remote_path("/tmp/file\nget /etc/passwd"),
        Err(Error::InvalidPath)
    );
    let client = SftpClient::new(
        Endpoint::new("fixture.test", 22).unwrap(),
        "qa",
        "/tmp/known_hosts",
    )
    .unwrap();
    assert_eq!(
        client.delete("/", workspace_core::sftp::EntryKind::Directory),
        Err(Error::InvalidPath)
    );
}

#[test]
fn ssh_config_import_is_metadata_only_and_rejects_wildcards() {
    let entries = workspace_core::ssh_config::parse_config(
        "Host *\n  IdentityFile ~/.ssh/id_ed25519\nHost qa\n  HostName qa.example.test\n  Port 2222\n  User deploy\n",
    ).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].host, "qa");
    assert_eq!(entries[0].hostname, "qa.example.test");
    assert_eq!(entries[0].user.as_deref(), Some("deploy"));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn ssh_endpoint_and_user_validation_fail_closed() {
    use workspace_core::ssh::{Endpoint, validate_user};

    assert!(Endpoint::new("ssh://qa.example.test", 22).is_err());
    assert!(Endpoint::new("qa.example.test", 22).is_ok());
    assert!(validate_user("deploy").is_ok());
    assert!(validate_user("-oProxyCommand=sh").is_err());
}

#[test]
fn vault_validation_rejects_bad_input_before_backend_access() {
    use workspace_core::vault::{CredentialStore, Error};

    let store = CredentialStore::new("org.example.qa").unwrap();
    assert_eq!(
        store.save("bad\nreference", b"secret"),
        Err(Error::InvalidReference)
    );
    assert_eq!(store.read(""), Err(Error::InvalidReference));
    assert_eq!(store.delete("bad\0reference"), Err(Error::InvalidReference));
    assert_eq!(store.save("reference", &[]), Err(Error::InvalidSecret));
    #[cfg(not(target_os = "macos"))]
    assert_eq!(store.save("reference", b"secret"), Err(Error::Unsupported));
}
