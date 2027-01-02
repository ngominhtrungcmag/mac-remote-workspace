//! Read-only, bounded parsers of already-collected Linux observations.
//! No process, SSH, timer or network access occurs in this module.
pub mod polling;

pub const MAX_METRICS_INPUT_BYTES: usize = 64 * 1024;
pub const MAX_NETWORK_INTERFACES: usize = 128;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CpuTimes {
    pub total: u64,
    pub idle: u64,
}

/// Compatibility shape retained for existing callers. The new typed
/// observation does not represent missing memory as the numeric value zero.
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MemoryBasis {
    /// Linux's estimate of memory available without swapping.
    Available,
    /// Older kernel fallback; total minus free includes reclaimable cache.
    FreeOnly,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MemoryUsage {
    pub used_kib: u64,
    pub total_kib: u64,
    pub basis: MemoryBasis,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DiskUsage {
    pub used_kib: u64,
    pub total_kib: u64,
    pub available_kib: u64,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InterfaceCounters {
    pub interface: String,
    pub received_bytes: u64,
    pub transmitted_bytes: u64,
}
#[derive(Clone, Debug, PartialEq)]
pub struct InterfaceRate {
    pub interface: String,
    pub receive_bytes_per_second: Option<f64>,
    pub transmit_bytes_per_second: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Reading<T> {
    #[default]
    Unknown,
    Invalid,
    Value(T),
}
impl<T> Reading<T> {
    pub fn value(&self) -> Option<&T> {
        if let Self::Value(value) = self {
            Some(value)
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LinuxObservation {
    cpu: Reading<CpuTimes>,
    memory: Reading<MemoryUsage>,
    disk: Reading<DiskUsage>,
    load: Reading<(f32, f32, f32)>,
    uptime_seconds: Reading<u64>,
    network: Reading<Vec<InterfaceCounters>>,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct LinuxInputs<'a> {
    pub proc_stat: Option<&'a str>,
    pub proc_meminfo: Option<&'a str>,
    pub df_root: Option<&'a str>,
    pub proc_loadavg: Option<&'a str>,
    pub proc_uptime: Option<&'a str>,
    pub proc_net_dev: Option<&'a str>,
}
impl LinuxObservation {
    pub fn cpu(&self) -> &Reading<CpuTimes> {
        &self.cpu
    }
    pub fn memory(&self) -> &Reading<MemoryUsage> {
        &self.memory
    }
    pub fn disk(&self) -> &Reading<DiskUsage> {
        &self.disk
    }
    pub fn load(&self) -> &Reading<(f32, f32, f32)> {
        &self.load
    }
    pub fn uptime_seconds(&self) -> &Reading<u64> {
        &self.uptime_seconds
    }
    pub fn network(&self) -> &Reading<Vec<InterfaceCounters>> {
        &self.network
    }

    pub fn parse(input: LinuxInputs<'_>) -> Self {
        Self {
            cpu: read(input.proc_stat, parse_proc_stat_cpu),
            memory: read(input.proc_meminfo, parse_memory),
            disk: read(input.df_root, parse_disk_root),
            load: read(input.proc_loadavg, parse_proc_loadavg),
            uptime_seconds: read(input.proc_uptime, parse_proc_uptime),
            network: read(input.proc_net_dev, parse_proc_net_dev),
        }
    }
}
fn read<T>(input: Option<&str>, parser: fn(&str) -> Option<T>) -> Reading<T> {
    match input {
        None => Reading::Unknown,
        Some(input) => parser(input).map_or(Reading::Invalid, Reading::Value),
    }
}

fn bounded(input: &str) -> bool {
    input.len() <= MAX_METRICS_INPUT_BYTES
        && !input
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
}
fn number(input: &str) -> Option<u64> {
    if input.is_empty() || !input.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    input.parse().ok()
}
fn kib_field(rest: &str) -> Option<u64> {
    let mut fields = rest.split_whitespace();
    let amount = number(fields.next()?)?;
    // Linux labels this kB, but it is a 1024-byte unit. Don't silently
    // accept bytes/MB or an amount whose byte representation would overflow.
    if fields.next() != Some("kB") || fields.next().is_some() {
        return None;
    }
    amount.checked_mul(1024)?;
    Some(amount)
}
pub fn parse_memory(input: &str) -> Option<MemoryUsage> {
    if !bounded(input) {
        return None;
    }
    let mut total = None;
    let mut available = None;
    let mut free = None;
    for line in input.lines() {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        let field = match name {
            "MemTotal" => &mut total,
            "MemAvailable" => &mut available,
            "MemFree" => &mut free,
            _ => continue,
        };
        if field.is_some() {
            return None;
        }
        *field = Some(kib_field(rest)?);
    }
    let total_kib = total.filter(|total| *total > 0)?;
    let (available, basis) = match available {
        Some(amount) => (amount, MemoryBasis::Available),
        None => (free?, MemoryBasis::FreeOnly),
    };
    let used_kib = total_kib.checked_sub(available)?;
    if free.is_some_and(|free| free > total_kib) {
        return None;
    }
    Some(MemoryUsage {
        used_kib,
        total_kib,
        basis,
    })
}
pub fn parse_proc_meminfo(input: &str) -> Option<(u64, u64)> {
    parse_memory(input).map(|m| (m.used_kib, m.total_kib))
}
pub fn parse_proc_loadavg(input: &str) -> Option<(f32, f32, f32)> {
    if !bounded(input) {
        return None;
    }
    let mut parts = input.split_whitespace();
    fn load(value: &str) -> Option<f32> {
        let value = value.parse::<f32>().ok()?;
        (value.is_finite() && value >= 0.0).then_some(value)
    }
    Some((
        load(parts.next()?)?,
        load(parts.next()?)?,
        load(parts.next()?)?,
    ))
}
pub fn parse_proc_uptime(input: &str) -> Option<u64> {
    if !bounded(input) {
        return None;
    }
    let raw = input.split_whitespace().next()?;
    let seconds = if let Some((whole, fraction)) = raw.split_once('.') {
        if fraction.is_empty() || !fraction.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        whole
    } else {
        raw
    };
    number(seconds)
}
pub fn parse_proc_stat_cpu(input: &str) -> Option<CpuTimes> {
    if !bounded(input) {
        return None;
    }
    let mut lines = input
        .lines()
        .filter(|line| line.split_whitespace().next() == Some("cpu"));
    let line = lines.next()?;
    if lines.next().is_some() {
        return None;
    }
    // user,nice,system,idle,iowait,irq,softirq,steal,guest,guest_nice.
    // guest and guest_nice are already included in user and nice.
    let mut values = [0u64; 10];
    let mut count = 0;
    for part in line.split_whitespace().skip(1) {
        *values.get_mut(count)? = number(part)?;
        count += 1;
    }
    if count < 4 || values[8] > values[0] || values[9] > values[1] {
        return None;
    }
    let total = values[..8]
        .iter()
        .try_fold(0u64, |sum, &v| sum.checked_add(v))?;
    let idle = values[3].checked_add(values[4])?;
    if total == 0 || idle > total {
        return None;
    }
    Some(CpuTimes { total, idle })
}
pub fn compute_cpu_percent(prev: CpuTimes, curr: CpuTimes) -> Option<f32> {
    if prev.idle > prev.total || curr.idle > curr.total {
        return None;
    }
    let total_delta = curr.total.checked_sub(prev.total)?;
    if total_delta == 0 {
        return None;
    }
    let idle_delta = curr.idle.checked_sub(prev.idle)?;
    let busy = total_delta.checked_sub(idle_delta)?;
    Some((busy as f64 / total_delta as f64 * 100.0) as f32)
}

/// POSIX df -Pk / reports 1024-byte blocks and a single result for /.
/// Reject unknown units, a different mountpoint and impossible counters.
pub fn parse_disk_root(input: &str) -> Option<DiskUsage> {
    if !bounded(input) {
        return None;
    }
    let mut lines = input.lines().filter(|s| !s.trim().is_empty());
    let mut header = lines.next()?.split_whitespace();
    if header.next() != Some("Filesystem")
        || !matches!(header.next(), Some("1024-blocks" | "1K-blocks"))
    {
        return None;
    }
    if header.collect::<Vec<_>>() != ["Used", "Available", "Capacity", "Mounted", "on"] {
        return None;
    }
    let data = lines.next()?;
    if lines.next().is_some() {
        return None;
    }
    // Read from the end: a filesystem name can contain spaces, but the
    // selected root mountpoint and numeric fields cannot.
    let mut cols = data.split_whitespace().rev();
    if cols.next() != Some("/") {
        return None;
    }
    let capacity = number(cols.next()?.strip_suffix('%')?)?;
    let available_kib = number(cols.next()?)?;
    let used_kib = number(cols.next()?)?;
    let total_kib = number(cols.next()?)?;
    if cols.next().is_none()
        || total_kib == 0
        || capacity > 100
        || used_kib.checked_add(available_kib)? > total_kib
    {
        return None;
    }
    total_kib.checked_mul(1024)?;
    Some(DiskUsage {
        used_kib,
        total_kib,
        available_kib,
    })
}
pub fn parse_df_pk(input: &str) -> Option<(u64, u64)> {
    parse_disk_root(input).map(|d| (d.used_kib, d.total_kib))
}

pub fn parse_proc_net_dev(input: &str) -> Option<Vec<InterfaceCounters>> {
    if !bounded(input) {
        return None;
    }
    let mut lines = input.lines();
    let first = lines.next()?;
    if !first.contains("Receive") || !first.contains("Transmit") {
        return None;
    }
    let second = lines.next()?;
    if second
        .split(|c: char| c == '|' || c.is_ascii_whitespace())
        .filter(|s| *s == "bytes")
        .count()
        != 2
    {
        return None;
    }
    let mut interfaces = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for line in lines.filter(|line| !line.trim().is_empty()) {
        let (name, values) = line.split_once(':')?;
        let name = name.trim();
        if interfaces.len() >= MAX_NETWORK_INTERFACES
            || name.is_empty()
            || name.len() > 15
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
            || !seen.insert(name)
        {
            return None;
        }
        let mut counters = [0u64; 16];
        let mut count = 0;
        for value in values.split_whitespace() {
            *counters.get_mut(count)? = number(value)?;
            count += 1;
        }
        if count != 16 {
            return None;
        }
        interfaces.push(InterfaceCounters {
            interface: name.to_owned(),
            received_bytes: counters[0],
            transmitted_bytes: counters[8],
        });
    }
    Some(interfaces)
}

/// Per-interface deltas avoid summing a bridge/tunnel and its underlying NIC
/// twice. A newly appeared or reset counter is unknown, never zero traffic.
pub fn network_rates(
    prev: &[InterfaceCounters],
    curr: &[InterfaceCounters],
    elapsed_ms: u64,
) -> Vec<InterfaceRate> {
    let rate = |previous: u64, current: u64| {
        if elapsed_ms == 0 {
            return None;
        }
        Some(current.checked_sub(previous)? as f64 * 1000.0 / elapsed_ms as f64)
    };
    curr.iter()
        .map(|counter| {
            let previous = prev.iter().find(|p| p.interface == counter.interface);
            InterfaceRate {
                interface: counter.interface.clone(),
                receive_bytes_per_second: previous
                    .and_then(|p| rate(p.received_bytes, counter.received_bytes)),
                transmit_bytes_per_second: previous
                    .and_then(|p| rate(p.transmitted_bytes, counter.transmitted_bytes)),
            }
        })
        .collect()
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
