# Migration preview foundation (#19)

Status: **core preview available for integration; not a shipping multi-format
desktop wizard yet**. FR-014 / UJ-05 / BR-08; test scope TC-012.

`workspace_core::importers::preview::preview(bytes)` detects an explicitly
selected export. `preview_as(format, bytes)` accepts an explicitly chosen
format. Neither function opens any files, enumerates installed applications,
accesses a registry or key store, decrypts credentials, launches SSH, connects
to a host or mutates the inventory. Input supports UTF-8/BOM and UTF-16 with a
BOM, maximum 1 MiB decoded/source bytes, bounded text lines, up to 5,000
preview rows, 64 aliases per OpenSSH Host directive, 20,000 XML nodes and
16 nested group levels; warnings are bounded per row with a blocking overflow
indicator.

| Explicit input | Preview support | Review boundary |
| --- | --- | --- |
| OpenSSH text | Concrete hosts, HostName, Port, User, literal or safely resolved ProxyJump, IdentityFile reference | Shared defaults, wildcards, Includes, Match, repeated/uncertain aliases and executable directives are reported/blocked. Full effective-config resolution remains future work; never use `ssh -G` on untrusted input. |
| PuTTY Registry Editor v5 .reg export | Sessions section, percent-decoded labels, SSH endpoints, account, PublicKeyFile reference, decimal conversion of DWORD ports | No live registry access; default settings, host-key sections and secrets are not imported. Active or uncertain proxies, executable/forwarding settings and unsupported protocols are blocked. |
| MobaXterm bookmark export | Preserves existing #109# SSH / #91# RDP endpoint/account layouts and SubRep grouping | Opaque tail can contain routing and credentials: excluded; automatic selection blocked until route review. |
| mRemoteNG XML export | Nested containers, SSH2 and RDP endpoints/accounts, selected inherited metadata, direct port and protocol | No DTD, external entities, encrypted documents or password recovery. Active/uncertain gateways and unsupported protocols are blocked; separate RDP domain needs explicit mapping before addition. |

Export format references (workflow/field semantics only; no source copied):
- [PuTTY FAQ: saved settings](https://the.earth.li/~sgtatham/putty/0.84/htmldoc/AppendixA.html)
- [mRemoteNG explicit XML export](https://mremoteng.readthedocs.io/en/latest/user_interface/import_export.html)
- [mRemoteNG folder inheritance](https://mremoteng.readthedocs.io/en/latest/folders_and_inheritance.html)

The preview rows expose normalized metadata, field identifiers and warnings
without copying unsupported field values. Known credential/trust fields are
discarded; the key path is only a reference, never read or verified by preview.
Endpoint identity canonicalizes DNS/IP addresses (including IPv6), port,
protocol and ordered resolved jump route. Account and domain remain distinct;
account case is intentionally preserved to avoid incorrectly merging identities.
A missing account never collides with an explicit account.

`row_statuses(existing)` distinguishes blocked rows, new entries, duplicates
in the inventory and duplicates introduced within the preview.
`default_selection(existing)` selects valid, unblocked new identities only.
`plan_additions(selection, existing)` revalidates the selection against the
latest supplied inventory and skips repeated identities by default. Malformed
selection or a selected blocked row fails. Cancel is simply dropping the
in-memory preview/plan. No database changes are made by planning.

## Remaining native integration

- Pick an explicit file using the platform dialog, read bounded bytes in a
  background task, present the format/fields, invalid rows and selection,
  and provide localized human-readable warnings/status.
- Integrate with the existing transactional store import boundary, matching
  protocol/endpoint/account/route (not display label). Revalidate against
  current inventory in the same transaction. Add selectable, reviewed
  metadata merge/copy policies and backup/undo. Never silently update a key,
  credential reference, trust decision, or route.
- Verify preview/cancel/commit with 100+ rows in the native UI and actual SQLite
  rollback/backup tests. Re-enter credentials using existing local facilities.
  Existing OpenSSH/JSON/RDP UX remains unchanged until this integration. Existing read-only PuTTY/MobaXterm functions are kept as compatibility projections over the same parser; new store code must use the explicit preview/plan.

## Verification

```sh
cargo test --locked -p workspace-core --test migration_import
cargo clippy --locked -p workspace-core --all-targets -- -D warnings
python3 scripts/check-quality.py --architecture-only
```

Synthetic fixtures exercise all supported core formats, nested
inheritance, invalid rows, IPv6 and custom ports, safe path references, command
and secret exclusion, duplicate/route/account identity, 150 rows and reimport
selection, UTF-16, DTD/external-entity rejection, encrypted input, size/node/depth
and warning caps. These tests never use a real host, private key, registry or
credential store. No native GPUI wizard, macOS release bundle or SQLite commit
path is represented as validated by these tests.
