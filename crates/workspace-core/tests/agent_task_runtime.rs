use std::num::NonZeroU64;
use std::time::{Duration, Instant};
use workspace_core::ai::delegation::{
    Action, Boundary, Budget, Denial, Environment, Mode, OperationClass, Outcome, RemotePath,
    Request, Rule, RunPolicy, TargetBinding,
};
use workspace_core::ai::task_runtime::{
    Error, Event, Frame, Limits, Offer, Phase, ProviderChoice, ProviderEvent, ProviderFailure,
    TASK_PROTOCOL_VERSION, TaskRuntime, Tokens,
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
        environment: Environment::Development,
    }
}

fn path(value: &str) -> RemotePath {
    RemotePath::new(value).unwrap()
}

fn rules() -> Vec<Rule> {
    vec![
        Rule::ObserveSession,
        Rule::ReplaceExact {
            path: path("/fixture/settings"),
            max_bytes: 128,
        },
    ]
}

fn grant(t: TargetBinding, rules: Vec<Rule>, now: Instant) -> RunPolicy {
    RunPolicy::new(
        id(1),
        t,
        Mode::Supervised,
        rules,
        Budget {
            duration: Duration::from_secs(90),
            steps: 16,
            output_bytes: 8192,
        },
        Boundary::ApplicationMediated,
        now,
    )
    .unwrap()
}

fn offer() -> Offer {
    Offer {
        protocol_version: TASK_PROTOCOL_VERSION,
        operations: vec![
            OperationClass::ObserveSession,
            OperationClass::ReplaceReviewedFile,
        ],
        cancellation: true,
        usage_reports: true,
    }
}

fn limits() -> Limits {
    Limits {
        duration: Duration::from_secs(80),
        provider_turns: 12,
        tokens: Tokens {
            input: 1000,
            output: 1000,
        },
    }
}

fn runtime(now: Instant, rules: Vec<Rule>, limits: Limits) -> TaskRuntime {
    let t = target();
    TaskRuntime::new(
        grant(t, rules, now),
        t,
        ProviderChoice::Fixture,
        id(10),
        offer(),
        limits,
        now,
    )
    .unwrap()
}

/// A fixture-only provider. It models ordered messages from a selected
/// instance, never launches an executable, authenticates or opens a socket.
struct FakeAdapter {
    instance: NonZeroU64,
    now: Instant,
}

impl FakeAdapter {
    fn new(now: Instant) -> Self {
        Self {
            instance: id(10),
            now,
        }
    }

    fn turn(
        &self,
        run: &mut TaskRuntime,
        events: impl IntoIterator<Item = ProviderEvent>,
    ) -> Result<(), Error> {
        let stamp = run.reserve_turn(
            target(),
            Tokens {
                input: 50,
                output: 25,
            },
            self.now,
        )?;
        for (index, event) in events.into_iter().enumerate() {
            run.receive(
                target(),
                Frame {
                    run: id(1),
                    instance: self.instance,
                    turn: stamp,
                    sequence: (index + 1).try_into().unwrap(),
                    event,
                },
                self.now,
            )?;
        }
        Ok(())
    }

    fn plan(&self, run: &mut TaskRuntime) {
        self.turn(
            run,
            [
                ProviderEvent::Usage(Tokens {
                    input: 12,
                    output: 3,
                }),
                ProviderEvent::Plan(vec![
                    OperationClass::ObserveSession,
                    OperationClass::ReplaceReviewedFile,
                ]),
            ],
        )
        .unwrap();
    }

    fn patch(&self, run: &mut TaskRuntime) {
        self.turn(
            run,
            [
                ProviderEvent::Usage(Tokens {
                    input: 20,
                    output: 4,
                }),
                ProviderEvent::Tool {
                    target: target(),
                    action: Action::ReplaceReviewedFile {
                        path: path("/fixture/settings"),
                        expected_revision: [1; 32],
                        staged_digest: [2; 32],
                        staged_bytes: 32,
                    },
                    output_limit: 256,
                },
            ],
        )
        .unwrap();
    }

    fn observe(&self, run: &mut TaskRuntime) {
        self.turn(
            run,
            [ProviderEvent::Tool {
                target: target(),
                action: Action::ObserveSession,
                output_limit: 256,
            }],
        )
        .unwrap();
    }
}

#[test]
fn fake_task_has_explicit_plan_approval_action_observation_verification_and_completion() {
    let now = Instant::now();
    let fake = FakeAdapter::new(now);
    let mut run = runtime(now, rules(), limits());
    assert_eq!(run.phase(), Phase::Planning);
    fake.plan(&mut run);
    fake.patch(&mut run);
    assert_eq!(run.phase(), Phase::AwaitingApproval);
    let challenge = run.pending().unwrap().clone();
    assert!(challenge.approval_required());
    assert_eq!(
        run.reserve_action(target(), &challenge, now),
        Err(Error::InvalidState)
    );
    run.human_review(target(), &challenge, true, now).unwrap();
    run.reserve_action(target(), &challenge, now).unwrap();
    assert_eq!(run.phase(), Phase::Acting);
    assert!(run.action_request().is_some());
    run.check_action(target(), now).unwrap();
    assert_eq!(
        run.verify(target(), Outcome::VerifiedSuccess, now),
        Err(Error::InvalidState)
    );
    run.observe(target(), 32, now).unwrap();
    assert_eq!(run.phase(), Phase::Verifying);
    run.verify(target(), Outcome::VerifiedSuccess, now).unwrap();
    assert_eq!(run.phase(), Phase::Ready);
    fake.turn(
        &mut run,
        [
            ProviderEvent::Usage(Tokens {
                input: 10,
                output: 2,
            }),
            ProviderEvent::Complete,
        ],
    )
    .unwrap();
    assert_eq!(run.phase(), Phase::Completing); // model claim is not success
    run.confirm_completion(target(), true, now).unwrap();
    assert_eq!(run.phase(), Phase::Completed);
    let events = run.drain_events().events;
    assert!(events.contains(&Event::Plan(vec![
        OperationClass::ObserveSession,
        OperationClass::ReplaceReviewedFile
    ])));
    assert!(events.contains(&Event::ActionReserved(OperationClass::ReplaceReviewedFile)));
    assert!(events.contains(&Event::Observed { bytes: 32 }));
    assert!(events.contains(&Event::Verified(Outcome::VerifiedSuccess)));
    assert_eq!(
        run.usage().reported,
        Some(Tokens {
            input: 42,
            output: 9
        })
    );
    assert_eq!(
        run.usage().reserved,
        Tokens {
            input: 150,
            output: 75
        }
    );
    assert!(!run.usage().partial);
    assert_eq!(
        run.reserve_turn(
            target(),
            Tokens {
                input: 1,
                output: 1
            },
            now
        ),
        Err(Error::InvalidState)
    );
}

#[test]
fn rejects_live_provider_even_if_it_claims_capabilities_and_rejects_incompatible_fixture() {
    let now = Instant::now();
    let t = target();
    for kind in [
        ProviderChoice::OnDevice,
        ProviderChoice::LocalModel,
        ProviderChoice::ExternalAcp,
    ] {
        assert!(matches!(
            TaskRuntime::new(
                grant(t, rules(), now),
                t,
                kind,
                id(10),
                offer(),
                limits(),
                now
            ),
            Err(Error::UnsupportedProvider)
        ));
    }
    for invalid in [
        Offer {
            protocol_version: 2,
            ..offer()
        },
        Offer {
            cancellation: false,
            ..offer()
        },
        Offer {
            usage_reports: false,
            ..offer()
        },
        Offer {
            operations: vec![OperationClass::ObserveSession; 2],
            ..offer()
        },
    ] {
        assert!(matches!(
            TaskRuntime::new(
                grant(t, rules(), now),
                t,
                ProviderChoice::Fixture,
                id(10),
                invalid,
                limits(),
                now
            ),
            Err(Error::IncompatibleOffer)
        ));
    }
}

#[test]
fn advertised_tools_cannot_expand_grant() {
    let now = Instant::now();
    let fake = FakeAdapter::new(now);
    let mut run = runtime(now, vec![Rule::ObserveSession], limits());
    fake.plan(&mut run);
    fake.patch(&mut run);
    assert_eq!(run.phase(), Phase::Ready);
    assert!(run.pending().is_none());
    assert!(
        run.drain_events()
            .events
            .contains(&Event::ToolRejected(Denial::NotGranted))
    );
    fake.observe(&mut run);
    let challenge = run.pending().unwrap().clone();
    assert!(!challenge.approval_required());
    assert_eq!(run.phase(), Phase::ReadyToDispatch);
    run.reserve_action(target(), &challenge, now).unwrap();
    run.observe(target(), 32, now).unwrap();
    run.verify(target(), Outcome::KnownFailure, now).unwrap();
    assert_eq!(run.phase(), Phase::Ready);
}

#[test]
fn stale_target_or_old_challenge_never_dispatches() {
    let now = Instant::now();
    let fake = FakeAdapter::new(now);
    let mut run = runtime(now, rules(), limits());
    fake.plan(&mut run);
    fake.patch(&mut run);
    let old = run.pending().unwrap().clone();
    run.human_review(target(), &old, true, now).unwrap();
    run.discard_proposal(target(), now).unwrap();
    fake.patch(&mut run);
    let new = run.pending().unwrap().clone();
    assert_eq!(
        run.human_review(target(), &old, true, now),
        Err(Error::InvalidState)
    );
    run.human_review(target(), &new, true, now).unwrap();
    let changed = TargetBinding {
        account: id(99),
        ..target()
    };
    assert_eq!(
        run.reserve_action(changed, &new, now),
        Err(Error::Policy(Denial::TargetChanged))
    );
    assert_eq!(run.phase(), Phase::Failed);
    assert!(run.action_request().is_none());
    assert_eq!(
        run.reserve_action(target(), &new, now),
        Err(Error::InvalidState)
    );
}

#[test]
fn human_denial_and_rejected_completion_allow_safe_new_turn_only() {
    let now = Instant::now();
    let fake = FakeAdapter::new(now);
    let mut run = runtime(now, rules(), limits());
    fake.plan(&mut run);
    fake.patch(&mut run);
    let challenge = run.pending().unwrap().clone();
    run.human_review(target(), &challenge, false, now).unwrap();
    assert_eq!(run.phase(), Phase::Ready);
    assert_eq!(
        run.reserve_action(target(), &challenge, now),
        Err(Error::InvalidState)
    );
    fake.turn(&mut run, [ProviderEvent::Complete]).unwrap();
    run.confirm_completion(target(), false, now).unwrap();
    assert_eq!(run.phase(), Phase::Ready);
    assert!(run.usage().partial); // completion turn had no usage report
}

#[test]
fn cancellation_and_takeover_invalidate_waiting_and_inflight_states() {
    let now = Instant::now();
    let fake = FakeAdapter::new(now);
    let mut waiting = runtime(now, rules(), limits());
    fake.plan(&mut waiting);
    fake.patch(&mut waiting);
    let waiting_challenge = waiting.pending().unwrap().clone();
    waiting.cancel();
    assert_eq!(waiting.phase(), Phase::Cancelled);
    assert_eq!(
        waiting.human_review(target(), &waiting_challenge, true, now),
        Err(Error::InvalidState)
    );

    let mut acting = runtime(now, rules(), limits());
    fake.plan(&mut acting);
    fake.observe(&mut acting);
    let challenge = acting.pending().unwrap().clone();
    acting.reserve_action(target(), &challenge, now).unwrap();
    acting.manual_takeover();
    assert_eq!(acting.phase(), Phase::Uncertain);
    assert_eq!(acting.check_action(target(), now), Err(Error::InvalidState));
    assert_eq!(acting.observe(target(), 0, now), Err(Error::InvalidState));
    assert!(acting.action_request().is_none());
}

#[test]
fn worker_restart_and_provider_error_stop_run_without_fallback_or_replay() {
    let now = Instant::now();
    let fake = FakeAdapter::new(now);
    let mut run = runtime(now, rules(), limits());
    fake.plan(&mut run);
    let replacement = FakeAdapter {
        instance: id(11),
        now,
    };
    assert_eq!(
        replacement.turn(&mut run, [ProviderEvent::Complete]),
        Err(Error::ProviderRestarted)
    );
    assert_eq!(run.phase(), Phase::Failed);
    assert_eq!(
        fake.turn(&mut run, [ProviderEvent::Complete]),
        Err(Error::InvalidState)
    );

    for (failure, expected) in [
        (
            ProviderFailure::AuthenticationRequired,
            Error::AuthenticationRequired,
        ),
        (ProviderFailure::Unavailable, Error::ProviderUnavailable),
        (ProviderFailure::Failed, Error::ProviderFailed),
        (ProviderFailure::Restarted, Error::ProviderRestarted),
    ] {
        let mut run = runtime(now, rules(), limits());
        assert_eq!(
            fake.turn(&mut run, [ProviderEvent::Failure(failure)]),
            Err(expected)
        );
        assert!(run.usage().partial);
        assert!(run.usage().reported.is_none());
        assert_eq!(run.phase(), Phase::Failed);
    }
}

#[test]
fn malformed_duplicate_or_out_of_order_frames_stop_run() {
    let now = Instant::now();
    let fake = FakeAdapter::new(now);
    for sequence in [1, 3] {
        let mut run = runtime(now, rules(), limits());
        let stamp = run
            .reserve_turn(
                target(),
                Tokens {
                    input: 50,
                    output: 25,
                },
                now,
            )
            .unwrap();
        run.receive(
            target(),
            Frame {
                run: id(1),
                instance: fake.instance,
                turn: stamp,
                sequence: 1,
                event: ProviderEvent::Usage(Tokens {
                    input: 12,
                    output: 3,
                }),
            },
            now,
        )
        .unwrap();
        assert_eq!(
            run.receive(
                target(),
                Frame {
                    run: id(1),
                    instance: fake.instance,
                    turn: stamp,
                    sequence,
                    event: ProviderEvent::Plan(vec![OperationClass::ObserveSession]),
                },
                now
            ),
            Err(Error::MalformedStream)
        );
        assert_eq!(run.phase(), Phase::Failed);
    }

    let mut run = runtime(now, rules(), limits());
    assert_eq!(
        fake.turn(
            &mut run,
            [ProviderEvent::Plan(vec![
                OperationClass::ObserveSession;
                33
            ]),]
        ),
        Err(Error::MalformedStream)
    );
    let mut run = runtime(now, rules(), limits());
    assert_eq!(
        fake.turn(
            &mut run,
            [
                ProviderEvent::Usage(Tokens {
                    input: 12,
                    output: 3
                }),
                ProviderEvent::Usage(Tokens {
                    input: 11,
                    output: 3
                }),
            ]
        ),
        Err(Error::MalformedStream)
    );
    assert_eq!(
        run.usage().reported,
        Some(Tokens {
            input: 12,
            output: 3
        })
    );
    assert!(run.usage().partial);
}

#[test]
fn usage_updates_do_not_double_count_and_reservation_cannot_be_refunded_or_exceeded() {
    let now = Instant::now();
    let fake = FakeAdapter::new(now);
    let mut run = runtime(
        now,
        rules(),
        Limits {
            tokens: Tokens {
                input: 100,
                output: 50,
            },
            ..limits()
        },
    );
    fake.turn(
        &mut run,
        [
            ProviderEvent::Usage(Tokens {
                input: 12,
                output: 3,
            }),
            ProviderEvent::Usage(Tokens {
                input: 12,
                output: 3,
            }), // duplicate cumulative counts
            ProviderEvent::Usage(Tokens {
                input: 20,
                output: 5,
            }),
            ProviderEvent::Plan(vec![OperationClass::ObserveSession]),
        ],
    )
    .unwrap();
    fake.observe(&mut run);
    assert_eq!(
        run.usage().reported,
        Some(Tokens {
            input: 20,
            output: 5
        })
    );
    assert!(run.usage().partial); // second turn unreported
    let challenge = run.pending().unwrap().clone();
    run.reserve_action(target(), &challenge, now).unwrap();
    run.observe(target(), 2, now).unwrap();
    run.verify(target(), Outcome::KnownFailure, now).unwrap();
    assert_eq!(
        fake.turn(&mut run, [ProviderEvent::Complete]),
        Err(Error::TokenBudget)
    );
    assert_eq!(
        run.usage().reserved,
        Tokens {
            input: 100,
            output: 50
        }
    );

    let mut run = runtime(now, rules(), limits());
    assert_eq!(
        fake.turn(
            &mut run,
            [ProviderEvent::Usage(Tokens {
                input: 51,
                output: 25
            }),]
        ),
        Err(Error::TokenBudget)
    );
    assert!(run.usage().reported.is_none());
}

#[test]
fn separate_provider_turn_and_deadline_budgets_and_grant_expiry() {
    let now = Instant::now();
    let fake = FakeAdapter::new(now);
    let mut run = runtime(
        now,
        rules(),
        Limits {
            provider_turns: 1,
            ..limits()
        },
    );
    fake.plan(&mut run);
    assert_eq!(
        fake.turn(&mut run, [ProviderEvent::Complete]),
        Err(Error::TurnBudget)
    );

    let mut run = runtime(
        now,
        rules(),
        Limits {
            duration: Duration::from_secs(1),
            ..limits()
        },
    );
    let stamp = run
        .reserve_turn(
            target(),
            Tokens {
                input: 50,
                output: 25,
            },
            now,
        )
        .unwrap();
    assert_eq!(
        run.receive(
            target(),
            Frame {
                run: id(1),
                instance: id(10),
                turn: stamp,
                sequence: 1,
                event: ProviderEvent::Plan(vec![OperationClass::ObserveSession]),
            },
            now + Duration::from_secs(1)
        ),
        Err(Error::Deadline)
    );

    let mut run = runtime(
        now,
        rules(),
        Limits {
            duration: Duration::from_secs(120),
            ..limits()
        },
    );
    fake.plan(&mut run);
    assert_eq!(
        run.check_live(target(), now + Duration::from_secs(90)),
        Err(Error::Policy(Denial::Expired))
    );
    assert_eq!(run.phase(), Phase::Failed);
}

#[test]
fn oversized_observation_or_uncertain_verification_do_not_claim_success() {
    let now = Instant::now();
    let fake = FakeAdapter::new(now);
    for oversized in [false, true] {
        let mut run = runtime(now, rules(), limits());
        fake.plan(&mut run);
        fake.observe(&mut run);
        let challenge = run.pending().unwrap().clone();
        run.reserve_action(target(), &challenge, now).unwrap();
        if oversized {
            assert_eq!(
                run.observe(target(), 257, now),
                Err(Error::Policy(Denial::OutputExceeded))
            );
        } else {
            run.observe(target(), 1, now).unwrap();
            run.verify(target(), Outcome::Uncertain, now).unwrap();
        }
        assert_eq!(run.phase(), Phase::Uncertain);
        assert!(
            !run.drain_events()
                .events
                .contains(&Event::Verified(Outcome::VerifiedSuccess))
        );
    }
}

#[test]
fn old_grant_with_pending_authority_cannot_be_repackaged_as_a_new_task() {
    let now = Instant::now();
    let t = target();
    let mut used = grant(t, rules(), now);
    used.propose(
        t,
        Request {
            id: id(1),
            target: t,
            action: Action::ObserveSession,
            output_limit: 64,
        },
        now,
    )
    .unwrap();
    assert!(matches!(
        TaskRuntime::new(
            used,
            t,
            ProviderChoice::Fixture,
            id(10),
            offer(),
            limits(),
            now
        ),
        Err(Error::Policy(Denial::InvalidGrant))
    ));
}

#[test]
fn cross_run_frame_is_rejected_even_when_instance_and_turn_match() {
    let now = Instant::now();
    let t = target();
    let new_grant = RunPolicy::new(
        id(2),
        t,
        Mode::Supervised,
        rules(),
        Budget {
            duration: Duration::from_secs(90),
            steps: 16,
            output_bytes: 8192,
        },
        Boundary::ApplicationMediated,
        now,
    )
    .unwrap();
    let mut run = TaskRuntime::new(
        new_grant,
        t,
        ProviderChoice::Fixture,
        id(10),
        offer(),
        limits(),
        now,
    )
    .unwrap();
    assert_eq!(run.run_id(), id(2));
    let turn = run
        .reserve_turn(
            t,
            Tokens {
                input: 50,
                output: 25,
            },
            now,
        )
        .unwrap();
    assert_eq!(
        run.receive(
            t,
            Frame {
                run: id(1),
                instance: id(10),
                turn,
                sequence: 1,
                event: ProviderEvent::Plan(vec![OperationClass::ObserveSession]),
            },
            now
        ),
        Err(Error::MalformedStream)
    );
    assert_eq!(run.phase(), Phase::Failed);
}

#[test]
fn event_stream_is_bounded_and_reports_dropped_metadata() {
    let now = Instant::now();
    let fake = FakeAdapter::new(now);
    let mut run = runtime(
        now,
        vec![],
        Limits {
            provider_turns: 32,
            tokens: Tokens {
                input: 3000,
                output: 3000,
            },
            ..limits()
        },
    );
    fake.plan(&mut run);
    for _ in 0..16 {
        let mut frames = vec![
            ProviderEvent::Usage(Tokens {
                input: 2,
                output: 1
            });
            63
        ];
        // Denied by grant; no remote operation or authority added.
        frames.push(ProviderEvent::Tool {
            target: target(),
            action: Action::ObserveSession,
            output_limit: 1,
        });
        fake.turn(&mut run, frames).unwrap();
    }
    let batch = run.drain_events();
    assert!(batch.dropped > 0);
    assert_eq!(batch.events.len(), 1024);
    assert_eq!(run.drain_events().dropped, 0);
    assert_eq!(
        fake.turn(
            &mut run,
            [ProviderEvent::Tool {
                target: target(),
                action: Action::ObserveSession,
                output_limit: 1,
            }]
        ),
        Err(Error::Policy(Denial::StepLimit))
    );
}

#[test]
fn frame_cap_prevents_unbounded_usage_spam() {
    let now = Instant::now();
    let fake = FakeAdapter::new(now);
    let mut run = runtime(now, rules(), limits());
    assert_eq!(
        fake.turn(
            &mut run,
            vec![
                ProviderEvent::Usage(Tokens {
                    input: 1,
                    output: 1
                });
                65
            ]
        ),
        Err(Error::MalformedStream)
    );
    assert_eq!(
        run.usage().reported,
        Some(Tokens {
            input: 1,
            output: 1
        })
    );
    assert!(run.usage().partial);
}
