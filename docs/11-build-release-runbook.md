# D11 — Build, Release, Distribution & Operational Runbook

## 1. Environments

- `development`: developer signing ad hoc only; debug data entirely synthetic.
- `integration`: CI artifacts with ephemeral SSH/SFTP test containers; no production secrets.
- `preview`: public GitHub pre-release with ad-hoc-signed macOS builds and portable Windows/Linux builds.
- `stable release candidate`: Developer ID-signed and notarized binary installed on clean test Macs.
- `stable`: public signed DMG/ZIP, checksums, release manifest and notes.

## 2. Proposed repo CI/CD

```mermaid
flowchart LR
 A[Pull Request] --> B[Cargo build and tests]
 A --> C[Rust macOS app build]
 B --> D[Integration SSH/SFTP]
 C --> D
 D --> E[Build unsigned preview]
 E --> F{Tag/release approval?}
 F -->|Yes| G[macOS signed build]
 G --> H[Apple notarization]
 H --> I[Staple + Gatekeeper test]
 I --> J[SBOM + SHA256 + Release]
```

### Local native commands

```bash
python3 scripts/check-quality.py --native-ssh
./build-native.sh
./bundle-app.sh
```

The repository's active app is the Rust Cargo workspace at the repository root. `./bundle-app.sh` creates the Rust/GPUI bundle and `./run-ssh-fixture.sh` starts only disposable loopback OpenSSH services. Never point development tests at production hosts.

## 3. Signing and notarization

- Register Apple Developer ID Application signing cert; store credentials in secure CI secrets, not repository.
- Hardened Runtime on executable+sidecars; no broad entitlements by default.
- `codesign --verify --deep --strict --verbose=2 "/path/Remote Workspace.app"` (verification starting point).
- Submit through Apple notary service using Xcode or `xcrun notarytool submit ... --wait` with secret profile, then staple using `xcrun stapler staple ...` where applicable.
- Verify on clean Mac with Gatekeeper enabled (`spctl`, actual Finder launch, app network functions). For sidecar/bundles, inspect code signatures individually.
- Tooling: `./scripts/release-macos.sh [App.app]` (env `DEVELOPER_ID`, `NOTARY_PROFILE`; dry-run without identity) signs `workspace-desktop`, `rdp-helper`, then the bundle, with Hardened Runtime and `scripts/MacRemoteWorkspace.entitlements`, and notarizes/staples. Build the bundle first with `./bundle-app.sh --release-helper`. Real signing without a notary profile now fails unless explicitly using `--sign-only` (not a candidate). For a release candidate use `--stable-candidate` with expected team/arch/version and the separate [artifact verifier](implementation/MACOS-SIGNING-VERIFICATION.md). Status: tooling only, no actual notarization claimed; TC-020 evidence still outstanding.
- macOS App Store is not promised: sandbox and RDP/SSH integration behavior may require a separate design/entitlements strategy.

## 4. Dependency compliance

Track Cargo dependencies, native system integrations, and approved RDP clients. Produce an SPDX or CycloneDX SBOM when preparing a release and keep license attributions. Run dependency advisory scans and establish a remediation SLA by severity.

Release step (SEC-T08): run `./scripts/sbom-macos.sh` (offline) to regenerate `docs/implementation/SBOM.md` from `Cargo.lock`, and commit it. Advisory scanning is a **manual** step. Check every Cargo package against GitHub Security Advisories, NVD or OSV and record the result in the release evidence.

## 5. Privacy default and support diagnostics

- No telemetry sent automatically; update check opt-in or first-run disclosure if enabled.
- Export diagnostics redacts credentials and terminal content, allows user review before saving/sharing.
- Debug log: local-only, default 7-day rotation, configurable disable; mask host data in public bug reports.
- Settings `Clear History` and `Delete All Local Data` require confirmation; differentiate from Keychain revoke.

## 6. User upgrade and rollback

- Before schema migration backup DB metadata; versioned migrations, recovery on failure.
- Updates cryptographically verified/signed; no executable loaded from untrusted server without verification.
- Downgrade may be incompatible with newer schema; document supported downgrade path; keep backup original metadata for recovery.
- Restore should not overwrite Keychain unexpectedly.

## 7. Support/runbook errors

| Symptom | Diagnosis | User action |
|---|---|---|
| Cannot connect | DNS/TCP timeout/refused | Verify host/port/VPN/firewall |
| Host key mismatch | Changed SSH server key or MITM | Stop, validate host fingerprint out of band |
| Password not accessible | Keychain denied/locked | Unlock/rebind; no plaintext fallback |
| SFTP permission denied | OS permission / remote ACL | Check ownership and selected remote path |
| External RDP not found | Client missing / URL integration changed | Select supported client/copy endpoint |
| App blocked by Gatekeeper | Missing/invalid signing/notarization | Download official signed release, do not disable Gatekeeper |
| Transfer incomplete | Network/disk/permission | Inspect job error and destination `.mrw-part-*` staging file before retry |

## 8. Release checklist

Stable release requires CHANGELOG, known limitations, license inventory, privacy disclosure, binary checksums, documented supported macOS versions, security contact and reproducible build steps where possible.



## 1.1.0 preview dependency review — 2026-12-31

OSV batch queries covered all 758 crates.io package/version entries in `Cargo.lock`. Updating zbus to 5.19.2 and zvariant to 5.15.2 cleared RUSTSEC-2026-0724, RUSTSEC-2026-0740 and RUSTSEC-2026-0741. The repeat scan returned 15 flagged entries: 14 maintenance notices and [GHSA-38c5-483c-4qqp](https://github.com/advisories/GHSA-38c5-483c-4qqp) for `grid` 0.18.0 via GPUI → Taffy. Taffy 0.9 requires grid 0.18 and its source has no direct `expand_rows` call. Reachability has not been ruled out. Track a compatible upstream upgrade and repeat the review before stable distribution. See the [locked inventory](implementation/SBOM.md).

## 1.2.0 preview dependency review — 2026-12-31

The OSV batch scan covered all 758 crates.io package/version entries in `Cargo.lock` and returned exactly the same 15 flagged entries as 1.1.0: 14 maintenance notices and the medium-severity [GHSA-38c5-483c-4qqp](https://github.com/advisories/GHSA-38c5-483c-4qqp) for `grid` 0.18.0 via GPUI → Taffy. The advisory remains unresolved, and reachability has not been ruled out. The regenerated [SBOM](implementation/SBOM.md) was identical. Track a compatible upstream upgrade and repeat the review before stable distribution.

## Native release artifacts

The [CI workflow](../.github/workflows/ci.yml) runs on pull requests to `main`, pushes to `main`, and manual dispatch. It checks the executable [architecture policy](implementation/ARCHITECTURE-LINT.md), formatting, compilation, strict Clippy, tests, and release builds on Ubuntu, Windows x64, macOS Apple Silicon, and macOS Intel. Linux exercises offline replay from the extracted archive on both X11 and Wayland. Windows checks the extracted desktop executable and runs the replay helper. macOS CI checks both app bundles and runs the disposable SSH/SFTP fixture on Apple Silicon. Successful runs on `main` provide downloadable artifacts for all four targets for 14 days.

The [release workflow](../.github/workflows/release.yml) accepts `vMAJOR.MINOR.PATCH` tags whose commits are in `main`. Push a new annotated version tag after updating `CHANGELOG.md`. The workflow reruns CI at the tagged commit, verifies macOS bundle metadata and architecture, and uploads these archives and `SHA256SUMS.txt` to a draft before making it public as a pre-release:

- `Remote-Workspace-<version>-macos-arm64.zip`
- `Remote-Workspace-<version>-macos-x86_64.zip`
- `Remote-Workspace-<version>-windows-x86_64.zip`
- `Remote-Workspace-<version>-linux-x86_64.tar.gz`

Windows and Linux archives are portable previews with a colocated replay helper and license notices. macOS preview bundles are signed ad hoc, without a Developer ID certificate or Apple notarization. The release notes disclose this, and GitHub keeps the pre-release separate from its **Latest** stable release. The workflow refuses to replace a published release.

Stable distribution remains a separate manual process. Review the release notes and dependency inventory. Build on each macOS architecture (with `MRW_VERSION` set to the version without `v`), sign with Developer ID and notarize using `./scripts/release-macos.sh --stable-candidate`, verify each extracted final archive with the [artifact verifier](implementation/MACOS-SIGNING-VERIFICATION.md), then verify a clean Finder launch on both architectures (TC-020). Generate `SHA256SUMS.txt` from the final distribution archives, including the signed and stapled macOS bundles, before publishing a stable release.

## Update policy

The Rust release pipeline does not include Sparkle or an automatic updater. Releases are
downloaded and installed manually until a separately reviewed signed-update design exists.

Before stable designation, complete the [daily-driver acceptance evidence gate](daily-driver-acceptance.md) for both Mac architectures and review the actual sanitized observations. A fixture-only or missing native result is blocked; the validator never signs or publishes.
