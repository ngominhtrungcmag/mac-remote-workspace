# Read-only MCP message policy helper (#32)

The current `workspace_core::mcp` is an **unlaunched, in-memory message
helper**, not a supported external MCP server, stdio service, HTTP listener
or live tool interface. It receives a synthetic or caller-supplied metadata
snapshot and explicit host-policy set; it does not read inventory, credentials,
terminal content, remote machines, session state or tunnel state. No transport
or executable entry point is added.

## Bounded contract

- JSON-RPC 2.0 single-object requests, typed version/method/ID, exact integer,
  string or explicit null IDs; absent ID is a notification and gets no response.
  Batches, fractional/boolean/array/object IDs and unknown envelope fields are
  rejected. Strings are losslessly decoded/escaped, not substring-matched.
- Supported narrow initialize subset: protocol 2024-11-05, empty capabilities,
  client name/version. `tools/list` accepts absent or empty object parameters;
  `tools/call` requires a name and arguments object. Each read tool has a
  strict object schema with no additional fields. Unknown/duplicated fields,
  positional arrays, malformed/trailing input and misplaced nested fields
  cannot authorize a call. This subset is not an interoperability certification.
- 64 KiB request and serialized response bounds, 256-byte ID strings,
  100-host list ceiling and 512-byte metadata name/hostname limit. Oversized
  or ambiguous authorized inventory produces an error, not silent partial results.
  Error replies do not echo raw input.
- Default deny, case-sensitive exact IDs, Production denied unless explicitly
  enabled in the existing policy and individually allowlisted. Duplicate host
  IDs fail closed; missing and denied lookups share a generic error.
- `list_hosts` only serializes the five fields in the provided
  `McpHostSummary` (ID, label, endpoint, port, environment).
  MCP text content is serialized as inner JSON, then encoded as an outer JSON
  string. `host_diagnostics` and `tunnel_list` only return authorized host
  ID and an explicit unavailable status; no invented ready/live state.
- Command and write tools are never listed and existing explicit denials
  remain; unknown tool names fail closed.

The already locked serde and serde_json versions previously used by the
desktop are now directly reviewed in core for this parser only. serde's derive
and serde_json's raw_value feature allow typed, duplicate-detecting
method-specific parsing without first converting requests to a last-key-wins
JSON map; raw values are decoded into strict object schemas. No extra package
version, process, network or native privileges are added. The architecture
guardrail accepts only these exact reviewed features; the mutation test rejects
enabling unbounded_depth.

## Verification

```sh
cargo test --locked -p workspace-core --test mcp_policy
python3 scripts/check-quality.py --architecture-only
```

Tests use synthetic fixtures and parse both the outer result and the inner
text JSON, exercise escaping/Unicode, malformed or duplicate fields,
array-shaped objects, exact ID semantics/notifications, default/Production
deny, ambiguous scope, size and count limits, and write/exec denial.
No actual host or tool operation runs.

Outstanding #32 acceptance: shared authorization/approval broker, external
stdio integration, revocation, authenticated optional loopback transport and
cancellable background jobs, per-call user trust and credential/redaction
boundaries, and actual client/native tests. Do not label the helper as an MCP
server available to users.
