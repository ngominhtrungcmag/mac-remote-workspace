# Switching from Motty or another SSH client

Remote Workspace emphasizes a macOS-first, locally stored host inventory with an explicit connection/trust workflow. It is not a drop-in replacement for every feature in a mature multi-platform remote client.

## Capability comparison

Reference: [Motty project](https://github.com/t8y2/motty) and [official product overview](https://motty.page/en), reviewed 2027-01-02. Motty capabilities below are upstream's documented features, not independently benchmarked interoperability. Remote Workspace status is the [v1.2.0 public preview](https://github.com/ngominhtrungcmag/remote-workspace/releases/tag/v1.2.0) and separately documented main-source behavior.

| Workflow | Remote Workspace | Motty (documented upstream) |
| --- | --- | --- |
| Native desktop and host library | Rust/GPUI; macOS first, portable Linux/Windows previews | Native Go desktop, plus container/browser option |
| SSH & SFTP | macOS/Linux; terminal and dual-pane single-file transfers | SSH terminal and session-context SFTP; queue resume and editor |
| Tunnels | Loopback-only local forwarding, reviewed ProxyJump routes | Additional remote and proxy forwarding modes |
| Remote desktops | macOS external RDP in v1.2.0; native RDP on experimental main; no claimed VNC support | RDP and VNC tabs |
| Assistant | Optional local draft-only assistance on supported source builds; no delegated execution claim | Ask/agent modes with approvals and optional local MCP |
| Install and update | Public preview archives; manual updates; macOS not notarized | Dedicated download, docs and changelog surfaces |

If you need Windows SSH/SFTP, VNC, resumable file transfer or agent execution immediately, keep your existing client while these gaps are evaluated. Follow the [roadmap](12-roadmap-backlog.md). No performance or security superiority claim is made.

## Migrate metadata only

1. Keep your current client's data and trust store intact. Export an OpenSSH-compatible configuration if supported, or create a reviewed config manually from the hosts you intend to migrate.
2. Inspect the file locally. Copy only host aliases, addresses, ports, account names and necessary key-path references. Never copy passwords, credential vault contents, raw key bytes or trusted fingerprints from another application without separate validation. Do not use production data in a bug report.
3. Review **Import SSH config** in Remote Workspace. Supported explicit host entries, IdentityFile paths and ProxyJump references can be previewed. Include, Match and wildcard behavior is limited, and ProxyCommand entries are blocked. Unsupported routes should remain in the old client until reviewed.
4. Import only selected hosts. Inspect the saved destination and route, and independently verify endpoint keys before connecting. No direct Motty data/vault import is currently claimed.
5. Try an authorized non-production SSH and SFTP workflow first. Keep your original client available until the needed features pass your own tests.

For RDP, recreate endpoint metadata by hand or use the supported .rdp preview/import only in source builds that expose it. Do not transfer saved secrets or certificate decisions.
