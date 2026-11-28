//! Windows runtime probe via Win32 API (Toolhelp32, iphlpapi).
//!
//! Contract: `docs/specs/runtime-collector.md`. Fields that require
//! opening a process handle degrade to `None` when access is denied —
//! no elevation is required or assumed (REQ-RUN-01). Interface counters
//! come from `GetIfTable` (`dwInOctets`/`dwOutOctets` are 32-bit and can
//! wrap; readers must treat negative deltas as counter resets).

use std::time::Instant;

use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetAdaptersInfo, GetExtendedTcpTable, GetExtendedUdpTable, GetIfTable, IP_ADAPTER_INFO,
    MIB_IFROW, MIB_IFTABLE, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID, MIB_UDP6ROW_OWNER_PID,
    MIB_UDPROW_OWNER_PID, TCP_TABLE_OWNER_PID_ALL, UDP_TABLE_OWNER_PID,
};
use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_VM_READ, QueryFullProcessImageNameW,
};

use super::{NetInterface, RuntimeSnapshot};
use crate::storage::{PortEntry, ProcessEntry};

/// FILETIME epoch offset: 1601-01-01 -> 1970-01-01 in 100 ns units.
const FILETIME_EPOCH_DIFF_100NS: u64 = 11_644_473_600_000_000;

fn filetime_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64
}

fn filetime_to_epoch_ms(ft: FILETIME) -> i64 {
    let t = filetime_to_u64(ft);
    if t <= FILETIME_EPOCH_DIFF_100NS {
        return 0;
    }
    ((t - FILETIME_EPOCH_DIFF_100NS) / 10_000).min(i64::MAX as u64) as i64
}

pub fn probe(deadline: Instant) -> RuntimeSnapshot {
    let mut snap = RuntimeSnapshot::default();

    match probe_processes(deadline) {
        Ok(p) => snap.processes = p,
        Err(e) => snap.process_error = Some(e),
    }
    match probe_ports() {
        Ok(p) => snap.ports = p,
        Err(e) => snap.port_error = Some(e),
    }
    match probe_interfaces(deadline) {
        Ok(i) => snap.interfaces = i,
        Err(e) => snap.net_error = Some(e),
    }
    snap
}

// ------------------------------------------------------------- processes

fn probe_processes(deadline: Instant) -> Result<Vec<ProcessEntry>, String> {
    // SAFETY: no arguments; returns a snapshot handle or INVALID_HANDLE_VALUE.
    let snap: HANDLE = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == INVALID_HANDLE_VALUE || snap.is_null() {
        return Err("CreateToolhelp32Snapshot failed".to_string());
    }
    let mut out = Vec::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: `snap` is a valid snapshot handle; `entry` is correctly sized.
    let mut ok = unsafe { Process32FirstW(snap, &mut entry) };
    while ok != 0 {
        if Instant::now() >= deadline {
            break;
        }
        let pid = entry.th32ProcessID as i64;
        let ppid = (entry.th32ParentProcessID != 0).then_some(entry.th32ParentProcessID as i64);
        let name_len = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        let process_name = if name_len > 0 {
            Some(String::from_utf16_lossy(&entry.szExeFile[..name_len]))
        } else {
            None
        };

        let mut proc = ProcessEntry {
            pid,
            parent_pid: ppid,
            process_name,
            ..Default::default()
        };
        fill_process_details(pid, &mut proc);
        out.push(proc);

        // SAFETY: same handle/entry contract as Process32FirstW.
        ok = unsafe { Process32NextW(snap, &mut entry) };
    }
    // SAFETY: snap is a valid handle.
    unsafe { CloseHandle(snap) };
    Ok(out)
}

/// Best-effort enrichment via OpenProcess. Any failure leaves the
/// corresponding field `None` (REQ-RUN-01).
fn fill_process_details(pid: i64, proc: &mut ProcessEntry) {
    // SAFETY: standard flag combination; pid is a live process id.
    let h = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_QUERY_INFORMATION | PROCESS_VM_READ,
            0,
            pid as u32,
        )
    };
    if h == INVALID_HANDLE_VALUE || h.is_null() {
        return;
    }

    // Creation time -> process_started_at; kernel+user -> cpu_time_ms.
    let mut created = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: all out-params are valid FILETIME pointers.
    if unsafe { GetProcessTimes(h, &mut created, &mut exit, &mut kernel, &mut user) } != 0 {
        proc.process_started_at = Some(filetime_to_epoch_ms(created));
        let cpu_100ns = filetime_to_u64(kernel).saturating_add(filetime_to_u64(user));
        proc.cpu_time_ms = Some((cpu_100ns / 10_000).min(i64::MAX as u64) as i64);
    }

    // Executable path (needs QUERY_LIMITED_INFORMATION; fails for
    // protected/system processes -> stays None).
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: buf is a valid writable buffer of `len` u16s.
    if unsafe { QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) } != 0 {
        proc.executable_path = Some(String::from_utf16_lossy(&buf[..len as usize]));
    }

    // Working set size as memory_bytes (physical RAM footprint).
    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: counters is initialized with correct cb and sized buffer.
    if unsafe {
        GetProcessMemoryInfo(
            h,
            &mut counters,
            std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        )
    } != 0
    {
        proc.memory_bytes = Some(counters.WorkingSetSize.min(i64::MAX as usize) as i64);
    }
    // working_directory: not retrievable without PEB access; stays None.

    // SAFETY: h is a valid process handle.
    unsafe { CloseHandle(h) };
}

// ------------------------------------------------------------------ ports

fn ipv4_from_dw(dw: u32) -> String {
    // dwLocalAddr is stored in network byte order; on little-endian hosts
    // the dotted bytes are the u32's little-endian byte order.
    let b = dw.to_le_bytes();
    format!("{}.{}.{}.{}", b[0], b[1], b[2], b[3])
}

fn ipv6_from_bytes(b: &[u8; 16]) -> String {
    std::net::Ipv6Addr::from(*b).to_string()
}

/// Read an iphlpapi owner-pid table: size query, allocate, fill, parse.
/// Returns the raw buffer; caller interprets rows.
unsafe fn read_table(
    get: unsafe extern "system" fn(*mut core::ffi::c_void, *mut u32, i32, u32, i32, u32) -> u32,
    af: u32,
    table_class: i32,
) -> Result<Vec<u8>, String> {
    let mut size: u32 = 0;
    // SAFETY: size query with null table is the documented two-step
    // pattern; it returns ERROR_INSUFFICIENT_BUFFER (122) on success.
    let _ = unsafe { get(core::ptr::null_mut(), &mut size, 0, af, table_class, 0) };
    if size == 0 {
        return Err("table size query returned no size".to_string());
    }
    let mut buf = vec![0u8; size as usize];
    // SAFETY: buf is `size` bytes; out-param is valid.
    let rc = unsafe {
        get(
            buf.as_mut_ptr().cast::<core::ffi::c_void>(),
            &mut size,
            0,
            af,
            table_class,
            0,
        )
    };
    if rc != 0 {
        return Err(format!("table read failed (rc={rc})"));
    }
    Ok(buf)
}

fn rows_from_buf<T>(buf: &[u8]) -> &[T] {
    if buf.len() < 4 {
        return &[];
    }
    let n = u32::from_ne_bytes(buf[..4].try_into().unwrap()) as usize;
    let avail = buf.len().saturating_sub(4) / std::mem::size_of::<T>();
    let n = n.min(avail);
    // SAFETY: header is 4 bytes; rows are contiguous `T`s within buf.
    unsafe { std::slice::from_raw_parts(buf.as_ptr().add(4).cast::<T>(), n) }
}

const MIB_TCP_STATE_LISTEN: u32 = 2;

fn probe_ports() -> Result<Vec<PortEntry>, String> {
    let mut out = Vec::new();
    let mut errors = Vec::new();

    // TCP/UDP over IPv4 and IPv6.
    for (af, is6) in [(AF_INET as u32, false), (AF_INET6 as u32, true)] {
        match unsafe { read_table(GetExtendedTcpTable, af, TCP_TABLE_OWNER_PID_ALL) } {
            Ok(buf) if !is6 => {
                for r in rows_from_buf::<MIB_TCPROW_OWNER_PID>(&buf) {
                    if r.dwState != MIB_TCP_STATE_LISTEN {
                        continue;
                    }
                    out.push(PortEntry {
                        protocol: "tcp".into(),
                        local_address: ipv4_from_dw(r.dwLocalAddr),
                        local_port: u16::from_be(r.dwLocalPort as u16) as i64,
                        socket_state: "listen".into(),
                        pid: (r.dwOwningPid != 0).then_some(r.dwOwningPid as i64),
                        process_started_at: None,
                    });
                }
            }
            Ok(buf) => {
                for r in rows_from_buf::<MIB_TCP6ROW_OWNER_PID>(&buf) {
                    if r.dwState != MIB_TCP_STATE_LISTEN {
                        continue;
                    }
                    out.push(PortEntry {
                        protocol: "tcp".into(),
                        local_address: ipv6_from_bytes(&r.ucLocalAddr),
                        local_port: u16::from_be(r.dwLocalPort as u16) as i64,
                        socket_state: "listen".into(),
                        pid: (r.dwOwningPid != 0).then_some(r.dwOwningPid as i64),
                        process_started_at: None,
                    });
                }
            }
            Err(e) => errors.push(format!("tcp af={af}: {e}")),
        }
        match unsafe { read_table(GetExtendedUdpTable, af, UDP_TABLE_OWNER_PID) } {
            Ok(buf) if !is6 => {
                for r in rows_from_buf::<MIB_UDPROW_OWNER_PID>(&buf) {
                    out.push(PortEntry {
                        protocol: "udp".into(),
                        local_address: ipv4_from_dw(r.dwLocalAddr),
                        local_port: u16::from_be(r.dwLocalPort as u16) as i64,
                        socket_state: "bound".into(),
                        pid: (r.dwOwningPid != 0).then_some(r.dwOwningPid as i64),
                        process_started_at: None,
                    });
                }
            }
            Ok(buf) => {
                for r in rows_from_buf::<MIB_UDP6ROW_OWNER_PID>(&buf) {
                    out.push(PortEntry {
                        protocol: "udp".into(),
                        local_address: ipv6_from_bytes(&r.ucLocalAddr),
                        local_port: u16::from_be(r.dwLocalPort as u16) as i64,
                        socket_state: "bound".into(),
                        pid: (r.dwOwningPid != 0).then_some(r.dwOwningPid as i64),
                        process_started_at: None,
                    });
                }
            }
            Err(e) => errors.push(format!("udp af={af}: {e}")),
        }
    }

    // Fill process_started_at for PID-reuse disambiguation.
    if !errors.is_empty() && out.is_empty() {
        return Err(errors.join("; "));
    }
    Ok(out)
}

// -------------------------------------------------------------- network

fn link_state_name(status: i32) -> Option<String> {
    // MIB_IF_OPER_STATUS values.
    Some(
        match status {
            0 => "nonoperational",
            1 => "unreachable",
            2 => "disconnected",
            3 => "connecting",
            4 => "connected",
            5 => "up",
            _ => return None,
        }
        .to_string(),
    )
}

fn interface_kind(if_type: u32) -> Option<String> {
    Some(match if_type {
        24 => "loopback".to_string(), // IF_TYPE_SOFTWARE_LOOPBACK
        131 => "tunnel".to_string(),  // IF_TYPE_TUNNEL
        _ => "ethernet".to_string(),
    })
}

fn wide_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn ansi_to_string(buf: &[i8]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end].iter().map(|&c| c as u8).collect::<Vec<u8>>()).into_owned()
}

/// ifIndex -> friendly adapter description via `GetAdaptersInfo`.
/// Best-effort: an empty map just means GUID names are shown.
fn adapter_descriptions() -> std::collections::HashMap<u32, String> {
    let mut map = std::collections::HashMap::new();
    let mut size: u32 = 0;
    // SAFETY: size query; ERROR_INSUFFICIENT_BUFFER is expected.
    let _ = unsafe { GetAdaptersInfo(core::ptr::null_mut(), &mut size) };
    if size == 0 {
        return map;
    }
    let mut buf = vec![0u8; size as usize];
    // SAFETY: buf sized per query.
    if unsafe { GetAdaptersInfo(buf.as_mut_ptr().cast::<IP_ADAPTER_INFO>(), &mut size) } != 0 {
        return map;
    }
    // SAFETY: buffer holds a linked list of IP_ADAPTER_INFO; Next pointers
    // reference nodes inside the same allocation.
    let mut cur = unsafe { buf.as_ptr().cast::<IP_ADAPTER_INFO>().as_ref() };
    while let Some(info) = cur {
        let desc = ansi_to_string(&info.Description);
        if !desc.is_empty() {
            map.insert(info.Index, desc);
        }
        if info.Next.is_null() {
            break;
        }
        cur = unsafe { info.Next.as_ref() };
    }
    map
}

fn probe_interfaces(deadline: Instant) -> Result<Vec<NetInterface>, String> {
    let mut size: u32 = 0;
    // SAFETY: size query with null table; ERROR_INSUFFICIENT_BUFFER is
    // the expected first-call result.
    let _ = unsafe { GetIfTable(core::ptr::null_mut(), &mut size, 0) };
    if size == 0 {
        return Err("GetIfTable size query returned no size".to_string());
    }
    let mut buf = vec![0u8; size as usize];
    // SAFETY: buf sized per query; bOrder=FALSE.
    let rc = unsafe { GetIfTable(buf.as_mut_ptr().cast::<MIB_IFTABLE>(), &mut size, 0) };
    if rc != 0 {
        return Err(format!("GetIfTable failed (rc={rc})"));
    }
    let table = unsafe { &*(buf.as_ptr().cast::<MIB_IFTABLE>()) };
    let n = (table.dwNumEntries as usize).min(
        buf.len().saturating_sub(std::mem::size_of::<u32>()) / std::mem::size_of::<MIB_IFROW>(),
    );
    // SAFETY: rows are contiguous MIB_IFROW within the buffer.
    let rows = unsafe {
        std::slice::from_raw_parts(
            buf.as_ptr()
                .add(std::mem::size_of::<u32>())
                .cast::<MIB_IFROW>(),
            n,
        )
    };

    let descriptions = adapter_descriptions();
    let mut out = Vec::new();
    for row in rows {
        if Instant::now() >= deadline {
            break;
        }
        let guid_name = wide_to_string(&row.wszName);
        if guid_name.is_empty() {
            continue;
        }
        // Prefer the friendly description; fall back to the GUID name.
        let name = descriptions.get(&row.dwIndex).cloned().unwrap_or(guid_name);
        out.push(NetInterface {
            ifname: name,
            link_state: link_state_name(row.dwOperStatus),
            if_kind: interface_kind(row.dwType),
            rx_bytes: Some(row.dwInOctets as u64),
            tx_bytes: Some(row.dwOutOctets as u64),
        });
    }
    if out.is_empty() {
        return Err("no interfaces found".to_string());
    }
    Ok(out)
}
