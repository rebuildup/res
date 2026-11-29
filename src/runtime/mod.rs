//! Runtime observation: processes, ports, and network interfaces
//! (spec §4.4, RUN-01..04).
//!
//! Contract: `docs/specs/runtime-collector.md`. Platform adapters:
//! `linux.rs` (procfs), `windows.rs` (Win32 API), fallback reports
//! unsupported sections as errors — never fabricated data
//! (REQ-DATA-13). Command lines and environment variables are never
//! read into the observation model (REQ-SEC-02).

use std::time::Instant;

pub mod collector;

#[cfg(target_os = "macos")]
mod darwin;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod unsupported;
#[cfg(windows)]
mod windows;

/// One network interface reading (REQ-RUN-04).
#[derive(Clone, Debug)]
pub struct NetInterface {
    pub ifname: String,
    /// OS link state string (`up`, `down`, `unknown`, ...); `None` when
    /// the platform does not expose it.
    pub link_state: Option<String>,
    /// Coarse classification: `physical`, `loopback`, `virtual`,
    /// `tunnel`, or `None` when unknown.
    pub if_kind: Option<String>,
    /// Cumulative received octets since interface creation.
    pub rx_bytes: Option<u64>,
    /// Cumulative transmitted octets since interface creation.
    pub tx_bytes: Option<u64>,
}

/// Result of one runtime probe. Each section is independent: a failure
/// in one section does not discard the others (partial observation).
#[derive(Clone, Debug, Default)]
pub struct RuntimeSnapshot {
    pub processes: Vec<crate::storage::ProcessEntry>,
    pub process_error: Option<String>,
    pub ports: Vec<crate::storage::PortEntry>,
    pub port_error: Option<String>,
    pub interfaces: Vec<NetInterface>,
    pub net_error: Option<String>,
}

impl RuntimeSnapshot {
    /// `true` when at least one section produced data.
    pub fn has_data(&self) -> bool {
        !self.processes.is_empty() || !self.ports.is_empty() || !self.interfaces.is_empty()
    }
}

/// Run one runtime probe, honoring `deadline` between expensive scans
/// (process enumeration, fd walks, interface enumeration).
pub fn probe(deadline: Instant) -> RuntimeSnapshot {
    #[cfg(target_os = "linux")]
    {
        linux::probe(deadline)
    }
    #[cfg(target_os = "macos")]
    {
        darwin::probe(deadline)
    }
    #[cfg(windows)]
    {
        windows::probe(deadline)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = deadline;
        unsupported::probe()
    }
}

/// Interval CPU percentage of one process between two cumulative CPU
/// readings, in percent of a single logical processor.
///
/// Returns `None` when counters are missing, went backwards (counter
/// reset / PID reuse), or the wall interval is degenerate — callers
/// must surface that as unavailable, never zero (REQ-DATA-13).
/// Values may exceed 100 on multi-threaded processes.
pub fn cpu_interval_pct(prev_cpu_ms: i64, cur_cpu_ms: i64, wall_ms: i64) -> Option<f64> {
    if wall_ms <= 0 || cur_cpu_ms < prev_cpu_ms {
        return None;
    }
    let cpu = (cur_cpu_ms - prev_cpu_ms) as f64;
    Some(cpu / wall_ms as f64 * 100.0)
}

/// Derive per-process `cpu_usage` for a fresh snapshot by matching each
/// process to the previous observation's `(pid, process_started_at)`.
/// `prev` rows come from the latest data observation; `prev_finished_at`
/// is that observation's `finished_at`.
pub fn apply_cpu_usage(
    processes: &mut [crate::storage::ProcessEntry],
    prev: &[crate::storage::ProcessRow],
    prev_finished_at: i64,
    cur_finished_at: i64,
) {
    use std::collections::HashMap;
    let wall = cur_finished_at - prev_finished_at;
    let map: HashMap<(i64, Option<i64>), &crate::storage::ProcessRow> = prev
        .iter()
        .map(|p| ((p.pid, p.process_started_at), p))
        .collect();
    for p in processes.iter_mut() {
        let Some(prev_row) = map.get(&(p.pid, p.process_started_at)) else {
            continue;
        };
        let (Some(pc), Some(cc)) = (prev_row.cpu_time_ms, p.cpu_time_ms) else {
            continue;
        };
        p.cpu_usage = cpu_interval_pct(pc, cc, wall);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_interval_basic() {
        // 500ms CPU over 2000ms wall -> 25% of one CPU.
        assert_eq!(cpu_interval_pct(1000, 1500, 2000), Some(25.0));
    }

    #[test]
    fn cpu_interval_rejects_bad_input() {
        assert_eq!(cpu_interval_pct(100, 100, 1000), Some(0.0));
        assert_eq!(cpu_interval_pct(200, 100, 1000), None); // backwards
        assert_eq!(cpu_interval_pct(100, 200, 0), None); // no wall time
    }

    #[test]
    fn apply_cpu_usage_matches_pid_and_start() {
        let mut cur = vec![crate::storage::ProcessEntry {
            pid: 42,
            process_started_at: Some(1000),
            cpu_time_ms: Some(500),
            ..Default::default()
        }];
        let prev = vec![crate::storage::ProcessRow {
            pid: 42,
            process_started_at: Some(1000),
            cpu_time_ms: Some(300),
            ..Default::default()
        }];
        apply_cpu_usage(&mut cur, &prev, 9000, 11000);
        // (500-300)ms / 2000ms wall = 10%
        assert_eq!(cur[0].cpu_usage, Some(10.0));
    }

    #[test]
    fn apply_cpu_usage_skips_pid_reuse() {
        let mut cur = vec![crate::storage::ProcessEntry {
            pid: 42,
            process_started_at: Some(5000), // different start -> reuse
            cpu_time_ms: Some(10),
            ..Default::default()
        }];
        let prev = vec![crate::storage::ProcessRow {
            pid: 42,
            process_started_at: Some(1000),
            cpu_time_ms: Some(300),
            ..Default::default()
        }];
        apply_cpu_usage(&mut cur, &prev, 9000, 11000);
        assert_eq!(cur[0].cpu_usage, None);
    }
}
