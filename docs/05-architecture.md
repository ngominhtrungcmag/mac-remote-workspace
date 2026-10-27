# D05 — Solution Architecture (C4 + Runtime)

## 1. Architecture decision summary

**Kiến trúc đề xuất:** Desktop modular monolith, local-first; Tauri 2 WebView cho UI, Rust backend cho I/O và policy enforcement. SQLite chỉ lưu metadata. Keychain lưu small secrets. Không yêu cầu backend cloud hoặc agent chạy trên server đích.

```mermaid
flowchart LR
 U[Mac User] --> UI[React 19 + TypeScript UI]
 UI <-->|Tauri IPC commands/events| CORE[Rust Application Core]
 CORE --> DB[(SQLite: Metadata)]
 CORE --> KV[(macOS Keychain: Secrets)]
 CORE --> SSH[SSH/SFTP Adapter]
 CORE --> RDP[RDP External Launcher P1]
 SSH -->|SSH 22| LINUX[Linux/BSD/SSH Server]
 RDP -->|External OS Client| WINDOWS[Windows RDP Host]
```

## 2. C4 context

**Person:** desktop user. **System:** Mac Remote Workspace. **External systems:** SSH servers, SFTP subsystem, RDP servers via external client, macOS Keychain, OS file system, local SSH agent, local clipboard. Cloud accounts/telemetry servers không tồn tại trong MVP.

**Trust zones:**

1. UI WebView là untrusted relative to Rust privileged core; IPC validation bắt buộc.
2. Rust core được phép I/O local, Keychain và remote network theo lệnh người dùng; phải áp dụng least privilege policy nội bộ.
3. Remote hosts và file names/data là untrusted; terminal output/SFTP paths không được coi là trusted HTML/code.
4. External RDP client là process ngoài, không thuộc quản lý session chi tiết của MRW.

## 3. Container/module decomposition

| Package/module | Responsibility | Interface | Ownership |
|---|---|---|---|
| `ui-shell` | Layout, navigation, dialogs, command palette | hooks + feature stores | Frontend |
| `ui-terminal` | xterm.js presentation, input/resize mapping | TerminalPort | Frontend |
| `ui-files` | local/remote file lists + transfer queue | SftpPort | Frontend |
| `ipc-contract` | Types, versioning, validation | typed commands/events | Shared |
| `app-core` | Policy, orchestration, session registry | Rust commands | Rust |
| `host-repository` | Metadata CRUD & migration | SQLite | Rust |
| `secret-store` | Keychain refs, unlock/delete | SecretStore trait | Rust |
| `ssh-transport` | handshake, verify, auth, shell channels | SshTransport trait | Rust |
| `sftp-service` | operations, transfer workers | FileTransfer trait | Rust |
| `rdp-launcher` | external RDP client integration | RdpLauncher trait | Rust (P1) |
| `event-hub` | bounded event queue, stream lifecycle | Tauri events | Rust |
| `audit-log` | redacted metadata and diagnostics | SQLite/log file | Rust |

## 4. Core design: interfaces, dependency inversion

```text
UI (features) -> typed invoke layer -> app-core policy
                                -> HostRepository/SessionRegistry
                                -> SSHTransport, SFTPService, SecretStore, RdpLauncher
```

Core không phụ thuộc React component. UI không thao tác file/Keychain/SSH trực tiếp. Tách protocol adapters cho unit tests với fake server và khả năng thay thế libssh2 nếu có vấn đề tương thích.

## 5. Concurrency & threading

- Tauri event loop luôn đáp ứng UI, không chạy blocking libssh2 trên UI thread.
- Nếu dùng `ssh2` (Rust binding tới libssh2, sync), mỗi session chạy trong dedicated blocking worker/thread với bounded worker budget, message queue điều khiển, cancellation token; **không chia sẻ session handle tùy tiện giữa nhiều thread**.
- Terminal output stream có bounded buffer; backpressure hoặc drop behavior chỉ áp dụng diagnostics event, **không bỏ dữ liệu terminal tùy ý**. Với output quá lớn cần flow control/đọc có giới hạn, đo memory.
- SFTP transfers có concurrency mặc định 2 và cap cấu hình; mỗi transfer có cancellation token, state persist độc lập.
- UI render throttled theo animation frame; terminal nhận chunk hợp lý, không gửi mỗi byte qua Tauri event.

## 6. Session state machine

```mermaid
stateDiagram-v2
 [*] --> Idle
 Idle --> Resolving: connect
 Resolving --> Connecting
 Connecting --> VerifyingHost
 VerifyingHost --> Authenticating: trusted/approved
 VerifyingHost --> Failed: mismatch/rejected
 Authenticating --> Connected: authenticated
 Authenticating --> Failed: error
 Connected --> Interrupted: network lost
 Interrupted --> Resolving: user retry
 Connected --> Closing: disconnect
 Failed --> Resolving: user retry
 Failed --> Closed: close
 Closing --> Closed
 Closed --> [*]
```

Mọi state transition tạo typed event `session.statusChanged`; frontend không giả định thành công từ lệnh `connect` trả về việc request đã được nhận.

## 7. Data and lifecycle

- `app_state` snapshot metadata, host/group/settings trong SQLite; secret value không được cache vào Redux store hoặc localStorage.
- On connect, Rust `SecretStore` lấy secret theo ref; giữ trong memory ngắn nhất có thể. Đóng session xóa reference buffers/handle best-effort; zeroization có giới hạn khi FFI/library giữ bản sao.
- Host key được xác minh **trước** auth. Known-hosts file/in-app trust DB cần theo hostname + port + key algorithm và fingerprint; đổi key tạo security event.
- Local files path cần allowlist user-selected scope; không có lệnh arbitrary filesystem từ untrusted UI payload.
- App exit: attempt graceful close, cancel transfer, persist known-safe states, không để SSH/SFTP worker/process orphan.

## 8. Sequence: connect SSH

```mermaid
sequenceDiagram
 actor User
 participant UI as React UI
 participant Core as Rust Core
 participant DB as SQLite
 participant SSH as SSH Adapter
 participant Vault as Keychain
 participant Host as SSH Host
 User->>UI: Connect host
 UI->>Core: connect_host(hostId)
 Core->>DB: get host profile
 Core->>SSH: resolve/connect/handshake
 SSH->>Host: exchange SSH host key
 SSH-->>Core: host key fingerprint
 Core->>DB: check known host
 alt unknown
  Core-->>UI: trustRequest(fingerprint)
  User->>UI: approve or reject
  UI->>Core: resolveTrust(requestId, decision)
 else mismatch
  Core-->>UI: HOST_KEY_MISMATCH
 end
 Core->>Vault: retrieve auth secret (if needed)
 Core->>SSH: authenticate + create shell/PTY
 SSH-->>Core: session channel ready
 Core-->>UI: session.statusChanged CONNECTED
```

## 9. Sequence: SFTP atomic upload

```mermaid
sequenceDiagram
 actor User
 participant UI
 participant Core
 participant SFTP
 participant Remote
 User->>UI: Upload local file
 UI->>Core: enqueue_transfer(src,dest,conflictPolicy)
 Core->>SFTP: create remote temporary file
 loop chunks
  SFTP->>Remote: write bytes
  SFTP-->>UI: transfer.progress
 end
 SFTP->>Remote: close + verify metadata/checksum if supported
 SFTP->>Remote: rename temporary to target
 SFTP-->>Core: completed or partial failure
 Core-->>UI: transfer.statusChanged
```

Nếu server không hỗ trợ POSIX atomic rename hoặc checksum, app phải chuyển sang fallback có thông báo; không khẳng định tính atomic khi chưa được đảm bảo.

## 10. Performance budgets — proposed, must benchmark

- Cold start target p90 <=3s target reference hardware; inventory render <=200ms với 1,000 hosts từ local DB.
- Session count initial cap: 10 concurrent SSH shells; SFTP transfer concurrency 2; cap configuration và smoke tests.
- RAM budget target TBD từ measurement; không hứa “nhẹ hơn Electron” nếu chưa benchmark.
- App closes idle sessions only with explicit setting and clear warning; no invisible auto-kill.

## 11. Cross-platform strategy

- P0 macOS Keychain provider. Windows: Credential Manager; Linux: Secret Service/libsecret (future adapters).
- macOS RDP external launcher là P1; platform-specific availability và supported CLI/options phải kiểm thử.
- UI components và domain model portable; protocol feature flags riêng theo OS.
- No shared native RDP binary shipping cho tới khi signing, Hardened Runtime, codecs và third-party licenses được audit.

## 12. Observability and failure recovery

Log có structured fields: timestamp, action_id, host_id hashed/local id, module, duration_ms, error_code; không log password, terminal content, file payload, raw private key, query string chứa token. Audit log cho thay đổi host/credential metadata; log rotation. Crash recovery khôi phục tab placeholders thay vì tự reconnect.


