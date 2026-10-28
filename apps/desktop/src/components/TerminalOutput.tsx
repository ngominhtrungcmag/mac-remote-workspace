import { useEffect, useRef } from "react";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";

export function TerminalOutput({ output, label, columns, rows }: { output: string; label: string; columns: number; rows: number }) {
  const container = useRef<HTMLDivElement>(null);
  const terminal = useRef<Terminal | null>(null);
  const previous = useRef("");

  useEffect(() => {
    const instance = new Terminal({ cols: 100, rows: 30, disableStdin: true, theme: { background: "#0f1724" } });
    instance.open(container.current!);
    terminal.current = instance;
    return () => { instance.dispose(); terminal.current = null; previous.current = ""; };
  }, []);

  useEffect(() => {
    terminal.current?.resize(columns, rows);
  }, [columns, rows]);

  useEffect(() => {
    const instance = terminal.current;
    if (!instance) return;
    if (output.startsWith(previous.current)) {
      instance.write(output.slice(previous.current.length));
    } else {
      instance.reset();
      instance.write(output);
    }
    previous.current = output;
  }, [output]);

  return <div ref={container} aria-label={label} className="max-h-[400px] overflow-auto bg-terminal p-3.5" />;
}
