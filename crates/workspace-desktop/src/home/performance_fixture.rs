//! Opt-in SQLite and production inventory-query timing. This is not GUI latency.

use super::{Environment, Filter, Protocol, rank_matching_hosts, store};
use std::time::Instant;

const SAMPLES: usize = 30;

fn rows(count: usize) -> Vec<store::ImportRow> {
    (0..count)
        .map(|id| store::ImportRow {
            id: format!("00000000-0000-4000-8000-{id:012x}"),
            profile: store::Profile {
                name: format!("fixture-{id:05}"),
                address: format!("fixture-{id}.invalid"),
                port: 22,
                protocol: Protocol::Ssh,
                environment: if id % 4 == 0 {
                    Environment::Production
                } else {
                    Environment::Development
                },
                tags: if id % 2 == 0 {
                    "benchmark, selected"
                } else {
                    "benchmark, other"
                }
                .into(),
            },
            favorite: id % 8 == 0,
            expected: None,
            options: None,
        })
        .collect()
}

fn elapsed_ms(started: Instant) -> f64 {
    started.elapsed().as_secs_f64() * 1_000.
}

#[test]
fn fixture_has_only_unique_synthetic_endpoints_and_no_credentials() {
    let rows = rows(100);
    assert_eq!(rows.len(), 100);
    let mut ids = std::collections::HashSet::new();
    for row in rows {
        assert!(ids.insert(row.id));
        assert!(row.profile.address.ends_with(".invalid"));
        assert!(row.options.is_none());
        assert!(row.expected.is_none());
    }
}

// Identical query path for the cheap deterministic CI check and opt-in timing.
fn measure_query(path: &std::path::Path, count: usize) -> [f64; 3] {
    let filter = Filter {
        environment: Some(Environment::Production),
        protocol: Some(Protocol::Ssh),
        ..Default::default()
    };
    let start = Instant::now();
    let hosts = store::load(path).expect("load fixture");
    let load_ms = elapsed_ms(start);
    assert_eq!(hosts.len(), count);

    let start = Instant::now();
    let matches = hosts
        .iter()
        .filter(|host| filter.matches(&host.profile, "selected"))
        .count();
    let filter_ms = elapsed_ms(start);
    assert_eq!(matches, count / 4);

    let start = Instant::now();
    // Broad name query intentionally matches every row, exercising real ranking.
    let ranked = rank_matching_hosts(&hosts, "fixture-", 6);
    let rank_ms = elapsed_ms(start);
    assert_eq!(ranked.len(), 6);
    assert!(ranked.iter().all(|host| host.favorite));
    assert_eq!(ranked[0].profile.name, "fixture-00000");
    [load_ms, filter_ms, rank_ms]
}

#[test]
fn seeded_sqlite_queries_return_expected_rows() {
    // Forty-eight rows include six favorites. Assert results, never host timing.
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("inventory").join("inventory.sqlite3");
    let (_, imported) = store::import(&path, rows(48), store::ConflictPolicy::Skip).unwrap();
    assert_eq!(imported.added, 48);
    let _ = measure_query(&path, 48);
}

#[test]
#[ignore = "opt-in, 30 iterations at each of 1k and 10k actual SQLite inventories"]
fn measure_sqlite_inventory_filter_and_palette_rank() {
    for count in [1_000, 10_000] {
        let tmp = tempfile::tempdir().expect("private fixture directory");
        let path = tmp.path().join("inventory").join("inventory.sqlite3");
        let (_, imported) = store::import(&path, rows(count), store::ConflictPolicy::Skip)
            .expect("import synthetic inventory");
        assert_eq!(imported.added, count);
        let mut load_ms = Vec::with_capacity(SAMPLES);
        let mut filter_ms = Vec::with_capacity(SAMPLES);
        let mut rank_ms = Vec::with_capacity(SAMPLES);
        for _ in 0..SAMPLES {
            let sample = measure_query(&path, count);
            load_ms.push(sample[0]);
            filter_ms.push(sample[1]);
            rank_ms.push(sample[2]);
        }
        // Only count and timings; never path, host data, output contents or secret material.
        println!(
            "MRW_BENCH_SQLITE {}",
            serde_json::json!({
                "count": count,
                "load_ms": load_ms,
                "filter_ms": filter_ms,
                "rank_ms": rank_ms,
            })
        );
    }
}
