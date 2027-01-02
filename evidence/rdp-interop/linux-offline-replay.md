# Actual Linux offline helper regression run

Source under test: c67311dfcfb7fb8ae1690cd6594118801fe0eeb4
(merge of e798091 and lint dependency 6c1a849). Host: Linux x86_64.
Command completed successfully after downloading locked dependencies:
`cargo test --locked --offline -p rdp-helper`.

- Unit: `tests::rejects_malformed_color_runs`: pass (1/1).
- Integration: `rejects_other_invocations_without_output` and
  `emits_four_top_down_opaque_bgra_test_cards`: pass (2/2).
- Microphone suite: 0 tests on Linux (macOS-only; not a pass).
- Replay checks exact four-frame stream length, 480×270 geometry,
  stride, top-down pixel samples, moving marker and opaque BGRA alpha.
  The malformed fixture rejects truncated/extra/invalid/zero-length
  color runs. This tests the local IronRDP decoder fixture only.

No macOS live helper, Windows machine, NLA/TLS handshake, real account,
remote channel, native UI, performance or installed artifact was tested.
