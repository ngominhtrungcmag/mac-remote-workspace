# RDP and macOS release evidence

This record covers the local checks for the RDP policy/helper boundary and the
release tooling. It does not claim a real Windows session or a notarized release.

## Local checks

| Area | Command | Result |
|---|---|---|
| Rust RDP policy/framing | `cargo test -p workspace-core rdp --lib` | PASS, 5 tests |
| Rust external launcher | `cargo test -p workspace-desktop rdp_launch` | PASS, 4 tests |
| Rust workspace desktop/core | `cargo test --locked --workspace` | PASS, 74 desktop tests and core tests |
| SBOM pins and native versions | `./scripts/test-sbom-macos.sh` | PASS |
| Release script syntax | `sh -n scripts/release-macos.sh scripts/bundle-rust-macos.sh` and `bash -n scripts/sbom-macos.sh scripts/test-sbom-macos.sh` | PASS |
| Signing flow without credentials | `DRY_RUN=1 ./scripts/release-macos.sh` | PASS as dry-run, no Apple calls |

## Open gates

- Real RDP helper/FreeRDP authentication and certificate exchange remain HOLD
  because no disposable Windows host is available in this environment.
- Developer ID signing, notarization, stapling, and Gatekeeper launch on a clean
  Mac remain HOLD because no signing identity, notarization profile, or clean
  release machine was available. The dry-run does not produce TC-020 evidence.
- Intel and oldest-supported-macOS release verification remain unverified.

## Current RDP-specific evidence

See the [interoperability gate and capability matrix](RDP-INTEROPERABILITY-GATE.md). The Linux replay/decoder tests were rerun successfully on the reviewed source; actual Windows and macOS live interoperability remain not-tested.
