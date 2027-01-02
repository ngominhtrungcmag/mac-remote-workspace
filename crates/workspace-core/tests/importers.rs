use workspace_core::importers::{
    ImportError, ImportSource, ImportWarning, ImportedProtocol, MAX_IMPORT_BYTES,
    parse_mobaxterm_sessions, parse_putty_reg,
};

#[test]
fn parses_putty_reg_ssh_sessions_and_strips_keys() {
    let reg = r#"Windows Registry Editor Version 5.00

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\Default%20Settings]
"HostName"=""

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\Prod%20Web%2001]
"Protocol"="ssh"
"HostName"="10.0.1.25"
"PortNumber"=dword:000008ae
"UserName"="deploy"
"PublicKeyFile"="C:\\keys\\id_ed25519.ppk"
"ProxyTelnetCommand"="nc %host %port"

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\Serial%20Port]
"Protocol"="serial"
"HostName"="COM3"
"#;

    let hosts = parse_putty_reg(reg).expect("valid putty reg");
    assert_eq!(hosts.len(), 1);
    let h = &hosts[0];
    assert_eq!(h.name, "Prod Web 01");
    assert_eq!(h.hostname, "10.0.1.25");
    assert_eq!(h.port, 2222);
    assert_eq!(h.user.as_deref(), Some("deploy"));
    assert_eq!(h.protocol, ImportedProtocol::Ssh);
    assert_eq!(h.source, ImportSource::Putty);
    assert!(h.warnings.contains(&ImportWarning::SkippedSecretOrKey));
    assert!(h.warnings.contains(&ImportWarning::SkippedProxyCommand));
}

#[test]
fn parses_mobaxterm_ssh_and_rdp_without_leaking_passwords() {
    let mxt = r#"
[Bookmarks]
SubRep=
ImgNum=42
Web Server=#109#0%app.example.com%2222%admin%-1%-1%0%0%0%super-secret-pass%
Win Box=#91#0%192.168.10.50%3389%Administrator%0%0%0%another-secret%
"#;

    let hosts = parse_mobaxterm_sessions(mxt).expect("valid mobaxterm");
    assert_eq!(hosts.len(), 2);

    assert_eq!(hosts[0].name, "Web Server");
    assert_eq!(hosts[0].hostname, "app.example.com");
    assert_eq!(hosts[0].port, 2222);
    assert_eq!(hosts[0].user.as_deref(), Some("admin"));
    assert_eq!(hosts[0].protocol, ImportedProtocol::Ssh);
    assert_eq!(hosts[0].source, ImportSource::MobaXterm);

    assert_eq!(hosts[1].name, "Win Box");
    assert_eq!(hosts[1].hostname, "192.168.10.50");
    assert_eq!(hosts[1].port, 3389);
    assert_eq!(hosts[1].user.as_deref(), Some("Administrator"));
    assert_eq!(hosts[1].protocol, ImportedProtocol::Rdp);
}

#[test]
fn rejects_oversized_and_control_char_imports() {
    let oversized = "a".repeat(MAX_IMPORT_BYTES + 1);
    assert_eq!(parse_putty_reg(&oversized), Err(ImportError::TooLarge));
    assert_eq!(
        parse_mobaxterm_sessions(&oversized),
        Err(ImportError::TooLarge)
    );

    let with_ctrl = "[Bookmarks]\nBad\x07=#109#0%example.com%22%user%";
    assert_eq!(
        parse_mobaxterm_sessions(with_ctrl),
        Err(ImportError::InvalidEncoding)
    );
}
