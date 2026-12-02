//! System observation: CPU, memory, and storage volumes (spec §4.3).
//!
//! Contract: `docs/specs/system-collector.md` (REQ-SYS-01..04).
//! Platform adapters: `linux.rs` (Linux/WSL2 procfs + statvfs),
//! `windows.rs` (Win32 API), fallback reports unsupported metrics as
//! unavailable — never as zero (REQ-DATA-13).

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

/// Raw cumulative CPU counters. `total`/`idle` use platform tick units
/// (Linux jiffies, Windows 100 ns units); only deltas are meaningful.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CpuCounters {
    pub total: u64,
    pub idle: u64,
}

/// CPU section of one probe.
#[derive(Clone, Debug)]
pub struct CpuSection {
    pub counters: CpuCounters,
    /// Logical processor count reported by the OS.
    pub logical_count: Option<u32>,
    /// OS-provided load averages (1/5/15 min); `None` where unsupported.
    pub load_1m: Option<f64>,
    pub load_5m: Option<f64>,
    pub load_15m: Option<f64>,
}

/// Memory section of one probe. `available` semantics differ per OS
/// (REQ-SYS-03): Linux `MemAvailable`, Windows available physical, macOS
/// would use memory-pressure — the metric names stay neutral and the
/// platform contract documents the meaning.
#[derive(Clone, Debug)]
pub struct MemorySection {
    pub total_bytes: Option<u64>,
    pub available_bytes: Option<u64>,
    pub swap_total_bytes: Option<u64>,
    pub swap_available_bytes: Option<u64>,
    /// OS-specific pressure indicator (Linux PSI `some avg10`, percent).
    pub pressure_avg10: Option<f64>,
    /// Reclaimable memory in bytes (Linux only): buffers + page cache
    /// excluding tmpfs/shmem + reclaimable slab. On WSL2 this memory
    /// stays inside the VM and is returned to the Windows host only
    /// lazily, so a large value is the signal behind host-side memory
    /// starvation (Issue #120). `None` on platforms without an
    /// equivalent cheap source.
    pub reclaimable_bytes: Option<u64>,
}

/// Result of one system probe. Each section is `None`/empty when the OS
/// cannot provide it; per-volume failures are collected, not fatal.
#[derive(Clone, Debug, Default)]
pub struct SystemSnapshot {
    pub cpu: Option<CpuSection>,
    pub cpu_error: Option<String>,
    pub memory: Option<MemorySection>,
    pub memory_error: Option<String>,
    /// Local persistent volumes only (REQ-SYS-01).
    pub volumes: Vec<crate::storage::VolumeEntry>,
    /// Per-volume probe failures (path included, sanitized later).
    pub volume_errors: Vec<String>,
}

/// Run one system probe, honoring `deadline` between volume statvfs calls.
pub fn probe(deadline: Instant) -> SystemSnapshot {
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

/// CPU busy percentage between two counter readings.
///
/// Returns `None` when there is no previous reading, counters did not
/// advance (reset/reboot), or the interval is degenerate — callers must
/// surface that as unavailable, not zero (REQ-SYS-02, REQ-DATA-13).
pub fn cpu_usage_pct(prev: &CpuCounters, cur: &CpuCounters) -> Option<f64> {
    if cur.total <= prev.total {
        return None;
    }
    let total_delta = (cur.total - prev.total) as f64;
    let idle_delta = cur.idle.saturating_sub(prev.idle) as f64;
    if idle_delta > total_delta {
        return None;
    }
    let busy = (total_delta - idle_delta) / total_delta * 100.0;
    Some(busy.clamp(0.0, 100.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_usage_basic() {
        let prev = CpuCounters {
            total: 1000,
            idle: 400,
        };
        let cur = CpuCounters {
            total: 2000,
            idle: 900,
        };
        // busy delta = (2000-900)-(1000-400)=500; total delta=1000 -> 50%
        assert_eq!(cpu_usage_pct(&prev, &cur), Some(50.0));
    }

    #[test]
    fn cpu_usage_no_previous_or_reset_is_none() {
        let a = CpuCounters {
            total: 100,
            idle: 50,
        };
        assert_eq!(cpu_usage_pct(&a, &a), None);
        let reset = CpuCounters { total: 10, idle: 5 };
        assert_eq!(cpu_usage_pct(&a, &reset), None);
    }

    #[test]
    fn cpu_usage_idle_cannot_exceed_total() {
        let prev = CpuCounters {
            total: 100,
            idle: 90,
        };
        // idle delta larger than total delta -> inconsistent, unavailable
        let cur = CpuCounters {
            total: 200,
            idle: 250,
        };
        assert_eq!(cpu_usage_pct(&prev, &cur), None);
    }
}
