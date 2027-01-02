# Native control and status review

The compiled GPUI theme and components, not the historical concept boards, are the source of truth. This baseline addresses FR-015 / NFR-007 / TC-013; it does not certify the full macOS UI.

| Pattern | Contract |
| --- | --- |
| Primary and secondary buttons | One emphasized next action per decision. The selected fill comes from the appearance swatch, never the element ID. Labels stay readable while hovering and pressing. A visible focus ring follows keyboard focus by default. |
| Disabled button | Same footprint as the enabled control. No activation handler, tab stop, hover or pressed state. Explain the missing prerequisite nearby. Do not merely dim a live action. |
| Connection and transfer state | Pair a readable label with an icon on its semantic surface: neutral for waiting/unavailable, info for in-progress, success for confirmed completion, warning for production/caution and danger for failure. Changing the accent must not change status meaning. |
| Density | Primary controls use 13px labels and a 32px minimum; compact controls use 12px labels and 28px height. Status labels are 12px, icons 13px and the icon-to-label gap is one 4px spacing unit. Keep full target, account and route visible at decisions. |
| Confirmation and empty/error states | Name the target and consequence. Offer a safe way back; never imply that connecting means connected. Reserve danger for failure/destructive intent and an information surface for normal progress. |

## Reproduce the component baseline

On a desktop with a working display, from the repository root:

```sh
cargo run --locked -p workspace-desktop -- --component-gallery-light
cargo run --locked -p workspace-desktop -- --component-gallery-dark
```

Each command opens **only** a 1280×800 native gallery window. It does not mount the workspace, open the inventory database, read credentials or start a connection. The Light and Dark controls change only this process. Check resting, pointer hover, pressed and keyboard focus on both; Tab and Shift-Tab must skip Upload. Read every status without relying on its color.

## Screens to review before accepting a visual change

Capture each state in **light and dark** at a logical 1280×800 on standard and Retina 2× displays. Keep the same OS build, scale, language and appearance on both sides of a before/after comparison. Name captures `<screen>-<state>-<appearance>-<scale>.png` and record the commit and logical window size. Use only a disposable OS account, synthetic fixtures and an approved local test server; never use a personal data directory or a production endpoint.

| Screen | Inspect |
| --- | --- |
| Hosts | Empty, populated and selected; long host label, environment and action fit. |
| SSH | Connecting, connected and interrupted; labels distinguish them, host/route stays visible. |
| Files | Empty listing, active/completed/failed transfers; controls fit and states remain legible with the Slate accent. |
| RDP sign-in / live | Disabled versus enabled action, focus order, cancel path, masked fields; no passwords or real endpoints in captures. |
| Settings | Appearance, keyboard focus and disabled PC preferences; verify names with VoiceOver on macOS. |

The gallery is a reproducible fixture, **not** a screenshot or proof of VoiceOver support. Native captures of the full listed screens remain a release review item under [#17](https://github.com/ngominhtrungcmag/remote-workspace/issues/17).


## Native screenshot matrix (#17, visual QA)

Review lens: Evon ui-ux at `d805b303fe8d93a925d58766b18fd0648b95d511`,
rules V1–V5 adapted for native GPUI. Existing components, theme tokens, accent,
layout and translation paths are the authority. No web reconstruction.

On a **disposable macOS 14+ account with an already authorized ScreenCaptureKit
session and enough display space**, build a clean source checkout:

```sh
cargo build --locked -p workspace-desktop
python3 scripts/capture-visual-qa.py \
  --binary target/debug/workspace-desktop \
  --commit "$(git rev-parse HEAD)" \
  --output .build/visual-qa-$(git rev-parse --short HEAD) \
  --attest-disposable --require-captures
```

For a smaller targeted review add repeated `--route`, `--width`, `--theme`
and/or `--locale` selectors. The default requests 160 combinations: ten states
× both light/dark × both EN/VI × four logical viewport sizes (720×620, 960×700,
1280×800, 1440×900). 720 is a diagnostic stress width below the shipping app's
960px minimum; this does not change the product's supported minimum. If the
actual window cannot reach the requested dimensions, the row is unmeasured
rather than silently using a smaller or scaled-up image.

| Case | Actual view and review focus |
| --- | --- |
| `components` | Existing GPUI gallery, statuses, disabled control, caution, semantic colors, spacing |
| `hosts-empty` | Actual Hosts empty state; identify the primary onboarding action |
| `hosts-populated` | Actual Hosts with six synthetic rows; long labels, selected/favorite, environment grouping, actions |
| `host-editor` | Actual edit overlay from selected synthetic host; clipping/primary-vs-secondary hierarchy |
| `palette` | Actual command palette overlay; discoverability, alignment, escape/cancel affordance |
| `terminal-empty` | Actual terminal without any started process or connection |
| `files-disconnected` | Actual Files disconnected screen; local/remote separation, unavailable actions |
| `pc-library` | Actual PC library with synthetic RDP metadata; no RDP session starts |
| `network` | Actual network/tunnel controls; no scan, probe, listeners or tunnel processes |
| `settings` | Actual appearance section; theme/locale toggle state, label hierarchy and consistency |

The debug-only flag is explicit; a release executable rejects it rather than
accidentally starting normal mode. Each fixture uses a temporary HOME/data/
config/cache, no auth/provider environment, no stored hosts or credentials,
no SSH agent, no Keychain requests, no network or RDP helper and no serial
enumeration. All sample endpoints end in `.invalid` (gallery documentation
host `.test`). The Desktop uses its real rendering path with in-memory host
fixtures and the isolated startup shared by replay. Mouse actions and
keystrokes are blocked; this is **snapshot-only**. Keep the account disposable,
do not interact with the window, and do not use a daily-use profile.

The collector waits for a real GPUI paint callback and reports GPUI's measured
logical viewport and backing scale. The separate Swift helper preflights
permission and uses ScreenCaptureKit's desktop-independent window filter,
selecting exactly the owned child PID and fixture title. There is no full-screen
capture fallback, no TCC modification, permission request, arbitrary window
selector, or generated placeholder. Uniform/transparent frames, failed
captures or nonmatching geometry remain `not-tested`. Capture attempts and
the whole matrix are bounded; partial results retain all missing rows. The
collector owns and stops only its launched fixture process.

Outputs: `manifest.json` binds the requested source commit, actual executable
SHA-256, platform, per-state viewport, observed scale and captured PNG hash.
`index.html` is an offline image index; click any capture for original pixels.
No raw logs or temporary profiles are published. Use `--require-captures` for
a nonzero exit when any requested row is missing. Without it, partial coverage
is inspectable. **Captured does not mean passed.**

### GitHub-hosted macOS runner

Run the manual [Native visual QA workflow](../../.github/workflows/native-visual-qa.yml)
from Actions after it exists on the default branch, or apply the
`visual-qa` label to an authorized PR to request one fixture run before merge.
It uses a single hosted `macos-15` runner, read-only contents, an unoptimized
developer executable, no publishing/signing/install step, and seven-day
artifact retention. No required CI matrix is enlarged; no release promotion
is triggered. Always inspect the artifact, even after a failed capture step.

WindowServer access and Screen Recording authorization vary by runner image.
Apple documents [window enumeration](https://developer.apple.com/documentation/coregraphics/cgwindowlistcopywindowinfo)
and [window-filtered capture](https://developer.apple.com/documentation/screencapturekit/capturing-screen-content-in-macos).
The runner-image project documents [historical permission issues](https://github.com/actions/runner-images/issues/14474)
and its [runner authorization configuration](https://github.com/actions/runner-images/blob/main/images/macos/scripts/build/configure-tccdb-macos.sh).
These establish feasibility, **not** successful capture in a specific job.
If preflight or the renderer is unavailable, keep the automated result missing
and use an authorized disposable Mac with the command above. Never relax
system permissions or upload a desktop screenshot to make a gate green.

### Evon-based visual review

Compare before/after with the same route, actual logical size, theme, locale,
backing scale, OS and architecture; build and capture each revision separately.
Use the index at actual image scale. Prioritize:

1. **Broken**: cropping/overlap, invisible required controls, unreadable contrast,
   overlay outside viewport, unsafe emphasis on destructive actions.
2. **Inconsistent**: shared controls diverge in height, rhythm, alignment,
   active/disabled appearance or semantic colors.
3. **Taste / hierarchy**: confusing primary action, noisy borders, empty space,
   duplicated labels, weak grouping. Don't change brand solely for novelty.

Record a row per issue with route, width, theme, locale, measured/observed/code-
only source, severity, specific fix and before/after PNG. Static images do not
prove hover/focus, dragging, keyboard order, VoiceOver, transport behavior,
performance, or a visual pass. Those need separate interactive tests on
authorized fixtures. Real SSH/SFTP/RDP live, trust/password forms and long
session states are outside this snapshot program; do not substitute a fake
connected state. No native screenshot is included until it has actually been
captured and inspected.
