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
