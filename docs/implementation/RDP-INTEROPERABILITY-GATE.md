# RDP interoperability acceptance (#3)

**Current result: BLOCKED for embedded stable default.** This is an
RDP-specific capability matrix, not release/signing certification.
The existing v1.2.0 preview provides external RDP handoff on macOS.
Current main's embedded RDP is experimental; Linux/Windows replay is a
local decoder fixture, not remote desktop support.

See the [actual current matrix](../../evidence/rdp-interop/matrix.md)
and [machine-readable evidence](../../evidence/rdp-interop/matrix.json).
The [Linux offline helper test run](../../evidence/rdp-interop/linux-offline-replay.md)
passed the existing decoder/CLI fixture; all native Windows rows are
not-tested. Existing helper tests on macOS are useful but cannot substitute
for a real Windows server. No actual native session was tested here.

Scope: US-021/030, FR-021, TC-014, SEC-T06. This change only adds
evidence and validation tooling. No protocol, feature defaults, network
connection, credentials, signing, release or native helper behavior changes.

## Verify the matrix

Run the read-only checker (Python 3.11+):

```sh
python3 scripts/test-rdp-interop.py
python3 scripts/check-rdp-interop.py
python3 scripts/check-rdp-interop.py --require-embedded
```

The current strict command intentionally exits 1 for the incomplete matrix;
exit 2 means malformed evidence. The default command prints Markdown
without treating a documented not-tested row as a verification error.
A completed report says evidence-complete, **not** stable approval.

Copy the JSON report into a new evidence directory for each exact candidate
source SHA. Reset previous results to not-tested; never inherit an old
artifact's results. Use one final, reviewed artifact SHA-256 per macOS
architecture; record actual macOS 14+ and Windows build/version. Results
for each Mac/Windows family pair start not-tested. The conservative
checker covers Windows 10, Windows 11 and Windows Server on Apple Silicon
and Intel; if release support is narrowed, explicitly review scope and
the checker rather than marking untested features as passing.

Set an observed check to pass/fail only when a real authorized disposable
Windows endpoint and the exact candidate artifact were exercised. Store
a sanitized test summary at a target-specific relative path under
`native/<arch>/<windows-family>/`. Fixture evidence cannot be substituted
for native observations. The checker requires each executed case to have
an existing evidence file and platform/artifact identity; it cannot
authenticate the manual observations, verify signing, or detect all
sensitive content. Human release review and #39's broader evidence
digest/signing gates remain mandatory. Do not commit raw terminal,
remote screens, credentials, hostnames, usernames, routes or certificate
contents; use redacted numeric observations and synthetic accounts.

## Evidence tiers

| Tier | What it can establish | What it cannot establish |
| --- | --- | --- |
| Linux/Windows offline replay | Generated IronRDP stream decoding, geometry, framing and rejection of malformed decoder inputs | Windows handshake, security, credentials, live input, channels or timing |
| macOS malformed private-pipe test | Rejection of malformed helper inputs before network access | Live Windows interoperability |
| macOS disposable FreeRDP peer | Controlled loopback certificate rejection, NLA, geometry, pixels, channel and malformed-input behavior | Actual Windows OS/RDP stack, Retina/IME/system permissions, production viability |
| Real Windows + final Mac artifact | Only the capabilities actually observed and documented on that pair | Any untested Windows version, feature or different artifact |

Existing lower-level entry points:

```sh
cargo test --locked -p rdp-helper
# Only on macOS and after native build:
./build-native.sh
sh crates/rdp-helper/tests/run-loopback.sh '/path/to/rdp-helper'
```

The second command uses the existing disposable local peer, not a Windows
test machine. Do not run it against a remote endpoint. It was not run
during this review.

## Native acceptance sequence (not performed)

Use an explicitly authorized disposable endpoint and synthetic account.
Record one row per capability (pass/fail/not-tested) for each intended
platform. Independently obtain the certificate pin; never disable
certificate verification or use real operational credentials.

| Row | Expected observation on the final candidate |
| --- | --- |
| nla-tls | Actual NLA/TLS negotiation, no cleartext or downgrade fallback; record approved protocol/version. |
| first-trust-changed-certificate | First reject and verify independently before approve; rotate disposable certificate and verify no credential release. |
| failed-auth | Wrong synthetic account/password is denied, no silent retry, no secret in output or logs. |
| disconnect-reconnect | Explicit disconnect/reconnect with new handshake, safe handling after network failure, no command replay. |
| external-client-fallback | Select external handoff explicitly; missing client message is actionable, no password in args or config. |
| keyboard-mouse-ime | Local keyboard shortcuts, focus, stuck modifiers, mouse/wheel, Unicode/IME composition and remote input mapping. |
| resize-retina-fullscreen | Fixed/Fit/Retina, display-control changes and unsupported resize fallback, fullscreen controls and pointer alignment. |
| clipboard-consent | Denied/off shares nothing; explicit text/image and auto text isolation, malformed/oversized content rejected. |
| audio-microphone | Opt-in playback/capture, permission denial, switching/disconnect stops capture; no cross-session data. |
| read-only-drive-sharing | Explicit synthetic snapshot; remote cannot write original local data, links/traversal rejected, access ends at disconnect. |
| multidisplay | Actual virtual and physical displays as supported, focus/input and disconnect/recovery; unavailable hardware remains not-tested. |
| gateway | Separate verified gateway and target cert/account; reject changed/invalid cert and clean up. SSH bastions are separate and not implied. |
| extended-session-performance | At least 60 measured minutes of mixed RDP activity; report peak CPU/RSS, frame/input p95 latency, received/transmitted bytes, resize recovery and test conditions. Compare with #15 measured budgets; if unavailable, do not record pass. |
| disconnect-cleanup | Close session/window, interrupt transport, verify no orphan child/transfer/redirection after cleanup; zero observed orphan children. |

The metrics object records duration in minutes, CPU peak percentage,
RSS peak MiB, frame/input latency p95 in ms, RX/TX bytes, resize recovery
ms and orphan child count. All must be measured on the actual case; no
invented zero values, estimates, or offline timing used as native evidence.
The checker validates minimum duration, positive activity/measurements and
zero orphan children for passed cleanup; it does not judge performance
budgets. Reviewer compares raw sanitized measurements against #15 baselines.

## Release decision

Do not enable embedded RDP as a stable default or advertise native Windows
interop until applicable final-artifact rows pass, independent review
confirms the evidence, signing/install checks pass (#2), and the
daily-driver report (#39) is complete. The checker itself does not flip a
runtime feature flag or publish. Unsupported modes stay experimental or
unavailable, and current preview notes must remain truthful.
