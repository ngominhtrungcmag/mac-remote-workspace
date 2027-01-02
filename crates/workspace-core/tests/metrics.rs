use workspace_core::metrics::{
    self, CpuTimes, LinuxInputs, LinuxObservation, MemoryBasis, Reading,
    polling::{
        Completion, DashboardState, MAX_BACKOFF_MS, MetricsScope, POLL_INTERVAL_MS,
        PROBE_TIMEOUT_MS, PollingController, ProbeFailure, ProbePolicy, ViewContext,
    },
};

const DF: &str =
    "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/sda1 10000 4300 4500 49% /\n";
const MEM: &str = "MemTotal: 8192 kB\nMemFree: 1000 kB\nMemAvailable: 2048 kB\n";
const CPU1: &str = "cpu 100 10 40 850 0 0 0 0 30 2\n";
const CPU2: &str = "cpu 150 10 90 950 0 0 0 0 40 3\n";

fn net(lines: &str) -> String {
    format!(
        "Inter-| Receive | Transmit\n face |bytes packets errs drop fifo frame compressed multicast|bytes packets errs drop fifo colls carrier compressed\n{lines}"
    )
}
fn counters(interface: &str, rx: u64, tx: u64) -> String {
    format!("{interface}: {rx} 0 0 0 0 0 0 0 {tx} 0 0 0 0 0 0 0\n")
}

#[test]
fn memory_and_disk_are_kibibytes_not_clamped_or_fabricated() {
    let memory = metrics::parse_memory(MEM).unwrap();
    assert_eq!(
        (memory.used_kib, memory.total_kib, memory.basis),
        (6144, 8192, MemoryBasis::Available)
    );
    assert_eq!(
        metrics::parse_memory("MemTotal: 800 kB\nMemFree: 100 kB\n")
            .unwrap()
            .basis,
        MemoryBasis::FreeOnly
    );
    for raw in [
        "MemTotal: 100 MB\nMemAvailable: 20 kB",
        "MemTotal: 100 kB\n",
        "MemTotal: 100 kB\nMemAvailable: 101 kB",
        "MemTotal: 100 kB\nMemTotal: 101 kB\nMemAvailable: 20 kB",
        "MemTotal: 18446744073709551615 kB\nMemAvailable: 20 kB",
        "MemTotal: 100 kB\nMemAvailable: 5 bytes\nMemFree: 20 kB",
    ] {
        assert_eq!(metrics::parse_proc_meminfo(raw), None, "{raw}");
    }
    let disk = metrics::parse_disk_root(DF).unwrap();
    assert_eq!(
        (disk.used_kib, disk.total_kib, disk.available_kib),
        (4300, 10000, 4500)
    );
    for raw in [
        DF.replace("1024-blocks", "512-blocks"),
        DF.replace("49% /", "49% /tmp"),
        DF.replace("4300", "11000"),
        DF.replace("4500", "7800"),
        format!("{DF}/dev/other 1000 10 900 1% /\n"),
    ] {
        assert_eq!(metrics::parse_df_pk(&raw), None, "{raw}");
    }
}

#[test]
fn cpu_guest_time_not_double_counted_and_reset_or_bad_values_are_unknown() {
    let before = metrics::parse_proc_stat_cpu(CPU1).unwrap();
    let after = metrics::parse_proc_stat_cpu(CPU2).unwrap();
    assert_eq!((before.total, after.total), (1000, 1200));
    assert_eq!(metrics::compute_cpu_percent(before, after), Some(50.0));
    for input in [
        "cpu 10 invalid 30 60 0 0 0 0 0 0",
        "cpu 10 0 0 90 0 0 0 0 11 0",
        "cpu 18446744073709551615 1 0 0",
        "cpu 100 0 0 50\ncpu 100 0 0 99",
    ] {
        assert_eq!(metrics::parse_proc_stat_cpu(input), None);
    }
    assert_eq!(metrics::compute_cpu_percent(after, before), None);
    assert_eq!(
        metrics::compute_cpu_percent(
            before,
            CpuTimes {
                total: 1200,
                idle: 849
            }
        ),
        None
    );
    assert_eq!(
        metrics::compute_cpu_percent(
            before,
            CpuTimes {
                total: 1200,
                idle: 1100
            }
        ),
        None
    );
}

#[test]
fn bounded_load_uptime_and_unknown_vs_invalid_readings() {
    assert_eq!(
        metrics::parse_proc_loadavg("1.5 2.25 3.0 1/100 200"),
        Some((1.5, 2.25, 3.0))
    );
    for input in ["NaN 0 0", "-1 0 0", "inf 0 0", "0 0"] {
        assert_eq!(metrics::parse_proc_loadavg(input), None);
    }
    assert_eq!(metrics::parse_proc_uptime("12345.67 999"), Some(12345));
    for input in ["-1.0 99", "NaN", "18446744073709551616.0", "1.2.3", "1e10"] {
        assert_eq!(metrics::parse_proc_uptime(input), None);
    }
    let observation = LinuxObservation::parse(LinuxInputs {
        proc_stat: Some("cpu no"),
        proc_uptime: Some("100.5 0"),
        ..Default::default()
    });
    assert_eq!(observation.cpu(), &Reading::Invalid);
    assert_eq!(observation.memory(), &Reading::Unknown);
    assert_eq!(observation.uptime_seconds(), &Reading::Value(100));
    let oversized = "x".repeat(metrics::MAX_METRICS_INPUT_BYTES + 1);
    assert_eq!(metrics::parse_proc_net_dev(&oversized), None);
    assert_eq!(metrics::parse_proc_stat_cpu("cpu 1 2 3 4\x07"), None);
}

#[test]
fn rates_are_per_interface_and_new_removed_reset_counters_are_not_zeroed() {
    let before = metrics::parse_proc_net_dev(&net(&(counters("eth0", 1000, 2000)
        + &counters("lo", 900, 900)
        + &counters("old0", 100, 100))))
    .unwrap();
    let after = metrics::parse_proc_net_dev(&net(&(counters("eth0", 6000, 12000)
        + &counters("lo", 800, 901)
        + &counters("tun0", 20, 30))))
    .unwrap();
    let rates = metrics::network_rates(&before, &after, 5000);
    assert_eq!(rates.len(), 3);
    assert_eq!(
        (
            rates[0].receive_bytes_per_second,
            rates[0].transmit_bytes_per_second
        ),
        (Some(1000.0), Some(2000.0))
    );
    assert_eq!(
        (
            rates[1].receive_bytes_per_second,
            rates[1].transmit_bytes_per_second
        ),
        (None, Some(0.2))
    );
    assert_eq!(
        (
            rates[2].receive_bytes_per_second,
            rates[2].transmit_bytes_per_second
        ),
        (None, None)
    );
    assert!(
        metrics::network_rates(&before, &after, 0)
            .iter()
            .all(|r| r.receive_bytes_per_second.is_none() && r.transmit_bytes_per_second.is_none())
    );
    for raw in [
        net(&(counters("eth0", 1, 2) + &counters("eth0", 2, 3))),
        net("bad: 1 2 3"),
        net("eth0: 1 malformed 0 0 0 0 0 0 1 0 0 0 0 0 0 0"),
        net(&(0..129)
            .map(|i| counters(&format!("nic{i}"), 1, 2))
            .collect::<String>()),
    ] {
        assert!(metrics::parse_proc_net_dev(&raw).is_none());
    }
}

fn view(host: &str, session: u64, revision: u64) -> ViewContext {
    ViewContext {
        scope: MetricsScope::new(host, session, revision),
        tool_open: true,
        visible: true,
        connected: true,
        policy: ProbePolicy::ReadOnlyMetricsAllowed,
    }
}
fn sample(cpu: &str, network: &str, uptime: &str) -> LinuxObservation {
    LinuxObservation::parse(LinuxInputs {
        proc_stat: Some(cpu),
        proc_net_dev: Some(network),
        proc_uptime: Some(uptime),
        proc_meminfo: Some(MEM),
        df_root: Some(DF),
        ..Default::default()
    })
}

#[test]
fn polls_require_opt_in_visible_live_session_and_cap_one_worker() {
    let mut controller = PollingController::new();
    assert!(controller.begin_poll(0).is_none());
    let live = view("host-a", 1, 1);
    for unavailable in [
        ViewContext {
            tool_open: false,
            ..live.clone()
        },
        ViewContext {
            visible: false,
            ..live.clone()
        },
        ViewContext {
            connected: false,
            ..live.clone()
        },
        ViewContext {
            policy: ProbePolicy::InteractiveOnly,
            ..live.clone()
        },
    ] {
        controller.reconfigure(unavailable, 1);
        assert!(controller.begin_poll(10).is_none());
        assert_eq!(controller.dashboard_state(10), DashboardState::Paused);
    }
    controller.reconfigure(live, 10);
    let ticket = controller.begin_poll(10).unwrap();
    assert!(controller.has_active_worker());
    assert!(controller.begin_poll(11).is_none());
    assert_eq!(
        controller.complete(&ticket, 11, 1001, Ok(LinuxObservation::default())),
        Completion::Published
    );
    assert!(controller.begin_poll(11 + POLL_INTERVAL_MS - 1).is_none());
    assert!(controller.begin_poll(11 + POLL_INTERVAL_MS).is_some());
}

#[test]
fn host_account_route_revision_and_reconnect_discard_obsolete_completions() {
    let mut c = PollingController::new();
    c.reconfigure(view("A", 1, 1), 0);
    let first = c.begin_poll(0).unwrap();
    assert_eq!(
        c.complete(&first, 1, 1_000, Ok(LinuxObservation::default())),
        Completion::Published
    );
    let inflight = c.begin_poll(5001).unwrap();
    let switch = view("B", 2, 8);
    assert_eq!(c.reconfigure(switch.clone(), 5002), Some(inflight.clone()));
    assert!(c.last_sample().is_none());
    assert!(
        c.begin_poll(5003).is_none(),
        "canceled worker still owns slot until it exits"
    );
    assert_eq!(
        c.complete(&inflight, 5003, 0, Ok(LinuxObservation::default())),
        Completion::Discarded
    );
    let second = c.begin_poll(5003).unwrap();
    assert_eq!(second.scope().host_id(), "B");
    assert_eq!(
        c.complete(&inflight, 5004, 0, Ok(LinuxObservation::default())),
        Completion::Discarded
    );
    assert!(
        c.has_active_worker(),
        "duplicate old reply cannot free new worker"
    );
    assert_eq!(
        c.complete(&second, 5004, 2_000, Ok(LinuxObservation::default())),
        Completion::Published
    );
    assert_eq!(c.last_sample().unwrap().scope.host_id(), "B");
    // Same visible name/host, but an account/route binding revision changes.
    c.reconfigure(view("B", 2, 9), 5005);
    assert!(c.last_sample().is_none());
    let third = c.begin_poll(5005).unwrap();
    assert_eq!(third.scope().context_revision(), 9);
    assert_eq!(c.reconfigure(view("B", 3, 9), 5006), Some(third));
    assert!(c.last_sample().is_none());
}

#[test]
fn hidden_and_disconnected_keep_timestamp_but_reset_rates() {
    let mut c = PollingController::new();
    let live = view("A", 1, 1);
    c.reconfigure(live.clone(), 0);
    let n1 = net(&counters("eth0", 1000, 2000));
    let n2 = net(&counters("eth0", 6000, 12000));
    let one = c.begin_poll(0).unwrap();
    assert_eq!(
        c.complete(&one, 10, 50_000, Ok(sample(CPU1, &n1, "100.0 0"))),
        Completion::Published
    );
    assert_eq!(c.last_sample().unwrap().cpu_percent, Reading::Unknown);
    let two = c.begin_poll(5010).unwrap();
    // Wall-clock moves backwards; elapsed calculations use monotonic time.
    assert_eq!(
        c.complete(&two, 5010, 40_000, Ok(sample(CPU2, &n2, "105.0 0"))),
        Completion::Published
    );
    let last = c.last_sample().unwrap();
    assert_eq!(last.cpu_percent, Reading::Value(50.0));
    assert_eq!(
        last.network_rates.value().unwrap()[0].receive_bytes_per_second,
        Some(1000.0)
    );
    assert_eq!(last.sampled_at_unix_ms, 40_000);
    c.reconfigure(
        ViewContext {
            visible: false,
            ..live.clone()
        },
        6000,
    );
    assert_eq!(c.dashboard_state(6001), DashboardState::Paused);
    assert_eq!(c.last_sample().unwrap().sampled_at_unix_ms, 40_000);
    assert!(c.begin_poll(10000).is_none());
    c.reconfigure(live.clone(), 10000);
    assert_eq!(c.dashboard_state(10000), DashboardState::Stale);
    let resumed = c.begin_poll(10000).unwrap();
    assert_eq!(
        c.reconfigure(
            ViewContext {
                connected: false,
                ..live.clone()
            },
            10001
        ),
        Some(resumed.clone())
    );
    assert_eq!(
        c.complete(&resumed, 10002, 99_999, Ok(sample(CPU2, &n2, "106.0 0"))),
        Completion::Discarded
    );
    assert_eq!(c.last_sample().unwrap().sampled_at_unix_ms, 40_000);
    c.reconfigure(live, 10003);
    let current = c.begin_poll(10003).unwrap();
    assert_eq!(
        c.complete(&current, 10004, 60_000, Ok(sample(CPU2, &n2, "110.0 0"))),
        Completion::Published
    );
    assert_eq!(c.last_sample().unwrap().cpu_percent, Reading::Unknown);
    assert_eq!(
        c.last_sample().unwrap().network_rates.value().unwrap()[0].receive_bytes_per_second,
        None
    );
}

#[test]
fn timeout_acknowledgment_backoff_denial_and_invalid_monotonic_time() {
    let mut c = PollingController::new();
    c.reconfigure(view("host", 1, 1), 0);
    let first = c.begin_poll(0).unwrap();
    assert_eq!(c.cancel_timed_out(PROBE_TIMEOUT_MS), Some(first.clone()));
    assert_eq!(c.last_failure(), Some(ProbeFailure::TimedOut));
    let next_due = c.next_due_ms().unwrap();
    assert_eq!(next_due, PROBE_TIMEOUT_MS + 2 * POLL_INTERVAL_MS);
    assert!(c.begin_poll(next_due).is_none());
    assert_eq!(
        c.complete(&first, next_due, 0, Ok(LinuxObservation::default())),
        Completion::Discarded
    );
    let mut now = next_due;
    for expected_delay in [20_000, 40_000, MAX_BACKOFF_MS, MAX_BACKOFF_MS] {
        let probe = c.begin_poll(now).unwrap();
        assert_eq!(
            c.complete(&probe, now, 0, Err(ProbeFailure::Transport)),
            Completion::Failed
        );
        assert_eq!(c.next_due_ms(), Some(now + expected_delay));
        now += expected_delay;
    }
    let probe = c.begin_poll(now).unwrap();
    assert_eq!(
        c.complete(&probe, now, 0, Err(ProbeFailure::Denied)),
        Completion::Failed
    );
    assert!(c.begin_poll(now + MAX_BACKOFF_MS).is_none());
    assert_eq!(c.next_due_ms(), None);
    c.reconfigure(view("host", 2, 1), now + MAX_BACKOFF_MS);
    let current = c.begin_poll(now + MAX_BACKOFF_MS).unwrap();
    assert_eq!(
        c.complete(&current, now, 0, Ok(LinuxObservation::default())),
        Completion::Failed
    );
    assert_eq!(c.last_failure(), Some(ProbeFailure::InvalidClock));
}

#[test]
fn reboot_and_old_samples_do_not_become_fresh_or_compute_false_rates() {
    let mut c = PollingController::new();
    c.reconfigure(view("A", 1, 1), 0);
    let n = net(&counters("eth0", 1000, 2000));
    let first = c.begin_poll(0).unwrap();
    c.complete(&first, 0, 4000, Ok(sample(CPU1, &n, "99.0 0")));
    let second = c.begin_poll(5000).unwrap();
    c.complete(&second, 5000, 5000, Ok(sample(CPU2, &n, "1.0 0")));
    assert_eq!(c.last_sample().unwrap().cpu_percent, Reading::Unknown);
    assert_eq!(
        c.dashboard_state(5000 + metrics::polling::STALE_AFTER_MS),
        DashboardState::Stale
    );
    assert_eq!(c.last_sample().unwrap().sampled_at_unix_ms, 5000);
}
