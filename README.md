# Remote Workspace

[![CI](https://github.com/ngominhtrungcmag/remote-workspace/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/ngominhtrungcmag/remote-workspace/actions/workflows/ci.yml)
[Download preview](#download-the-preview) · [Releases](https://github.com/ngominhtrungcmag/remote-workspace/releases) · [Documentation](docs/README.md) · [Contributing](CONTRIBUTING.md)

A native, local-first workspace for SSH, SFTP, and remote desktop handoff, built with Rust and GPUI. macOS is the primary platform, with portable previews for Linux and Windows x64.

![Remote Workspace host inventory with SSH and RDP profiles, favorites, and environment filters](evidence/host-inventory.png)

*Current Rust/GPUI build on macOS, using example host profiles.*

## What you can do

- **Organize hosts.** Store SSH and RDP profiles locally in SQLite. Filter by favorite, tag, protocol, or Development, Staging, and Production. Preview `~/.ssh/config` imports, including supported `ProxyJump` and `IdentityFile` entries, and import or export JSON metadata.
- **Work across terminal tabs.** Open multiple local and SSH sessions, search scrollback, and use Quick Connect or reviewed snippets from the `⌘K` command palette. Session history restores disconnected entries; reconnecting is explicit.
- **Browse and transfer files.** Use the dual-pane SFTP browser to upload or download individual files, create folders, rename, and delete. Cancel an active transfer, see download progress, and review collisions before replacing files.
- **Use network tools.** Set up loopback-only SSH port forwarding, review ProxyJump routes, run connection diagnostics, and open macOS `/dev/cu.*` serial devices. Hand off a validated RDP endpoint to Microsoft Windows App on macOS.
- **Keep data local.** Unknown SSH host keys require approval before authentication; changed keys block it. SSH supports an agent, a selected key, or one-shot password delivery. macOS Keychain stores saved secrets; inventory exports exclude credentials and trust decisions. The app offers English and Vietnamese, light and dark themes, and optional on-device assistance when the signed helper and Apple Intelligence are available.

## Download the preview

The current Rust/GPUI preview is [v1.0.4](https://github.com/ngominhtrungcmag/remote-workspace/releases/tag/v1.0.4). Choose the archive for your platform and extract it. The older [v1.0.1](https://github.com/ngominhtrungcmag/remote-workspace/releases/tag/v1.0.1) is from the earlier macOS implementation.

| Platform | Download | Run after extracting |
|---|---|---|
| macOS 14+, Apple Silicon | [ZIP](https://github.com/ngominhtrungcmag/remote-workspace/releases/download/v1.0.4/Remote-Workspace-1.0.4-macos-arm64.zip) | Open `Remote Workspace.app` |
| macOS 14+, Intel | [ZIP](https://github.com/ngominhtrungcmag/remote-workspace/releases/download/v1.0.4/Remote-Workspace-1.0.4-macos-x86_64.zip) | Open `Remote Workspace.app` |
| Linux x86_64, tested on Ubuntu 24.04 | [TAR.GZ](https://github.com/ngominhtrungcmag/remote-workspace/releases/download/v1.0.4/Remote-Workspace-1.0.4-linux-x86_64.tar.gz) | Run `./remote-workspace` from the extracted directory |
| Windows x64 | [ZIP](https://github.com/ngominhtrungcmag/remote-workspace/releases/download/v1.0.4/Remote-Workspace-1.0.4-windows-x86_64.zip) | Open `Remote-Workspace.exe` from the extracted directory |

Compare your archive's SHA-256 hash with its entry in [SHA256SUMS.txt](https://github.com/ngominhtrungcmag/remote-workspace/releases/download/v1.0.4/SHA256SUMS.txt). Run `shasum -a 256 <archive>` on macOS, `sha256sum <archive>` on Linux, or `Get-FileHash -Algorithm SHA256 <archive>` in PowerShell, replacing `<archive>` with the downloaded filename.

Linux and Windows builds are portable previews. Leave `rdp-helper` (or `rdp-helper.exe`) next to the app. Linux needs an X11 or Wayland desktop, a Vulkan driver, and the runtime libraries for FreeType, XCB, and XKB (on Ubuntu: `libfreetype6 libxcb1 libxkbcommon0 libxkbcommon-x11-0 libvulkan1`; Mesa drivers are available as `mesa-vulkan-drivers`). Install `openssh-client` to use SSH and SFTP on Linux.

macOS previews are ad-hoc signed, with no Apple Developer ID certificate or Apple notarization. Gatekeeper may block them on first launch. Updates are manual.

## Build from source

To build the macOS bundle, install stable Rust and the macOS Xcode command-line tools, then run:

```sh
git clone https://github.com/ngominhtrungcmag/remote-workspace.git
cd remote-workspace
cargo test --locked --workspace
./bundle-app.sh
open '.build/NativeApp/Remote Workspace.app'
```

`./bundle-app.sh --install` copies the bundle to `/Applications/Remote Workspace.app` and backs up an existing installation. The Cargo workspace is the build and test entry point; a macOS 26 SDK on Apple Silicon enables the optional Foundation Models helper build.

## Offline replay

![Offline replay showing the first of four locally decoded RDP test frames](evidence/offline-replay.png)

*The bundled helper decodes a local test pattern. Live remote desktops open in an external RDP client.*

## Current limits

- In this source build, use **More → Quick details** to inspect a saved host offline. In the terminal strip, **Pin** keeps the selected tab at the front with other pinned tabs. The arrows reorder tabs within each group. Pins reset on quit.
- With two or more terminal tabs open, choose **Side by side** or **Stack** to pair the current tab with the next one (the last pairs with the first). Drag the divider to resize, click a pane before typing or pasting, or choose **Maximize** and **Restore**. **Unsplit** keeps both tabs open. Only one pair is retained per run. History contains metadata only; terminal output and credentials are not persisted there.
- SFTP uses system OpenSSH in batch mode. It supports single-file transfers, with no folder upload, Finder drag-and-drop, or external editor sync. Uploads show activity and file size rather than a percentage. Filenames containing OpenSSH batch metacharacters (`*`, `?`, `[`, `]`, `\`) cannot be operated on; server filenames with newlines may produce misleading listings.
- ProxyJump hops authenticate through the SSH agent. Load passphrase-protected keys into the agent for SFTP or tunnels. SSH config import does not apply `Include`, `Match`, or `Host *` rules and blocks hosts using `ProxyCommand`.
- Linux and Windows do not have the macOS Keychain integration. External RDP handoff and serial connections are macOS-only. Windows x64 has no SSH, SFTP, or tunnel backend yet.

## CI and releases

GitHub Actions checks Linux (including replay from the extracted archive on X11 and Wayland), Windows x64, and both macOS architectures. macOS CI also runs the disposable loopback SSH/SFTP fixture and verifies app bundles. A version tag on `main` runs the same checks before publishing all four platform archives and `SHA256SUMS.txt` as a public pre-release. See the [release runbook](docs/11-build-release-runbook.md#native-release-artifacts) for details.

Report bugs in [GitHub Issues](https://github.com/ngominhtrungcmag/remote-workspace/issues) and vulnerabilities privately via [SECURITY.md](SECURITY.md). Licensed under the [MIT License](LICENSE).
