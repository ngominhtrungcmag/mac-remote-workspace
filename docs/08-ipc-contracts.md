# D08 — Tauri IPC Commands, Events and Domain Contracts

## 1. Principles

Frontend chỉ dùng typed `invoke` wrappers, không gọi shell/native APIs trực tiếp. Rust commands kiểm tra input bằng strict schema (serde, explicit enum) và policy (user action, host scope, permission) trước khi I/O. Tauri capability permissions hạn chế window/webview exposure, nhưng vẫn phải validate authorization và state tại implementation command.

- Bất kỳ command nào có side effect phải trả `operationId` hoặc entity ID để correlate events.
- Errors có shape ổn định: `code`, `message`, `retryable`, `operationId`, `details` redacted.
- Streaming bytes qua event envelopes, chunk size bounded, sequence number để phát hiện missing/out-of-order; khi UI render không kịp thì có flow-control policy.
- `sessionId` khác `profileId`; never accept a host address from UI streaming event as final authority (lookup DB by profile ID).

## 2. Command inventory

| Command | Input | Output | Auth/policy |
|---|---|---|---|
| `workspace.list` | none | Workspace[] | main window |
| `workspace.upsert` | WorkspaceInput | Workspace | validation |
| `host.list` | workspaceId?, query? | HostSummary[] | read-only metadata |
| `host.upsert` | HostInput | Host | validate endpoint |
| `host.delete` | hostId, confirmToken | ok | explicit confirm, unlink refs |
| `credentials.store` | type, value, label | credentialRef | secure IPC, no logging |
| `credentials.remove` | credentialRef, confirmToken | ok | check shared consumers |
| `ssh.connect` | profileId | sessionId + operationId | trust+auth flow |
| `ssh.trust_decision` | requestId, allow, persist | ok | active pending challenge |
| `ssh.write` | sessionId, bytes | acceptedBytes | connected session |
| `ssh.resize` | sessionId, cols, rows | ok | cols/rows bounds |
| `ssh.disconnect` | sessionId | ok | idempotent |
| `sftp.list` | sessionId, path | RemoteFile[] | secure session |
| `sftp.enqueue_transfer` | profileId, direction, paths, policy | jobId | path capabilities |
| `sftp.cancel_transfer` | jobId | ok | in-flight only |
| `sftp.mutate` | sessionId, action, path, confirmToken | ok | destructive confirmation |
| `rdp.launch_external` | profileId | `launched`/error | P1, no secret in args |
| `data.export` | selection, targetToken | operationId | metadata-only |
| `data.import_preview` | sourceToken | ImportPreview | no DB mutations |
| `data.import_commit` | previewId, decisions | result | transactional |

**Implementation note:** Tauri Rust `#[tauri::command]` names may use `snake_case` under the hood. The dotted names above are a **public logical API catalog**, not copy/paste code for registration. Map them consistently in `ipc/command-map.ts` and Rust command handlers; do not assume default Tauri dispatch understands dotted namespaces.

## 3. Events

| Event | Payload | Frequency / lifetime |
|---|---|---|
| `session.statusChanged` | sessionId, status, error? | transition only |
| `ssh.hostTrustRequired` | requestId, endpoint, fingerprint, keyAlgorithm | on first seen/change policy |
| `ssh.output` | sessionId, seq, base64Chunk/bytes | batched; no persistence |
| `ssh.windowResized` | sessionId, dimensions | optional ack |
| `transfer.progress` | jobId, transferredBytes, totalBytes? | throttle 100–250ms |
| `transfer.statusChanged` | jobId, state, error? | transition only |
| `notification` | severity, code, operationId | important events |

`ssh.output` content phải được xterm.js decode đúng byte encoding. Không đưa raw terminal bytes vào analytics/logging. Frontend unsubscribe khi session gone; event bus có backpressure và bounded queue.

## 4. Example IPC request/response

```typescript
// logical API types; actual invoke command binding is explicit
interface ConnectHostRequest { profileId: string }
interface ConnectHostResponse { sessionId: string; operationId: string; status: 'resolving' | 'connecting' }

interface AppError {
  code: 'HOST_KEY_MISMATCH' | 'AUTH_FAILED' | 'TCP_TIMEOUT' | 'INVALID_INPUT' | 'UNEXPECTED_INTERNAL' | string;
  message: string;
  retryable: boolean;
  operationId?: string;
  details?: Record<string, string | number | boolean>;
}
```

## 5. Host trust authorization

A trust challenge là object ephemeral có `requestId`, `profileId`, `hostname`, `port`, `key fingerprint`, `expiresAt`, `nonce`. UI chỉ gửi decision + requestId; Rust so khớp challenge còn sống, cùng phiên SSH và endpoint đang chờ. Không chấp nhận fingerprint do UI tự gửi lên để rewrite trust DB. Mismatch không có path auto-override; rotation là workflow riêng sau manual verification.

## 6. Idempotence, validation, concurrency

- `disconnect`/`cancel_transfer` idempotent.
- `upsert` có optimistic concurrency (`updated_at`/version) tránh ghi đè khi nhiều window trong tương lai.
- File mutation buộc xác nhận theo `path`, `action`, `sessionId`, expiration ngắn và single-use token.
- Không gửi plaintext credentials qua global frontend stores/loggers; khi nhập credential form, minimize lifetime; không lưu browser autofill/localStorage.
- Rate-limit connect attempts per profile; cancellation token propagate tới DNS/TCP/SSH worker best-effort.

## 7. API versioning

`contract_version` thuộc app package; không tồn tại remote server API ở P0. Schema breaking change đi cùng app migration và E2E tests. Deprecated IPC chỉ tồn tại tối đa một major release nếu có plugin/external clients sau này.

## 8. Spec artifacts

`specs/ipc.types.ts` đưa ra types baseline để implement `app/features`, `src-tauri/commands`; cần import enums từ một nguồn và generate docs/test snapshots nếu sau này thay đổi.


