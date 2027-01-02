# Agent SSH observation broker and runbook foundation (#6)

**Status:** tested, in-process synthetic read-only dispatch and reviewed
runbook plans. Depends on [task grants (#1)](delegated-agent-operations.md)
and [task runtime (#5)](agent-task-runtime.md). No live SSH/network, RDP,
PTY, filesystem, process, credentials, provider, background operations,
mutation, or production execution has been implemented/enabled. This slice
does not finish every acceptance criterion of issue #6.

**Requirements:** US-010/012/028, FR-004/005/006/008/009/010/011/013/018/020/027/028,
TC-003/004/005/008/010/016/018/021/022/024, SEC-T01/02/03/04/05/07/09.
Preserve local-first behavior, strict host trust, separate human PTY,
reviewed draft insertion and credential ownership.

## Typed observations and grant rules

The existing `workspace_core::ai::delegation` grant receives eight explicit
read-only observation classes. Offer negotiation in `task_runtime` remains
bounded (at most 16 distinct declared classes), and provider capabilities
never create a grant. Every proposed observation still uses the existing
application-owned run/target/account/route/session/connection/binding
generation, expiry, request sequence, output reservation and step checks.

| Observation | Required exact scope | Synthetic evidence |
|---|---|---|
| Existing session state | `ObserveSession`, selected session only | Connected/disconnected/failed/unknown |
| DNS status | `ObserveDns`, selected inventory target only | Resolved-address count (0–32), no address strings |
| TCP reachability | `ObserveTcpExact`, one nonzero port | Reachable flag and bounded latency (no ranges, addresses or scanner) |
| Disk usage | `ObserveDiskExact`, app-owned nonzero mount identifier | Total/available bytes, checked for consistency |
| Memory usage | `ObserveMemory` | Total/available bytes |
| Selected service state | `ObserveServiceExact`, validated exact service name | Running/inactive/failed/unknown |
| Selected log window | `ObserveLogExact`, app-owned log source ID and exact start/end epoch-second range; at most 1 hour and 200 lines | Observed/warning/error counts and truncation; no log text |
| Selected file metadata | `ObserveFileMetadataExact`, exact validated POSIX path string | Type/size/metadata revision; never follow a symlink or read file contents |

The fake broker rejects any other action (including raw file reads and
future approved-write descriptors), even if admitted by another future
grant rule. No generic command, free-text argument, arbitrary shell, direct
connection or risk-label classifier is used. This is not an implementation
of a real remote disk/memory command, service manager, log parser or file reader;
the evidence types are an explicit boundary to qualify separately.

Only synthetic Development/Test targets are dispatched or accepted by the
template helpers in this slice. Production, staging and unknown remain
unsupported here, including when a pure example grant describes them.
A later native observation implementation must bind the selected read-only
endpoint, account, resolved addresses, host key and each route hop and use
least-privilege remote mechanisms. Reject symlink/path aliases, stale
metadata, unverified destinations, newly discovered hosts and privilege
escalation. No new connection, scanning or hidden fallback.

## Scripted dispatcher and execution evidence

`FixtureBroker` owns a finite script for one exact app-assigned run and
target, contiguous request sequence, and expected typed request/limit.
There is no generic dispatcher trait/callback that could attach a real
unqualified transport. The trusted controller supplies the independent
live target, monotonic clock and local cancellation token. It must first
own an actual `TaskRuntime` with the original fresh grant. A provider's
plan and tool proposal cannot independently dispatch; the broker only
consumes an exact pending ready-to-dispatch challenge from that runtime,
checks the live grant immediately again, and reserves one ticket.

A scripted result is a synthetic observed status (exit code, timeout or
connection loss), elapsed duration, bounded scalar evidence and opaque
fixture bytes. Only scalar metadata and the length of those bytes pass
through the coordinator; untrusted output instructions are ignored and
discarded, not parsed as grants or tasks. The script is bounded to 256
records / 64 KiB sample per record / 1 MiB total. Output accounting charges
actual synthetic byte length plus a conservative fixed 128-byte scalar
metadata allowance against the already reserved grant output ceiling.
This is **fixture admission accounting**, not actual remote traffic, input
tokens or provider usage. The real I/O adapter must cap data before
allocation/read/decoding, including full framing overhead, and explicitly
redact or omit sensitive data before destination sharing.

The synthetic elapsed duration advances the trusted test clock. Each
observation has a 5-second fixture bound; the runtime/grant absolute
deadlines still apply. Invalid/mismatched evidence, inconsistent counts,
zero exit with no evidence, timeout, connection loss, oversized output
or ambiguous effect are not successful observations. Known nonzero exit
without evidence is a known failure. A verified scalar observation of an
inactive service or low disk space is **not** proof of a successful repair.

Cancellation is checked before admission, while reserved and before
verification; deterministic fixtures exercise the in-flight race. Revocation,
target change, cancellation, budget violation or uncertain outcome stops
the existing run. A terminal state drops the rest of its scripted bytes.
No former ticket, script, approval or result is replayed across a restart.
There is no real worker to reap: the native controller must serialize
live dispatch/commit with cancellation and perform actual stop/reaping,
remote state verification and human takeover before claiming completion.
No automatic retry of ambiguous operations.

## Three versioned local runbook templates

These are immutable reviewed plans, **not reusable permission grants**.
Version 1 requires typed, bounded parameters and the selected synthetic
target. Unknown versions, invalid source/path/service/range, unsupported
environment and mismatched receipts fail closed. Each step has its own
bounded observation request (512-byte synthetic ceiling). The app must
show the plan, scope and proposed inputs and obtain a separate explicit
task grant; the template never generates approval or authority.

1. **Service investigation:** selected session, DNS, exact approved port,
   initial service status, exact selected log window summary, second service
   status. Records before/after observations; does not change or restart the
   service or represent a recovery.
2. **Disk usage diagnosis:** session state, exact selected mount usage,
   memory usage. No enumeration across mounts/hosts.
3. **Configuration validation:** session state, explicit file metadata,
   selected service, comparison to the expected regular-file metadata
   revision. Metadata comparison is not syntax/content validation. A
   symlink/nonregular file marks evidence incomplete, never follows it.

Runbook summaries require the exact plan action/arguments, output ceiling,
expected run, target and contiguous receipt sequence from the plan start.
Incomplete, known-failed, truncated, unknown or nonregular metadata is
Partial; ambiguous results Uncertain; Complete means evidence collection
only. It never means the remote task, service health or recovery succeeded.
No arbitrary shell/runbook script and no preapproved test-host mutation
is currently enabled. Such changes require later exact operation templates,
fresh human approval where required, scoped least-privilege account,
verified before/after remote facts, and native disposable fixture evidence.

## Validation and remaining scope

Run `cargo test --locked -p workspace-core --test agent_observation_broker`
plus the #1 grant, #5 runtime and existing `ai_policy` suites. The fixtures
exercise all eight observations and three plans; exact port/mount/service/
source/window/path rules; stale target/account/run/generation and receipt
replay; invalid template parameters; cancellation and uncertain output;
known failure status; bounded actual synthetic bytes and aggregate script;
typed scalar validation; and untrusted-output canary discarded. No SSH
daemon, live target, process, shell, provider or credential is touched by
these new tests.

**Still required:** native transport-specific read-only actions, real
bounded/redacted log/file evidence, actual worker teardown and separate
Agent UI (including observed exit/duration/output and human stop/pause),
before/after verification of actual approved changes, reviewed mutating
templates with remote least privilege and native platform acceptance.
The existing draft-only UX, transports, provider access and release
permissions remain unchanged. Do not close the full #6 issue or enable
production behavior on the basis of this pure foundation.

In scope: `ai/broker.rs`, module export, typed observation rules in
`ai/delegation.rs`, bounded capability negotiation and private rejection
bridge in `ai/task_runtime.rs`, `tests/agent_observation_broker.rs`, this ADR.
No new dependency, entitlement, database or transport boundary.
