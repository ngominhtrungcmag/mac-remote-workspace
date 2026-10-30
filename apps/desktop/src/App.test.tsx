import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import App, {
  filterHostsInventory,
  isImeComposingKeyEvent,
  restoreTabsAsDisconnectedPlaceholders,
} from "./App";
import {
  type Host,
  IPC_COMMAND_TO_TAURI_HANDLER,
  type IpcTransport,
  decodeTerminalOutput,
  emitLocalIpcEvent,
  encodeTerminalInput,
  invokeIpc,
  listenIpcEvent,
  normalizeAppError,
  setIpcTransport,
} from "./shared/ipc/client";

const sampleHosts: Host[] = [
  {
    id: "host-prod-1",
    workspaceId: "ws-1",
    groupId: "grp-prod",
    displayName: "Prod Core Bastion",
    address: "10.20.1.10",
    environment: "production",
    tags: [
      {
        id: "tag-1",
        name: "bastion",
        updatedAt: "2026-10-27T00:00:00Z",
        version: 1,
      },
    ],
    profiles: [
      {
        id: "prof-prod-1",
        protocol: "ssh",
        port: 22,
        username: "sre-admin",
        authMethod: "private_key",
        hasCredentialRef: true,
        privateKeyFileName: "id_ed25519",
        version: 1,
      },
    ],
    createdAt: "2026-10-27T00:00:00Z",
    updatedAt: "2026-10-27T00:00:00Z",
    version: 1,
  },
  {
    id: "host-dev-1",
    workspaceId: "ws-1",
    groupId: "grp-dev",
    displayName: "Staging Worker Node",
    address: "192.168.10.55",
    environment: "staging",
    tags: [
      {
        id: "tag-2",
        name: "k8s-worker",
        updatedAt: "2026-10-27T00:00:00Z",
        version: 1,
      },
    ],
    profiles: [
      {
        id: "prof-dev-1",
        protocol: "ssh",
        port: 2222,
        username: "deploy",
        authMethod: "password",
        hasCredentialRef: true,
        version: 1,
      },
    ],
    createdAt: "2026-10-27T00:00:00Z",
    updatedAt: "2026-10-27T00:00:00Z",
    version: 1,
  },
];

describe("typed IPC facade and UTF-8 helpers", () => {
  it("maps all 37 IPC commands to deterministic Rust handler names", () => {
    expect(Object.keys(IPC_COMMAND_TO_TAURI_HANDLER)).toHaveLength(37);
    expect(IPC_COMMAND_TO_TAURI_HANDLER["workspace.list"]).toBe(
      "workspace_list",
    );
    expect(IPC_COMMAND_TO_TAURI_HANDLER["host.tags.set"]).toBe("host_tags_set");
    expect(IPC_COMMAND_TO_TAURI_HANDLER["ssh.trust_decision"]).toBe(
      "ssh_trust_decision",
    );
    expect(IPC_COMMAND_TO_TAURI_HANDLER["sftp.enqueue_transfer"]).toBe(
      "sftp_enqueue_transfer",
    );
    expect(IPC_COMMAND_TO_TAURI_HANDLER["ssh.tunnel_start"]).toBe(
      "ssh_tunnel_start",
    );
  });

  it("round-trips UTF-8 terminal bytes and base64 chunks", () => {
    const sample = "Xin chào Tiếng Việt 🚀\n";
    const bytes = encodeTerminalInput(sample);
    const base64 = globalThis.btoa(String.fromCharCode(...bytes));
    expect(decodeTerminalOutput(base64)).toBe(sample);
  });

  it("dispatches commands and events through an injected IPC transport", async () => {
    const invoked: string[] = [];
    const mockTransport: IpcTransport = {
      async invoke(command) {
        invoked.push(command);
        return [] as never;
      },
      async listen(event, handler) {
        return listenIpcEventFallback(event, handler);
      },
    };

    async function listenIpcEventFallback<
      E extends Parameters<typeof emitLocalIpcEvent>[0],
    >(
      event: E,
      handler: (payload: Parameters<typeof emitLocalIpcEvent<E>>[1]) => void,
    ) {
      setIpcTransport(null);
      const unlisten = await listenIpcEvent(event, handler);
      setIpcTransport(mockTransport);
      return unlisten;
    }

    setIpcTransport(mockTransport);
    const list = await invokeIpc("workspace.list");
    expect(list).toEqual([]);
    expect(invoked).toEqual(["workspace.list"]);

    setIpcTransport(null);
    const receivedStatuses: string[] = [];
    const unlisten = await listenIpcEvent("session.statusChanged", (evt) => {
      receivedStatuses.push(evt.status);
    });
    emitLocalIpcEvent("session.statusChanged", {
      sessionId: "sess-1",
      status: "connected",
    });
    unlisten();
    expect(receivedStatuses).toEqual(["connected"]);
  });

  it("normalizes structured AppError and unknown exceptions safely", () => {
    const structured = normalizeAppError({
      code: "HOST_KEY_MISMATCH",
      message: "Fingerprint mismatch detected",
      retryable: false,
    });
    expect(structured.code).toBe("HOST_KEY_MISMATCH");

    const generic = normalizeAppError(new Error("boom"));
    expect(generic.code).toBe("UNEXPECTED_INTERNAL");
    expect(generic.message).toBe("boom");
  });
});

describe("inventory filtering, IME composition guard, and tab restoration (TC-002, TC-011)", () => {
  it("filters hosts case-insensitively by name, address, username, tag, and group", () => {
    expect(filterHostsInventory(sampleHosts, "all", "BASTION")).toHaveLength(1);
    expect(filterHostsInventory(sampleHosts, "all", "deploy")).toHaveLength(1);
    expect(filterHostsInventory(sampleHosts, "all", "192.168.10")).toHaveLength(
      1,
    );
    expect(filterHostsInventory(sampleHosts, "grp-prod", "")).toHaveLength(1);
    expect(
      filterHostsInventory(sampleHosts, "grp-prod", "deploy"),
    ).toHaveLength(0);
  });

  it("restores saved layout tabs strictly as disconnected placeholders (FR-012 / TC-011)", () => {
    const restored = restoreTabsAsDisconnectedPlaceholders({
      version: 1,
      activeTabId: "tab-1",
      tabs: [
        { id: "tab-1", kind: "terminal", profileId: "prof-prod-1" },
        { id: "tab-2", kind: "sftp", profileId: "prof-dev-1" },
      ],
    });
    expect(restored).toHaveLength(2);
    expect(restored[0].status).toBe("restored_disconnected");
    expect(restored[0].sessionId).toBeNull();
    expect(restored[1].status).toBe("restored_disconnected");
  });

  it("guards single-line Enter submission during IME composition", () => {
    expect(isImeComposingKeyEvent({ isComposing: true, keyCode: 13 })).toBe(
      true,
    );
    expect(isImeComposingKeyEvent({ isComposing: false, keyCode: 229 })).toBe(
      true,
    );
    expect(
      isImeComposingKeyEvent({
        nativeEvent: { isComposing: false },
        isComposing: false,
        keyCode: 13,
      }),
    ).toBe(false);
  });
});

describe("Mac Remote Workspace UI surfaces (TC-001..TC-018)", () => {
  it("keeps the session before transfers and host details, even without an SFTP tab (FR-010/015)", () => {
    const html = renderToStaticMarkup(
      <App
        initialState={{
          hosts: sampleHosts,
          transfers: [
            {
              id: "job-background",
              connectionProfileId: "prof-prod-1",
              direction: "upload",
              remotePath: "/tmp/release.tar.gz",
              bytesTransferred: 2048,
              bytesTotal: 4096,
              status: "running",
            },
          ],
        }}
      />,
    );
    const stage = html.indexOf('id="session-stage"');
    const queue = html.indexOf('aria-label="SFTP Transfer Queue"');
    const details = html.indexOf('aria-label="Selected host profile"');
    expect(stage).toBeGreaterThan(-1);
    expect(queue).toBeGreaterThan(stage);
    expect(details).toBeGreaterThan(queue);
    expect(html).toContain("/tmp/release.tar.gz");
    expect(html).toContain("2048 / 4096 B");
  });

  it("renders inventory, PRODUCTION badges, and opaque Keychain references without leaking secrets", () => {
    const html = renderToStaticMarkup(
      <App
        initialState={{
          workspaces: [
            {
              id: "ws-1",
              name: "Core Infrastructure",
              color: "#0f5cc0",
              createdAt: "2026-10-27T00:00:00Z",
              updatedAt: "2026-10-27T00:00:00Z",
              version: 1,
            },
          ],
          hosts: sampleHosts,
          credentials: [
            {
              id: "cred-1",
              label: "Prod Bastion Key Passphrase",
              kind: "key_passphrase",
            },
          ],
        }}
      />,
    );

    expect(html).toContain("Mac Remote Workspace");
    expect(html).toContain("Prod Core Bastion");
    expect(html).toContain("PRODUCTION");
    expect(html).not.toContain("cred-1");
    expect(html).toContain("Credentials");
  });

  it("renders RDP as external launch only, without SSH/SFTP controls (FR-016)", () => {
    const html = renderToStaticMarkup(
      <App
        initialState={{
          hosts: [
            {
              ...sampleHosts[0],
              profiles: [
                {
                  id: "rdp-1",
                  protocol: "rdp",
                  port: 3389,
                  username: "Administrator",
                  authMethod: "external",
                  hasCredentialRef: false,
                  version: 1,
                },
              ],
            },
          ],
        }}
      />,
    );
    expect(html).toContain("Open in Windows App");
    expect(html).toContain("Copy endpoint");
    expect(html).toContain("Sign in inside Windows App");
    expect(html).not.toContain(">Connect SSH<");
    expect(html).not.toContain(">Open SFTP<");
    expect(html).not.toContain("Administrator@");
  });

  it("renders restored tab placeholders as disconnected until explicit user action (TC-011)", () => {
    const html = renderToStaticMarkup(
      <App
        initialState={{
          hosts: sampleHosts,
          tabs: [
            {
              id: "tab-restored-1",
              kind: "terminal",
              profileId: "prof-prod-1",
              sessionId: null,
              status: "restored_disconnected",
              remotePath: ".",
              columns: 100,
              rows: 30,
            },
          ],
          activeTabId: "tab-restored-1",
        }}
      />,
    );

    expect(html).toContain("Restored tab placeholder — not connected");
    expect(html).toContain("Connect Now");
  });

  it("renders active PRODUCTION SSH terminal with high-contrast warning banner (BR-02, TC-006)", () => {
    const html = renderToStaticMarkup(
      <App
        initialState={{
          hosts: sampleHosts,
          tabs: [
            {
              id: "tab-ssh-1",
              kind: "terminal",
              profileId: "prof-prod-1",
              sessionId: "sess-prod-1",
              status: "connected",
              remotePath: ".",
              columns: 120,
              rows: 36,
            },
          ],
          activeTabId: "tab-ssh-1",
          terminalBuffers: {
            "sess-prod-1": "sre-admin@bastion:~$ uptime\n10:20 up 42 days",
          },
        }}
      />,
    );

    expect(html).toContain("PRODUCTION ENVIRONMENT WARNING");
    expect(html).toContain("SSH Terminal Output");
    expect(html).toContain("PTY: 120x36");
  });

  it("renders SFTP directory browser with SYMLINK badge, transfer queue, and trust/confirmation dialogs (TC-004, TC-008, TC-018)", () => {
    const html = renderToStaticMarkup(
      <App
        initialState={{
          hosts: sampleHosts,
          tabs: [
            {
              id: "tab-sftp-1",
              kind: "sftp",
              profileId: "prof-dev-1",
              sessionId: "sess-dev-1",
              status: "connected",
              remotePath: "/var/www",
              columns: 100,
              rows: 30,
            },
          ],
          activeTabId: "tab-sftp-1",
          sftpEntriesBySession: {
            "sess-dev-1": [
              {
                name: "release.tar.gz",
                path: "/var/www/release.tar.gz",
                kind: "file",
                size: 4096,
                permissions: "0644",
                modifiedAt: "1730000000",
              },
              {
                name: "current",
                path: "/var/www/current",
                kind: "symlink",
                size: 12,
                permissions: "0777",
                modifiedAt: "1730000000",
              },
            ],
          },
          transfers: [
            {
              id: "job-1",
              connectionProfileId: "prof-dev-1",
              direction: "upload",
              remotePath: "/var/www/release.tar.gz",
              bytesTransferred: 2048,
              bytesTotal: 4096,
              status: "running",
            },
          ],
          trustChallenge: {
            requestId: "req-trust-1",
            sessionId: "sess-dev-1",
            profileId: "prof-dev-1",
            endpoint: "192.168.10.55",
            port: 2222,
            keyAlgorithm: "ssh-ed25519",
            fingerprintSha256: "SHA256:abcd1234efgh5678",
            expiresAt: "1730000060",
          },
          pendingConfirmation: {
            challenge: {
              confirmationToken: "tok-confirm-1",
              action: "sftp.delete",
              summary: "Confirm action sftp.delete on /var/www/release.tar.gz",
              expiresAt: "1730000120",
            },
            description: "Delete remote entry /var/www/release.tar.gz",
          },
        }}
      />,
    );

    expect(html).toContain("SYMLINK (NO RECURSE)");
    expect(html).toContain("2048 / 4096 B");
    // Modal behavior and trust rejection are covered in App.interactions.test.tsx.
    expect(html).not.toContain("tok-confirm-1");
  });
});
