# RDP session capabilities

A concrete #37 preview for the existing macOS FreeRDP session. The toolbar's **Capabilities** control is available in verified sign-in, live and stopped states, regardless of the normal toolbar's former width threshold. In fullscreen, use the existing Shift-Esc toolbar reveal and Tab/Shift-Tab; opening the center temporarily keeps the toolbar inline. Close or Escape while focused on local panel controls returns to the session's normal focus. No control is added to certificate-verification or authentication transitions.

## Read the status correctly

| Feature | Requested / local consent | Evidence actually available |
|---|---|---|
| Clipboard | Per-connection opt-in. Manual text/image commands; auto text is separate and pauses without interactive focus. | Typed remote change notification when received. It does not prove all clipboard formats work. |
| Audio / H.264 / adaptive quality | PC preferences may survive disconnect. | No helper channel-activation/codec report; never shown as negotiated from the request bit alone. |
| Microphone | Separate per-session consent; disconnect or switch tabs ends the microphone session. | Capture activity is not reported. |
| Printer | Per-connection opt-in, PDF only, 8 MiB maximum, explicit local job review. | Print event received (not proof of successful print). |
| Read-only snapshots | Approved folder or dropped files, per helper. | Request only; mount/read success is not reported. |
| Dynamic resolution and multiple displays | Optional controls only after the helper advertises them; dual request and actual second Mac view are distinct. | Existing ResizeSupported and DualSupported events; second local view is view-only. |
| Auto reconnect | Local policy, eligible direct sessions only, up to three retries with credentials in memory. | Armed or actually scheduled retry, not a remote capability. |

The panel uses the **actual launched helper flags**, typed observations and current local state. Unapplied edits in Session options are not active. Channel changes before sign-in use the existing explicit reconnect/password-clearing flow. The current endpoint, route, and submitted account label are displayed without reading password, clipboard content or device data. For a stopped session the route is a configured preference, not a live path.

Approved dropped-file names (1–16 distinct files, 64 MiB total) are retained in memory from the existing approved Selection, not obtained by rereading files. A selected folder's exact path is shown; its contents are not enumerated by the inspector. Existing folder policy limits are 64 MiB, 1,024 inspected entries and depth 12; hidden entries are excluded. Snapshot copies are read-only, not direct send/receive operations. Windows can retain anything copied remotely. Disconnect clears one-time clipboard/mic/printer/share flags, requests helper cleanup, and drops local name/account/evidence metadata. Saved audio/display preferences may remain. No remote copy is erased and no live cleanup performance is inferred from this panel.

## Verification scope

Automated: production capability-state model tests on Linux, strict desktop Clippy and logical widths/heights, plus the actual inspector source typechecked against GPUI with inert field shims. macOS-only synthetic FileShare and Options::reset regressions are included for CI. No live FreeRDP, clipboard, microphone, printing, share mount, fullscreen, macOS screenshot or VoiceOver result is claimed on Linux.

On an authorized disposable macOS + Windows fixture (never production):

1. Sign in with synthetic credentials after normal certificate verification. Open Capabilities using keyboard in normal and fullscreen at 720 (if platform permits), 960 and 1280+ logical widths, English/Vietnamese and light/dark. Verify exact PC/account/route, scrollable details and visible Close. Repeat after disconnect; one-time channels cleared, configured preferences correctly labeled.
2. Use existing explicit Session options to opt into one channel at a time. Review its before-sign-in request versus actual helper report; an absent report must never be shown as negotiated or active. Exercise existing View only and second-screen behavior on supported fixtures.
3. Approve only synthetic dropped files/folder; verify names/path and limits, read-only mount, and cleanup on disconnect. Verify no transfer is implied by successful preparation. Reconnect must still perform normal trust checks.
4. Native device negotiation, privacy permission and cleanup evidence (including signed-bundle/OS variations) remains a release gate under #3/#37; direct transfer remains separate follow-up work.
