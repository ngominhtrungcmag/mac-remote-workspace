# Changelog

## Unreleased

## 1.3.0 — 2026-12-31 (Preview)

- Open remote desktops in built-in FreeRDP sessions on macOS and configure display and device options at sign-in.
- Refine host forms, file and tunnel tables, and credential fields. Password fields accept single-line paste while blocking copy and cut.
- View the installed macOS version and open GitHub Releases from Settings → Updates. Preview builds still require manual updates.

- Bundle FreeRDP 3.35.1 with VideoToolbox H.264 support and optional audio and clipboard channels on macOS.

## 1.2.0 — 2026-12-31 (Preview)

- Pair two terminal tabs side by side or stacked. Drag the divider, maximize or restore a pane, or unsplit while keeping both tabs open. Pin and reorder tabs within their groups.
- View saved host details offline from the host actions menu. Improve Vietnamese text editing and show both account names when a Files account switch needs confirmation.
- Ignore stale SSH setup controls and reject malformed saved session metadata. Restored SSH tabs still require an explicit connection.
- This preview keeps one split pair per run. Tab pins and split layout reset on quit. SSH setup handles one pending connection at a time, and SFTP transfers remain single-file.

## 1.1.0 — 2026-12-31 (Preview)

- Find recent SSH hosts, use contextual actions, and filter the inventory independently of Quick Connect. Offline replay is under Developer Tools.
- Opt in to quick SSH agent sign-in for a saved host. Trust & Connect rechecks the route before authentication; changed keys still block login.
- Open Files or configure a tunnel from an SSH tab. Session details collapse and show the selected sign-in mode. Files now offers saved SSH hosts and guards account switches during transfers.
- Search the command palette with `ssh`, `sftp`, `tunnel` or `rdp` followed by a saved host name.
- Update Linux D-Bus dependencies to zbus 5.19.2 and zvariant 5.15.2. Live RDP still opens externally on macOS; SFTP transfers remain single-file.

## 1.0.4 — 2026-12-30

- Verified builds for macOS Apple Silicon, macOS Intel, Windows x64, and Linux x86_64 are now published on GitHub as a public pre-release with SHA-256 checksums.
- Release notes identify the macOS builds as ad-hoc signed, without an Apple Developer ID certificate or notarization.

## 1.0.3 — 2026-12-30

- The macOS app and release archives now use the **Remote Workspace** name. Existing local inventory and credential references remain compatible.
- Release candidates now include portable previews for Windows x64 and Ubuntu 24.04 x86_64 alongside both macOS builds. The checksums cover all four archives.
- CI now launches the packaged Linux app on both X11 and Wayland; on Windows it verifies the extracted executable is present and runs the packaged replay helper.

## 1.0.2 — 2026-12-30 (unpublished)

- Rust/GPUI release candidate with host inventory, terminal tabs, SFTP browsing/transfers, loopback tunnels, ProxyJump review, diagnostics, snippets, external RDP handoff, and English/Vietnamese localization.
- CI now verifies Linux X11 and Wayland replay, Windows x64, macOS Apple Silicon and macOS Intel, disposable SSH/SFTP integration, and macOS bundle architecture/signature metadata.
- CI built separate arm64 and x86_64 macOS ZIPs, but an X11 workflow error blocked release creation.

## 1.0.1 — 2026-11-08

- FreeRDP 3.33.0: fixes RDP failing on Macs with long hostnames, plus upstream security fixes.
- RDP fixes: app-managed certificate trust on every handshake, desktop resize, stuck Ctrl after Cmd shortcuts, close-during-connect race, wheel delta, Caps Lock.
- SSH/SFTP fixes: multi-key host trust, auth-failure backoff, final error output, symlinked `~/.ssh`, askpass timing, SFTP password lifetime with queued transfers, stale listings, metrics off the main thread, import strips credential IDs.
- Build: Xcode 27 required; CI runs on the xcode-27 runner.

## 1.0.0 — 2026-11-08

- Native macOS host inventory, SSH terminal tabs, strict host trust and Keychain credentials.
- SFTP browsing and transfers, ProxyJump, local tunnels and snippets.
- Embedded FreeRDP desktop, serial console, metadata import/export and English/Vietnamese localization.
- SFTP opens in its own window with multi-select, drag-and-drop upload, context menus and keyboard shortcuts.
- Host menu commands (New Host, Connect, Edit, Delete, SFTP, RDP), host search in the command palette, and a default protocol setting (SSH or RDP).
- Per-host connection settings stored in SQLite, inventory export/import v2, and `~/.ssh/config` import (User, Port, IdentityFile, ProxyJump, Include).
- Saved SSH passwords are read by the app after host trust and handed to `ssh` through a one-shot FIFO; no secret touches disk or argv.
- Confirmation before closing windows with live sessions or active transfers; atomic `known_hosts` updates.
