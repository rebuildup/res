//! Linux/WSL2 system probe via procfs + statvfs.
//!
//! Contract: `docs/specs/system-collector.md`. WSL2 reports the guest
//! filesystem (the virtual disk backing the distro); Windows drives
//! mounted through drvfs/9p are excluded — host capacity is the Windows
//! side's observation (REQ-WSL-03/04).

use std::ffi::CString;
use std::fs;
use std::time::Instant;

use super::{CpuCounters, CpuSection, MemorySection, SystemSnapshot};
use crate::storage::VolumeEntry;

/// Local persistent filesystem types worth reporting. Pseudo/network/
/// interop filesystems (tmpfs, overlay, drvfs, 9p, squashfs, proc, …)
/// are absent by construction (REQ-SYS-01).
const LOCAL_FS_TYPES: &[&str] = &[
    "ext2", "ext3", "ext4", "xfs", "btrfs", "f2fs", "zfs", "vfat", "msdos", "ntfs", "ntfs3",
    "exfat",
];

pub fn probe(deadline: Instant) -> SystemSnapshot {
    let mut snap = SystemSnapshot::default();

    match cpu_section() {
        Ok(c) => snap.cpu = Some(c),
        Err(e) => snap.cpu_error = Some(e),
    }
    match memory_section() {
        Ok(m) => snap.memory = Some(m),
        Err(e) => snap.memory_error = Some(e),
    }
    probe_volumes(deadline, &mut snap);
    snap
}

fn cpu_section() -> Result<CpuSection, String> {
    let stat = fs::read_to_string("/proc/stat").map_err(|e| format!("/proc/stat: {e}"))?;
    let (counters, logical_count) =
        parse_proc_stat(&stat).ok_or_else(|| "/proc/stat: unparsable".to_string())?;
    let load = fs::read_to_string("/proc/loadavg")
        .ok()
        .and_then(|s| parse_loadavg(&s));
    Ok(CpuSection {
        counters,
        logical_count,
        load_1m: load.map(|l| l[0]),
        load_5m: load.map(|l| l[1]),
        load_15m: load.map(|l| l[2]),
    })
}

/// Parse the aggregate `cpu` line and count `cpuN` lines.
/// Returns (counters, logical_count). Exposed for tests.
pub(crate) fn parse_proc_stat(text: &str) -> Option<(CpuCounters, Option<u32>)> {
    let mut counters = None;
    let mut logical = 0u32;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("cpu ") {
            let fields: Vec<u64> = rest
                .split_whitespace()
                .filter_map(|f| f.parse().ok())
                .collect();
            if fields.len() < 4 {
                return None;
            }
            // user nice system idle iowait irq softirq steal [guest...]
            let idle = fields[3] + fields.get(4).copied().unwrap_or(0);
            let total: u64 = fields.iter().take(8).sum();
            counters = Some(CpuCounters { total, idle });
        } else if line.starts_with("cpu")
            && line[3..].chars().next().is_some_and(|c| c.is_ascii_digit())
        {
            logical += 1;
        }
    }
    counters.map(|c| (c, if logical > 0 { Some(logical) } else { None }))
}

/// Parse `/proc/loadavg`: "0.12 0.34 0.56 1/234 5678".
pub(crate) fn parse_loadavg(text: &str) -> Option<[f64; 3]> {
    let mut it = text.split_whitespace();
    Some([
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
    ])
}

fn memory_section() -> Result<MemorySection, String> {
    let text = fs::read_to_string("/proc/meminfo").map_err(|e| format!("/proc/meminfo: {e}"))?;
    let kb = |key: &str| -> Option<u64> {
        text.lines().find_map(|l| {
            l.strip_prefix(key)
                .and_then(|r| r.trim_start().strip_suffix("kB"))
                .and_then(|v| v.trim().parse::<u64>().ok())
        })
    };
    // Linux `available` = MemAvailable (spec §4.3 distinguishes semantics).
    let total_kb = kb("MemTotal:");
    let avail_kb = kb("MemAvailable:");
    let swap_total_kb = kb("SwapTotal:");
    let swap_free_kb = kb("SwapFree:");
    if total_kb.is_none() && avail_kb.is_none() {
        return Err("/proc/meminfo: missing MemTotal/MemAvailable".to_string());
    }
    let pressure_avg10 = fs::read_to_string("/proc/pressure/memory")
        .ok()
        .and_then(|s| parse_psi_avg10(&s));
    let reclaimable_bytes = reclaimable_kb(&kb).map(|v| v.saturating_mul(1024));
    Ok(MemorySection {
        total_bytes: total_kb.map(|v| v * 1024),
        available_bytes: avail_kb.map(|v| v * 1024),
        swap_total_bytes: swap_total_kb.map(|v| v * 1024),
        swap_available_bytes: swap_free_kb.map(|v| v * 1024),
        pressure_avg10,
        reclaimable_bytes,
    })
}

/// Reclaimable memory in kB = `Buffers` + (`Cached` − `Shmem`) +
/// `SReclaimable`. Linux `Cached` includes tmpfs/shared memory
/// (`Shmem`), which holds live data that `drop_caches` will not
/// release, so it is excluded (Issue #125). On WSL2 the remainder stays
/// inside the VM and is returned to the host only lazily; it is the
/// pool that starves the Windows host when it grows large (Issue #120).
fn reclaimable_kb(kb: &dyn Fn(&str) -> Option<u64>) -> Option<u64> {
    let shmem = kb("Shmem:").unwrap_or(0);
    let cached = kb("Cached:").map(|c| c.saturating_sub(shmem));
    [kb("Buffers:"), cached, kb("SReclaimable:")]
        .into_iter()
        .flatten()
        .reduce(|a, b| a.saturating_add(b))
}

/// Extract `avg10` from a PSI line: "some avg10=0.12 avg60=... total=...".
pub(crate) fn parse_psi_avg10(text: &str) -> Option<f64> {
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("some ") {
            for field in rest.split_whitespace() {
                if let Some(v) = field.strip_prefix("avg10=") {
                    return v.parse().ok();
                }
            }
        }
    }
    None
}

fn probe_volumes(deadline: Instant, snap: &mut SystemSnapshot) {
    let mounts = match fs::read_to_string("/proc/mounts") {
        Ok(m) => m,
        Err(e) => {
            snap.volume_errors.push(format!("/proc/mounts: {e}"));
            return;
        }
    };
    let mut seen_devices: std::collections::HashSet<String> = Default::default();
    for entry in parse_mounts(&mounts) {
        if Instant::now() >= deadline {
            snap.volume_errors
                .push("volume scan exceeded deadline".to_string());
            break;
        }
        if !LOCAL_FS_TYPES.contains(&entry.fs_type.as_str()) {
            continue;
        }
        // Read-only mounts (e.g. the WSL2 kernel-headers image) are
        // fixed-size by design; their capacity is not actionable and
        // must not raise disk findings (Issue #47).
        if entry.read_only {
            continue;
        }
        // One report per backing device; bind mounts share capacity.
        if !seen_devices.insert(entry.device.clone()) {
            continue;
        }
        match statvfs(&entry.mount_point) {
            Some((total, avail, used)) => snap.volumes.push(VolumeEntry {
                volume_key: entry.mount_point.clone(),
                mount_point: entry.mount_point,
                fs_type: Some(entry.fs_type),
                volume_id: Some(entry.device),
                total_bytes: Some(total),
                available_bytes: Some(avail),
                used_bytes: Some(used),
            }),
            None => snap
                .volume_errors
                .push(format!("statvfs {}: failed", entry.mount_point)),
        }
    }
}

struct MountEntry {
    device: String,
    mount_point: String,
    fs_type: String,
    read_only: bool,
}

/// Parse `/proc/mounts` (device, mount, fstype, options columns;
/// octal escapes in paths).
fn parse_mounts(text: &str) -> Vec<MountEntry> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut cols = line.split_whitespace();
        let (Some(dev), Some(mnt), Some(fs), Some(opts)) =
            (cols.next(), cols.next(), cols.next(), cols.next())
        else {
            continue;
        };
        out.push(MountEntry {
            device: dev.to_string(),
            mount_point: unescape_mount(mnt),
            fs_type: fs.to_string(),
            read_only: opts.split(',').any(|o| o == "ro"),
        });
    }
    out
}

/// `/proc/mounts` escapes spaces etc. as `\040` octal sequences.
fn unescape_mount(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 3 < bytes.len() {
            let oct = &s[i + 1..i + 4];
            if oct.bytes().all(|b| (b'0'..=b'7').contains(&b))
                && let Ok(v) = u8::from_str_radix(oct, 8)
            {
                out.push(v);
                i += 4;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn statvfs(path: &str) -> Option<(i64, i64, i64)> {
    let c = CString::new(path).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `st` is a valid out-pointer; `c` is NUL-terminated.
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let frsize = if st.f_frsize != 0 {
        st.f_frsize as u64
    } else {
        st.f_bsize as u64
    };
    if frsize == 0 {
        return None;
    }
    let total = st.f_blocks as u64 * frsize;
    let avail = st.f_bavail as u64 * frsize;
    let used = st.f_blocks.saturating_sub(st.f_bfree) as u64 * frsize;
    Some((
        total.min(i64::MAX as u64) as i64,
        avail.min(i64::MAX as u64) as i64,
        used.min(i64::MAX as u64) as i64,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proc_stat_parses_aggregate_and_counts() {
        let text = "cpu  100 0 50 800 20 5 10 0 0 0\n\
                    cpu0 50 0 25 400 10 2 5 0 0 0\n\
                    cpu1 50 0 25 400 10 3 5 0 0 0\n\
                    intr 123\n";
        let (c, n) = parse_proc_stat(text).unwrap();
        assert_eq!(c.total, 985);
        assert_eq!(c.idle, 820);
        assert_eq!(n, Some(2));
    }

    #[test]
    fn loadavg_parses() {
        assert_eq!(
            parse_loadavg("0.5 0.25 0.1 2/100 999\n"),
            Some([0.5, 0.25, 0.1])
        );
        assert_eq!(parse_loadavg(""), None);
    }

    #[test]
    fn reclaimable_kb_excludes_shmem() {
        // Cached includes tmpfs/shmem; only the disk-cache remainder is
        // reclaimable via drop_caches (Issue #125).
        let kb = |key: &str| -> Option<u64> {
            Some(match key {
                "Buffers:" => 100,
                "Cached:" => 1000,
                "Shmem:" => 400,
                "SReclaimable:" => 50,
                _ => return None,
            })
        };
        // 100 + (1000 - 400) + 50 = 750
        assert_eq!(reclaimable_kb(&kb), Some(750));
        // Shmem larger than Cached saturates instead of underflowing.
        let kb2 = |key: &str| -> Option<u64> {
            Some(match key {
                "Cached:" => 100,
                "Shmem:" => 900,
                _ => return None,
            })
        };
        assert_eq!(reclaimable_kb(&kb2), Some(0));
        // Missing keys contribute nothing; all-missing -> None.
        let none = |_: &str| -> Option<u64> { None };
        assert_eq!(reclaimable_kb(&none), None);
    }

    #[test]
    fn psi_avg10_parses() {
        let text = "some avg10=1.50 avg60=0.80 avg300=0.20 total=123\nfull avg10=0.00\n";
        assert_eq!(parse_psi_avg10(text), Some(1.5));
        assert_eq!(parse_psi_avg10(""), None);
    }

    #[test]
    fn mounts_parse_and_unescape() {
        let text = "/dev/sda1 / ext4 rw,relatime 0 0\n\
                    C:\\\\tools /mnt/c drvfs rw 0 0\n\
                    tmpfs /run tmpfs rw 0 0\n";
        let m = parse_mounts(text);
        assert_eq!(m.len(), 3);
        assert_eq!(m[0].device, "/dev/sda1");
        assert_eq!(m[0].fs_type, "ext4");
        assert!(!m[0].read_only);
        assert_eq!(m[2].fs_type, "tmpfs");
    }

    #[test]
    fn mounts_detect_read_only() {
        // Issue #47: `ro` must be matched as a standalone option,
        // not inside e.g. `errors=remount-ro`.
        let text = "/dev/sdb /usr/src/linux-headers ext4 ro,relatime 0 0\n\
                    /dev/sda1 / ext4 rw,errors=remount-ro 0 0\n";
        let m = parse_mounts(text);
        assert!(m[0].read_only);
        assert!(!m[1].read_only);
    }

    #[test]
    fn mount_unescape_space() {
        let m = parse_mounts("/dev/sdb1 /media/My\\040Disk ext4 rw 0 0\n");
        assert_eq!(m[0].mount_point, "/media/My Disk");
    }
}
