# Terminal folder synchronization review (#27, partial)

FR-009, FR-011, BR-06, SEC-T04, UJ-02, TC-008. Depends on #25 safe literal navigation and #22 experimental local shell metadata. No new process, network, privilege, persistent storage, shell or transport dependency is introduced.

## Capability status: live sync unavailable

The current shell metadata feature is an opt-in *local* experimental sideband fixture. A marker token correlates messages; it does not authenticate a remote source, distinguish nested SSH/TUI/multiplexer state, or prove a current remote working directory. The command-begin directory in history is not a post-command `cd` result. Never feed raw PTY output, OSC 7, prompt text, SSH output or command history into a navigation source. Do not infer ready prompt state or periodically run `pwd`. No reverse terminal `cd` action is implemented, enabled or sent.

The native Files browser now explicitly displays **Terminal folder sync · Unavailable** and tells the user to enter a path and click **Go** manually. An optional, bounded **Preview safety review** demonstrates a synthetic host `cwd-demo.invalid`, fictional account `demo`, a fixture route and literal path containing spaces, quotes and Vietnamese Unicode. The preview is prominently labelled synthetic and never inspects a real terminal or host. It offers explicit simulated confirmation or a nested-session refusal. Confirmation only displays a dry-run result; no Files path changes, connection, filesystem action, trust change, command, shell input or network I/O occurs. Demo controls are unavailable during real loading, existing safety dialogs or active transfers, and the preview is cleared when normal Files navigation, disconnect or host switch starts. It expires after 15 seconds; restart creates a fresh fixture.

## Typed future boundary

The pure `sftp::cwd_sync` model holds at most one reviewed candidate. Its `QualifiedRemoteSource` has no public constructor, so the shipped application cannot instantiate an isolated-live source. A compile-fail regression guards the boundary. The test-only hypothetical live variant demonstrates the eventual output shape without asserting any actual source qualification. The fixture outcome is a separate type from `Confirmation::Navigation`, with no adapter from fixture review to real I/O.

The future adapter must independently derive/verify the same exact target for both attached views: saved profile identity/revision, canonical endpoint, exact SSH account, environment and non-secret route stamp covering actual endpoint/jump/account/credential binding and configuration revision. A display label or shared IP is insufficient. A route stamp is not itself trust or access authorization. Use explicit attachment identity rather than choosing a pane by address. Both observation and current context must match the terminal session/generation/selection/source epochs and Files session generation/listing/visibility epochs; rotate them when reconnecting, switching/splitting/hiding/reselecting panes or requalifying the source. Dispose of the gate with the attachment. Even if an owner fails to rotate epochs, one gate rejects retargeting to a different host/account/route/environment and refuses a different attachment. Its replay cursor cannot be moved to another binding.

The gate accepts only a top-level ready, selected and unambiguous source and a visible already-connected matching Files pane. Inactive, disconnected, nested, multiplexer, busy, pending multiline paste, unsupported or ambiguous terminal states and hidden, loading, transferring or review-blocked Files states are refused. Exact literal absolute path validation rejects parent traversal, glob ambiguity, control/bidi/zero-width ambiguity, over 1,024 bytes and noncanonical syntax; spaces, quotes and Unicode composition are preserved. Invalid, unchanged, replayed, future-dated and stale observations never produce a confirmable review. Confirmation consumes the review once, rechecks the full current context and monotonic age, and returns only the exact scoped literal path, not a command. Even if a future live source produces a scoped result, the native adapter must revalidate the actual active client/saved route and pass through the existing reviewed Files navigation boundary before network I/O. No automatic navigation/reconnection is authorized by this metadata model.

## Reproducible validation

```sh
cargo test --offline --locked -p workspace-core --lib sftp::cwd_sync -- --nocapture
cargo test --offline --locked -p workspace-core --doc sftp::cwd_sync::QualifiedRemoteSource
cargo test --offline --locked -p workspace-core --test shell_history -- --nocapture
cargo clippy --offline --locked -p workspace-core --all-targets -- -D warnings
cargo check --offline --locked -p workspace-desktop
cargo clippy --offline --locked -p workspace-desktop --all-targets -- -D warnings
cargo fmt --all -- --check
python3 scripts/check-architecture.py
python3 scripts/test-architecture.py
```

Nine new pure tests passed, covering exact target and attachment mismatch, stale/reconnected/hidden/split/nested state, replay/retarget/cancel/expiry and safe literal paths, fixture-versus-live type separation and inability to qualify existing experimental metadata. The compile-fail doctest passed. Eight existing #22 shell metadata integration tests passed, including the disposable local Bash and Zsh separate PTY/sideband fixtures. Native Linux GPUI compilation and strict all-target Clippy passed; demo state regression was typechecked, not linked/executed as a GPUI test. No actual remote shell, credential, server, network probe, screenshot or macOS bundle was used/produced.

## Remaining acceptance

#27 remains open. Qualify an independently isolated **remote current** working-directory source, prove top-level ready/nested/TUI/paste/session transitions and exact terminal-to-Files attachment across tab/split changes using disposable synthetic hosts, then integrate an explicit one-shot native review and existing navigation route check. Reverse reviewed `cd` requires separate typed safe argument handling and proof of an empty top-level ready prompt; default off, not implemented here. Native macOS screenshot, interaction and release acceptance remain pending. Do not enable sync based solely on marker token, raw terminal content, user prompt heuristics, an assumed default host/route or a periodic shell command.
