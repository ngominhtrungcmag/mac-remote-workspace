// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { listenIpcEvent } from "./client";

afterEach(() => { delete window.__TAURI_INTERNALS__; });

it("uses valid Tauri event names and delivers session events", async () => {
  let callback: ((event: { event: string; id: number; payload: unknown }) => void) | undefined;
  const invoke = vi.fn(async (_command: string, args?: Record<string, unknown>) => {
    if (typeof args?.event === "string" && !/^[\w/:-]+$/.test(args.event)) throw new Error("invalid event name");
    return 1;
  });
  window.__TAURI_INTERNALS__ = { invoke, transformCallback: (cb) => { callback = cb; return 1; } };
  const handler = vi.fn();
  const unlisten = await listenIpcEvent("session.statusChanged", handler);
  expect(invoke).toHaveBeenCalledWith("plugin:event|listen", expect.objectContaining({ event: "session:statusChanged" }));
  callback?.({ event: "session:statusChanged", id: 1, payload: { sessionId: "s", status: "connecting" } });
  expect(handler).toHaveBeenCalledWith({ sessionId: "s", status: "connecting" });
  unlisten();
});
