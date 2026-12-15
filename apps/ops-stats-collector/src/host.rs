//! Host gauges from `/proc`, `statvfs` and systemd, with no extra crates.

use std::path::Path;

use hub_ops_stats::{CounterKind, CounterSample};

/// Per-collector CPU delta state.
#[derive(Default)]
pub struct HostState {
    previous_cpu: Option<(u64, u64)>,
}

impl HostState {
    /// Samples host health. Missing files simply omit their metrics.
    pub fn sample(&mut self, disk_path: &Path, services: &[String]) -> Vec<CounterSample> {
        let mut counters = Vec::new();
        if let Ok(stat) = std::fs::read_to_string("/proc/stat")
            && let Some((busy, total)) = parse_cpu(&stat)
        {
            if let Some((previous_busy, previous_total)) = self.previous_cpu {
                let total_delta = total.saturating_sub(previous_total);
                let busy_delta = busy.saturating_sub(previous_busy);
                if total_delta > 0 {
                    let percent = busy_delta.saturating_mul(100) / total_delta;
                    counters.push(CounterSample::new(
                        "host.cpu_percent",
                        "percent",
                        CounterKind::Gauge,
                        percent,
                    ));
                }
            }
            self.previous_cpu = Some((busy, total));
        }
        if let Ok(meminfo) = std::fs::read_to_string("/proc/meminfo")
            && let Some((total, available)) = parse_meminfo(&meminfo)
        {
            let used = total.saturating_sub(available);
            counters.push(CounterSample::new(
                "host.memory_total_bytes",
                "bytes",
                CounterKind::Gauge,
                total,
            ));
            counters.push(CounterSample::new(
                "host.memory_used_bytes",
                "bytes",
                CounterKind::Gauge,
                used,
            ));
            counters.push(CounterSample::new(
                "host.memory_percent",
                "percent",
                CounterKind::Gauge,
                percent(used, total),
            ));
        }
        if let Ok(uptime) = std::fs::read_to_string("/proc/uptime")
            && let Some(seconds) = parse_uptime(&uptime)
        {
            counters.push(CounterSample::new(
                "host.uptime_seconds",
                "seconds",
                CounterKind::Gauge,
                seconds,
            ));
        }
        if let Some((used, total)) = disk_usage(disk_path) {
            counters.push(CounterSample::new(
                "host.disk_total_bytes",
                "bytes",
                CounterKind::Gauge,
                total,
            ));
            counters.push(CounterSample::new(
                "host.disk_used_bytes",
                "bytes",
                CounterKind::Gauge,
                used,
            ));
            counters.push(CounterSample::new(
                "host.disk_percent",
                "percent",
                CounterKind::Gauge,
                percent(used, total),
            ));
        }
        for service in services {
            if let Some(restarts) = service_restarts(service) {
                counters.push(CounterSample::new(
                    format!("host.service.{}.restarts", metric_part(service)),
                    "count",
                    CounterKind::Counter,
                    restarts,
                ));
            }
        }
        counters
    }
}

fn percent(used: u64, total: u64) -> u64 {
    if total == 0 {
        0
    } else {
        used.saturating_mul(100) / total
    }
}

/// Returns `(busy, total)` jiffies from the aggregate `cpu` line.
#[must_use]
pub fn parse_cpu(stat: &str) -> Option<(u64, u64)> {
    let line = stat.lines().find(|line| line.starts_with("cpu "))?;
    let values: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .filter_map(|value| value.parse().ok())
        .collect();
    let total = values.iter().copied().fold(0_u64, u64::saturating_add);
    let idle = values
        .get(3)
        .copied()
        .unwrap_or(0)
        .saturating_add(values.get(4).copied().unwrap_or(0));
    Some((total.saturating_sub(idle), total))
}

/// Returns `(total_bytes, available_bytes)` from `/proc/meminfo`.
#[must_use]
pub fn parse_meminfo(text: &str) -> Option<(u64, u64)> {
    let field = |name: &str| {
        text.lines()
            .find(|line| line.starts_with(name))
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|value| value.parse::<u64>().ok())
            .map(|kib| kib.saturating_mul(1024))
    };
    Some((field("MemTotal:")?, field("MemAvailable:")?))
}

/// Returns whole seconds from `/proc/uptime`.
#[must_use]
pub fn parse_uptime(text: &str) -> Option<u64> {
    let seconds: f64 = text.split_whitespace().next()?.parse().ok()?;
    if seconds.is_finite() && seconds >= 0.0 {
        Some(seconds.round() as u64)
    } else {
        None
    }
}

fn metric_part(service: &str) -> String {
    service
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '.' {
                character
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(unix)]
fn disk_usage(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut value = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the NUL-terminated path and writable statvfs output are valid
    // for this synchronous call.
    if unsafe { libc::statvfs(path.as_ptr(), value.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: a successful call initialized the complete structure.
    let value = unsafe { value.assume_init() };
    // statvfs field widths differ by platform (u64 on Linux, narrower elsewhere): the
    // conversions are no-ops only here.
    #[allow(clippy::useless_conversion)]
    let block = u64::from(value.f_frsize);
    #[allow(clippy::useless_conversion)]
    let total = u64::from(value.f_blocks).saturating_mul(block);
    #[allow(clippy::useless_conversion)]
    let free = u64::from(value.f_bfree).saturating_mul(block);
    Some((total.saturating_sub(free), total))
}

#[cfg(not(unix))]
fn disk_usage(_: &Path) -> Option<(u64, u64)> {
    None
}

#[cfg(target_os = "linux")]
fn service_restarts(service: &str) -> Option<u64> {
    let output = std::process::Command::new("systemctl")
        .args(["show", service, "--property=NRestarts", "--value"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()?.trim().parse().ok()
}

#[cfg(not(target_os = "linux"))]
fn service_restarts(_: &str) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn proc_parsers_read_the_documented_fields() {
        let (busy, total) = parse_cpu("cpu  10 2 3 80 5 0 0 0 0 0\ncpu0 1 2 3 4\n").unwrap();
        assert_eq!(total, 100);
        assert_eq!(busy, 15);
        let (total, available) =
            parse_meminfo("MemTotal: 1000 kB\nMemAvailable: 250 kB\n").unwrap();
        assert_eq!(total, 1_024_000);
        assert_eq!(available, 256_000);
        assert_eq!(parse_uptime("123.7 99.1\n"), Some(124));
    }

    #[test]
    fn a_zero_host_state_does_not_divide_by_zero() {
        assert_eq!(percent(1, 0), 0);
    }
}
