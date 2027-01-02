# RDP agent read-only consent and observation foundation (#16)

**Status:** bounded in-process synthetic frame crop/redaction and explicit
one-use review policy, using the exact [agent target binding](delegated-agent-operations.md)
and existing RDP certificate/geometry types. No native screenshots, screen
capture, provider request, RDP connection/helper calls, keyboard/pointer/text
input, clipboard, file access, remote dispatch or production automation.
This is not an enabled application feature or closure of issue #16.

Requirements: US-010/017/021/028, FR-004/005/006/013/016/021/027/028,
TC-003/004/005/016/018/019/020/024, SEC-T01/02/03/06/07/09.
The existing [RDP interoperability gate](../implementation/RDP-INTEROPERABILITY-GATE.md)
and [release evidence](../implementation/rdp-release-evidence.md) remain
controlling: Linux replay and pure fixtures are not actual Windows/macOS
interop or confinement. Do not activate an agent input/capture path on this
basis.

## Exact consent and lifecycle

Generic SSH observation or draft approval does not grant RDP pixel access.
`Consent` is a separate local read-only policy; its constructor admits only
`Boundary::SyntheticFixture` and a positively selected harmless sample in
Development/Test. `NativeUnqualified`, Production, staging and unknown
remain unsupported. Boundary flags and screen/identity facts come from a
trusted test controller, not a provider claim or OCR output. There is no
live adapter or native qualification in this module.

The scope includes every existing `TargetBinding` identity/generation
(workspace, host, profile, account, route, session, connection, binding and
environment), the positively trusted RDP certificate fingerprint, exact
selected surface ID/generation and foreground generation, and exact physical
pixel dimensions. It does not depend on host/window display names or account
labels. The trusted controller separately provides current facts at proposal,
review and consumption, rather than reusing a cached challenge as evidence.
Unknown/mismatched/changed certificate, same-name foreign target, reconnect,
resize, hidden/unselected surface, foreground/context drift, stale clock or
frame, login, locked screen, permission prompt, ambiguous dialog, unknown
state or disconnect denies observation and invalidates the active consent.

`Consent` allows a short, explicit local session budget (up to 120 seconds,
eight proposals and 512 KiB reserved result bytes), but **each frame crop
still requires its own human decision**. A proposal consumes a step even on
rejection. The immutable private `Challenge` binds the run, exact target and
frame metadata (including sequence and recorded time), selected rectangle,
precise mask rectangles, trusted synthetic privacy labels and SHA-256 of the
immutable synthetic fixture bytes. No generic provider permission or
arbitrary parameter/input API. The controller must present the review to
the user and receive explicit `decide(true)` before `observe` can consume
that exact challenge. Denial consumes it. Replacing the frame sequence,
bytes, labels, geometry or scope, or using another run/challenge, cannot
reuse approval. Frame age must remain under 15 seconds and approval under
five seconds, including at consumption. A previous frame cannot be replayed
under the same consent. Future UI must present a clearly frozen selected
frame; changes to the actual selected surface or displayed snapshot require
fresh review. No continuous capture or unattended monitoring.

`check_live`, cancellation token, revoke and manual takeover clear pending
approval and permanently stop the original consent. Crop checks cancellation
before admission, each row and before releasing the masked result. No new
observation is returned after a detected cancel. Earlier authorized synthetic
previews cannot be logically revoked from an outside recipient; a future
native controller must own/display/drop the preview on stop, never persist
or silently share it, and serialize actual worker/capture boundaries with
revocation. This pure state machine is not a worker/synchronization primitive
or proof of native teardown.

## Bounded synthetic data and explicit masks

`FixtureFrame` accepts only caller-supplied test RGBA and metadata; size must
match checked dimensions exactly, with at most 1 MiB copied into a synthetic
frame. Rectangles are nonempty, checked against existing max frame geometry,
and constrained to exact frame bounds; selected rectangle max 64 KiB RGBA.
The frame source has no raw pixel accessor, Debug or serialization. It is
only synthetic fixture input in the current code. No native screen or GPUI
frame is obtained, decoded, copied or stored. A future native adapter must
separately qualify bounded selected-region acquisition and must not use a
full-screen capture as a hidden fallback.

`Privacy::Unknown` refuses any crop. The trusted harmless sample fixture can
specify at most 16 known private rectangles. Review specifies at most 16
absolute masks contained in the selected rectangle. Every known private
intersection must be wholly covered by an explicit mask; ambiguous coverage
fails closed. (The conservative first version requires a single mask covering
each private overlap; does not infer region unions.) The approved operation
crops only that rectangle, copies no unselected pixels to the result, and
replaces **all four channels** of each masked pixel with constant opaque
black. It does not merely hide private RGB bytes beneath transparent alpha.
The result exposes only masked synthetic local preview bytes and bounded
metadata; no route to a model, clipboard, provider, upload, log or storage.
Hash and privacy labels are bound to the approved fixture, not inferred from
a model. This is not automatic sensitive-field detection, OCR, trusted native
classification or a DLP guarantee. Unknown privacy/foreground must remain
blocked in eventual UI; require full explicit review of any masked image
before separate user authorization of an exact external destination.

At consumption reserve actual selected RGBA length plus conservative 128
bytes metadata exactly once against session bytes; no refund on cancellation.
Bounded audit ring (256 metadata events) contains only generic decisions,
error/status and byte/mask counts, no frame contents, certificate hashes,
coordinates, passwords, clipboard contents or text. Counts are local fixture
accounting, not network traffic, real frame RAM or provider token billing.

## Native / agent control gate

Existing `workspace-desktop/rdp_session.rs` includes manual pointer, key,
Unicode and clipboard helper messages. This module neither imports nor
calls them, even if a user approves a synthetic observation. No input/control
descriptor or hidden automation exists. Future native RDP computer use
requires verified disposable Windows interop and sample-app consent, correct
session/certificate/grant/generation dispatch and interruptible teardown,
positively established foreground/private-field state, accessible visible
observation/stop indicators, independent actual masked crop verification,
separate disclosure consent before any provider-bound image, and explicit
review of every scoped input category. Do not activate keyboard, pointer,
text, clipboard, credential fields or permission-dialog automation without
those gates. For unqualified/ambiguous behavior use existing human-controlled
RDP workflow and manual takeover. Test production observe separately before
any enablement; no unattended consequential input.

## Validation

`cargo test --locked -p workspace-core --test agent_rdp_observation` checks
exact coordinate crop, opaque RGBA mask and exclusion of outside/private
synthetic bytes, unknown privacy/partial masks, malformed geometry/buffer/
mask/data/step budgets, every exact target field/peer/surface generation,
unsafe screens/visibility/environment/native boundary, stale frame/approval/
clock/expiry, foreign challenge/replay/replacement bytes/labels, rejection,
cancel/revoke/manual takeover and bounded metadata audit. No actual screen,
Windows server, provider, credential or input is used.

Scope: `crates/workspace-core/src/ai/rdp_observation.rs`, `ai.rs` module
export, `tests/agent_rdp_observation.rs` and this ADR. Reuses existing locked
`sha2`, no new dependency, entitlement, provider, helper/desktop UI, database
or native capture/control. Keep #16 open until native read-only sample-app
acceptance and separate qualified input-control review have been completed.
