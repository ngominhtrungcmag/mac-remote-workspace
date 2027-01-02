# Remote Workspace

[![CI](https://github.com/ngominhtrungcmag/remote-workspace/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/ngominhtrungcmag/remote-workspace/actions/workflows/ci.yml)
[Download preview](#download-the-preview) · [Releases](https://github.com/ngominhtrungcmag/remote-workspace/releases) · [Documentation](docs/README.md) · [Contributing](CONTRIBUTING.md)

Manage remote hosts, open an SSH terminal, and transfer files with SFTP in one local-first Rust/GPUI workspace. No account or cloud service is required for the core workflows.

**[Download v1.2.0 preview](#download-the-preview)** · [First connection](docs/user-first-connection.md) · [Switching from other clients](docs/user-migration.md)

The latest public Rust preview is v1.2.0: macOS and Linux support SSH/SFTP, Windows is inventory/local preview only (no SSH/SFTP/tunnels), and RDP launches an external client on macOS. The macOS archive is ad-hoc signed, not Developer ID signed or notarized. Native RDP and further AI capabilities on main are experimental, not promised features of the download.

![Remote Workspace host inventory with SSH and RDP profiles, favorites, and environment filters](evidence/host-inventory.png)

*Existing repository screenshot of the Rust/GPUI host inventory with example profiles (development capture; not a verified screenshot of v1.2.0).*

## Preview workflow

- **Organize hosts.** Store SSH and RDP profiles locally in SQLite. Filter by favorite, tag, protocol, or Development, Staging, and Production. Preview `~/.ssh/config` imports, including supported `ProxyJump` and `IdentityFile` entries, and import or export JSON metadata.
- **Work across terminal tabs.** Open multiple local and SSH sessions, search scrollback, and use Quick Connect or reviewed snippets from the command palette (⌘K on macOS, Ctrl+Shift+K on Linux). Session history restores disconnected entries; reconnecting is explicit.
- **Browse and transfer files.** Use the dual-pane SFTP browser to upload or download individual files, create folders, rename, and delete. Cancel an active transfer, see download progress, and review collisions before replacing files.
- **Use network tools.** Set up loopback-only SSH port forwarding, review ProxyJump routes, run connection diagnostics, and open macOS `/dev/cu.*` serial devices.
- **Remote desktops (macOS preview).** Open a saved RDP profile in an external client. Native in-app RDP is experimental on current main; see [source-build details](docs/user-source-preview.md).
- **Keep data local.** Unknown SSH host keys require approval before authentication; changed keys block it. SSH supports an agent, a selected key, or one-shot password delivery. macOS Keychain stores saved secrets; inventory exports exclude credentials and trust decisions. The app offers English and Vietnamese, light and dark themes,. Optional on-device draft assistance is a separate source-build capability; the preview is not an autonomous agent.

## Download the preview

For the [v1.2.0 Rust/GPUI preview](https://github.com/ngominhtrungcmag/remote-workspace/releases/tag/v1.2.0), choose the archive for your platform and extract it. The older [v1.0.1](https://github.com/ngominhtrungcmag/remote-workspace/releases/tag/v1.0.1) is from the earlier macOS implementation.

| Platform | Download | Run after extracting |
|---|---|---|
| macOS 14+, Apple Silicon | [ZIP](https://github.com/ngominhtrungcmag/remote-workspace/releases/download/v1.2.0/Remote-Workspace-1.2.0-macos-arm64.zip) | Open `Remote Workspace.app` |
| macOS 14+, Intel | [ZIP](https://github.com/ngominhtrungcmag/remote-workspace/releases/download/v1.2.0/Remote-Workspace-1.2.0-macos-x86_64.zip) | Open `Remote Workspace.app` |
| Linux x86_64 (Ubuntu 24.04) | [TAR.GZ](https://github.com/ngominhtrungcmag/remote-workspace/releases/download/v1.2.0/Remote-Workspace-1.2.0-linux-x86_64.tar.gz) | Run `./remote-workspace` from the extracted directory |
| Windows x64 | [ZIP](https://github.com/ngominhtrungcmag/remote-workspace/releases/download/v1.2.0/Remote-Workspace-1.2.0-windows-x86_64.zip) | Open `Remote-Workspace.exe` from the extracted directory |

Compare your archive's SHA-256 hash with its entry in [SHA256SUMS.txt](https://github.com/ngominhtrungcmag/remote-workspace/releases/download/v1.2.0/SHA256SUMS.txt). Run `shasum -a 256 <archive>` on macOS, `sha256sum <archive>` on Linux, or `Get-FileHash -Algorithm SHA256 <archive>` in PowerShell, replacing `<archive>` with the downloaded filename.

Linux and Windows builds are portable previews. Leave `rdp-helper` (or `rdp-helper.exe`) next to the app. Linux needs an X11 or Wayland desktop, a Vulkan driver, and the runtime libraries for FreeType, XCB, and XKB (on Ubuntu: `libfreetype6 libxcb1 libxkbcommon0 libxkbcommon-x11-0 libvulkan1`; Mesa drivers are available as `mesa-vulkan-drivers`). Install `openssh-client` to use SSH and SFTP on Linux.

macOS previews are ad-hoc signed, with no Apple Developer ID certificate or Apple notarization. Gatekeeper may block them on first launch. Updates are manual.

## First connection in three steps

1. Open **All hosts** and add a host with its protocol, endpoint and environment. You can also review an SSH config import from **More** or use the command palette for Quick Connect.
2. Select the host and connect. For SSH, verify the fingerprint with a trusted independent source before authenticating; a changed key is a reason to stop.
3. Open the terminal or files for that host; confirm the route/account and any file replacement before transferring.

See the [first-connection guide](docs/user-first-connection.md) for platform limitations, import behavior and safe examples.

## Build from source

To build the macOS bundle, install stable Rust, Python 3.11+, CMake 3.31 (or `uv`) and the macOS Xcode command-line tools. The first build downloads checksum-pinned FreeRDP and OpenSSL source archives and builds static libraries. Then run:

```sh
git clone https://github.com/ngominhtrungcmag/remote-workspace.git
cd remote-workspace
python3 scripts/check-quality.py
./bundle-app.sh
open '.build/NativeApp/Remote Workspace.app'
```

`./bundle-app.sh --install` copies the bundle to `/Applications/Remote Workspace.app` and backs up an existing installation. The Cargo workspace is the build and test entry point; the [architecture guardrails](docs/implementation/ARCHITECTURE-LINT.md) add executable dependency and FFI policy checks before Clippy and tests; a macOS 26 SDK on Apple Silicon enables the optional Foundation Models helper build.

## Performance evidence

The [benchmark guide](docs/implementation/performance-evidence.md) shows how to
measure 1k/10k synthetic SQLite inventories, run the packaged offline replay and
compare native measurements on the same hardware. Neither source timings nor
replay prove interactive startup, real SSH/SFTP/RDP performance or leak-free
long sessions.

## More documentation

- [Current source-build capabilities and limitations](docs/user-source-preview.md) (including native RDP and offline developer diagnostics)
- [Migration and comparison guide](docs/user-migration.md)
- [Product roadmap](docs/12-roadmap-backlog.md) · [Launch evidence checklist](docs/adoption-release-checklist.md)

## CI and releases

GitHub Actions checks Linux (including replay from the extracted archive on X11 and Wayland), Windows x64, and both macOS architectures. macOS CI also runs the disposable loopback SSH/SFTP fixture and verifies app bundles. A version tag on `main` runs the same checks before publishing all four platform archives and `SHA256SUMS.txt` as a public pre-release. See the [release runbook](docs/11-build-release-runbook.md#native-release-artifacts) for details.

Report bugs in [GitHub Issues](https://github.com/ngominhtrungcmag/remote-workspace/issues) and vulnerabilities privately via [SECURITY.md](SECURITY.md). Licensed under the [MIT License](LICENSE).
