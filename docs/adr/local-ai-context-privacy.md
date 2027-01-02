# Local draft context/privacy boundary (#33, bounded Ollama helper)

**Status:** tested draft-only pure message helpers. No transport/client, model
download, provider invocation, credentials, external adapter, UI, agent tool
execution or conversation persistence is enabled. This is one prerequisite of
the broader #33 context-governance issue, not its full implementation.

**Requirements:** US-028, FR-004/013/014, TC-003/018/019/022,
SEC-T01/02/07/09. Preserve local-first behavior, current reviewed draft
insertion, explicit user context review, strict host trust and no arbitrary
remote execution. #1/#5/#6/#8 remain separate agent-runtime and authorization
work; #32's reviewed pinned Serde dependency is reused without changing the
lockfile, dependencies, entitlements or architecture policy in this slice.

## Endpoint and model selection

The helper now stores only a private numeric `SocketAddr` and a validated
model name. `localhost` is normalized to IPv4 loopback and literal IPv4/IPv6
loopback is supported. There is no DNS resolution of a hostname or user-supplied
URL, no wildcard/nonloopback endpoint, and no zero port or public struct field
bypass. Configuration rejects controls, overlong/ambiguous model names,
explicit cloud naming, URL-like values and known sensitive markers.
Model and reply Debug representations redact the model or response text.

**Loopback is a destination constraint, not proof of private inference.**
[Ollama's official quickstart](https://docs.ollama.com/quickstart) documents
that a locally running server may also access cloud models. A future local-only
controller must verify the selected model is installed/runnable locally, prohibit
automatic downloads, remote/cloud fallback and host/proxy/redirect resolution,
and enforce a network-disabled/qualified local runtime where appropriate.
Reject uncertain destinations rather than silently treating them as private.
Naming filters are conservative hints, not a daemon confinement guarantee.
No request to any endpoint, account or provider was made in this change.

## Single draft message contract

Use the existing `AiRequest` task/context/limits and
`build_draft_payload`/`decode_draft_reply` when a qualified client is
eventually integrated. These methods preserve task-specific validation,
reject unsupported host-search tasks, and only accept the existing exact
inspection allowlist for command drafts. A model text or JSON response is
not an authorization to insert, submit or execute. The original reviewed
draft workflow remains separate.

Compatibility preview helpers still accept/return text for fixtures and
non-executing preview use, but require bounded validated content. They are
not an alternative command-insertion API; the instance parser also correlates
the response model to the selected model (only the implicit `:latest`
spelling may be equivalent) and the typed method revalidates the selected
task and caller limits. A future transport must correlate the reply with
the original request and never parse a different request's response as valid.

- Nonzero limits may only reduce the existing default 16 KiB input / 8 KiB
  decoded output ceilings. JSON wire frame ceiling is 64 KiB. Count UTF-8
  bytes after correct JSON decoding, not escaped wire characters; reject
  rather than silently truncate.
- Structural JSON serialization preserves quotes, backslashes, diacritics
  and safe explanation newline/tab formatting. NUL/CR/terminal escape,
  invisible bidi/control characters, blank output or malformed requests are
  refused. The pre-existing typed `AiResponse` and command policy remains
  stricter for actual insertion.
- The helper refuses untrusted or suspicious context/response containing
  known private-key blocks/key material, common credential/token patterns,
  URL credentials, auth prompts and codes, rather than guessing whether a
  fragment can safely be kept. Errors do not echo source text or raw decoder
  diagnostics. JSON escaping does not bypass the decoded-text checks.
  These are **heuristics** and may both reject harmless text and miss unknown
  secrets; do not claim perfect redaction. The real UI must show which
  host/session/files/log ranges and destinations are selected, allow removing
  them, and omit uncertain sensitive output before submission.
- Read-only metadata/preview input is not a tool permission and no output
  can trigger provider or remote operations. Do not log raw prompts, replies,
  hidden traces, identifiers or credential values.
- One nonstreaming terminal JSON object is required, with a model, response
  text and true completion flag; missing/duplicate/wrong-type keys, nested or
  positional substitution, incomplete/error/trailing frames, unsupported
  metadata and non-stop completion reasons fail closed. Accept only the
  reviewed subset of fields; unrecognized API versions remain unqualified
  until their schemas are tested.
- The future request asks for disabled streaming, thinking and logprobs,
  and a separate maximum of 2,048 predicted output tokens
  (`options.num_predict`). The reply's optional reported prompt/cache/output
  counters remain optional and are never inferred from bytes, assigned a
  price or represented as billed totals. A provider reporting an output
  count above the requested ceiling or inconsistent prompt/cache counts is
  not accepted. A provider may ignore an option or omit usage; actual
  inference/time/token enforcement requires tests against its qualified
  implementation.
- Legacy context token arrays are bounded to 4,096 unsigned identifiers and
  discarded during decoding, without building a history vector or passing
  it back in the next request. Nonempty hidden thinking output and
  unrequested logprobs are rejected. There is no local conversation data
  store/checkpoint/resume, and no raw output logging. A future transport
  must enforce frame limits *before* buffering/read, request deadlines and
  cancellation, and keep only appropriate scoped context with explicit
  retention/deletion controls.

The response subset and generation option are based on the official
[generate API](https://docs.ollama.com/api/generate) and
[Modelfile parameter reference](https://docs.ollama.com/modelfile), checked
on 2027-01-02. No assumption of universal Ollama version compatibility or
cloud privacy is made.

## Verification and what remains

Run `cargo test --locked -p workspace-core --test ollama_policy` and the
existing `ai_policy` tests. Fixtures cover literal loopback, config privacy,
model-name limits, semantic JSON/Unicode/escape decoding, duplicate and
malformed frames, model mismatch, separate wire/decoded/budget limits,
synthetic key/token/URL/auth-prompt canaries, unsupported metadata and
optional reported usage, and typed command admission. Compile-fail documentation
tests the private endpoint fields. No actual network, model, file, remote
server, account, credential store, process or native UI was used by the new
fixture.

**Remaining #33 work:** deterministic two-host/session context selection with
provenance and zero leakage, user preview/removal before model destination
disclosure, actual provider selection/consent and network-disabled workflow,
cross-turn context budget/checkpoint and secure delete, provider request
cancellation/reaping and real token usage tests. The synthetic helper fixes
the narrow framing/validation defects without claiming those larger acceptance
criteria. Native desktop, adapter and provider qualification are unchanged.

In scope: `workspace-core/src/ai.rs` module extraction/reexport,
`ai/ollama.rs`, `workspace-core/tests/ollama_policy.rs`, this ADR.
