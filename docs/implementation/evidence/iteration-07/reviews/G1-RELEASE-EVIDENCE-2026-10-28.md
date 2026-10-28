# G1 Release Prerequisite Evidence — 2026-10-28

## Summary

`G1-Release` remains **NO-GO**. Locked offline Rust release builds succeeded for arm64 and x86_64 in this evidence worktree, but the available app bundle is arm64-only, predates the pending macOS 13 minimum-version change, is ad-hoc signed, fails strict signature verification, and links to Homebrew OpenSSL dylibs outside the bundle. No valid Developer ID signing identity was available; notarization credentials/profile, physical Intel runtime, and a clean macOS test host were not established.

## Requirement IDs and scope

- **Requirements:** US-016, NFR-008, NFR-011, TC-020, SEC-T08; G1-Release in `checklists/release-gates.md`.
- **Read-only source paths in** `/Users/ngominhtrung/orca/workspaces/mac-remote-workspace/mrw-release-readiness`: `apps/desktop/src-tauri/tauri.conf.json`; `apps/desktop/src-tauri/target/release/bundle/**`; `checklists/release-gates.md`; `checklists/requirements-traceability.csv`; `docs/11-build-release-runbook.md`; `docs/adr/g1-gate-split-and-dependency-mitigation.md`; `tests/feasibility/cross-build.md`; `tests/feasibility/cross-build-x86_64.sh`; `apps/desktop/README.md`; `.github/workflows/ci.yml`.
- **Local build outputs only in this evidence worktree:** `apps/desktop/src-tauri/target/aarch64-apple-darwin/release/mrw-desktop` and `apps/desktop/src-tauri/target/x86_64-apple-darwin/release/mrw-desktop` (ignored Cargo outputs).
- **Only Git-visible change created by this task:** this untracked evidence report. The source worktree was not modified; its pre-existing changes to `tauri.conf.json` and `checklists/release-gates.md` remain untouched.
- **Out of scope:** application source changes, product tests, reading secret values or notarization profile contents, release signing, notarization, publishing, commits/pushes, and runtime checks on Intel or a clean macOS host.

## Evidence

### Release configuration and existing artifact

- The source worktree's pending `tauri.conf.json` sets product version `1.0.0-beta.1`, bundle ID `org.macremoteworkspace.desktop`, `bundle.targets: "all"`, and `macOS.minimumSystemVersion: "13.0"`. It contains no signing identity, hardened-runtime, entitlements, or notary configuration.
- `.github/workflows/ci.yml` has one `macos-latest` checks job and no architecture/OS-version matrix or release-sign/notary job. `apps/desktop/README.md` says the local `.app` build does not use Developer ID signing or notarization. `xcrun --find notarytool` and `xcrun --find stapler` both succeeded locally.
- The existing source artifact is `apps/desktop/src-tauri/target/release/bundle/macos/Mac Remote Workspace.app`. `file` reports its executable as arm64 only. Its `Info.plist` reports bundle ID `org.macremoteworkspace.desktop`, version `1.0.0-beta.1`, and `LSMinimumSystemVersion=10.13`. The plist timestamp is 2026-10-28 16:32:40 +07; the pending config timestamp is 16:33:53 +07, so this artifact predates that config change and does not verify the macOS 13 setting.
- The bundle contains only `Contents/MacOS/mrw-desktop`, `Contents/Resources/icon.icns`, and `Contents/Info.plist`; no `.dmg` exists in the inspected bundle output. `codesign -dv` classified the app signature as ad-hoc; `codesign --verify --deep --strict` failed. No hardened-runtime flag was found in the sanitized signature metadata.

### Binary linkage (`otool -L`)

- The existing app executable and a fresh default arm64 Rust release build both link to `/opt/homebrew/opt/openssl@4/lib/libssl.4.dylib` and `/opt/homebrew/opt/openssl@4/lib/libcrypto.4.dylib`. The source `.app` contains no dylibs, so these are absolute runtime dependencies outside the bundle. The other listed dependencies are macOS system frameworks/libraries. No separate `libssh2.dylib` appears.
- A fresh x86_64 Rust release build with the documented `vendored-openssl` compile-only feature has no OpenSSL dylib load command; its listed dylibs are system frameworks/libraries. This is a different linkage strategy from the default arm64 build. The repo's feasibility note identifies the vendored source as OpenSSL 3.6.3 and keeps distribution blocked pending security/dependency clearance; this compile does not clear SEC-T08.

### Reproducible local architecture builds

Both commands were run from this evidence worktree's `apps/desktop/src-tauri` directory with Cargo offline and the lockfile enforced; neither invokes Developer ID signing or notarization:

```sh
CARGO_NET_OFFLINE=true cargo build --locked --release --target aarch64-apple-darwin
# Finished release profile in 29.82s

CARGO_NET_OFFLINE=true cargo build --locked --release --target x86_64-apple-darwin --features vendored-openssl
# Finished release profile in 34.29s
```

`file` and `lipo -info` report separate thin Mach-O executables: arm64 and x86_64. The x86_64 result is compile evidence only; it was not executed. These commands build Rust executables, not `.app`/`.dmg` packages. The evidence checkout had no `node_modules`, so the pending Tauri bundle configuration was not rebuilt here. The tracked HEAD matches the source worktree HEAD, but the source worktree's uncommitted macOS 13 config edit was not copied or tested by these Cargo commands.

### Signing, notarization, and hardware availability

- `security find-identity -v -p codesigning` returned **0 valid identities**. Only the existence result was retained; certificate names, hashes, and details were not emitted.
- Checked signing/notary environment-variable presence indicators were unset. The checked-in configuration/workflow contains no notary profile or submission step. Notarytool and stapler executables are installed, but their credentials/profile were not inspected and no Apple service was contacted.
- Local host checks: `uname -m=arm64`, `sw_vers -productVersion=27.2`, `hw.optional.arm64=1`, `kern.hv_vmm_present=0`. This host cannot establish Intel runtime compatibility or the macOS 13 baseline. No separate clean test Mac was available in the inspected workspace; clean-Mac Gatekeeper behavior remains unverified.

## Validation and actions not taken

- Inspected configuration, release checklist/runbook, CI workflow, traceability, artifact contents, and prior cross-build evidence; inspected the app and local binaries with `file`, `lipo`, `plutil`, `otool -L`, and signature verification/status commands.
- Ran the two offline Cargo release builds above. No test suite or SSH fixture was run.
- Did not invoke a signing command, notarization submission, stapling, Gatekeeper assessment, publication, commit, or push. No secret values or private-key contents were accessed or recorded.

## Risks and remaining prerequisites

1. Keep G1-Release blocked until a complete `.app` and `.dmg` are built for each release architecture from the current config and their architecture, bundle metadata, minimum macOS version, and final checksums are verified.
2. Resolve the arm64 bundle's absolute Homebrew OpenSSL dependency before distributing to clean Macs. Choose and review a supported dependency strategy for both architectures; include native dependencies in final signature, SBOM, license inventory, and advisory review. The existing x86_64 vendored build uses the pinned OpenSSL 3.6.3 path and is not distribution-cleared.
3. Supply an authorized Developer ID Application identity/private key and secure notary credentials/profile in the release environment; configure hardened runtime, sign all executables and dylibs, notarize/staple, and verify the final app without exposing credentials.
4. Provide a physical Intel Mac and a clean macOS 13+ test Mac with Gatekeeper enabled for runtime and TC-020 checks. The current CI workflow does not provide the required architecture/OS matrix.
5. The release checklist also has pending keyboard/VoiceOver acceptance, performance/soak/dataset benchmarks, SBOM/license inventory, and final dependency advisory clearance; these were not assessed in this local evidence pass.

## Next task

Prepare an authorized release environment with the dependency strategy and test Macs above, then execute the remaining G1-Release/TC-020 checklist and attach reviewed evidence before changing any gate status.
