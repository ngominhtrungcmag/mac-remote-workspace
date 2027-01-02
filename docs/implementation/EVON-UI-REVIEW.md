# Native SFTP confirmation review

Scope: GPUI Files screen, based on source review of the existing confirmation paths and the product requirements. Review lens: Evon UI/UX (revision `d805b303fe8d93a925d58766b18fd0648b95d511`), adapted to the native stack rather than importing web components. This is not a redesign or a visual sign-off of a running native application.

## Findings and corrections

| Severity | Source-level finding | Correction |
| --- | --- | --- |
| High | Delete confirmed against current mutable selection and displayed the current host rather than a captured approval. The generic copy did not explain folder, link or file consequences. | Capture a per-review target and revision, display connection, account, environment, exact path and kind, explain the consequence, and reject stale confirmation before handing it to the transport. |
| High | Rename displayed one entry but resolved the operation from current selection; invalid input closed the dialog, and directories/symlinks appeared actionable although the supported rename policy rejects them. | Use the reviewed path and directory; reject stale targets; keep invalid input open with guidance; disable unsupported kinds with a reason; preserve literal valid names. |
| Medium | The destructive dialog did not make the safe decision the default focus, and production warning lacked concrete target context. | Focus the non-destructive action, make context explicit, retain the production warning, and let the action row wrap in narrow windows using the existing theme/layout components. |

This retains the existing overwrite review and transport semantics. A review snapshot checks UI state, not remote filesystem identity: another process can still modify a file after listing, and this is not a remote locking mechanism. Folder deletion is limited to empty directories; no recursive delete was added.

Traceability: FR-011 / US-013 (explicit SFTP targets and production warnings); FR-015 / US-015 (keyboard/focus); SEC-T01 / SEC-T04 (stale state and safe paths), TC-008 (listing kinds and path handling). TC-010 remains relevant to the unchanged overwrite workflow; this change does not claim that fixture passed.

## Verification

- Five isolated regression tests exercise target identity, revision/cancellation, direct-child paths, literal names and bilingual consequences without connecting to any server.
- A desktop Screen unit test additionally exercises selection, loading, session, directory, account, cancellation and reopening against local fixture state. It requires the native desktop crate build.
- `cargo fmt --all -- --check` and `git diff --check` passed.
- Native workspace tests could not run offline on the Linux review environment because `aes v0.8.4` was not cached. Native compilation, visual screenshots, actual keyboard behavior and VoiceOver are not verified here.

Manual follow-up on macOS, with a disposable SFTP fixture only:

1. Open delete for a regular file, empty folder and symlink; verify actual target, account, environment and consequence. In Production, verify warning remains obvious.
2. Cancel by button and Escape, reopen and ensure old approval cannot be reused. Verify keyboard focus starts on the safe action and keyboard traversal is visible.
3. Change host/session or selection, or refresh while a confirmation is open. A stale reviewed target must not initiate a write.
4. Rename a regular file using Unicode and literal spaces; whitespace-only, same-name, traversal and wildcard-like values must not dispatch. Check the error remains understandable and editor remains usable.
5. Confirm rename is unavailable for links and folders; check narrow layout, both supported locales, light/dark appearance and VoiceOver.
6. Run normal transfer/overwrite collision and cancellation regressions on the disposable fixture.
