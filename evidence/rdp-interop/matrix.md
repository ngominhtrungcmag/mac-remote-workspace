# RDP interoperability evidence

Source: `c67311dfcfb7fb8ae1690cd6594118801fe0eeb4`
Embedded stable default: **BLOCKED**

Offline fixture and live Windows outcomes are separate scopes. No stable designation is emitted.

| Synthetic check | Status | Evidence |
| --- | --- | --- |
| offline-replay | pass | linux-offline-replay.md |
| offline-malformed-stream | pass | linux-offline-replay.md |
| macos-private-pipe | not-tested | — |
| macos-loopback-freerdp | not-tested | — |

| Capability | arm64/windows-10 | arm64/windows-11 | arm64/windows-server | x86_64/windows-10 | x86_64/windows-11 | x86_64/windows-server |
| --- | --- | --- | --- | --- | --- | --- |
| nla-tls | not-tested | not-tested | not-tested | not-tested | not-tested | not-tested |
| first-trust-changed-certificate | not-tested | not-tested | not-tested | not-tested | not-tested | not-tested |
| failed-auth | not-tested | not-tested | not-tested | not-tested | not-tested | not-tested |
| disconnect-reconnect | not-tested | not-tested | not-tested | not-tested | not-tested | not-tested |
| external-client-fallback | not-tested | not-tested | not-tested | not-tested | not-tested | not-tested |
| keyboard-mouse-ime | not-tested | not-tested | not-tested | not-tested | not-tested | not-tested |
| resize-retina-fullscreen | not-tested | not-tested | not-tested | not-tested | not-tested | not-tested |
| clipboard-consent | not-tested | not-tested | not-tested | not-tested | not-tested | not-tested |
| audio-microphone | not-tested | not-tested | not-tested | not-tested | not-tested | not-tested |
| read-only-drive-sharing | not-tested | not-tested | not-tested | not-tested | not-tested | not-tested |
| multidisplay | not-tested | not-tested | not-tested | not-tested | not-tested | not-tested |
| gateway | not-tested | not-tested | not-tested | not-tested | not-tested | not-tested |
| extended-session-performance | not-tested | not-tested | not-tested | not-tested | not-tested | not-tested |
| disconnect-cleanup | not-tested | not-tested | not-tested | not-tested | not-tested | not-tested |

Outstanding non-pass rows: 86.
Review the actual candidate artifact, native observations and performance constraints before any promotion.
