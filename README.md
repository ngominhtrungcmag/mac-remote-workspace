# Mac Remote Workspace

A native, local-first macOS workspace for SSH, SFTP, local tunnels, and remote-desktop launching, built in Rust with GPUI.

## Features

- **Host & remote-desktop inventory:** Local SQLite inventory with `Development`, `Staging`, and `Production` environments, favorites, tags, search and filtering, optional ProxyJump route and private-key path per SSH host, `~/.ssh/config` preview/import including supported ProxyJump and IdentityFile entries (never opens private keys), and JSON metadata import/export (excluding secrets and host-trust decisions)
- **SSH & local terminal:** Native Rust/GPUI PTY terminal with multiple local and SSH tabs, strict SSH host-key verification of every ProxyJump hop and the destination before authentication, SSH agent, selected key file, or one-shot password delivery, `Cmd+K` command palette with Quick Connect and user-confirmed command snippets, and metadata-only restored session history (sessions return disconnected and require explicit reconnection)
- **SFTP file manager:** Dual-pane local and SFTP browser using OpenSSH `sftp` batch mode with verified host keys, the host's ProxyJump route, and SSH agent or key file; single-file upload and download, create folder, rename, delete, transfer cancellation, observed download progress, host-scoped switching with active-transfer warning, and explicit confirmation before overwriting on collision
- **Network tools & external RDP:** External RDP launcher (`Windows App` handoff on macOS, endpoint copy on other platforms), local loopback-only SSH tunnels (`127.0.0.1`), DNS/TCP/TLS connectivity diagnostics, and macOS `/dev/cu.*` serial console sessions
- **Security & appearance:** macOS Keychain-backed credential reference management, trusted `known_hosts` and SSH agent public-key inspection, Dark/Light/System themes, accent colors, accessibility controls, and English / Vietnamese interfaces

Requires macOS 14 or later on Apple Silicon or Intel.

## Not yet implemented

- **Live split terminal panes:** Sessions open in tabs; one tab is visible at a time.
- **Remote/external SFTP file editing:** Opening a remote SFTP file in an external editor and syncing edits back is not implemented.
- **Live embedded RDP sessions:** Remote desktops launch in an external RDP client. The bundled `rdp-helper` currently provides an offline deterministic frame-replay smoke test (`Offline replay`), not live embedded RDP rendering.

## Install and update

Download the app from [GitHub Releases](https://github.com/ngominhtrungcmag/mac-remote-workspace/releases). Automatic updates are disabled; to update, download and install the new release manually. See the [release runbook](docs/11-build-release-runbook.md#sparkle-update-release-gate-sec-t08) for the future signed-updater release gate.

Release builds are ad-hoc signed, not notarized. If Gatekeeper blocks the app, open it via right-click then Open, or allow it in System Settings, Privacy & Security.

## Build from source

Install stable Rust and the macOS command line tools, then run:

```sh
cargo fmt --all -- --check
cargo test --locked --workspace
./bundle-app.sh
```

`./build-native.sh` is a compatibility entrypoint for the Rust release build. `./bundle-app.sh` builds the Cargo workspace and creates the Rust/GPUI app bundle.

The app is produced in `.build/NativeApp/Mac Remote Workspace.app`. `./bundle-app.sh --install` installs it in `/Applications`, backing up an existing app. The bundle contains `workspace-desktop` and `rdp-helper`, both built from Cargo.

The Rust workspace is the only supported build and test target. Xcode and SwiftPM are not part of the product build.

## Security

Host keys must be explicitly trusted before authentication; unknown keys require explicit approval and mismatches block authentication. Saved credential secrets are stored in macOS Keychain (with only labels and references in local metadata), and SSH password authentication delivers the secret through a one-shot FIFO without writing secrets to disk. macOS may ask you to allow Keychain access. See [SECURITY.md](SECURITY.md) for reporting vulnerabilities.

Local SSH tunnels bind only to loopback (`127.0.0.1`). SFTP transfers use staging files, default to rejecting collisions (`ConflictPolicy::Reject`), and require explicit confirmation (with an extra warning on `Production` hosts) before replacing an existing file. Metadata exports exclude secrets and host-trust decisions.

Run `./run-ssh-fixture.sh` for disposable local SSH/SFTP integration tests.

## Screenshots

![Workspace with groups](evidence/native-workspace-groups-disposable.png)

![Empty host inventory](evidence/host-inventory-empty.png)

## Limitations

- SFTP connects via OpenSSH batch mode using the active SSH agent and pre-verified host keys; SFTP listings are parsed from `ls -lna` output, and a server crafting filenames with newlines can display misleading rows.
- ProxyJump hops authenticate only through the SSH agent. For SFTP and tunnels, a passphrase-protected key must also be loaded in the agent.
- `~/.ssh/config` import does not apply `Include`, `Match`, or `Host *` rules and blocks hosts that use `ProxyCommand`.
- SFTP rejects remote names containing `*`, `?`, `[`, `]`, or `\`.
- SFTP transfers operate on single files (no folder upload or Finder drag-and-drop). Downloads report observed staging bytes and time out after 5 minutes without progress; OpenSSH batch does not expose upload byte progress, so uploads report active status and file size without a percentage and have no idle timeout (cancel manually).
- Credentials for the SSH password prompt are delivered through a one-shot FIFO that waits up to 30 seconds for `ssh` to read.
- Restored session history stores metadata only; live sessions and terminal transcripts are never persisted or restored.
- Updates are installed manually from GitHub Releases.

## Reporting issues

Use GitHub Issues. Report vulnerabilities privately as described in [SECURITY.md](SECURITY.md).

## Contributing and license

See [CONTRIBUTING.md](CONTRIBUTING.md) for development and [LICENSE](LICENSE) for the MIT license.
