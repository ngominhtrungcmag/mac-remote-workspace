//! Offline certificate trust and authentication ordering for a single attempt.

use std::net::IpAddr;
use std::num::{NonZeroU16, NonZeroU64};
use std::sync::atomic::{AtomicU64, Ordering};

type Fingerprint = [u8; 32];
static NEXT_ATTEMPT: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Endpoint<'a> {
    host: &'a str,
    port: NonZeroU16,
}

impl<'a> Endpoint<'a> {
    fn new(host: &'a str, port: u16) -> Result<Self, TrustError> {
        let canonical = if let Ok(ip) = host.parse::<IpAddr>() {
            host == ip.to_string()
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Attempt<'a> {
    id: NonZeroU64,
    endpoint: Endpoint<'a>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Certificate<'a> {
    endpoint: Endpoint<'a>,
    fingerprint: Fingerprint,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Peer<'a> {
    attempt: Attempt<'a>,
    fingerprint: Fingerprint,
}

impl Peer<'_> {
    fn check(self, presented: Self) -> Result<(), TrustError> {
        if self.attempt != presented.attempt {
            return Err(TrustError::WrongAttempt);
        }
        if self.fingerprint != presented.fingerprint {
            return Err(TrustError::CertificateMismatch);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TrustError {
    InvalidEndpoint,
    AttemptsExhausted,
    WrongAttempt,
    CertificateMismatch,
    InvalidTransition,
    Rejected,
    Cancelled,
}

#[derive(Debug, PartialEq, Eq)]
enum State<'a> {
    Idle,
    Connecting(Attempt<'a>, Option<Certificate<'a>>),
    AwaitingTrust(Peer<'a>),
    Authenticating(Peer<'a>),
    Active,
    Closed,
}

#[derive(Clone, Copy)]
enum Event<'a> {
    Presented(Peer<'a>),
    Approve(Peer<'a>),
    Reject(Peer<'a>),
    Authenticate(Peer<'a>),
    Cancel,
    Close,
}

impl<'a> State<'a> {
    fn connect(
        &mut self,
        endpoint: Endpoint<'a>,
        pin: Option<Certificate<'a>>,
    ) -> Result<Attempt<'a>, TrustError> {
        if std::mem::replace(self, Self::Closed) != Self::Idle {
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
        let attempt = Attempt { id, endpoint };
        *self = Self::Connecting(attempt, pin);
        Ok(attempt)
    }

    fn apply(&mut self, event: Event<'a>) -> Result<(), TrustError> {
        // Leave the attempt closed on every failed transition.
        let previous = std::mem::replace(self, Self::Closed);
        *self = match (previous, event) {
            (Self::Closed, _) => return Err(TrustError::InvalidTransition),
            (_, Event::Cancel) => return Err(TrustError::Cancelled),
            (Self::Connecting(attempt, pin), Event::Presented(peer)) => {
                if attempt != peer.attempt {
                    return Err(TrustError::WrongAttempt);
                }
                match pin {
                    Some(pin) if pin.fingerprint == peer.fingerprint => Self::Authenticating(peer),
                    Some(_) => return Err(TrustError::CertificateMismatch),
                    None => Self::AwaitingTrust(peer),
                }
            }
            (Self::AwaitingTrust(expected), Event::Approve(peer)) => {
                expected.check(peer)?;
                Self::Authenticating(peer)
            }
            (Self::AwaitingTrust(expected), Event::Reject(peer)) => {
                expected.check(peer)?;
                return Err(TrustError::Rejected);
            }
            (Self::Authenticating(expected), Event::Authenticate(peer)) => {
                expected.check(peer)?;
                Self::Active
            }
            (Self::Active, Event::Close) => Self::Closed,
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
                state: State::Idle,
                calls: Calls::default(),
            }
        }

        fn send(&mut self, event: Event<'a>) -> Result<(), TrustError> {
            self.state.apply(event)?;
            if matches!(event, Event::Authenticate(_)) {
                self.calls.credentials += 1;
                self.calls.auth += 1;
            }
            Ok(())
        }

        fn assert_blocked(&mut self, peer: Peer<'a>) {
            assert_eq!(self.state, State::Closed);
            assert_eq!(
                self.send(Event::Authenticate(peer)),
                Err(TrustError::InvalidTransition)
            );
            assert_eq!(self.calls, Calls::default());
        }
    }

    fn endpoint(host: &str) -> Endpoint<'_> {
        Endpoint::new(host, 3389).unwrap()
    }

    fn pending() -> (Fixture<'static>, Peer<'static>) {
        let mut fixture = Fixture::new();
        let peer = Peer {
            attempt: fixture.state.connect(endpoint("host.test"), None).unwrap(),
            fingerprint: [1; 32],
        };
        fixture.send(Event::Presented(peer)).unwrap();
        assert_eq!(fixture.state, State::AwaitingTrust(peer));
        assert_eq!(fixture.calls, Calls::default());
        (fixture, peer)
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
        assert!(Endpoint::new("::1", 3389).is_ok());
    }

    #[test]
    fn known_pin_allows_one_authentication() {
        let pin = Certificate {
            endpoint: endpoint("host.test"),
            fingerprint: [1; 32],
        };
        let mut fixture = Fixture::new();
        let peer = Peer {
            attempt: fixture.state.connect(pin.endpoint, Some(pin)).unwrap(),
            fingerprint: pin.fingerprint,
        };
        fixture.send(Event::Presented(peer)).unwrap();
        assert_eq!(fixture.state, State::Authenticating(peer));
        assert_eq!(fixture.calls, Calls::default());
        fixture.send(Event::Authenticate(peer)).unwrap();
        assert_eq!(fixture.state, State::Active);
        fixture.send(Event::Close).unwrap();
        assert_eq!(
            fixture.send(Event::Authenticate(peer)),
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
    fn unknown_requires_explicit_approval() {
        let (mut fixture, peer) = pending();
        assert_eq!(
            fixture.send(Event::Authenticate(peer)),
            Err(TrustError::InvalidTransition)
        );
        fixture.assert_blocked(peer);

        let (mut fixture, peer) = pending();
        fixture.send(Event::Approve(peer)).unwrap();
        assert_eq!(fixture.calls, Calls::default());
        fixture.send(Event::Authenticate(peer)).unwrap();
        assert_eq!(fixture.state, State::Active);
        assert_eq!(
            fixture.calls,
            Calls {
                credentials: 1,
                auth: 1
            }
        );
    }

    #[test]
    fn rejection_cancellation_and_replay_block_authentication() {
        for cancel in [false, true] {
            let (mut fixture, peer) = pending();
            let (event, error) = if cancel {
                (Event::Cancel, TrustError::Cancelled)
            } else {
                (Event::Reject(peer), TrustError::Rejected)
            };
            assert_eq!(fixture.send(event), Err(error));
            assert_eq!(
                fixture.send(Event::Approve(peer)),
                Err(TrustError::InvalidTransition)
            );
            fixture.assert_blocked(peer);
        }

        for cancel in [false, true] {
            let (mut fixture, peer) = pending();
            let (event, error) = if cancel {
                (Event::Cancel, TrustError::Cancelled)
            } else {
                (Event::Approve(peer), TrustError::InvalidTransition)
            };
            fixture.send(Event::Approve(peer)).unwrap();
            assert_eq!(fixture.send(event), Err(error));
            fixture.assert_blocked(peer);
        }
    }

    #[test]
    fn approval_and_authentication_require_the_same_peer() {
        let (_, stale) = pending();
        for (id, endpoint, fingerprint, error) in [
            (
                Some(stale.attempt.id),
                None,
                [1; 32],
                TrustError::WrongAttempt,
            ),
            (
                None,
                Some(endpoint("other.test")),
                [1; 32],
                TrustError::WrongAttempt,
            ),
            (None, None, [2; 32], TrustError::CertificateMismatch),
        ] {
            let changed = |expected: Peer<'static>| Peer {
                attempt: Attempt {
                    id: id.unwrap_or(expected.attempt.id),
                    endpoint: endpoint.unwrap_or(expected.attempt.endpoint),
                },
                fingerprint,
            };
            let (mut fixture, expected) = pending();
            let different = changed(expected);
            assert_eq!(fixture.send(Event::Approve(different)), Err(error));
            fixture.assert_blocked(expected);

            let (mut fixture, expected) = pending();
            let different = changed(expected);
            fixture.send(Event::Approve(expected)).unwrap();
            assert_eq!(fixture.send(Event::Authenticate(different)), Err(error));
            fixture.assert_blocked(expected);
        }
    }

    #[test]
    fn changed_pin_blocks_approval_and_authentication() {
        let pin = Certificate {
            endpoint: endpoint("host.test"),
            fingerprint: [2; 32],
        };
        let mut fixture = Fixture::new();
        let peer = Peer {
            attempt: fixture.state.connect(pin.endpoint, Some(pin)).unwrap(),
            fingerprint: [1; 32],
        };
        assert_eq!(
            fixture.send(Event::Presented(peer)),
            Err(TrustError::CertificateMismatch)
        );
        assert_eq!(
            fixture.send(Event::Approve(peer)),
            Err(TrustError::InvalidTransition)
        );
        fixture.assert_blocked(peer);
    }

    #[test]
    fn pin_for_another_port_blocks_the_attempt() {
        let (_, peer) = pending();
        let pin = Certificate {
            endpoint: Endpoint::new("host.test", 3390).unwrap(),
            fingerprint: peer.fingerprint,
        };
        let mut fixture = Fixture::new();
        assert_eq!(
            fixture.state.connect(peer.attempt.endpoint, Some(pin)),
            Err(TrustError::WrongAttempt)
        );
        fixture.assert_blocked(peer);
    }
}
