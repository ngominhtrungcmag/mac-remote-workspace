# D12 — Roadmap, Epics, User Stories & Work Breakdown

## 1. Timeline baseline

Bảng dưới là **ước lượng cho 1 developer có kinh nghiệm làm việc tập trung**, chưa tính lịch cá nhân và các vấn đề native/RDP chưa xác minh. Các milestone có thể thực hiện nối tiếp hoặc song song nếu có đội ngũ.

| Phase | Weeks (estimate) | Deliverable | Gate |
|---|---|---|---|
| M0 Discovery/spikes | 1–2 | Confirm SSH2, Keychain, Tauri signing, file permissions | Spike reports pass |
| M1 Foundation | 2–3 | Host/groups CRUD, SQLite migrations, IPC, design system | FR-001–004 baseline |
| M2 SSH terminal | 2–3 | Trust, auth, PTY, xterm, reconnect | TC-004–007 pass |
| M3 SFTP & transfer | 2–3 | Dual-pane, queue, atomic/fallback policy | TC-008–010 pass |
| M4 Harden & beta | 1–2 | Import/export, accessibility, signing, E2E | Security and release gates |
| M5 V1.0 | +3–5 | RDP external, tunnels, diagnostics | P1 tests pass |
| M6 V2.0 RDP embedded | Research-led | Native RDP prototype and compatibility matrix | Explicit go/no-go |

Total MVP rough order: 8–12 weeks if spikes pass and scope discipline maintained; risk-adjusted longer for part-time or new Rust proficiency.

## 2. Epics with user stories

### EPIC-01 Foundation & Inventory

- **US-001 (P0, 3 pts):** As user, I can create/edit host profile with environment and protocol; acceptance FR-001.
- **US-002 (P0, 3 pts):** I can create workspace/group/tag and move host; FR-002.
- **US-003 (P0, 2 pts):** I can search host by name/tag/environment, keyboard-driven; FR-003.
- **US-004 (P0, 3 pts):** I can import/export metadata safely; FR-014 (after security review).

### EPIC-02 Credentials & Security

- **US-005 (P0, 5 pts):** Save/rebind credentials in Keychain by reference; FR-004, FR-025.
- **US-006 (P0, 5 pts):** Unknown host key is shown for out-of-band verify, mismatch blocks; FR-006.
- **US-007 (P0, 3 pts):** App ships with redacted structured logs, safe external URL policy; FR-013, FR-026.

### EPIC-03 SSH Terminal

- **US-008 (P0, 8 pts):** Connect via SSH password/key/agent, categorized errors; FR-005.
- **US-009 (P0, 5 pts):** PTY terminal tabs, resize, UTF-8; FR-007.
- **US-010 (P0, 5 pts):** Reconnect/manual retry and cleanup; FR-008, FR-027, FR-028.

### EPIC-04 SFTP File Manager

- **US-011 (P0, 5 pts):** Browse remote SFTP paths safely; FR-009.
- **US-012 (P0, 8 pts):** Upload/download queue with cancel/progress and safe temporary strategy; FR-010.
- **US-013 (P0, 5 pts):** Confirm overwrite/delete/rename, show remote target; FR-011.

### EPIC-05 UX & Quality

- **US-014 (P0, 5 pts):** Workspace restore with sessions unconnected by default; FR-012.
- **US-015 (P0, 5 pts):** Keyboard and accessibility; FR-015.
- **US-016 (P0, 5 pts):** Signed/notarized beta with traceability and release checklist; NFR-011.

### EPIC-06 V1.0 additions

- **US-017 (P1, 5 pts):** RDP external launcher with no secrets in args; FR-016.
- **US-018 (P1, 5 pts):** Loopback-only SSH local tunnel; FR-017.
- **US-019 (P1, 3 pts):** DNS/TCP/SSH diagnostics; FR-018.
- **US-020 (P1, 3 pts):** User-approved snippets + command palette; FR-019/020.

### EPIC-07 V2 research

- **US-021 (P2, spike):** FreeRDP native window embedding, keyboard/clipboard/HiDPI benchmark; FR-021.
- **US-022 (P2):** SSH jump host support after host trust chain review; FR-022.
- **US-023 (P2):** Readonly server metrics; FR-023.

**Points là relative estimates** để chia việc, không dùng tự động quy đổi thành số giờ chính xác.

## 3. Backlog dependency

```mermaid
flowchart TD
 A[SP-01 SSH library spike] --> B[EPIC-03 SSH]
 C[SP-02 Keychain/signing] --> D[EPIC-02 Security]
 E[EPIC-01 Inventory] --> B
 E --> F[EPIC-04 SFTP]
 B --> F
 B --> G[EPIC-06 Tunnel]
 H[SP-03 RDP launcher] --> I[EPIC-06 RDP]
 J[SP-04 FreeRDP embed] --> K[EPIC-07 Embedded RDP]
```

## 4. Suggested first two sprints (2 weeks each)

**Sprint 1:** repo bootstrap, ADR acceptance, UI shell, workspace/host tables + CRUD, Keychain proof, signer/hardened runtime prototype. Deliverable: user can add hosts and see inventory.

**Sprint 2:** known-host verification, SSH password/public key integration with test server, terminal channel + PTY, error taxonomy. Deliverable: user can safely connect to SSH server and disconnect.

## 5. Go/no-go milestones

- **Gate G1:** SSH2/libssh2 works on signed/notarized arm64 + x86_64 artifact with host trust and key auth. If fails, evaluate russh/other adapter; do not hard-wire vendor into UI.
- **Gate G2:** Keychain refs survive app restart, deny permission gracefully, no secrets in DB/logs.
- **Gate G3:** SFTP cancellation/retry cannot silently corrupt/overwrite pre-existing target.
- **Gate G4:** P1 RDP launcher safely launches installed client without secrets in argv.
- **Gate G5:** P2 FreeRDP window interaction is validated before setting any V2.0 release date.

## 6. Sample GitHub issue template

```markdown
### Story
US-008: SSH password/key/agent authentication
### Requirements
FR-005, FR-006, SEC-xxx
### Scope
- Connect through SSH Transport trait
- Verify host key before authentication
- Emit typed errors
### Acceptance
- TC-004, TC-005, TC-006 pass
- No secrets logged
### Evidence
- Unit/integration logs redacted; screenshot of trust dialog
### Definition of Done
- Code review, tests, docs updated, no unresolved security issue
```


