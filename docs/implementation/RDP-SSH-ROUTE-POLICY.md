# RDP through SSH: reviewed route policy (#29)

Status: **pure descriptor and comparison policy only**. RDP through an
SSH bastion is not enabled by this change. No tunnel, helper, external
RDP client, credential lookup, trust-store write or network operation is
performed. Existing direct RDP and RD Gateway paths are unchanged.
A named bastion inventory, SSH/SFTP route persistence, SOCKS/HTTP policy,
UI diagnostics and real RDP integration remain open.

Scope: US-006/008/021, FR-005/006/019/021, TC-004/005/014/015, SEC-T03/06.
The new model lives in `workspace_core::tunnel::rdp_route`.

## Identity boundary

A route snapshot includes profile ID, environment, canonical original RDP
host/port, exact Windows account/domain identity (no password), ordered
one-to-eight SSH hops (endpoint, SSH user and expected SSH public-key
fingerprint) and local loopback forwarding port. Route values are
immutable after validation. Duplicate endpoint/loop detection is
case-insensitive for DNS names and canonical for IPs including IPv4-mapped
IPv6. Alternate numeric address spellings, unspecified/multicast and
loopback certificate targets are rejected. It is not DNS alias resolution;
the eventual transport must validate actual resolved route and host pins.

The local transport socket is a separate `SocketAddr` (127.0.0.1 only);
`original_certificate_endpoint()` returns the original destination
identity. The older one-hop constructor still provides a forwarding
description; its values are now private and both endpoint accessors
explicitly distinguished. Neither is authority to open a connection.

A review snapshot binds a previously independently verified RDP
certificate fingerprint and nonzero attempt ID to the selected route.
`check` requires the exact current route and actual observations:
transport endpoint, original certificate endpoint, account, every
ordered hop identity/key and certificate fingerprint. Changed profile,
environment, account, route order, port, attempt, missing/extra hop,
changed hop key or changed certificate rejects without fallback. The
failed-hop index is available without exposing credentials.

These typed values are not proof of a live handshake, independent user
approval, DNS identity, or key-store provenance. A caller could fabricate
observations; therefore **do not wire the descriptor as authentication
authority**. First use the existing verified SSH trust path for each hop
and independently compare the destination RDP certificate before releasing
any credentials, with explicit approval for a new pin. Route state and
approval must be scoped to a real attempt and invalidated when cancelled.

## Why the runtime gate remains closed

The current FreeRDP helper in `crates/rdp-helper/src/live.c` supplies
`FreeRDP_ServerHostname` and `ServerPort` from its configured connection
endpoint; `verify_leaf` requires the certificate callback host/port to match
those settings and HYBRID (NLA). Simply substituting 127.0.0.1 as the
connection host would conflate the original certificate target with the
transport. The helper does not yet expose a separately validated
original-target identity for an SSH loopback transport. The current desktop
credential key is endpoint + certificate fingerprint. Never key it by the
ephemeral loopback socket or bypass certificate verification.

Future integration must separately bind the original endpoint and private
loopback socket in typed helper framing, preserve certificate/NLA/TLS
checks and reject changed/unknown cert until user decision before auth,
maintain exact account/route and cancellation ownership, and prove no
direct/plaintext or unverified fallback. Verify these only against a
disposable test environment; no real remote machine was used in this change.

## Reproducible synthetic verification

```sh
cargo test --locked -p workspace-core --test rdp_route_policy
```

The fixture-only tests cover a valid two-hop descriptor, duplicate/loopback
and malformed targets, stale attempt/changed scope, explicit original vs
local endpoint, wrong account/key/certificate and absent hop observations.
They compare known values in memory and never open a port or execute SSH.
