# Reference Adoption Plan

Updated: 2026-12-31

## Purpose

Use proven open-source products as behavioral and UI references while keeping the Mac Remote Workspace Rust/GPUI application local-first, macOS-first, and compliant with its security boundaries.

This plan applies to `crates/workspace-core/**`, `crates/workspace-desktop/**`, Rust integration tests, and the active implementation playbook. It does not authorize changes to the historical Swift, Tauri, or unrelated prototype paths.

## Delivery plan

Use the [task checklist](TASKS.md) to record completion and evidence. The [roadmap](../12-roadmap-backlog.md#4-next-implementation-slices) defines milestone order.

1. **M1 — UX Foundation:** verify the workflows in `81ab123` on disposable hosts. Resolve sign-in, transfer safety, layout and accessibility regressions before expanding the session UI.
2. **M2 — Professional Terminal:** define pane ownership and focus first. Implement split/resize, then tab and window controls, preferences and disconnected layout restoration. Validate keyboard routing before cross-pane actions.
3. **M3 — Professional SFTP:** connect selection to source and destination panes. Build a bounded transfer plan before recursive or concurrent work. Add verified resume and editor round trips after conflict handling is proven.
4. **M4 — Windows App integration:** verify each setting against Windows App on macOS using disposable PCs. Record supported combinations, expose only tested handoff options and preserve manual fallback.
5. **M5 — DevOps Workspace:** reuse M2 layouts and M3 transfer context. Deliver tunnel lifecycle and SSH config import separately, then project workspaces, snippets and diagnostics.
6. **M6 — Embedded RDP:** evaluate FreeRDP in an isolated prototype. Record a go/no-go decision before implementing in-app sessions. Keep the external launcher available regardless of the decision.

For each milestone, capture native EN/VI screens, test keyboard and failure paths, run the [playbook checks](IMPLEMENTATION_PLAYBOOK.md#native-validation-baseline), and attach reproducible evidence to each task.

## Reference matrix

| Product | Adopt as reference | Reuse policy |
|---|---|---|
| Microsoft Windows App for macOS | PC library, accounts, gateways, display and resource redirection | RDP behavior benchmark. Verify client support before promising handoff parity. |
| Tabby, iTerm2, WezTerm | Split panes, tab navigation, keyboard focus and layout restore | Compare keyboard workflows and terminal behavior. Keep explicit reconnect. |
| FileZilla | Pane selection and concurrent transfer queues | Preserve collision checks and safe cancellation. |
| OpenSSH | Config precedence, jump hosts and forwarding | Parse supported data only; never execute imported directives. |
| R-Shell | Combined SSH, SFTP, RDP/VNC workspace, dual-pane files, session restore | Study workflows and information hierarchy. Evaluate dependencies only after license and security review. |
| Terma | Workspace shell, connection context, noVNC integration | Study multi-session layout and state model. Keep remote desktop behind the P2 feasibility gate. |
| electerm | Tabs, quick input, file/terminal relationship, themes | Copy interaction patterns after adapting them to typed Rust service boundaries. Do not add broadcast execution or AI execution to MVP. |
| rulogman | GPUI shell, SSH terminal, SFTP and log dashboard | Primary GPUI reference for layout, tabs, connection dialog and logs. |
| shell-rs | GPUI host manager, WinSCP-style SFTP and forwarding | Reference host library, split file view and port-forwarding affordances. |
| Siftlane | Host-key verification, resumable SFTP transfers | Reference transfer states, retry/cancel behavior and trust prompts. Preserve the stricter project security rules. |
| Cyberduck | Mature file browser and multi-protocol transfer UX | Reference bookmarks, transfer queue, conflict handling and accessibility. |
| FreeRDP / IronRDP | RDP protocol implementation options | Use for a bounded transport spike only. Do not claim embedded RDP until interoperability, clipboard, resize, HiDPI and reconnect tests pass. |
| Remmina | Multi-protocol profiles and SSH tunnel UX | Reference profile organization. Treat Linux-specific UI and plugin assumptions as non-portable. |

## Subsystem references

### Slice A — Workspace shell and host context

- Add a reusable host context shared by terminal, files, transfers and diagnostics.
- Refine the GPUI shell using `rulogman` and `shell-rs` patterns.
- Keep loading, empty, disconnected, trust-warning and error states explicit.
- Acceptance IDs: US-001, US-002, US-024, FR-001, FR-002.

### Slice B — SSH session workspace

- Improve tabs, reconnect state, session lifecycle and connection profiles.
- Add keyboard-first navigation and accessible labels.
- Keep host-key verification in `workspace-core`, before authentication.
- Acceptance IDs: US-003, US-004, US-007, FR-003, FR-004, SEC-001.

### Slice C — SFTP file workspace

- Use a two-pane local/remote layout inspired by R-Shell, Siftlane and Cyberduck.
- Add breadcrumbs, selection state, transfer queue, progress, cancellation, retry and explicit overwrite confirmation.
- Preserve atomic staging and collision safety. Never silently overwrite.
- Acceptance IDs: US-011, US-012, US-013, FR-009, FR-010, FR-011, TC-008–010.

### Slice D — Diagnostics and workflow tools

- Add redacted connection diagnostics and a command palette.
- Add user-confirmed snippets only. Every command remains visible and explicitly approved.
- Use electerm and Remmina only for interaction references. Do not import cloud sync or telemetry assumptions.
- Acceptance IDs: US-015, US-016, US-026–029, FR-013–020.

### Slice E — RDP launcher and feasibility spike

- Keep the current external RDP launcher as the supported P1 behavior.
- Run a separate FreeRDP/IronRDP spike for embedded RDP, covering Windows interoperability, NLA/TLS, keyboard, clipboard, resize, HiDPI, multi-display, reconnect and process cleanup.
- A failed or incomplete spike leaves embedded RDP in P2 and does not change the supported launcher contract.
- Acceptance IDs: US-017, US-021, FR-016, FR-021, TC-017–020.

## Code reuse and license rules

- Copy ideas, layouts and interaction behavior freely as design references, with attribution in `docs/15-research-references.md` where useful.
- Reuse source code only when its license is compatible with this repository and the exact files, notices, dependencies and obligations are recorded before import.
- Prefer stable upstream libraries through Cargo or a narrow adapter. Do not copy application code wholesale into `crates/**`.
- Do not copy secrets handling, telemetry, cloud sync, command broadcast, or remote-shell automation from a reference product.
- Any imported code must retain its license and copyright notices, pass security review, and have focused tests.

## Definition of done for each adopted pattern

1. The pattern is mapped to a user story and functional requirement.
2. Core validation and security boundaries remain in `workspace-core`.
3. Loading, empty, error, cancellation and recovery states are implemented.
4. Focused Rust tests cover the happy path and at least one negative/security case.
5. UI changes include a screenshot or runtime evidence when the relevant UX gate requires it.
6. The final report names the reference product, changed paths, license decision and unverified areas.
