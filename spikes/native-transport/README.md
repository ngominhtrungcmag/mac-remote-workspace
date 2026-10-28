# SP-01 — Native SSH/SFTP transport feasibility

**Result: PASS for local feasibility.** System OpenSSH and SwiftSFTP both connected to a disposable loopback `sshd` with strict host-key checks. OpenSSH is the lower-risk baseline candidate for terminal plus SFTP. SwiftSFTP is a working embedded alternative for SFTP, but remains unselected for the app pending dependency review and terminal-path proof.

This spike follows the native SwiftUI/AppKit direction in [D05](../../docs/05-architecture.md), [D12](../../docs/12-roadmap-backlog.md), and [D13](../../docs/13-adr-risks.md). It changes no app code.

## Requirement IDs

SP-01; FR-005–010; SEC-T03/T05; TC-004–010; NFR-004/005/008/011. This is feasibility evidence, not acceptance of the full terminal, file-safety, or release requirements.

## Files

In scope: `spikes/native-transport/**` only.

Out of scope: `apps/**`, project docs/ADRs, app dependency selection, and signing or notarizing an app bundle.

## Comparison

| Path | Status | Evidence and limits |
|---|---|---|
| System `/usr/bin/ssh` via `Foundation.Process` | **PASS** for strict trust, agent auth, interactive local PTY bridging, remote PTY allocation, and resize | Unknown and mismatched host keys were rejected before the fixture server saw a user-auth request. Auth succeeded using only a disposable `ssh-agent`. The new test attaches all three SSH stdio handles to a local PTY, exchanges input/output with a remote process, then resizes 24×80 to 40×132 and observes the remote `SIGWINCH` handler report the new size. OpenSSH supports strict `known_hosts` checking and forced PTY allocation ([`ssh_config(5)`](https://man.openbsd.org/ssh_config.5), [`ssh(1)`](https://man.openbsd.org/ssh.1)). |
| System `/usr/bin/sftp` batch mode via `Foundation.Process` | **PASS** for listing, round-trip transfer, and process cancellation | `sftp -b -` read commands from stdin; a cancelled upload left only the caller-selected `.part` path. Batch mode is non-interactive and takes commands from stdin ([`sftp(1)`](https://man.openbsd.org/sftp.1)). Output/progress parsing, destination collisions, and no-overwrite behavior were not tested. |
| SwiftSFTP 3.18.0 high-level API | **PASS** for strict trust, key+passphrase auth, listing, transfer, and callback cancellation; **ALTERNATIVE** for app adoption | Unknown/mismatched keys failed before auth; encrypted Ed25519 key login, Unicode listing, upload/download, and cancellation passed. Its high-level auth API accepts keys and passwords, but explicitly does not query `ssh-agent`. The pinned source also exposes low-level libssh2 PTY/resize and agent calls ([package source](https://github.com/RuiNelson/SwiftSFTP/tree/b850cdde3c7968a134e2e9243f72503a3357e609), [channel wrappers](https://github.com/RuiNelson/SwiftSFTP/blob/b850cdde3c7968a134e2e9243f72503a3357e609/Sources/SwiftSFTP/Layer%200/Methods/Channel.swift), [agent wrappers](https://github.com/RuiNelson/SwiftSFTP/blob/b850cdde3c7968a134e2e9243f72503a3357e609/Sources/SwiftSFTP/Layer%200/Methods/Agent.swift)); those low-level paths were not exercised end-to-end. |

## Validation

Run from the repository root:

```sh
spikes/native-transport/Scripts/run-local.sh
swift build --package-path spikes/native-transport
swift build --package-path spikes/native-transport --triple x86_64-apple-macosx13.0
swift build --package-path spikes/native-transport --build-tests --triple x86_64-apple-macosx13.0
```

The first command creates an owner-only temporary fixture, binds `sshd` to `127.0.0.1`, runs the Swift integration tests, and removes the fixture, keys, agent, and logs on exit. It refuses root execution. It uses no production server and passes no secret in process arguments.

Results on macOS 27.2 / arm64, Xcode 27.1, Swift 6.4, OpenSSH 10.5p1:

- `Scripts/run-local.sh`: 5 tests passed, 0 failures; tests ran on the arm64e host runtime. The new interactive test also rejected both empty and mismatched `known_hosts` pins with exit status 255 and no authentication request in the server log.
- `swift build --package-path spikes/native-transport`: passed on arm64.
- SwiftPM x86_64 package and test-target build with the macOS 13 deployment target: passed. The test binary link warned that this Xcode's XCTest/Testing libraries are built for macOS 14; no test was run on x86_64 hardware.
- Local ad hoc `codesign` and `codesign --verify --strict` on the x86_64 probe: passed. This is not Developer ID signing, hardened-runtime evidence, or an app-bundle check.
- `security find-identity -v -p codesigning`: 0 valid identities.

Apple requires a Developer ID certificate to notarize macOS software ([Apple Developer ID certificates](https://developer.apple.com/help/account/certificates/create-developer-id-certificates/)). Signing/notarization feasibility is therefore **BLOCKED** on this machine. No signed app or notarization attempt is claimed.

## Evidence and decisions

- The SwiftSFTP fixture pinned tag 3.18.0 at `b850cdde3c7968a134e2e9243f72503a3357e609`. Its libssh2 submodule is commit `eb4f5053edf359d40e6899b6ccb76e07c213c822` (2026-07-29), with `LIBSSH2_VERSION` set to `1.11.2_DEV` while `LIBSSH2_VERSION_NUM` remains `0x010b01`. The known CVE-2026-66032 fix commit `5e4776146552d898b9c0e1b313cd093fa8dc92d0` is an ancestor of that submodule revision ([upstream fix](https://github.com/libssh2/libssh2/commit/5e4776146552d898b9c0e1b313cd093fa8dc92d0)). This spot check is not a complete security or SBOM review.
- OpenSSH options used a dedicated user `known_hosts`, `StrictHostKeyChecking=yes`, disabled global known-host files and host-key updates, and disabled passwords. Host-key rejection was checked against server DEBUG logs for absence of authentication requests.
- `testSystemOpenSSHInteractiveLocalPTYBridgeAndResizeWithStrictTrust` connected `/usr/bin/ssh` stdio to a local `openpty` pair. It exchanged input and output with a temporary remote Python process, then applied `TIOCSWINSZ` (24×80 to 40×132) and sent `SIGWINCH` to SSH; the remote process reported the resized dimensions. The empty and mismatched pins were also tried through the PTY bridge and rejected before authentication. The helper script and all keys lived under the disposable fixture directory.
- Secret fixtures stayed in the temporary directory. The encrypted-key passphrase was read from a mode-600 temporary file into Swift memory; SSH/SFTP process auth used only the temporary agent socket. No credentials or transcripts were added to the repository.
- No app transport or third-party dependency is selected by this spike. Carry system OpenSSH as the terminal-plus-SFTP baseline candidate; retain SwiftSFTP as the embedded SFTP alternative after dependency review.

## Risks and limits

- Interactive local PTY input/output and remote resize are proven for one system OpenSSH process on the arm64 Mac. The test explicitly sends `SIGWINCH` after changing the local PTY size; AppKit/window resize wiring and controlling-terminal signal delivery are not exercised. Terminal rendering, control-key forwarding, reconnect cleanup, and concurrent sessions remain unproven.
- The x86_64 build is compile/link evidence only; there is no Intel runtime result.
- Password authentication was not exercised. Embedded agent authentication was inspected at the low-level API only, not tested.
- Cancellation left a partial staging file by design. Existing-target collision behavior, atomic rename/fallback behavior, and preservation of a pre-existing destination remain unverified; these are required before app transfer code can claim FR-010/SEC-T05/TC-010.
- The SwiftSFTP/libssh2 pin needs a full current advisory, source provenance, and license/SBOM review before app adoption. Only one known fix was spot-checked.
- The local signing gate lacks Developer ID credentials, a hardened-runtime app build, notarization, and stapling evidence.

## Next task

Complete the embedded dependency security/SBOM review and destination-collision tests before an app transport decision; validate AppKit resize-event wiring and terminal cleanup in a separate app-focused slice.
