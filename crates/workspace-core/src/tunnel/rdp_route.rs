//! Pure RDP-over-SSH route review policy. No network, process, credential or
//! trust-store operation occurs here. A future transport must supply actual
//! verified observations and independently enforce SSH/TLS/NLA before auth.

use super::{ForwardTarget, LocalForward, ProxyJumpHop, validate_host};
use crate::rdp::{CertificateFingerprint, Endpoint, evaluate_certificate};
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    num::NonZeroU64,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RouteEnvironment {
    Development,
    Staging,
    Production,
}

/// Exact, already-resolved account context; no password or vault handles.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RdpAccountIdentity {
    username: String,
    domain: String,
}

impl RdpAccountIdentity {
    pub fn new(username: &str, domain: &str) -> Result<Self, &'static str> {
        if username.is_empty()
            || username.trim() != username
            || domain.trim() != domain
            || (!domain.is_empty() && username.contains('@'))
            || [username, domain].iter().any(|value| {
                value.len() > 128 || value.contains('\\') || value.chars().any(char::is_control)
            })
        {
            return Err("Invalid RDP account identity.");
        }
        Ok(Self {
            username: username.to_owned(),
            domain: domain.to_owned(),
        })
    }

    pub fn username(&self) -> &str {
        &self.username
    }

    pub fn domain(&self) -> &str {
        &self.domain
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SshHostKeyPin(pub [u8; 32]);

/// One ordered SSH hop and expected *SSH* public-key fingerprint. This value
/// is a data description, not evidence that a host key has been verified.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RdpBastionHop {
    endpoint: Endpoint,
    user: String,
    key: SshHostKeyPin,
}

impl RdpBastionHop {
    pub fn new(
        host: &str,
        port: u16,
        user: &str,
        expected_ssh_key: SshHostKeyPin,
    ) -> Result<Self, &'static str> {
        // Reuse existing SSH hop syntax validation; do not set its trust flag.
        let hop = ProxyJumpHop::new(host, port, user)?;
        let host = canonical_host(&hop.host)?;
        Ok(Self {
            endpoint: Endpoint::new(&host, hop.port)?,
            user: hop.user,
            key: expected_ssh_key,
        })
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    pub fn user(&self) -> &str {
        &self.user
    }

    pub fn key(&self) -> SshHostKeyPin {
        self.key
    }
}

pub(super) fn canonical_host(host: &str) -> Result<String, &'static str> {
    let canonical = validate_host(host)?;
    // Treat IPv4-mapped IPv6 as its IPv4 equivalent for loop detection.
    if let Ok(ip) = canonical.parse::<IpAddr>() {
        return Ok(ip.to_canonical().to_string());
    }
    // Avoid alternate numeric IPv4 spellings that some network stacks
    // interpret as addresses (including loopback) instead of DNS labels.
    if canonical.split('.').all(|label| {
        label.bytes().all(|byte| byte.is_ascii_digit())
            || label.strip_prefix("0x").is_some_and(|hex| {
                !hex.is_empty() && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
    }) {
        return Err("Ambiguous numeric route host.");
    }
    Ok(canonical)
}

pub(super) fn original_target(host: &str, port: u16) -> Result<Endpoint, &'static str> {
    let host = canonical_host(host)?;
    if host == "localhost"
        || host.ends_with(".localhost")
        || host
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback() || ip.is_unspecified() || ip.is_multicast())
    {
        return Err(
            "Original RDP certificate endpoint must identify the destination, not loopback or an unspecified address.",
        );
    }
    Endpoint::new(&host, port)
}

/// Immutable profile/account/route snapshot. The original endpoint is not the
/// local forwarding socket and must be the key for RDP certificate lookup.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RdpTunnelRoute {
    profile_id: String,
    environment: RouteEnvironment,
    original_endpoint: Endpoint,
    account: RdpAccountIdentity,
    hops: Vec<RdpBastionHop>,
    local_port: u16,
}

impl RdpTunnelRoute {
    pub fn new(
        profile_id: &str,
        environment: RouteEnvironment,
        rdp_host: &str,
        rdp_port: u16,
        account: RdpAccountIdentity,
        hops: Vec<RdpBastionHop>,
        local_port: u16,
    ) -> Result<Self, &'static str> {
        if profile_id.trim() != profile_id
            || profile_id.is_empty()
            || profile_id.len() > 128
            || profile_id.chars().any(char::is_control)
        {
            return Err("Invalid route profile identity.");
        }
        let original_endpoint = original_target(rdp_host, rdp_port)?;
        if hops.is_empty() || hops.len() > 8 {
            return Err("RDP tunnel route requires between 1 and 8 bastions.");
        }
        for (index, hop) in hops.iter().enumerate() {
            // Endpoint equality ignores account changes: a return to the same
            // network endpoint is still a loop, even with a different login.
            if hop.endpoint == original_endpoint
                || hops[..index]
                    .iter()
                    .any(|previous| previous.endpoint == hop.endpoint)
            {
                return Err("RDP tunnel route repeats an endpoint.");
            }
        }
        LocalForward::new(
            local_port,
            ForwardTarget::new(&original_endpoint.address, original_endpoint.port)?,
        )?;
        Ok(Self {
            profile_id: profile_id.to_owned(),
            environment,
            original_endpoint,
            account,
            hops,
            local_port,
        })
    }

    pub fn original_certificate_endpoint(&self) -> &Endpoint {
        &self.original_endpoint
    }

    pub fn account(&self) -> &RdpAccountIdentity {
        &self.account
    }

    pub fn hops(&self) -> &[RdpBastionHop] {
        &self.hops
    }

    /// Socket address solely for the local transport. It must not be used
    /// as the certificate endpoint or credential lookup key.
    pub fn transport_endpoint(&self) -> SocketAddr {
        SocketAddr::from((Ipv4Addr::LOCALHOST, self.local_port))
    }

    /// The destination of the planned local forward (does not create it).
    pub fn local_forward(&self) -> LocalForward {
        LocalForward {
            local_port: self.local_port,
            target: ForwardTarget {
                host: self.original_endpoint.address.clone(),
                port: self.original_endpoint.port,
            },
        }
    }

    /// Bind a previously independently verified RDP certificate pin to this
    /// exact route and attempt. No unknown-certificate approval is simulated.
    pub fn review(
        &self,
        attempt: NonZeroU64,
        expected_certificate: CertificateFingerprint,
    ) -> RdpRouteReview {
        RdpRouteReview {
            route: self.clone(),
            attempt,
            expected_certificate,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RouteReviewError {
    ChangedRoute,
    StaleAttempt,
    WrongTransportEndpoint,
    WrongCertificateEndpoint,
    ChangedAccount,
    MissingOrExtraHop,
    HopIdentityOrKeyMismatch { index: usize },
    CertificateMismatch,
}

/// Actual observations for a future transport adapter. Supplying these values
/// is not proof of verification; the adapter must enforce that separately.
pub struct RdpRouteObservation<'a> {
    pub attempt: NonZeroU64,
    pub transport_endpoint: SocketAddr,
    pub certificate_endpoint: &'a Endpoint,
    pub account: &'a RdpAccountIdentity,
    pub hops: &'a [RdpBastionHop],
    pub certificate: CertificateFingerprint,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RdpRouteReview {
    route: RdpTunnelRoute,
    attempt: NonZeroU64,
    expected_certificate: CertificateFingerprint,
}

impl RdpRouteReview {
    /// Compare a reviewed snapshot against current route selection and actual
    /// observation context. A different route/account/attempt/key/endpoint
    /// invalidates the review. No fallback or network action is provided.
    pub fn check(
        &self,
        current: &RdpTunnelRoute,
        observed: &RdpRouteObservation<'_>,
    ) -> Result<(), RouteReviewError> {
        if &self.route != current {
            return Err(RouteReviewError::ChangedRoute);
        }
        if self.attempt != observed.attempt {
            return Err(RouteReviewError::StaleAttempt);
        }
        if self.route.transport_endpoint() != observed.transport_endpoint {
            return Err(RouteReviewError::WrongTransportEndpoint);
        }
        if &self.route.original_endpoint != observed.certificate_endpoint {
            return Err(RouteReviewError::WrongCertificateEndpoint);
        }
        if &self.route.account != observed.account {
            return Err(RouteReviewError::ChangedAccount);
        }
        if self.route.hops.len() != observed.hops.len() {
            return Err(RouteReviewError::MissingOrExtraHop);
        }
        for (index, (expected, actual)) in self.route.hops.iter().zip(observed.hops).enumerate() {
            if expected != actual {
                return Err(RouteReviewError::HopIdentityOrKeyMismatch { index });
            }
        }
        if !evaluate_certificate(Some(self.expected_certificate), observed.certificate)
            .allows_connection()
        {
            return Err(RouteReviewError::CertificateMismatch);
        }
        Ok(())
    }
}
