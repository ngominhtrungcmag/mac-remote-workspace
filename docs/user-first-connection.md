# First connection

[Download v1.2.0 preview](https://github.com/ngominhtrungcmag/remote-workspace/releases/tag/v1.2.0) · [Install and verify](../README.md#download-the-preview) · [Migration](user-migration.md) · [Report a problem](https://github.com/ngominhtrungcmag/remote-workspace/issues/new/choose)

## Choose your platform

| Public v1.2.0 preview | Host inventory | SSH / SFTP / loopback tunnels | Remote desktop |
| --- | --- | --- | --- |
| macOS 14+ (Apple Silicon or Intel) | Yes | Yes | External RDP client handoff |
| Linux x86_64 (Ubuntu 24.04 runtime baseline) | Yes | Yes, system OpenSSH required | No live RDP |
| Windows x64 | Yes | Not yet supported | No live RDP |

macOS downloads are ad-hoc signed and not notarized. Linux and Windows downloads are portable previews. Updates are manual. See the release notes for the exact tagged build; do not assume source-only features are in the archive.

## Add a host

1. Open **All hosts**, choose **Add host**, then SSH or RDP.
2. Enter a display name, endpoint, port and environment. SSH usually uses port 22; RDP usually uses 3389. Choose Development, Staging or Production based on the actual machine. Saving metadata does not require a connection.
3. Select an SSH host and connect on macOS or Linux. Review the account and route, then compare the SSH host-key fingerprint with a trusted independent source before accepting it. A changed key blocks authentication; stop and investigate rather than bypassing trust.
4. Authenticate with your agent, selected key or supported password flow. Where available, saved credentials use the platform credential service; Windows/Linux do not have macOS Keychain.
5. Use the saved host’s file action or **Files** to open SFTP; confirm the endpoint/account and authentication. Review the destination and any collision before upload/download. Single-file transfers only; do not assume folder transfer or resume support.

An example for documentation is **dev-example**, `demo@192.0.2.10:22`. 192.0.2.0/24 is reserved for documentation; **do not connect to it**. Use your own authorized test host instead.

## Import or quick connect

- In the released preview, **More → Import SSH config** opens a preview of `~/.ssh/config`. Current-main empty inventory also offers an import button. Inspect each row and choose what to import. No remote connection is needed to review or save profiles.
- Use the command palette (⌘K on macOS; Ctrl+Shift+K on Linux) and enter `user@host:port` for Quick Connect. Type only endpoint/account data, never a password. Review the resulting SSH sign-in; opening the palette does not connect. Current-main empty inventory exposes this shortcut directly on macOS/Linux.
- Use a saved RDP host on macOS to request the external client. In-app RDP belongs to the [experimental source build](user-source-preview.md), and is not the v1.2.0 release.

## Want to look around without a remote machine?

Open the inventory and save a sample profile with a documentation endpoint, but do not connect. Current main also offers **Developer tools · Offline RDP replay** through the command palette. It only displays built-in decoder test frames, not a live desktop or simulated SSH session; it needs no network or credentials.

For problems, record the release version, OS, architecture and steps, then use the project issue forms. Replace real hostnames, IPs, accounts, routes, filenames and screenshots with synthetic data. Report suspected vulnerabilities privately via [SECURITY.md](../SECURITY.md).
