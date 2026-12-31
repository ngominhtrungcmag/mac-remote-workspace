use workspace_core::rdp::{
    Endpoint,
    files::{self, Error, parse},
};

fn wide(text: &str) -> Vec<u8> {
    format!("\u{feff}{text}")
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect()
}

#[test]
fn imports_only_the_endpoint_in_both_encodings() {
    let text = "server port:i:3391\r\nFull Address:s:PC.example\r\ndesktopwidth:i:1920\r\n";
    let expected = Endpoint::new("pc.example", 3391).unwrap();
    assert_eq!(parse(text.as_bytes()), Ok(expected.clone()));
    assert_eq!(parse(&wide(text)), Ok(expected));
    assert_eq!(
        parse(b"\xef\xbb\xbffull address:s:localhost").unwrap().port,
        3389
    );
    assert_eq!(
        parse(b"full address:s:[2001:db8::1]:65535"),
        Endpoint::new("2001:db8::1", 65535).map_err(|_| Error::Invalid)
    );
}

#[test]
fn rejects_unsafe_or_ambiguous_settings_without_echoing_input() {
    for extra in [
        "password 51:b:0102",
        "username:s:someone",
        "domain:s:lab",
        "alternate shell:s:cmd",
        "remoteapplicationprogram:s:calc",
        "gatewayhostname:s:gateway",
        "redirectclipboard:i:1",
        "drivestoredirect:s:*",
        "redirectprinters:i:1",
        "authentication level:i:0",
        "enablecredsspsupport:i:0",
        "negotiate security layer:i:0",
        "audiocapturemode:i:1",
        "unrecognized:s:data",
    ] {
        let input = format!("full address:s:pc\n{extra}\n");
        assert_eq!(parse(&wide(&input)), Err(Error::Unsupported));
    }
    for raw in [
        "",
        "server port:i:3389",
        "full address:s:pc\nFULL ADDRESS:s:pc",
        "full address:s:pc:1\nserver port:i:1",
        "full address:s:pc:0",
        "full address:s:pc:+1",
        "full address:s:pc:65536",
        "full address:s:user@pc",
        "full address:s:127.1",
        "full address:s:[host]",
        "full address:i:1234",
        "full address:s:pc\0",
        "full address:s:pc\r",
        "full address:s:pc\nserver port:i:1\nserver port:i:2",
    ] {
        assert_eq!(parse(raw.as_bytes()), Err(Error::Invalid));
    }
}

#[test]
fn rejects_malformed_encoding_and_oversize_documents() {
    for bytes in [
        &[0xff, 0xfe, 0x61][..],
        &[0xff, 0xfe, 0, 0xd8],
        &[0xfe, 0xff, 0, 0x61],
        &[0xff],
    ] {
        assert_eq!(parse(bytes), Err(Error::Invalid));
    }
    assert_eq!(parse(&vec![0; 65537]), Err(Error::TooLarge));
    assert_eq!(parse(&[b'\n'; 129]), Err(Error::TooLarge));
    assert_eq!(parse(&[b'a'; 513]), Err(Error::TooLarge));
}

#[test]
fn private_export_round_trips_and_never_replaces_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("PC.RDP");
    let pc = Endpoint::new("::1", 3390).unwrap();
    files::export(&path, &pc).unwrap();
    let original = std::fs::read(&path).unwrap();
    assert!(original.starts_with(&[255, 254]));
    let text = String::from_utf16(
        &original
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect::<Vec<_>>(),
    )
    .unwrap();
    assert!(text.contains("authentication level:i:1\r\n"));
    assert!(text.contains("redirectclipboard:i:0\r\n"));
    assert!(!text.contains("password") && !text.contains("username"));
    assert_eq!(files::read(&path), Ok(pc.clone()));
    assert_eq!(
        files::export(&path, &Endpoint::new("other", 3389).unwrap()),
        Err(Error::Exists)
    );
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert_eq!(
        files::export(&dir.path().join("pc.txt"), &pc),
        Err(Error::Invalid)
    );
    let forged = Endpoint {
        address: "pc\r\npassword:s:bad".into(),
        port: 3389,
    };
    assert_eq!(
        files::export(&dir.path().join("bad.rdp"), &forged),
        Err(Error::Invalid)
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o077,
            0
        );
        let link = dir.path().join("link.rdp");
        symlink(&path, &link).unwrap();
        assert_eq!(files::read(&link), Err(Error::Io));
        assert!(files::export(&link, &pc).is_err());
    }
}
