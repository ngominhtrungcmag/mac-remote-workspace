# Remote Workspace

[![CI](https://github.com/ngominhtrungcmag/remote-workspace/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/ngominhtrungcmag/remote-workspace/actions/workflows/ci.yml)
[Releases](https://github.com/ngominhtrungcmag/remote-workspace/releases) · [Documentation](docs/README.md) · [Contributing](CONTRIBUTING.md)

A native, local-first workspace for SSH, SFTP, and remote desktop handoff. The current app is built with Rust and GPUI for macOS and appears in Finder as **Mac Remote Workspace**.

![Remote Workspace host inventory with SSH and RDP profiles, favorites, and environment filters](evidence/host-inventory.png)

*Current Rust/GPUI build on macOS, using example host profiles.*

## What you can do

- **Organize hosts.** Store SSH and RDP profiles locally in SQLite. Filter by favorite, tag, protocol, or Development, Staging, and Production. Preview `~/.ssh/config` imports, including supported `ProxyJump` and `IdentityFile` entries, and import or export JSON metadata.
- **Work across terminal tabs.** Open multiple local and SSH sessions, search scrollback, and use Quick Connect or reviewed snippets from the `⌘K` command palette. Session history restores disconnected entries; reconnecting is explicit.
- **Browse and transfer files.** Use the dual-pane SFTP browser to upload or download individual files, create folders, rename, and delete. Cancel an active transfer, see download progress, and review collisions before replacing files.
- **Use network tools.** Set up loopback-only SSH port forwarding, review ProxyJump routes, run connection diagnostics, and open macOS `/dev/cu.*` serial devices. Hand off a validated RDP endpoint to Microsoft Windows App on macOS.
- **Keep data local.** Unknown SSH host keys require approval before authentication; changed keys block it. SSH supports an agent, a selected key, or one-shot password delivery. macOS Keychain stores saved secrets; inventory exports exclude credentials and trust decisions. The app offers English and Vietnamese, light and dark themes, and optional on-device assistance when the signed helper and Apple Intelligence are available.

## Get the current build

The Rust app targets macOS 14 or later on Apple Silicon and Intel. The [latest public release](https://github.com/ngominhtrungcmag/remote-workspace/releases/tag/v1.0.1) (`v1.0.1`) is from the earlier macOS implementation. For the app shown here, download `macos-arm64` or `macos-x86_64` from a successful [CI run on `main`](https://github.com/ngominhtrungcmag/remote-workspace/actions/workflows/ci.yml?query=branch%3Amain) while the artifact is available, or build from source. CI artifacts are ad-hoc signed and have not been notarized. Updates are manual.

Install stable Rust and the macOS Xcode command-line tools, then run:

```sh
git clone https://github.com/ngominhtrungcmag/remote-workspace.git
cd remote-workspace
cargo test --locked --workspace
./bundle-app.sh
open '.build/NativeApp/Mac Remote Workspace.app'
```

`./bundle-app.sh --install` copies the bundle to `/Applications` and backs up an existing installation. The Cargo workspace is the build and test entry point; a macOS 26 SDK on Apple Silicon enables the optional Foundation Models helper build.

## Offline replay

![Offline replay showing the first of four locally decoded RDP test frames](evidence/offline-replay.png)

*The bundled helper decodes a local test pattern. Live remote desktops open in an external RDP client.*

## Current limits

- Terminal sessions open in tabs, with one visible at a time. History contains metadata only; terminal output and credentials are not persisted there.
- SFTP uses system OpenSSH in batch mode. It supports single-file transfers, with no folder upload, Finder drag-and-drop, or external editor sync. Uploads show activity and file size rather than a percentage. Filenames containing OpenSSH batch metacharacters (`*`, `?`, `[`, `]`, `\`) cannot be operated on; server filenames with newlines may produce misleading listings.
- ProxyJump hops authenticate through the SSH agent. Load passphrase-protected keys into the agent for SFTP or tunnels. SSH config import does not apply `Include`, `Match`, or `Host *` rules and blocks hosts using `ProxyCommand`.
- Linux and Windows are CI build and test targets. The release workflow packages macOS only; Windows currently has no SSH, SFTP, or tunnel backend.

## CI and releases

GitHub Actions checks Linux (including X11 and Wayland replay), Windows x64, and both macOS architectures. macOS CI also runs the disposable loopback SSH/SFTP fixture and verifies app bundles. A version tag on `main` runs the same checks before uploading both macOS archives and SHA-256 checksums to a draft release. See the [release runbook](docs/11-build-release-runbook.md#native-release-artifacts) for signing, notarization, and publication gates.

Report bugs in [GitHub Issues](https://github.com/ngominhtrungcmag/remote-workspace/issues) and vulnerabilities privately via [SECURITY.md](SECURITY.md). Licensed under the [MIT License](LICENSE).
