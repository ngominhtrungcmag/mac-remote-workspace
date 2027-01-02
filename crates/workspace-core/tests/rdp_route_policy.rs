use std::num::NonZeroU64;
use workspace_core::{
    rdp::{CertificateFingerprint, Endpoint},
    tunnel::{
        RdpJumpTunnelConfig,
        rdp_route::{
            RdpAccountIdentity, RdpBastionHop, RdpRouteObservation, RdpTunnelRoute,
            RouteEnvironment, RouteReviewError, SshHostKeyPin,
        },
    },
};

fn hop(host: &str, port: u16, user: &str, key: u8) -> RdpBastionHop {
    RdpBastionHop::new(host, port, user, SshHostKeyPin([key; 32])).unwrap()
}

fn account(name: &str) -> RdpAccountIdentity {
    RdpAccountIdentity::new(name, "FIXTURE").unwrap()
}

fn route_with(
    profile: &str,
    environment: RouteEnvironment,
    endpoint: &str,
    account: RdpAccountIdentity,
    hops: Vec<RdpBastionHop>,
    local_port: u16,
) -> Result<RdpTunnelRoute, &'static str> {
    RdpTunnelRoute::new(
        profile,
        environment,
        endpoint,
        3389,
        account,
        hops,
        local_port,
    )
}

fn route() -> RdpTunnelRoute {
    route_with(
        "fixture-profile",
        RouteEnvironment::Staging,
        "desktop.example.test",
        account("qa"),
        vec![
            hop("bastion-a.example.test", 22, "operator", 1),
            hop("bastion-b.example.test", 2222, "relay", 2),
        ],
        13389,
    )
    .unwrap()
}

fn attempt(n: u64) -> NonZeroU64 {
    NonZeroU64::new(n).unwrap()
}

fn observed(route: &RdpTunnelRoute) -> RdpRouteObservation<'_> {
    RdpRouteObservation {
        attempt: attempt(1),
        transport_endpoint: route.transport_endpoint(),
        certificate_endpoint: route.original_certificate_endpoint(),
        account: route.account(),
        hops: route.hops(),
        certificate: CertificateFingerprint([3; 32]),
    }
}

#[test]
fn valid_two_hop_route_keeps_original_target_separate_from_loopback() {
    let route = route();
    let target = route.original_certificate_endpoint();
    assert_eq!(target.address, "desktop.example.test");
    assert_eq!(target.port, 3389);
    assert_eq!(route.transport_endpoint().to_string(), "127.0.0.1:13389");
    assert_eq!(
        route.local_forward().argument(),
        "127.0.0.1:13389:desktop.example.test:3389"
    );
    assert_eq!(route.hops().len(), 2);
    assert_eq!(route.hops()[1].user(), "relay");
    let review = route.review(attempt(1), CertificateFingerprint([3; 32]));
    assert_eq!(review.check(&route, &observed(&route)), Ok(()));
}

#[test]
fn refuses_loopback_identity_and_repeated_or_alias_endpoints() {
    for target in [
        "localhost",
        "foo.localhost",
        "127.0.0.2",
        "::1",
        "::ffff:127.0.0.1",
        "0.0.0.0",
        "::",
        "127.1",
        "127.000.000.001",
        "2130706433",
        "0x7f000001",
    ] {
        assert!(
            route_with(
                "p",
                RouteEnvironment::Development,
                target,
                account("qa"),
                route().hops().to_vec(),
                13389
            )
            .is_err(),
            "accepted non-original target {target}"
        );
    }
    for hops in [
        vec![],
        vec![
            hop("BASTION.example.test", 22, "first", 1),
            hop("bastion.example.test", 22, "second", 2),
        ],
        vec![
            hop("192.0.2.7", 22, "first", 1),
            hop("::ffff:192.0.2.7", 22, "second", 2),
        ],
        vec![hop("desktop.example.test", 3389, "first", 1)],
        (1..=9)
            .map(|i| hop(&format!("bastion-{i}.example.test"), 22, "first", 1))
            .collect(),
    ] {
        assert!(
            route_with(
                "p",
                RouteEnvironment::Development,
                "desktop.example.test",
                account("qa"),
                hops,
                13389
            )
            .is_err()
        );
    }
    assert!(
        route_with(
            "p",
            RouteEnvironment::Development,
            "desktop.example.test",
            account("qa"),
            route().hops().to_vec(),
            80
        )
        .is_err()
    );
    assert!(
        RdpBastionHop::new("bastion.example.test", 22, "-bad", SshHostKeyPin([1; 32])).is_err()
    );
    assert!(RdpAccountIdentity::new("domain\\qa", "").is_err());
    assert!(RdpAccountIdentity::new("qa@example.test", "FIXTURE").is_err());
    assert!(RdpAccountIdentity::new(" qa", "").is_err());
}

#[test]
fn stale_review_rejects_changed_profile_environment_route_account_or_local_port() {
    let original = route();
    let review = original.review(attempt(1), CertificateFingerprint([3; 32]));
    let mut reversed = original.hops().to_vec();
    reversed.reverse();
    let candidates = [
        route_with(
            "other",
            RouteEnvironment::Staging,
            "desktop.example.test",
            account("qa"),
            original.hops().to_vec(),
            13389,
        ),
        route_with(
            "fixture-profile",
            RouteEnvironment::Production,
            "desktop.example.test",
            account("qa"),
            original.hops().to_vec(),
            13389,
        ),
        route_with(
            "fixture-profile",
            RouteEnvironment::Staging,
            "other.example.test",
            account("qa"),
            original.hops().to_vec(),
            13389,
        ),
        route_with(
            "fixture-profile",
            RouteEnvironment::Staging,
            "desktop.example.test",
            account("other"),
            original.hops().to_vec(),
            13389,
        ),
        route_with(
            "fixture-profile",
            RouteEnvironment::Staging,
            "desktop.example.test",
            account("qa"),
            reversed,
            13389,
        ),
        route_with(
            "fixture-profile",
            RouteEnvironment::Staging,
            "desktop.example.test",
            account("qa"),
            original.hops().to_vec(),
            13390,
        ),
    ];
    for candidate in candidates {
        let candidate = candidate.unwrap();
        assert_eq!(
            review.check(&candidate, &observed(&candidate)),
            Err(RouteReviewError::ChangedRoute)
        );
    }
    let mut observation = observed(&original);
    observation.attempt = attempt(2);
    assert_eq!(
        review.check(&original, &observation),
        Err(RouteReviewError::StaleAttempt)
    );
}

#[test]
fn original_certificate_endpoint_and_credential_context_are_exact() {
    let route = route();
    let review = route.review(attempt(1), CertificateFingerprint([3; 32]));
    let loopback = Endpoint::new("127.0.0.1", 13389).unwrap();
    let mut observation = observed(&route);
    observation.certificate_endpoint = &loopback;
    assert_eq!(
        review.check(&route, &observation),
        Err(RouteReviewError::WrongCertificateEndpoint)
    );
    let wrong_port = Endpoint::new("desktop.example.test", 3390).unwrap();
    observation.certificate_endpoint = &wrong_port;
    assert_eq!(
        review.check(&route, &observation),
        Err(RouteReviewError::WrongCertificateEndpoint)
    );
    observation = observed(&route);
    observation.transport_endpoint = "127.0.0.1:13390".parse().unwrap();
    assert_eq!(
        review.check(&route, &observation),
        Err(RouteReviewError::WrongTransportEndpoint)
    );
    observation = observed(&route);
    let other = account("QA");
    observation.account = &other;
    assert_eq!(
        review.check(&route, &observation),
        Err(RouteReviewError::ChangedAccount)
    );
    observation = observed(&route);
    observation.certificate = CertificateFingerprint([9; 32]);
    assert_eq!(
        review.check(&route, &observation),
        Err(RouteReviewError::CertificateMismatch)
    );
}

#[test]
fn every_ordered_hop_requires_same_endpoint_account_and_public_key() {
    let route = route();
    let review = route.review(attempt(1), CertificateFingerprint([3; 32]));
    let mut observation = observed(&route);
    observation.hops = &route.hops()[..1];
    assert_eq!(
        review.check(&route, &observation),
        Err(RouteReviewError::MissingOrExtraHop)
    );
    for second in [
        hop("bastion-b.example.test", 2222, "relay", 7),
        hop("bastion-b.example.test", 2222, "other", 2),
        hop("bastion-b.example.test", 22, "relay", 2),
    ] {
        let hops = [route.hops()[0].clone(), second];
        observation = observed(&route);
        observation.hops = &hops;
        assert_eq!(
            review.check(&route, &observation),
            Err(RouteReviewError::HopIdentityOrKeyMismatch { index: 1 })
        );
    }
}

#[test]
fn legacy_single_hop_factory_cannot_confuse_transport_and_certificate_identity() {
    let cfg = RdpJumpTunnelConfig::new(
        "bastion.example.test",
        22,
        "relay",
        "desktop.example.test",
        3389,
        13389,
    )
    .unwrap();
    assert_eq!(cfg.jump_identity(), ("bastion.example.test", 22, "relay"));
    assert_eq!(cfg.rdp_connect_endpoint(), ("127.0.0.1", 13389));
    assert_eq!(
        cfg.original_certificate_endpoint(),
        Endpoint::new("desktop.example.test", 3389).unwrap()
    );
    assert!(
        RdpJumpTunnelConfig::new(
            "bastion.example.test",
            22,
            "relay",
            "LOCALHOST",
            3389,
            13389
        )
        .is_err()
    );
    assert!(
        RdpJumpTunnelConfig::new(
            "bastion.example.test",
            3389,
            "relay",
            "BASTION.example.test",
            3389,
            13389
        )
        .is_err()
    );
}
