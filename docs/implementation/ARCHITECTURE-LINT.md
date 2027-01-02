# Executable architecture guardrails (Rust / GPUI)

Issue [#41](https://github.com/ngominhtrungcmag/remote-workspace/issues/41), aligned to US-005/006/007/009/010/013/016/020/021/022, FR-004/006/007/008/011/013/017/019/021/022/028, TC-003/004/005/007/015/018/020/022 and SEC-T01/02/03/04/05/06/08/09/10. Scope: workspace manifests, reviewed Rust FFI and draft scope, quality scripts/tests, checked-in entitlements and CI/docs. Out of scope: new agent runtime/protocols, native signing/distribution, GUI visuals or credential/SSH transport redesign. Inspired by Lauren Tan's [AI Engineer talk](https://ai.engineer/code/2026/talks/lauren-tan) and [pstack](https://github.com/cursor/plugins/blob/main/pstack/README.md): capture repeated review corrections as types, verification or executable rules instead of a growing list of prose warnings.

The active Cargo workspace is Rust/GPUI (ADR-010). This is not a Tauri or SwiftUI renderer linting solution.

## Run the quality gate

From the root with stable Rust, Rustfmt/Clippy and Python 3.11+ (standard library only):

```sh
python3 scripts/check-quality.py
# Fast static check: Cargo metadata and dependency-free Rust policy fixtures, no dependency builds
python3 scripts/check-quality.py --architecture-only
# Include the existing disposable loopback OpenSSH/SFTP fixture
python3 scripts/check-quality.py --native-ssh
```

On Windows use python; the native SSH option requires macOS/Linux and the fixture prerequisites. The full command runs the architecture fixtures, Cargo formatting, locked workspace check, Clippy (warnings denied) and workspace tests. CI runs the fast stage plus those same existing checks; tagged releases reuse the CI workflow. Existing CI native loopback and packaged GUI/RDP verification remain separate and are not waived.

## Rules and remediation

| Rule | Boundary and correct remediation |
|---|---|
| Cargo direct graph + reviewed dependencies | Read actual locked Cargo metadata (no dependency compilation). Desktop depends on core; core never depends on GPUI/desktop/helper or a new remote/tool transport by accident; rdp-helper is an independent process, not a library that can access inventory or credentials. Names resolve despite workspace inheritance or aliases; validate target, normal/dev/build kind, direct features, local dependency path and registry source. Route new behavior through the reviewed service and typed wire interfaces. |
| Compiler-level unsafe_code denial | Every crate/target inherits the Cargo workspace unsafe_code deny rule. Rustc, not a keyword grep, detects unreviewed FFI/unsafe operations. Move necessary OS interaction to the existing narrow native boundary with a documented safety contract and evidence; do not turn off the lint. Desktop credential save already uses the safe zeroize library. |
| Reviewed lint exceptions | A lexical attribute checker ignores Rust comments/string literals and checks known lowering/suppression attributes (including nested cfg_attr). Only the explicit reviewed exceptions with reasons and anchors can lower unsafe lint; broad warnings/Clippy suppressions are blocked. The compiler still owns the actual unsafe restriction. |
| Hardened-runtime entitlements | Parse the signing plist files; require no generic hardened-runtime exceptions, and only the existing audio-input entitlement for explicitly consented RDP microphone use. Review any new entitlement, signing path, or helper boundary; never broaden privileges to fix a connection. |

Reviewed FFI scope: core OpenSSH/SFTP/tunnel process lifecycle, PTY and serial devices, existing Keychain adapter and its existing macOS unsafe-op allowance, signed on-device helper process I/O; helper live entry-point; desktop pasteboard bridge, main-thread PDF review and updater bridge; test-only terminal-load resource/PID helpers and replay child reaping. These are named in the policy with exact scope, not a global unsafe allow. A change within an already-approved FFI module still requires human safety review and behavior tests.

## Behavioral security evidence: what is implemented today

The current AI implementation is **draft-only**, not the future agent broker.

- Core AI policy tests cover redaction, bounded/typed requests, prompt injection treated as data, unavailable provider, output validation and no execution authority. Editing or failed confirmation invalidates the old review and Production requires its stronger confirmation.
- Desktop draft insertion now uses an explicit scope equality test: session ID (not a matching host label), target/environment and displayed revision; missing scope, cross-tab, stale terminal output or an identity change is rejected. Existing tests cover Production confirmation, cancellation/invalidated work and stripping Enter from inserted bytes.
- Existing SSH/transport tests cover strict managed pins, trust before authentication, key mismatch, stale or foreign approvals, each ProxyJump hop, fixed executable/argv and the password FIFO. Existing RDP trust fixtures cover peer/attempt change and pending authentication. The reviewed native dispositions remain in the Rust tests and disposable OpenSSH fixture, not brittle string heuristics.

**Pending future broker gate:** Issues #1, #5–#8 introduce delegated operations only after typed host/account/route scoping, trust and explicit approval are implemented. Before exposing new agent tools, add executable tests proving an unauthorized host/account/route cannot be used, changed key blocks auth, stale approval cannot mutate, and a cross-tab/cross-task write is denied. These broker tests are not present and are not reported as green today. This lint does not implement MCP, automatic commands, remote provider networking, direct agent-to-PTY/credential authority or production writes.

## When a rule fails

The diagnostics identify the manifest dependency or source location and the boundary to use. Do not patch around a warning by adding inline allowances or a more permissive entitlement. Explain the user-visible need and trust implications; change the typed interface first when possible. If a policy update is necessary, keep it explicit with the narrowest possible location, a positive test for the supported case and a failing regression fixture for the forbidden case. Ask for intentional review of new authority. The architecture fixtures mutate metadata and synthetic configs/attributes; the unsafe-lint compiler fixture only emits metadata, never executes unsafe code. The real, dependency-free desktop draft-scope module is also compiled and run independently of GPUI by the fast gate.

These guardrails are not a sandbox or proof against malicious source changes, dynamically generated code, transitive dependency behavior, native C/ObjC correctness, or arbitrary access to Rust internals. They check the known direct Cargo graph, compiler policy, reviewed attributes and checked-in entitlement files. They do not prove actual signing, notarization, remote-server trust or production-safe execution. Keep the real typed state, negative security tests, disposable servers and native evidence as release acceptance gates.

## Local evidence for #41

Linux development: fast architecture gate and 13 Python/compiler regression fixtures passed, including the actual dependency-free desktop scope test. Cargo metadata and formatting passed; targeted workspace-core Clippy all-targets passed with warnings denied, 30 AI policy tests, 7 trust tests, 7 tunnel tests and 9 SSH unit tests passed (loopback tests excluded). The full desktop/rdp-helper Cargo build, native GPUI UI interaction, real disposable SSH/SFTP server, macOS/Windows native FFI and signing/notarization were not run for this change; CI must establish their available coverage. No production connections or commands were made.


## Explicit migration preview dependency (#19)

The narrowly reviewed direct dependency is `workspace-core -> roxmltree =0.21.1`
(normal dependency, default features, all targets, locked registry). The same
version was already in Cargo.lock transitively. Using the existing parser
is preferable to implementing XML tokenization and entity expansion locally.
The preview disables DTDs, does not configure an entity resolver, bounds source
bytes and XML node/group counts, and discards credentials and trust fields.
No file or process access is granted. The graph fixture checks that the edge is
accepted only at the reviewed owner, kind and feature shape. The core tests
cover internal/external DTD rejection and encrypted/oversized documents. See
[Migration preview foundation](IMPORT-PREVIEW.md) for current integration limits.
