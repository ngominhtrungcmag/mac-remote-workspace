# Home workspace context

Requirements: US-002, US-003, US-014, US-015; FR-002/003/012/015; TC-001/002/011; SEC-T07. The Home selector is a view switch, not an access-control boundary or a connection operation.

## Evon review

Review mode: preserve the native GPUI design system (Evon V1–V5 reference, v0.9.10). Existing #52 Workspaces settings persist IDs, names, memberships and view filters but Home previously ignored the selected workspace. A settings-only control could therefore suggest a workspace was active while Home continued to list all customers. This is a functional inconsistency, not a request to change the brand.

| Before | After |
|---|---|
| Home always says All hosts; workspace selection exists only in Settings. | A bounded, inline context picker sits above the Home inventory. All hosts explicitly means every workspace, including unassigned and archived assignments. Named choices are active workspaces only. |
| The selected workspace's search and favorite rule have no effect on Home. | Named workspace membership is always the outer scope; saved search and favorites are additional filters. Saved filters are identified in the context header and can be paused, never widening beyond membership. |
| A group switch may appear to have taken effect despite an unsuccessful storage operation. | Home uses the last successfully read/committed catalog, with a loading/saving state and a retryable error. A previously known named scope remains in place on error. |
| Missing references and an empty workspace are indistinguishable from global search. | Keep missing references in the catalog, show the count of missing assigned IDs, and explain when a workspace has no visible members. New hosts are explicitly unassigned; manage assignments in Settings. |
| Keyboard/list selection lacks a workspace context. | The selector and options are tab stops; unmodified Enter/Space invokes only the selector action, Escape closes it and returns focus. Switching committed scopes clears temporary list filters and row selection. List counts, tags and environments are scoped consistently. |

This uses the same tokens, button roles, native ellipsis primitive, focus style, and existing inventory layout as the app. The chooser is in normal layout flow and capped in both width and height rather than opening a floating popover beyond a narrow window. Long names remain available in tooltips; the name is never used as an identifier.

## Behavior and boundaries

- Settings remains the only assignment/editing surface and the sole catalog persistence owner. Home submits a revision-checked selection through the same existing asynchronous transaction. The Settings **members only** preference still controls its assignment candidates: Home membership remains mandatory, including for old catalogs with that flag off.
- All is a separate explicit choice; it removes saved workspace filtering, not metadata. Archiving clears selection only when that catalog transaction commits, and preserves memberships. A corrupted/unavailable catalog shows a warning and the previously known scope (or clearly identified All hosts if no catalog has been loaded).
- Temporary filter changes and saved-filter pause are presentation only. A different named selection resets temporary filters; no host, account, route, trust record, saved credential, or session is changed. Home row actions revalidate stable ID, revision and current visible scope before using the selected host. The global command palette and existing session/other route inventories remain unchanged and global.
- No background host probe, connection, command, tunnel, assignment, or replay is started on selection. New hosts saved while a scope is selected remain unassigned until the user moves them in Settings.
- No migration, dependency, protocol, credential, or terminal changes.

## Verification

The desktop regression tests exercise exact profile IDs (including same endpoint/name across different customers), Production identity preservation, saved search/favorite conjunction and pause, explicit All, archive and missing references, stale catalog failure, EN/VI scope labels, no-modifier keyboard activation, and panel budget at 720/960/1280 for both sidebar variants. Existing desktop inventory and keyboard tests also run. These are Rust tests of the behavior and layout contract, **not photographs of a rendered native window**.

Manual gate on the next supported native host: open Home at widths 720/960/1280 in both themes and languages; create two workspaces with duplicate endpoints, assign hosts explicitly, switch via mouse and keyboard, pause the saved filter, exercise missed references and reload failure, archive the selected workspace, and verify sessions stay unchanged. Test long names and selector focus on actual macOS with VoiceOver. No native screenshot, screen-reader verification, signing, or installed release is claimed from a headless Linux environment. SSH fixtures are not required for this metadata-only change.
