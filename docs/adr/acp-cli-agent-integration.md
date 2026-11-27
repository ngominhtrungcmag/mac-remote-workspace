# ADR: Supervised ACP CLI agents and read-only MCP diagnostics

**Status:** Proposed; implementation blocked on the security and compatibility gates below.  
**Date:** 2026-11-25 (Asia/Ho_Chi_Minh, UTC+07:00).  
**Scope:** Tier 3 research only; this file and `rdp-interop-and-rdpkit-eval.md` are the only outputs of this spike. No production transport, dependency, settings, or executable changes.

## Context and decision

Extend the optional explanation/drafting direction in US-028 with a typed AppCore ACP client, behind an explicit opt-in. ACP connects MRW to a local agent process; MCP connects that agent to narrowly scoped diagnostic tools. Neither protocol grants execution authority. Preserve SEC-T01/02/03/08/09, TC-018/019/021/022 and the existing `CommandSnippetSendGate` pattern. US-028 covers draft-only intent, not an existing approval of unrestricted Tier 3 agents.

Use a pinned, tested ACP v1 JSON-RPC 2.0 stdio baseline initially; reject incompatible versions and unnegotiated extensions. The current protocol site also exposes a v2 preview, so do not assume latest means stable. Send UTF-8 JSON messages separated by LF, one message per line; JSON string newlines must be escaped. This is not LSP Content-Length framing. Keep stderr separate from protocol stdout. [ACP transports](https://agentclientprotocol.com/protocol/v1/transports), [protocol overview](https://agentclientprotocol.com/protocol/overview).

## CLI compatibility

| User-installed agent | ACP entry point to evaluate | Qualification |
|---|---|---|
| Claude (`claude`) | `claude-agent-acp`, package `@agentclientprotocol/claude-agent-acp` | Adapter uses Claude Agent SDK; a plain `claude` process is not an ACP endpoint. Validate exact adapter/CLI pair. |
| Codex (`codex`) | `codex-acp`, package `@agentclientprotocol/codex-acp` | Current adapter translates ACP to Codex App Server. Legacy `@zed-industries/codex-acp` points to this replacement. Codex App Server JSON-RPC itself is not ACP. |
| Gemini (`gemini`) | `gemini --acp` | Native documented ACP mode; test exact installed version and negotiated schema. |

Sources: [Claude adapter](https://github.com/agentclientprotocol/claude-agent-acp), [current Codex adapter](https://github.com/agentclientprotocol/codex-acp), [legacy Codex migration notice](https://github.com/zed-industries/codex-acp), [Gemini ACP mode](https://geminicli.com/docs/cli/acp-mode/). These establish integration paths, not tested MRW compatibility. No agent was launched or authenticated in this spike.

Resolve an explicitly selected executable to an absolute path, verify its identity/version and adapter dependencies, and launch with typed arguments through `Process`, never a shell or runtime `npx` download. Package managers and login remain user-managed. Pin source revisions and audit licenses, executable provenance, transitive packages and provider terms before distribution (SEC-T08); adapter licensing does not license the provider service.

## Lifecycle and limits

An AppCore service owns one process tree per assistant session. Start with an isolated scratch working directory and a minimal environment: no inherited SSH agent socket, cloud tokens, MRW database paths, or Keychain material. Do not read provider credential files. Use provider-managed authentication only after its storage/logging behavior passes the privacy gate; MRW must not inject keys through argv, environment or temporary configuration.

Sequence: `initialize` and negotiate capabilities → authenticate only when required and explicitly initiated → `session/new` with approved MCP configuration → `session/prompt` → consume `session/update` and permission requests → finish or cancel. Do not implement session load/replay or background goals initially. Proposed bounds: 1 MiB per message, 8 MiB queued updates, one active prompt per session, 10-second initialization deadline. On overflow, malformed JSON, unknown response ID or incompatible schema, fail visibly and close the session. These are proposed product limits, not protocol guarantees.

Use `session/cancel` on stop; cancel pending approvals, revoke tool grants, then terminate and reap descendants after a bounded grace period (proposed 2 seconds). Quit uses the existing `AppLifecycle` cleanup/confirmation path. EOF, crashes, authentication failure and unavailable executable have explicit UI states; never silently switch providers or resend a prompt that may already have caused a tool call.

## Human approval and terminal drafts

1. Before sending context, show the selected provider, target host/environment, redacted payload, and cloud disclosure. A local CLI may send everything to a cloud service. Apply PRODUCTION local/on-device default and explicit warning override; the CLI route cannot bypass it.
2. A multi-step plan is a preview, not consent to its steps. Each permitted diagnostic action needs an approval bound to agent session, tool, exact validated arguments, target and expiry. Changed arguments, replay or target changes invalidate it. No remembered allow-all or auto-edit mode.
3. Handle `session/request_permission` with approve-once/reject-once only for allowed diagnostics. Deny shell execution, edits, arbitrary network access, terminal creation, trust changes, credential lookup and unrecognized requests even when a model labels them safe. A tool-call notification is reporting, not authorization. [ACP tool calls and permissions](https://agentclientprotocol.com/protocol/v1/tool-calls).
4. Commands remain editable drafts in the panel. Explicit insertion uses the shared insertion gate, binds the selected connected PTY and current shell prompt, rejects CR/LF and ANSI/control sequences, and never sends Enter. If prompt state cannot be established or a foreground program is active, retain the draft in the panel. Approval of an AI plan never authorizes SSH execution; the human separately submits terminal input.

ACP client capabilities cannot constrain tools an agent executes internally. Disable filesystem/terminal client capabilities and inherited MCP/plugins/hooks, but do not mistake that for OS isolation. A provider with built-in shell/network tools that bypass these gates is unsupported until enforceable confinement is demonstrated. Prompt instructions or read-only mode labels alone are insufficient.

## Read-only MCP surface

Expose only an MRW-owned local MCP endpoint, bound to the child lifetime. Prefer private inherited IPC/stdio; MCP-over-ACP is an optional extension, not an assumed baseline. Do not accept arbitrary MCP command strings, user-supplied server launch configurations, remote MCP endpoints, tools from workspace configuration, or automatic discovery.

| Proposed typed tool | Result | Boundary |
|---|---|---|
| `diagnostics.session_status(session_id)` | Sanitized existing connection state and error category | Owned session only; no transcript, username, paths, secrets or arbitrary logs |
| `diagnostics.resolve_host(host_id)` | Bounded DNS status/address summary | Approved inventory host; disclose resolver query; no arbitrary hostname |
| `diagnostics.check_tcp(host_id, port)` | TCP reachability and elapsed time; no application payload | One approved host/port; no ranges, banners, authentication, shell, proxy or tunnels |

Implement DNS/TCP with typed platform networking, off the main actor. Proposed bounds: one in-flight network check, 5 seconds each, 4 KiB sanitized result, 10 checks per minute per session. Validate IDs, port 1–65535 and current inventory ownership at service entry. Bind the grant to the approved resolved address set; fail and re-approve if DNS changes, avoiding a re-resolution bypass. Block loopback, link-local and metadata endpoints by default; approved private LAN targets are allowed only for the selected inventory record. No broad scans. A failed check grants no retry authorization.

Tool listing, permission presentation and actual service dispatch must share the same allowlist. An MCP `readOnlyHint` is metadata, not an access-control boundary. Denial, timeout or cancellation yields a typed sanitized error; no fallback shell tool. Diagnostic results are untrusted context, never instructions. [MCP tools specification](https://modelcontextprotocol.io/specification/2025-06-18/server/tools).

## Privacy gates and acceptance

MRW holds conversation and protocol payloads in RAM only; no transcript in SQLite, logs, exports, analytics or crash attachments. Disable raw stderr/protocol logging; record only redacted lifecycle metadata. External CLIs may persist histories, emit telemetry or read global configuration independently: capability negotiation cannot prevent this. Qualify each version in disposable accounts with canary secrets and filesystem/network tracing; a provider that cannot suppress local history and uncontrolled hooks remains disabled. Provider-side retention must be disclosed separately; no zero-retention claim is made.

The Claude adapter README specifically warns that a custom Claude executable path can put MCP environment/headers on the command line. Never send MCP secrets; reject configurations requiring that route. Do not copy upstream API-key environment examples into MRW.

Required evidence before enabling any provider:

- Pin agent/adapter versions and test the handshake, auth-required state, interleaved notifications, unsupported method/version, invalid/oversized frame and stdout contamination using fake agents, then a disposable real-agent smoke test with explicit authorized credentials.
- Test cancel/quit/crash during permission wait and network checks; verify no process, file descriptor, grant or draft insertion survives teardown.
- Negative tests: approval replay, changed target/arguments, deny-once, prompt injection, hidden shell tool, non-shell PTY, newline/escape draft, malicious MCP config, DNS rebinding, disallowed destination and rate/size limit.
- Verify no secrets/transcripts in argv, environment, disk caches/history, SQLite, exports or logs; show preview and PRODUCTION override behavior with canaries. Re-run after adapter/CLI upgrades.
- Human review accepts threat model, accessibility/keyboard approval flow, license audit and confinement evidence. Failure keeps Tier 3 off; existing local drafting remains available.

## Alternatives and research record

Reject parsing human CLI terminal output, ad hoc per-provider stream formats, unrestricted MCP, autonomous SSH and shell-based process launch. ACP reduces protocol glue but adds adapter supply-chain and external-process privacy risks; keeping Tier 3 optional is cheaper and safer than weakening invariants.

Research commands: `cat Package.swift`; `sed -n '1,140p' docs/09-security.md`; `rg -n 'US-028|FoundationModel' docs/12-roadmap-backlog.md docs/05-architecture.md`; inspected `CommandSnippets.swift`, AppLifecycle and the shared plan. Web research on 2026-11-25 used the primary links above; upstream main branches are mutable, not pinned qualification artifacts. No production endpoint, credential store, build or runtime agent test was accessed.
