//! Offline certificate trust and authentication ordering for a single attempt.

use std::net::IpAddr;
use std::num::{NonZeroU16, NonZeroU64};
use std::sync::atomic::{AtomicU64, Ordering};

// W16 supplies the SHA-256 digest of the TLS leaf certificate DER.
pub(crate) type Fingerprint = [u8; 32];
static NEXT_ATTEMPT: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Endpoint<'a> {
    host: &'a str,
    port: NonZeroU16,
}

impl<'a> Endpoint<'a> {
    pub(crate) fn new(host: &'a str, port: u16) -> Result<Self, TrustError> {
        let canonical = if let Ok(ip) = host.parse::<IpAddr>() {
            host == ip.to_string()
        } else if host
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.')
        {
            false
        } else {
            host.len() <= 253
                && host.split('.').all(|label| {
                    !label.is_empty()
                        && label.len() <= 63
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                        && label.bytes().all(|byte| {
                            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
                        })
                })
        };
        if !canonical {
            return Err(TrustError::InvalidEndpoint);
        }
        let port = NonZeroU16::new(port).ok_or(TrustError::InvalidEndpoint)?;
        Ok(Self { host, port })
    }

    pub(crate) fn host(self) -> &'a str {
        self.host
    }

    pub(crate) fn port(self) -> u16 {
        self.port.get()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Attempt<'a> {
    id: NonZeroU64,
    endpoint: Endpoint<'a>,
    transport: TransportId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TransportId(pub(crate) NonZeroU64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TrustToken(NonZeroU64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TrustSnapshot<'a> {
    Awaiting {
        token: TrustToken,
        endpoint: Endpoint<'a>,
        sha256: Fingerprint,
    },
    Blocked {
        endpoint: Endpoint<'a>,
        old_sha256: Fingerprint,
        new_sha256: Fingerprint,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    ApproveOnce,
    Reject,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DecisionOutcome {
    Applied,
    IgnoredStale,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Certificate<'a> {
    pub(crate) endpoint: Endpoint<'a>,
    pub(crate) fingerprint: Fingerprint,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Peer<'a> {
    pub(crate) attempt: Attempt<'a>,
    pub(crate) fingerprint: Fingerprint,
}

impl Attempt<'_> {
    fn check(self, presented: Self) -> Result<(), TrustError> {
        if self.id != presented.id || self.endpoint != presented.endpoint {
            return Err(TrustError::WrongAttempt);
        }
        if self.transport != presented.transport {
            return Err(TrustError::WrongTransport);
        }
        Ok(())
    }
}

impl Peer<'_> {
    fn check(self, presented: Self) -> Result<(), TrustError> {
        self.attempt.check(presented.attempt)?;
        if self.fingerprint != presented.fingerprint {
            return Err(TrustError::CertificateMismatch);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TrustError {
    InvalidEndpoint,
    AttemptsExhausted,
    WrongAttempt,
    WrongTransport,
    AuthenticationFailed,
    CertificateMismatch,
    InvalidTransition,
    Cancelled,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct State<'a>(Phase<'a>);

#[derive(Debug, PartialEq, Eq)]
enum Phase<'a> {
    Idle,
    Connecting(Attempt<'a>, Option<Certificate<'a>>),
    AwaitingTrust(TrustToken, Peer<'a>),
    Blocked(Endpoint<'a>, Fingerprint, Fingerprint),
    ReadyToAuthenticate(Peer<'a>),
    Authenticating(Peer<'a>),
    Active,
    Closed,
}

#[derive(Clone, Copy)]
pub(crate) enum Event<'a> {
    Presented(Peer<'a>),
    BeginAuth(Peer<'a>),
    AuthFinished(Peer<'a>, Result<(), ()>),
    Cancel,
    Close,
}

impl<'a> State<'a> {
    pub(crate) fn new() -> Self {
        Self(Phase::Idle)
    }

    pub(crate) fn snapshot(&self) -> Option<TrustSnapshot<'a>> {
        match self.0 {
            Phase::AwaitingTrust(token, peer) => Some(TrustSnapshot::Awaiting {
                token,
                endpoint: peer.attempt.endpoint,
                sha256: peer.fingerprint,
            }),
            Phase::Blocked(endpoint, old_sha256, new_sha256) => Some(TrustSnapshot::Blocked {
                endpoint,
                old_sha256,
                new_sha256,
            }),
            _ => None,
        }
    }

    pub(crate) fn decide(&mut self, token: TrustToken, decision: Decision) -> DecisionOutcome {
        let Phase::AwaitingTrust(expected, peer) = self.0 else {
            return DecisionOutcome::IgnoredStale;
        };
        if token != expected {
            return DecisionOutcome::IgnoredStale;
        }
        // One challenge per attempt; replacing the phase consumes it before returning.
        self.0 = match decision {
            Decision::ApproveOnce => Phase::ReadyToAuthenticate(peer),
            Decision::Reject | Decision::Cancel => Phase::Closed,
        };
        DecisionOutcome::Applied
    }

    pub(crate) fn connect(
        &mut self,
        endpoint: Endpoint<'a>,
        pin: Option<Certificate<'a>>,
        transport: TransportId,
    ) -> Result<Attempt<'a>, TrustError> {
        if std::mem::replace(&mut self.0, Phase::Closed) != Phase::Idle {
            return Err(TrustError::InvalidTransition);
        }
        if pin.is_some_and(|pin| pin.endpoint != endpoint) {
            return Err(TrustError::WrongAttempt);
        }
        let id = NEXT_ATTEMPT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .ok()
            .and_then(NonZeroU64::new)
            .ok_or(TrustError::AttemptsExhausted)?;
        let attempt = Attempt {
            id,
            endpoint,
            transport,
        };
        self.0 = Phase::Connecting(attempt, pin);
        Ok(attempt)
    }

    pub(crate) fn apply(&mut self, event: Event<'a>) -> Result<(), TrustError> {
        // Leave the attempt closed on every failed transition.
        let previous = std::mem::replace(&mut self.0, Phase::Closed);
        self.0 = match (previous, event) {
            (Phase::Closed | Phase::Blocked(..), _) => return Err(TrustError::InvalidTransition),
            (_, Event::Cancel) => return Err(TrustError::Cancelled),
            (Phase::Connecting(attempt, pin), Event::Presented(peer)) => {
                attempt.check(peer.attempt)?;
                match pin {
                    Some(pin) if pin.fingerprint == peer.fingerprint => {
                        Phase::ReadyToAuthenticate(peer)
                    }
                    Some(pin) => {
                        self.0 =
                            Phase::Blocked(attempt.endpoint, pin.fingerprint, peer.fingerprint);
                        return Err(TrustError::CertificateMismatch);
                    }
                    None => Phase::AwaitingTrust(TrustToken(attempt.id), peer),
                }
            }
            (Phase::ReadyToAuthenticate(expected), Event::BeginAuth(peer)) => {
                expected.check(peer)?;
                Phase::Authenticating(peer)
            }
            (Phase::Authenticating(expected), Event::AuthFinished(peer, result)) => {
                expected.check(peer)?;
                result.map_err(|()| TrustError::AuthenticationFailed)?;
                Phase::Active
            }
            (Phase::Active, Event::Close) => Phase::Closed,
            _ => return Err(TrustError::InvalidTransition),
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default, Debug, PartialEq, Eq)]
    struct Calls {
        credentials: usize,
        auth: usize,
    }

    struct Fixture<'a> {
        state: State<'a>,
        calls: Calls,
    }

    impl<'a> Fixture<'a> {
        fn new() -> Self {
            Self {
                state: State::new(),
                calls: Calls::default(),
            }
        }

        fn send(&mut self, event: Event<'a>) -> Result<(), TrustError> {
            self.state.apply(event)?;
            if matches!(event, Event::BeginAuth(_)) {
                self.calls.credentials += 1;
                self.calls.auth += 1;
            }
            Ok(())
        }

        fn assert_blocked(&mut self, peer: Peer<'a>) {
            assert_eq!(self.state.0, Phase::Closed);
            assert_eq!(
                self.send(Event::BeginAuth(peer)),
                Err(TrustError::InvalidTransition)
            );
            assert_eq!(self.calls, Calls::default());
        }
    }

    fn endpoint(host: &str) -> Endpoint<'_> {
        Endpoint::new(host, 3389).unwrap()
    }

    fn transport(id: u64) -> TransportId {
        TransportId(NonZeroU64::new(id).unwrap())
    }

    fn connecting(pin: Option<Certificate<'static>>) -> (Fixture<'static>, Peer<'static>) {
        let mut fixture = Fixture::new();
        let peer = Peer {
            attempt: fixture
                .state
                .connect(endpoint("host.test"), pin, transport(1))
                .unwrap(),
            fingerprint: [1; 32],
        };
        (fixture, peer)
    }

    fn pending() -> (Fixture<'static>, Peer<'static>, TrustToken) {
        let (mut fixture, peer) = connecting(None);
        fixture.send(Event::Presented(peer)).unwrap();
        let Some(TrustSnapshot::Awaiting {
            token,
            endpoint,
            sha256,
        }) = fixture.state.snapshot()
        else {
            panic!("expected a trust challenge");
        };
        assert_eq!(
            (endpoint.host(), endpoint.port(), sha256),
            ("host.test", 3389, peer.fingerprint)
        );
        assert_eq!(fixture.calls, Calls::default());
        (fixture, peer, token)
    }

    fn pin(fingerprint: Fingerprint) -> Certificate<'static> {
        Certificate {
            endpoint: endpoint("host.test"),
            fingerprint,
        }
    }

    #[test]
    fn canonical_endpoint_requires_valid_host_and_port() {
        for host in ["", "host..test", "HOST.test", "-host.test", " host.test"] {
            assert_eq!(Endpoint::new(host, 3389), Err(TrustError::InvalidEndpoint));
        }
        assert_eq!(
            Endpoint::new("host.test", 0),
            Err(TrustError::InvalidEndpoint)
        );
        for host in ["999.1.1.1", "127.1", "12345", "1.2.3.4.5"] {
            assert_eq!(Endpoint::new(host, 3389), Err(TrustError::InvalidEndpoint));
        }
        for host in ["127.0.0.1", "::1", "123.example.com"] {
            assert!(Endpoint::new(host, 3389).is_ok(), "{host}");
        }
    }

    #[test]
    fn known_pin_allows_auth_and_only_success_activates() {
        let (mut fixture, peer) = connecting(Some(pin([1; 32])));
        fixture.send(Event::Presented(peer)).unwrap();
        assert_eq!(fixture.state.0, Phase::ReadyToAuthenticate(peer));
        assert_eq!(fixture.calls, Calls::default());
        fixture.send(Event::BeginAuth(peer)).unwrap();
        assert_eq!(fixture.state.0, Phase::Authenticating(peer));
        fixture.send(Event::AuthFinished(peer, Ok(()))).unwrap();
        assert_eq!(fixture.state.0, Phase::Active);
        fixture.send(Event::Close).unwrap();
        assert_eq!(fixture.state.0, Phase::Closed);
        assert_eq!(
            fixture.calls,
            Calls {
                credentials: 1,
                auth: 1
            }
        );
    }

    #[test]
    fn unknown_requires_explicit_approval() {
        let (mut fixture, peer, _) = pending();
        assert_eq!(
            fixture.send(Event::BeginAuth(peer)),
            Err(TrustError::InvalidTransition)
        );
        fixture.assert_blocked(peer);

        let (mut fixture, peer, id) = pending();
        assert_eq!(
            fixture.state.decide(id, Decision::ApproveOnce),
            DecisionOutcome::Applied
        );
        assert_eq!(fixture.calls, Calls::default());
        fixture.send(Event::BeginAuth(peer)).unwrap();
        assert_eq!(fixture.state.0, Phase::Authenticating(peer));
        assert_eq!(
            fixture.calls,
            Calls {
                credentials: 1,
                auth: 1
            }
        );
    }

    #[test]
    fn rejection_and_cancellation_block_authentication() {
        let (mut fixture, peer, id) = pending();
        assert_eq!(
            fixture.state.decide(id, Decision::Reject),
            DecisionOutcome::Applied
        );
        fixture.assert_blocked(peer);

        let (mut fixture, peer, _) = pending();
        assert_eq!(fixture.send(Event::Cancel), Err(TrustError::Cancelled));
        fixture.assert_blocked(peer);

        let (mut fixture, peer, id) = pending();
        assert_eq!(
            fixture.state.decide(id, Decision::ApproveOnce),
            DecisionOutcome::Applied
        );
        assert_eq!(fixture.send(Event::Cancel), Err(TrustError::Cancelled));
        fixture.assert_blocked(peer);

        let (mut fixture, peer) = connecting(Some(pin([1; 32])));
        fixture.send(Event::Presented(peer)).unwrap();
        assert_eq!(fixture.send(Event::Cancel), Err(TrustError::Cancelled));
        fixture.assert_blocked(peer);
    }

    #[test]
    fn stale_decisions_do_not_change_another_attempt_with_the_same_peer() {
        let (mut a, a_peer, token_a) = pending();
        let (mut b, b_peer, token_b) = pending();
        assert_ne!(token_a, token_b);
        assert_eq!(a_peer.attempt.endpoint, b_peer.attempt.endpoint);
        assert_eq!(a_peer.fingerprint, b_peer.fingerprint);
        let b_snapshot = b.state.snapshot();
        for decision in [Decision::Cancel, Decision::ApproveOnce, Decision::Reject] {
            assert_eq!(
                b.state.decide(token_a, decision),
                DecisionOutcome::IgnoredStale
            );
            assert_eq!(b.state.snapshot(), b_snapshot);
            assert_eq!(b.calls, Calls::default());
        }
        assert_eq!(
            a.state.decide(token_a, Decision::Cancel),
            DecisionOutcome::Applied
        );
        a.assert_blocked(a_peer);
        assert_eq!(
            b.state.decide(token_b, Decision::Reject),
            DecisionOutcome::Applied
        );
        b.assert_blocked(b_peer);
    }

    #[test]
    fn replay_after_approval_leaves_the_auth_grant_intact() {
        let (mut fixture, peer, token) = pending();
        assert_eq!(
            fixture.state.decide(token, Decision::ApproveOnce),
            DecisionOutcome::Applied
        );
        for decision in [Decision::Cancel, Decision::ApproveOnce, Decision::Reject] {
            assert_eq!(
                fixture.state.decide(token, decision),
                DecisionOutcome::IgnoredStale
            );
            assert_eq!(fixture.state.0, Phase::ReadyToAuthenticate(peer));
            assert_eq!(fixture.calls, Calls::default());
        }
        fixture.send(Event::BeginAuth(peer)).unwrap();
        assert_eq!(
            fixture.send(Event::BeginAuth(peer)),
            Err(TrustError::InvalidTransition)
        );
        assert_eq!(
            fixture.calls,
            Calls {
                credentials: 1,
                auth: 1
            }
        );
    }

    #[test]
    fn begin_auth_requires_the_same_attempt_endpoint_certificate_and_transport() {
        let (_, stale, _) = pending();
        let wrong_port = Endpoint::new("host.test", 3390).unwrap();
        for (id, endpoint, connection, fingerprint, error) in [
            (
                Some(stale.attempt.id),
                None,
                transport(1),
                [1; 32],
                TrustError::WrongAttempt,
            ),
            (
                None,
                Some(wrong_port),
                transport(1),
                [1; 32],
                TrustError::WrongAttempt,
            ),
            (
                None,
                None,
                transport(2),
                [1; 32],
                TrustError::WrongTransport,
            ),
            (
                None,
                None,
                transport(1),
                [2; 32],
                TrustError::CertificateMismatch,
            ),
        ] {
            let (mut fixture, peer, challenge) = pending();
            let different = Peer {
                attempt: Attempt {
                    id: id.unwrap_or(peer.attempt.id),
                    endpoint: endpoint.unwrap_or(peer.attempt.endpoint),
                    transport: connection,
                },
                fingerprint,
            };
            assert_eq!(
                fixture.state.decide(challenge, Decision::ApproveOnce),
                DecisionOutcome::Applied
            );
            assert_eq!(fixture.send(Event::BeginAuth(different)), Err(error));
            fixture.assert_blocked(peer);
        }
    }

    #[test]
    fn changed_pin_blocks_authentication() {
        let (mut fixture, peer) = connecting(Some(pin([2; 32])));
        assert_eq!(
            fixture.send(Event::Presented(peer)),
            Err(TrustError::CertificateMismatch)
        );
        let (_, _, stale) = pending();
        let blocked = Some(TrustSnapshot::Blocked {
            endpoint: peer.attempt.endpoint,
            old_sha256: [2; 32],
            new_sha256: peer.fingerprint,
        });
        assert_eq!(fixture.state.snapshot(), blocked);
        assert_eq!(
            fixture.state.decide(stale, Decision::ApproveOnce),
            DecisionOutcome::IgnoredStale
        );
        assert_eq!(fixture.state.snapshot(), blocked);
        assert_eq!(
            fixture.send(Event::BeginAuth(peer)),
            Err(TrustError::InvalidTransition)
        );
        fixture.assert_blocked(peer);
    }

    #[test]
    fn pin_for_another_port_blocks_the_attempt() {
        let (_, peer) = connecting(None);
        let pin = Certificate {
            endpoint: Endpoint::new("host.test", 3390).unwrap(),
            fingerprint: peer.fingerprint,
        };
        let mut fixture = Fixture::new();
        assert_eq!(
            fixture
                .state
                .connect(peer.attempt.endpoint, Some(pin), transport(1)),
            Err(TrustError::WrongAttempt)
        );
        fixture.assert_blocked(peer);
    }

    #[test]
    fn successful_auth_callback_from_another_transport_cannot_activate() {
        let (mut fixture, peer, id) = pending();
        assert_eq!(
            fixture.state.decide(id, Decision::ApproveOnce),
            DecisionOutcome::Applied
        );
        fixture.send(Event::BeginAuth(peer)).unwrap();
        let mut different = peer;
        different.attempt.transport = transport(2);

        assert_eq!(
            fixture.send(Event::AuthFinished(different, Ok(()))),
            Err(TrustError::WrongTransport)
        );
        assert_eq!(fixture.state.0, Phase::Closed);
    }

    #[test]
    fn successful_auth_callback_after_cancel_cannot_activate() {
        let (mut fixture, peer, id) = pending();
        assert_eq!(
            fixture.state.decide(id, Decision::ApproveOnce),
            DecisionOutcome::Applied
        );
        fixture.send(Event::BeginAuth(peer)).unwrap();
        assert_eq!(fixture.send(Event::Cancel), Err(TrustError::Cancelled));

        assert_eq!(
            fixture.send(Event::AuthFinished(peer, Ok(()))),
            Err(TrustError::InvalidTransition)
        );
        assert_eq!(fixture.state.0, Phase::Closed);
    }

    #[test]
    fn repeated_begin_auth_and_failed_auth_close_the_attempt() {
        let (mut fixture, peer, id) = pending();
        assert_eq!(
            fixture.state.decide(id, Decision::ApproveOnce),
            DecisionOutcome::Applied
        );
        fixture.send(Event::BeginAuth(peer)).unwrap();
        assert_eq!(
            fixture.send(Event::BeginAuth(peer)),
            Err(TrustError::InvalidTransition)
        );
        assert_eq!(
            fixture.send(Event::AuthFinished(peer, Ok(()))),
            Err(TrustError::InvalidTransition)
        );
        assert_eq!(fixture.state.0, Phase::Closed);
        assert_eq!(
            fixture.calls,
            Calls {
                credentials: 1,
                auth: 1
            }
        );

        let (mut fixture, peer, id) = pending();
        assert_eq!(
            fixture.state.decide(id, Decision::ApproveOnce),
            DecisionOutcome::Applied
        );
        fixture.send(Event::BeginAuth(peer)).unwrap();
        assert_eq!(
            fixture.send(Event::AuthFinished(peer, Err(()))),
            Err(TrustError::AuthenticationFailed)
        );
        assert_eq!(
            fixture.send(Event::AuthFinished(peer, Ok(()))),
            Err(TrustError::InvalidTransition)
        );
        assert_eq!(fixture.state.0, Phase::Closed);
        assert_eq!(
            fixture.calls,
            Calls {
                credentials: 1,
                auth: 1
            }
        );
    }
}
