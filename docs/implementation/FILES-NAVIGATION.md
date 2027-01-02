# Files navigation and listing metadata (#25, partial)

## In scope

FR-009, UJ-02, BR-06, SEC-T04, TC-008: local-first browsing of metadata only. This slice is based on the reviewed upload plan (#13) and preserves the existing explicit SFTP mutation review (#43). No network connection is opened by sorting, filtering, selecting, bookmark creation/removal, or displaying metadata.

- **Remote**: enter an absolute literal path and click **Go**. The last successful path and its listing stay paired until a new listing succeeds. Back/Forward tracks up to 64 successful visits; failed requests retain the last known listing with an error and explicit Retry. Folder rows are selected first for inspection and opened by **Open folder**. Up and Refresh remain available. Navigation requests are serial and use a separately cancellable listing operation; disconnect/host switch/drop invalidates this browsing scope without cancelling the underlying queue's unrelated transfers. Saved host identity, endpoint, account, environment, exact live client/route, and generation anchor the scope. Before explicit navigation the worker checks fresh saved metadata and the immutable client route; a changed/ambiguous context disconnects the browser rather than reusing another route. No new probe and no trust relaxation are added.
- **Bookmarks**: up to 32 per current live remote connection; no automatic navigation or auto-connect, no reload across a reconnect, host/profile/account/route/environment change, or app restart. This deliberately avoids persistent cross-environment bookmark leakage. Local bookmarks are separately bounded to the canonical picker-selected root; an explicit root selection resets them. Local navigation is still checked by the existing canonical containment/symlink guard. Invalid/unrepresentable local bookmark text is not offered as an ambiguous clickable path.
- **Read-only inspector**: selecting a remote row shows the exact account, endpoint, environment, and reported path, symbolic mode, octal Unix mode (including setuid/setgid/sticky when recognizable), owner/group as reported by the server, text modification time and bytes. Unknown mode formats are labelled unknown. This is **the loaded listing observation**, not effective ACLs, resolved identity, canonical symlink destination, UTC timestamp, or fresh stat. No chmod, sudo, permission change, shell command, or hidden per-row stat is performed. Links are identified, not automatically followed; an explicit safe absolute address can browse a server-resolved path. Ambiguous/non-UTF-8/control/glob/traversal/bidi-display operands are not acted on. Valid spaces and Unicode composition are preserved, not trimmed or normalized.
- Remote names, size and type can be sorted, folders first; hide/show dotfiles and case-insensitive Unicode filter perform local projections. GPUI renders the visible remote row range using `uniform_list`, rather than allocating a view for each row. Local listing remains capped at 512 entries using the existing UI. The old transport `list` API uses the same parser without allocating inspector metadata strings, and `list_detailed` retains metadata from the same bounded `ls -lna` output.

## Validation

```sh
cargo test --offline --locked -p workspace-core sftp::metadata -- --nocapture
cargo test --offline --locked -p workspace-core --lib sftp::tests::listing
cargo test --offline --locked -p workspace-core --lib sftp::tests::parses_macos_sftp_listing
cargo clippy --offline --locked -p workspace-core --all-targets -- -D warnings
cargo clippy --offline --locked -p workspace-desktop --all-targets -- -D warnings
cargo fmt --all -- --check
python3 scripts/check-architecture.py
python3 scripts/test-architecture.py
```

The synthetic 10,000-row core projection test exercises name ordering, size ordering, dotfile filtering and a Unicode query with no I/O. A debug-profile Linux run completed all three projections in 24.84 ms; this is a single observed run of CPU-side projection only, not a native macOS rendering/FPS or RSS benchmark. All seven new core tests passed. The native desktop all-targets strict Clippy compiled the additional scope/cancellation regression test; it was not linked/executed as a GPUI test in this Linux environment.

## Still open

Persistent bookmarks with reviewed schema and identity migrations, explicit safe permission edits and result verification, richer local metadata/sorting/navigation controls, Finder-grade keyboard and context-menu behavior, drag/drop (#13), and live disposable-server symlink/permission fixtures remain follow-up work. Normal remote absolute paths may resolve via server-side symlinks; no claim is made about canonical target identity. macOS UI screenshots, native interaction benchmark, native bundle/signing and release acceptance were not produced here. This implementation does not close the full issue #25.

### Contextual dock integration

A Files connection prepared by the session dock retains its exact `FilesPin` (saved host/profile/revision/account/options). Initial connection, explicit navigation and the reviewed upload workflow all use the same fresh-inventory route-plan boundary; no separate endpoint-only lookup, silent route adoption, or reuse of a changed pin. Navigation and the selected upload plan additionally compare the exact immutable SFTP client, browsing generation, selected host/account/environment and directory. A changed dock pin or saved revision invalidates the new review rather than granting access to a different context. Unrelated transfers retain their existing connection ownership and cancellation semantics.
