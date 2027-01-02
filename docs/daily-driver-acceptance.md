# Daily-driver acceptance and evidence gate (#39)

**Status:** executable evidence validation and synthetic fixture tests, not a release certification.
No native observation is recorded by this change. Current public previews are not promoted.
The [v1.2.0 initial scorecard](../evidence/acceptance-v1.2.0/scorecard.md) is deliberately all not-tested for this acceptance program, tied to the actual tagged commit; existing lower-level CI is not represented as full native acceptance.

Scope: UJ-01–06; US-001/004/005/006/008/009/010/011/012/013/016/021;
FR-001/004/005/006/007/008/009/010/011/014/019/021/025/027/028;
TC-003–024; SEC-T02/03/04/05/06/08/09/10. This is a QA/documentation slice only;
no transport, desktop, credentials, signing or publishing behavior changes.

## Prepare the evidence pack

The check accepts a strict report bound to a release tag, full source commit and
a final artifact SHA-256 on each of the two Mac architectures. Use a new
directory for each tag. Capture only **disposable synthetic data** on clean
standard-user test systems. Never save raw credentials, real account/host names,
host fingerprints, SSH configs from daily use, raw terminal output, remote
screens or unreviewed crash files. Record redacted assertions and metrics.
Do not use a production or existing daily-use profile.

Use the checked-in [offline import fixture](../evidence/acceptance-fixtures/ssh-config.example)
for preview/selection tests; its documentation addresses must not be connected
to. Import into a disposable profile. For real SSH tests use the dynamic
loopback test server in `./run-ssh-fixture.sh`; the script starts isolated
OpenSSH with ephemeral keys/ports. The [transfer fixture](../evidence/acceptance-fixtures/transfer.txt)
is harmless content; compute its digest locally and compare with downloaded
bytes. For larger transfers generate a local deterministic file; use only
a test directory and preserve originals when checking cancellation/collision.

Generate, record, and check locally (substitute your actual candidate tag);
these commands do not connect, sign, install or publish:

```sh
mkdir -p qa-evidence
python3 scripts/check-acceptance.py template --tag v1.2.0 --commit "$(git rev-list -n 1 v1.2.0)" > qa-evidence/report.json
python3 scripts/check-acceptance.py check qa-evidence/report.json --evidence-dir qa-evidence
python3 scripts/check-acceptance.py check qa-evidence/report.json --evidence-dir qa-evidence --require-ready
```

The tag and commit in the example must be replaced to match the **same actual
release candidate**; the validator checks syntax but cannot prove Git tag
ownership or actual artifact contents. Record each final distribution archive
digest after signing/stapling. Use `scope: native-review` only when native
observations were actually collected for that exact architecture and artifact.
`synthetic-fixture` describes test-only evidence and never clears native gates.

Each row initially reads `not-tested`, with null evidence. Set `pass` or `fail`
only following actual observation. For either executed outcome write a
sanitized evidence file under the chosen evidence directory, hash it with
`shasum -a 256 <file>`, and set the row evidence object to
`{"path":"observations/ssh-trust.txt","sha256":"<64 lowercase hex digits>"}`.
Use relative paths without traversal; symlinks and missing/tampered files
are rejected. The manifest contains no arbitrary note fields. Do not check
in unsanitized evidence or treat synthetic test strings as release results.
The validator cannot verify your observation is truthful or its contents
are private: a release reviewer must inspect the sanitized evidence.

`check` renders a Markdown scorecard and reports BLOCKED whenever a row fails
or remains untested, an artifact digest is absent, or evidence is fixture-only.
`--require-ready` returns 1 for blockers; malformed report/evidence returns 2.
A valid all-pass, native-attested report prints EVIDENCE-COMPLETE (human review
required), not “stable” or a release authorization. Both Mac architectures
must have all required rows. Unsupported features stay not-tested; if product
scope changes, explicitly review the release gate instead of relabeling
a row as passed. CI only validates synthetic tests and does not assert native
results or alter the existing preview publication workflows.

## Manual observations (per target)

| Gate key | Test sequence / minimum useful evidence |
| --- | --- |
| signed-install | On clean Mac as standard user, verify matching archive digest, Developer ID, notarization/staple, `spctl` and launch via Finder without bypass; record OS/arch and verdict. See D11. |
| onboarding-import | Empty inventory, import synthetic fixture, review selected rows, cancel/reopen; assert no remote attempt before explicit Connect. |
| ssh-trust | Disposable server, first reject then approve independently verified key; rotate test key and prove login is blocked without bypass, auth attempt count zero. |
| ssh-sessions | Two independent accounts/routes on disposable hosts, terminal input/resize and switching; verify isolation and explicit disconnect. |
| sftp-integrity | Check upload/download SHA-256 against input, exercise collision and cancellation, destination unchanged on failure; log only safe fixture hashes/outcomes. |
| tunnel-teardown | Explicitly approve loopback tunnel, verify only loopback listener, close and verify listener gone; compare child process count before/after (zero test child processes remaining). |
| reconnect-recovery | Interrupt disposable connection; sleep/wake, restore, explicit reconnect and no command replay; verify account/route binding and cancellation. |
| mixed-workload-2h | At least 120 minutes SSH/SFTP/tunnel mix, session switching and intermittent network/sleep. Sample CPU, RSS, descriptor/child counts and input responsiveness, start/peak/end and p50/p95 where available. Record machine class, load, capture method, #15 baseline/budget and compare; absent baseline/metrics means not-tested. |
| migration-rollback | Clean copy of a prior released disposable profile, synthetic credential references, normal upgrade then induced failure; verify rollback/backup, unchanged original data and no secret storage in metadata. |
| rdp-interoperability | Independently authorized disposable Windows endpoint, first trust/reject, changed certificate block, resolution and input, explicitly consented channels, disconnect cleanup. Replay does not qualify. |
| agent-approval | On supported build, synthetic task, scope identity/account/route, rejection, stale approval, cancellation and no unapproved execution. No paid/provider calls needed; use test provider or local synthetic fixture. Draft-only tests do not qualify delegated operation. |
| accessibility | Keyboard-only navigation, screen reader VoiceOver, visible focus and contrast, reduced motion, narrow window and English/Vietnamese labels on actual native app. |
| dependency-review | Per-artifact SBOM/notice/license and vulnerability report with reviewed disposition; attach sanitized references and no claim beyond actual review. |
| crash-recovery | Interrupt process during a disposable transfer or migration, restart, inspect integrity/recovery and no orphan children; keep original intact. |

For actual app/native acceptance run `python3 scripts/check-quality.py --native-ssh`
and native build/bundle checks on the supported host as appropriate. Existing
CI replay and loopback tests are useful lower-level evidence, not replacements
for the signed app and full product flow. Record known limitations alongside
the report; the gate blocks every non-pass because a critical trust, data-loss,
install, crash or isolation failure cannot be accepted silently.

Publish only a reviewed, sanitized per-tag scorecard, checked by maintainers
against original evidence and release runbook. Keep untested features visibly
untested and the current preview status unchanged until the separate signing,
real RDP, performance and accessibility gates are complete.
