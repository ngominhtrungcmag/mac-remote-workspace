# Migration preview foundation (#19)

Status: **native Home inventory preview and restricted, add-only commit path implemented; native visual/hardware smoke and account-aware migration remain open**. FR-014 / UJ-05 / BR-08; test scope TC-012.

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

## Native Home inventory integration

Use Home → More → **Import from another client…** and select an explicit
export file. A background task bounds the file read and opens the inventory
read-only. The preview shows format, each candidate's protocol, endpoint,
account/route/group metadata, and field-level warning summaries/full tooltip details.
The row list is virtualized; selection includes only safe, non-duplicate rows.
Users can clear or adjust selection and must explicitly choose the target
environment before the Add action. Cancellation invalidates pending preview
results without writing the database; no connection is opened.

The current host schema stores metadata and optional ProxyJump routes, but
not durable account/domain identities. Rows with a specified account/domain
or a private-key path reference are visible **but blocked from Add** rather
than silently losing those fields. Account-unspecified hosts are added
unconfigured for later review. Group paths are encoded as one flat folder
tag only when that representation is unambiguous; hierarchy is not claimed.
Explicit validated ProxyJump route metadata is retained; trust decisions and
credentials are never imported. Existing records are conservatively treated
as potential duplicates when their account cannot be compared, and the
wizard has no overwrite or blind merge action.

The Add operation checks the **complete selected-file preview inventory
snapshot inside the existing immediate SQLite transaction**, so any concurrent
inventory edit (including an endpoint inserted under a different record ID)
causes the entire batch to be rejected for re-preview. Exact canonical route
identity is used for selected rows; ambiguity is skipped rather than guessed.
Existing OpenSSH/JSON/RDP entry points retain their prior behavior.

## Still required for full issue acceptance

- Account-aware integration (#9) and safe review/relink for imported private
  key references; represent all supported account/domain/route identities
  before enabling Add on those rows.
- Explicit, reviewed metadata merge/copy and backup/undo path. The current
  wizard supports transactional add/skip only, never overwrite.
- Native UI run, accessibility and visual checks with 100+ rows on macOS;
  verify explicit file picker and keyboard interactions. No native screenshot
  or release bundle was produced for this change.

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


Desktop adapter verification uses the real store and migration modules with
private temporary SQLite databases; fixtures cover file-read bounds, read-only
preview/cancel, unsafe account/key/domain rows, nested RDP groups, explicit
environment and routes, 142-row selection/reimport (including distinct
case-sensitive jump users), and a concurrent same-endpoint/different-ID change
that rolls back the whole batch. A lightweight module harness can run these
tests without linking GPUI; that is not a native visual acceptance test.
