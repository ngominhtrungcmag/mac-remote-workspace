// @vitest-environment jsdom
import { cleanup, render, screen, fireEvent } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import App from "./App";

// Radix Select uses pointer APIs absent from jsdom.
HTMLElement.prototype.hasPointerCapture = () => false;
HTMLElement.prototype.setPointerCapture = () => {};
HTMLElement.prototype.releasePointerCapture = () => {};
HTMLElement.prototype.scrollIntoView = () => {};

afterEach(() => {
  cleanup();
  localStorage.clear();
  vi.restoreAllMocks();
});

it("switches languages in settings, preserves input and restores the saved choice", async () => {
  const view = render(<App />);
  fireEvent.change(screen.getByRole("searchbox"), {
    target: { value: "my server" },
  });
  fireEvent.click(screen.getByRole("button", { name: "Settings" }));
  fireEvent.click(screen.getByRole("combobox", { name: "Language" }));
  fireEvent.click(await screen.findByRole("option", { name: "Tiếng Việt" }));
  expect(screen.getByRole("dialog").textContent).toContain("Cài đặt");
  expect(document.documentElement.lang).toBe("vi");
  expect(localStorage.getItem("mrw.language")).toBe("vi");
  fireEvent.click(screen.getByRole("button", { name: "Đóng" }));
  expect((screen.getByRole("searchbox") as HTMLInputElement).value).toBe(
    "my server",
  );
  view.unmount();
  render(<App />);
  fireEvent.click(screen.getByRole("button", { name: "Cài đặt" }));
  fireEvent.click(screen.getByRole("combobox", { name: "Ngôn ngữ" }));
  fireEvent.click(await screen.findByRole("option", { name: "English" }));
  expect(document.documentElement.lang).toBe("en");
  expect(screen.getByRole("dialog").textContent).toContain("Settings");
});

it("uses English for an invalid saved language and still switches if storage is blocked", async () => {
  localStorage.setItem("mrw.language", "invalid");
  vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
    throw new Error("blocked");
  });
  render(<App />);
  fireEvent.click(screen.getByRole("button", { name: "Settings" }));
  fireEvent.click(screen.getByRole("combobox", { name: "Language" }));
  fireEvent.click(await screen.findByRole("option", { name: "Tiếng Việt" }));
  expect(document.documentElement.lang).toBe("vi");
});

it("falls back to English when reading storage is denied", () => {
  vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
    throw new Error("blocked");
  });
  render(<App />);
  expect(screen.getByRole("button", { name: "Settings" })).toBeTruthy();
  expect(document.documentElement.lang).toBe("en");
});

it("translates host-key controls without changing the fingerprint or allowing automatic trust", () => {
  localStorage.setItem("mrw.language", "vi");
  render(
    <App
      initialState={{
        trustChallenge: {
          requestId: "request-1",
          sessionId: "session-1",
          profileId: "profile-1",
          endpoint: "127.0.0.1",
          port: 22,
          keyAlgorithm: "ssh-ed25519",
          fingerprintSha256: "SHA256:unchanged",
          expiresAt: "2026-10-28T00:00:00Z",
        },
      }}
    />,
  );
  expect(screen.getByRole("dialog").textContent).toContain("SHA256:unchanged");
  expect(screen.getByRole("button", { name: "Từ chối kết nối" })).toBe(
    document.activeElement,
  );
  expect(
    screen.getByRole("button", { name: "Tin cậy một lần (chỉ phiên này)" }),
  ).toBeTruthy();
  expect(
    screen.getByRole("button", { name: "Tin cậy và ghim khóa máy chủ" }),
  ).toBeTruthy();
});
