use workspace_core::sftp_binary::{
    Attributes, DecodeError, ExpectedResponse, FileKind, MAX_NAMES, MAX_PACKET_BYTES,
    MAX_PATH_BYTES, NameUnavailable, RemoteDirectory, RemoteName, Response, StatusCode,
    decode_response,
};

const ID: u32 = 17;
fn u32_bytes(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_be_bytes());
}
fn string(out: &mut Vec<u8>, value: &[u8]) {
    u32_bytes(out, value.len() as u32);
    out.extend_from_slice(value);
}
fn frame(kind: u8, id: u32, payload: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    u32_bytes(&mut bytes, (5 + payload.len()) as u32);
    bytes.push(kind);
    u32_bytes(&mut bytes, id);
    bytes.extend_from_slice(payload);
    bytes
}
fn names(entries: &[(&[u8], u32)]) -> Vec<u8> {
    let mut payload = Vec::new();
    u32_bytes(&mut payload, entries.len() as u32);
    for (name, permissions) in entries {
        string(&mut payload, name);
        string(&mut payload, b"-rwxrwxrwx fake longname\n/ignored/path");
        u32_bytes(&mut payload, 5); // size and permissions
        payload.extend_from_slice(&7u64.to_be_bytes());
        u32_bytes(&mut payload, *permissions);
    }
    frame(104, ID, &payload)
}

#[test]
fn preserves_distinct_raw_components_without_glob_octal_or_unicode_normalization() {
    let raw = [
        "é".as_bytes(),
        "e\u{301}".as_bytes(),
        b"\\303\\251",
        b"file name",
        b" lead ",
        b"-dash",
        b"*.txt",
        b"a?[x]",
        b"literal\"quote",
        b"new\nline",
        b"caf\xe9",
        "visual\u{202e}control".as_bytes(),
    ];
    let input: Vec<_> = raw.iter().map(|name| (*name, 0o100644)).collect();
    let packet = names(&input);
    let Response::Names(entries) = decode_response(&packet, ID, ExpectedResponse::ReadDir).unwrap()
    else {
        panic!("expected names");
    };
    let directory = RemoteDirectory::new(b"/fixture").unwrap();
    for (entry, expected) in entries.iter().zip(raw) {
        assert_eq!(entry.name.bytes(), expected);
        assert_eq!(entry.attributes.kind(), FileKind::File);
        assert_eq!(entry.attributes.size, Some(7));
        let mut expected_path = b"/fixture/".to_vec();
        expected_path.extend_from_slice(expected);
        assert_eq!(directory.child_path(&entry.name).unwrap(), expected_path);
    }
    assert_ne!(entries[0].name, entries[1].name);
    assert_ne!(entries[0].name, entries[2].name);
    assert_eq!(entries[2].name.ui_component(), Ok("\\303\\251"));
    assert_eq!(entries[6].name.ui_component(), Ok("*.txt"));
    assert_eq!(
        entries[9].name.ui_component(),
        Err(NameUnavailable::UnsafeDisplayControl)
    );
    assert_eq!(
        entries[10].name.ui_component(),
        Err(NameUnavailable::NonUtf8)
    );
    assert_eq!(
        entries[11].name.ui_component(),
        Err(NameUnavailable::UnsafeDisplayControl)
    );
    assert_eq!(entries[9].name.escaped_display(), "new\\nline");
    assert_eq!(entries[10].name.escaped_display(), "caf\\xe9");
    assert_eq!(entries[2].name.escaped_display(), "\\\\303\\\\251");
    assert!(entries[11].name.escaped_display().contains("\\u{202e}"));
}

#[test]
fn rejects_escaping_components_and_duplicate_names_and_skips_dot_entries() {
    for raw in [b"".as_slice(), b"sub/file", b"/absolute", b"null\0name"] {
        assert_eq!(
            decode_response(&names(&[(raw, 0o100644)]), ID, ExpectedResponse::ReadDir),
            Err(DecodeError::InvalidName)
        );
    }
    let packet = names(&[(b"x", 0o100644), (b"x", 0o120777)]);
    assert_eq!(
        decode_response(&packet, ID, ExpectedResponse::ReadDir),
        Err(DecodeError::DuplicateName)
    );
    let packet = names(&[(b".", 0o040755), (b"..", 0o040755), (b"symlink", 0o120777)]);
    let Response::Names(entries) = decode_response(&packet, ID, ExpectedResponse::ReadDir).unwrap()
    else {
        panic!()
    };
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].attributes.kind(), FileKind::Symlink);
    for path in [
        b"relative".as_slice(),
        b"/a/../b",
        b"/a/./b",
        b"/a//b",
        b"/a/",
        b"/null\0",
    ] {
        assert_eq!(RemoteDirectory::new(path), Err(DecodeError::InvalidPath));
    }
    let directory = RemoteDirectory::new(b"/").unwrap();
    assert_eq!(
        directory.child_path(&RemoteName::new(b"-file").unwrap()),
        Ok(b"/-file".to_vec())
    );
    let long = vec![b'a'; MAX_PATH_BYTES];
    assert_eq!(
        directory.child_path(&RemoteName::new(&long).unwrap()),
        Err(DecodeError::LimitExceeded)
    );
}

#[test]
fn attribute_flags_and_symlink_metadata_are_typed_not_longname_inference() {
    let mut payload = Vec::new();
    u32_bytes(&mut payload, 0x8000_000f);
    payload.extend_from_slice(&u64::MAX.to_be_bytes());
    for value in [501, 20, 0o120777, 10, 20, 1] {
        u32_bytes(&mut payload, value);
    }
    string(&mut payload, b"ignored@example.test");
    string(&mut payload, b"opaque\0bytes");
    let response =
        decode_response(&frame(105, ID, &payload), ID, ExpectedResponse::Attributes).unwrap();
    let Response::Attributes(attrs) = response else {
        panic!()
    };
    assert_eq!(attrs.kind(), FileKind::Symlink);
    assert_eq!(attrs.size, Some(u64::MAX));
    assert_eq!(attrs.uid_gid, Some((501, 20)));
    assert_eq!(attrs.times, Some((10, 20)));
    assert_eq!(attrs.permissions, Some(0o120777));
    let Response::Attributes(empty) =
        decode_response(&frame(105, ID, &[0; 4]), ID, ExpectedResponse::Attributes).unwrap()
    else {
        panic!()
    };
    assert_eq!(empty, Attributes::default());
    assert_eq!(empty.kind(), FileKind::Unknown);
    assert_eq!(
        decode_response(
            &frame(105, ID, &16u32.to_be_bytes()),
            ID,
            ExpectedResponse::Attributes
        ),
        Err(DecodeError::UnsupportedAttributeFlags)
    );
}

fn status_packet(code: u32) -> Vec<u8> {
    let mut payload = Vec::new();
    u32_bytes(&mut payload, code);
    string(&mut payload, b"untrusted message\nnot returned");
    string(&mut payload, b"en");
    frame(101, ID, &payload)
}

#[test]
fn status_permission_eof_and_success_cannot_be_confused() {
    for (code, status) in [
        (1, StatusCode::Eof),
        (2, StatusCode::NoSuchFile),
        (3, StatusCode::PermissionDenied),
        (4, StatusCode::Failure),
        (8, StatusCode::OperationUnsupported),
        (99, StatusCode::Other(99)),
    ] {
        assert_eq!(
            decode_response(&status_packet(code), ID, ExpectedResponse::ReadDir),
            Ok(Response::Status(status))
        );
    }
    assert_eq!(
        decode_response(&status_packet(0), ID, ExpectedResponse::ReadDir),
        Err(DecodeError::UnexpectedStatus)
    );
    assert_eq!(
        decode_response(&status_packet(0), ID, ExpectedResponse::Status),
        Ok(Response::Status(StatusCode::Ok))
    );
    assert_eq!(
        decode_response(&status_packet(1), ID, ExpectedResponse::Attributes),
        Err(DecodeError::UnexpectedStatus)
    );
    assert_eq!(
        decode_response(&status_packet(6), ID, ExpectedResponse::ReadDir),
        Err(DecodeError::UnexpectedStatus)
    );
}

#[test]
fn exact_framing_request_context_and_all_truncations_are_rejected() {
    let packet = names(&[(b"fixture", 0o100644), (b"other", 0o040755)]);
    for length in 0..packet.len() {
        assert!(decode_response(&packet[..length], ID, ExpectedResponse::ReadDir).is_err());
    }
    assert_eq!(
        decode_response(&packet, ID + 1, ExpectedResponse::ReadDir),
        Err(DecodeError::UnexpectedRequestId)
    );
    assert_eq!(
        decode_response(&packet, ID, ExpectedResponse::Attributes),
        Err(DecodeError::UnexpectedResponse)
    );
    let mut concatenated = packet.clone();
    concatenated.extend_from_slice(&packet);
    assert_eq!(
        decode_response(&concatenated, ID, ExpectedResponse::ReadDir),
        Err(DecodeError::TrailingBytes)
    );
    let mut trailing = packet;
    trailing.push(0);
    let len = (trailing.len() - 4) as u32;
    trailing[..4].copy_from_slice(&len.to_be_bytes());
    assert_eq!(
        decode_response(&trailing, ID, ExpectedResponse::ReadDir),
        Err(DecodeError::TrailingBytes)
    );
    for packet in [status_packet(3), frame(105, ID, &0u32.to_be_bytes())] {
        for length in 0..packet.len() {
            assert!(
                decode_response(
                    &packet[..length],
                    ID,
                    if packet[4] == 101 {
                        ExpectedResponse::ReadDir
                    } else {
                        ExpectedResponse::Attributes
                    }
                )
                .is_err()
            );
        }
    }
}

#[test]
fn attacker_lengths_counts_and_extensions_are_bounded_before_allocation() {
    assert_eq!(
        decode_response(
            &((MAX_PACKET_BYTES + 1) as u32).to_be_bytes(),
            ID,
            ExpectedResponse::ReadDir
        ),
        Err(DecodeError::LimitExceeded)
    );
    assert_eq!(
        decode_response(
            &frame(104, ID, &((MAX_NAMES + 1) as u32).to_be_bytes()),
            ID,
            ExpectedResponse::ReadDir
        ),
        Err(DecodeError::LimitExceeded)
    );
    assert_eq!(
        decode_response(
            &frame(104, ID, &0u32.to_be_bytes()),
            ID,
            ExpectedResponse::ReadDir
        ),
        Err(DecodeError::UnexpectedResponse)
    );
    let mut payload = Vec::new();
    u32_bytes(&mut payload, 1);
    u32_bytes(&mut payload, u32::MAX);
    payload.resize(24, 0);
    assert_eq!(
        decode_response(&frame(104, ID, &payload), ID, ExpectedResponse::ReadDir),
        Err(DecodeError::LimitExceeded)
    );
    let mut attrs = Vec::new();
    u32_bytes(&mut attrs, 0x8000_0000);
    u32_bytes(&mut attrs, 33);
    assert_eq!(
        decode_response(&frame(105, ID, &attrs), ID, ExpectedResponse::Attributes),
        Err(DecodeError::LimitExceeded)
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
#[ignore = "manual parser-only synthetic benchmark; no performance gate"]
fn compare_batch_and_binary_parser_synthetic_throughput() {
    use std::{hint::black_box, time::Instant};
    use workspace_core::sftp::parse_listing;
    let names_fixture: Vec<_> = (0..1000)
        .map(|i| format!("report {i:04} tiếng Việt.txt"))
        .collect();
    let batch = names_fixture
        .iter()
        .map(|name| format!("-rw-r--r-- 1 u g 7 Jan 01 00:00 {name}\n"))
        .collect::<String>();
    let input: Vec<_> = names_fixture
        .iter()
        .map(|name| (name.as_bytes(), 0o100644))
        .collect();
    let binary = names(&input);
    let old = parse_listing(&batch, "/fixture").unwrap();
    let Response::Names(new) = decode_response(&binary, ID, ExpectedResponse::ReadDir).unwrap()
    else {
        panic!()
    };
    assert_eq!(old.len(), new.len());
    for (old, new) in old.iter().zip(&new) {
        assert_eq!(old.name.as_bytes(), new.name.bytes());
        assert_eq!(old.size, new.attributes.size.unwrap());
    }
    const ITERATIONS: usize = 300;
    let batch_start = Instant::now();
    for _ in 0..ITERATIONS {
        black_box(parse_listing(black_box(&batch), "/fixture").unwrap());
    }
    let batch_elapsed = batch_start.elapsed();
    let binary_start = Instant::now();
    for _ in 0..ITERATIONS {
        black_box(decode_response(black_box(&binary), ID, ExpectedResponse::ReadDir).unwrap());
    }
    let binary_elapsed = binary_start.elapsed();
    println!(
        "synthetic rows={} iterations={} batch_bytes={} binary_bytes={} batch_ms={:.3} binary_ms={:.3}",
        names_fixture.len(),
        ITERATIONS,
        batch.len(),
        binary.len(),
        batch_elapsed.as_secs_f64() * 1000.0,
        binary_elapsed.as_secs_f64() * 1000.0
    );
}
