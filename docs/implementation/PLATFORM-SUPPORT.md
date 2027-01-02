# Platform support and release tiers

Addresses [#38](https://github.com/ngominhtrungcmag/remote-workspace/issues/38), FR-003–011, FR-015–018, FR-021–022, FR-025, NFR-003/004/008/011 and TC-003–009/013/015/016/018/020/021. The macOS-first architecture and privacy boundary remain unchanged. Browser/Docker access, Windows remote transports and non-macOS persistent secret stores are out of scope for this slice.

## Download versus source build

The linked release is the [v1.2.0 public preview](https://github.com/ngominhtrungcmag/remote-workspace/releases/tag/v1.2.0), not a stable release. For an exact version, the tagged source, its CI results and release notes are authoritative. Current-main source behaviors are not promises about older downloads.

| Platform / architecture | Portable package and target tier | Public preview workflow scope | Current-source scope |
| --- | --- | --- | --- |
| macOS 14+, Apple Silicon | arm64 ZIP, primary preview | inventory, local and SSH terminals, SFTP, loopback tunnels, ProxyJump, diagnostics, serial, Keychain, external RDP | above except RDP uses an experimental native helper; further native validation pending |
| macOS 14+, Intel | x86_64 ZIP, primary preview | same intended scope as Apple Silicon | same compiled scope; native validation on Intel must be recorded independently |
| Linux x86_64 (Ubuntu 24.04 baseline) | TAR.GZ, experimental | inventory, local and SSH terminals, SFTP, loopback tunnels, ProxyJump, diagnostics; external RDP client via manual endpoint copy | same; requires system OpenSSH tools; no system vault, live RDP or serial adapter |
| Windows x64 | ZIP, experimental | inventory, local terminal, offline decoder helper; external RDP client via manual endpoint copy | same; no integrated SSH, SFTP, tunnels, routes, SSH trust/agent inspector, network diagnostics, live RDP, serial or system vault |
| Other architectures/OSes | no release archive promised | unsupported | building from source does not confer release support |

These scope entries describe included or absent workflows, not results of a new hardware acceptance run. The specific [release runbook](../11-build-release-runbook.md#native-release-artifacts) documents the package names, archive integrity and CI gates. An extracted package must actually pass its protocol and security tests before any stable label is used. The same decoder fixture on two OSes is not two verified live RDP implementations.

## Current-main UI contract

Open **Settings → Platform** to see the compiled target OS, architecture, support tier and included/unavailable workflows with EN/VI prerequisites. The application consumes the same pure `workspace_core::platform_support::{Platform, Workflow, Tier}` matrix. A backend is **in this build**, not necessarily installed, usable, negotiated, connected or stable: OpenSSH, PTY, display server, GPU, helper, device permissions and Keychain can still fail. The older offline backend maps in `macos.rs`, `linux.rs`, and `windows.rs` intentionally track different verification evidence and remain unchanged.

The support matrix is source- and package-neutral; it neither probes remote hosts nor reads credential contents nor silently falls back to another route or program. Unavailable views do not offer active Save/Refresh/Connect controls for missing backends. Windows Files and Network screens explain the limits instead of showing unexplained placeholders; SSH actions provide explicit manual-client guidance. Linux Serial does not enumerate devices or offer nonfunctional controls. Remote desktops retains explicit **Copy endpoint** on non-macOS and explains that an external client owns certificate verification. Settings Security excludes unsupported secret entry, trust and SSH agent controls. A copied endpoint is not a successful remote connection. External clients manage their own host trust and credentials independently.

### Native/package evidence

| Gate | Existing CI scope | Still needed for stable claim |
| --- | --- | --- |
| macOS arm64 | workspace lint/test, disposable loopback SSH/SFTP fixture, bundle checks | signed/notarized final archive, actual clean Finder launch, live workflow and performance/AX acceptance |
| macOS x86_64 | workspace lint/test, bundle checks | disposable protocol evidence on Intel, signed/notarized final archive, native acceptance |
| Linux x86_64 | workspace lint/test, archive build/extraction, offline replay on X11 and Wayland | extracted package's local PTY, SSH trust/auth, file transfer, ProxyJump/tunnel and cleanup; missing-vault behavior; actual GUI both display backends |
| Windows x86_64 | workspace lint/test, archive extraction and helper replay byte count | extracted desktop launch, local ConPTY input/resize/close, process cleanup and negative unsupported-state verification; no live SSH/SFTP/tunnel or vault support to certify until implemented |

This PR runs Linux source tests, not the above packaged native workflow checks. The existing `run-ssh-fixture.sh` uses macOS-specific Keychain commands and SFTP subsystem paths; a separate portable fixture is needed before asserting Linux extracted-package SSH/SFTP evidence. It introduces no CI/release policy changes. Keep [daily-driver acceptance](../daily-driver-acceptance.md) and [signing verification](MACOS-SIGNING-VERIFICATION.md) intact.

## Safe fixture and feasibility gates

Use a disposable OS account, synthetic inventory and isolated loopback test peers only. Record exact commit/asset hash, OS build/architecture, display backend, elapsed time, result and sanitized screenshot/log evidence. Never include credentials, key bytes, transcripts or production endpoints.

- **Local shell/PTYs (TC-007/016):** Linux `/bin/sh` and Windows `cmd.exe` through portable-pty's platform adapter; input/IME, resize, close with pending output, repeated reopen and child cleanup. Windows ConPTY currently handles local shell only. Before adding remote SSH, prove cancellation and descendants terminate, inspect pipes/handles after failure, and use a typed, fixed trusted OpenSSH path/argv boundary (no PATH or shell interpolation). An OS tool being installed is not evidence that integration exists.
- **SSH + routes (TC-004–007/015/021):** On Linux, run unknown key reject/accept, changed key hard-block, wrong one-time password, selected key and agent login; a separately trusted hop, duplicate endpoint account, local-only listener identity and clean disconnect. On Windows confirm these controls are unavailable. Future Windows SSH needs strict per-endpoint pin preflight, isolated known-host data, independent jump verification, cancellable PTY I/O and redacted errors before SFTP/tunnels. Do not adapt by weakening trust or leaking secrets into command parameters.
- **SFTP (TC-008–010/016):** Linux extracted app lists Unicode fixture paths, uploads/downloads checksummed scratch files, handles permissions/collision/cancel and leaves no helper or partial destination on failure. Verify Windows UI offers manual fallback and launches nothing. A future backend must maintain typed path validation, bounded buffers, cancellation and independent route confirmation.
- **Vault (TC-003/018/023):** Source test asserts valid calls to unsupported vault fail closed. On Linux/Windows confirm no secret form exists and no secret is written, including failed save. Linux Secret Service and Windows native credential APIs are candidate adapters only; implement separately behind existing `CredentialStore`, with explicit consent, lock/denial/not-found handling, reference-only metadata, scoped deletion and end-to-end checks before enabling. Never substitute a plaintext file/database, argv or environment variable. Verify macOS Keychain behavior independently.
- **Native/UI (TC-013/020):** Open Settings → Platform, Security, Files, Network/Serial, Remote desktops in both languages at 720/960/1280px logical width and both appearances. The status text and manual action must remain readable without relying on color. Check keyboard access and absence of tab stops for unavailable operations. Screenshots and OS-specific assistive technology remain native gates, not inferred from GPUI source tests.

## Install, remove, update

- **macOS:** extract the matching ZIP, then open/copy the app from a trusted downloaded archive. Gatekeeper may block the ad-hoc preview; do not disable Gatekeeper or remove quarantine as a release workaround. Move the app to Trash to uninstall. Developer ID/notarization gates apply for stable.
- **Linux:** verify SHA256, extract to a user-owned folder, keep `rdp-helper` beside `remote-workspace`, then run that executable in X11/Wayland. Needs Vulkan/runtime libraries documented in the README and `openssh-client` for remote workflows. Remove the extracted directory when the app is stopped. This is not an AppImage/deb package or automatic updater.
- **Windows:** verify SHA256, extract to a user-owned folder, keep `rdp-helper.exe` with `Remote-Workspace.exe`. Open the latter. No installer, background service, automatic updater or stable Windows signing claim. Quit and remove the extracted directory to uninstall.

Uninstalling only the binary does not remove local app data, pins or Keychain items. For a full reset, first export/review important metadata and back up the application-owned folders before removing them. Typical dirs are `$XDG_DATA_HOME/Mac Remote Workspace Rust` and `$XDG_CONFIG_HOME/Remote Workspace Rust` on Linux (defaults `~/.local/share`, `~/.config`); `%LOCALAPPDATA%\Mac Remote Workspace Rust` and `%APPDATA%\Remote Workspace Rust` on Windows; `~/Library/Application Support/Mac Remote Workspace Rust` and `~/Library/Application Support/Remote Workspace Rust` on macOS. Paths follow platform directory APIs. Do not remove shared SSH keys or external-client data. On Mac manage app credential references in Settings → Security, and review app-specific RDP/Keychain items separately with system Keychain controls before deleting them. Updates are manual; retain backup metadata before switching versions.
