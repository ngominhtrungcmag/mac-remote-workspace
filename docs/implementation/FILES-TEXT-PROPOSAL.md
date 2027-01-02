# Human text proposal preview (#26, partial)

## Scope and explicit capability limits

FR-009, FR-011, BR-06, SEC-T04, UJ-02, TC-008. This slice builds on the scoped Files inspector (#25) and preserves the reviewed upload/mutation boundaries (#13/#43). It is **not a remote text editor or a remote working-copy fetch**. The current OpenSSH batch adapter cannot establish a stable no-follow remote file identity, enforce a bounded in-memory read, or atomically compare identity/hash/mode and replace a remote file. In particular a file can be replaced by a symlink after the listing; `get` would write to disk and may read a different object's contents or exceed a stale listed size. Do not enable that as a supposedly safe preview. #12's structured transport work is a prerequisite for stronger semantics.

### Native interaction

1. Connect using the existing explicit trust flow. Select a listed representable ordinary file (at most 64 KiB). In its Files metadata inspector click **Review text proposal…**. Symlinks, directories, other file types, invalid/ambiguous paths and oversized entries cannot create this proposal. The exact selected host/profile, endpoint, environment, account, trusted live client/route, session and listing revision, item path/type/size, and reported mode/owner/group/time identify the observation. A PROD target is prominently labelled.
2. The modal clearly says that **remote bytes and identity are not verified**. Click **Choose local UTF-8 reference…** only if you have an existing local reference copy. This is an explicit native file picker, not a host download, local filesystem search, external editor or implicit association by filename. Local and listed-remote sizes are separately labelled; no claim is made that the reference matches the remote file. The worker checks the exact saved route metadata against the live immutable client before and after loading; this does not probe a server, read credential contents, or change host trust.
3. Compare line-numbered **LOCAL REFERENCE** versus **DRAFT** with exact byte sizes and separately labelled SHA-256 digests of those local versions. Select a line, replace it in memory, then explicitly **Apply to draft** or **Cancel line edit**. An in-progress line edit is not silently replaced by another selection. Show only changed lines or reset the draft. Three existing end-of-line states are preserved (LF, CRLF, no final newline). Tabs and trailing spaces are visually marked; the full selected original can be horizontally scrolled. This is a bounded single-line replacement proposal, not general insertion/deletion or syntax-highlighted editing.
4. **Save remote (unavailable)** is visibly disabled and has no handler. No content is saved, uploaded, sent to an external editor, copied to a new local file, placed in an agent prompt, or used for sudo. Close/discard drops the in-memory reference/candidate; host switch, disconnect, listing replacement or filter/selection invalidation revokes the draft. A stale callback is ignored and any local loading token is cancelled. The UI never treats a local-only hash or remote listing metadata as proof of remote identity.

### Local data handling

- `sftp::text::load_local_reference` reads only the explicitly chosen local file. It checks absolute representable path, canonical-path equality, regular/non-symlink path, device/inode/size/mtime/ctime, opens nonblocking with `O_NOFOLLOW`, and compares the opened descriptor identity before and after reading and the named path afterward. Ancestor symlink/path substitution, special files, size change and cancellation fail closed. This is a bounded local observation, not a guarantee against malicious storage/server behavior.
- At most 64 KiB input and draft, 2,000 lines, 4,096 UTF-8 bytes per line excluding line endings. The loader enforces `take(limit+1)` and all bounds before exposing bytes; the proposal validates replacement and total size before committing any draft edit. UTF-8 is strict; NUL/unsupported control characters, ANSI/bidi/zero-width ambiguity, lone CR, BOM, binary or invalid encoding cause a clear rejection. No lossy conversion or silent newline/Unicode normalization.
- The selected reference is opened read-only, never modified. No temporary content copy, app file cache, SQLite record, diagnostics/log transcript, crash-report field or provider call is created. Proposal types containing text do not implement Debug. Text is retained in ordinary process/UI memory only for the active proposal; no claim of cryptographic erasure or OS swap prevention.

## Validation

```sh
cargo test --offline --locked -p workspace-core sftp::text -- --nocapture
cargo clippy --offline --locked -p workspace-core --all-targets -- -D warnings
cargo check --offline --locked -p workspace-desktop
cargo clippy --offline --locked -p workspace-desktop --all-targets -- -D warnings
cargo fmt --all -- --check
python3 scripts/check-architecture.py
python3 scripts/test-architecture.py
```

Five actual core tests passed: exact Unicode and mixed EOL bytes/hash, dirty/reset and invalid edit atomicity; total/line/count/binary/control/encoding bounds; exact selected synthetic local file, no modification, symlink/ancestor/ordinary-file/size/cancel rejection; deterministic mutation during bounded read rejects rather than returning mixed data. Native Linux GPUI desktop check and strict all-targets Clippy passed; the desktop regression for listed regular-file target, symlink/large-file rejection, listing revision invalidation and cancellation on host replacement was typechecked, not linked/run as a GPUI test. No real remote server, credentials, reference document or network probe was used.

## Remaining acceptance

#26 remains open: a version/identity-bound bounded remote read without disk leakage, conditional same-directory replacement with verified bytes and permissions, interruption/TOCTOU tests on disposable servers, collision reload/save-copy UX, multiline editor insertion/deletion/find/replace and syntax highlighting, and optional explicitly reviewed external-editor handoff. Native macOS UI screenshot, interaction, build/bundle/signing and release acceptance still need independent evidence. Do not enable remote save by treating CLI `get` + upload/rename or two separate stat/hash checks as an atomic compare-and-replace.
