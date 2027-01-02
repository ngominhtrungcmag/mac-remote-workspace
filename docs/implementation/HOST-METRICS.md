# Host metrics foundation (#30 / US-023)

**Status: typed core parsing and polling state tested; no collector, remote
probe or GPUI dashboard enabled by this change.** Read-only Linux adapter
foundation only. Existing public parser functions and the existing
`HostMetricsSnapshot` compatibility type are retained.

## Units and unknown states

`workspace_core::metrics::LinuxObservation::parse` consumes bounded, already
collected strings. Each field independently distinguishes `Unknown` (not
provided) from `Invalid` (malformed, wrong units or impossible values) and
`Value`. Do not substitute zero for an error.

| Input | Exposed measurement |
| --- | --- |
| `/proc/stat` | Aggregate CPU ticks; percent is derived between two valid samples (guest time isn't counted twice, idle includes iowait). First sample, counter decrease or incompatible delta is unknown. |
| `/proc/meminfo` | Memory used/total in KiB (Linux `kB` uses a 1,024-byte unit), total minus MemAvailable; older MemFree-only fallback is explicitly an estimate and includes reclaimable cache. |
| POSIX `df -Pk /` | Root filesystem used/total/available KiB from expected 1,024-byte header. Reject different mountpoints, impossible totals and unsupported output. |
| `/proc/loadavg` / `/proc/uptime` | Nonnegative finite 1/5/15-minute load averages (unitless) and elapsed whole seconds. |
| `/proc/net/dev` | Per-interface byte counters and estimated receive/transmit bytes per second against local monotonic observation interval. No aggregate bridge/VPN + NIC double count, no assumed zero on first appearance/reset. |

Each field limits its source to 64 KiB and rejects unexpected control
characters. Network input is capped at 128 interfaces, validates each row
and rejects duplicates.

## Poll lifecycle

`metrics::polling::PollingController` has no timer, shell commands, I/O or
transport authority. It creates a ticket only while an explicitly opened,
visible, connected metrics tool has a selected host/session/revision and
read-only metrics permission. Interactive-only is the default. The future
UI/transport must derive that policy from the real host profile, and change
the revision whenever account, endpoint, route or environment binding changes.
Reconnection requires a new session identity.

The controller allows one worker at a time, including an obsolete worker
until actual termination is acknowledged. Host/history changes never display
another scope's sample. Closing, hiding, disconnecting or a 15-second timeout
returns the ticket whose worker must be canceled. Stale or duplicate
completions cannot publish or release a newer worker's slot. The transport
must actually cancel/reap and acknowledge the old worker; the pure state
controller does not pretend to terminate a process.

Success schedules the next eligible sample 5 seconds later; failure backs
off from 10 to at most 60 seconds. An explicit transport-policy denial stops
new polling until a context change. Pausing/failure retains only the same
scope's last accepted sample with its local wall-clock timestamp and resets
the rate baseline. Staleness and delta math use local monotonic receive times;
clock corrections cannot manufacture rates. A reboot/long interval also
invalidates the preceding baseline. These are observation interval estimates,
not an exact remote sampling timestamp.

## Verification

```sh
cargo test --locked -p workspace-core --lib metrics::tests
cargo test --locked -p workspace-core --test metrics
```

Synthetic fixtures exercise units/invalid values, guest CPU, reboot and
interface-reset deltas, scope/route revisions and host switches, hidden or
disconnected pauses, first-sample unknown values, stale last-sample times,
late-result rejection, backoff and cancellation acknowledgement. No live
production hosts, credentials, network polling, log export or AI calls used.

## Still required before feature acceptance

- Reviewed fixed read-only collection boundary with independent host-key
  trust and explicitly permitted session, bounded outputs and reaped
  cancellation. No shell interpolation, agent deployment or automatic sudo.
- Actual opt-in GPUI dashboard, app-wide polling budget across windows,
  per-interface selection, stale/unknown/error and sampled-at indicators,
  disposable Linux comparison and UI screenshots.
- A separate bounded service/log reader with literal unit selection and
  validated time/range limits, cancellation and redacted exports. Never
  delegate logs to AI absent explicit scope. No log or service query support
  is claimed here.
