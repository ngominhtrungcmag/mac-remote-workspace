# ADR: RDP interoperability and RDPKit evaluation

**Status:** Proposed evaluation; retain current FreeRDP helper. No replacement approved.  
**Date:** 2026-11-25 (Asia/Ho_Chi_Minh, UTC+07:00).  
**Scope:** This ADR only; no production sources, tests, dependencies or build files changed. Related output: `acp-cli-agent-integration.md`.

## Context and decision

FR-021, US-021/US-030 and roadmap Gate G5 require keyboard, clipboard, HiDPI and TLS/NLA compatibility evidence before a V2.0 commitment. ADR-011 (`embedded-rdp-freerdp.md`) remains the transport baseline. Evaluate RDPKit behind the existing typed `RdpSessionTransport` boundary in a future disposable spike; preserve the external launcher fallback (FR-016, TC-014). Reuse workflow ideas only until exact revisions and licenses are audited.

Do not equate engine features with behavior verified in MRW. The implementation playbook explicitly lacks disposable Windows evidence. Its FreeRDP version text also trails the current build script. This ADR records source inspection, not a successful server connection or performance benchmark.

## Evidence and comparison

| Dimension | MRW CFreeRDP today | QuadRDP reference | RDPKit candidate |
|---|---|---|---|
| Role | Vendored FreeRDP binary target plus Swift transport, per-session helper, native Metal view | Brief describes a FreeRDP multi-window application; canonical upstream not established | Swift RDP library with AppKit integration |
| Build complexity | CMake/Clang, static FreeRDP + OpenSSL, architecture merge and xcframework generation; helper bundling/signing | Cannot establish its build/dependency graph or compare quantitatively | SPM integration; SwiftNIO and NIOSSL dependencies remain; replacing the C engine does not remove native TLS dependencies |
| Footprint | `du -sk vendor/FreeRDP.xcframework` returned **35064 KiB allocated** (~34.24 MiB) | Unmeasured | Unmeasured; cannot promise smaller binary from language choice |
| Graphics | FreeRDP script enables Apple VideoToolbox; `RdpMetalRenderer` presents frames. IPC currently copies frame bytes over socketpair | Unverified | Upstream describes Metal/VideoToolbox H.264 and AVC444 composition; hardware-path and copy-count claims need local measurement |
| Retina | Existing display scale/resize messages and `RdpDisplayControl`; final visual/mixed-screen behavior unverified | Unverified | Native presentation is promising; points/pixels, DPI negotiation and mixed-screen behavior unverified in MRW |
| Keyboard | `RdpKeyboardInput` + `RdpScancodeMapper`; Command shortcut translation and modifier state | Unverified | `RDPKitAppKit` offers input view and Mac keyboard-layout selection; parity with MRW shortcuts/IME unverified |
| Clipboard | Existing cliprdr bridge, focused-session gating and file channel | Unverified | Clipboard callbacks documented; text/file/focus-policy compatibility needs inspection and server tests |
| Isolation | C engine in `RdpSessionHelper`; main app receives typed events | Multi-window isolation cannot be inferred without code | Library API does not establish a process boundary; keep helper separation during evaluation |
| License | Audit pinned FreeRDP/OpenSSL and all bundled code/notices before shipping | Unknown: no reuse approval | Upstream RDPKit LICENSE is MIT; audit resolved dependencies and codec/patent distribution implications separately |

Primary sources: [RDPKit README](https://github.com/steelbrain/RDPKit), [RDPKit manifest](https://github.com/steelbrain/RDPKit/blob/main/Package.swift), [RDPKit license](https://github.com/steelbrain/RDPKit/blob/main/LICENSE), [FreeRDP upstream](https://github.com/FreeRDP/FreeRDP). RDPKit's manifest declares Swift tools 6.0, macOS 13 and NIO/NIOSSL packages; this fits MRW's declared macOS 14 baseline on paper, not proof of a clean build. Do not port README credential environment or transcript-recording examples: MRW requires Keychain/in-memory credential delivery and no transcript persistence.

### Current MRW facts

`Package.swift` declares Swift tools 6.0, macOS 14, a local `CFreeRDP` xcframework and `RdpSessionHelper`. `scripts/build-freerdp-macos.sh` pins FreeRDP **3.33.1** and OpenSSL **3.4.1**, defaults to arm64 + x86_64, enables VideoToolbox, and combines static libraries. This records configured versions, not binary provenance or a vulnerability clearance. A future build must verify source hashes, advisories and actual archive identity.

`RdpHelperProtocol.swift` explicitly documents socket-copied frames rather than IOSurface. `RdpHelperProcess.swift` creates socketpair IPC, a private temporary clipboard directory and trust-decision messages. `NativeRdpSessionTransport.swift` exposes a certificate-verification state and `RdpInputPolicy` interactive/view-only gates. These are reusable safety boundaries; Swift-only protocol code would still parse hostile network data and needs isolation and bounds.

`RdpSessionWindowRegistry.swift` already owns entries per window, reconnect tasks and lifecycle registration. Start a multi-window evaluation there conceptually, rather than introducing a second session registry. Copy no external session implementation without review.

### QuadRDP provenance gap

Exact web searches `"QuadRDP" github` and `QuadRDP macOS FreeRDP` did not establish a canonical primary repository. Therefore the requested comparison cannot substantiate QuadRDP's engine version, license, multi-window implementation, binary size, Retina or input behavior. Manager-6 approved documenting it as an unverified community reference with a blocked provenance gate. Treat it only as a named research lead, not evidence that FreeRDP integration is validated. Block code reuse and any parity claim until a canonical URL and immutable revision are supplied.

Once identified, inspect whether it uses a unique protocol context/helper per window, routes clipboard only to the focused active window, releases pressed modifiers on focus loss, scopes reconnect/backoff per session, and tears down helpers on window close/quit. Compare those facts to MRW's registry. A multi-window UI alone does not establish safe session isolation.

## V2.0 feasibility gates

These are proposed acceptance criteria, not results. Keep the current transport until each gate is reviewed; no V2.0 date follows from this document.

1. **Provenance/build:** Pin candidate commits and transitive dependencies; audit licenses/notices and advisories. Record Xcode/Swift/macOS, hardware and exact build commands. Build arm64 and x86_64 on the supported macOS baseline. Compare clean build time, archive logical bytes, allocated size, stripped helper and installed signed app size with identical architectures/configuration. Fail on missing required architecture, unreviewed native dependency or signing failure.
2. **Trust before credentials:** In disposable Windows fixtures, test unknown certificate accept/reject, pinned match/mismatch, CA-valid path, expired certificate and server redirection. Instrument authentication to prove no credential reaches an unapproved target; every redirected host gets independent trust. Test TLS/NLA failure without downgrade or secret-bearing error output. Existing README flags CA-validated credential delivery as deferred: resolve and prove it before parity approval. Apply SEC-T01/02/06/08 and TC-018.
3. **Interop:** Record Windows client/server OS builds and policies; include at least Windows 11, Windows Server 2022/2025 and xrdp if claimed supported. Exercise TLS/NLA, reconnect, logoff, server denial and legacy bitmap/H.264 negotiation. Unsupported modes fail visibly rather than silently weakening security. No production servers.
4. **Display:** Test 1x/2x screens, Retina-to-external moves, 100/150/200% server scaling, window resize/fullscreen and display-channel refusal. Verify crisp text, cursor hotspot and pointer coordinates against screenshots at each setting. Multi-display is a separate claim requiring its own topology matrix. No stretching-only result counts as negotiated HiDPI support.
5. **Input/clipboard:** US and non-US keyboard, Vietnamese composition, dead keys, AltGr, Command shortcuts, Windows key, Ctrl-Alt-Del, repeat and modifier release on focus loss/disconnect. Test text both directions (Unicode/newlines/large payload), denied clipboard and view-only. File transfer tests include collision confirmation, cancellation, path traversal and cleanup. With two concurrent sessions, prove input/clipboard cannot reach the inactive target. Shared folder redirection remains explicit opt-in, never inherited by reconnect to a different target.
6. **Performance/isolation:** Same hardware/server/workload and LAN, 100 ms RTT, 2% loss profiles. Run 30-minute 1080p and 4K workloads at 1 and 4 sessions; record p50/p95 input-to-present latency, frame time, CPU, peak RSS, bandwidth and decode path. Proposed threshold: no more than 10% p95 latency or peak-RSS regression versus the current helper under the same workload; investigate any trade-off before acceptance. Run an 8-hour connect/disconnect soak with no monotonic descriptor/helper leak. Kill one helper; other windows and app must remain usable. Malformed frame/clipboard input must be bounded and rejected.
7. **Release/user acceptance:** Keyboard-only/VoiceOver session controls, visible connecting/failure/retry/cancel states, quit confirmation, fallback and privacy checks. Run `swift build`, `swift test`, `./build-native.sh`, then release bundle signing/notarization/clean-Mac Gatekeeper checks (TC-013/016/020/024). Attach disposable-server results and screenshots; performance or notarization claims require actual artifacts.

## Consequences and rollback

FreeRDP remains the lowest migration-risk option because the helper, trust and input contracts already exist. RDPKit could simplify engine integration and improve native rendering, but requires protocol/security parity and measured benefits; no size, safety or latency advantage is established here. QuadRDP is a workflow study pending provenance. Do not add all engines to production merely to keep options open.

If RDPKit passes, adapt it behind `RdpSessionTransport` in the helper, preserve `RdpInputPolicy`, Keychain resolution, strict certificate verifier and existing window registry. Keep a tested FreeRDP release/fallback during a staged opt-in; do not automatically reconnect using another engine or replay credentials/input after failure. No database or trust-store migration is justified by this spike.

## Reproduction and limitations

Research date/time zone above. Local queries: `cat Package.swift`; `du -sk vendor/FreeRDP.xcframework`; `rg -n 'FreeRDP|VERSION|OPENSSL|ARCHS' scripts/build-freerdp-macos.sh`; `rg -n 'clipboard|scale|password|socket' Sources/AppCore/RDP/RdpHelperProcess.swift Sources/AppCore/RDP/RdpHelperProtocol.swift`; read `RdpSessionWindowRegistry.swift`, `RdpKeyboardInput.swift`, `RdpDisplayControl.swift`, ADR-011, README and implementation playbook. Allocated directory size is filesystem-dependent and is not compressed download size or linked app contribution.

Web sources were read from mutable upstream main branches on 2026-11-25; pin revisions before implementation. The shared working tree contains concurrent changes, so this is a source snapshot rather than a clean-commit audit. No candidate was cloned, built, benchmarked or connected to a Windows server. No new dependency, credential access, screenshots or release bundle was produced.
