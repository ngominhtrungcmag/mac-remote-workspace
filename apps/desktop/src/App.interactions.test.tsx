// @vitest-environment jsdom
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import {
  setIpcTransport,
  type Host,
  type IpcTransport,
  type Workspace,
} from "./shared/ipc/client";

vi.mock("./components/TerminalOutput", () => ({ TerminalOutput: () => null }));

const workspace: Workspace = {
  id: "w",
  name: "Operations",
  color: null,
  version: 1,
  createdAt: "",
  updatedAt: "",
};
const windows: Host = {
  id: "h",
  workspaceId: "w",
  groupId: null,
  displayName: "Windows Finance",
  address: "127.0.0.1",
  environment: "production",
  tags: [],
  profiles: [
    {
      id: "rdp",
      protocol: "rdp",
      port: 3389,
      username: "Administrator",
      authMethod: "external",
      hasCredentialRef: false,
      version: 1,
    },
  ],
  createdAt: "",
  updatedAt: "",
  version: 1,
};
const invoke = vi.fn<IpcTransport["invoke"]>();

// jsdom lacks the pointer/scroll APIs used by Radix Select; Chrome coverage runs separately.
HTMLElement.prototype.hasPointerCapture = () => false;
HTMLElement.prototype.setPointerCapture = () => {};
HTMLElement.prototype.releasePointerCapture = () => {};
HTMLElement.prototype.scrollIntoView = () => {};

beforeEach(() => {
  invoke.mockImplementation(async (command) => {
    const result =
      command === "workspace.list"
        ? [workspace]
        : command === "host.list"
          ? [windows]
          : command === "rdp.launch_external"
            ? { operationId: "op", status: "launched" }
            : command === "rdp.client_status"
              ? { available: false, clientName: "Windows App" }
              : [];
    return result as never;
  });
  setIpcTransport({ invoke, listen: async () => () => {} });
});
afterEach(() => {
  cleanup();
  setIpcTransport(null);
  vi.clearAllMocks();
});

function mount() {
  return render(
    <App initialState={{ workspaces: [workspace], hosts: [windows] }} />,
  );
}

function mountWithHost(host: Host) {
  return render(<App initialState={{ workspaces: [workspace], hosts: [host] }} />);
}

describe("SSH session events", () => {
  it("keeps a status received before the connect response", async () => {
    const sshHost: Host = { ...windows, profiles: [{ ...windows.profiles[0], id: "ssh", protocol: "ssh", port: 22, authMethod: "password" }] };
    let statusHandler: ((event: { sessionId: string; status: "connecting" }) => void) | undefined;
    invoke.mockImplementation(async (command) => {
      if (command === "ssh.connect") {
        statusHandler?.({ sessionId: "session", status: "connecting" });
        return { sessionId: "session", operationId: "op", status: "resolving" } as never;
      }
      return (command === "workspace.list" ? [workspace] : command === "host.list" ? [sshHost] : []) as never;
    });
    setIpcTransport({ invoke, listen: async (event, handler) => {
      if (event === "session.statusChanged") statusHandler = handler as typeof statusHandler;
      return () => {};
    } });
    render(<App initialState={{ workspaces: [workspace], hosts: [sshHost] }} />);
    await waitFor(() => expect(statusHandler).toBeDefined());
    await userEvent.click(screen.getByRole("button", { name: "Connect SSH" }));
    await waitFor(() => expect(screen.getAllByText("connecting").length).toBeGreaterThan(0));
    await userEvent.click(screen.getByRole("button", { name: "Reconnect" }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("ssh.disconnect", { sessionId: "session" }),
    );
    const calls = invoke.mock.calls.map(([command]) => command);
    expect(calls.indexOf("ssh.connect")).toBeLessThan(
      calls.lastIndexOf("ssh.connect"),
    );
    expect(calls.lastIndexOf("ssh.disconnect")).toBeGreaterThan(
      calls.indexOf("ssh.connect"),
    );
    expect(calls.lastIndexOf("ssh.disconnect")).toBeLessThan(
      calls.lastIndexOf("ssh.connect"),
    );
  });

  it("starts and stops a local tunnel for the active SSH session", async () => {
    const sshHost: Host = {
      ...windows,
      profiles: [
        {
          ...windows.profiles[0],
          id: "ssh",
          protocol: "ssh",
          port: 22,
          authMethod: "password",
        },
      ],
    };
    let statusHandler:
      | ((event: { sessionId: string; status: "connected" }) => void)
      | undefined;
    invoke.mockImplementation(async (command) => {
      if (command === "ssh.connect") {
        return { sessionId: "session", operationId: "op", status: "resolving" } as never;
      }
      if (command === "ssh.tunnel_start") {
        return {
          id: "tunnel",
          sessionId: "session",
          localAddress: "127.0.0.1",
          localPort: 15432,
          remoteHost: "db.internal",
          remotePort: 5432,
          status: "listening",
        } as never;
      }
      if (command === "ssh.tunnel_stop") return { ok: true } as never;
      return (
        command === "workspace.list"
          ? [workspace]
          : command === "host.list"
            ? [sshHost]
            : []
      ) as never;
    });
    setIpcTransport({
      invoke,
      listen: async (event, handler) => {
        if (event === "session.statusChanged") {
          statusHandler = handler as typeof statusHandler;
        }
        return () => {};
      },
    });
    mountWithHost(sshHost);
    const user = userEvent.setup();
    await waitFor(() => expect(statusHandler).toBeDefined());
    await user.click(screen.getByRole("button", { name: "Connect SSH" }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("ssh.connect", { profileId: "ssh" }),
    );
    await act(async () =>
      statusHandler?.({ sessionId: "session", status: "connected" }),
    );

    await user.click(screen.getByRole("button", { name: "New tunnel" }));
    await user.type(screen.getByRole("spinbutton", { name: "Local port" }), "15432");
    await user.type(screen.getByRole("textbox", { name: "Remote destination host" }), "db.internal");
    await user.type(screen.getByRole("spinbutton", { name: "Remote port" }), "5432");
    await user.click(screen.getByRole("button", { name: "Start tunnel" }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("ssh.tunnel_start", {
        sessionId: "session",
        localPort: 15432,
        remoteHost: "db.internal",
        remotePort: 5432,
      }),
    );
    await user.click(
      screen.getByRole("button", { name: "Stop tunnel on local port 15432" }),
    );
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("ssh.tunnel_stop", {
        sessionId: "session",
        tunnelId: "tunnel",
      }),
    );
  });
});

describe("RDP and management interactions", () => {
  it("launches only the selected profile and reports launched without claiming connected", async () => {
    mount();
    await userEvent.click(
      screen.getByRole("button", { name: "Open in Windows App" }),
    );
    await waitFor(() =>
      expect(
        screen.getByText(
          "Windows App launched · connection status unavailable",
        ),
      ).toBeDefined(),
    );
    expect(invoke).toHaveBeenCalledWith("rdp.launch_external", {
      profileId: "rdp",
    });
    expect(
      invoke.mock.calls.some(([command]) => command === "ssh.connect"),
    ).toBe(false);
  });

  it("selects the newly attached RDP profile after saving", async () => {
    const savedProfile = {
      ...windows.profiles[0],
      id: "rdp-new",
      username: "FinanceAdmin",
    };
    let inventory = [windows];
    invoke.mockImplementation(async (command) => {
      if (command === "profile.upsert") {
        inventory = [
          { ...windows, profiles: [...windows.profiles, savedProfile] },
        ];
        return savedProfile as never;
      }
      return (
        command === "workspace.list"
          ? [workspace]
          : command === "host.list"
            ? inventory
            : []
      ) as never;
    });
    mount();
    const user = userEvent.setup();
    await user.click(
      screen.getByRole("button", { name: "Edit host / profiles" }),
    );
    await user.click(
      screen.getByRole("combobox", { name: "Profile protocol" }),
    );
    await user.click(screen.getByRole("option", { name: "Windows RDP" }));
    const username = screen.getByRole("textbox", { name: "Profile Username" });
    await user.clear(username);
    await user.type(username, "FinanceAdmin");
    await user.click(
      screen.getByRole("button", { name: "Attach RDP profile" }),
    );
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.getByText("FinanceAdmin", { selector: "dd" })).toBeDefined();
    expect(invoke).toHaveBeenCalledWith("profile.upsert", {
      hostId: "h",
      protocol: "rdp",
      port: 3389,
      username: "FinanceAdmin",
      authMethod: "external",
    });
  });

  it("offers endpoint copy after a missing client, without credentials", async () => {
    invoke.mockImplementation(async (command) => {
      if (command === "rdp.launch_external")
        throw {
          code: "RDP_CLIENT_MISSING",
          message: "Install Windows App",
          retryable: true,
        };
      return (
        command === "workspace.list"
          ? [workspace]
          : command === "host.list"
            ? [windows]
            : []
      ) as never;
    });
    mount();
    const user = userEvent.setup();
    await user.click(
      screen.getByRole("button", { name: "Open in Windows App" }),
    );
    await screen.findByRole("alert");
    await user.click(screen.getByRole("button", { name: "Copy endpoint" }));
    expect(await navigator.clipboard.readText()).toBe("127.0.0.1:3389");
    expect(screen.getByText("Copied")).toBeDefined();
  });

  it("uses a shadcn modal for host management and can dismiss it", async () => {
    mount();
    await userEvent.click(screen.getByRole("button", { name: "Add host" }));
    expect(screen.getByRole("dialog").textContent).toContain(
      "Host & connection profiles",
    );
    expect(screen.getByRole("textbox", { name: "Host Address" })).toBeDefined();
    await userEvent.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("closes credential management before showing a destructive confirmation and clears secret input", async () => {
    invoke.mockImplementation(async (command) => {
      if (command === "workspace.list") return [workspace] as never;
      if (command === "host.list") return [windows] as never;
      if (command === "credentials.list")
        return [{ id: "c", label: "Test key", kind: "password" }] as never;
      if (command === "confirmation.prepare")
        return {
          confirmationToken: "internal",
          action: "credentials.remove",
          summary: "Remove test key",
          expiresAt: "later",
        } as never;
      return [] as never;
    });
    mount();
    const user = userEvent.setup();
    await user.click(screen.getByRole("button", { name: "Credentials" }));
    await user.type(
      screen.getByLabelText("Secret Value"),
      "fixture-only-not-a-real-secret",
    );
    await user.click(await screen.findByRole("button", { name: "Remove" }));
    await waitFor(() => expect(screen.getAllByRole("dialog")).toHaveLength(1));
    expect(screen.getByRole("dialog").textContent).toContain(
      "Confirm Destructive Operation",
    );
    await user.click(screen.getByRole("button", { name: "Cancel" }));
    await user.click(screen.getByRole("button", { name: "Credentials" }));
    expect(screen.getByLabelText<HTMLInputElement>("Secret Value").value).toBe(
      "",
    );
  });

  it("rejects a pending unknown host on Escape and never exposes confirmation tokens", async () => {
    render(
      <App
        initialState={{
          workspaces: [workspace],
          hosts: [windows],
          trustChallenge: {
            requestId: "req",
            sessionId: "ssh-session",
            profileId: "ssh",
            endpoint: "localhost",
            port: 22,
            keyAlgorithm: "ssh-ed25519",
            fingerprintSha256: "SHA256:verify-me",
            expiresAt: "later",
          },
        }}
      />,
    );
    expect(screen.getByRole("dialog").textContent).toContain(
      "SHA256:verify-me",
    );
    await userEvent.keyboard("{Escape}");
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("ssh.trust_decision", {
        requestId: "req",
        decision: "reject",
      }),
    );
    cleanup();
    render(
      <App
        initialState={{
          pendingConfirmation: {
            description: "Delete host",
            challenge: {
              confirmationToken: "internal-token",
              action: "host.delete",
              summary: "Delete test host",
              expiresAt: "later",
            },
          },
        }}
      />,
    );
    expect(screen.getByRole("dialog").textContent).toContain(
      "Confirm Destructive Operation",
    );
    expect(screen.getByRole("dialog").textContent).not.toContain(
      "internal-token",
    );
  });
});

it("keeps background transfers cancellable outside SFTP and reports cancellation failure (FR-010)", async () => {
  const previousInvoke = invoke.getMockImplementation()!;
  invoke.mockImplementation(async (command, request) => {
    if (command === "transfer.list")
      return [
        {
          id: "transfer-background",
          connectionProfileId: "rdp",
          direction: "upload",
          remotePath: "/tmp/release.tar.gz",
          bytesTransferred: 10,
          bytesTotal: 100,
          status: "running",
        },
      ] as never;
    if (command === "sftp.cancel_transfer")
      throw {
        code: "TRANSFER_CANCEL_FAILED",
        message: "Could not cancel transfer.",
        retryable: true,
      };
    return previousInvoke(command, request);
  });
  mount();
  const user = userEvent.setup();
  await user.click(
    await screen.findByRole("button", { name: /^Cancel$/ }),
  );
  expect(invoke).toHaveBeenCalledWith("sftp.cancel_transfer", {
    jobId: "transfer-background",
  });
  await waitFor(() =>
    expect(screen.getByRole("alert").textContent).toContain(
      "Could not cancel transfer.",
    ),
  );
});

it("attaches an SSH profile using the credential saved inline, without sending its secret to the profile", async () => {
  const credential = { id: "ssh-credential", label: "root@127.0.0.1", kind: "password" };
  const profile = {
    id: "ssh-new", protocol: "ssh", port: 22, username: "root",
    authMethod: "password", hasCredentialRef: true, version: 1,
  };
  let inventory = [windows];
  invoke.mockImplementation(async (command) => {
    if (command === "credentials.store") return credential as never;
    if (command === "profile.upsert") {
      inventory = [{ ...windows, profiles: [...windows.profiles, profile as Host["profiles"][number]] }];
      return profile as never;
    }
    return (command === "workspace.list" ? [workspace]
      : command === "host.list" ? inventory
      : command === "credentials.list" ? [credential] : []) as never;
  });
  mount();
  const user = userEvent.setup();
  await user.click(screen.getByRole("button", { name: "Edit host / profiles" }));
  await user.type(screen.getByLabelText("New SSH password"), "local-inline-test-secret");
  await user.click(screen.getByRole("button", { name: "Save to Keychain" }));
  await waitFor(() => expect(screen.getByRole("combobox", { name: "Keychain Credential Reference" }).textContent).toContain("root@127.0.0.1"));
  await user.click(screen.getByRole("button", { name: "Attach SSH profile" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(invoke).toHaveBeenCalledWith("profile.upsert", {
    hostId: "h", protocol: "ssh", port: 22, username: "root",
    authMethod: "password", credentialRefId: "ssh-credential",
  });
  expect(screen.getByText("root", { selector: "dd" })).toBeDefined();
});
