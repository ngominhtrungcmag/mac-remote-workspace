//! Read-only parsers for Linux server resource metrics (`/proc/*` and `df -Pk /`).

pub const MAX_METRICS_INPUT_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CpuTimes {
    pub total: u64,
    pub idle: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HostMetricsSnapshot {
    pub cpu_percent: Option<f32>,
    pub mem_used_kib: u64,
    pub mem_total_kib: u64,
    pub disk_used_kib: Option<u64>,
    pub disk_total_kib: Option<u64>,
    pub load_avg: Option<(f32, f32, f32)>,
    pub uptime_secs: Option<u64>,
}

pub fn parse_proc_meminfo(input: &str) -> Option<(u64, u64)> {
    if input.len() > MAX_METRICS_INPUT_BYTES {
        return None;
    }
    let mut total = None;
    let mut available = None;
    let mut free = None;
    for line in input.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total = parse_kib_field(rest);
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            available = parse_kib_field(rest);
        } else if let Some(rest) = line.strip_prefix("MemFree:") {
            free = parse_kib_field(rest);
        }
    }
    let total_kib = total?;
    if total_kib == 0 {
        return None;
    }
    let avail_kib = available.or(free).unwrap_or(0).min(total_kib);
    Some((total_kib - avail_kib, total_kib))
}

fn parse_kib_field(rest: &str) -> Option<u64> {
    rest.split_whitespace().next()?.parse::<u64>().ok()
}

pub fn parse_proc_loadavg(input: &str) -> Option<(f32, f32, f32)> {
    if input.len() > MAX_METRICS_INPUT_BYTES {
        return None;
    }
    let mut parts = input.split_whitespace();
    let one = parts.next()?.parse::<f32>().ok()?;
    let five = parts.next()?.parse::<f32>().ok()?;
    let fifteen = parts.next()?.parse::<f32>().ok()?;
    Some((one, five, fifteen))
}

pub fn parse_proc_uptime(input: &str) -> Option<u64> {
    if input.len() > MAX_METRICS_INPUT_BYTES {
        return None;
    }
    let first = input.split_whitespace().next()?;
    let secs = first.parse::<f64>().ok()?;
    if secs.is_finite() && secs >= 0.0 {
        Some(secs as u64)
    } else {
        None
    }
}

pub fn parse_proc_stat_cpu(input: &str) -> Option<CpuTimes> {
    if input.len() > MAX_METRICS_INPUT_BYTES {
        return None;
    }
    let line = input.lines().find(|l| l.starts_with("cpu "))?;
    let vals: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .filter_map(|s| s.parse::<u64>().ok())
        .collect();
    if vals.len() < 4 {
        return None;
    }
    let total = vals.iter().try_fold(0u64, |acc, &v| acc.checked_add(v))?;
    let idle = vals[3].saturating_add(*vals.get(4).unwrap_or(&0));
    Some(CpuTimes { total, idle })
}

pub fn compute_cpu_percent(prev: CpuTimes, curr: CpuTimes) -> Option<f32> {
    let total_delta = curr.total.checked_sub(prev.total)?;
    if total_delta == 0 {
        return None;
    }
    let idle_delta = curr.idle.saturating_sub(prev.idle).min(total_delta);
    let busy = total_delta - idle_delta;
    Some(((busy as f64 / total_delta as f64) * 100.0) as f32)
}

pub fn parse_df_pk(input: &str) -> Option<(u64, u64)> {
    if input.len() > MAX_METRICS_INPUT_BYTES {
        return None;
    }
    let data_line = input.lines().nth(1)?;
    let cols: Vec<&str> = data_line.split_whitespace().collect();
    if cols.len() < 4 {
        return None;
    }
    let total_kib = cols[1].parse::<u64>().ok()?;
    let used_kib = cols[2].parse::<u64>().ok()?;
    if total_kib == 0 {
        return None;
    }
    Some((used_kib.min(total_kib), total_kib))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_and_df_metrics() {
        let mem = "MemTotal:       16384000 kB\nMemFree:         2000000 kB\nMemAvailable:    8192000 kB\n";
        assert_eq!(parse_proc_meminfo(mem), Some((8192000, 16384000)));

        assert_eq!(
            parse_proc_loadavg("0.42 0.35 0.28 1/234 5678\n"),
            Some((0.42, 0.35, 0.28))
        );
        assert_eq!(parse_proc_uptime("12345.67 23456.78\n"), Some(12345));

        let stat1 = parse_proc_stat_cpu("cpu  100 0 50 850 0 0 0 0 0 0\n").unwrap();
        let stat2 = parse_proc_stat_cpu("cpu  150 0 100 950 0 0 0 0 0 0\n").unwrap();
        let pct = compute_cpu_percent(stat1, stat2).unwrap();
        assert!((pct - 50.0).abs() < 0.01);

        let df = "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/sda1 10485760 4194304 6291456 40% /\n";
        assert_eq!(parse_df_pk(df), Some((4194304, 10485760)));
    }
}
