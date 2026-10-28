# Native storage feasibility spike

**Status:** Local feasibility pass for SQLite and Security.framework APIs only. This does not close the app-level Keychain/release gate.

**Requirements:** SP-02, FR-004, FR-025, SEC-T02, SEC-T07, TC-003, TC-017, TC-018, NFR-004, NFR-010. It supports proposed ADR-003 and ADR-010; it does not accept them.

**Scope:** `spikes/native-storage/**`. No app, migration, product, or existing-data files were changed. The Swift package uses the checked-in legacy migrations as fixtures and writes only to temporary SQLite files. It creates and deletes only its own uniquely named random Keychain canary; it does not enumerate or query existing credentials or open an installed app database.

## Evidence

On macOS 27.2 arm64 with Xcode 27.1 (build 27A9275) and Swift 6.4:

| Check | Result |
|---|---|
| SQLite3 and Security Swift modules import | Passed |
| Fresh schema + host/reference persistence after repository close and reopen | Passed |
| Existing v1 schema upgraded with the checked-in v2 migration | Passed; profile, credential reference, recent session, and transfer rows preserved; foreign-key check empty; pre-upgrade backup created |
| Generated generic-password canary add/read/delete via `SecItem` | Passed; post-delete lookup returned `errSecItemNotFound` |
| Canary scan of temporary SQLite database and companion files | Passed; value absent |
| Permission-status classification | Passed for user-cancel/auth-denied and interaction-not-allowed/keychain-unavailable status codes |
| Release configuration build | Passed |

Commands:

```sh
swift test --package-path spikes/native-storage
swift build --package-path spikes/native-storage --configuration release
```

Five XCTest cases passed. The Keychain calls used the normal Security.framework behavior; the probe did not disable authentication UI. No prompt appeared in this run. The test checks denial-status classification only: it did **not** lock the login Keychain or induce an access-control denial. There is no logger in this package, so the SQLite scan is evidence for metadata files, not for application logs.

## SQLite compatibility decision

Keep SQLite and migrate in place. `specs/schema.sql` is a reconstructed logical baseline marked `user_version=2`; the current application migration history is `0001_initial.sql` followed by `0002_rdp_profiles.sql`. The Rust runtime opens `metadata.sqlite` under Tauri `app_data_dir`; its configured identifier is `org.macremoteworkspace.desktop`. The exact installed path was inferred from code and was not inspected.

The Swift proof runs those same migration files in order and tracks `PRAGMA user_version`. The v1 fixture confirms migration 2 preserves dependent rows despite rebuilding `connection_profiles`; the runner disables foreign keys only for that rebuild, checks foreign keys before commit, and creates a restricted pre-migration backup. A database already at version 2 is opened without schema conversion. Append future changes as version 3 and later migrations; do not create a parallel SwiftData store or replace/reset the existing database. The native app should retain the bundle identifier and database path, or perform explicit one-time discovery before opening another path. Verify that path against an installed app before any production rollout.

The tests establish repository-level close/reopen persistence and a temporary v1→v2 migration. They do not launch or restart a packaged macOS app and do not touch an existing user database.

## Keychain compatibility and denial behavior

The existing adapter uses generic-password items with service `org.macremoteworkspace.vault`; `credential_refs.keychain_item_id` is the item account/opaque locator. The native adapter should preserve that service/account contract so existing references remain resolvable. This test intentionally uses a separate random service and account, so it proves Security API mechanics but does not retrieve or validate existing app items.

The Swift probe retains OS status distinctions: user cancellation or authentication failure is `accessDenied`; `errSecInteractionNotAllowed` or `errSecNotAvailable` is `unavailable`; missing items are `itemNotFound` and need credential rebind. A product service should surface a recoverable access/unavailable state and must never fall back to plaintext storage. The mapping is unit-tested, but actual permission denial, locked-keychain prompts, signed-app access groups, and user-facing recovery are not verified here.

## Decisions and limits

- Recommend versioned SQLite, reusing schema versions 1 and 2 in place; the evidence does not justify a data conversion to SwiftData.
- Recommend direct `SecItem` generic-password operations with the existing service/account identifiers and no plaintext fallback.
- This unsigned command-line test does not establish app entitlements, access-control UX, sandbox compatibility, macOS 13 behavior, Intel support, signing, notarization, or Gatekeeper acceptance.
- No app-level logging, backup recovery UX, concurrent repository access, or crash-interrupted migration test was added.

**Next:** integrate the proof behind the native app's storage boundary, first confirming the app identifier/database path and then validating on disposable copies of representative v1/v2 fixtures. Keep real user databases and credentials out of the test loop.
