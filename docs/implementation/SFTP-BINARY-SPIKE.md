# Structured SFTP feasibility: v3 response codec (#12)

Decision: **GO for a bounded protocol feasibility slice; NO-GO for replacing
the current batch adapter or enabling a production transport.** The accepted
product remains the Rust/GPUI system OpenSSH adapter. No backend selection,
network/process, SSH authentication, credentials, remote file operation,
dependency or packaging change is made.

Scope: US-011/013, FR-009–011, TC-004–010, SEC-T03–05/08.
The older [binary SFTP ADR](../adr/binary-sftp-transport.md) discusses historical
Swift candidates. The active Rust workspace has no need for another SSH stack
for this codec prototype. Use the v3 framing and attribute layout from the
[archived IETF working draft](https://datatracker.ietf.org/doc/html/draft-ietf-secsh-filexfer-02)
as implementation reference, not a published RFC or proof of interoperability.

## Source comparison and identity

The actual current `workspace_core::sftp::parse_listing` parses terminal-style
eight-column text, decodes printed octal escapes, optionally removes the
directory prefix and identifies a row by reconstructed UTF-8 name/path.
Its duplicate-name protection clears paths for two rows that decode to the
same name. Batch operations reject glob metacharacters, literal backslashes
and control characters. Existing tests prove ordinary Unicode/spacing and
some unsafe rows are handled, but they cannot recover raw byte identity from
ambiguous text.

For example, an isolated printed `\303\251` and an escaped rendering of
UTF-8 `é` are indistinguishable to the text parser: the reconstructed path
can be `/fixture/é`. If both decoded rows occur, the current duplicate
mitigation disables both. A synthetic parser input does not prove a live
server actually emitted one spelling rather than the other. Disabling all
octal-looking rows would also change currently supported escaped Unicode;
the production adapter is deliberately not modified by this spike.

The pure `workspace_core::sftp_binary` module instead decodes a single v3
response frame, expected request ID and expected response type:

| Wire response | Prototype behavior |
| --- | --- |
| NAME (READDIR only) | Length-delimited filename bytes, structured attrs, ignores untrusted longname; skips dot pseudo-entries, rejects duplicate/invalid component bytes. |
| ATTRS | Optional size/uid/gid/mode/time, file kind from POSIX mode (including symlink), unknown kind if absent; bounded vendor extension pairs ignored. |
| STATUS | Typed EOF, permission denied, no such file, failure, unsupported and unknown error codes; no arbitrary server message is returned/logged. Data-bearing requests cannot accept generic OK as success. |

- Raw name bytes distinguish composed/decomposed Unicode, literal backslashes,
  octal-looking spellings, quotes, spaces, leading dashes and glob characters.
  No pattern, shell quoting, Unicode normalization or server longname parse
  is performed. A future binary request encoder must use these exact bytes.
- Non-UTF-8 names and control/invisible-format names retain raw identity and
  safe escaped display text; the current UI conversion explicitly rejects
  them rather than lossy replacement. Escaped display is never an operation
  identifier. These names are not claimed as actionable in the shipped app.
- The lexical directory join accepts a bounded absolute path and one validated
  component (no empty/dot/dot-dot/slash/NUL). It is not remote canonicalization
  or proof against symlink escapes. Symlinks are identified by mode, never
  followed by this prototype.
- Bounds: 1 MiB declared packet, 4,096 entries, 4,096-byte names/paths,
  16 KiB discarded longname, 4 KiB discarded status strings, 32 vendor
  attribute pairs and 64 KiB extension strings. Oversized, truncated,
  concatenated/trailing, wrong-ID, wrong-type, unknown attr flags, invalid
  component or duplicate identities fail closed; no output on partial
  decode. Limits are conservative and tunable after real server tests.
  Deduplication across *multiple* READDIR replies remains a session
  responsibility. REALPATH/READLINK NAME variants are not supported.

## Reproduce synthetic checks and parser-only comparison

```sh
cargo test --locked -p workspace-core --test sftp_binary_policy
cargo test --release --locked -p workspace-core --test sftp_binary_policy \
  compare_batch_and_binary_parser_synthetic_throughput -- --ignored --nocapture
```

The fixtures do not open a server or execute a command. The ordinary
benchmark generates the same 1,000 unique Unicode/space filenames and sizes
for both current listing parser and v3 frame decoder, asserts the common
rows match, and compares CPU-only elapsed time over 300 parses of each.
It excludes SSH startup, network, file read/write and UI cost; the binary
fixture carries extra fields and intentionally synthetic longnames, so
encoded byte sizes are not server bandwidth measurements. One actual
Linux x86_64 optimized run (300,000 decoded rows per parser) produced
198.745 ms for the 63,000-byte synthetic batch listing and 32.932 ms for
the 92,013-byte synthetic binary packet, with matching ordinary names and
sizes. This is a single local CPU comparison with different result models,
not measured network throughput, macOS performance or a product speedup.
No performance budget or superiority claim follows from one run.

## Migration conditions (not implemented/tested)

1. Negotiate exactly v3 using the fixed system OpenSSH subsystem within the
   current verified host/account/route boundary. No arbitrary command or
   fallback on trust error. Preserve agent/key/one-shot authentication,
   signed platform constraints and per-hop verification; no second SSH
   dependency, no vendored binary or extra license obligations in this spike.
2. Add bounded packet streaming, request IDs/in-flight table, deadlines,
   backpressure, capability/version negotiation, opaque handles and one
   terminal state on cancellation; prove teardown and no orphan processes.
3. On a separately authorized disposable SSH fixture, compare both backends
   across byte-valid/unrepresentable names, symlinks and permissions. Require
   exact selection identity across pages, canonical server path boundaries,
   no unexpected writes through links, and safe action refusal.
4. Reuse the existing staged-transfer/cancel and conflict-review invariants;
   validate SHA-256 round-trips, interrupted transfer preservation, remote
   rename/collision semantics and no silent fallback to batch on ambiguous
   or unsupported names. Use only an already supported/explicitly selected
   legacy path when an operator chooses fallback.
5. Benchmark end-to-end on actual disposable servers and supported macOS
   architectures/OS versions, audit architecture/dependencies/third-party
   notices, and update capability docs before exposing the new backend.

The structured codec improves the feasible representation boundary, not
the full transport. No SSH fixture/session or actual transfer ran here.
Keep #12 open until the selected binary transport and equivalent semantics
are demonstrated; shipping remains NO-GO.
