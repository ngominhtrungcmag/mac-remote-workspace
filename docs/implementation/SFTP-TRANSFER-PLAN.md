# Reviewed SFTP upload plans (#13 / US-012, FR-010)

**Status: bounded multi-file upload planning, reviewed add-only queue and
local staging implemented; native disposable-server and complete issue
acceptance remain open.**

In the Files Browser, keep the existing single-file Upload/Download workflow
or choose **Plan uploads…**. The additional action opens a native multi-file
picker. It shows an exact connected host/account/environment and absolute
remote folder, each local source → remote destination, expected bytes and
its disposition. The virtualized list caps a plan at 128 selections.
Only ordinary files whose paths and metadata can be reviewed are eligible.

- Existing destination or two selections targeting the same filename:
  keep the existing destination and skip, rather than guess a winner.
- Symlink, symlink ancestor, unsupported path or folder: blocked.
- Select eligible rows and explicitly queue the plan. The review is consumed
  once; a canceled or failed review must be recreated. This plan does not
  offer bulk Replace, automatic replay, or recursive directory creation.
  The existing separate single-file overwrite confirmation remains available.

## Safety and resource boundaries

The preview reads local file metadata only. It records the exact regular-file
inode/device/size/mtime/ctime; selected paths must be absolute, canonical and
not symlinks. Source identity is checked at confirmation and again at worker
start. On macOS/Linux the worker opens the final source with
`O_NOFOLLOW | O_NONBLOCK`, verifies the opened inode before reading, and copies
it in bounded 64 KiB chunks into a private 0700 directory with a 0600 payload.
It verifies the observed byte count and source identity after copying and
before any remote upload. This stage consumes extra local disk space for the
current file but not file-sized RAM; failed/canceled stages are not uploaded.

Opening or changing another remote folder/host/session invalidates the
review/active batch lease. The native adapter compares the active client,
saved host identity, endpoint/account, route and environment with fresh local
metadata before queueing, and before every worker and remote upload after
staging. It does not probe a host or read key contents to validate the plan.
The existing pinned SSH trust path remains the authority for remote operations.

The existing bounded queue reserves all plan rows or none, uses one worker
per reviewed batch and retains one global running SFTP operation at a time.
Cancellation covers both queued and active work; the existing short final
publication step is intentionally not interrupted midway. Completed files
remain complete. A remote destination that appears after preview is still
protected by the existing `ConflictPolicy::Reject` stage-and-no-clobber
publication. Reviewed collision failures do not open a replacing/replay
prompt, including before the native UI receives the queue IDs. This does
not pin the physical identity of a remote parent directory against arbitrary
server-side symlink changes; do not claim that stronger guarantee.

Plan totals are expected reviewed bytes, while completed bytes are counted
only following reported upload success. OpenSSH batch provides no measured
mid-upload remote bytes, rate or ETA; active and failed/canceled unknown
progress remains unknown, not zero or a guessed percentage. The queue shows
completed/failed/canceled items and known bytes separately. Zero-byte files
count as individual completed items and never divide by a zero total.

## Verification

```sh
cargo test --locked -p workspace-core --lib sftp::plan::tests
cargo clippy --locked -p workspace-core --all-targets -- -D warnings
```

Synthetic tests cover Unicode and empty files, existing/duplicate destinations,
folders and ancestor/final symlinks, changed source/scope, private-stage
permissions and byte/hash equality, cancel during copy, invalid/denied
source handling, stale metadata guards before workers, atomic queue capacity
and measured/unknown aggregate progress. The test guard rejects before any
remote operation; no real host, production credential or remote transfer is
used. The local stage's hash comparison is not a remote-transfer hash proof.

## Remaining acceptance

- Native UI smoke, drag-and-drop and multi-selection in the pane itself,
  disposable Linux/macOS transfers, denied remote access/interruptions,
  collision behavior and end-to-end hashes (including large files).
- Recursive and empty-directory transfer workflow with explicit ancestor
  identity and no unsafe symlink traversal; no silent folder mirroring.
- Verified resume only after partial-content and original-byte identity
  can be independently established. No resume functionality is claimed.
- Rate/ETA only when the transport provides actual measurements; keep
  external-editor conflict-sync deferred.

### Contextual dock integration

Reviewed batch capture, confirm and each worker reuse the same fresh-inventory route preflight as the scoped navigation browser, including a dock-initiated connection's exact saved host revision, account, options and pinned route. The review also binds the same immutable SFTP client and browsing generation. Stale route/pin or ambiguous shared-endpoint identity refuses the batch; no new network probe or credential access is introduced. Existing queue no-clobber staging and cancellation semantics are unchanged.
