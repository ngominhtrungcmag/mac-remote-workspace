# Session context dock

The terminal's **Tools** button (or the existing Toggle Session Side Panel command in Quick Connect) opens a context dock. It follows the selected terminal tab, not a global last-host value. Pending SSH sign-in hides the dock; it must not show a different tab underneath the form. Local terminals have no remote target, and unsaved/unknown account or environment sessions do not offer remote handoffs.

The dock shows the saved host's original display name, endpoint, SSH account, environment, and resolved ProxyJump hop identities. Production has a labeled warning badge in the fixed dock header. On wider windows the dock is a side panel; in compact widths it becomes a bounded, scrolling bottom panel to preserve terminal width. Full values remain inspectable in tooltips. The dock itself has no network polling, credential retrieval or tool calls; opening, closing and switching tabs only change the rendered context.

## Files handoff

**Prepare Files (SFTP)** opens the separate Files setup only after an explicit click for a still-current running SSH tab with exact saved identity. It pre-fills the host/account and retains an in-memory route pin. It does not connect. If Files already contains a client, listing, pending operation, review or transfer, the action is unavailable rather than silently reusing or replacing another route. The notice explains that the existing Files work must finish or disconnect first.

The pin includes the original saved host ID, revision, profile and connection options, and actual session username. Both the form and the connection worker reject changed inventory, endpoint, account or route. The worker validates the same fresh inventory snapshot it plans against before any trust check/probe or SFTP process. The pin does not store credentials or private-key material. Normal strict per-hop trust and transfer safety review still apply. A settled switch to a different saved host, or explicitly choosing **Use independent setup** when disconnected, releases this pin. An existing connection retains its pin. Changes to host/account fields alone do not.

A previously rendered action is invalidated if the selected terminal changes (even away and back), the scope changes or the session stops. **Draft command with AI** opens only the existing same-tab review form and requires a separate submission. No AI provider call is made by opening the dock or form. Network/tunnel and diagnostics remain ordinary independent tools until they can preserve this exact scope; the dock explains rather than silently handing them another target.

## Review scope and evidence

Related requirements: FR-015 / NFR-007 / TC-013; #18. The current implementation is a route-pinned setup handoff and inline agent form entry, **not** a simultaneous embedded remote filesystem/metrics/diagnostics panel. No resizable/persisted dock geometry, RDP dock or restart persistence is claimed.

On macOS, review an isolated local fixture with two saved hosts named the same but different IDs, username, environment and ProxyJump. Confirm each tab's metadata, production label, changed/deleted profile rejection, and that the Files preparation does not run any probe until explicit connect. Review at 960×620 and 1280×800 (the pure layout test also budgets a future 720px width). Tab to Tools, open it, Tab to Prepare Files, and verify the fixed warning header stays visible while scrolling the body. During a disposable transfer the dock must never retarget Files. Check same-tab AI draft entry without submitting or executing. Native screenshots and VoiceOver acceptance remain outstanding.

Unit tests exercise the pin against same-name/different-ID, account, environment, revision and route changes; the actual worker's route planning guard; selection-epoch invalidation; ad-hoc and ended contexts; and existing Files listing/load guards. The session tests use only disposable local PTYs and synthetic example.test names, with no remote requests.
