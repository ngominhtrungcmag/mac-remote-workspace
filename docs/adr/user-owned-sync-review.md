# ADR: encrypted user-owned sync review prototype (#35)

Status: **Accepted for offline review prototype only; no sync backend or restore enabled.**

## Decision

Keep local-first inventory as the only live authority. If a future sync feature is implemented, start with manual, user-selected file-based exchange of ciphertext. Do not add WebDAV, a watcher, a hosted service, account, SDK, cloud AI, background syncing or credential sharing. Do not consult any real device or host for this prototype.

The #34 authenticated metadata archive is the only supported input/output format. The user chooses the last agreed common base archive and a proposed incoming archive. The local snapshot is read-only. Both archives must authenticate using the supplied passphrase and supported version. A passphrase proves integrity, not peer identity, freshness or common ancestry. The caller must establish that the base is genuinely the last agreed one; the prototype does not derive it from file modification time.

Each profile is treated as one atomic stable-ID record, including endpoint, account, route and environment. Preferences form a separate atomic record. Rows are ordered by ID and input order is irrelevant. This avoids synthesizing a route from two independently edited host profiles. No timestamp or last-write-wins rule.

| Base / local / incoming | Preview outcome |
|---|---|
| Identical values | Unchanged |
| Local changed, incoming unchanged | Keep local |
| Incoming changed, local unchanged | Propose incoming |
| Both made the same edit (including deletion) | Converged |
| Both changed differently (including add/add and update/delete) | Conflict: explicit local/incoming choice required |
| Incoming removed unchanged local row | Explicit keep-local or accept-removal required |

A single immutable review contains the three validated snapshots. Before creating a candidate, compare the latest local snapshot and the exact SHA-256 fingerprints of both authenticated source archives. Reject stale input, missing, extra, or repeated conflict selections, unsupported versions, corrupt ciphertext, invalid metadata or out-of-bounds results. Candidate export checks fresh local state again. No mutation or overwrite function exists. Opening/exporting encrypted metadata is blocking work and must run off the UI thread if integrated.

Deletions are represented by absence relative to the agreed base. The reviewed candidate includes the sorted IDs removed relative to the base or local snapshot; these are proposed tombstones, **not a persisted tombstone ledger**. Local deletion versus a remote edit requires an explicit decision before resurrection. Incoming deletion requires review even if there is no concurrent edit. Two identical deletions converge. Export returns two independently sealed archives: candidate and pre-review local rollback snapshot (canonical ID order, same metadata). It does not write files or stage a restore. No dedicated credential, private-key path, trust pin or agent-permission fields are accepted by #34. This metadata-only rollback cannot restore credentials or host trust.

## Required before enabling manual sync

- Persist an authenticated versioned device/revision lineage, accepted common-base binding and tombstone ledger with safe non-reuse/retention across multiple rounds. Reject missing/unrelated or replayed bases and retired IDs. The current three-way prototype covers a single round only and cannot detect historical deletions absent from its supplied base.
- Design user-selected ciphertext folder access, immutable generation naming, atomic publish/no clobber, cross-device concurrent publication and bounded recovery. Never expose plaintext to the exchange folder. A shared password alone does not authenticate a particular device.
- Stage real inventory restore in a transaction with complete rollback and current revision checks. Separately review trust and local credential/workspace bindings; a candidate must not silently activate a changed endpoint, account or route.
- Add explicit review UI, conflict and removal details, cancellation, no automatic connection, clear error/access-revoked/outage states, and disable/remove sync without local data loss.
- Test on two actual isolated app instances, including multi-round deletion tombstones, interrupted writes, stale common base, lost/wrong key, backend outage/revoked access and rollback. Until then keep feature/status **not enabled**. No network, device, provider, UI, migration or actual inventory tests were performed here.

## Evidence

Applicable requirements: local-first architecture/data model and security boundary (`docs/05-architecture.md`, `06-data-model.md`, `09-security.md`), P2 issue #35, dependency #34. Implementation is confined to `workspace-core::{backup,sync_preview}` and synthetic Rust integration tests. Run `cargo test --locked -p workspace-core --release --test sync_preview` for virtual two-device 100-profile convergence, conflict/remove selection, exact stale review, invalid ciphertext/version/key, and rollback archive integrity. These tests do not demonstrate production sync or a real transactional rollback.
