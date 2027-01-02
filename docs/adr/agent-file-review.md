# Agent file inspection and reviewed replacement foundation (#7)

**Status:** in-process synthetic review/staging and actual comparison of
bounded in-memory fixture bytes, using the [task grant](delegated-agent-operations.md),
[task runtime](agent-task-runtime.md) and [observation broker](agent-observation-broker.md).
No native SFTP dispatch, actual local/remote file access or change, provider
request, credential access, process or shell call is implemented/enabled by
this change. The existing manual SFTP and draft-only AI paths are unchanged.
This slice does not complete all acceptance criteria of #7.

Requirements: US-011/012/013, FR-004/009/010/011/013/026/028,
NFR-005/006, TC-003/004/005/008/009/010/016/018/024,
SEC-T01/02/03/04/05/07/09.

## Typed, exact inspection scope

A trusted controller owns one selected synthetic file and the current live
`TargetBinding` (workspace, host, profile, account, route generation, session,
connection generation, binding generation and environment). `inspect_fixture`
requires a pending `Action::ReadFile` that the same `TaskRuntime` admitted
under the original grant. Exact file path and all target fields must match.
A directory-level read grant alone cannot select another file in this
fixture. The policy still controls expiry, step ceiling, output reservation,
request sequence and cancellation. Only Development/Test fixtures qualify;
production, staging and unknown are denied even if a policy permits a
read. A write requires `ReplaceExact` and an explicit fresh human review,
including in ScopedAutomation mode. Observe-only grants cannot write.

The transport-free `PathProof` must positively represent a unique regular
file with no symlink, hard-link alias, nonregular component or link traversal
in **any parent directory**. Unverified capability, unknown identity or
ambiguous resolution refuses the operation. This is deliberate synthetic
input from a trusted test controller; the proof is not established by string
validation, a provider or the current native SFTP implementation.

`RemotePath` admits a conservative absolute ASCII POSIX grammar without
hidden components, traversal, controls, metacharacters or empty segments.
A second denylist rejects common secret-bearing components and extensions
(including SSH keys, passwd/shadow, credentials and `.env`/PEM/key files).
The file and full path are never interpreted as a command.

## Bounded local content, privacy and exact diff

Fixture construction checks size **before copying**. Inspection and proposed
replacement each allow at most 16 KiB UTF-8, 512 LF-delimited lines, and 2 KiB
per line. LF and tabs are preserved exactly; invalid UTF-8, CR, unsafe/bidi
controls and detected sensitive-text markers are rejected. The existing
local AI sensitive-marker filter is reused conservatively. For a secret
canary the entire sample is rejected; do not silently substitute `[REDACTED]`
into a patch that overwrites unknown bytes. This is not a comprehensive
secret detector or DLP assurance. Binary, unknown, hidden, large and
ambiguous files remain outside the supported slice.

`Source` is a non-cloneable, bounded local inspection snapshot produced only
by that successful synthetic grant dispatch. Its age is limited to less than
60 seconds; even during stage/commit, reinspection is required after that.
The proposed UTF-8 replacement is immutable, non-cloneable and exact. No-op
proposals fail. A line-based diff shows the whole changed region with equal
whole-line prefix/suffix counts; a region may contain several edits and
unchanged interior lines. Original text, line endings, UTF-8 bytes and final
newline are not silently normalized. A future local UI should use an
escaped, non-executable text rendering with explicit whitespace/newline
markers, never treat text as a command or an approval. Provider-generated
instructions contained in a comment are inert data.

Review displays the target, full selected path, original and intended byte
sizes, SHA-256 fingerprints, identity/revision, diff and the intended effect
(replace exactly this file; no service restart or other action). It exposes
`rollback_guaranteed() == false`: the fixture supplies no native rollback
strategy. The old source exists only in the bounded review object until its
consumption. No backups, persistence, cloud disclosure, embeddings or
provider input are created. Sensitive text is not included in Debug/audit,
and raw text is not propagated through `TaskRuntime` events. Its local
getter is for future trusted review presentation only. No content serialization
or provider/network API is supplied. A real provider integration must show
exact destination/scope/data/redactions and obtain separate explicit consent
before any cloud-bound context; local integrity must not depend on redaction.

## Immutable approval and compare/verify

Inspection computes the actual SHA-256 digest over bounded bytes, exact size,
and a domain-separated SHA-256 revision binding the validated path (length
and bytes), nonzero object identity, ancestry generation, revision generation,
size and digest. Target binding is verified independently by the grant. A
file replaced with same-size different bytes or different object, ancestor,
revision, path/target/route/account does not match. Actual remote support
for strong identity and races is not assumed from SFTP size/mtime alone.

`Proposal::action` supplies the existing exact `ReplaceReviewedFile`
descriptor, binding expected revision, staged digest and staged size. It
does not grant authority or create a challenge. Before showing a diff, the
controller binds it to the precise pending `Challenge` with `prepare`. That
review is non-cloneable and can only be accepted by explicit `decide` in the
matching `AwaitingApproval` runtime state. Foreign/stale run, target,
challenge/sequence, invocation or modified descriptor do not pass; identical
reproposals must get a new review. Denial consumes the proposal, and a
consumed approval cannot be reused. The existing `RunPolicy` enforces its
approval lifetime; the shorter-or-equal fresh-inspection age bounds the
synthetic commit too.

The only executable path is a single-use `ApprovedReview::apply_fixture`:

1. Check live grant/current binding/approval, expected source and path facts,
   immutable staged size/digest and output ceiling. Refuse collision, expired
   snapshot, revision overflow, time/budget breach or mismatch before any
   modeled mutation.
2. Reserve the exact challenge through the existing runtime. The staged bytes
   are the reviewed in-memory replacement, not an actual staged file or raw
   provider/shell input. Fixture faults can introduce a fresh concurrent state
   or cancellation. Compare every source fact again immediately before the
   modeled commit; if changed or unverified, preserve the newly observed
   state, settle known noncommit and stop. No fallback/retry.
3. Replace only in-memory synthetic bytes and advance its revision. Recompute
   actual read-back facts and compare against expected bytes/digest/size and
   identity. Connection loss or mismatch yields `Outcome::Uncertain`, not
   success or a retry. A receipt explicitly records `fixture_replaced`, never
   real remote progress. A verified receipt means the specific fixture effect
   matched, not that the user's task or a service recovered.

Completion, cancellation, manual takeover, provider restart/expiry and
cross-session/rebind invalidate old work. Capture cancellation before, after
reservation and before/after modeled commit. The underlying conservative
in-flight stop state is Uncertain; in fixtures a known prior noncommit can
remain intact. This logic is not a synchronization primitive or a guarantee
of stopping a real worker. A native broker must serialize these checks with
commit/revoke and explicitly report actual cleanup/uncertainty.

A read charges actual bounded synthetic content bytes plus 128 bytes of
metadata against the admitted output limit and the run ceiling. Replace
requires at least the 128-byte metadata ceiling and respects both the
16-KiB staged cap and exact grant maximum. Elapsed fixture staging is capped
at 5 seconds and checked against the inherited deadline. None of these
counts claim real network traffic, provider tokens, cost or RAM savings.

## Production gate and tests

The current `SftpClient` uses OpenSSH batch operations and safe manual
transfer staging. This module deliberately does **not** wrap its manual
Replace policy as an agent compare-and-swap. A real adapter requires strong
canonical ancestry/no-follow identity proof, handle/same-server identity
and host-key/route verification, bounded streaming reads, exact selected
identity and fresh comparison immediately before atomic no-surprise commit.
If server features cannot prove safety, keep the operation review-only. A
separate lstat then generic rename cannot establish race-free semantics.
Use no-clobber unique staging, verified staged bytes, explicit reviewed
replacement, no symlink/hard-link aliases, permission/ownership metadata
preservation where appropriate, and verified read-back. Need a reviewed
exact rollback policy (or clear no-guarantee disclosure before consent),
verified cleanup, interruption/disconnect and user takeover on actual
workers. No arbitrary directory sync, new server discovery or file execution.

`cargo test --locked -p workspace-core --test agent_file_review` exercises
synthetic exact text and diff, UTF-8/newline and secret/control canaries,
path aliases/link faults, content/metadata/step limits, foreign target/run,
compose and altered descriptor, all target fields, stale approval and
reproposal, concurrent file change/same-size changed hash/identity, staging
collision/timeout, revoke/cancel, read-back mismatch/loss and no replay.
These new fixtures do not access native file or remote resources. Native
macOS/GPUI UI, disposable SFTP tests for identity/rename/rollback races,
provider consent/disclosure and actual tested teardown remain required;
no real remote operation has been verified here. Keep #7 open until those
gates are met.

Scope: `crates/workspace-core/src/ai/file_review.rs`, module export in
`ai.rs`, `crates/workspace-core/tests/agent_file_review.rs`, this ADR.
No new dependency (existing locked `sha2` is reused), transport, entitlement,
provider, database, native view or other owner's file changed.
