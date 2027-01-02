# Agent task lifecycle — synthetic provider coordinator (#5)

**Status:** executable pure Rust foundation, dependent on the
[delegated operations ADR (#1)](delegated-agent-operations.md). This does not
enable any live agent, provider, process, socket, credential access, runner or
remote tool. Issue #5 remains partially implemented until adapter
qualification, native confinement/teardown and UI integration are verified.

**Requirements:** US-028 (existing draft AI), US-010 (session/retry),
FR-004/005/006/008/013/027/028 (vault/trust, lifecycle, audit),
TC-003/004/005/016/018/022/024, SEC-T01/02/03/07/09. Preserve reviewed
draft insertion without Enter and all existing trust, local-first and
non-execution boundaries. No dependency, entitlement, transport, package,
migration or app-shell change is introduced by this slice.

## Decision

The application owns a `TaskRuntime` and a fresh `RunPolicy`; neither
provider claims nor protocol capability hints confer remote authority.
The runtime supplies a typed application-facing protocol and lifecycle;
adapter implementations will normalize their provider messages to this
contract and were intentionally **not** implemented here.

Existing `AiRequest/AiResponse` and the on-device signed helper continue the
reviewed draft/explanation UX. The local Ollama configuration and read-only MCP
helpers are separate draft/diagnostic surfaces, not proof of agent-runner
capabilities. New draft providers must not silently become delegated providers.
No automatic model/provider fallback, login, download or execution of an
unverified adapter.

| Candidate | Delegated state |
|---|---|
| Synthetic in-process fixture | Allowed only in the pure task coordinator; no tool execution. |
| On-device Foundation Models | Existing draft/explanation path unchanged; not qualified for delegated operations. |
| Local Ollama/OpenAI-compatible provider | Unqualified for delegated operations; localhost alone does not establish a sandbox or privacy guarantee. |
| External ACP (Codex, Claude, Gemini, other) | Unqualified, rejected even when its offered capabilities appear compatible. Each pinned version needs independent native isolation/tracing, including inherited tools/hooks/network and local history behavior. |

A future controller must make provider selection and qualification a trusted
app decision, not deserialize `ProviderChoice` from external messages.
The pure API explicitly accepts only Fixture; there are no desktop startup or
dispatch call-sites for the runtime. An adapter may not hold `RunPolicy`,
`DispatchTicket`, a vault token, SSH agent socket or a session capability.
Authentication remains provider-managed or via an app-owned OS-vault boundary
for the provider's own credential, never a bridge to SSH/RDP key material.
Provider choice, data disclosure, cloud retention and any necessary upload
consent will require real UI and provider verification before enabling use.

## Application-facing lifecycle

| Phase | Incoming provider event or trusted app action | Transition |
|---|---|---|
| Planning | App reserves bounded provider turn; normalized Plan proposes typed operation classes | Ready. Plan is data, not a grant. |
| Ready | Provider proposes typed Tool target/action/output ceiling | Existing grant evaluates actual current target, rule, mode, remaining steps and output. Denied calls produce a typed rejection, never dispatch or escalation. |
| AwaitingApproval | Trusted UI only approves/denies exact immutable challenge | ReadyToDispatch on approval; Ready on denial/discard. Old review cannot authorize edits or another run. |
| ReadyToDispatch | App consumes exact challenge against live grant | Acting. One non-cloneable dispatch ticket held by runtime. Preapproved reads do not imply a new human review took place. |
| Acting | Trusted app records bounded observed-output metadata | Verifying. Observation is not a successful operation. No executor or data payload implemented. |
| Verifying | Trusted application/transport supplies verified result, known failure or uncertainty | Ready for known result, Uncertain for ambiguous outcome. Never automatic retry. |
| Ready → Completing | Provider proposes Complete | Completing only. No agent assertion suffices for completion. |
| Completing | Trusted app confirms goal/evidence or rejects proposed completion | Completed or Ready. A real goal verifier/UX is a later slice. |
| Any active phase | User cancel/takeover, stale grant, deadline, worker loss, malformed frame, budget error | Terminal Cancelled/TakenOver/Failed; Uncertain when an in-flight effect cannot be settled. Late events cannot reanimate the run. |

All app actions invoke the same grant checks; starting a runtime from a
partially used grant or one with pending/in-flight authority is refused.
The application maps actual target binding from its own inventory and session
coordinator; provider-supplied fields are treated as proposed data only.
A real executor must check the unchanged ticket under the owner's lifecycle
lock immediately before an I/O or commit point and serialize dispatch with
revocation. The pure coordinator never proves a remote write occurred or was
rolled back. In-flight cancellation/transport loss may have ambiguous remote
effects and demands a new inspected task, not a replay.

## Event protocol and budgets

- Handshake: exact protocol version 1, nonempty distinct typed supported
  operation classes, explicit cancellation and usage-report capabilities.
  No raw command/executable/path-to-local-program or permission/verification
  event exists in `ProviderEvent`. Compatibility is not confinement, and
  offered tools never add a rule to a grant.
- Trusted app allocates nonreusable run IDs, provider instance generation,
  provider turn and per-turn ordered sequence. Every record is correlated
  before admission; stale/cross-run, duplicate/out-of-order, wrong instance,
  more than 64 frames or invalid stage ends the run. An adapter's raw protocol
  IDs are never used to bypass app correlation.
- A normalized provider turn contains optional cumulative usage reports then
  exactly one plan, tool, completion or typed failure. The actual wire adapter
  may have a different message order and must normalize safely; a late count
  must not be accepted as an unrelated new turn or invented when unavailable.
  Plans are capped at 32 typed steps and do not expand grants.
- Separate runtime deadline max 30 minutes and provider-turn ceiling max 128;
  the inherited task grant separately limits tool proposals, output and scope.
  A trusted heartbeat checks both deadlines even while waiting for a plan,
  approval or provider response. Backwards clock, expired grant or target
  generation change fails closed; no implicit reconnect/restart.
- Conservative token reservation: at most 128k input and 32k output token
  budget per run; each turn reserves nonzero input+output maxima before an
  actual provider request would be permitted, no refund based on provider
  output. Cumulative reported counters add only their delta once; repeated
  values do not double count; decreasing or over-limit counters fail closed.
  Unknown is None; an incomplete or absent report remains partial. Reserved
  maxima are local limits, not actual consumed tokens or billed cost. Real
  provider-side token accounting and limits need adapter-specific testing.
- Bounded event queue: up to 1024 metadata-only events. Draining returns
  events and the dropped-event count; future UI must refresh authoritative
  snapshot when records were evicted. Detailed pending challenge (review
  details only) is separate from metadata events. No transcript, prompts,
  output text, credentials, exact paths, arbitrary provider errors or media
  in this stream; no persistence, telemetry, cloud upload or raw error logs.
- No provider/resource handles exist here to reap; the real controller must
  actively cancel, timeout, kill/reap its owned worker and close IPC/network
  resources with native evidence before exposing stop/quit in live UI. A
  fixture ending a task is not proof of real process cleanup or isolation.

## Acceptance and test scope

`crates/workspace-core/tests/agent_task_runtime.rs` runs a synthetic adapter
that emits ordered plan, usage and typed tool requests through the actual
runtime. It tests the complete decision sequence; unsupported provider and
malformed offers; ungranted capabilities; stale/cross-run and edited
challenges; user denial and rejected completion; waiting/in-flight cancellation
and takeover; restart/failure; duplicate/out-of-order/oversized events;
missing/duplicate/over-budget counters; deadline and expired grant; oversized
observations, uncertain outcomes, grant reuse, step/frame/queue limits.
Compile-fail docs confirm provider messages cannot fabricate an approval.

Test via `cargo test --locked -p workspace-core --test agent_task_runtime`;
also re-run the #1 policy and previous `ai_policy` fixtures, workspace
formatting, core Clippy and architecture gate. Existing four-platform CI
continues to compile and test workspace; it is not substituted by synthetic
tests. No remote server, provider credential/model download, socket,
background operation, shell/PTY or actual protected file used in the new
fixture.

**Still required before actual delegated operation:** audited strict
provider-specific decoders with preallocation frame bounds and typed schemas,
on-device/local model and pinned ACP adapter qualification, consent and
retention UI, OS-native confinement with secret canaries and child teardown,
adapter-side real output/token/time bound tests, app task panel and threaded
event wiring, app-owned auth/transport coordinator, operation verification,
native platform build/accessibility/disposable-server acceptance. Do not
interpret this foundation as closing those #5/#6–#8 criteria.

In scope only: `ai/task_runtime.rs`, module export in `ai.rs`, private
sibling liveness/freshness/run-ID checks in `ai/delegation.rs` that do not
expand authority, synthetic `tests/agent_task_runtime.rs` and this ADR.
