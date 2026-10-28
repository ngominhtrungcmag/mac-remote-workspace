// @vitest-environment jsdom
import { render, cleanup } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { TerminalOutput } from "./TerminalOutput";

const { write, reset, resize, dispose } = vi.hoisted(() => ({ write: vi.fn(), reset: vi.fn(), resize: vi.fn(), dispose: vi.fn() }));
vi.mock("@xterm/xterm", () => ({ Terminal: class { open() {} write = write; reset = reset; resize = resize; dispose = dispose; } }));
afterEach(() => { cleanup(); vi.clearAllMocks(); });

it("passes control sequences to the terminal and appends subsequent output", () => {
  const { rerender } = render(<TerminalOutput label="terminal" columns={100} rows={30} output={'hello\x1b[2J'} />);
  expect(write).toHaveBeenCalledWith('hello\x1b[2J');
  rerender(<TerminalOutput label="terminal" columns={120} rows={36} output={'hello\x1b[2Jnew'} />);
  expect(write).toHaveBeenLastCalledWith('new');
  expect(resize).toHaveBeenLastCalledWith(120, 36);
  expect(reset).not.toHaveBeenCalled();
});
