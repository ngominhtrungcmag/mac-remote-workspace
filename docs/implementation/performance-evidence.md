# Rust performance evidence

The workspace-core performance harness measures synthetic inventory construction at 1,000 and 10,000 records, a cold-start baseline for the test process, resident memory when `/proc/self/statm` is available, an in-process queue throughput sample, disposable child-process cleanup, and a 250 ms worker-thread soak.

Run the focused harness with:

```text
cargo test -p workspace-core --test performance --locked --offline -- --nocapture
```

The output reports the host, test duration, record count, elapsed milliseconds, queue items per second, process cleanup time, and soak iterations. These measurements exercise deterministic in-process helpers and do not represent production GUI startup, SQLite inventory loading, network transfer throughput, or a long-duration soak. A release decision still requires measurements on the target macOS hardware with the real application and fixture services.

## 2026-12-19 local run

Environment was Darwin 27.4.0 arm64 on an Apple Silicon host with rustc 1.100.1. The focused test completed with 3 passed tests in 0.25 seconds. Measured output was 1,000 records in 0.223 ms, 10,000 records in 5.052 ms, a 7.922 ms process baseline, 11,946,831.8 queue items per second, 8.947 ms disposable-process cleanup, and 11,412 worker iterations during the 250 ms soak. RSS was unavailable because this host does not expose `/proc/self/statm`.

## 2026-12-19 focused rerun

The same focused harness was rerun locally after the current workspace changes.
All 3 tests passed in 0.25 seconds on Darwin arm64. The run measured 1,000
records in 0.173 ms, 10,000 records in 1.360 ms, a 2.431 ms process baseline,
13,610,071.5 queue items per second, 4.915 ms disposable-process cleanup, and
11,790 worker iterations during the 250 ms soak. RSS remained unavailable
because `/proc/self/statm` is not exposed on this host.
