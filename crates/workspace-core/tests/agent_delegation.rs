use std::num::NonZeroU64;
use std::time::{Duration, Instant};
use workspace_core::ai::delegation::{
    Action, AuditEvent, Boundary, Budget, Denial, Environment, Mode, Outcome, RemotePath, Request,
    Rule, RunPolicy, ServiceName, Status, TargetBinding,
};

fn id(value: u64) -> NonZeroU64 {
    NonZeroU64::new(value).unwrap()
}

fn path(value: &str) -> RemotePath {
    RemotePath::new(value).unwrap()
}

fn target(environment: Environment) -> TargetBinding {
    TargetBinding {
        workspace: id(1),
        host: id(2),
        profile: id(3),
        account: id(4),
        route_generation: id(5),
        session: id(6),
        connection_generation: id(7),
        binding_generation: id(8),
        environment,
    }
}

fn budget() -> Budget {
    Budget {
        duration: Duration::from_secs(300),
        steps: 32,
        output_bytes: 4096,
    }
}

fn policy(target: TargetBinding, mode: Mode, rules: Vec<Rule>, now: Instant) -> RunPolicy {
    RunPolicy::new(
        id(44),
        target,
        mode,
        rules,
        budget(),
        Boundary::ApplicationMediated,
        now,
    )
    .expect("valid explicit grant")
}

fn request(target: TargetBinding, id_value: u64, action: Action) -> Request {
    Request {
        id: id(id_value),
        target,
        action,
        output_limit: 512,
    }
}

fn replace(digest: u8) -> Action {
    Action::ReplaceReviewedFile {
        path: path("/work/settings"),
        expected_revision: [1; 32],
        staged_digest: [digest; 32],
        staged_bytes: 32,
    }
}

fn replace_rule() -> Rule {
    Rule::ReplaceExact {
        path: path("/work/settings"),
        max_bytes: 128,
    }
}

#[test]
fn default_deny_and_no_unqualified_adapter_even_with_rules() {
    let now = Instant::now();
    let t = target(Environment::Development);
    assert!(matches!(
        RunPolicy::new(
            id(44),
            t,
            Mode::Observe,
            vec![Rule::ObserveSession],
            budget(),
            Boundary::UnqualifiedExternal,
            now
        ),
        Err(Denial::UnqualifiedBoundary)
    ));
    let mut run = policy(t, Mode::default(), vec![], now);
    assert_eq!(
        run.propose(t, request(t, 1, Action::ObserveSession), now),
        Err(Denial::NotGranted)
    );

    // No shell, arbitrary endpoint, filesystem/data upload or privilege class
    // exists in the policy; only typed operations with bounded scopes.
    assert!(matches!(
        RunPolicy::new(
            id(44),
            t,
            Mode::Observe,
            vec![replace_rule()],
            budget(),
            Boundary::ApplicationMediated,
            now
        ),
        Err(Denial::InvalidGrant)
    ));
}

#[test]
fn exact_targets_reject_every_cross_scope_and_revocation_is_terminal() {
    let now = Instant::now();
    let t = target(Environment::Development);
    let changes = [
        TargetBinding {
            workspace: id(11),
            ..t
        },
        TargetBinding { host: id(12), ..t },
        TargetBinding {
            profile: id(13),
            ..t
        },
        TargetBinding {
            account: id(14),
            ..t
        },
        TargetBinding {
            route_generation: id(15),
            ..t
        },
        TargetBinding {
            session: id(16),
            ..t
        },
        TargetBinding {
            connection_generation: id(17),
            ..t
        },
        TargetBinding {
            binding_generation: id(18),
            ..t
        },
        TargetBinding {
            environment: Environment::Production,
            ..t
        },
    ];
    for changed in changes {
        let mut run = policy(t, Mode::Observe, vec![Rule::ObserveSession], now);
        assert_eq!(
            run.propose(t, request(changed, 1, Action::ObserveSession), now),
            Err(Denial::ForeignTarget)
        );
        let challenge = run
            .propose(t, request(t, 2, Action::ObserveSession), now)
            .unwrap();
        assert!(matches!(
            run.begin(changed, &challenge, now),
            Err(Denial::TargetChanged)
        ));
        assert_eq!(run.status(), Status::Revoked);
        assert!(matches!(
            run.begin(t, &challenge, now),
            Err(Denial::Inactive)
        ));
    }
}

#[test]
fn validates_path_segments_and_exact_argument_bounds() {
    let now = Instant::now();
    let t = target(Environment::Development);
    for invalid in [
        "",
        "/",
        "relative",
        "/work/",
        "/work//file",
        "/work/../secret",
        "/work/./config",
        "/work/.env",
        "/work/.ssh/id_ed25519",
        "/work/name\n",
        "/work/*",
        "/work/a;b",
        "/work/$(id)",
        "/work/%2e%2e",
        "/work/a\\b",
    ] {
        assert_eq!(RemotePath::new(invalid), Err(Denial::InvalidArgument));
    }
    for invalid in ["", "-root", "service;stuff", "name\nunsafe", "../service"] {
        assert_eq!(ServiceName::new(invalid), Err(Denial::InvalidArgument));
    }
    let mut run = policy(
        t,
        Mode::Observe,
        vec![Rule::ReadUnder {
            root: path("/work"),
            max_bytes: 128,
        }],
        now,
    );
    for (index, (name, size)) in [
        ("/work-other/file", 32),
        ("/work/file", 129),
        ("/work/file", 0),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            run.propose(
                t,
                request(
                    t,
                    index as u64 + 1,
                    Action::ReadFile {
                        path: path(name),
                        max_bytes: size,
                    }
                ),
                now
            ),
            Err(Denial::NotGranted)
        );
    }
    let challenge = run
        .propose(
            t,
            request(
                t,
                4,
                Action::ReadFile {
                    path: path("/work/file"),
                    max_bytes: 128,
                },
            ),
            now,
        )
        .unwrap();
    assert!(!challenge.approval_required());
    let ticket = run.begin(t, &challenge, now).unwrap();
    run.check_dispatch(t, &ticket, now).unwrap();
    run.settle(t, ticket, Outcome::VerifiedSuccess, 128, now)
        .unwrap();
    assert_eq!(run.remaining(), (28, 3584));
}

#[test]
fn only_explicit_dev_test_scratch_operations_are_preapproved() {
    let now = Instant::now();
    for environment in [
        Environment::Staging,
        Environment::Production,
        Environment::Unknown,
    ] {
        assert!(matches!(
            RunPolicy::new(
                id(44),
                target(environment),
                Mode::ScopedAutomation,
                vec![Rule::ScratchUnder(path("/scratch"))],
                budget(),
                Boundary::ApplicationMediated,
                now
            ),
            Err(Denial::InvalidGrant)
        ));
    }
    for environment in [Environment::Development, Environment::Test] {
        let t = target(environment);
        let mut run = policy(
            t,
            Mode::ScopedAutomation,
            vec![Rule::ScratchUnder(path("/scratch")), replace_rule()],
            now,
        );
        let scratch = run
            .propose(
                t,
                request(
                    t,
                    1,
                    Action::EnsureScratchDirectory {
                        path: path("/scratch/task"),
                    },
                ),
                now,
            )
            .unwrap();
        assert!(!scratch.approval_required());
        let ticket = run.begin(t, &scratch, now).unwrap();
        run.settle(t, ticket, Outcome::VerifiedSuccess, 12, now)
            .unwrap();
        let patch = run.propose(t, request(t, 2, replace(2)), now).unwrap();
        assert!(patch.approval_required());
        assert!(matches!(
            run.begin(t, &patch, now),
            Err(Denial::ApprovalRequired)
        ));
    }
}

#[test]
fn production_supervised_approvals_are_exact_fresh_and_one_use() {
    let now = Instant::now();
    let t = target(Environment::Production);
    let mut run = policy(t, Mode::Supervised, vec![replace_rule()], now);
    let challenge = run.propose(t, request(t, 1, replace(2)), now).unwrap();
    assert!(challenge.approval_required());
    assert!(matches!(
        run.begin(t, &challenge, now),
        Err(Denial::ApprovalRequired)
    ));
    run.review(t, &challenge, true, now).unwrap();
    assert_eq!(run.review(t, &challenge, true, now), Err(Denial::Replay));

    // Editing a draft (replacement digest changes) invalidates the previous
    // approval; a new challenge needs a fresh human decision.
    run.withdraw(t, now).unwrap();
    let replacement = run.propose(t, request(t, 2, replace(3)), now).unwrap();
    assert!(matches!(
        run.begin(t, &challenge, now),
        Err(Denial::StaleChallenge)
    ));
    assert!(matches!(
        run.begin(t, &replacement, now),
        Err(Denial::ApprovalRequired)
    ));
    run.review(t, &replacement, true, now).unwrap();
    let later = now + Duration::from_secs(59);
    let ticket = run.begin(t, &replacement, later).unwrap();
    assert!(matches!(
        run.begin(t, &replacement, later),
        Err(Denial::StaleChallenge)
    ));
    run.settle(t, ticket, Outcome::VerifiedSuccess, 1, later)
        .unwrap();
    assert_eq!(
        run.propose(t, request(t, 2, replace(3)), later),
        Err(Denial::Replay)
    );
    let new = run.propose(t, request(t, 3, replace(3)), later).unwrap();
    assert!(matches!(
        run.begin(t, &new, later),
        Err(Denial::ApprovalRequired)
    ));
    run.review(t, &new, true, later).unwrap();
    assert!(matches!(
        run.begin(t, &new, later + Duration::from_secs(60)),
        Err(Denial::ApprovalExpired)
    ));
}

#[test]
fn a_review_for_another_run_or_arguments_does_not_authorize_current_call() {
    let now = Instant::now();
    let t = target(Environment::Staging);
    let mut first = policy(t, Mode::Supervised, vec![replace_rule()], now);
    let mut second = RunPolicy::new(
        id(45),
        t,
        Mode::Supervised,
        vec![replace_rule()],
        budget(),
        Boundary::ApplicationMediated,
        now,
    )
    .unwrap();
    let a = first.propose(t, request(t, 1, replace(2)), now).unwrap();
    let b = second.propose(t, request(t, 1, replace(3)), now).unwrap();
    first.review(t, &a, true, now).unwrap();
    assert_eq!(second.review(t, &a, true, now), Err(Denial::StaleChallenge));
    assert!(matches!(
        second.begin(t, &a, now),
        Err(Denial::StaleChallenge)
    ));
    assert!(matches!(
        second.begin(t, &b, now),
        Err(Denial::ApprovalRequired)
    ));
    assert_eq!(second.review(t, &b, false, now), Err(Denial::UserDenied));
    assert!(matches!(
        second.begin(t, &b, now),
        Err(Denial::StaleChallenge)
    ));
}

#[test]
fn consequential_restart_never_preapproved_and_exact_service_only() {
    let now = Instant::now();
    let t = target(Environment::Development);
    let name = ServiceName::new("fixture.service").unwrap();
    let mut run = policy(
        t,
        Mode::ScopedAutomation,
        vec![Rule::RestartExact(name.clone())],
        now,
    );
    assert_eq!(
        run.propose(
            t,
            request(
                t,
                1,
                Action::RestartService {
                    service: ServiceName::new("other.service").unwrap(),
                    expected_revision: [1; 32],
                }
            ),
            now
        ),
        Err(Denial::NotGranted)
    );
    let restart = run
        .propose(
            t,
            request(
                t,
                2,
                Action::RestartService {
                    service: name,
                    expected_revision: [1; 32],
                },
            ),
            now,
        )
        .unwrap();
    assert!(restart.approval_required());
    assert!(matches!(
        run.begin(t, &restart, now),
        Err(Denial::ApprovalRequired)
    ));
}

#[test]
fn pause_invalidates_approvals_and_takeover_never_resumes_original_grant() {
    let now = Instant::now();
    let t = target(Environment::Development);
    let mut run = policy(t, Mode::Supervised, vec![replace_rule()], now);
    let old = run.propose(t, request(t, 1, replace(2)), now).unwrap();
    run.review(t, &old, true, now).unwrap();
    run.pause();
    assert_eq!(run.status(), Status::Paused);
    assert!(matches!(run.begin(t, &old, now), Err(Denial::Inactive)));
    run.resume(t, now).unwrap();
    assert!(matches!(
        run.begin(t, &old, now),
        Err(Denial::StaleChallenge)
    ));
    let next = run.propose(t, request(t, 2, replace(2)), now).unwrap();
    run.manual_takeover();
    assert_eq!(run.status(), Status::TakenOver);
    assert_eq!(run.resume(t, now), Err(Denial::Inactive));
    assert!(matches!(run.begin(t, &next, now), Err(Denial::Inactive)));
}

#[test]
fn cancellation_during_dispatch_is_uncertain_and_blocks_stale_ticket() {
    let now = Instant::now();
    let t = target(Environment::Production);
    let mut run = policy(t, Mode::Supervised, vec![replace_rule()], now);
    let challenge = run.propose(t, request(t, 1, replace(2)), now).unwrap();
    run.review(t, &challenge, true, now).unwrap();
    let ticket = run.begin(t, &challenge, now).unwrap();
    run.cancel();
    assert_eq!(run.status(), Status::Uncertain);
    assert!(
        run.audit()
            .any(|event| *event == AuditEvent::Interrupted(Status::Cancelled))
    );
    assert_eq!(run.check_dispatch(t, &ticket, now), Err(Denial::Inactive));
    assert_eq!(
        run.settle(t, ticket, Outcome::VerifiedSuccess, 0, now),
        Err(Denial::Inactive)
    );
    assert_eq!(
        run.propose(t, request(t, 2, replace(2)), now),
        Err(Denial::Inactive)
    );

    let mut idle = policy(t, Mode::Observe, vec![Rule::ObserveSession], now);
    idle.cancel();
    assert_eq!(idle.status(), Status::Cancelled);
}

#[test]
fn no_implicit_reconnect_and_expiry_invalidates_grants() {
    let now = Instant::now();
    let t = target(Environment::Test);
    let mut run = policy(t, Mode::Observe, vec![Rule::ObserveSession], now);
    let challenge = run
        .propose(t, request(t, 1, Action::ObserveSession), now)
        .unwrap();
    let ticket = run.begin(t, &challenge, now).unwrap();
    let reconnected = TargetBinding {
        connection_generation: id(99),
        ..t
    };
    assert_eq!(
        run.check_dispatch(reconnected, &ticket, now),
        Err(Denial::TargetChanged)
    );
    assert_eq!(run.status(), Status::Uncertain);
    assert_eq!(run.check_dispatch(t, &ticket, now), Err(Denial::Inactive));

    let mut run = policy(t, Mode::Observe, vec![Rule::ObserveSession], now);
    let challenge = run
        .propose(t, request(t, 1, Action::ObserveSession), now)
        .unwrap();
    assert!(matches!(
        run.begin(t, &challenge, now + budget().duration),
        Err(Denial::Expired)
    ));
    assert_eq!(run.status(), Status::Expired);
}

#[test]
fn budgets_charge_denial_and_reserve_output_without_refund() {
    let now = Instant::now();
    let t = target(Environment::Test);
    let mut run = RunPolicy::new(
        id(44),
        t,
        Mode::Observe,
        vec![Rule::ObserveSession],
        Budget {
            steps: 3,
            output_bytes: 512,
            ..budget()
        },
        Boundary::ApplicationMediated,
        now,
    )
    .unwrap();
    let challenge = run
        .propose(t, request(t, 1, Action::ObserveSession), now)
        .unwrap();
    let ticket = run.begin(t, &challenge, now).unwrap();
    assert_eq!(
        run.propose(t, request(t, 2, Action::ObserveSession), now),
        Err(Denial::Busy)
    );
    run.settle(t, ticket, Outcome::VerifiedSuccess, 1, now)
        .unwrap();
    assert_eq!(run.remaining(), (1, 0));
    assert_eq!(
        run.propose(t, request(t, 3, Action::ObserveSession), now),
        Err(Denial::OutputLimit)
    );
    assert_eq!(
        run.propose(t, request(t, 4, Action::ObserveSession), now),
        Err(Denial::StepLimit)
    );
}

#[test]
fn oversized_or_uncertain_outcome_stops_instead_of_retrying() {
    let now = Instant::now();
    let t = target(Environment::Test);
    let mut run = policy(t, Mode::Observe, vec![Rule::ObserveSession], now);
    let challenge = run
        .propose(t, request(t, 1, Action::ObserveSession), now)
        .unwrap();
    let ticket = run.begin(t, &challenge, now).unwrap();
    assert_eq!(
        run.settle(t, ticket, Outcome::VerifiedSuccess, 513, now),
        Err(Denial::OutputExceeded)
    );
    assert_eq!(run.status(), Status::Uncertain);
    let mut run = policy(t, Mode::Observe, vec![Rule::ObserveSession], now);
    let challenge = run
        .propose(t, request(t, 1, Action::ObserveSession), now)
        .unwrap();
    let ticket = run.begin(t, &challenge, now).unwrap();
    run.settle(t, ticket, Outcome::Uncertain, 0, now).unwrap();
    assert_eq!(run.status(), Status::Uncertain);
}

#[test]
fn audit_redacts_synthetic_path_canary_and_bounds_denial_spam() {
    let now = Instant::now();
    let t = target(Environment::Development);
    let canary = "SYNTHETIC_SECRET_CANARY";
    let mut run = policy(t, Mode::Observe, vec![Rule::ListUnder(path("/work"))], now);
    let challenge = run
        .propose(
            t,
            request(
                t,
                1,
                Action::ListDirectory {
                    path: path(&format!("/work/{canary}")),
                },
            ),
            now,
        )
        .unwrap();
    let ticket = run.begin(t, &challenge, now).unwrap();
    assert!(!format!("{challenge:?} {ticket:?}").contains(canary));
    run.settle(t, ticket, Outcome::VerifiedSuccess, 2, now)
        .unwrap();
    for i in 2..5000 {
        let _ = run.propose(t, request(t, i, Action::ObserveSession), now);
    }
    let events: Vec<_> = run.audit().collect();
    assert!(events.len() <= 2048);
    assert!(!format!("{events:?}").contains(canary));
    assert!(events.contains(&&AuditEvent::Denied(Denial::StepLimit)));
}

#[test]
fn nonsensical_or_excessive_limits_do_not_create_a_grant() {
    let now = Instant::now();
    let t = target(Environment::Test);
    for bad in [
        Budget {
            duration: Duration::ZERO,
            ..budget()
        },
        Budget {
            duration: Duration::from_secs(1801),
            ..budget()
        },
        Budget {
            steps: 0,
            ..budget()
        },
        Budget {
            steps: 257,
            ..budget()
        },
        Budget {
            output_bytes: 0,
            ..budget()
        },
        Budget {
            output_bytes: 1024 * 1024 + 1,
            ..budget()
        },
    ] {
        assert!(matches!(
            RunPolicy::new(
                id(44),
                t,
                Mode::Observe,
                vec![Rule::ObserveSession],
                bad,
                Boundary::ApplicationMediated,
                now
            ),
            Err(Denial::InvalidGrant)
        ));
    }
    assert!(matches!(
        RunPolicy::new(
            id(44),
            t,
            Mode::Observe,
            vec![Rule::ObserveSession; 33],
            budget(),
            Boundary::ApplicationMediated,
            now
        ),
        Err(Denial::InvalidGrant)
    ));
    let unknown = target(Environment::Unknown);
    assert!(matches!(
        RunPolicy::new(
            id(44),
            unknown,
            Mode::Supervised,
            vec![replace_rule()],
            budget(),
            Boundary::ApplicationMediated,
            now
        ),
        Err(Denial::InvalidGrant)
    ));
}

#[test]
fn backward_clock_even_after_approval_revokes_run() {
    let now = Instant::now();
    let t = target(Environment::Production);
    let mut run = policy(t, Mode::Supervised, vec![replace_rule()], now);
    let challenge = run.propose(t, request(t, 1, replace(2)), now).unwrap();
    let later = now + Duration::from_secs(1);
    run.review(t, &challenge, true, later).unwrap();
    assert!(matches!(
        run.begin(t, &challenge, now),
        Err(Denial::ClockInvalid)
    ));
    assert_eq!(run.status(), Status::Revoked);
    assert!(matches!(
        run.begin(t, &challenge, later),
        Err(Denial::Inactive)
    ));
}
