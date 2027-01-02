use std::collections::BTreeSet;
use workspace_core::workspaces::{
    Catalog, Change, Direction, Membership, ProfileId, ProfileMove, ViewFilter, WorkspaceId,
};

fn profiles() -> (ProfileId, ProfileId, BTreeSet<ProfileId>) {
    let a = ProfileId::parse("11111111-1111-4111-8111-111111111111").unwrap();
    let b = ProfileId::parse("22222222-2222-4222-8222-222222222222").unwrap();
    (a.clone(), b.clone(), BTreeSet::from([a, b]))
}

fn with_workspaces() -> (Catalog, WorkspaceId, WorkspaceId) {
    let mut catalog = Catalog::default();
    catalog
        .apply(Change::Create("Customer A".into()), &BTreeSet::new())
        .unwrap();
    catalog
        .apply(Change::Create("Customer B".into()), &BTreeSet::new())
        .unwrap();
    let a = catalog.workspaces()[0].id;
    let b = catalog.workspaces()[1].id;
    (catalog, a, b)
}

#[test]
fn stable_ids_survive_rename_reorder_archive_and_restore_without_moving_profiles() {
    let (mut catalog, a, b) = with_workspaces();
    let (profile, _, inventory) = profiles();
    catalog
        .apply(
            Change::MoveProfiles {
                profiles: vec![ProfileMove {
                    profile: profile.clone(),
                    expected: None,
                }],
                destination: Some(a),
            },
            &inventory,
        )
        .unwrap();
    catalog
        .apply(Change::Rename(a, "Project Alpha".into()), &inventory)
        .unwrap();
    catalog
        .apply(Change::Reorder(a, Direction::Later), &inventory)
        .unwrap();
    catalog.apply(Change::Select(Some(a)), &inventory).unwrap();
    catalog.apply(Change::Archive(a, true), &inventory).unwrap();

    assert_eq!(
        catalog
            .workspaces()
            .iter()
            .map(|workspace| workspace.id)
            .collect::<Vec<_>>(),
        [b, a]
    );
    assert_eq!(catalog.selected(), None);
    assert_eq!(catalog.membership(&profile), Some(a));
    assert!(catalog.workspace(a).unwrap().archived);
    assert!(catalog.apply(Change::Select(Some(a)), &inventory).is_err());
    catalog
        .apply(Change::Archive(a, false), &inventory)
        .unwrap();
    catalog.apply(Change::Select(Some(a)), &inventory).unwrap();

    assert_eq!(Catalog::restore(catalog.snapshot()).unwrap(), catalog);
    assert_eq!(catalog.membership(&profile), Some(a));
}

#[test]
fn membership_batch_uses_exact_profile_identity_and_all_or_nothing_review() {
    let (mut catalog, a, b) = with_workspaces();
    let (p, q, inventory) = profiles();
    let move_pair = |previous, destination| Change::MoveProfiles {
        profiles: vec![
            ProfileMove {
                profile: p.clone(),
                expected: previous,
            },
            ProfileMove {
                profile: q.clone(),
                expected: previous,
            },
        ],
        destination,
    };
    catalog.apply(move_pair(None, Some(a)), &inventory).unwrap();
    let original = catalog.clone();
    assert!(catalog.apply(move_pair(None, Some(b)), &inventory).is_err());
    assert!(
        catalog
            .apply(move_pair(Some(a), Some(b)), &BTreeSet::from([p.clone()]))
            .is_err()
    );
    assert_eq!(catalog, original);

    catalog
        .apply(move_pair(Some(a), Some(b)), &inventory)
        .unwrap();
    assert_eq!(catalog.membership(&p), Some(b));
    assert_eq!(catalog.membership(&q), Some(b));

    catalog.apply(Change::Archive(a, true), &inventory).unwrap();
    let original = catalog.clone();
    assert!(
        catalog
            .apply(move_pair(Some(b), Some(a)), &inventory)
            .is_err()
    );
    assert_eq!(catalog, original);
    catalog.apply(move_pair(Some(b), None), &inventory).unwrap();
    assert_eq!(catalog.membership(&p), None);
    assert_eq!(catalog.membership(&q), None);
}

#[test]
fn removed_profile_references_remain_visible_and_only_explicitly_removed() {
    let (mut catalog, a, _) = with_workspaces();
    let (p, q, inventory) = profiles();
    catalog
        .apply(
            Change::MoveProfiles {
                profiles: vec![ProfileMove {
                    profile: p.clone(),
                    expected: None,
                }],
                destination: Some(a),
            },
            &inventory,
        )
        .unwrap();
    let remaining = BTreeSet::from([q]);
    let missing = catalog.missing_profiles(&remaining);
    assert_eq!(
        missing,
        vec![ProfileMove {
            profile: p.clone(),
            expected: Some(a)
        }]
    );
    assert!(
        catalog
            .apply(Change::RemoveMissing(missing.clone()), &inventory)
            .is_err()
    );
    assert_eq!(catalog.membership(&p), Some(a));
    catalog = Catalog::restore(catalog.snapshot()).unwrap();
    assert_eq!(catalog.membership(&p), Some(a));
    catalog
        .apply(Change::RemoveMissing(missing), &remaining)
        .unwrap();
    assert_eq!(catalog.membership(&p), None);
}

#[test]
fn switching_only_changes_metadata_and_filters_round_trip() {
    let (mut catalog, a, _) = with_workspaces();
    let (p, _, inventory) = profiles();
    // No default membership assignment for existing inventory at first migration.
    assert_eq!(catalog.membership(&p), None);
    let filter = ViewFilter {
        query: "client test".into(),
        favorites_only: true,
        members_only: true,
    };
    catalog
        .apply(Change::SetFilter(a, filter.clone()), &inventory)
        .unwrap();
    let before = catalog.snapshot();
    catalog.apply(Change::Select(Some(a)), &inventory).unwrap();
    let after = catalog.snapshot();
    assert_eq!(after.workspaces, before.workspaces);
    assert_eq!(after.memberships, before.memberships);
    assert_eq!(after.selected, Some(a));
    assert_eq!(
        Catalog::restore(after)
            .unwrap()
            .workspace(a)
            .unwrap()
            .filter,
        filter
    );
}

#[test]
fn rejects_duplicate_names_noncanonical_ids_invalid_filters_and_invalid_snapshots() {
    let (mut catalog, a, b) = with_workspaces();
    let no_inventory = BTreeSet::new();
    let original = catalog.clone();
    assert!(
        catalog
            .apply(Change::Rename(b, " customer a ".into()), &no_inventory)
            .is_err()
    );
    assert!(
        catalog
            .apply(Change::Create("unsafe\nname".into()), &no_inventory)
            .is_err()
    );
    assert!(
        catalog
            .apply(
                Change::SetFilter(
                    a,
                    ViewFilter {
                        query: "x".repeat(121),
                        ..Default::default()
                    }
                ),
                &no_inventory
            )
            .is_err()
    );
    assert_eq!(catalog, original);
    assert!(ProfileId::parse("host.example.test").is_err());
    assert!(ProfileId::parse("ABCDEF12-1111-4111-8111-111111111111").is_err());

    let mut invalid = catalog.snapshot();
    invalid.workspaces[1].id = a;
    assert!(Catalog::restore(invalid).is_err());
    let mut invalid = catalog.snapshot();
    invalid.next_id = a.value();
    assert!(Catalog::restore(invalid).is_err());
    let mut invalid = catalog.snapshot();
    invalid.memberships.push(Membership {
        profile: profiles().0,
        workspace: WorkspaceId::from_value(42).unwrap(),
    });
    assert!(Catalog::restore(invalid).is_err());
}
