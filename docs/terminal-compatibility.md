# Terminal appearance and compatibility evidence (#21)

Scope: FR-007, FR-008, FR-015, NFR-002, NFR-004; native Rust/GPUI source builds only. This is not a claim about a published release or full macOS TUI/IME interoperability.

## Appearance profile

**Settings → Terminal → Terminal appearance profile**:

- Preview system monospace or an installed curated monospace family, 12/14/16/18/20 px, Follow app/Dark/Light terminal colors, and Beam/Underline/Block cursor. Preview never sends input or changes the live PTY. The same font and grid metrics drive rendering, selection and resize when applied.
- Apply atomically saves versioned non-secret per-device metadata; Discard returns to the applied appearance. Reset defaults changes the preview; Apply is still required. A failed write keeps the previous applied profile. An unavailable saved font falls back to the existing platform monospace.
- Default is the former platform font, 14 px, Follow app, beam, 10,000 scrollback rows. A formerly saved `terminal-font-size` is read as the initial profile when no new profile exists; neither file is rewritten during load.
- Retained scrollback is **per new PTY**, fixed at parser creation: Off (0), 1,000, 5,000, 10,000 rows. There is no unlimited option. The next-session applied limit and actual selected-session limit are shown separately. Existing sessions retain their exact parser, history, host/account/route and process; applying appearance or resetting defaults never stops or reconnects them. Font changes may resize the existing PTY normally. No profile includes any terminal transcript, command, server, credential or process identifier.
- New explicit SSH, local shell, serial, duplicate/fallback starts use the applied row bound at start; no new session begins by applying a profile. This row limit is not a promise of a fixed byte count (column width and glyph storage vary).

## Fixture matrix

| Capability | Current evidence / limitation |
|---|---|
| ANSI basic / 16-color / 256-color / truecolor | Rust parser and styled-run regression tests; terminal-only light/dark palettes. |
| Alternate screen / scrollback | Separate bounded normal scrollback; automated parser checks and actual disposable local PTYs for Off/1,000 and unchanged original 10,000 session. |
| Keyboard and bracketed paste | Automated key translation and consent/atomic bounded paste tests; native shortcut and full-screen app behavior require manual QA. |
| SGR mouse | Automated bounds, mode and button/wheel tests; no full native TUI compatibility claim. |
| Unicode cells / wrapping / search | Automated CJK width, combining marks, exact copy across wrapping, cursor coordinates, Vietnamese case-insensitive search; platform font shaping and Vietnamese/CJK IME still require native tests. |
| OSC 8 hyperlinks | **Not supported.** Only visible label text remains; no clickable URL opener for any scheme. If implemented later, require scheme validation and explicit user action. |
| OSC 52 clipboard / title controls | **Not supported.** Clipboard query/write and title requests are discarded. No reply or OS action from OSC. User-confirmed ordinary copy/paste is separate. |
| Sixel / kitty graphics | **Not supported.** No image decoder, allocation or filesystem/clipboard integration in terminal output. Hostile synthetic DCS/APC payload remains non-rendered. |
| Synchronized updates / kitty keyboard / ligatures | Not verified as supported protocols; no compatibility claim. |
| Vim/Neovim, tmux, htop, real macOS font/IME/clipboard | Native manual acceptance pending; do not mark full #21 complete. |

## Hostile OSC resource regression

The pinned `vte 0.15.0` dependency is built with its default `std` feature. Its OSC parser accumulates arbitrary payload in a `Vec` before invoking callbacks, even though Remote Workspace does not act on OSC. A hostile PTY could otherwise retain a large unterminated OSC string. The streaming filter in `terminal/output.rs` discards unsupported OSC data before vt100, tracks only constant-size parser boundary state, survives split ESC/control sequences and cancellation/termination, and preserves adjacent UTF-8 and normal CSI output. No output-driven command execution or clipboard/file opener is added.

Regression tests (no network):

```sh
cargo test --locked -p workspace-core terminal::output
cargo test --locked -p workspace-core new_session_scrollback_caps
cargo test --locked -p workspace-core wide_and_combining_cells
cargo test --locked -p workspace-core unsupported_osc_links
```

The first test streams 16 MiB of synthetic OSC in 4 KiB chunks, including an ignored control within Escape. Direct OSC clipboard/query/link and unsupported-image tests assert there are no parser-generated replies, while an ordinary terminal status query still works. This is parser/transport evidence, not a claim that native OS clipboard or all malicious terminal behavior has been manually tested.

Optional **Linux-only RSS measurement** (no thresholds or hosted CI dependency), using the same exact filter and same pinned parser with a fixed synthetic 64 MiB payload, no real session:

```sh
cargo build --locked -p workspace-core --example osc_memory_probe
for mode in direct filtered direct filtered direct filtered; do
  python3 -c 'import resource, subprocess, sys; subprocess.run(sys.argv[1:], check=True); print(sys.argv[2], resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss, "KiB")' target/debug/examples/osc_memory_probe "$mode"
done
```

On a Linux development host, three isolated development-binary child measurements of this exact example gave a peak RSS of 66,660 / 66,724 / 66,660 KiB for direct parser versus 7,936 / 7,936 / 7,936 KiB for filtered parser. Values depend on allocator, process/runtime and OS; this compares one intentionally pathological payload, not application-wide RAM or a guaranteed saving. No production host or credential was involved.
