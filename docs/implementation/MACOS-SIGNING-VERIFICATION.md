# macOS distribution verification (#2)

**This is verification tooling, not a notarized release.** Current v1.2.0
macOS archives are ad-hoc signed, not notarized, and updated manually.
The existing GitHub tag workflow publishes previews only. It is unchanged.

Scope: US-016, FR-026, TC-020, SEC-T08, NFR-004 and the distribution
requirements of D11. No app behavior, credential store, public appcast,
GitHub workflow, release tags or signing credentials are changed here.
Apple's [notarization guidance](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution/)
and [custom workflow guidance](https://developer.apple.com/documentation/security/customizing-the-notarization-workflow/)
require Developer ID, hardened runtime, notarization and a separately
stapled final distribution item.

## Released preview (no Developer ID required)

Obtain the archive and SHA256SUMS.txt from the public release. Compare
the local archive hash with the matching exact filename in the published
checksums; extract that verified archive. On macOS:

```sh
shasum -a 256 Remote-Workspace-1.2.0-macos-arm64.zip
python3 scripts/verify-macos-release.py '/path/to/Remote Workspace.app' \
  --channel preview --arch arm64 --version 1.2.0
```

Use x86_64 for the Intel archive. This checks layout, matching version and
architecture of the required executables, sealed bundle integrity, and
ad-hoc signatures of the app and nested Mach-O code. It does **not** claim
the preview is trusted by Gatekeeper or notarized. Gatekeeper may block
first launch; do not disable security controls. Updates remain manual.

## Signed release candidate (maintainer-only, no publishing)

On a controlled native build machine, build separately for each supported
Mac architecture. Configure the Developer ID identity and notarytool profile
using Apple tools and the local keychain; do not put them in GitHub issues,
public logs, script arguments, or commit files. Set the expected
`MRW_STABLE_TEAM_ID`, `MRW_ARCH` and `MRW_VERSION` for that candidate.
Use the existing `--release-helper` build path when the optional AI helper
is present, because the main executable pins its signed CDHash.

```sh
./bundle-app.sh --release-helper
./scripts/release-macos.sh --stable-candidate '.build/NativeApp/Remote Workspace.app'
```

Strict candidate mode fails before signing if Developer ID/profile/team,
architecture/version, native macOS or real (not dry-run) mode is missing.
Actual notarization requests must return Accepted before stapling.
A real request without a notary profile is refused unless the maintainer
explicitly chooses `--sign-only` (not a release candidate); dry-run
never qualifies and masks identity/profile values. Review Apple notary
logs privately after submission even on success.

The candidate verifier can also run independently on the extracted final
distribution archive. Verify the final archive hash first and preserve its
stapled contents (create a **new** distribution ZIP after stapling, not the
pre-staple notarization submission ZIP). Provide the independently expected
team ID:

```sh
python3 scripts/verify-macos-release.py '/path/to/Remote Workspace.app' \
  --channel stable-candidate --arch arm64 --version 1.2.0 \
  --team-id "$MRW_STABLE_TEAM_ID"
```

It preserves the original bundle identity/layout/architecture check;
inspects each regular Mach-O and recognized framework/app/XPC/appex bundle;
rejects dangling/outside symlinks; verifies strict code signatures,
the expected Developer ID Application certificate requirement, common team,
hardened runtime flag and secure timestamp. It requires successful staple
validation and enabled Gatekeeper reporting Notarized Developer ID. Native
tool output is not copied into the summary. Run this for both architectures.
Nested signing/layout different from the reviewed rules must be investigated,
not waived; this verifier is conservative and needs actual artifact validation.

A green verifier means **candidate signature evidence only**. It never
designates stable or publishes. Stable remains blocked until separately
recorded per-architecture clean-machine Finder launch on macOS 14+ with
Gatekeeper enabled, actual dependency/license review, daily-driver acceptance
(#39) and updater behavior below. An unverified or failed signature, ticket,
install, trust, update or rollback must block promotion. Do not use the
existing preview tag workflow for stable publication.

## Update and rollback acceptance, still not tested

The optional Sparkle bridge starts only with configured framework/public key,
and existing source postpones relaunch during active transfer; this is not
evidence of a configured, signed update feed. Current preview is manual.

- On two isolated test versions with synthetic data and a privately controlled
  HTTPS appcast, verify correctly signed update discovery/install. Confirm
  invalid/tampered signature, unexpected payload and mismatched identity are
  rejected without replacing the installed app. Never publish test appcasts.
- Start a disposable transfer and request an update; it must wait for finish
  or explicit cancel. Verify destination integrity, no orphan subprocesses,
  restored disconnected sessions and no credential/command replay.
- Install the candidate on a clean standard-user Mac, then test an upgrade
  from the prior released version using a disposable copy of metadata. Record
  actual OS/arch, prior/candidate versions, digest and pass/fail. For rollback,
  close sessions/transfers, quit, preserve a pre-upgrade backup and restore
  the prior verified archive plus compatible metadata only after review.
  Do not reuse a production profile or automatically downgrade mutated data.

The local test suite uses generated dummy Mach-O headers and simulated command
responses. It cannot establish Apple trust, notarization, Gatekeeper behavior
or compatibility on a real Mac. None was executed for this change.

```sh
python3 scripts/test-verify-macos-release.py
bash scripts/test-release-macos.sh
```
