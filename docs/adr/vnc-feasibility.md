# ADR: VNC offline feasibility and secure integration gates (#36)

Status: **GO for offline parser evaluation only; NO-GO for product VNC.** No protocol selection, live socket, authentication, input, clipboard, viewer, or release capability is enabled. RDP interoperability (#3) and session context (#15) remain prerequisites.

## Evidence and boundaries

RFC 6143 [§7.1–7.2](https://www.rfc-editor.org/rfc/rfc6143.html#section-7.1) describes versions/security; [§7.3–7.4](https://www.rfc-editor.org/rfc/rfc6143.html#section-7.3) initializes geometry and pixel representation; [§7.6–7.7](https://www.rfc-editor.org/rfc/rfc6143.html#section-7.6) defines update/rectangle messages and raw encoding. Recognized security extension numbers come from the [IANA RFB registry](https://www.iana.org/assignments/rfb/). RFC 6143's classic VNC authentication does not encrypt the session. The prototype intentionally declines backward-compatible version fallback and all security offers, including advertised secure extensions, because there is no verified secure transport implementation. Advertisement alone is not authentication.

Applicable product boundary: US-030 (P2), local-first and independent trust requirements in 05 architecture, 07 protocols/sessions and 09 security; issue #36. Current desktop RDP uses a helper per session and private bounded pipes in `crates/workspace-desktop/src/rdp_session.rs`, with native FreeRDP in `crates/rdp-helper`. If VNC becomes viable, use a separately isolated helper or equivalent fault boundary, with explicit per-session resource/backpressure/cancellation limits. Do not expand the RDP helper's trust or protocol authority implicitly. A future IPC renderer should use validated packed BGRA with exact dimensions and opaque alpha rather than display arbitrary decoder memory.

The independent pure Rust `workspace_core::vnc` codec parses **complete synthetic messages only**. No stream framing/read loop, no connection state, no accepted security choice or outbound response. The offline framebuffer update decoder is deliberately independent of security probing and cannot be used as proof of handshake success.

| Capability | Status / evidence |
|---|---|
| 3.8 version advertisement | Synthetic parse PASS, no negotiation |
| 3.3/3.7/unknown versions | Rejected, no downgrade |
| No authentication / classic VNC authentication | Rejected; no insecure fallback |
| TLS / VeNCrypt / Secure Tunnel / Integrated SSH advertisements | Recognized but rejected; actual secure transport NOT IMPLEMENTED |
| ServerInit geometry & RGB888 (32bpp, 24-bit depth, 16/8/0 shifts) | Synthetic little/big-endian PASS; other pixel formats rejected |
| Raw update (ordered rectangles and overlap) | Synthetic exact BGRA PASS; unsupported encodings and non-update messages rejected |
| Maximum pixel memory/rectangles | Synthetic real 32 MiB pixel surface, exact boundary and overflow failures; 64 rectangle limit |
| Resize/multidisplay, cursor, CopyRect/compression (Tight/ZRLE/Hextile) | Unsupported |
| View-only, keyboard/pointer, clipboard, session disconnect | NOT TESTED / no implementation |
| Actual server compatibility, macOS rendering, latency/RAM/CPU/soak | NOT TESTED |

Per complete input: maximum 4096 per dimension and 32 MiB total pixel surface (allows 3840×2160); update cumulative pixel bytes also capped at 32 MiB, at most 64 rectangles, with a complete input limit of 32 MiB + 772 bytes. Decoder borrows pixel slices and allocates bounded rectangle metadata only. A separately owned framebuffer allocates at most 32 MiB pixel bytes, and applies a fully validated update with exact geometry and format equality. Server desktop/failure labels are bounded to 1024 bytes and discarded, not surfaced/logged. No per-process total RSS or cross-session resource claim: a future bounded stream reader must check lengths before buffering, enforce concurrent-session aggregate budgets, and use a separately isolated helper.

## Secure transport and acceptance before any live integration

- Select a reviewed maintained secure VNC stack with negotiated encryption **and independently verified peer identity** (e.g. authenticated TLS subtype with original endpoint identity; reject anonymous TLS, invalid certificate, weak/downgraded mode). Certificate change blocks; no implicit trust on reconnect. Password or token stays in platform credential service; no arguments/logs/transcripts.
- SSH route review would require exact original endpoint, environment/account, independently pinned hop host keys, authenticated final SSH anchor, loopback-only listener, and explicit proof that the VNC segment to the original service is itself protected and endpoint-bound. Merely reaching localhost over a tunnel or authenticating an intermediate bastion does not prove the VNC peer identity. This spike permits neither classic auth nor None, even via a tunnel. No live route support.
- Add stream parser with timeout, cancellation, rate/frame-budget limits and bounded queues; one failing session cannot corrupt others. Test malformed/truncated messages and helper exit, allocate only after bounded header checks.
- Default view-only, visibly show exact session context. No keyboard/pointer forwarding until explicit user enablement; no bytes emitted in view-only, focus loss and disconnect invalidate queued input. Validate coordinates against current geometry. Clipboard off by default and opt-in bound to selected host/session; no password or file transfer.
- Before any release claim, demonstrate two independent disposable implementations (e.g. TigerVNC and QEMU's built-in VNC server) on isolated infrastructure. This is a future test plan, **not executed**; exact implementation/version and supported secure subtypes must be recorded. For both servers require rejection of missing/changed peer identity, insecure auth and downgrade, accepted encrypted/authenticated handshake, supported resolution/resize, accurate rendering, view-only, confirmed keyboard/pointer, clipboard scope, disconnect and malformed/oversized input. Test on actual macOS architectures, record measured throughput/latency, CPU/RSS and two-hour multi-session soak. Keep unsupported rows explicit.

Run the synthetic suite: `cargo test --locked -p workspace-core --release --test vnc_offline`. No actual host, account, network traffic, live graphics session, real input injection or credentials were used. The public release scope remains unchanged.
