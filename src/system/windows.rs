//! Windows system probe via Win32 API (no PDH; CPU uses `GetSystemTimes`
//! counter deltas per REQ-SYS-02).
//!
//! Contract: `docs/specs/system-collector.md`.

use std::time::Instant;

use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
};
use windows_sys::Win32::System::SystemInformation::{
    GetSystemInfo, GlobalMemoryStatusEx, MEMORYSTATUSEX, SYSTEM_INFO,
};
use windows_sys::Win32::System::Threading::GetSystemTimes;
use windows_sys::Win32::System::WindowsProgramming::DRIVE_FIXED;

use super::{CpuCounters, CpuSection, MemorySection, SystemSnapshot};
use crate::storage::VolumeEntry;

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

fn filetime_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64
}

fn cpu_section() -> Result<CpuSection, String> {
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: all out-params are valid FILETIME pointers.
    let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
    if ok == 0 {
        return Err("GetSystemTimes failed".to_string());
    }
    let idle_t = filetime_to_u64(idle);
    let kernel_t = filetime_to_u64(kernel);
    let user_t = filetime_to_u64(user);
    // kernel time includes idle time.
    let total = kernel_t.saturating_add(user_t);
    let mut info = SYSTEM_INFO::default();
    // SAFETY: `info` is a valid out-param.
    unsafe { GetSystemInfo(&mut info) };
    Ok(CpuSection {
        counters: CpuCounters {
            total,
            idle: idle_t,
        },
        logical_count: (info.dwNumberOfProcessors > 0).then_some(info.dwNumberOfProcessors),
        load_1m: None,
        load_5m: None,
        load_15m: None,
    })
}

fn memory_section() -> Result<MemorySection, String> {
    let mut st = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `st` is initialized with the correct dwLength.
    if unsafe { GlobalMemoryStatusEx(&mut st) } == 0 {
        return Err("GlobalMemoryStatusEx failed".to_string());
    }
    // Page-file counters include physical memory; the swap-like remainder
    // is reported separately so consumers can distinguish the semantics.
    let swap_total = st.ullTotalPageFile.saturating_sub(st.ullTotalPhys);
    let swap_avail = st.ullAvailPageFile.saturating_sub(st.ullAvailPhys);
    Ok(MemorySection {
        total_bytes: Some(st.ullTotalPhys),
        available_bytes: Some(st.ullAvailPhys),
        swap_total_bytes: Some(swap_total),
        swap_available_bytes: Some(swap_avail),
        pressure_avg10: None,
        reclaimable_bytes: None,
    })
}

fn wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn probe_volumes(deadline: Instant, snap: &mut SystemSnapshot) {
    // SAFETY: GetLogicalDrives takes no arguments.
    let mask = unsafe { GetLogicalDrives() };
    for i in 0..26u32 {
        if Instant::now() >= deadline {
            snap.volume_errors
                .push("volume scan exceeded deadline".to_string());
            break;
        }
        if mask & (1 << i) == 0 {
            continue;
        }
        let letter = (b'A' + i as u8) as char;
        let root = format!("{letter}:\\");
        let root_w = wide_z(&root);
        // SAFETY: root_w is NUL-terminated.
        let drive_type = unsafe { GetDriveTypeW(root_w.as_ptr()) };
        if drive_type != DRIVE_FIXED {
            continue;
        }
        match volume_info(&root_w) {
            Some(p) => {
                snap.volumes.push(VolumeEntry {
                    volume_key: root.clone(),
                    mount_point: root,
                    fs_type: p.fs_type,
                    volume_id: p.volume_id,
                    total_bytes: Some(p.total),
                    available_bytes: Some(p.avail),
                    used_bytes: Some(p.used),
                });
            }
            None => snap.volume_errors.push(format!("{root}: probe failed")),
        }
    }
}

struct VolumeProbe {
    fs_type: Option<String>,
    volume_id: Option<String>,
    total: i64,
    avail: i64,
    used: i64,
}

fn volume_info(root_w: &[u16]) -> Option<VolumeProbe> {
    let mut avail_to_caller: u64 = 0;
    let mut total: u64 = 0;
    let mut total_free: u64 = 0;
    // SAFETY: out-params are valid u64 pointers; root_w NUL-terminated.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            root_w.as_ptr(),
            &mut avail_to_caller,
            &mut total,
            &mut total_free,
        )
    };
    if ok == 0 || total == 0 {
        return None;
    }
    let mut name_buf = [0u16; 261];
    let mut serial: u32 = 0;
    let mut max_comp: u32 = 0;
    let mut flags: u32 = 0;
    let mut fs_buf = [0u16; 261];
    // SAFETY: buffers are correctly sized and NUL-terminated on return.
    let ok = unsafe {
        GetVolumeInformationW(
            root_w.as_ptr(),
            name_buf.as_mut_ptr(),
            name_buf.len() as u32,
            &mut serial,
            &mut max_comp,
            &mut flags,
            fs_buf.as_mut_ptr(),
            fs_buf.len() as u32,
        )
    };
    let fs_type = if ok != 0 {
        let fs = from_wide(&fs_buf);
        if fs.is_empty() { None } else { Some(fs) }
    } else {
        None
    };
    let volume_id = if ok != 0 && serial != 0 {
        Some(format!("{serial:08X}"))
    } else {
        None
    };
    let used = total.saturating_sub(total_free);
    Some(VolumeProbe {
        fs_type,
        volume_id,
        total: total.min(i64::MAX as u64) as i64,
        avail: avail_to_caller.min(i64::MAX as u64) as i64,
        used: used.min(i64::MAX as u64) as i64,
    })
}
