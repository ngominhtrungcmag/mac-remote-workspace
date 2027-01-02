use std::hint::black_box;
use std::process::Command;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone)]
struct InventoryRecord {
    id: u64,
    name: String,
    address: String,
    tags: Vec<String>,
}

fn build_inventory(count: usize) -> Vec<InventoryRecord> {
    (0..count)
        .map(|id| InventoryRecord {
            id: id as u64,
            name: format!("host-{id}"),
            address: format!("192.0.2.{}", id % 254 + 1),
            tags: vec!["benchmark".to_owned(), format!("group-{}", id % 16)],
        })
        .collect()
}

fn current_rss_bytes() -> Option<u64> {
    // /proc/self/statm starts with virtual pages, not resident bytes.
    // VmRSS is reported in KiB and avoids assuming an OS page size.
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    parse_proc_rss(&status)
}

fn parse_proc_rss(status: &str) -> Option<u64> {
    let mut parts = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?
        .split_whitespace();
    let kib = parts.next()?.parse::<u64>().ok()?;
    if parts.next()? != "kB" || parts.next().is_some() {
        return None;
    }
    kib.checked_mul(1024)
}

#[test]
fn proc_rss_is_resident_and_not_virtual_memory() {
    assert_eq!(
        parse_proc_rss("VmSize: 99999 kB\nVmRSS: 123 kB\n"),
        Some(123 * 1024)
    );
    assert_eq!(parse_proc_rss("VmSize: 99999 kB\n"), None);
    assert_eq!(parse_proc_rss("VmRSS: 123 pages"), None);
}

#[test]
fn inventory_scale_and_runtime_baseline() {
    let process_start = Instant::now();
    let baseline_rss = current_rss_bytes();
    let mut counts = Vec::new();

    for count in [1_000, 10_000] {
        let started = Instant::now();
        let inventory = build_inventory(count);
        let build_time = started.elapsed();
        let checksum: usize = inventory
            .iter()
            .map(|record| {
                record.id as usize
                    + record.name.len()
                    + record.address.len()
                    + record.tags.iter().map(String::len).sum::<usize>()
            })
            .sum();
        black_box(checksum);
        let rss = current_rss_bytes();
        println!(
            "inventory count={count} build_ms={} rss_bytes={rss:?} checksum={checksum}",
            build_time.as_secs_f64() * 1_000.0
        );
        counts.push(inventory.len());
    }

    println!(
        "test_inventory_elapsed_ms={} baseline_rss_bytes={baseline_rss:?}",
        process_start.elapsed().as_secs_f64() * 1_000.0
    );
    assert_eq!(counts, [1_000, 10_000]);
}

#[test]
fn queue_throughput_and_process_cleanup() {
    let started = Instant::now();
    let (sender, receiver) = mpsc::channel::<usize>();
    let worker = thread::spawn(move || receiver.iter().map(|value| value + 1).sum::<usize>());
    for value in 0..10_000 {
        sender
            .send(value)
            .expect("queue worker should receive all items");
    }
    drop(sender);
    let total = worker.join().expect("queue worker should terminate");
    let elapsed = started.elapsed();
    println!(
        "queue items=10000 throughput_items_per_sec={:.1} elapsed_ms={}",
        10_000.0 / elapsed.as_secs_f64().max(f64::EPSILON),
        elapsed.as_secs_f64() * 1_000.0
    );
    assert_eq!(total, 50_005_000);

    let cleanup_start = Instant::now();
    let mut child = Command::new("sh")
        .args(["-c", "exit 0"])
        .spawn()
        .expect("disposable child process should start");
    let status = child.wait().expect("disposable child should be reaped");
    println!(
        "process_cleanup_ms={} success={}",
        cleanup_start.elapsed().as_secs_f64() * 1_000.0,
        status.success()
    );
    assert!(status.success());
}

#[test]
fn short_soak_does_not_leak_worker_threads() {
    let started = Instant::now();
    let deadline = started + Duration::from_millis(250);
    let mut iterations = 0_u64;
    while Instant::now() < deadline {
        let worker = thread::spawn(|| (0..128_u64).sum::<u64>());
        assert_eq!(worker.join().expect("soak worker should join"), 8_128);
        iterations += 1;
    }
    println!(
        "soak_ms={} iterations={iterations}",
        started.elapsed().as_secs_f64() * 1_000.0
    );
    assert!(iterations > 0);
}
