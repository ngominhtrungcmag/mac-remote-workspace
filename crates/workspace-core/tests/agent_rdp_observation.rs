use std::{
    num::NonZeroU64,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
use workspace_core::{
    ai::{
        delegation::{Environment, TargetBinding},
        rdp_observation::{
            Boundary, Budget, Challenge, Consent, Dimensions, Error, Event, FixtureFrame,
            FrameMeta, Observation, Privacy, Rect, ScreenState, Selection, Status, Surface,
        },
    },
    rdp::{CertificateFingerprint, CertificateTrust, MAX_FRAME_DIMENSION},
};

fn id(n: u64) -> NonZeroU64 {
    NonZeroU64::new(n).unwrap()
}
fn target() -> TargetBinding {
    TargetBinding {
        workspace: id(1),
        host: id(2),
        profile: id(3),
        account: id(4),
        route_generation: id(5),
        session: id(6),
        connection_generation: id(7),
        binding_generation: id(8),
        environment: Environment::Test,
    }
}
fn rect(x: u32, y: u32, w: u32, h: u32) -> Rect {
    Rect::new(x, y, w, h).unwrap()
}
fn meta(now: Instant) -> FrameMeta {
    FrameMeta {
        target: target(),
        peer: CertificateTrust::Trusted {
            fingerprint: CertificateFingerprint([1; 32]),
        },
        surface: Surface {
            id: id(9),
            generation: id(10),
            foreground_generation: id(11),
        },
        sequence: id(12),
        dimensions: Dimensions::new(4, 4).unwrap(),
        state: ScreenState::HarmlessSample,
        visible: true,
        captured_at: now,
    }
}
fn budget() -> Budget {
    Budget {
        duration: Duration::from_secs(60),
        observations: 4,
        output_bytes: 1024,
    }
}
fn policy(m: &FrameMeta, now: Instant) -> Consent {
    Consent::new(id(21), m, Boundary::SyntheticFixture, budget(), now).unwrap()
}
const PRIVATE: [u8; 4] = [199, 198, 197, 0];
fn private_region() -> Rect {
    rect(2, 0, 2, 3)
}
fn data() -> Vec<u8> {
    let mut rgba = Vec::new();
    for y in 0..4 {
        for x in 0..4 {
            let pixel = if x >= 2 && y < 3 {
                PRIVATE
            } else {
                [(y * 4 + x) as u8, 7, 8, 255]
            };
            rgba.extend_from_slice(&pixel);
        }
    }
    rgba
}
fn fixture(m: &FrameMeta) -> FixtureFrame {
    FixtureFrame::new(
        m.clone(),
        &data(),
        Privacy::ReviewedSample {
            private_regions: vec![private_region()],
        },
    )
    .unwrap()
}
fn selection() -> Selection {
    Selection::new(rect(1, 1, 2, 2), vec![rect(2, 1, 1, 2)]).unwrap()
}
fn prepared(p: &mut Consent, m: &FrameMeta, f: &FixtureFrame, now: Instant) -> Challenge {
    let c = p
        .propose(m, f, selection(), now, &AtomicBool::new(false))
        .unwrap();
    p.decide(m, &c, true, now, &AtomicBool::new(false)).unwrap();
    c
}
fn observed(p: &mut Consent, m: &FrameMeta, f: &FixtureFrame, now: Instant) -> Observation {
    let c = prepared(p, m, f, now);
    p.observe(m, f, &c, now, &AtomicBool::new(false)).unwrap()
}

#[test]
fn approved_crop_masks_actual_all_channels_and_excludes_unselected_pixels() {
    let now = Instant::now();
    let m = meta(now);
    let f = fixture(&m);
    let mut p = policy(&m, now);
    let c = p
        .propose(&m, &f, selection(), now, &AtomicBool::new(false))
        .unwrap();
    assert_eq!(c.frame(), &m);
    assert_eq!(c.selection().region(), rect(1, 1, 2, 2));
    assert_eq!(c.reserved_bytes(), 16 + 128);
    assert_eq!(
        p.observe(&m, &f, &c, now, &AtomicBool::new(false)).err(),
        Some(Error::ApprovalRequired)
    );
    p.decide(&m, &c, true, now, &AtomicBool::new(false))
        .unwrap();
    let o = p.observe(&m, &f, &c, now, &AtomicBool::new(false)).unwrap();
    assert_eq!(o.run(), id(21));
    assert_eq!(o.target(), target());
    assert_eq!(o.frame_sequence(), id(12));
    assert_eq!(o.region(), rect(1, 1, 2, 2));
    assert_eq!(
        o.local_preview_rgba(),
        &[5, 7, 8, 255, 0, 0, 0, 255, 9, 7, 8, 255, 0, 0, 0, 255]
    );
    assert!(
        !o.local_preview_rgba()
            .windows(4)
            .any(|bytes| bytes == PRIVATE)
    );
    assert_eq!(o.masked_pixels(), 2);
    assert_eq!(o.charged_bytes(), 144);
    assert_eq!(p.remaining(), (3, 1024 - 144));
    assert!(p.audit().any(|e| *e
        == Event::Observed {
            charged_bytes: 144,
            masked_pixels: 2
        }));
    assert_eq!(
        p.observe(&m, &f, &c, now, &AtomicBool::new(false)).err(),
        Some(Error::NoPending)
    );
    assert_eq!(
        p.propose(&m, &f, selection(), now, &AtomicBool::new(false))
            .err(),
        Some(Error::Replay)
    );
}

#[test]
fn unknown_privacy_and_missing_mask_deny_while_private_outside_selection_is_not_read() {
    let now = Instant::now();
    let m = meta(now);
    let mut p = policy(&m, now);
    let f = FixtureFrame::new(m.clone(), &data(), Privacy::Unknown).unwrap();
    assert_eq!(
        p.propose(&m, &f, selection(), now, &AtomicBool::new(false))
            .err(),
        Some(Error::UnknownPrivacy)
    );
    let f = fixture(&m);
    let mut p = policy(&m, now);
    let not_masked = Selection::new(rect(1, 1, 2, 2), vec![rect(2, 1, 1, 1)]).unwrap();
    assert_eq!(
        p.propose(&m, &f, not_masked, now, &AtomicBool::new(false))
            .err(),
        Some(Error::UnmaskedPrivateRegion)
    );
    let mut p = policy(&m, now);
    let safe_region = Selection::new(rect(0, 0, 2, 2), Vec::new()).unwrap();
    let c = p
        .propose(&m, &f, safe_region, now, &AtomicBool::new(false))
        .unwrap();
    p.decide(&m, &c, true, now, &AtomicBool::new(false))
        .unwrap();
    let o = p.observe(&m, &f, &c, now, &AtomicBool::new(false)).unwrap();
    assert_eq!(o.masked_pixels(), 0);
    assert!(
        !o.local_preview_rgba()
            .windows(4)
            .any(|bytes| bytes == PRIVATE)
    );
}

#[test]
fn every_target_field_and_surface_context_generation_is_exact_even_same_peer_and_geometry() {
    let now = Instant::now();
    let m = meta(now);
    let f = fixture(&m);
    let t = m.target;
    for foreign in [
        TargetBinding {
            workspace: id(99),
            ..t
        },
        TargetBinding { host: id(99), ..t },
        TargetBinding {
            profile: id(99),
            ..t
        },
        TargetBinding {
            account: id(99),
            ..t
        },
        TargetBinding {
            route_generation: id(99),
            ..t
        },
        TargetBinding {
            session: id(99),
            ..t
        },
        TargetBinding {
            connection_generation: id(99),
            ..t
        },
        TargetBinding {
            binding_generation: id(99),
            ..t
        },
        TargetBinding {
            environment: Environment::Development,
            ..t
        },
    ] {
        let mut p = policy(&m, now);
        let c = prepared(&mut p, &m, &f, now);
        // Identical visible/display metadata, frame and certificate cannot
        // authorize a different inventory host or account/session.
        let changed = FrameMeta {
            target: foreign,
            ..m.clone()
        };
        assert_eq!(
            p.observe(&changed, &f, &c, now, &AtomicBool::new(false))
                .err(),
            Some(Error::TargetChanged)
        );
        assert_eq!(p.status(), Status::Revoked);
    }
    for surface in [
        Surface {
            id: id(99),
            ..m.surface
        },
        Surface {
            generation: id(99),
            ..m.surface
        },
        Surface {
            foreground_generation: id(99),
            ..m.surface
        },
    ] {
        let mut p = policy(&m, now);
        let c = prepared(&mut p, &m, &f, now);
        assert_eq!(
            p.observe(
                &FrameMeta {
                    surface,
                    ..m.clone()
                },
                &f,
                &c,
                now,
                &AtomicBool::new(false)
            )
            .err(),
            Some(Error::TargetChanged)
        );
    }
    let mut p = policy(&m, now);
    let c = prepared(&mut p, &m, &f, now);
    assert_eq!(
        p.observe(
            &FrameMeta {
                dimensions: Dimensions::new(5, 4).unwrap(),
                ..m.clone()
            },
            &f,
            &c,
            now,
            &AtomicBool::new(false)
        )
        .err(),
        Some(Error::TargetChanged)
    );
}

#[test]
fn native_unqualified_and_non_fixture_environments_never_observe() {
    let now = Instant::now();
    let m = meta(now);
    assert_eq!(
        Consent::new(id(1), &m, Boundary::NativeUnqualified, budget(), now).err(),
        Some(Error::UnqualifiedBoundary)
    );
    for environment in [
        Environment::Production,
        Environment::Staging,
        Environment::Unknown,
    ] {
        let m = FrameMeta {
            target: TargetBinding {
                environment,
                ..target()
            },
            ..m.clone()
        };
        assert_eq!(
            Consent::new(id(1), &m, Boundary::SyntheticFixture, budget(), now).err(),
            Some(Error::UnsupportedEnvironment)
        );
    }
}

#[test]
fn login_locked_permission_ambiguous_unknown_disconnect_and_hidden_views_stop_consent() {
    let now = Instant::now();
    let m = meta(now);
    let f = fixture(&m);
    for state in [
        ScreenState::Login,
        ScreenState::Locked,
        ScreenState::PermissionPrompt,
        ScreenState::AmbiguousDialog,
        ScreenState::Unknown,
        ScreenState::Disconnected,
    ] {
        let changed = FrameMeta { state, ..m.clone() };
        assert_eq!(
            Consent::new(id(1), &changed, Boundary::SyntheticFixture, budget(), now).err(),
            Some(Error::UnsafeContext)
        );
        let mut p = policy(&m, now);
        let c = prepared(&mut p, &m, &f, now);
        assert_eq!(
            p.observe(&changed, &f, &c, now, &AtomicBool::new(false))
                .err(),
            Some(Error::UnsafeContext)
        );
        assert_eq!(p.status(), Status::Revoked);
    }
    let mut p = policy(&m, now);
    let c = prepared(&mut p, &m, &f, now);
    assert_eq!(
        p.observe(
            &FrameMeta {
                visible: false,
                ..m.clone()
            },
            &f,
            &c,
            now,
            &AtomicBool::new(false)
        )
        .err(),
        Some(Error::UnsafeContext)
    );
}

#[test]
fn unknown_mismatched_or_changed_trusted_certificate_stops() {
    let now = Instant::now();
    let m = meta(now);
    let f = fixture(&m);
    let one = CertificateFingerprint([1; 32]);
    let two = CertificateFingerprint([2; 32]);
    for peer in [
        CertificateTrust::Unknown { observed: two },
        CertificateTrust::Mismatch {
            expected: one,
            observed: two,
        },
        CertificateTrust::Trusted { fingerprint: two },
    ] {
        let mut p = policy(&m, now);
        let c = prepared(&mut p, &m, &f, now);
        let expected = if peer.allows_connection() {
            Error::TargetChanged
        } else {
            Error::UntrustedPeer
        };
        assert_eq!(
            p.observe(
                &FrameMeta { peer, ..m.clone() },
                &f,
                &c,
                now,
                &AtomicBool::new(false)
            )
            .err(),
            Some(expected)
        );
        assert_eq!(p.status(), Status::Revoked);
    }
}

#[test]
fn stale_frame_sequence_replacement_bytes_or_redaction_metadata_never_reuse_approval() {
    let now = Instant::now();
    let m = meta(now);
    let f = fixture(&m);
    let mut p = policy(&m, now);
    let c = p
        .propose(&m, &f, selection(), now, &AtomicBool::new(false))
        .unwrap();
    let new = FrameMeta {
        sequence: id(13),
        ..m.clone()
    };
    assert_eq!(
        p.decide(&new, &c, true, now, &AtomicBool::new(false)).err(),
        Some(Error::StaleFrame)
    );
    assert_eq!(p.status(), Status::Revoked);
    for changed in [
        FixtureFrame::new(
            m.clone(),
            &[1; 64],
            Privacy::ReviewedSample {
                private_regions: vec![private_region()],
            },
        )
        .unwrap(),
        FixtureFrame::new(
            m.clone(),
            &data(),
            Privacy::ReviewedSample {
                private_regions: Vec::new(),
            },
        )
        .unwrap(),
    ] {
        let mut p = policy(&m, now);
        let c = prepared(&mut p, &m, &f, now);
        assert_eq!(
            p.observe(&m, &changed, &c, now, &AtomicBool::new(false))
                .err(),
            Some(Error::ForeignFixture)
        );
        assert_eq!(p.status(), Status::Revoked);
    }
}

#[test]
fn challenge_for_another_run_or_denied_frame_cannot_approve() {
    let now = Instant::now();
    let m = meta(now);
    let f = fixture(&m);
    let mut p = policy(&m, now);
    let c = p
        .propose(&m, &f, selection(), now, &AtomicBool::new(false))
        .unwrap();
    let mut foreign = Consent::new(id(99), &m, Boundary::SyntheticFixture, budget(), now).unwrap();
    let _ = foreign
        .propose(&m, &f, selection(), now, &AtomicBool::new(false))
        .unwrap();
    assert_eq!(
        foreign
            .decide(&m, &c, true, now, &AtomicBool::new(false))
            .err(),
        Some(Error::StaleReview)
    );
    assert_eq!(foreign.status(), Status::Revoked);
    assert_eq!(
        p.decide(&m, &c, false, now, &AtomicBool::new(false)).err(),
        Some(Error::UserDenied)
    );
    assert_eq!(
        p.decide(&m, &c, true, now, &AtomicBool::new(false)).err(),
        Some(Error::NoPending)
    );
    assert_eq!(
        p.propose(&m, &f, selection(), now, &AtomicBool::new(false))
            .err(),
        Some(Error::Replay)
    );
    let next = FrameMeta {
        sequence: id(13),
        ..m.clone()
    };
    let n = fixture(&next);
    let o = observed(&mut p, &next, &n, now);
    assert_eq!(o.frame_sequence(), id(13));
}

#[test]
fn stale_frame_approval_clock_and_absolute_expiration_are_independent() {
    let now = Instant::now();
    let m = meta(now);
    let f = fixture(&m);
    let mut p = policy(&m, now);
    let c = prepared(&mut p, &m, &f, now);
    assert_eq!(
        p.observe(
            &m,
            &f,
            &c,
            now + Duration::from_secs(5),
            &AtomicBool::new(false)
        )
        .err(),
        Some(Error::ApprovalExpired)
    );
    let mut p = policy(&m, now);
    let c = p
        .propose(&m, &f, selection(), now, &AtomicBool::new(false))
        .unwrap();
    assert_eq!(
        p.decide(
            &m,
            &c,
            true,
            now + Duration::from_secs(15),
            &AtomicBool::new(false)
        )
        .err(),
        Some(Error::StaleFrame)
    );
    let mut p = policy(&m, now);
    let c = prepared(&mut p, &m, &f, now);
    assert_eq!(
        p.observe(
            &m,
            &f,
            &c,
            now - Duration::from_millis(1),
            &AtomicBool::new(false)
        )
        .err(),
        Some(Error::ClockInvalid)
    );
    let mut p = Consent::new(
        id(21),
        &m,
        Boundary::SyntheticFixture,
        Budget {
            duration: Duration::from_secs(1),
            ..budget()
        },
        now,
    )
    .unwrap();
    let c = prepared(&mut p, &m, &f, now);
    assert_eq!(
        p.observe(
            &m,
            &f,
            &c,
            now + Duration::from_secs(1),
            &AtomicBool::new(false)
        )
        .err(),
        Some(Error::Expired)
    );
    assert_eq!(p.status(), Status::Expired);
    assert_eq!(
        Consent::new(
            id(1),
            &FrameMeta {
                captured_at: now + Duration::from_secs(1),
                ..m
            },
            Boundary::SyntheticFixture,
            budget(),
            now
        )
        .err(),
        Some(Error::StaleFrame)
    );
}

#[test]
fn manual_takeover_revocation_and_cancel_leave_no_observation_or_reusable_review() {
    let now = Instant::now();
    let m = meta(now);
    let f = fixture(&m);
    for stop in [Status::Cancelled, Status::Revoked, Status::TakenOver] {
        let mut p = policy(&m, now);
        let c = prepared(&mut p, &m, &f, now);
        match stop {
            Status::Cancelled => p.cancel(),
            Status::Revoked => p.revoke(),
            Status::TakenOver => p.manual_takeover(),
            _ => unreachable!(),
        }
        assert_eq!(
            p.observe(&m, &f, &c, now, &AtomicBool::new(false)).err(),
            Some(Error::Inactive)
        );
        assert_eq!(p.status(), stop);
        assert!(!p.audit().any(|e| matches!(e, Event::Observed { .. })));
    }
    let mut p = policy(&m, now);
    let c = prepared(&mut p, &m, &f, now);
    assert_eq!(
        p.observe(&m, &f, &c, now, &AtomicBool::new(true)).err(),
        Some(Error::Cancelled)
    );
    assert_eq!(p.status(), Status::Cancelled);
    assert_eq!(
        p.observe(&m, &f, &c, now, &AtomicBool::new(false)).err(),
        Some(Error::Inactive)
    );
}

#[test]
fn rectangle_buffer_mask_and_data_budget_bounds_are_enforced_before_copy() {
    let now = Instant::now();
    let m = meta(now);
    let f = fixture(&m);
    assert_eq!(
        Rect::new(u32::MAX, 0, 1, 1).err(),
        Some(Error::InvalidGeometry)
    );
    assert_eq!(Rect::new(0, 0, 0, 1).err(), Some(Error::InvalidGeometry));
    assert_eq!(
        Rect::new(MAX_FRAME_DIMENSION, 0, 1, 1).err(),
        Some(Error::InvalidGeometry)
    );
    assert_eq!(
        FixtureFrame::new(
            FrameMeta {
                dimensions: Dimensions::new(1024, 1024).unwrap(),
                ..m.clone()
            },
            &[],
            Privacy::Unknown
        )
        .err(),
        Some(Error::TooLarge)
    );
    assert_eq!(
        FixtureFrame::new(m.clone(), &[0; 63], Privacy::Unknown).err(),
        Some(Error::InvalidGeometry)
    );
    assert_eq!(
        FixtureFrame::new(
            m.clone(),
            &data(),
            Privacy::ReviewedSample {
                private_regions: vec![rect(3, 3, 2, 2)]
            }
        )
        .err(),
        Some(Error::InvalidMask)
    );
    assert_eq!(
        Selection::new(rect(0, 0, 129, 129), vec![]).err(),
        Some(Error::TooLarge)
    );
    assert_eq!(
        Selection::new(rect(0, 0, 2, 2), vec![rect(3, 3, 1, 1)]).err(),
        Some(Error::InvalidMask)
    );
    assert_eq!(
        Selection::new(rect(0, 0, 2, 2), vec![rect(0, 0, 1, 1); 17]).err(),
        Some(Error::InvalidMask)
    );
    let mut p = policy(&m, now);
    assert_eq!(
        p.propose(
            &m,
            &f,
            Selection::new(rect(3, 3, 2, 2), vec![]).unwrap(),
            now,
            &AtomicBool::new(false)
        )
        .err(),
        Some(Error::InvalidGeometry)
    );
    for bad in [
        Budget {
            duration: Duration::ZERO,
            ..budget()
        },
        Budget {
            observations: 9,
            ..budget()
        },
        Budget {
            output_bytes: 512 * 1024 + 1,
            ..budget()
        },
    ] {
        assert_eq!(
            Consent::new(id(1), &m, Boundary::SyntheticFixture, bad, now).err(),
            Some(Error::InvalidBudget)
        );
    }
    let mut p = Consent::new(
        id(21),
        &m,
        Boundary::SyntheticFixture,
        Budget {
            output_bytes: 143,
            ..budget()
        },
        now,
    )
    .unwrap();
    assert_eq!(
        p.propose(&m, &f, selection(), now, &AtomicBool::new(false))
            .err(),
        Some(Error::BudgetExceeded)
    );
    let mut p = Consent::new(
        id(21),
        &m,
        Boundary::SyntheticFixture,
        Budget {
            output_bytes: 144,
            ..budget()
        },
        now,
    )
    .unwrap();
    assert_eq!(observed(&mut p, &m, &f, now).charged_bytes(), 144);
    let next = FrameMeta {
        sequence: id(13),
        ..m.clone()
    };
    let next_f = fixture(&next);
    assert_eq!(
        p.propose(&next, &next_f, selection(), now, &AtomicBool::new(false))
            .err(),
        Some(Error::BudgetExceeded)
    );
}

#[test]
fn rejected_proposals_consume_budget_and_audit_is_bounded_metadata_only() {
    let now = Instant::now();
    let m = meta(now);
    let f = fixture(&m);
    let mut p = Consent::new(
        id(21),
        &m,
        Boundary::SyntheticFixture,
        Budget {
            observations: 1,
            ..budget()
        },
        now,
    )
    .unwrap();
    assert_eq!(
        p.propose(
            &m,
            &f,
            Selection::new(rect(1, 1, 2, 2), vec![]).unwrap(),
            now,
            &AtomicBool::new(false)
        )
        .err(),
        Some(Error::UnmaskedPrivateRegion)
    );
    assert_eq!(p.remaining().0, 0);
    for _ in 0..500 {
        assert_eq!(
            p.propose(&m, &f, selection(), now, &AtomicBool::new(false))
                .err(),
            Some(Error::BudgetExceeded)
        );
    }
    assert_eq!(p.audit().count(), 256);
    assert!(!format!("{:?}", p.audit().collect::<Vec<_>>()).contains("199, 198, 197"));
}
