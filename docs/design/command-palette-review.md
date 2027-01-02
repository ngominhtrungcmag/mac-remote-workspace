# Command palette usability review

Requirements: US-003, US-015, US-020; FR-003, FR-015, FR-019, FR-020.
Keep strict host trust (SEC-T03) and existing connection/session boundaries.
Scope: the Rust/GPUI command palette in `crates/workspace-desktop/src/main.rs`
and strict quick-connect endpoint parsing in `workspace-core`. No changes to
transport execution, credentials, settings storage, snippets confirmation,
or RDP/SFTP capabilities.

## Review rounds

1. **Context and entry.** The search box opens with a clean query. The saved
   host group retains favorites and existing inventory matching. A result
   explicitly labels SSH, SFTP, tunnel setup, and RDP (copy on platforms
   without an RDP launcher); saved results include production/staging/dev,
   address and port. The long-form selected endpoint and tooltip are useful
   when a row is narrow.
2. **Discoverability and density.** Workspace actions, saved hosts, unsaved
   SSH setup and confirmed snippets have separate headings. The result area
   is scrollable, with less room consumed on short windows. Searching a
   missing alias does not create a surprise SSH target. Use
   `connect host` for a single-label unsaved host, or `user@host:port`
   for a complete endpoint; bracket IPv6. A matching saved endpoint with no
   typed username precedes manual setup. Scoped `ssh`, `sftp`, `tunnel`
   and `rdp` searches only return compatible saved hosts.
3. **Keyboard and error states.** The search input owns result navigation.
   Up/Down wraps and scrolls the selected row into view. Enter acts only on
   the exact selected item, never a substituted row after host/snippet
   changes. IME composition and snippet editing retain their own keys;
   held Enter is suppressed. Escape leaves the snippet draft or dismisses
   the palette and restores the previous focus. Tab traversal stays within
   the dialog. Distinct empty states explain scope and invalid endpoint
   syntax. Quick Connect opens the existing manual setup, never connects
   on typing; any saved-host opt-in quick sign-in remains unchanged.

## Verification

Use the existing unit tests for filtering, saved-versus-manual routing,
stale host revision, stale snippet command, key selection and scroll bounds.
Manual native acceptance remains necessary: launch the app, check English
and Vietnamese in light/dark modes at normal and the smallest supported
window, verify focus navigation and a long endpoint, and inspect actual
macOS/VoiceOver behavior. Do not interpret a successful Rust build or a
logical viewport test as a native screenshot.
