//! Operating-system observations independent of database and application adapters.
use serde_json::{json, Value};
#[cfg(target_os = "linux")]
use std::time::Duration;

#[derive(Default, Debug, PartialEq)]
pub(super) struct HostMetrics {
    cpu: Option<f64>,
    memory: Option<(f64, f64)>,
    disk: Option<f64>,
}

impl HostMetrics {
    /// Stable adapter response; absence is explicit instead of inventing measurements.
    pub(super) fn into_wire(self) -> Value {
        json!({"cpu_usage": self.cpu, "memory_usage": self.memory.map(|m| m.0), "memory_total_mb": self.memory.map(|m| m.1), "disk_usage": self.disk})
    }
}

#[cfg(any(target_os = "linux", test))]
fn round_decimal(value: f64, digits: usize) -> f64 {
    format!("{value:.digits$}").parse().unwrap_or(value)
}

/// The busy and the total CPU time of the first line of `/proc/stat`, on Linux: the total leaves out the
/// guest times (already inside user and nice), the busy time leaves out idle and iowait.
#[cfg(any(target_os = "linux", test))]
fn cpu_busy_total(stat: &str) -> Option<(f64, f64)> {
    let line = stat.lines().find(|line| line.starts_with("cpu "))?;
    let mut ticks = [0.0_f64; 10];
    for (slot, field) in ticks.iter_mut().zip(line.split_whitespace().skip(1)) {
        *slot = field.parse().ok()?;
    }
    let total = ticks.iter().sum::<f64>() - ticks[8] - ticks[9];
    Some((total - ticks[3] - ticks[4], total))
}

/// CPU use between two samples: busy share of the elapsed CPU time, 0 to 100, one decimal.
#[cfg(any(target_os = "linux", test))]
fn cpu_percent(before: (f64, f64), after: (f64, f64)) -> f64 {
    let (busy, total) = (after.0 - before.0, after.1 - before.1);
    if total <= 0.0 {
        return 0.0;
    }
    round_decimal((busy / total * 100.0).clamp(0.0, 100.0), 1)
}

/// Physical memory: the used share `(total - available) / total` and the total in MiB, one decimal each.
#[cfg(any(target_os = "linux", test))]
fn memory_figures(meminfo: &str) -> Option<(f64, f64)> {
    let kilobytes = |name: &str| -> Option<f64> {
        let line = meminfo.lines().find(|line| line.starts_with(name) && line[name.len()..].starts_with(':'))?;
        line[name.len() + 1..].split_whitespace().next()?.parse::<f64>().ok()
    };
    let (total, available) = (kilobytes("MemTotal")? * 1024.0, kilobytes("MemAvailable")? * 1024.0);
    if total <= 0.0 {
        return None;
    }
    Some((round_decimal((total - available) / total * 100.0, 1), round_decimal(total / (1024.0 * 1024.0), 1)))
}

/// Disk use: used over what a user can still reach plus what is used, one decimal.
#[cfg(any(target_os = "linux", test))]
fn disk_percent(blocks: f64, free: f64, available: f64, fragment: f64) -> f64 {
    let used = (blocks - free) * fragment;
    let reachable = used + available * fragment;
    if reachable <= 0.0 {
        return 0.0;
    }
    round_decimal(used / reachable * 100.0, 1)
}

#[cfg(target_os = "linux")]
pub(super) async fn sample() -> HostMetrics {
    let before = tokio::fs::read_to_string("/proc/stat").await.ok().as_deref().and_then(cpu_busy_total);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let after = tokio::fs::read_to_string("/proc/stat").await.ok().as_deref().and_then(cpu_busy_total);
    let cpu = before.zip(after).map(|(before, after)| cpu_percent(before, after));
    let memory = tokio::fs::read_to_string("/proc/meminfo").await.ok().as_deref().and_then(memory_figures);
    // SAFETY: statvfs fills the zeroed struct for a NUL-terminated path; the result is only read when the call succeeds.
    let disk = unsafe {
        let mut stats: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(c"/".as_ptr(), &mut stats) == 0)
            .then(|| disk_percent(stats.f_blocks as f64, stats.f_bfree as f64, stats.f_bavail as f64, stats.f_frsize as f64))
    };
    HostMetrics { cpu, memory, disk }
}

/// Only Linux has the counters this reads; elsewhere the figures are `null` rather than another system's numbers.
#[cfg(not(target_os = "linux"))]
pub(super) async fn sample() -> HostMetrics {
    HostMetrics::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_and_partial_samples_preserve_stable_wire_shape() {
        assert_eq!(HostMetrics::default().into_wire(), json!({"cpu_usage": null, "memory_usage": null, "memory_total_mb": null, "disk_usage": null}));
        assert_eq!(
            HostMetrics { cpu: Some(25.0), memory: None, disk: Some(0.0) }.into_wire(),
            json!({"cpu_usage": 25.0, "memory_usage": null, "memory_total_mb": null, "disk_usage": 0.0})
        );
    }

    #[test]
    fn independently_constructed_counters_compute_elapsed_fraction() {
        let before = cpu_busy_total("cpu 100 0 100 800 0 0 0 0 0 0\n").unwrap();
        let after = cpu_busy_total("cpu 110 0 110 860 0 0 0 0 0 0\n").unwrap();
        assert_eq!(cpu_percent(before, after), 25.0);
        assert_eq!(memory_figures("MemTotal: 4096 kB\nMemAvailable: 1024 kB\n"), Some((75.0, 4.0)));
        assert_eq!(disk_percent(100.0, 60.0, 40.0, 4096.0), 50.0);
    }

    // Reference values: a python:3.13 container (Linux, psutil 7.2.2) read /proc and asked psutil in the same instants.
    #[test]
    fn host_figures_equal_psutil_on_a_linux_capture() {
        let before = cpu_busy_total("cpu  2265256 0 5558056 597084404 111996 0 580719 0 0 0\ncpu0 1 2 3\n").unwrap();
        let after = cpu_busy_total("cpu  2265356 0 5558056 597085205 111996 0 580720 0 0 0\n").unwrap();
        assert_eq!(cpu_percent(before, after), 11.2);
        assert_eq!(cpu_percent(after, after), 0.0, "no elapsed time");
        // Guest time sits inside user and is left out of the total: the same counters with 50 guest ticks in both samples.
        assert_eq!(cpu_busy_total("cpu  100 0 100 800 0 0 0 0 50 0").unwrap(), (200.0, 1000.0));
        let meminfo = "MemTotal:       16423016 kB\nMemFree:        11522368 kB\nMemAvailable:   13454768 kB\nBuffers:             152 kB\n";
        assert_eq!(memory_figures(meminfo), Some((18.1, 16038.1)));
        assert_eq!(memory_figures("MemTotal: 10 kB\n"), None, "no MemAvailable (kernels before 3.14)");
        assert_eq!(disk_percent(64225280.0, 58782806.0, 58782806.0, 4096.0), 8.5);
        assert_eq!(disk_percent(0.0, 0.0, 0.0, 4096.0), 0.0);
    }

    // On Linux the real counters answer: every figure is a number in range (the values themselves change every moment).
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn host_figures_read_this_linux_machine() {
        let figures = sample().await.into_wire();
        for name in ["cpu_usage", "memory_usage", "disk_usage"] {
            assert!(figures[name].as_f64().is_some_and(|v| (0.0..=100.0).contains(&v)), "{name}: {figures}");
        }
        assert!(figures["memory_total_mb"].as_f64().is_some_and(|v| v > 0.0), "{figures}");
    }
}
