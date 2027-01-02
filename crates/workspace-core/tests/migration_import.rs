use workspace_core::importers::preview::{
    self as migration_import, FindingKind as K, ImportError, ProfileIdentity, Protocol, RowStatus,
    SourceFormat,
};

#[test]
fn openssh_validates_entries_preserves_key_references_and_uses_canonical_route_identity() {
    let input=b"Host bastion\n HostName jump.example\n Port 2201\n User ops\nHost first\n HostName 2001:0db8:0000::42\n Port 2200\n User deploy\n ProxyJump bastion\n IdentityFile ~/.ssh/synthetic.ppk\n Compression yes\nHost same\n HostName 2001:db8::42\n Port 2200\n User deploy\n ProxyJump ops@JUMP.EXAMPLE:2201\nHost other-account\n HostName 2001:db8::42\n Port 2200\n User guest\n ProxyJump bastion\nHost direct\n HostName 2001:db8::42\n Port 2200\n User deploy\n";
    let preview = migration_import::preview(input).unwrap();
    assert_eq!(preview.source, SourceFormat::OpenSsh);
    let p = preview.rows[1].profile.as_ref().unwrap();
    assert_eq!(p.address, "2001:db8::42");
    assert_eq!(p.port, 2200);
    assert_eq!(p.proxy_jump.as_deref(), Some("ops@jump.example:2201"));
    assert_eq!(p.key_reference.as_deref(), Some("~/.ssh/synthetic.ppk"));
    assert!(
        preview.rows[1]
            .findings
            .iter()
            .any(|f| f.kind == K::UnsupportedField && f.field == "compression")
    );
    assert_eq!(
        preview.default_selection(&[]),
        [true, true, false, true, true]
    );
    let existing = vec![p.identity().unwrap()];
    assert_eq!(
        preview.default_selection(&existing),
        [true, false, false, true, true]
    );
    assert_eq!(
        preview.row_statuses(&[]),
        [
            RowStatus::Ready,
            RowStatus::Ready,
            RowStatus::DuplicateInPreview,
            RowStatus::Ready,
            RowStatus::Ready
        ]
    );
    assert_eq!(
        preview.row_statuses(&existing),
        [
            RowStatus::Ready,
            RowStatus::DuplicateExisting,
            RowStatus::DuplicateExisting,
            RowStatus::Ready,
            RowStatus::Ready
        ]
    );
    let plan = preview
        .plan_additions(&[true, true, true, true, true], &existing)
        .unwrap();
    assert_eq!((plan.additions.len(), plan.skipped_duplicates), (3, 2));
}

#[test]
fn openssh_keeps_invalid_rows_separate_and_never_evaluates_commands_or_context() {
    let input=b"Host malformed\n Port 0\nHost command\n HostName good.example\n ProxyCommand touch /impossible-path-secret-value\n IdentityFile /tmp/nonexistent\nHost valid\n HostName valid.example\n";
    let preview = migration_import::preview(input).unwrap();
    assert_eq!(preview.default_selection(&[]), [false, false, true]);
    assert!(!format!("{preview:?}").contains("impossible-path-secret-value"));
    assert!(preview.plan_additions(&[false, true, true], &[]).is_err());
    let context=migration_import::preview(b"Host *\n User default\nInclude /impossible-settings\nHost good\n HostName good.example\nMatch exec \"false\"\n").unwrap();
    assert!(!context.rows[0].selectable());
    assert!(
        context
            .findings
            .iter()
            .any(|f| f.kind == K::ContextNotEvaluated && f.blocking)
    );
    assert!(!format!("{context:?}").contains("/impossible-settings"));
}

fn putty(contents: &str) -> String {
    format!("Windows Registry Editor Version 5.00\r\n\r\n{contents}")
}

#[test]
fn putty_utf16_registry_export_ignores_secrets_and_trust_and_keeps_bad_rows() {
    let contents = putty(
        r#"
[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\SshHostKeys]
"rsa2@22:SERVER"="DO-NOT-RETAIN-TRUST"
[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\Default%20Settings]
"Protocol"="ssh"
[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\Build%20Host]
"HostName"="[2001:db8::1]"
"Protocol"="ssh"
"PortNumber"=dword:000008ae
"UserName"="ops"
"PublicKeyFile"="C:\\keys\\synthetic.ppk"
"ProxyMethod"=dword:00000000
"ProxyHost"="proxy.invalid"
"ProxyPassword"="DO-NOT-RETAIN-SECRET"
[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\Bad]
"Protocol"="ssh"
"HostName"="server.test"
"PortNumber"=dword:00000000
[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\Tunnel]
"Protocol"="ssh"
"HostName"="server.test"
"ProxyMethod"=dword:00000001
"ProxyHost"="proxy.invalid"
[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\Telnet]
"Protocol"="telnet"
"HostName"="server.test"
"#,
    );
    let mut bytes = vec![0xff, 0xfe];
    bytes.extend(contents.encode_utf16().flat_map(u16::to_le_bytes));
    let result = migration_import::preview(&bytes).unwrap();
    assert_eq!(result.source, SourceFormat::PuttyRegistry);
    assert_eq!(result.default_selection(&[]), [true, false, false, false]);
    assert!(
        result.rows[1].profile.is_none(),
        "invalid port must not appear as a default endpoint"
    );
    let p = result.rows[0].profile.as_ref().unwrap();
    assert_eq!(
        (&p.name[..], &p.address[..], p.port),
        ("Build Host", "2001:db8::1", 2222)
    );
    assert_eq!(p.key_reference.as_deref(), Some(r"C:\keys\synthetic.ppk"));
    assert!(!format!("{result:?}").contains("DO-NOT-RETAIN"));
    assert!(
        result.rows[0]
            .findings
            .iter()
            .any(|f| f.kind == K::CredentialIgnored)
    );
    assert!(result.findings.iter().any(|f| f.kind == K::TrustIgnored));
}

#[test]
fn mremoteng_nested_groups_inheritance_ports_key_boundaries_and_protocol_identity() {
    let input=br#"<?xml version="1.0"?>
<mrng:Connections xmlns:mrng="http://mremoteng.org" FullFileEncryption="False" Protected="SECRET-ROOT">
 <Node Name="Engineering" Type="Container" Username="ops" Password="SECRET-PARENT">
  <Node Name="Staging" Type="Container" Username="ignored" InheritUsername="True">
   <Node Type="Connection" Name="App" Hostname="2001:0db8::3" Port="2222" Protocol="SSH2" InheritUsername="True" Username="ignored" Password="SECRET-LEAF"/>
   <Node Type="Connection" Name="Alias" Hostname="[2001:db8::3]" Port="2222" Protocol="SSH2" Username="ops"/>
   <Node Type="Connection" Name="Windows" Hostname="2001:db8::3" Port="2222" Protocol="RDP" Username="ops" ColorDepth="32" RDGatewayPort="443" RDGatewayUsageMethod="Never" RDGatewayUseConnectionCredentials="Yes"/>
   <Node Type="Connection" Name="Gateway" Hostname="rdp.test" Protocol="RDP" RDGatewayUsageMethod="Always" RDGatewayPassword="SECRET-GW"/>
   <Node Type="Connection" Name="Invalid" Hostname="bad host" Protocol="RDP" Port="wrong"/>
   <Node Type="Connection" Name="Domain" Hostname="rdp.test" Protocol="RDP" Username="ops" Domain="EXAMPLE"/>
  </Node>
 </Node>
</mrng:Connections>"#;
    let result = migration_import::preview(input).unwrap();
    assert_eq!(result.source, SourceFormat::MRemoteNgXml);
    assert_eq!(
        result.default_selection(&[]),
        [true, false, true, false, false, false]
    );
    let profile = result.rows[0].profile.as_ref().unwrap();
    assert_eq!(profile.groups, ["Engineering", "Staging"]);
    assert_eq!(profile.account.as_deref(), Some("ops"));
    assert_eq!(profile.address, "2001:db8::3");
    assert_eq!(profile.port, 2222);
    let rdp = result.rows[2].profile.as_ref().unwrap();
    assert_eq!(rdp.protocol, Protocol::Rdp);
    assert!(
        result.rows[2]
            .findings
            .iter()
            .any(|f| f.kind == K::UnsupportedField && f.field == "ColorDepth")
    );
    assert!(!format!("{result:?}").contains("SECRET-"));
    assert!(
        result.rows[0]
            .findings
            .iter()
            .any(|f| f.kind == K::CredentialIgnored)
    );
    assert!(
        result.rows[3]
            .findings
            .iter()
            .any(|f| f.kind == K::RouteRequiresReview)
    );
}

#[test]
fn mremoteng_rejects_dtd_external_entities_encryption_and_excessive_nesting() {
    for xml in [
        r#"<!DOCTYPE Connections [<!ENTITY ext SYSTEM "file:///synthetic-private-not-present">]><Connections><Node Type="Connection" Name="&ext;" Hostname="test.invalid" Protocol="SSH2"/></Connections>"#,
        r#"<!DOCTYPE Connections [<!ENTITY ext "synthetic">]><Connections><Node Type="Connection" Name="&ext;" Hostname="test.invalid" Protocol="SSH2"/></Connections>"#,
        r#"<OtherExport><Node Type="Connection" Name="Server" Hostname="test.invalid" Protocol="SSH2"/></OtherExport>"#,
    ] {
        assert_eq!(
            migration_import::preview(xml.as_bytes()),
            Err(ImportError::InvalidDocument)
        );
    }
    assert_eq!(migration_import::preview(br#"<Connections FullFileEncryption="True"><EncryptedData>opaque</EncryptedData></Connections>"#),Err(ImportError::EncryptedDocument));
    let opens = r#"<Node Name="Nested" Type="Container">"#.repeat(18);
    let closes = "</Node>".repeat(18);
    let xml = format!(
        "<Connections>{opens}<Node Type=\"Connection\" Name=\"S\" Hostname=\"test.invalid\" Protocol=\"SSH2\"/>{closes}</Connections>"
    );
    assert_eq!(
        migration_import::preview(xml.as_bytes()),
        Err(ImportError::TooDeep)
    );
}

#[test]
fn one_hundred_plus_rows_selection_reimport_and_empty_plan_are_pure() {
    let mut source = String::new();
    for i in 0..150 {
        source.push_str(&format!(
            "Host host{i}\n HostName host{i}.test\n User ops\n"
        ));
    }
    let result = migration_import::preview(source.as_bytes()).unwrap();
    assert_eq!(result.rows.len(), 150);
    let selection = result.default_selection(&[]);
    assert_eq!(selection.iter().filter(|selected| **selected).count(), 150);
    let cancel = result.plan_additions(&[false; 150], &[]).unwrap();
    assert!(cancel.additions.is_empty());
    let plan = result.plan_additions(&selection, &[]).unwrap();
    let existing: Vec<_> = plan
        .additions
        .iter()
        .map(|p| p.identity().unwrap())
        .collect();
    assert_eq!(plan.additions.len(), 150);
    assert!(
        result
            .default_selection(&existing)
            .iter()
            .all(|selected| !*selected)
    );
    let repeat = result.plan_additions(&selection, &existing).unwrap();
    assert_eq!(
        (repeat.additions.len(), repeat.skipped_duplicates),
        (0, 150)
    );
    let changed_inventory =
        ProfileIdentity::new(Protocol::Ssh, "HOST0.TEST", 22, Some("ops"), None, None).unwrap();
    assert_eq!(
        result
            .plan_additions(&selection, &[changed_inventory])
            .unwrap()
            .skipped_duplicates,
        1
    );
    assert!(result.plan_additions(&[true], &[]).is_err());
}

#[test]
fn source_size_encoding_and_row_limit_are_bounded() {
    assert_eq!(
        migration_import::preview(&vec![b'X'; migration_import::MAX_SOURCE_BYTES + 1]),
        Err(ImportError::TooLarge)
    );
    assert_eq!(
        migration_import::preview(&[0xff, 0xfe, 0x41]),
        Err(ImportError::InvalidEncoding)
    );
    assert_eq!(
        migration_import::preview(b"unrecognized"),
        Err(ImportError::UnknownFormat)
    );
    let source = (0..5001)
        .map(|i| format!("Host h{i}\n"))
        .collect::<String>();
    assert_eq!(
        migration_import::preview(source.as_bytes()),
        Err(ImportError::TooManyRows)
    );
}

#[test]
fn xml_node_limit_and_warning_cap_do_not_hide_blocking_route_settings() {
    let many_nodes = format!("<Connections>{}</Connections>", "<Node/>".repeat(20_001));
    assert_eq!(
        migration_import::preview(many_nodes.as_bytes()),
        Err(ImportError::TooLarge)
    );
    let mut input = String::from("Host safe\n HostName safe.test\n");
    for i in 0..100 {
        input.push_str(&format!("UnusedSetting{i} value\n"));
    }
    input.push_str("ProxyCommand something-that-must-not-run\n");
    let result = migration_import::preview(input.as_bytes()).unwrap();
    assert!(!result.rows[0].selectable());
    assert!(result.rows[0].findings.len() <= 66);
    assert!(
        result.rows[0]
            .findings
            .iter()
            .any(|f| f.field == "Additional settings" && f.blocking)
    );
    assert!(!format!("{result:?}").contains("something-that-must-not-run"));
}

#[test]
fn mobaxterm_reuses_safe_metadata_parser_with_groups_and_blocked_opaque_tail() {
    let input = br#"
[Bookmarks]
SubRep=Engineering\Staging
ImgNum=42
Direct=#109#0%server.test%2200%ops%
Opaque=#109#0%server.test%2200%ops%-1%SECRET-OPAQUE%
Invalid=#109#0%server.test%bad%ops%
[Bookmarks_1]
SubRep=Engineering\Windows
Rdp=#91#0%[2001:db8::1]%3390%Administrator%
Unknown=#111#0%server.test%22%ops%
"#;
    let preview = migration_import::preview(input).unwrap();
    assert_eq!(preview.source, SourceFormat::MobaXtermSessions);
    assert_eq!(
        preview.default_selection(&[]),
        [true, false, false, true, false]
    );
    assert_eq!(
        preview.rows[0].profile.as_ref().unwrap().groups,
        ["Engineering", "Staging"]
    );
    assert_eq!(
        preview.rows[3].profile.as_ref().unwrap().groups,
        ["Engineering", "Windows"]
    );
    assert_eq!(
        preview.rows[3].profile.as_ref().unwrap().address,
        "2001:db8::1"
    );
    assert!(
        preview.rows[1]
            .findings
            .iter()
            .any(|f| f.kind == K::ContextNotEvaluated && f.blocking)
    );
    assert!(!format!("{preview:?}").contains("SECRET-OPAQUE"));
    // The preexisting list API still yields non-secret metadata, but the new
    // row statuses prevent it being treated as a reviewed connection plan.
    let legacy =
        workspace_core::importers::parse_mobaxterm_sessions(std::str::from_utf8(input).unwrap())
            .unwrap();
    assert_eq!(legacy.len(), 3);
    assert!(!format!("{legacy:?}").contains("SECRET-OPAQUE"));
    assert!(
        legacy[1]
            .warnings
            .contains(&workspace_core::importers::ImportWarning::UnsupportedDirective)
    );
}
