# Adoption and launch evidence (#4, #40)

Scope: US-001/003/004/006/008/011/016, FR-001/003/005/006/009/014, TC-001/002/003/006/008, SEC-T02/03/06, UJ-01. Native shell onboarding plus user docs, issue forms; no transport/credential/import-engine changes, network or release automation changes.

Evon UI review adapted to native GPUI: use existing buttons, empty state and theme. Current main already moved replay from Sessions to a developer palette action (#43); don't put it back. First-run choices should be visible with one primary add action and secondary import/quick connection actions, wrap in narrow windows and hide unsupported quick SSH on Windows. Review focus, narrow window and bilingual labels with a real GPUI build before declaring done.

The adoption surface should deliver evidence, not marketing promises:

- [x] Above-fold preview CTA and honest platform/release boundaries, first-connection docs, migration comparison, feedback forms.
- [ ] Capture four truthful screenshots (empty state/host inventory, SSH, contextual SFTP, RDP labeled external or experimental) on named build and platform. Use a controlled fixture, no real host/account/filenames or credentials. Existing inventory shot is historical; decoder replay is not a network session.
- [ ] Record an original 30–60 second captioned walkthrough from a disposable test setup: add/import synthetic profile, explicit trust, SSH and SFTP, then only released capabilities; clearly distinguish any development-only RDP or assistant footage.
- [ ] Confirm playback/captions/download links on mobile and desktop; add links to README, release notes and approved landing page only after recording.
- [ ] Owner review: suggested description “Native local-first SSH / SFTP workspace and experimental RDP for macOS, built with Rust/GPUI” and truthful topics (rust, gpui, ssh, sftp, macos, terminal, remote-desktop, local-first). Use release-page link until a real project homepage exists.
- [ ] Record aggregate repository traffic and release-download count immediately before approved launch; compare the following 14 days. No fabricated baseline or star target, no per-user tracking, no unsolicited outreach. Collect voluntary first-connection success, blocker and return-use reports via issue forms. Traffic and download counts are not retention measurements.
- [ ] Release status remains preview; signing/notarization, live RDP interoperability and broader runtime verification are separate gates.

No new demo/screenshots, native GUI acceptance or repository metadata changes are claimed by this documentation update.

## Local verification of this slice

Rustfmt, the architecture-only quality gate (13 fixture tests and one compiled draft-scope test), Markdown local paths and issue-form YAML parsing passed. A locked offline desktop check stopped before compiling on a missing cached `aes 0.8.4` dependency; full Cargo, native GPUI and macOS bundle validation are not claimed.

Manual acceptance on a clean disposable profile:
- All hosts loads an empty inventory with the primary add and secondary import actions; Quick Connect only appears on macOS/Linux.
- Add opens the existing editor; import opens a local preview (review/cancel without inserting); quick opens the command palette without initiating a connection. Do not connect to a documentation address.
- Tab traversal, Enter/click activation, narrow-window wrapping, Vietnamese labels, and no action during inventory loading/error or pending save need native checks.
- Developer replay is reachable through the palette separately and shows only fixture frames.
