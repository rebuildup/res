//! macOS system probe via sysctl + Mach `host_statistics` + statvfs.
//!
//! Contract: `docs/specs/system-collector.md`. CPU counters come from
//! `host_statistics(HOST_CPU_LOAD_INFO)` (user/system/idle/nice ticks —
//! units cancel in deltas); memory from `sysctlbyname` (`hw.memsize`,
//! `vm.swapusage`, `kern.memorystatus_level`) plus `HOST_VM_INFO` page
//! counts; volumes from `mount` enumeration + `statvfs`. APFS volumes
//! share one container's capacity, so they are deduplicated by
//! container device (REQ-SYS-01).

use std::ffi::CString;
use std::process::Command;
use std::time::Instant;

use super::{CpuCounters, CpuSection, MemorySection, SystemSnapshot};
use crate::storage::VolumeEntry;

/// Local persistent filesystem types worth reporting. Pseudo/network
/// filesystems (devfs, autofs, smbfs, nfs, …) are absent by
/// construction (REQ-SYS-01).
const LOCAL_FS_TYPES: &[&str] = &["apfs", "hfs", "ufs", "msdos", "exfat", "ntfs"];

// ------------------------------------------------------------- Mach FFI

unsafe extern "C" {
    fn mach_host_self() -> u32;
    /// `host_statistics` (32-bit flavor variant). `host_info_out` is an
    /// array of `integer_t` (i32); `count` is in/out in integer_t units.
    fn host_statistics(host: u32, flavor: i32, info: *mut i32, count: *mut u32) -> i32;
}

const HOST_CPU_LOAD_INFO: i32 = 3;
const HOST_VM_INFO: i32 = 2;
const KERN_SUCCESS: i32 = 0;

/// `struct host_cpu_load_info`: `natural_t cpu_ticks[CPU_STATE_MAX]`
/// with CPU_STATE_{USER=0, SYSTEM=1, IDLE=2, NICE=3}.
const CPU_TICKS: usize = 4;

/// `struct vm_statistics` (rev2): 15 `natural_t` page counts.
#[repr(C)]
#[derive(Default)]
struct VmStatistics {
    free_count: u32,
    active_count: u32,
    inactive_count: u32,
    wire_count: u32,
    zero_fill_count: u32,
    reactivations: u32,
    pageins: u32,
    pageouts: u32,
    faults: u32,
    cow_faults: u32,
    lookups: u32,
    hits: u32,
    purgeable_count: u32,
    purges: u32,
    speculative_count: u32,
}
const VM_STAT_COUNT: u32 = 15;

/// `struct xsw_usage` from `<sys/sysctl.h>`.
#[repr(C)]
struct XswUsage {
    xsu_total: u64,
    xsu_used: u64,
    xsu_pagesize: u32,
    xsu_encrypted: u8,
}

fn sysctl_bytes(name: &str) -> Result<Vec<u8>, String> {
    let c = CString::new(name).map_err(|_| format!("sysctl name {name:?}: interior NUL"))?;
    let mut len: usize = 0;
    // SAFETY: oldp NULL with *oldlenp 0 queries the required size.
    let rc = unsafe {
        libc::sysctlbyname(
            c.as_ptr(),
            std::ptr::null_mut(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 || len == 0 || len > 1 << 20 {
        return Err(format!("sysctl {name}: query failed (rc={rc}, len={len})"));
    }
    let mut buf = vec![0u8; len];
    let rc = unsafe {
        libc::sysctlbyname(
            c.as_ptr(),
            buf.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return Err(format!("sysctl {name}: read failed (rc={rc})"));
    }
    buf.truncate(len);
    Ok(buf)
}

fn sysctl_u64(name: &str) -> Result<u64, String> {
    let b = sysctl_bytes(name)?;
    if b.len() < 8 {
        return Err(format!("sysctl {name}: short value"));
    }
    Ok(u64::from_ne_bytes(b[..8].try_into().unwrap()))
}

fn sysctl_i32(name: &str) -> Result<i32, String> {
    let b = sysctl_bytes(name)?;
    if b.len() < 4 {
        return Err(format!("sysctl {name}: short value"));
    }
    Ok(i32::from_ne_bytes(b[..4].try_into().unwrap()))
}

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
    // host_statistics(HOST_CPU_LOAD_INFO): 4 natural_t cpu_ticks.
    let mut buf = [0u32; 8];
    let mut count: u32 = CPU_TICKS as u32;
    // SAFETY: buf is a valid out-array of at least `count` integer_t;
    // mach_host_self returns a valid host port for this process.
    let kr = unsafe {
        host_statistics(
            mach_host_self(),
            HOST_CPU_LOAD_INFO,
            buf.as_mut_ptr().cast::<i32>(),
            &mut count,
        )
    };
    if kr != KERN_SUCCESS || count < CPU_TICKS as u32 {
        return Err(format!(
            "host_statistics(CPU_LOAD_INFO): kr={kr} count={count}"
        ));
    }
    let user = buf[0] as u64;
    let system = buf[1] as u64;
    let idle = buf[2] as u64;
    let nice = buf[3] as u64;
    let counters = CpuCounters {
        total: user + system + idle + nice,
        idle,
    };
    let logical_count = {
        let v = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) };
        if v > 0 { Some(v as u32) } else { None }
    };
    let load = getloadavg();
    Ok(CpuSection {
        counters,
        logical_count,
        load_1m: load.map(|l| l[0]),
        load_5m: load.map(|l| l[1]),
        load_15m: load.map(|l| l[2]),
    })
}

fn getloadavg() -> Option<[f64; 3]> {
    let mut buf = [0f64; 3];
    // SAFETY: buf has room for 3 elements.
    if unsafe { libc::getloadavg(buf.as_mut_ptr(), 3) } != 3 {
        return None;
    }
    Some(buf)
}

fn memory_section() -> Result<MemorySection, String> {
    let total_bytes = sysctl_u64("hw.memsize").ok();
    // kern.memorystatus_level: OS memory-pressure percentage (higher =
    // more headroom). Absent on some systems — not fatal.
    let pressure_avg10 = sysctl_i32("kern.memorystatus_level").ok().map(|v| v as f64);

    // HOST_VM_INFO page counts for an `available` approximation:
    // free + inactive + speculative pages (purgeable pages are
    // file-cache backed and excluded — documented approximation).
    let page_size = {
        let v = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        if v > 0 { v as u64 } else { 4096 }
    };
    let mut vms: VmStatistics = unsafe { std::mem::zeroed() };
    let mut count: u32 = VM_STAT_COUNT;
    // SAFETY: vms is a valid out-struct sized for `count` integer_t;
    // the kernel may report a smaller count on older revs.
    let kr = unsafe {
        host_statistics(
            mach_host_self(),
            HOST_VM_INFO,
            (&mut vms as *mut VmStatistics).cast::<i32>(),
            &mut count,
        )
    };
    let available_bytes = if kr == KERN_SUCCESS && count >= 13 {
        let pages =
            vms.free_count as u64 + vms.inactive_count as u64 + vms.speculative_count as u64;
        Some(pages.saturating_mul(page_size))
    } else {
        None
    };

    let (swap_total, swap_used) = sysctl_bytes("vm.swapusage")
        .ok()
        .and_then(|b| {
            if b.len() < std::mem::size_of::<XswUsage>() {
                return None;
            }
            let x: XswUsage = unsafe { std::ptr::read_unaligned(b.as_ptr().cast()) };
            Some((x.xsu_total, x.xsu_used))
        })
        .map(|(t, u)| (Some(t), Some(t.saturating_sub(u))))
        .unwrap_or((None, None));

    if total_bytes.is_none() && available_bytes.is_none() && swap_total.is_none() {
        return Err("sysctl: no memory metrics available".to_string());
    }
    Ok(MemorySection {
        total_bytes,
        available_bytes,
        swap_total_bytes: swap_total,
        swap_available_bytes: swap_used,
        pressure_avg10,
        reclaimable_bytes: None,
    })
}

// ---------------------------------------------------------------- volumes

struct MountEntry {
    device: String,
    mount_point: String,
    fs_type: String,
    read_only: bool,
}

/// Parse `mount` output: `<dev> on <dir> (<fstype>, <opts...>)`.
/// Mount points containing " on " are not produced by macOS mount for
/// real volumes; the LAST " on " is used defensively.
fn parse_mount_output(text: &str) -> Vec<MountEntry> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some((dev, rest)) = line.rsplit_once(" on ") else {
            continue;
        };
        let Some((mnt, opts)) = rest.split_once('(') else {
            continue;
        };
        let Some(opts) = opts.strip_suffix(')') else {
            continue;
        };
        let mut parts = opts.split(',').map(str::trim);
        let Some(fs_type) = parts.next() else {
            continue;
        };
        if fs_type.is_empty() {
            continue;
        }
        // `read-only`/`rdonly` mounts (sealed system volume, disk
        // images) have fixed capacity that is not actionable (Issue #47).
        let read_only = parts.any(|o| o == "read-only" || o == "rdonly");
        out.push(MountEntry {
            device: dev.trim().to_string(),
            mount_point: mnt.trim().to_string(),
            fs_type: fs_type.to_string(),
            read_only,
        });
    }
    out
}

/// APFS volumes in one container share capacity; normalize the device
/// node (`disk3s1s1` -> `disk3`) so one entry is reported per container.
fn volume_dedupe_key(entry: &MountEntry) -> String {
    if entry.fs_type != "apfs" {
        return entry.device.clone();
    }
    let mut key = entry.device.as_str();
    while let Some(idx) = key.rfind('s') {
        let tail = &key[idx + 1..];
        if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) {
            key = &key[..idx];
        } else {
            break;
        }
    }
    key.to_string()
}

fn probe_volumes(deadline: Instant, snap: &mut SystemSnapshot) {
    let output = match Command::new("mount")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
    {
        Ok(o) if o.status.success() => o,
        Ok(o) => {
            snap.volume_errors
                .push(format!("mount exited with {}", o.status));
            return;
        }
        Err(e) => {
            snap.volume_errors.push(format!("mount: {e}"));
            return;
        }
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut seen: std::collections::HashSet<String> = Default::default();
    for entry in parse_mount_output(&text) {
        if Instant::now() >= deadline {
            snap.volume_errors
                .push("volume scan exceeded deadline".to_string());
            break;
        }
        if !LOCAL_FS_TYPES.contains(&entry.fs_type.as_str()) {
            continue;
        }
        if entry.read_only {
            continue;
        }
        let key = volume_dedupe_key(&entry);
        if !seen.insert(key) {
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
    fn mount_output_parses() {
        let text = "/dev/disk3s1s1 on / (apfs, sealed, local, journaled)\n\
                    devfs on /dev (devfs, local, nobrowse)\n\
                    /dev/disk3s5 on /System/Volumes/Data (apfs, local, journaled)\n";
        let m = parse_mount_output(text);
        assert_eq!(m.len(), 3);
        assert_eq!(m[0].device, "/dev/disk3s1s1");
        assert_eq!(m[0].fs_type, "apfs");
        assert_eq!(m[0].mount_point, "/");
        assert_eq!(m[1].fs_type, "devfs");
        assert_eq!(m[2].mount_point, "/System/Volumes/Data");
    }

    #[test]
    fn mount_output_detects_read_only() {
        let text = "/dev/disk3s1s1 on / (apfs, sealed, local, read-only, journaled)\n\
                    /dev/disk3s5 on /System/Volumes/Data (apfs, local, journaled)\n\
                    /dev/disk6s1 on /Volumes/Install (hfs, local, nodev, nosuid, read-only)\n";
        let m = parse_mount_output(text);
        assert!(m[0].read_only);
        assert!(!m[1].read_only);
        assert!(m[2].read_only);
    }

    #[test]
    fn apfs_container_dedupes() {
        let sys = MountEntry {
            device: "/dev/disk3s1s1".into(),
            mount_point: "/".into(),
            fs_type: "apfs".into(),
            read_only: false,
        };
        let data = MountEntry {
            device: "/dev/disk3s5".into(),
            mount_point: "/System/Volumes/Data".into(),
            fs_type: "apfs".into(),
            read_only: false,
        };
        assert_eq!(volume_dedupe_key(&sys), volume_dedupe_key(&data));
        let other = MountEntry {
            device: "/dev/disk5s1".into(),
            mount_point: "/Volumes/Ext".into(),
            fs_type: "apfs".into(),
            read_only: false,
        };
        assert_ne!(volume_dedupe_key(&sys), volume_dedupe_key(&other));
        // Non-APFS keeps its device node.
        let hfs = MountEntry {
            device: "/dev/disk4s2".into(),
            mount_point: "/Volumes/Old".into(),
            fs_type: "hfs".into(),
            read_only: false,
        };
        assert_eq!(volume_dedupe_key(&hfs), "/dev/disk4s2");
    }
}
