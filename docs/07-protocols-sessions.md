# D07 — SSH, SFTP, RDP, Tunnels & Session Lifecycle

## 1. SSH design

**Selected native transport:** the macOS OpenSSH client launched by `NativeSSHTransport` with a fixed executable path and typed arguments. `NativeSSHHostTrustService` performs a separate `ssh-keyscan` probe and applies the app's explicit trust decision before starting the authenticated PTY process. Do not add a Rust SSH implementation to the native target.

### Handshake và trust

1. Validate host profile (`address`, `port`, `username`, auth kind).
2. DNS resolve + TCP connect với timeout/cancel.
3. SSH key exchange, lấy public host key/algorithm và tính SHA256 fingerprint.
4. Kiểm tra known-hosts theo hostname+port; matched cho phép auth, unknown phải được người dùng chấp nhận, mismatch block hard.
5. Auth via password or key/ssh-agent; SSH agent identities phải được người dùng chọn nếu có nhiều lựa chọn.
6. Open shell + request PTY (rows/cols, terminal type) và stream output.
7. Shutdown/timeout/cancel close channel/socket; state event nhất quán.

**Do not:** auto-accept unknown host, fallback sang thuật toán yếu không cảnh báo, log auth material, đặt password vào command-line args, retry failed authentication vô hạn.

### Saved-profile SSH keepalive (US-010, FR-008, TC-006, SEC-T03)

For a saved SSH host, open **Edit → Advanced → SSH keepalive** and choose **15s (default)**, **60s**, or **Off**. The destination's encrypted OpenSSH ServerAliveInterval follows the selected value (0 disables it). ServerAliveCountMax=2 and ConnectionAttempts=1 are unchanged. These are probe intervals, not guaranteed outage times or a promise to survive OS sleep. Off does not disable TCP's separate OS-managed keepalive or independent SFTP/tunnel/ProxyJump helper settings.

Inventory migration v4 preserves existing hosts with the previous default of 15 seconds. This non-secret local preference is validated and saved transactionally; metadata-only JSON export keeps its existing format and does not carry SSH connection options. New SSH config imports start with the default. Sign-in displays the selected value. If saved connection settings change during setup, the user reviews them before any further trust/authentication step. After interruption, manually retry through the existing setup: no automatic retries, command replay or password persistence were introduced by this change.

**Validation scope:** typed-value, migration, strict argv and config-only OpenSSH regressions; this does not complete the full #23 recovery acceptance. Actual laptop sleep/wake, transport interruption/auth error remedies, PTY/window/tunnel ownership over repeated cancel/retry and native UI still require disposable-server and macOS acceptance. No release artifact is claimed.

### Terminal

The native UI owns terminal presentation while `NativeSSHTransport` owns the OpenSSH process and PTY. Input Unicode/IME, large paste, OSC sequences, terminal hyperlinks and clipboard behavior need tests, including OSC 52, URL opening and escape injection. Render remote output as text, never as executable markup. Resize the local PTY so the OpenSSH client sends the size change to the remote terminal.

See the [terminal appearance profile, compatibility matrix and hostile-control tests](terminal-compatibility.md) for the measured Rust/GPUI source-build behavior. Unsupported OSC/clipboard/link/image controls are not active features.

### Disconnected saved SSH layouts (FR-012 / FR-007, US-014 / US-010, SEC-T07)

On a normal quit, Remote Workspace records saved-inventory SSH tabs in their display order and pin groups, and at most one split pair with axis and divider ratio. On startup the restored-session panel presents only disconnected metadata, not terminals. Quick Connect, local, and serial tabs are not saved in this layout; endpoint-only recent connection history remains in its existing separate file. Closing/discarding a restored slot removes its split membership.

Each layout slot includes the stable saved profile identifier, revision, last SSH username, environment, endpoint, and a validated ProxyJump description for review. Matching requires the current exact saved profile/route/revision, not just an address. Removed or edited profiles are marked unavailable; open/review the inventory entry instead of silently choosing another profile. The layout contains no private-key path or bytes, passwords, credential references, transcript, buffers, or connected flag. Future/invalid schema files are not overwritten. No connection, login, command, or input is replayed during restore. Review opens manual sign-in; after the user explicitly connects, the saved pin/order and split are reapplied as partners arrive, without switching focus or replacing an existing live split. Unconnected slots remain eligible for the next restart.

The version-1 layout is a local private JSON file separate from metadata exports, not a portable workspace/backup format. Live terminal detachment, more than one pair, native IME/focus and full two-SSH-session restart acceptance remain outside this slice. Do not mark #11 complete solely from the serialization or generic tab/pane tests.

### Shell integration / command marker spike (#22, FR-007, FR-008, SEC-T01, NFR-004)

**Release capability: disabled / not available in the application.** This is a local Bash/Zsh protocol and memory-only history model, not a deployed shell hook. No connected or remote shell is modified; no startup/profile files, PTY output callbacks, SSH/tmux hooks, AI approval paths, or persistence are installed. Normal terminal input and scrollback remain unchanged.

The experimental sideband frame grammar is UTF-8, tab-separated, newline-terminated. A separate local source must negotiate a fresh 128-bit correlation token (32 lowercase hexadecimal digits), matching shell, and exact monotonically increasing command sequence starting at 1.

```text
MRW-SHELL/1<TAB>token<TAB>hello<TAB>bash|zsh
MRW-SHELL/1<TAB>token<TAB>begin<TAB>sequence<TAB>cwd_hex|-
MRW-SHELL/1<TAB>token<TAB>end<TAB>sequence<TAB>exit_0_to_255
MRW-SHELL/1<TAB>token<TAB>suspend<TAB>nested|tmux|unsupported
```

- The directory field is a lowercase hex encoding of a bounded UTF-8 absolute POSIX path, or `-` when not reported. It is untrusted display/search metadata, **never** a path to open, a shell command, or permission to operate. Control characters and misleading direction/line controls are rejected.
- History is disabled until explicit opt-in. Only a matching begin/end pair records a *reported* exit status and an approximation of elapsed time from local monotonic marker receipt. No inference from prompt text, no proof of a nested process/remote command result, no marker-based agent authorization. Duplicate/out-of-order, wrong-token, malformed/oversized, ambiguous or unsupported frames stop recording; closing the source discards an incomplete command. A fresh explicit opt-in is required to resume.
- Bounded memory only: at most 2,200 bytes per frame, 1,024 bytes per directory, and 200 completed markers (including bookmarks). Search local directory, sequence and reported status; copy a descriptive summary or create a transient single-line preview from **separately user-selected text**. The model does not capture command lines, keystrokes, authentication secrets, terminal output or clipboard, append Enter, send input, reconnect, or write files. Clear purges history and disables recording; bookmarks never execute commands.
- A session token correlates markers; it is **not authentication**. A child command, nested SSH/tmux or arbitrary local process must not be able to write a trusted integration sideband. Untrusted terminal/OSC output is never an input to this parser. Real interactive shell hooks, source isolation against local descendants, live UI/navigation and optional persistent history require a separate security/UX acceptance gate before enablement.
- Test: `cargo test --locked -p workspace-core --test shell_history -- --nocapture`. The disposable Bash/Zsh fixture executes four controlled commands in an actual PTY using an isolated test home and separate synthetic marker file; it deliberately forges valid-looking frames and OSC/auth-like text in terminal output. Tests verify nonzero status, directory transition, distinct monotonic begin/end receipt, malformed/replayed/oversized frames, nested/tmux suspension, summary/preview and memory cap. It is a fixture wrapper only, **not** proof of production marker-source isolation or full interactive Bash/Zsh hook behavior. A missing local interpreter is explicitly noted; full native and cross-platform acceptance remain open.


### Authentication priority

- Private key file path qua user selection; secret passphrase ở Keychain nếu user chọn save.
- SSH Agent identity path tránh sao chép key secret; cần xác nhận identity nào được dùng.
- Password authentication sử dụng Keychain; interactive keyboard-interactive auth chỉ hỗ trợ khi spike/test đảm bảo.
- Keychain locked/prompt rejected => `CREDENTIAL_UNAVAILABLE` hoặc `CREDENTIAL_ACCESS_DENIED`, không ngầm retry.

**Current terminal authentication capability / effective options (FR-005, FR-006, FR-022, FR-027; #24):**
- In **Sign-in options → Review effective SSH options**, the destination route, saved identity path, and authentication/keepalive directives are calculated from the same typed policy used to construct OpenSSH arguments. It is a metadata-only view, not `ssh -G` against arbitrary configuration. It opens no key file or network connection, and the actual route and key path are validated again before connecting. The original import source path is not stored.
- The direct client uses `-F /dev/null`; ProxyJump uses a private generated strict configuration with separately checked host pins. User/system SSH config, Include, Match/exec, imported ProxyCommand, certificates directives and agent-forwarding directives are not applied. ProxyJump hops use the local agent; destination-only identity and keepalive settings do not affect the hops.
- No selected key: public-key authentication through the local agent; one-shot password mode tries public-key first and can request a single fallback password prompt. With a selected key: `IdentitiesOnly=yes` and the selected `-i` path; one-shot mode supplies its passphrase, not a fallback server password. `ForwardAgent=no`, `KbdInteractiveAuthentication=no`, `StrictHostKeyChecking=yes` and `NumberOfPasswordPrompts=1` remain explicit. The FIFO helper rejects confirmation prompts and repeat invocations; its channel is removed after handoff, expiry, or cancellation and only a completed handoff reports success.
- Multi-prompt keyboard-interactive/password+OTP, hardware security keys, SSH user certificates, and PPK conversion are **not verified/supported enterprise workflows** here. Do not submit OTP into the password field; cancel and use an approved client directly or an administrator-supported agent/key method. No automatic credential retry. Selected keys and agent authentication still rely on OpenSSH's supported algorithms; no claims about certificate/FIDO compatibility without disposable fixtures.
- Synthetic tests exercise the four authentication selections, explicit identity and keepalive flags using fixed `ssh -G -F /dev/null` (no network), literal path validation without reading keys, and actual one-shot helper concurrency/late invocation. Full password+OTP and certificate login fixtures, native UI, and multi-platform acceptance remain open.


## 2. SFTP design

**Supported P0:** list, stat, mkdir, rename, delete single selection with confirm, upload/download, conflict policy, progress, cancel. Batch multi-file transfer chỉ ở P0 nếu queue/state đã ổn định; otherwise milestone sau.

**Path policy:** OS filesystem file path và remote POSIX-style path là hai kiểu khác nhau; không nối bằng string không kiểm tra. Remote names có thể chứa newline/control codes; sanitize khi display/alert, giữ nguyên byte semantics trong protocol. Symlink traversal phải bảo vệ thao tác destructive. Không cố giả định mọi server đều hỗ trợ symlink, posix-rename, checksum, fsync.

### Transfer algorithm

- `TRANSFER_CREATED` -> `VALIDATING` -> `RUNNING` -> `VERIFYING` -> `COMPLETED` / `FAILED` / `CANCELLED`.
- Upload: nếu có thể, sử dụng temp path bất ngờ trong cùng directory, ghi chunks, close, kiểm tra bytes, rename vào đích với conflict policy; nếu server không đảm bảo atomic rename thì cảnh báo và không cam kết rollback.
- Download: ghi vào `.part` dưới user-selected local folder, flush/sync đủ mức, kiểm tra size, rename sau khi complete. Nếu disk full, giữ metadata FAILED và cleanup file .part có kiểm soát.
- Retry không mặc định overwrite target. Resume optional không thuộc P0 vì SFTP server behavior khác nhau.
- Concurrency 2 default, không giới hạn memory theo số file; streaming chunks và bounded queue.

## 3. SSH tunneling (P1)

**Local port forward và dynamic SOCKS proxy** (FR-017, TC-015, SEC-T10): chỉ bind `127.0.0.1`. Local forward chuyển TCP tới remote host/port; dynamic dùng `-D 127.0.0.1:<port>`, port 1024–65535, không nhận bind address tùy chọn. SOCKS destinations được resolve và kết nối từ SSH server: traffic thoát từ server và có thể tới bất kỳ host nào server truy cập được. Người dùng chọn port, kiểm tra port bị dùng, có trạng thái và stop rõ ràng. Cả hai dùng managed child với strict host-key verification, `ExitOnForwardFailure=yes`, client-socket readiness probe và cleanup khi stop/owner session đóng. Không persist/export tunnel.

**Remote forwarding (`-R`) vẫn deferred:** server `GatewayPorts=yes` có thể ép wildcard bind bất kể yêu cầu loopback từ client, làm lộ dịch vụ Mac/LAN cho người dùng phía server. Không phát sinh `-R`, `GatewayPorts`, wildcard hoặc public bind trong arguments của tunnel.

## 4. RDP external launcher (P1)

**Goal:** cho phép người dùng từ host profile mở Windows desktop trong client RDP đã cài, không embed RDP vào native app. RDP protocol được delegated cho external client nên app không đảm bảo kết nối thành công, clipboard, audio, multi-monitor hay session persistence.

- Capability detection: tìm approved RDP clients/URL schemes đã xác minh trên macOS matrix.
- User chọn client ở Settings; app hướng dẫn mở nếu chưa cài.
- Avoid passing password via command-line arguments, URL hoặc generated config. Username/domain chỉ đi nếu backend/client support an toàn; fallback copy endpoint không secrets.
- RDP profile files (.rdp) chỉ được generate với các trường non-secret và có vòng đời temp file/cleanup + permission restrictive.
- Chỉ hiển thị `Launched`, không hiển thị `Connected` nếu không có reliable protocol callback.

### RDP embedded (P2 feasibility gate)

FreeRDP remains a feasibility candidate only. A spike must validate AppKit window/surface embedding, NLA/CredSSP, TLS/certificate policy, HiDPI, keyboard mapping, clipboard, audio/USB policy, reconnect, multi-monitor, performance, sandboxing, signing and notarization. Do not place raw framebuffers in a WebView. If the spike fails, keep the external launcher.

## 5. Session registry

Session ID là UUID, không persist process or file-descriptor handles. A Swift session registry owns `{profileID, state, process/PTY owner, openedAt, lastHeartbeat}`. Một host được mở nhiều session; ngắt kết nối một session không tự đóng các session khác trừ khi có dependency tunnel explicit.

`connect()` returns the session identifier and observable initial state. Typed Swift state updates reflect handshake/auth. `disconnect()` is idempotent; missing sessions return a typed error. SwiftUI observation must be released when a sheet closes, and the session owner must terminate/reap its process and close PTY descriptors.

## 6. Security-relevant failure scenarios

| Failure | Handling |
|---|---|
| DNS fails | `DNS_RESOLUTION_FAILED`, show resolver/diagnostic suggestion |
| Host key changed | Hard stop, show old/new fingerprints và out-of-band instructions |
| Auth rejects | Stop auth retry, distinguish password/key agent |
| Keychain deny | Do not fallback insecure storage; ask reauthorize |
| Network drops during upload | Mark transfer INTERRUPTED, no fake completed result |
| RDP client unavailable | Show install/select client, copy endpoint fallback |
| App quit with file transfer | Confirm cancellation and perform best-effort cleanup |

## 7. Compatibility matrix (planned)

| Server/Test Environment | SSH | SFTP | RDP |
|---|---|---|---|
| Ubuntu 22.04/24.04 OpenSSH | P0 | P0 | — |
| Debian current stable OpenSSH | P0 | P0 | — |
| Windows OpenSSH Server | P1 candidate | P1 candidate | — |
| Windows Server 2019/2022/2025 | — | — | P1 external / P2 embedded |
| macOS OpenSSH test host | P0 CI where feasible | P0 CI | — |

Những dòng là **test targets**, không phải cam kết đã kiểm thử. Cần cập nhật OS/server version theo support lifecycle tại thời điểm phát hành.


