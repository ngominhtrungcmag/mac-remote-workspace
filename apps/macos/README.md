# Native macOS app

Mac Remote Workspace is a local-first SSH, SFTP, RDP and serial workspace for macOS 14 or later. It uses SwiftTerm for terminal emulation and FreeRDP for embedded remote desktops.

## Build and run

From the repository root, build the FreeRDP dependency first, then build and test the app:

```sh
./scripts/build-freerdp-macos.sh
swift build --package-path apps/macos
swift test --package-path apps/macos
apps/macos/build-native.sh
apps/macos/bundle-app.sh
```

The bundle is written to `.build/NativeApp/` under this directory. `./bundle-app.sh --install` installs it in `/Applications`, backing up an existing app.

## Security and features

SSH and SFTP verify host keys before authentication. Unknown keys require explicit approval and mismatches block authentication. Credentials are stored in Keychain, with app-mediated one-shot secret delivery to ssh and no secret on disk. ProxyJump verifies each hop independently. Local tunnels bind only to loopback.

SFTP transfers use staging files and require confirmation before overwriting. Downloads report progress; transfers can be cancelled. Metadata exports exclude secrets and host-trust decisions. Embedded RDP uses a separate helper and supports keyboard, pointer and clipboard sharing.

Run `./run-ssh-fixture.sh` and `./run-proxyjump-fixture.sh` for disposable local SSH integration tests.

## Limitations

RDP credential delivery for CA-validated certificates is deferred until after 1.0.

ProxyJump supports one hop and the active SSH agent. SSH tabs are not restored between launches. Embedded RDP interoperability, clipboard behavior and keyboard layouts should be verified against the intended Windows server. Updates are installed manually.
