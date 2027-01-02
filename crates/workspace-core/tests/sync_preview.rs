use workspace_core::{
    backup::{
        BackupError, BackupMetadata, BackupPreferences, BackupProfile, Environment, Language,
        Protocol, Theme, open, seal,
    },
    sync_preview::{Choice, MergeKind, ReviewTarget, SyncError, preview},
};
const PASSWORD: &[u8] = b"synthetic offline sync fixture only";

fn profile(i: usize) -> BackupProfile {
    BackupProfile {
        id: format!("00000000-0000-4000-8000-{i:012x}"),
        name: format!("Fixture {i}"),
        address: format!("host-{i}.example.test"),
        port: 22,
        protocol: Protocol::Ssh,
        environment: Environment::Development,
        tags: String::new(),
        favorite: false,
        ssh_user: Some("fixture".into()),
        route: vec![],
    }
}
fn snapshot(profiles: Vec<BackupProfile>, theme: Theme) -> BackupMetadata {
    BackupMetadata::new(
        profiles,
        Some(BackupPreferences {
            theme,
            language: Language::English,
        }),
    )
    .unwrap()
}
fn choice(i: usize, selection: Choice) -> (ReviewTarget, Choice) {
    (ReviewTarget::Profile(profile(i).id), selection)
}
fn error<T>(result: Result<T, SyncError>, expected: SyncError) {
    assert_eq!(result.err(), Some(expected));
}

#[test]
fn disjoint_offline_edits_converge_by_stable_id_without_mutation() {
    let base = snapshot((0..100).map(profile).collect(), Theme::System);
    let mut left = base.profiles().to_vec();
    let mut right = left.clone();
    left[0].name = "Left edited".into();
    right[99].favorite = true;
    left.reverse(); // order is not record identity
    let left = snapshot(left, Theme::Dark);
    let right = snapshot(right, Theme::System);
    let original_left = left.clone();
    let original_right = right.clone();
    let base_archive = seal(&base, PASSWORD).unwrap();
    let left_archive = seal(&left, PASSWORD).unwrap();
    let right_archive = seal(&right, PASSWORD).unwrap();
    let a = preview(&base_archive, &right_archive, PASSWORD, &left).unwrap();
    let b = preview(&base_archive, &left_archive, PASSWORD, &right).unwrap();
    let rows = a.rows();
    assert_eq!(rows.len(), 100);
    assert_eq!(rows[0].kind, MergeKind::LocalChanged);
    assert_eq!(rows[99].kind, MergeKind::IncomingChanged);
    let a = a.review(&base_archive, &right_archive, &left, &[]).unwrap();
    let b = b.review(&base_archive, &left_archive, &right, &[]).unwrap();
    assert_eq!(a.candidate(), b.candidate());
    assert_eq!(a.candidate().profiles()[0].name, "Left edited");
    assert!(a.candidate().profiles()[99].favorite);
    assert_eq!(a.candidate().preferences().unwrap().theme, Theme::Dark);
    assert_eq!(left, original_left);
    assert_eq!(right, original_right);
    let (candidate, rollback) = a.export_archives(&left, PASSWORD).unwrap();
    assert_eq!(open(&candidate, PASSWORD).unwrap(), *a.candidate());
    let previous = open(&rollback, PASSWORD).unwrap();
    assert_eq!(previous.profiles().len(), 100);
    assert_eq!(previous.profiles()[0].name, "Left edited");
    assert!(!previous.profiles()[99].favorite);
    assert_ne!(candidate, rollback);
}

#[test]
fn concurrent_edits_deletions_and_preferences_never_silently_win() {
    let base = snapshot((0..5).map(profile).collect(), Theme::System);
    let mut left = base.profiles().to_vec();
    let mut right = left.clone();
    left[0].address = "left.example.test".into();
    right[0].ssh_user = Some("right".into());
    left.remove(1); // local removed, incoming edited
    right[1].favorite = true;
    right.remove(2); // unchanged local, incoming deleted
    left[2].favorite = true; // id 3: local edited, incoming deleted
    right.retain(|p| p.id != profile(3).id);
    let left = snapshot(left, Theme::Dark);
    let right = snapshot(right, Theme::Light);
    let base_archive = seal(&base, PASSWORD).unwrap();
    let right_archive = seal(&right, PASSWORD).unwrap();
    let review = preview(&base_archive, &right_archive, PASSWORD, &left).unwrap();
    let rows = review.rows();
    assert_eq!(
        rows.iter().map(|r| r.kind).collect::<Vec<_>>(),
        [
            MergeKind::Conflict,
            MergeKind::Conflict,
            MergeKind::IncomingDeletion,
            MergeKind::Conflict,
            MergeKind::Unchanged,
        ]
    );
    assert_eq!(review.preferences().kind, MergeKind::Conflict);
    error(
        review.review(&base_archive, &right_archive, &left, &[]),
        SyncError::MissingChoice,
    );
    let choices = [
        choice(0, Choice::UseIncoming),
        choice(1, Choice::KeepLocal),
        choice(2, Choice::UseIncoming),
        choice(3, Choice::KeepLocal),
        (ReviewTarget::Preferences, Choice::KeepLocal),
    ];
    let merged = review
        .review(&base_archive, &right_archive, &left, &choices)
        .unwrap();
    assert_eq!(merged.candidate().profiles()[0].address, profile(0).address);
    assert_eq!(
        merged.candidate().profiles()[0].ssh_user.as_deref(),
        Some("right")
    );
    assert_eq!(merged.removed_ids(), [profile(1).id, profile(2).id]);
    assert_eq!(merged.candidate().profiles().len(), 3);
    assert!(merged.candidate().profiles()[1].favorite);
    assert_eq!(merged.candidate().preferences().unwrap().theme, Theme::Dark);
    let mut duplicate = choices.to_vec();
    duplicate.push(choices[0].clone());
    error(
        review.review(&base_archive, &right_archive, &left, &duplicate),
        SyncError::DuplicateChoice,
    );
    let mut unexpected = choices.to_vec();
    unexpected.push(choice(4, Choice::UseIncoming));
    error(
        review.review(&base_archive, &right_archive, &left, &unexpected),
        SyncError::UnexpectedChoice,
    );
    assert_eq!(left.profiles().len(), 4);
    assert_eq!(right.profiles().len(), 3);
}

#[test]
fn malformed_archives_stale_reviews_and_wrong_keys_fail_closed() {
    let base = snapshot(vec![profile(0)], Theme::System);
    let base_archive = seal(&base, PASSWORD).unwrap();
    let right = snapshot(vec![profile(0), profile(1)], Theme::System);
    let right_archive = seal(&right, PASSWORD).unwrap();
    let review = preview(&base_archive, &right_archive, PASSWORD, &base).unwrap();
    let mut tampered = right_archive.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 1;
    error(
        preview(&base_archive, &tampered, PASSWORD, &base),
        SyncError::Backup(BackupError::AuthenticationFailed),
    );
    let mut version = right_archive.clone();
    version[9] = 99;
    error(
        preview(&base_archive, &version, PASSWORD, &base),
        SyncError::Backup(BackupError::UnsupportedVersion),
    );
    error(
        preview(
            &base_archive,
            &right_archive,
            b"synthetic wrong passphrase",
            &base,
        ),
        SyncError::Backup(BackupError::AuthenticationFailed),
    );
    error(
        review.review(&base_archive, &tampered, &base, &[]),
        SyncError::StaleReview,
    );
    error(
        review.review(&base_archive, &right_archive, &right, &[]),
        SyncError::StaleReview,
    );
    let result = review
        .review(&base_archive, &right_archive, &base, &[])
        .unwrap();
    error(
        result.export_archives(&right, PASSWORD),
        SyncError::StaleReview,
    );
    assert_eq!(base.profiles().len(), 1);
}

#[test]
fn simultaneous_delete_and_same_new_record_converge() {
    let base = snapshot(vec![profile(0)], Theme::System);
    let both = snapshot(vec![profile(1)], Theme::System);
    let base_archive = seal(&base, PASSWORD).unwrap();
    let both_archive = seal(&both, PASSWORD).unwrap();
    let review = preview(&base_archive, &both_archive, PASSWORD, &both).unwrap();
    assert!(review.rows().iter().all(|r| r.kind == MergeKind::Converged));
    let result = review
        .review(&base_archive, &both_archive, &both, &[])
        .unwrap();
    assert_eq!(result.candidate(), &both);
    assert_eq!(result.removed_ids(), [profile(0).id]);
}

#[test]
fn divergent_add_same_id_requires_selection_and_union_is_bounded() {
    let base = snapshot(vec![], Theme::System);
    let left = snapshot(vec![profile(0)], Theme::System);
    let mut edited = profile(0);
    edited.name = "Independent addition".into();
    let right = snapshot(vec![edited], Theme::System);
    let base_archive = seal(&base, PASSWORD).unwrap();
    let right_archive = seal(&right, PASSWORD).unwrap();
    let review = preview(&base_archive, &right_archive, PASSWORD, &left).unwrap();
    assert_eq!(review.rows()[0].kind, MergeKind::Conflict);
    error(
        review.review(&base_archive, &right_archive, &left, &[]),
        SyncError::MissingChoice,
    );
    let reviewed = review
        .review(
            &base_archive,
            &right_archive,
            &left,
            &[choice(0, Choice::KeepLocal)],
        )
        .unwrap();
    assert_eq!(reviewed.candidate(), &left);
    let resealed = seal(&right, PASSWORD).unwrap();
    error(
        review.review(
            &base_archive,
            &resealed,
            &left,
            &[choice(0, Choice::KeepLocal)],
        ),
        SyncError::StaleReview,
    );

    let limit = workspace_core::backup::MAX_PROFILES;
    let full = snapshot((0..limit).map(profile).collect(), Theme::System);
    let extra = snapshot(vec![profile(limit)], Theme::System);
    let extra_archive = seal(&extra, PASSWORD).unwrap();
    let review = preview(&base_archive, &extra_archive, PASSWORD, &full).unwrap();
    error(
        review.review(&base_archive, &extra_archive, &full, &[]),
        SyncError::Backup(BackupError::LimitExceeded),
    );
    assert_eq!(full.profiles().len(), limit);
}
