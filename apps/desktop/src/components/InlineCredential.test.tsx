// @vitest-environment jsdom
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import { setIpcTransport, type IpcTransport } from "../shared/ipc/client";
import { InlineCredential } from "./InlineCredential";

afterEach(() => {
  cleanup();
  setIpcTransport(null);
});

it("saves a masked secret to Keychain and returns only its reference", async () => {
  const credential = { id: "cred-1", label: "deploy@localhost", kind: "password" as const };
  const invoke = vi.fn<IpcTransport["invoke"]>().mockResolvedValue(credential);
  setIpcTransport({ invoke, listen: async () => () => {} });
  const onStored = vi.fn();
  render(<InlineCredential kind="password" label="deploy@localhost" onStored={onStored} onError={vi.fn()} />);
  const input = screen.getByLabelText("New SSH password") as HTMLInputElement;
  expect(input.type).toBe("password");
  const user = userEvent.setup();
  await user.type(input, "local-test-secret");
  await user.click(screen.getByRole("button", { name: "Save to Keychain" }));
  await waitFor(() => expect(onStored).toHaveBeenCalledWith(credential));
  expect(invoke).toHaveBeenCalledWith("credentials.store", { kind: "password", label: "deploy@localhost", value: "local-test-secret" });
  expect(input.value).toBe("");
});

it("clears a rejected secret and reports Keychain failure without selecting a reference", async () => {
  const error = { code: "KEYCHAIN_LOCKED", message: "Keychain is locked", retryable: true };
  const invoke = vi.fn<IpcTransport["invoke"]>().mockRejectedValue(error);
  setIpcTransport({ invoke, listen: async () => () => {} });
  const onStored = vi.fn();
  const onError = vi.fn();
  render(<InlineCredential kind="key_passphrase" label="deploy@localhost" onStored={onStored} onError={onError} />);
  const user = userEvent.setup();
  await user.type(screen.getByLabelText("New key passphrase"), "local-test-passphrase");
  await user.click(screen.getByRole("button", { name: "Save to Keychain" }));
  await waitFor(() => expect(onError).toHaveBeenCalled());
  expect(onStored).not.toHaveBeenCalled();
  expect((screen.getByLabelText("New key passphrase") as HTMLInputElement).value).toBe("");
});

it("blocks duplicate saves while Keychain is pending and discards unsaved input on unmount", async () => {
  let finish!: (value: never) => void;
  const invoke = vi.fn<IpcTransport["invoke"]>().mockImplementation(() => new Promise((resolve) => { finish = resolve; }));
  setIpcTransport({ invoke, listen: async () => () => {} });
  const props = { kind: "password" as const, label: "deploy@localhost", onStored: vi.fn(), onError: vi.fn() };
  const view = render(<InlineCredential {...props} />);
  const user = userEvent.setup();
  await user.type(screen.getByLabelText("New SSH password"), "disposable-secret");
  await user.click(screen.getByRole("button", { name: "Save to Keychain" }));
  const button = screen.getByRole("button", { name: "Saving to Keychain…" }) as HTMLButtonElement;
  expect(button.disabled).toBe(true);
  await user.click(button);
  expect(invoke).toHaveBeenCalledTimes(1);
  finish({ id: "cred-1", kind: "password", label: props.label } as never);
  await waitFor(() => expect(props.onStored).toHaveBeenCalled());
  await user.type(screen.getByLabelText("New SSH password"), "unsaved-secret");
  view.unmount();
  render(<InlineCredential {...props} />);
  expect((screen.getByLabelText("New SSH password") as HTMLInputElement).value).toBe("");
});
