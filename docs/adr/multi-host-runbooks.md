# Reviewed multi-host runbook foundation (#31)

**Status:** typed dry-run previews and sequential in-process synthetic
read-only execution with separately granted exact targets. Depends on the
[delegated-operation policy](delegated-agent-operations.md),
[task runtime](agent-task-runtime.md) and [read-only fixture broker](agent-observation-broker.md).
No live SSH, provider, PTY, command execution, file/network/credential
access, mutation or production operations. Existing manual snippets/AI
and transports are unchanged. This is a partial slice of issue #31, not
native multi-host operation or a complete release capability.

Requirements: US-010/012/013/017/019/028, FR-004/006/008/011/013/018/020/027/028,
NFR-005/006, TC-003/004/005/008/010/016/018/021/022/024,
SEC-T01/02/03/04/05/07/09.

## Template export and local dry-run preview

The three existing typed read-only templates are selected by `Template`:
service health, disk health and configuration revision comparison. V1
export is deliberately a fixed, canonical two-line UTF-8 format (for example
`remote-workspace/runbook/v1\nservice-health\n`). It contains **only** the
version and built-in template identifier. It does not serialize selected
hosts/accounts, endpoint names, path/log-source IDs, revision hashes,
resolved parameter values, grants/approvals, secret references, raw text,
provider output, receipts or arbitrary shell. Templates are not authority.
Import uses an exact finite allowlist of these three values: unknown versions,
extra fields/lines, commands, whitespace variants, invalid UTF-8 and
injected parameters fail closed. Imported templates require fresh local
binding and human review per host; custom user-authored steps, parameters
and parsers are not implemented in this slice.

Each separately app-selected host receives `RunbookParameters` with typed
service name, exact nonzero TCP port and bounded source/time/line log window;
or mount ID; or conservative absolute metadata path, expected revision and
service. Invalid values use the existing validated constructors, not shell
escaping/interpolation. The ordered preview stores each immutable resolved
`RunbookPlan`, including exact workspace/host/profile/account/route/session/
connection/binding generation/environment and each typed action/output cap.
No labels/group predicates create new hosts, and no parameter is inherited
from another host's output. A future desktop presentation resolves and shows
the inventory names/accounts, ordered typed operations and results; this
module has no UI or connection selector.

V1 admits one workspace at a time, distinct host and session inventory IDs,
only Development/Test contexts. Same host under another account/route and
cross-workspace group expansion are rejected. Production (even observe),
staging and unknown are not supported in this synthetic slice. Future PROD
work must default to observe, with fresh exact supervised approval for any
consequential action and no inherited automation or group approval.

The reviewed plan reserves at most eight hosts, 48 total steps, 64 KiB
aggregate output and 120 seconds. Every actual built-in observation has a
512-byte output ceiling (at most 24 KiB effective across eight service
health plans). User-selected smaller ceilings are enforced before dispatch.
Concurrency is explicitly one; no parallel worker/fan-out, background
broadcast, retry loop or implicit multi-host command. Parameters, steps and
budget are immutable once reviewed.

## Independent grants and actual synthetic dispatch

`FixtureBatch::new` consumes one non-cloneable `RunPolicy` and closed
`FixtureBroker` script per reviewed host, supplied by the trusted app, not
created from the template. Requires distinct run and synthetic provider
instance IDs, a fresh original grant and matching exact target. All scripts
must match complete reviewed order, sequence (starts at 1 per host), run,
target, typed action/arguments and output ceiling before any dispatch.
Script sample length plus the broker's shared 128-byte metadata allowance
must fit each 512-byte observation reservation; therefore aggregate retained
synthetic sample bytes fit the reviewed batch ceiling. Actual future wire
transport must enforce caps before allocation/frame decoding. These are
local fixture quotas, not network traffic, RAM measurement or billed tokens.

`dispatch_next` consumes exactly one reviewed step and accepts a freshly
resolved current binding from the trusted controller. Do not use a cached
preview ID as proof the live inventory/session/route/account still match.
Each host independently rechecks its original grant and expiry through
`TaskRuntime`, using a closed synthetic provider plan/tool event with the
reviewed action. No exposed provider ingress or untrusted callback. A
missing rule or expired host grant stops the batch rather than borrowing
scope, modifying parameters, automatically approving, opening a connection
or regranting. Existing runtime budgets reserve each output ceiling and
observe actual synthetic data lengths without refund. Batch additionally
tracks total reserved steps/bytes and actual receipt bytes separately; a
cancelled/ambiguous step with no receipt is not recorded as verified zero
traffic. The shared absolute monotonic deadline includes previous hosts'
time and waiting; no per-host restart of the group time budget.

`Receipt` from the existing closed broker retains only status, elapsed,
verified bounded scalar evidence and correlation metadata, not raw output
bytes or interpreter instructions. Every per-host summary is revalidated
against the exact original plan, run, sequence and target. A verified
observation of an inactive service, unavailable TCP or different file
revision is **not** evidence the service is healthy or an edit succeeded.

## Stop and per-host outcomes

Results are independently retained locally:

- `Pending` / `Running`: no receipts yet or an incomplete selected host.
- `VerifiedObservations`: all expected observations verified; not task/health
  success. `Partial`: completed collection with truncated/unknown/nonregular
  evidence.
- `Failed`: known failed observation (preserve its observed exit code and
  earlier receipts) or pre-dispatch admission/deadline failure.
- `Cancelled`: stopped a quiescent selected host; preserve earlier receipts.
- `Uncertain`: ambiguous in-flight cancel/disconnect/timeout/result; preserve
  only existing verified receipt facts, never invent a successful outcome.
- `NotRun`: later targets were never dispatched after global stop.

Known nonzero exit stops that host, discards its remaining script and grant,
and permits only an explicit subsequent dispatch on the next separately
reviewed host. Authorization/target drift, bad clock, budget/deadline,
invalid fixture, uncertainty or cancellation stop the entire batch; all
remaining unused grants and scripts are dropped/revoked. Cancellation is
checked before dispatch, within the broker's reserved step and after
receipt processing. A new clear token cannot restart the stopped batch.
Complete/partial/failed prior outcomes remain intact. `Finished` means every
host reached a terminal result, not every host is healthy. This pure
coordinator has no live worker, timer, transport, data write or recovery
policy; no retry of ambiguous operations or writes exists. A real native
worker must serialize cancellation/revoke with dispatch and reaping, verify
actual stop and report in-flight uncertainty.

## Verification and native gate

`cargo test --locked -p workspace-core --test agent_multi_host` exercises
two separately granted test fixtures, each of the three built-ins, distinct
per-host parameters/receipt identity, group bounds/time/clock, stale route/
account/connection/session, unsupported environment, missing/foreign/
duplicate/preused grant, no scope propagation, malformed exports/parameters,
script injection and exact expected receipt correlation. It verifies known
failure isolation, truncated evidence, ambiguous result, cancellation before
any dispatch and after partial evidence, in-flight uncertainty and no
remaining dispatch/replay. Tests are deterministic synthetic Rust fixtures;
no actual test server/credential/provider/shell is contacted.

Still needed before closing #31: native host selection/preview and Agent UI
(individual real observed status/output/verification, accessible stop),
qualified read-only transport and two actual disposable test host receipts,
real deadline/cancellation/worker teardown, native trust and production
observe policy. Future reviewed mutations need #1/#6/#7 exact fresh approval,
verified effect and no unsafe retry. Do not attach generic remote/shell
transports or mark this feature native-ready based on the synthetic slice.

Scope: `crates/workspace-core/src/ai/multi_host.rs`, module export in
`ai.rs`, visibility of the existing broker metadata allowance, integration
test `agent_multi_host.rs` and this ADR. No new dependency, entitlement,
provider, native view, transport, database or actual write capability.
