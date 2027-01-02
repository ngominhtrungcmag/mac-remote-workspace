# Local encrypted metadata archive (#34)

**Implemented:** bounded authenticated encryption/decryption, ciphertext-only
local archive writes and an in-memory conflict preview. This is an unexposed
core codec, not a released Export/Restore UI or working migration executor.
The existing inventory JSON export/import path is unchanged. No actual user
backup, password, credential, network call or inventory mutation was used.

Scope: US-004/005/016, FR-004/014/025, TC-012/017/018/023, SEC-T02/07/08.
The existing metadata import uses explicit preview and transactional rows.
A later encrypted restore must map to that reviewed path, add a staging
database/rollback and current-snapshot comparison, and test actual failure
and migration before exposing merge or replace.

## Format and security boundary

V1 outer header is fixed-size (43 bytes): magic `MRWBAK01` (8 bytes),
big-endian version 1 (2 bytes), algorithm suite 1 (1 byte), OS random
salt (16 bytes), OS random nonce (12 bytes), big-endian encrypted payload
length including tag (4 bytes). Remaining bytes are ciphertext plus
16-byte authentication tag. Entire header is authenticated as AEAD
associated data. An unknown magic/version/suite, inconsistent length,
truncation, trailing data or size over 8 MiB fails before KDF allocation.

- Key derivation: Argon2id version 19, fixed 64 MiB / 3 passes / 4 lanes,
  16-byte salt, 32-byte output, matching the lower-memory recommendation in
  [RFC 9106 §4](https://www.rfc-editor.org/rfc/rfc9106.html#section-4).
  No attacker-defined KDF parameters. Explicit caller-owned memory blocks
  and key buffer are zeroized; allocation failure returns an error.
- Encryption: ChaCha20-Poly1305 via existing locked ring, with a fresh
  independent random salt and nonce from its OS-backed CSPRNG for each
  envelope. No nonce counter, fixed seed, homemade crypto, fallback or
  plaintext temporary file. Wrong password and authenticated tampering
  return one authentication failure. File names, archive length and public
  header are not encrypted; use neutral filenames.
- Passphrase is exact bytes (12–1024 bytes), never normalized, retained,
  logged or written by this codec. Minimum length does not make a weak
  password safe; future UI must request a strong unique passphrase and
  serialize KDF jobs off the UI thread to bound concurrent memory.
- Authenticated plaintext is typed canonical JSON, schema version 1:
  up to 2,048 profiles, exact UUIDs, names, endpoints, protocol/environment,
  tags (including folder/group tags), favorite, optional SSH user and up
  to eight explicit ordered SSH hop identities; optional light/dark/system
  theme and English/Vietnamese language. Unknown/duplicate fields, positional
  arrays, invalid IDs, repeated hops, target loops, unsupported version,
  invalid endpoint/account and over-limit lists reject. No credential
  values/references, private key bytes/paths, trust pins or decisions,
  tokens, transcripts, scripts, arbitrary settings or server commands
  are present in the schema. User-entered metadata may itself contain
  sensitive information; it is encrypted but not semantically scrubbed.
- Decrypted serialized bytes, explicit Argon2 memory and raw key buffers
  are wrapped in zeroizing storage. This is best-effort memory hygiene,
  not a forensic erasure guarantee: caller-owned password and deserialized
  metadata for review live in memory, library key schedule/internal
  temporary allocations, allocator copies, swap and crash dumps may not
  be zeroized. Never log or dump them. Debug output of the metadata wrapper
  only reports profile count.

The ciphertext write uses a same-directory private temp file, flushes and
persists without clobbering an existing path; Unix syncs the directory
after persistence. If final sync fails, verify whether the destination
exists before retrying under another name. Read rejects non-regular and
symlink inputs, bounds actual bytes as well as file size, and uses
no-follow/nonblocking open on Unix. No app workflow or Windows native
file handling is certified.

## Review-only restore

`preview_restore` decrypts and validates before computing incoming, new,
identical, conflict and existing-not-in-backup counts, per-ID classifications
and preferences difference against a caller's current metadata snapshot.
The caller can render review rows; it cannot execute merge/replace or
mutate any inventory through this API. A future UI must show actual target,
counts, identity/account/route and preference changes, support explicit
conflicts/merge/replace choice, require fresh snapshot verification, stage
a migrated DB, preserve current data with rollback and re-open only after
verified atomic commit. Unknown or older schema is blocked, not silently
interpreted. Secret portability is a separate security review.

## Reviewed dependencies

The exact official registry package checksums in Cargo.lock were matched
against downloaded crate archives. The new packages are RustCrypto
[argon2 0.5.3](https://docs.rs/argon2/0.5.3/argon2/) and blake2 0.10.6,
both MIT OR Apache-2.0; choose the MIT notices included in
THIRD_PARTY_NOTICES.md. Argon2 default features disabled, only zeroize
enabled with explicit memory blocks; no optional password-hash/RNG stack.
Blake2 is a transitive dependency. Reuse already locked ring 0.17.14
(licensed Apache-2.0 AND ISC, source notices included), serde/serde_json
and zeroize. Only existing versions and the two new pinned packages are
added to the core direct/resolved graph; no unrelated lock updates.
No cryptographic primitive implementation was added to the application.

The architecture policy explicitly allows only these features; mutation
tests reject broadening Argon2 defaults. A complete dependency advisory,
platform and release license audit remains a separate gate; source/license
verification is not a cryptographic implementation audit.

## Test evidence

```sh
cargo test --release --locked -p workspace-core --test backup_archive -- --test-threads=1
cargo test --release --locked -p workspace-core --lib backup::tests -- --test-threads=1
cargo clippy --locked -p workspace-core --all-targets -- -D warnings
python3 scripts/check-quality.py --architecture-only
```

Tests use synthetic profiles and passwords only: 100 profile round-trip
with group/route/preferences and conflict review, no plaintext marker,
fresh salt/nonce, wrong password, tampered header/tag, malformed/truncated
and unsupported version, bounds, duplicate/invalid metadata, private
ciphertext file and non-clobber. Separately crafted authenticated invalid
schema tests prove unknown fields and positional schema reject.
Current local host is Linux x86_64; only that Rust target is installed.
The existing platform CI matrix is still needed for macOS arm64/Intel and
Windows compilation/runtime; no native or cross-architecture results are
claimed. Keep #34 open for UI, actual staged restore/rollback, migration
and clean-device acceptance.
