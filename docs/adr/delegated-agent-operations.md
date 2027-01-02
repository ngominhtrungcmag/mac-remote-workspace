# ADR — Delegated operations, scoped grants and production guardrails (#1)

**Status:** proposed permission model with a tested, pure Rust admission-policy
foundation. Live execution remains disabled. Maintainer acceptance of this ADR
does not itself enable a provider, a remote write operation, or an app runtime
privilege. The existing draft experience is unchanged.

**Requirements:** US-028 (draft-only AI baseline), US-010/012/014 (reconnect,
transfer, restore), FR-004/005/006/008/009/010/011/012/013/027/028 (trust, sessions, transfer,
restore, cancellation), TC-003/004/005/008/010/016/018/019/022/024,
SEC-T01/02/03/04/05/07/09/10. #1 adds the proposed delegation contract; it does
not silently replace any existing baseline or raise an operation's privileges.

## Context and decision

Users should be able to delegate a bounded task, not give an LLM a general-purpose
SSH shell. Existing `workspace-core::ai` accepts bounded requests and explicitly
returns false for execution authority. `workspace-desktop::ai_ui` requires a
fresh target/session/terminal-display review before inserting a draft and never
submits Enter. Keep that path. The earlier
[ACP diagnostic spike](acp-cli-agent-integration.md) remains a separate,
read-only/provider isolation qualification; ACP/MCP are message protocols and
are not sandboxes.

A future agent run comprises app-owned goal/context, explicitly authorized grant,
typed proposals, reviewed admission, bounded dispatch via existing transports,
verification and terminal outcome. No provider can receive an SSH/RDP credential,
vault reference that it can resolve, raw SSH agent socket, terminal handle,
arbitrary filesystem/network authority, or direct credentials for a remote
machine. Remote Workspace owns all connections and checks trusted host identity
before authentication; neither a model nor a permission dialog replaces those
checks. A provider that can bypass this boundary via its own process capabilities
is unsupported for delegation.

The pure `workspace_core::ai::delegation` module now expresses the admission
rules for this design on all Rust targets. No IPC/protocol serialization, process,
network, storage, credentials, provider, UI or transport dependency was added.
No mutating descriptor is a live tool. Existing core/desktop/AI wire contracts,
entitlements, dependencies and remote connection lifecycle remain untouched.

## Grant and operation contract

| Field | Rule / authority |
|---|---|
| Run | App-assigned unique, nonzero, nonreusable run ID. Never persist as a resumable permission. Restore safe task metadata only. |
| Exact target | Opaque nonzero workspace, host, profile and account IDs; route generation; existing session, connection generation, binding generation and environment. IDs map to app-owned inventory, not labels, credentials, user or provider strings. Binding generation changes on inventory/account/target policy edits, route generation when verified route/pins/address set changes, connection generation on reconnect/authentication. Never reuse a generation while a grant can exist. A mismatch revokes the run even if the original target is later reselected. |
| Mode | Explicit user choice; default Observe. Unknown environment admits no mutation. No escalation during a run. |
| Allowlist | At most 32 typed rules, exact operation class with arguments/path bounds. Empty list denies all. No general command, shell/PTY injection, connection opening, environment modification, remote script, clipboard, tunnel, RDP input or arbitrary executable tool. |
| Lifetime | Trusted app monotonic clock; at most 30 minutes, no provider-supplied clock. Each human approval lasts at most 60 seconds and never beyond grant expiry. A backwards clock or expiry fails closed. |
| Budget | At most 256 proposals, including denials; nonzero aggregate output reservation up to 1 MiB, per-step maximum 64 KiB, per-file declared byte cap 1 MiB. Each admitted step conservatively reserves its output ceiling without refund; a read byte limit cannot exceed that step ceiling. A later provider runner must additionally enforce model token, wall-clock and tool request rate limits, not infer them from bytes. |
| Current session | An independent trusted target snapshot is supplied at proposal, approval, dispatch, verification and any commit point. A foreign request fails without switching targets. New connection/generation requires a brand-new explicit grant; no implicit reconnect or replay. |

No free-text commands or operations are described by the permission model.
Only the narrowly typed proposals in the module may be considered. Their
contract is as follows:

| Operation class (descriptor only) | Observe | Supervised | Scoped Automation |
|---|---|---|---|
| Sanitized existing-session status | Exact granted session | Same | Same |
| List or read file | Explicit path scope and bounded response | Same | Same |
| Ensure task scratch directory (non-overwriting/idempotent or fail) | No | Fresh human approval | Preapproved *only* under explicit development/test scratch root |
| Replace reviewed file | No | Fresh approval, exact path, expected old revision, staged content digest and size | Same fresh approval; never preapproved |
| Consequential service restart | No | Fresh approval, exact service and expected revision | Same fresh approval; never preapproved |
| Privileged/raw shell, generic write, delete, bulk changes, tunnels, new connections | No | Unsupported | Unsupported |

Scoped Automation cannot be granted for staging, production or unknown.
Production is observation by default. A specifically selected Supervised
production grant can describe a single material change/restart only with fresh
human review and application-level checks; no unattended production mutation
and no privilege escalation. Future privileged operation classes would require
an independent design review and explicit fresh approval, and are not supported
here. The proposed scratch operation is *not* a general filesystem write:
its future implementation must reject existing files/symlinks, preserve an
existing directory, and avoid side effects outside the selected scratch root.

The current conservative POSIX path grammar rejects root-wide grants,
relative paths, hidden/dot segments, traversal, separators other than slash,
control characters, whitespace, expansions and ambiguous shell syntax.
Prefix checks match segment boundaries, not raw text prefixes; reviewed
writes use exact paths. This is intentionally a subset of filenames.
Lexical checks do **not** resolve aliases, symlinks, races, case folding, or
remote identity. Before enabling each tool, the transport has to establish
and reverify the expected canonical remote object/path and trusted server,
disallow symlink traversal by default, bind any staging bytes to the approved
digest and length, verify the result, and report uncertain if it cannot decide.
If platform/protocol semantics cannot guarantee that boundary, the tool is
unavailable. Do not use regex, a model's claimed risk level, or shell wrapping
as authorization.

## Lifecycle and cancellation

1. A trusted app controller creates the run after showing the target, environment,
   operation list, scope and budget. An unqualified external boundary is denied.
2. A proposal consumes a step, validates ordered app request ID, current target,
   exact typed rule, mode, one-in-flight limit, and output ceiling before creating
   a challenge. Provider output/call IDs are data; the app allocates IDs.
3. For a mutation needing approval, only trusted UI review can record the
   decision for that exact immutable challenge. Show host/account/environment,
   operation and consequences, path/service, reviewed diff/digest/identity,
   rollback availability, scope/time and safe alternative. A denial is consumed.
   Editing calls `withdraw` and creates a new proposal; stale/cross-run or replayed
   approvals cannot authorize it. Approval is neither a bearer token nor a
   permission to modify the payload. Read-only/preapproved paths do not require
   another approval but still require the original user grant.
4. The trusted controller consumes the pending challenge immediately before
   dispatch, rechecks target and clock/approval, reserves output bytes and marks
   one in-flight step. The returned non-cloneable ticket does not execute or
   resolve credentials. There is no second begin for the same challenge.
5. The real executor must serialize admission/dispatch with cancellation and
   target updates, check the live ticket at every read/write/commit boundary,
   enforce response bounds **before buffering, parsing, or exposing data**, then
   settle only from verified transport facts. The pure state machine cannot
   make a remote network operation atomic with cancellation; an effect may
   already have happened. An overrun, lost connection, unverifiable write,
   cancelled in-flight operation or ambiguous transport result becomes
   **Uncertain**, never success or an automatic retry.
6. Pause while idle/pending drops approvals and only an explicit UI resume of the
   same unexpired target can restore remaining authority. Pausing in flight,
   cancelling in flight, revoking/takeover, target change or expiry invalidate
   tickets. Manual takeover permanently revokes existing grant. A late result
   cannot turn a stopped run successful. Before human input takes over, the
   future coordinator must stop/reap the owned worker/transport operation and
   show uncertainty if it cannot prove teardown. Merely hiding a panel is not
   cancellation. No auto-reconnect; no automatic action replay after restore.
7. Closing a run requires no outstanding challenge or operation; the state
   does not assert that the user's goal succeeded. Recovery of
   uncertain remote state is a separately reviewed bounded observation with a
   new grant; not a retry of the previous write.

The state machine's `Boundary::ApplicationMediated` denotes a trusted
application call-site precondition, not adapter-reported sandbox status. There
is **no implementation** of a native adapter confinement check in this PR
and **no** app call-site constructing live delegated permissions. Future
adapters must be rejected until qualified against a real OS isolation boundary.
A Rust type restriction is not process isolation.

Audit retains at most 2048 in-memory enum-level lifecycle/denial events per
run. Debug output hides paths/service arguments/revision digests. No raw tool
results, prompt, model text, command, endpoint, authentication material, or
transcript in this audit. Future audit storage, preview and deletion require
separate user-visible consent/redaction gates; no secrets in metadata,
telemetry, crash attachments or exports. Any cloud context requires explicit
provider/retention disclosure and separate authorization; no hidden upload,
automatic provider fallback or new cloud backend.

## Threat model and evidence

Local app controller, typed transport and OS vault are trusted; provider,
remote output/files/pixels, copied text and tool calls are untrusted. A remote
server can be malicious or compromised, so permission checks precede and are
independent of rendering its data. No untrusted result can expand a grant,
approve a step, alter the target or enable a tool. Use data-only decoding;
no instructions in output treated as user authority.

| Threat | Foundation measure/test here | Required before native activation |
|---|---|---|
| Spoofed target/account, stale host/key/pin/route, reconnection | Exact target, each field/generation and environment mutation rejected; cross-target request denied; live target change revokes, including after reselect. | Independently resolve inventory/account/route and trust facts before dispatch and every post-reconnect attempt. Strict per-hop host-key and RDP trust checks. Disposable host fixtures; no real credentials/production test. |
| Replay, changed action/arguments, forged approval | Immutable run/target/request snapshot and one pending approval; stale/cross-run/digest-change/replayed challenge rejected; 60s freshness; explicit deny and withdraw. | Trusted top-level approval UI, accessibility, preview bound to actual staged bytes and target revision, native check before commit, one-time execution under coordinator lock. |
| Adapter escape / prompt injection | Closed operation/rule enum, default deny, unqualified boundary rejected; no raw shell/PTY/network, arbitrary credential lookup, sensitive API, or provider parser/execution interface here. Invalid path/control/expansion/sensitive hidden-file proposals fail. | Pin each adapter/version; prove restrictive filesystem/process/network sandbox with disposable canary secrets, malformed/oversized RPC frames, inherited environment and SSH agent socket checks. Observe permission is *not* proof of isolation. Unsupported if escape possible. |
| Secret exposure | Policy uses opaque IDs and bounded typed arguments, not credentials; audit enums and redacted debug canary test. No output or transcript stored. | Keep vault, SSH/RDP auth and raw agent socket solely app-owned. Context preview and local redaction before any provider; test argv/env/stdout/stderr/history/crash/disk/IPC canaries under native provider and transport. Remote files may still contain unknown sensitive data; disclose or block. |
| Path traversal/symlink/TOCTOU, unintended overwrite | Segment bounds, exact reviewed path, distinct read/write scope; tests reject traversal and unrelated prefix; scratch strictly under grant root. | Reverify remote canonical object/revision, stage safely, recheck immediately before commit; avoid symlink aliases and preserve prior file where supported. No rollback promise without proof. |
| Production changes or unauthorized elevation | Observe cannot grant mutation. Scoped mode only development/test; even there replace/restart fresh approval; unknown denies all mutation. Privilege/raw command unsupported. | Separate operational account least privilege, remote ACLs/allowlists, explicit human approval displaying consequences; avoid operations the account/transport cannot safely constrain. |
| Denial of service, long tasks/outputs | Rule/time/step/output ceilings, one in-flight, no budget refill from denied/replayed calls, bounded metadata audit; simulated oversized output/expiry fail closed. | Enforce deadline/abort and byte limits at I/O boundary before copy, provider request/time/token/rate limits, bounded queue and teardown/reaping. No broad retries or polling storms. |
| Cancellation, app quit, takeover, uncertain success | Pause drops pending; terminal cancel/revoke/takeover; if in-flight, invalid ticket and Uncertain; no old run resume after reconnect or late settlement. | Native concurrent lifecycle and network tests, prove child/socket cleanup and no write after revocation or unsafe retry. Surface unknown results and manual verification flow. |

## Validation and release boundary

Run `cargo test --locked -p workspace-core --test agent_delegation` for the
synthetic, no-I/O policy fixture. It exercises decisions and lifecycle around
typed descriptors, not a fake shell or remote server effect.
Run `cargo test --locked -p workspace-core --test ai_policy` to preserve draft
behavior. The CI workspace tests/clippy/architecture and native platform builds
already include this crate and integration fixture. No new permission, remote
test, provider or packaging dependency. Native SSH/SFTP/RDP and real provider
tests are *not* replaced by the pure fixtures.

Before any write surface is exposed, review this ADR/threat model with the
maintainer, qualify each provider/tool boundary with real disposable evidence
and explicit user consent, bind to the native coordinator/trusted inventory and
credential/transport boundaries, verify native builds and approval UX, and
review the operation-specific tests listed in the threat table. Issue #5–#8
implementation must deliver their own lifecycle, broker, session/transport and
UX acceptance. Until then the only shipped AI UX is reviewed draft/explanation;
no agent-controlled remote operation is enabled.

## Scope and alternatives

In scope: `crates/workspace-core/src/ai.rs` module export, the pure
`ai/delegation.rs` policy, `crates/workspace-core/tests/agent_delegation.rs`
and this ADR. Out of scope: all actual networking, PTY/RDP input, remote
transfers, provider runtime, OS confinement/entitlements, secrets, persistence,
app-shell changes and release publication.

Rejected: unrestricted agent shell; “read-only” prompt/ACP/MCP hint as policy;
provider-managed connection/vault access; generic JSON arguments forwarded to a
transport; reusable approvals across hosts, mutations or sessions; and blind
retry after ambiguous remote result. These undermine least privilege and
cannot be fixed by making a model smarter. The chosen narrower contract may
reject valid filenames or operations; expanding it requires a new reviewed rule
and operation-specific native evidence, not a bypass.
