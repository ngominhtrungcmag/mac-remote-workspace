# Remote Workspace — implementation tasks

Updated 2026-12-31 · [Plan](REFERENCE-ADOPTION-PLAN.md#delivery-plan) · [Roadmap](../12-roadmap-backlog.md#4-next-implementation-slices) · [Validation](IMPLEMENTATION_PLAYBOOK.md#native-validation-baseline)

Check a task after its acceptance criteria pass. Record the commit, platform, test command and evidence alongside it. Use disposable hosts and redact secrets. M1 verification comes first; the next feature is M2-01.

## M1 — UX Foundation

Integration worktree (macOS arm64, base `3709548`): `./run-ssh-fixture.sh` passed five core tests and the desktop first-trust test. The desktop test probes a disposable host, checks that acceptance is explicit, then probes again before invoking a test callback. `cargo test --locked --workspace` also covers stale SSH setup controls, Vietnamese input ranges, the Quick details allowlist, pin/reorder boundaries and rejection of malformed restored metadata. Setup is still limited to one pending connection. These checks do not cover native interaction.

Implemented in `81ab123`. The macOS workspace run passed 324 tests with six ignored; the separate loopback fixture passed five tests. Native screenshots covered inventory, More, palette, SSH setup and Files. Remaining checks and refinements:

- [ ] **M1-01 · SSH trust and sign-in** (US-006/008, FR-005/006, TC-004–006, SEC-T03). Exercise first trust, changed key, changed jump route, cancellation and explicit reconnect through the UI. Verify opt-in survives restart, changing accounts works, and a restored tab never logs in by itself.
- [ ] **M1-02 · Session handoff** (US-025/026, TC-007/009/015, SEC-T05/T10). Use two live SSH tabs, including the same endpoint with different accounts. Inspect user, mode and route; open Files and Tunnel, verify exact target, cancel a switch during transfer and check the previous connection remains intact.
  - `files::tests` exercises account switching and cancellation with a simulated active transfer count. `network::tests` checks account-specific jump routes on a shared endpoint. The live two-account check remains open.
- [ ] **M1-03 · UI and accessibility** (US-003/024, FR-003/020). Exercise menus, saved-host picker and ⌘K with keyboard, VoiceOver and IME. Check EN/VI, dark/light, minimum width, long names, empty and failure states. Test large inventories and add searchable selection if needed.
- [ ] **M1-04 · Portable previews.** Build and smoke-test Linux and Windows. Check platform-specific unavailable states, especially SSH/SFTP on Windows and RDP handoff outside macOS.
- [ ] **M1-05 · Inventory refinements.** Add pinned hosts, quick details, multi-select, resizable columns and per-workspace view preferences. Distinguish active sessions from history; avoid background probing.
- [ ] **M1-06 · Concurrent setup.** Allow independent pending SSH connections. Verify cancelling or approving one prompt cannot affect another host.

## M2 — Professional Terminal

US-009/010/024 · FR-007/008 · TC-007/011 · SEC-T09

- [ ] **M2-01** Split horizontally and vertically; resize and maximize panes. Validate PTY size and ensure keyboard input and paste go only to the focused session.
  - Working tree based on `9f86bf8` (macOS arm64, 2027-01-01): `CARGO_PROFILE_TEST_DEBUG=0 cargo test --locked --workspace` passed 455 tests, eight ignored. `./run-ssh-fixture.sh` passed five core checks and the desktop first-trust check before and after integration. For native acceptance, hold Backspace while switching panes, finish an SSH connection under each overlay, and replace a pending multiline paste. Check that the new pane receives no repeats, overlays keep focus, and obsolete paste controls cannot approve the replacement.
  - macOS, based on `3709548`: `cargo test --locked -p workspace-core --test terminal_panes` passed with two local PTYs. `stty size` verified separate dimensions after resizing, maximizing, stacking and closing one shell. This test drives the PTYs directly.
  - Native acceptance still open: split two disposable sessions with distinct prompts. Drag the divider in each orientation and compare `stty size` with the visible rows and columns. Switch focus during IME composition and multiline paste review; verify no input reaches the other shell. Maximize, restore, visit a third tab, then close either pane. Check that the surviving session remains interactive. Capture both orientations with no private data.
- [ ] **M2-02** Duplicate, rename, pin, reorder and detach tabs into windows. Closing or reconnecting one session must preserve its neighbors.
  - Implemented session-local Rename and Duplicate (⌘D / Ctrl+Shift+D). A local duplicate starts a fresh shell. An SSH duplicate requires explicit review and leaves saved quick sign-in unchanged. Verify account, route, production badge, and the original pane after cancelling or completing setup. Detaching into a window and native acceptance remain open.
- [ ] **M2-03** Persist layout metadata and terminal preferences; restore disconnected panes without commands, transcripts or credentials. Add keyboard navigation and shortcut conflict checks.
  - Settings lists terminal tab and pane shortcuts in English and Vietnamese. Double-clicking the divider balances the current pair. The PTY test checks independent sizes after balancing and restoring either pane; native divider interaction still needs verification.
  - Pane navigation (FR-015, TC-013): with terminal focus, use ⌘J for the other pane and ⌘Enter for maximize/restore (Ctrl+Shift on Linux/Windows). Verify the same pair retains its divider ratio across orientation changes. Persistence and native keyboard/VoiceOver checks remain open.
- [ ] **M2-04** Measure ten simultaneous sessions under load. Verify production indicators, multiline paste review and search across open terminals. Evaluate broadcast input separately; keep it disabled pending a safety decision.
  - 2027-01-01, macOS arm64, working tree based on `9f86bf8`: `CARGO_PROFILE_TEST_DEBUG=0 cargo test --locked --workspace` passed 470 tests, nine ignored. `./run-ssh-fixture.sh` passed six checks. `CARGO_PROFILE_TEST_DEBUG=0 cargo test --locked -p workspace-core --test terminal_load -- --ignored --test-threads=1 --nocapture` passed both tests. Ten disposable local PTYs delivered 51,200 lines in 10.08 s (batch p95 57.84 ms including polling). A separate test verified 10,944 fields, per-PTY kernel sizes and nine survivors after closing one. The fixture shell ignores SIGWINCH during replies; this does not test application signal handling or GPUI routing.
  - Local PTY test on macOS arm64 (M5 Pro, 24 GiB, base `3709548`): `CARGO_PROFILE_TEST_DEBUG=0 CARGO_BUILD_JOBS=3 cargo test --locked -p workspace-core --test terminal_load -- --ignored --nocapture`. Ten shells delivered all 51,200 numbered lines in 11.24 s of load (1.75 MB/min per shell). Batch completion p95 was 713 ms including polling. All ten shell processes exited. SSH latency, UI responsiveness and extended soak testing remain open.

## M3 — Professional SFTP

US-011–013 · FR-009–011 · TC-008–010 · SEC-T04/T05

- [ ] **M3-01** Select files in both panes, navigate clickable breadcrumbs, multi-select and drag/drop. Default to the visible destination directory and show full paths before destructive actions.
- [ ] **M3-02** Upload/download directory trees, including empty folders. Bound concurrency and queue size, skip symlink traversal by default, and test Unicode paths, denied access and collisions.
- [ ] **M3-03** Show aggregate progress and measured throughput/ETA. Interrupt a large transfer, verify source and partial content before resume, and preserve existing destinations on cancel or failure.
- [ ] **M3-04** Add bookmarks, permission editing and external editor workflows. Detect remote changes and require explicit confirmation before uploading edits.

## M4 — Windows App integration

US-017 · FR-016 · TC-014 · SEC-T06

- [ ] **M4-01** Refine PC grid/list, groups, favorites, duplicate, Add/Edit PC and recent launches. Label the last handoff accurately without inferring live connectivity.
- [ ] **M4-02** Validate username/domain, RD Gateway, resolution, Retina, full screen and multiple monitors against Windows App for macOS. Document unsupported combinations.
- [ ] **M4-03** Verify opt-in clipboard, folder, audio and microphone redirection. Test safe RDP import/export, missing-client fallback and cleanup; exclude credentials from URLs, arguments, files and logs.

## M5 — DevOps Workspace

US-002/020/026–029 · FR-017–020/022 · TC-015/021 · SEC-T03/T10

- [ ] **M5-01** Save project groups, layout, favorites, shortcuts and environment preferences. Restore metadata only; require explicit connection and tunnel start.
- [ ] **M5-02** Add tunnel profiles, restart, port conflict feedback, uptime and copy endpoint. Wire SOCKS5 to loopback only; test ProxyJump trust and listener cleanup after stop/quit.
- [ ] **M5-03** Preview safe local `Include` and wildcard defaults with OpenSSH precedence. Bound recursion, report unsupported `Match` rules and block executable directives.
- [ ] **M5-04** Add snippet folders, favorites, parameter previews and target confirmation. Separate insert from execute; verify production warnings and redacted per-hop diagnostics.

## M6 — Embedded RDP

US-021/030 · FR-021 · SEC-T06

- [ ] **M6-01 · Decision gate.** Prototype FreeRDP on disposable Windows hosts. Review licensing, NLA/TLS, certificate mismatch rejection, crash isolation, memory, latency and cleanup. Record go/no-go and retain external fallback.
- [ ] **M6-02 · Only after go.** Implement live desktop tabs, full screen, dynamic resize, HiDPI, multi-monitor, keyboard mapping, clipboard policy, audio and reconnect. Publish an interoperability matrix before enabling by default.
