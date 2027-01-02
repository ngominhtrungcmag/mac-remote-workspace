use workspace_core::backup::{
    BackupError, BackupHop, BackupMetadata, BackupPreferences, BackupProfile, Environment,
    Language, MAX_ARCHIVE_BYTES, MAX_PROFILES, Protocol, ReviewKind, Theme, open, preview_restore,
    read_archive, seal, write_archive,
};

const PASSWORD: &[u8] = b"synthetic fixture passphrase only";
const MARKER: &str = "fixture-private-profile-name";
fn profile(i: usize) -> BackupProfile {
    BackupProfile {
        id: format!("00000000-0000-4000-8000-{i:012x}"),
        name: format!("{MARKER}-{i}"),
        address: format!("host-{i}.example.test"),
        port: 22,
        protocol: Protocol::Ssh,
        environment: Environment::Development,
        tags: "folder:Fixture Group, fixture-tag".into(),
        favorite: i % 2 == 0,
        ssh_user: Some("fixture-user".into()),
        route: vec![
            BackupHop {
                host: "bastion.example.test".into(),
                port: 22,
                user: "fixture-operator".into(),
            },
            BackupHop {
                host: "relay.example.test".into(),
                port: 2222,
                user: "fixture-relay".into(),
            },
        ],
    }
}
fn metadata(count: usize) -> BackupMetadata {
    BackupMetadata::new(
        (0..count).map(profile).collect(),
        Some(BackupPreferences {
            theme: Theme::Dark,
            language: Language::Vietnamese,
        }),
    )
    .unwrap()
}

#[test]
fn roundtrip_100_profiles_and_metadata_only_conflict_review() {
    let incoming = metadata(100);
    let archive = seal(&incoming, PASSWORD).unwrap();
    for forbidden in [
        MARKER.as_bytes(),
        b"folder:Fixture Group",
        b"fixture-user",
        b"bastion.example.test",
        PASSWORD,
    ] {
        assert!(
            !archive
                .windows(forbidden.len())
                .any(|window| window == forbidden)
        );
    }
    assert_eq!(open(&archive, PASSWORD).unwrap(), incoming);
    let mut conflict = profile(1);
    conflict.name = "Changed fixture".into();
    let current = BackupMetadata::new(vec![profile(0), conflict, profile(500)], None).unwrap();
    let original = current.clone();
    let review = preview_restore(&archive, PASSWORD, &current).unwrap();
    assert_eq!(current, original);
    let summary = review.summary();
    assert_eq!(
        (
            summary.incoming,
            summary.new,
            summary.identical,
            summary.conflicts,
            summary.existing_not_in_backup
        ),
        (100, 98, 1, 1, 1)
    );
    assert!(summary.preferences_differ);
    let rows: Vec<_> = review.rows().collect();
    assert_eq!(rows[0].kind, ReviewKind::Identical);
    assert_eq!(rows[1].kind, ReviewKind::Conflict);
    assert_eq!(rows[2].kind, ReviewKind::New);
    assert_eq!(review.preferences().unwrap().language, Language::Vietnamese);
}

#[test]
fn fresh_salt_and_nonce_wrong_passphrase_and_authenticated_tamper_rejected() {
    let document = metadata(1);
    let first = seal(&document, PASSWORD).unwrap();
    let second = seal(&document, PASSWORD).unwrap();
    assert_ne!(&first[11..27], &second[11..27]); // random salt
    assert_ne!(&first[27..39], &second[27..39]); // random nonce
    assert_ne!(first, second);
    assert_eq!(
        open(&first, b"wrong synthetic passphrase").unwrap_err(),
        BackupError::AuthenticationFailed
    );
    for index in [11, 27, first.len() - 1] {
        // salt, nonce, AEAD tag
        let mut tampered = first.clone();
        tampered[index] ^= 1;
        assert_eq!(
            open(&tampered, PASSWORD).unwrap_err(),
            BackupError::AuthenticationFailed
        );
    }
}

#[test]
fn malformed_version_length_password_and_metadata_are_rejected_without_restore() {
    let document = metadata(1);
    assert_eq!(
        seal(&document, b"short").unwrap_err(),
        BackupError::InvalidPassword
    );
    let mut archive = seal(&document, PASSWORD).unwrap();
    for truncated in [0, 12, 42, archive.len() - 1] {
        assert!(open(&archive[..truncated], PASSWORD).is_err());
    }
    let mut trailing = archive.clone();
    trailing.push(0);
    assert_eq!(
        open(&trailing, PASSWORD).unwrap_err(),
        BackupError::InvalidArchive
    );
    archive[9] = 2;
    assert_eq!(
        open(&archive, PASSWORD).unwrap_err(),
        BackupError::UnsupportedVersion
    );
    assert_eq!(
        open(&vec![0; MAX_ARCHIVE_BYTES + 1], PASSWORD).unwrap_err(),
        BackupError::LimitExceeded
    );
    assert_eq!(
        BackupMetadata::new(vec![profile(1), profile(1)], None).unwrap_err(),
        BackupError::InvalidMetadata
    );
    let mut invalid = profile(1);
    invalid.route.push(invalid.route[0].clone());
    assert_eq!(
        BackupMetadata::new(vec![invalid], None).unwrap_err(),
        BackupError::InvalidMetadata
    );
    let mut invalid = profile(1);
    invalid.route.push(BackupHop {
        host: invalid.address.clone(),
        port: invalid.port,
        user: "fixture".into(),
    });
    assert_eq!(
        BackupMetadata::new(vec![invalid], None).unwrap_err(),
        BackupError::InvalidMetadata
    );
    let mut invalid = profile(1);
    invalid.protocol = Protocol::Rdp;
    assert_eq!(
        BackupMetadata::new(vec![invalid], None).unwrap_err(),
        BackupError::InvalidMetadata
    );
    assert_eq!(
        BackupMetadata::new((0..MAX_PROFILES + 1).map(profile).collect(), None).unwrap_err(),
        BackupError::LimitExceeded
    );
}

#[test]
fn ciphertext_only_file_write_no_clobber_and_bounded_read() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("fixture.mrwbackup");
    write_archive(&path, &metadata(1), PASSWORD).unwrap();
    let bytes = read_archive(&path).unwrap();
    assert!(
        !bytes
            .windows(MARKER.len())
            .any(|part| part == MARKER.as_bytes())
    );
    assert_eq!(
        write_archive(&path, &metadata(2), PASSWORD),
        Err(BackupError::DestinationExists)
    );
    assert_eq!(read_archive(&path).unwrap(), bytes);
    assert_eq!(directory.path().read_dir().unwrap().count(), 1);
    let oversized = directory.path().join("oversized");
    std::fs::File::create(&oversized)
        .unwrap()
        .set_len(MAX_ARCHIVE_BYTES as u64 + 1)
        .unwrap();
    assert_eq!(
        read_archive(&oversized).unwrap_err(),
        BackupError::LimitExceeded
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o077,
            0
        );
        let alias = directory.path().join("alias");
        symlink(&path, &alias).unwrap();
        assert_eq!(read_archive(&alias).unwrap_err(), BackupError::Storage);
    }
}

#[test]
fn serde_limits_profile_and_hop_counts_before_restore_review() {
    let sample = serde_json::to_value(metadata(1)).unwrap();
    let profile_value = sample["profiles"][0].clone();
    let oversized = serde_json::json!({
        "schema_version":1,
        "profiles": vec![profile_value.clone(); MAX_PROFILES+1],
        "preferences":null
    });
    assert!(serde_json::from_value::<BackupMetadata>(oversized).is_err());
    let mut profile_value = profile_value;
    let hop = profile_value["route"][0].clone();
    profile_value["route"] = serde_json::Value::Array(vec![hop; 9]);
    let oversized =
        serde_json::json!({"schema_version":1,"profiles":[profile_value],"preferences":null});
    assert!(serde_json::from_value::<BackupMetadata>(oversized).is_err());
}
