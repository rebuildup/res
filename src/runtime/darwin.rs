//! macOS runtime probe via libproc (`proc_*`) + `lsof`/`netstat`.
//!
//! Contract: `docs/specs/runtime-collector.md`. Processes come from
//! `proc_listallpids` + `proc_pidinfo`/`proc_pid_rusage`/`proc_pidpath`
//! (no admin rights; fields the kernel denies stay `None` —
//! REQ-RUN-01, REQ-DATA-13). Ports come from `lsof` (the only user-space
//! source that maps sockets to owner PIDs without private APIs).
//! Interfaces come from `getifaddrs` (names/flags) + `netstat -ibn`
//! (byte counters). Command lines and environment are never read
//! (REQ-SEC-02).

use std::collections::HashMap;
use std::ffi::CStr;
use std::os::raw::{c_char, c_int, c_void};
use std::process::Command;
use std::time::Instant;

use super::{NetInterface, RuntimeSnapshot};
use crate::storage::{PortEntry, ProcessEntry};

// ------------------------------------------------------------- libproc

unsafe extern "C" {
    fn proc_listallpids(buffer: *mut c_int, buffersize: c_int) -> c_int;
    fn proc_pidinfo(
        pid: c_int,
        flavor: c_int,
        arg: u64,
        buffer: *mut c_void,
        buffersize: c_int,
    ) -> c_int;
    fn proc_pid_rusage(pid: c_int, flavor: c_int, buffer: *mut c_void) -> c_int;
    fn proc_pidpath(pid: c_int, buffer: *mut c_char, buffersize: u32) -> c_int;
}

const PROC_PIDTBSDINFO: c_int = 3;
const PROC_PIDTASKINFO: c_int = 4;
const RUSAGE_INFO_V4: c_int = 4;
const MAXPATHLEN: usize = 1024;

/// `struct proc_bsdinfo` (XNU `bsd/sys/proc_info.h`). Field order and
/// widths mirror the kernel struct exactly.
#[repr(C)]
#[derive(Default)]
struct ProcBsdInfo {
    pbi_flags: u32,
    pbi_status: u32,
    pbi_xstatus: u32,
    pbi_pid: u32,
    pbi_ppid: u32,
    pbi_uid: u32,
    pbi_gid: u32,
    pbi_ruid: u32,
    pbi_rgid: u32,
    pbi_svuid: u32,
    pbi_svgid: u32,
    rfu_1: u32,
    pbi_comm: [u8; 16],
    pbi_name: [u8; 32],
    pbi_nfiles: u32,
    pbi_pgid: u32,
    pbi_pjobc: u32,
    e_tdev: u32,
    e_tpgid: u32,
    pbi_nice: i32,
    pbi_start_tvsec: u64,
    pbi_start_tvusec: u64,
}

/// `struct proc_taskinfo` (only `pti_resident_size` is used; the full
/// layout is kept so the kernel copyout size matches).
#[repr(C)]
#[derive(Default)]
struct ProcTaskInfo {
    pti_virtual_size: u64,
    pti_resident_size: u64,
    pti_total_user: u64,
    pti_total_system: u64,
    pti_threads_user: u64,
    pti_threads_system: u64,
    pti_policy: i32,
    pti_faults: i32,
    pti_pageins: i32,
    pti_cow_faults: i32,
    pti_messages_sent: i32,
    pti_messages_received: i32,
    pti_syscalls_mach: i32,
    pti_syscalls_unix: i32,
    pti_csw: i32,
    pti_threadnum: i32,
    pti_numrunning: i32,
    pti_priority: i32,
}

/// Prefix of `struct rusage_info_v4` (`bsd/sys/resource.h`): uuid then
/// `ri_user_time`/`ri_system_time`/`ri_resident_size` as u64. The full
/// struct is larger; a generously sized zeroed buffer is passed and
/// only the fixed prefix offsets are read.
const RUSAGE_BUF_U64: usize = 64; // 512 bytes >= sizeof(rusage_info_v4)
const RI_USER_TIME: usize = 2; // byte offset 16 / 8
const RI_SYSTEM_TIME: usize = 3; // byte offset 24 / 8
const RI_RESIDENT_SIZE: usize = 8; // byte offset 64 / 8

fn cstr_lossy(bytes: &[u8]) -> Option<String> {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    if end == 0 {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes[..end]).into_owned())
}

pub fn probe(deadline: Instant) -> RuntimeSnapshot {
    let mut snap = RuntimeSnapshot::default();

    match probe_processes(deadline) {
        Ok(p) => snap.processes = p,
        Err(e) => snap.process_error = Some(e),
    }
    match probe_ports(deadline, &snap.processes) {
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

fn all_pids() -> Result<Vec<i32>, String> {
    // 8192 pids is far above any realistic macOS process count.
    let mut buf = vec![0i32; 8192];
    // SAFETY: buf is writable for `buffersize` bytes.
    let n = unsafe { proc_listallpids(buf.as_mut_ptr(), (buf.len() * 4) as c_int) };
    if n <= 0 {
        return Err(format!("proc_listallpids failed (rc={n})"));
    }
    let count = (n as usize) / 4;
    buf.truncate(count);
    Ok(buf)
}

fn pid_bsdinfo(pid: i32) -> Option<ProcBsdInfo> {
    let mut info: ProcBsdInfo = unsafe { std::mem::zeroed() };
    // SAFETY: info is a valid out-struct of PROC_PIDTBSDINFO_SIZE.
    let n = unsafe {
        proc_pidinfo(
            pid,
            PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut ProcBsdInfo).cast::<c_void>(),
            std::mem::size_of::<ProcBsdInfo>() as c_int,
        )
    };
    (n > 0).then_some(info)
}

fn pid_rusage(pid: i32) -> Option<[u64; RUSAGE_BUF_U64]> {
    let mut buf = [0u64; RUSAGE_BUF_U64];
    // SAFETY: buf is a writable out-buffer larger than rusage_info_v4.
    let n = unsafe { proc_pid_rusage(pid, RUSAGE_INFO_V4, buf.as_mut_ptr().cast::<c_void>()) };
    // rusage reports 0 on success; negative on error.
    (n >= 0).then_some(buf)
}

fn pid_exe_path(pid: i32) -> Option<String> {
    let mut buf = vec![0u8; MAXPATHLEN];
    // SAFETY: buf is writable for `buffersize` bytes.
    let n = unsafe { proc_pidpath(pid, buf.as_mut_ptr().cast::<c_char>(), buf.len() as u32) };
    if n <= 0 {
        return None;
    }
    buf.truncate(n as usize);
    String::from_utf8(buf).ok().filter(|s| !s.is_empty())
}

fn probe_processes(deadline: Instant) -> Result<Vec<ProcessEntry>, String> {
    let pids = all_pids()?;
    let mut out = Vec::with_capacity(pids.len());
    for (i, &pid) in pids.iter().enumerate() {
        if i.is_multiple_of(32) && Instant::now() >= deadline {
            break;
        }
        let Some(bsd) = pid_bsdinfo(pid) else {
            continue; // exited mid-scan or not visible
        };
        let rusage = pid_rusage(pid);
        let exe = pid_exe_path(pid);

        let memory_bytes = rusage.map(|b| b[RI_RESIDENT_SIZE] as i64);
        // rusage times are nanoseconds (ri_user_time/ri_system_time).
        let cpu_time_ms = rusage.map(|b| {
            let ns = b[RI_USER_TIME].saturating_add(b[RI_SYSTEM_TIME]);
            (ns / 1_000_000).min(i64::MAX as u64) as i64
        });
        let process_started_at = if bsd.pbi_start_tvsec > 0 {
            Some(bsd.pbi_start_tvsec as i64 * 1000 + (bsd.pbi_start_tvusec / 1000) as i64)
        } else {
            None
        };

        out.push(ProcessEntry {
            pid: bsd.pbi_pid as i64,
            process_started_at,
            parent_pid: Some(bsd.pbi_ppid as i64),
            process_name: cstr_lossy(&bsd.pbi_comm),
            executable_path: exe,
            // cwd is not exposed without private APIs; NULL like Windows.
            working_directory: None,
            cpu_usage: None, // interval % derived by the collector
            memory_bytes,
            cpu_time_ms,
        });
    }
    Ok(out)
}

// ------------------------------------------------------------------ ports

/// `lsof -F pcn` field stream: `p`=pid, `n`=socket name.
fn lsof_ip(args: &[&str]) -> Result<String, String> {
    let out = Command::new("lsof")
        .args(args)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("lsof: {e}"))?;
    if !out.status.success() {
        // lsof exits 1 when nothing matches — an empty result, not an
        // error worth failing the section over.
        if out.stdout.is_empty() {
            return Ok(String::new());
        }
        return Err(format!("lsof exited with {}", out.status));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Parse one lsof endpoint name into (local_address, local_port).
/// Forms: `*:8080`, `127.0.0.1:80`, `[::1]:443`, `[fe80::1%en0]:22`.
fn parse_lsof_endpoint(name: &str) -> Option<(String, u16)> {
    if let Some(rest) = name.strip_prefix('[') {
        let (addr, tail) = rest.split_once("]:")?;
        let port: u16 = tail.parse().ok()?;
        return Some((addr.to_string(), port));
    }
    let (addr, port) = name.rsplit_once(':')?;
    if addr.is_empty() {
        return None;
    }
    Some((addr.to_string(), port.parse().ok()?))
}

fn parse_lsof_ports(text: &str) -> Vec<(i64, String, u16)> {
    let mut out = Vec::new();
    let mut pid: Option<i64> = None;
    for line in text.lines() {
        // Field tag is a single ASCII byte; byte index 1 is always a
        // char boundary.
        let Some((&tag, val)) = line.as_bytes().split_first() else {
            continue;
        };
        let val = &line[1..];
        match tag {
            b'p' => pid = val.trim().parse::<i64>().ok(),
            b'n' => {
                let Some(p) = pid else { continue };
                if let Some((addr, port)) = parse_lsof_endpoint(val.trim()) {
                    out.push((p, addr, port));
                }
            }
            _ => {}
        }
    }
    out
}

fn probe_ports(deadline: Instant, processes: &[ProcessEntry]) -> Result<Vec<PortEntry>, String> {
    if Instant::now() >= deadline {
        return Err("deadline before port scan".to_string());
    }
    let tcp = lsof_ip(&["-nP", "-iTCP", "-sTCP:LISTEN", "-F", "pcn"])?;
    let udp = lsof_ip(&["-nP", "-iUDP", "-F", "pcn"])?;

    let started: HashMap<i64, Option<i64>> = processes
        .iter()
        .map(|p| (p.pid, p.process_started_at))
        .collect();

    let mut rows = Vec::new();
    for (p, addr, port) in parse_lsof_ports(&tcp) {
        rows.push(PortEntry {
            protocol: "tcp".to_string(),
            local_address: addr,
            local_port: port as i64,
            socket_state: "listen".to_string(),
            pid: Some(p),
            process_started_at: started.get(&p).copied().flatten(),
        });
    }
    for (p, addr, port) in parse_lsof_ports(&udp) {
        rows.push(PortEntry {
            protocol: "udp".to_string(),
            local_address: addr,
            local_port: port as i64,
            socket_state: "bound".to_string(),
            pid: Some(p),
            process_started_at: started.get(&p).copied().flatten(),
        });
    }
    Ok(rows)
}

// -------------------------------------------------------------- network

// getifaddrs/freeifaddrs come from libc (unix::bsd).

fn interface_kind(ifname: &str) -> Option<String> {
    if ifname == "lo" || ifname == "lo0" {
        return Some("loopback".to_string());
    }
    for prefix in ["utun", "ipsec", "gif", "stf"] {
        if ifname.starts_with(prefix) {
            return Some("tunnel".to_string());
        }
    }
    if ifname.starts_with("en") {
        return Some("physical".to_string());
    }
    Some("virtual".to_string())
}

/// `getifaddrs` pass: names + IFF_UP link state. Byte counters come
/// from `netstat -ibn` (parsed separately) because `struct if_data`
/// layout is not stable across macOS releases.
fn interface_names() -> Result<Vec<(String, bool)>, String> {
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: head is a valid out-pointer.
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        return Err("getifaddrs failed".to_string());
    }
    let mut seen: HashMap<String, bool> = HashMap::new();
    let mut cur = head;
    while !cur.is_null() {
        // SAFETY: cur walks the getifaddrs list; freed by freeifaddrs.
        let ifa = unsafe { &*cur };
        if let Ok(name) = unsafe { CStr::from_ptr(ifa.ifa_name) }.to_str() {
            let up = ifa.ifa_flags & (libc::IFF_UP as u32) != 0;
            seen.entry(name.to_string()).or_insert(up);
        }
        cur = unsafe { (*cur).ifa_next };
    }
    // SAFETY: head came from getifaddrs.
    unsafe { libc::freeifaddrs(head) };
    if seen.is_empty() {
        return Err("no interfaces found".to_string());
    }
    Ok(seen.into_iter().collect())
}

/// Parse `netstat -ibn` rows into ifname -> (rx_bytes, tx_bytes).
/// The last 8 columns are always the fixed counter block
/// (Ipkts Ierrs Idrop Ibytes Opkts Oerrs Obytes Coll); the Address
/// column may be empty so positions are counted from the end.
fn parse_netstat_ibn(text: &str) -> HashMap<String, (u64, u64)> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() < 8 || tokens[0] == "Name" {
            continue;
        }
        let counters = &tokens[tokens.len() - 8..];
        let nums: Option<Vec<u64>> = counters.iter().map(|t| t.parse().ok()).collect();
        let Some(nums) = nums else { continue };
        // Ibytes = index 3, Obytes = index 6 of the counter block.
        out.insert(tokens[0].to_string(), (nums[3], nums[6]));
    }
    out
}

fn netstat_ibn() -> Result<HashMap<String, (u64, u64)>, String> {
    let out = Command::new("netstat")
        .args(["-ibn"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("netstat: {e}"))?;
    if !out.status.success() {
        return Err(format!("netstat exited with {}", out.status));
    }
    Ok(parse_netstat_ibn(&String::from_utf8_lossy(&out.stdout)))
}

fn probe_interfaces(deadline: Instant) -> Result<Vec<NetInterface>, String> {
    let names = interface_names()?;
    let counters = netstat_ibn().unwrap_or_default();
    let mut out = Vec::with_capacity(names.len());
    for (ifname, up) in names {
        if Instant::now() >= deadline {
            break;
        }
        let (rx, tx) = counters
            .get(&ifname)
            .copied()
            .map(|(r, t)| (Some(r), Some(t)))
            .unwrap_or((None, None));
        out.push(NetInterface {
            ifname: ifname.clone(),
            link_state: Some(if up {
                "up".to_string()
            } else {
                "down".to_string()
            }),
            if_kind: interface_kind(&ifname),
            rx_bytes: rx,
            tx_bytes: tx,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lsof_endpoint_parses() {
        assert_eq!(parse_lsof_endpoint("*:8080"), Some(("*".to_string(), 8080)));
        assert_eq!(
            parse_lsof_endpoint("127.0.0.1:53"),
            Some(("127.0.0.1".to_string(), 53))
        );
        assert_eq!(
            parse_lsof_endpoint("[::1]:443"),
            Some(("::1".to_string(), 443))
        );
        assert_eq!(
            parse_lsof_endpoint("[fe80::1%en0]:22"),
            Some(("fe80::1%en0".to_string(), 22))
        );
        assert_eq!(parse_lsof_endpoint("not-an-endpoint"), None);
    }

    #[test]
    fn lsof_field_stream_parses() {
        let text = "p123\nf3\nnhost:8080\nf4\nn*:53\np456\nn127.0.0.1:80\n";
        let rows = parse_lsof_ports(text);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0], (123, "host".to_string(), 8080));
        assert_eq!(rows[1], (123, "*".to_string(), 53));
        assert_eq!(rows[2], (456, "127.0.0.1".to_string(), 80));
    }

    #[test]
    fn netstat_ibn_parses_counters() {
        let text = "Name       Mtu   Network       Address            Ipkts Ierrs     Idrop     Ibytes    Opkts Oerrs     Obytes  Coll\n\
                    lo0        16384 <Link#1>                          1     0     0          1        1     0          1     0\n\
                    en0        1500  ether 00:11:22:33:44:55      100     0     0      50000      200     0      80000     0\n";
        let m = parse_netstat_ibn(text);
        assert_eq!(m.get("lo0"), Some(&(1, 1)));
        assert_eq!(m.get("en0"), Some(&(50000, 80000)));
    }

    #[test]
    fn interface_kind_classifies() {
        assert_eq!(interface_kind("lo0").as_deref(), Some("loopback"));
        assert_eq!(interface_kind("en0").as_deref(), Some("physical"));
        assert_eq!(interface_kind("utun4").as_deref(), Some("tunnel"));
        assert_eq!(interface_kind("awdl0").as_deref(), Some("virtual"));
        assert_eq!(interface_kind("bridge0").as_deref(), Some("virtual"));
    }
}
