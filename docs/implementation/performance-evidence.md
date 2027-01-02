# Performance evidence

The size of a preview archive is not evidence of low RAM use or responsive sessions.
Choose the measurement that answers your question:

| Measurement | What it measures | What it cannot establish |
| --- | --- | --- |
| Core synthetic test | Rust allocations, in-process queue, disposable child cleanup, 250 ms worker loop; Linux `VmRSS` of the **test process** | App launch, GUI RSS, network throughput, leak-free operation |
| SQLite source fixture | Thirty actual opens/loads plus in-memory filter and palette ranking per 1k/10k inventory, in an isolated directory | Cold disk (data was just seeded), visible UI latency, frame rate |
| Packaged replay fixture | Process spawn to receipt of a GPUI image-paint acknowledgement; periodically sampled **desktop PID** RSS and CPU | First compositor presentation, interactive inventory, helper/process-tree RSS or real RDP |
| Native reviewer | Actual interactive, network and long-session observations on the named candidate and machine | Release approval, cross-machine superiority, completeness of a different candidate |

Scope: NFR-001–004/009; TC-007/009/012/016/018; complements the
[daily-driver gate](../daily-driver-acceptance.md). This harness does not sign,
install, upload, connect to a server or approve a release. Never use the regular
app profile, real hosts or daily-use keys. Do not publish process names, PIDs,
paths, terminal output, screen recordings, device serials or account names.

## Source fixture (no GUI or network)

With the locked dependencies installed and Python 3.11+, run from the repository root.
Use a fresh local results directory; the private log is input, not a shareable artifact.
Set `RAM_MIB` to the RAM available on the benchmark machine, in MiB.

```sh
mkdir -p .build/perf
cargo test --locked --offline -p workspace-core --test performance -- --nocapture
cargo test --locked --offline -p workspace-desktop \
  home::performance_fixture::measure_sqlite_inventory_filter_and_palette_rank \
  -- --ignored --exact --nocapture --test-threads=1 > .build/perf/sqlite.log &&
python3 scripts/benchmark-native.py template --tag source --commit "$(git rev-parse HEAD)" \
  --machine-class disposable-ci --ram-mib "${RAM_MIB:?set RAM_MIB}" --display none --scale none \
  > .build/perf/empty.json &&
python3 scripts/benchmark-native.py import-sqlite .build/perf/empty.json .build/perf/sqlite.log \
  --profile debug > .build/perf/sqlite.json &&
python3 scripts/benchmark-native.py check .build/perf/sqlite.json
```

Use Cargo `--release` **and** `import-sqlite --profile release` for optimized measurements.
Each fixture seeds deterministic SQLite rows using the product importer, reopens the
database each iteration, filters Production SSH rows on “selected” and ranks a broad
name query for six results. The normal CI suite asserts these query results on a
small real database; it never gates on shared-runner timing.

## Measured source-only example: 2027-01-02 (UTC)

[Raw samples and target metadata](../../evidence/performance/sqlite-linux-a1ff42c.json) ·
source commit `a1ff42cf4135bc09896ef6675fb2807f00f6ad8b`. Linux 6.18.64 x86_64,
AMD EPYC 7763 cloud VM, 9,967 MiB guest-visible RAM, Rust 1.101.0,
unoptimized test profile (debug symbols off), one test thread. The database was just
seeded; OS cache and other VM load were uncontrolled. Each cell is p50 / p95 in ms
over 30 real observations; these are not budgets, comparisons or app measurements.

| Inventory | SQLite load | Filter | Palette rank |
| --- | ---: | ---: | ---: |
| 1,000 | 8.79 / 24.75 | 0.29 / 0.98 | 1.58 / 4.00 |
| 10,000 | 81.58 / 92.55 | 2.91 / 4.17 | 19.79 / 32.96 |

There was no usable native display on this runner. App launch, GUI paint, real
SSH/SFTP/RDP, post-close memory and soak rows remain unmeasured. The strict gate
returns **BLOCKED**, as intended.

## Offline native replay (optional)

Use a disposable, standard-user OS account with a local display. Extract a **trusted
matching build that implements `--benchmark-replay`**. Keep the bundled `rdp-helper`
beside the executable. Verify the archive against the publisher's digest and set
`ARCHIVE_SHA`, `TAG`, `COMMIT`, `MACHINE_CLASS`, `RAM_MIB` and `BINARY` from that
**same** build and machine. For an untagged development archive use `TAG=source`.
Do not pass a daily-use app path, online service, arbitrary command or shell string.

```sh
python3 scripts/benchmark-native.py template --tag "$TAG" --commit "$COMMIT" \
  --artifact-sha256 "$ARCHIVE_SHA" --machine-class "$MACHINE_CLASS" --ram-mib "$RAM_MIB" \
  --display appkit --scale 2x --viewport 1220x780 > .build/perf/target.json &&
python3 scripts/benchmark-native.py record-replay .build/perf/target.json \
  --binary "$BINARY" --trials 5 --attest-fixtures > .build/perf/replay.json &&
python3 scripts/benchmark-native.py check .build/perf/replay.json
```

Enter actual scale and logical viewport; on Linux choose `x11` or `wayland` on
the matching session. Each run starts its own process group with a temporary home,
working directory, config and data roots. No SSH agent socket or provider tokens
are forwarded. Offline mode skips inventory/session/snippet loads, restored-session
saves, serial enumeration and the macOS updater. It accepts the bundled offline
helper only. On missing marker, nonzero exit, excessive output or timeout the
collector fails instead of publishing partial samples.

`spawn_to_paint_ack_ms` is a **parent-observed upper bound** and includes marker
delivery/sampling overhead, but excludes the deliberate 500 ms *post-paint* exit
linger. RSS and cumulative-CPU-counter samples cover the sampled lifetime including
that linger. Peak means largest sampled RSS, not an OS high-water mark. CPU is
one-core percent; process-tree CPU, GPU memory and unsampled spikes are excluded.
BSD/GNU `ps` CPU counter resolution varies; a short run can round to zero. Do not
compare replay measurements to interactive launch or call a zero sample “no CPU”.

## Actual macOS workload evidence

Keep separate reports per machine, OS, build, power/display configuration and cache
condition. Attach the actual tag/commit/archive and binary digests. Use a nonidentifying
hardware class, e.g. `M1-8c`. With a disposable account only:

1. Generate each inventory with `python3 scripts/benchmark-native.py inventory-fixture
   --count 1000` (or `10000`), redirect to a local JSON file and import via the UI
   into a separate clean profile for each size. All addresses end in `.invalid`;
   do not connect to them. Restart before recording. Time launch to the first
   displayed, keyboard-operable inventory, filter keystroke to visible stable results,
   and frame intervals during the same scroll. Collect 30 launches/latencies and
   30 idle samples. Keep cold-cache and warm-cache runs separate; record
   `--launch-cache cold` only for a documented, repeatable cold-cache setup in a
   disposable system. Relaunch alone is not a cold cache.
2. For local terminal tabs and ten independent disposable SSH sessions under output,
   fix tab count, output rate, LAN/latency and input sequence. Use monotonic timestamps
   or synchronized frame capture. Independently check host keys before connecting.
   Use the same authorized fixture endpoints and test files in both runs. For SFTP,
   keep bytes, concurrency, content and direction identical. Use an independently
   authorized disposable Windows endpoint for at least a 30-minute real RDP run;
   the offline replay row can never stand in for this.
3. Sample the **app PID only** in idle, active and settled post-close phases. Example:
   `python3 scripts/benchmark-native.py sample-pid --pid "$FIXTURE_APP_PID" --samples
   30 --interval 5 --attest-fixtures`. Confirm ownership before sampling. The helper
   checks the process start identity before/after each reading and emits only
   numeric RSS/CPU/duration. Record leftover **owned child** counts separately;
   parent-PID sampling cannot detect orphaned descendants. Count descriptors and
   run the mixed SSH/SFTP/tunnel scenario for at least 2 h for #39. That is **not**
   the full 8 h NFR-003 stability experiment.
4. Replace a null observation only after measuring it. Use the exact metric names,
   sample minimums, units and allowed methods in `SCENARIOS` / `METHODS` in
   [the collector](../../scripts/benchmark-native.py). For example a row has
   `scope`, `method`, `duration_s` and a `samples` map of numeric arrays.
   `duration_s` on soaks is the length of the analyzed interval, excluding setup
   and shutdown; use matching fixed windows in both reports. Preserve ordered raw
   numbers and workload version in the reviewed evidence pack. Leave missing rows
   null; never pad measurements or substitute source fixtures.

Repeat independently on the same machine for the baseline. Inspect run-to-run
variation before choosing per-metric allowable *increases* in native units.
Do not publish invented budgets. `--budgets` takes a JSON object keyed by
scenario then metric; each leaf contains `statistic` (`p50`, `p95` or `max`)
and a numeric `max_increase` agreed by reviewers. All current metrics are
lower-is-better. The summary uses nearest-rank percentiles.

```sh
python3 scripts/benchmark-native.py check candidate.json \
  --baseline baseline.json --budgets reviewed-budgets.json --require-native
```

Without `--require-native`, a valid partial report renders **BLOCKED** but exits
zero for inspection. A regression or strict-mode blocker exits 1; malformed or
incomparable input exits 2. No missing, warm-only, fixture-only or untagged result
clears the native gate. Passing only means the supplied numbers are complete for
**one** target; a human must verify build provenance, dataset, power/thermal and
network equivalence, cache protocol and the measurements themselves. The separate
release process and other hardware architectures remain unchanged.

## Historical core test runs (not native startup)

The original harness mislabeled time spent *inside* the test as a process/cold
start, and on Linux read the first (virtual-size) field of `/proc/self/statm`.
Discard historical Linux “RSS” from that version. Current readings parse
`VmRSS` in KiB from `/proc/self/status`. Historical Darwin runs had no RSS:

### 2026-12-19 local run


Environment was Darwin 27.4.0 arm64 on an Apple Silicon host with rustc 1.100.1. The focused test completed with 3 passed tests in 0.25 seconds. Measured output was 1,000 records in 0.223 ms, 10,000 records in 5.052 ms, 7.922 ms elapsed inside the test, 11,946,831.8 queue items per second, 8.947 ms disposable-process cleanup, and 11,412 worker iterations during the 250 ms soak. RSS was unavailable because this host does not expose `/proc/self/statm`.

### 2026-12-19 focused rerun

The same focused harness was rerun locally after the current workspace changes.
All 3 tests passed in 0.25 seconds on Darwin arm64. The run measured 1,000
records in 0.173 ms, 10,000 records in 1.360 ms, 2.431 ms elapsed inside the test,
13,610,071.5 queue items per second, 4.915 ms disposable-process cleanup, and
11,790 worker iterations during the 250 ms soak. RSS remained unavailable
because procfs is not exposed on this host.
