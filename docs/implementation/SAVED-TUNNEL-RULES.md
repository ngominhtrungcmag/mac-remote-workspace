# Saved loopback forwarding rules (#28)

This scope adds persistent local forwarding rules to the existing Rust/GPUI
Network → SSH tunnels screen on macOS/Linux source builds. Windows remains
unavailable. Local rules bind 127.0.0.1 only and reuse the existing strict SSH
trust and managed process boundary. Dynamic SOCKS and remote forwarding are
**unavailable** (typed modes rejected); no HTTP CONNECT, public listener,
auto-start, auto-reconnect or new transport is introduced.

US-006/008/010/019, FR-005/006/008/019, TC-004/005/015/024, SEC-T03/07.
Existing published v1.2.0 archives do not contain this source change.

## Workflow and safety

1. In All hosts, open the intended saved SSH host's tunnel action, then
   Network → SSH tunnels. A one-off direct endpoint with no matching saved
   host is also supported. A manually typed address matching an existing
   profile requires selecting that exact profile, rather than inheriting
   another profile's options.
2. Enter name, SSH account, local port (1024–65535), remote endpoint and
   port. **Save rule** saves metadata only, not a connection. Listener port
   is unique across saved rules to avoid conflicting profiles.
3. A reopened row is Stopped. **Review** shows the name, loopback listener,
   destination, gateway account and resolved route/environment. **Start
   reviewed rule** explicitly starts that row, independently of mutable
   form inputs; cancel the review if not intended. Unknown/changed SSH
   keys are rejected by the existing strict trust path.
4. The chosen profile ID, revision, route, environment and identity-path
   metadata digest are compared with fresh inventory before and after
   trust review. A changed or deleted host/rule requires reviewing the
   current host and creating a new rule. A changed route cannot silently
   fall back to direct. No private-key bytes or vault references are saved.
5. The actual process status remains runtime-only. Stop cancels/reaps
   the existing managed child; Cancel interrupts pending start; Remove
   stops the owned listener and deletes metadata. Copy returns the loopback
   endpoint only. Reload is available while no rule is starting or running;
   it never reconnects. App shutdown stops processes and clears pending
   callbacks without losing the saved metadata.

Rules are stored separately from the inventory in the app's private local
data directory as `tunnel_rules.sqlite3`, schema 1. Per-row bounded,
allowlisted typed metadata contains no passwords, transcripts, keys,
trust decisions, process state or automatic start flag. The optional key
path is represented only as a digest of the path string (not key contents,
not a trust pin). SQLite transaction/unique port constraint prevents
duplicate saved listeners; stale delete uses exact row match; malformed
or unsupported mode data fails closed. Local storage is not encrypted by
this feature: profile names/addresses/account/route remain operational
metadata. Do not copy this DB into public diagnostics.

Multiple application windows may show old metadata until explicitly
reloaded. A stale row cannot start after it is removed or changed in
storage. A listener already running in another window is not remotely
controlled by metadata operations in this one; use its owning window to
stop it. Existing OS/OpenSSH bind errors remain authoritative for ports
already occupied by other processes. No cross-window live job manager is
claimed.

## Verification and remaining gate

The tests exercise captured route/account identity, stale row removal,
changed profile revision/options, rejection of unsupported modes and
duplicate ports, round-trip metadata-only reload, private-file/symlink
checks, and cancellation/row alignment without connecting.

```sh
cargo check --locked -p workspace-desktop --tests
cargo clippy --locked -p workspace-desktop --all-targets -- -D warnings
cargo test --locked -p workspace-desktop --bin workspace-desktop tunnel_profiles::tests
cargo test --locked -p workspace-desktop --bin workspace-desktop stopped_rule_rows_remain
```

Native GPUI interactions, actual bind conflicts, traffic through a
disposable trusted server, app quit/update, keyboard/focus/spacing and
cross-window lifecycle remain separate acceptance. No SSH server,
listener, process, credentials or real host data was used in this
change's local tests. Do not close #28 until those integration gates and
the remaining scoped forwarding modes are addressed.

Local Linux verification: locked offline desktop check including tests and
all-target Clippy with warnings denied passed, as did formatting and the
architecture-only gate. The five metadata/SQLite tests were also executed
successfully in a temporary isolated Rust harness that includes the actual
profile module and substitutes only fixture Host/route presentation types.
The full desktop test binary rebuild was cancelled to avoid a lengthy GPUI
dependency build; the added Screen cancellation test was typechecked, not
executed. No native screenshot or interactive acceptance is claimed.
