//! Linux/WSL2 runtime probe via procfs + sysfs.
//!
//! Contract: `docs/specs/runtime-collector.md`. WSL2 observes the guest
//! only; Windows-side processes are the Windows collector's scope
//! (Issue #14). Fields that need privileges the user lacks (other
//! users' exe/cwd links) come back `None` — never fabricated
//! (REQ-RUN-01, REQ-DATA-13).

use std::collections::HashMap;
use std::fs;
use std::time::Instant;

use super::{NetInterface, RuntimeSnapshot};
use crate::storage::{PortEntry, ProcessEntry};

/// Linux reports CPU time in scheduler ticks; USER_HZ is 100 on all
/// supported architectures but read it properly anyway.
fn clock_ticks() -> u64 {
    // SAFETY: sysconf has no preconditions.
    let v = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    if v > 0 { v as u64 } else { 100 }
}

/// System boot time in UTC epoch milliseconds (`btime` in /proc/stat).
fn boot_time_ms() -> Option<i64> {
    let stat = fs::read_to_string("/proc/stat").ok()?;
    for line in stat.lines() {
        if let Some(rest) = line.strip_prefix("btime ") {
            return rest.trim().parse::<i64>().ok().map(|s| s * 1000);
        }
    }
    None
}

pub fn probe(deadline: Instant) -> RuntimeSnapshot {
    let mut snap = RuntimeSnapshot::default();

    match probe_processes(deadline) {
        Ok(p) => snap.processes = p,
        Err(e) => snap.process_error = Some(e),
    }
    // Port owner resolution reuses the process table for started_at.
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

struct ProcStat {
    ppid: Option<i64>,
    starttime_ticks: u64,
    cpu_ticks: u64,
    /// comm may contain spaces/parens; kept raw (truncated to 15 chars
    /// by the kernel, matching `ps` behavior).
    name: Option<String>,
}

/// Parse `/proc/<pid>/stat`. The comm field is parenthesized and may
/// itself contain ')' so split at the LAST ')'.
fn parse_proc_stat(text: &str) -> Option<ProcStat> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    if close <= open {
        return None;
    }
    let name = Some(text[open + 1..close].to_string());
    let rest = text[close + 1..].split_whitespace();
    // rest[0] = state (field 3); indices below are 0-based into rest.
    let fields: Vec<&str> = rest.collect();
    if fields.len() < 20 {
        return None;
    }
    let ppid = fields[1].parse().ok(); // field 4
    let utime: u64 = fields[11].parse().ok()?; // field 14
    let stime: u64 = fields[12].parse().ok()?; // field 15
    let starttime: u64 = fields[19].parse().ok()?; // field 22
    Some(ProcStat {
        ppid,
        starttime_ticks: starttime,
        cpu_ticks: utime.saturating_add(stime),
        name,
    })
}

fn proc_status_kb(text: &str, key: &str) -> Option<i64> {
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix(key) {
            let kb: i64 = rest.split_whitespace().next()?.parse().ok()?;
            return Some(kb * 1024);
        }
    }
    None
}

fn probe_processes(deadline: Instant) -> Result<Vec<ProcessEntry>, String> {
    let ticks = clock_ticks();
    let boot_ms = boot_time_ms();
    let mut out = Vec::new();
    for (scanned, entry) in fs::read_dir("/proc")
        .map_err(|e| format!("/proc: {e}"))?
        .enumerate()
    {
        if scanned.is_multiple_of(64) && Instant::now() >= deadline {
            // Deadline: keep the partial process list rather than
            // discarding it; the next run completes the picture.
            break;
        }
        let entry = entry.map_err(|e| format!("/proc entry: {e}"))?;
        let name_os = entry.file_name();
        let Some(name) = name_os.to_str() else {
            continue;
        };
        if !name.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(pid) = name.parse::<i64>() else {
            continue;
        };
        let dir = entry.path();

        let stat_text = match fs::read_to_string(dir.join("stat")) {
            Ok(t) => t,
            Err(_) => continue, // exited mid-scan
        };
        let Some(st) = parse_proc_stat(&stat_text) else {
            continue;
        };

        // Fields that need privileges degrade to None (REQ-RUN-01).
        let status = fs::read_to_string(dir.join("status")).unwrap_or_default();
        let memory_bytes = proc_status_kb(&status, "VmRSS:");
        let exe = fs::read_link(dir.join("exe"))
            .ok()
            .map(|p| p.to_string_lossy().into_owned());
        let cwd = fs::read_link(dir.join("cwd"))
            .ok()
            .map(|p| p.to_string_lossy().into_owned());
        let process_started_at =
            boot_ms.map(|b| b + (st.starttime_ticks as i64) * 1000 / ticks.max(1) as i64);
        let cpu_time_ms = Some(st.cpu_ticks as i64 * 1000 / ticks.max(1) as i64);

        out.push(ProcessEntry {
            pid,
            process_started_at,
            parent_pid: st.ppid,
            process_name: st.name,
            executable_path: exe,
            working_directory: cwd,
            cpu_usage: None, // interval % derived by the collector
            memory_bytes,
            cpu_time_ms,
        });
    }
    Ok(out)
}

// ------------------------------------------------------------------ ports

/// One parsed socket row before owner resolution.
struct SockRow {
    protocol: &'static str,
    local_address: String,
    local_port: u16,
    socket_state: String,
    inode: u64,
}

/// Parse one `/proc/net/{tcp,tcp6,udp,udp6}` file.
fn parse_proc_net_tcp_udp(
    text: &str,
    protocol: &'static str,
    tcp_listen_only: bool,
) -> Vec<SockRow> {
    let mut out = Vec::new();
    for line in text.lines().skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 10 {
            continue;
        }
        let Some((addr, port)) = f[1].split_once(':') else {
            continue;
        };
        let Ok(port) = u16::from_str_radix(port, 16) else {
            continue;
        };
        let st_hex = f[3];
        let inode: u64 = f[9].parse().unwrap_or(0);
        let socket_state = match st_hex {
            "0A" => "listen".to_string(),
            "07" if !tcp_listen_only => "bound".to_string(),
            _ => continue,
        };
        if tcp_listen_only && socket_state != "listen" {
            continue;
        }
        let Some(local_address) = format_proc_addr(addr) else {
            continue;
        };
        out.push(SockRow {
            protocol,
            local_address,
            local_port: port,
            socket_state,
            inode,
        });
    }
    out
}

/// Decode a `/proc/net/*` hex address. IPv4 is a little-endian u32;
/// IPv6 is four little-endian u32 words.
fn format_proc_addr(hex: &str) -> Option<String> {
    match hex.len() {
        8 => {
            let v = u32::from_str_radix(hex, 16).ok()?;
            let b = v.to_le_bytes();
            Some(format!("{}.{}.{}.{}", b[0], b[1], b[2], b[3]))
        }
        32 => {
            let mut bytes = [0u8; 16];
            for w in 0..4 {
                let word = u32::from_str_radix(&hex[w * 8..w * 8 + 8], 16).ok()?;
                bytes[w * 4..w * 4 + 4].copy_from_slice(&word.to_le_bytes());
            }
            let addr = std::net::Ipv6Addr::from(bytes);
            Some(addr.to_string())
        }
        _ => None,
    }
}

/// inode -> pid map by walking `/proc/<pid>/fd` socket links.
fn socket_inode_map(deadline: Instant) -> HashMap<u64, i64> {
    let mut map = HashMap::new();
    let Ok(procs) = fs::read_dir("/proc") else {
        return map;
    };
    for entry in procs.flatten() {
        if Instant::now() >= deadline {
            break;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(pid) = name.parse::<i64>() else {
            continue;
        };
        let Ok(fds) = fs::read_dir(entry.path().join("fd")) else {
            continue; // EPERM on other users' processes
        };
        for fd in fds.flatten() {
            let Ok(target) = fs::read_link(fd.path()) else {
                continue;
            };
            let t = target.to_string_lossy();
            if let Some(inner) = t.strip_prefix("socket:[").and_then(|s| s.strip_suffix(']'))
                && let Ok(ino) = inner.parse::<u64>()
            {
                map.insert(ino, pid);
            }
        }
    }
    map
}

fn probe_ports(deadline: Instant, processes: &[ProcessEntry]) -> Result<Vec<PortEntry>, String> {
    let mut rows = Vec::new();
    for (file, proto, is_tcp) in [
        ("/proc/net/tcp", "tcp", true),
        ("/proc/net/tcp6", "tcp", true),
        ("/proc/net/udp", "udp", false),
        ("/proc/net/udp6", "udp", false),
    ] {
        if Instant::now() >= deadline {
            break;
        }
        let text = fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
        rows.extend(parse_proc_net_tcp_udp(&text, proto, is_tcp));
    }
    let inode_map = socket_inode_map(deadline);
    // pid -> process_started_at for owner disambiguation (PID reuse).
    let started: HashMap<i64, Option<i64>> = processes
        .iter()
        .map(|p| (p.pid, p.process_started_at))
        .collect();
    Ok(rows
        .into_iter()
        .map(|r| {
            let pid = inode_map.get(&r.inode).copied();
            PortEntry {
                protocol: r.protocol.to_string(),
                local_address: r.local_address,
                local_port: r.local_port as i64,
                socket_state: r.socket_state,
                pid,
                process_started_at: pid.and_then(|p| started.get(&p).copied().flatten()),
            }
        })
        .collect())
}

// -------------------------------------------------------------- network

fn probe_interfaces(deadline: Instant) -> Result<Vec<NetInterface>, String> {
    let dev = fs::read_to_string("/proc/net/dev").map_err(|e| format!("/proc/net/dev: {e}"))?;
    let mut out = Vec::new();
    for line in dev.lines().skip(2) {
        if Instant::now() >= deadline {
            break;
        }
        let Some((ifname, rest)) = line.split_once(':') else {
            continue;
        };
        let ifname = ifname.trim();
        if ifname.is_empty() {
            continue;
        }
        let nums: Vec<u64> = rest
            .split_whitespace()
            .filter_map(|f| f.parse().ok())
            .collect();
        // rx block: bytes packets errs drop fifo frame compressed multicast
        // tx block follows after 8 more fields.
        let (rx, tx) = if nums.len() >= 16 {
            (Some(nums[0]), Some(nums[8]))
        } else {
            (None, None)
        };
        let oper = fs::read_to_string(format!("/sys/class/net/{ifname}/operstate"))
            .ok()
            .map(|s| s.trim().to_string());
        let kind = interface_kind(ifname);
        out.push(NetInterface {
            ifname: ifname.to_string(),
            link_state: oper,
            if_kind: kind,
            rx_bytes: rx,
            tx_bytes: tx,
        });
    }
    if out.is_empty() {
        return Err("no interfaces found".to_string());
    }
    Ok(out)
}

/// Coarse interface classification. `lo` is loopback; interfaces without
/// a `/sys/class/net/<if>/device` symlink are virtual (WSL veth, docker,
/// vpn tunnels...). Physical detection is best-effort — the contract
/// forbids summing across interfaces anyway.
fn interface_kind(ifname: &str) -> Option<String> {
    if ifname == "lo" {
        return Some("loopback".to_string());
    }
    let has_device = std::path::Path::new(&format!("/sys/class/net/{ifname}/device")).exists();
    Some(if has_device {
        "physical".to_string()
    } else {
        "virtual".to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proc_stat_parses_fields() {
        let text = "123 (my proc) S 1 123 123 0 -1 4194304 100 0 0 0 50 30 0 0 20 0 1 0 987654 1000 100 18446744073709551615 ...";
        // Build a realistic line: fields after comm = state ppid ...
        let line = format!(
            "123 (weird) name) S 1 2 3 4 5 6 7 8 9 10 11 12 13 {} 15 16 17 18 19 20 21 22 23 24 25 26",
            "14"
        );
        let _ = text;
        let st = parse_proc_stat(&line).unwrap();
        assert_eq!(st.ppid, Some(1));
        assert_eq!(st.cpu_ticks, 11 + 12);
        assert_eq!(st.starttime_ticks, 19);
        assert_eq!(st.name.as_deref(), Some("weird) name"));
    }

    #[test]
    fn proc_net_parses_listen_and_udp() {
        let tcp = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 12345 1 0000000000000000 100 0 0 10 0\n   1: 0100007F:3050 00000000:0000 01 00000000:00000000 00:00000000 00000000  1000        0 999 1 0 0 0\n";
        let rows = parse_proc_net_tcp_udp(tcp, "tcp", true);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].local_port, 8080);
        assert_eq!(rows[0].local_address, "127.0.0.1");
        assert_eq!(rows[0].socket_state, "listen");
        assert_eq!(rows[0].inode, 12345);

        let udp = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode ref pointer drops\n   0: 00000000:14E9 00000000:0000 07 00000000:00000000 00:00000000 00000000  1000        0 777 2 0000000000000000 0\n";
        let rows = parse_proc_net_tcp_udp(udp, "udp", false);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].local_port, 5353);
        assert_eq!(rows[0].socket_state, "bound");
        assert_eq!(rows[0].local_address, "0.0.0.0");
    }

    #[test]
    fn ipv6_addr_decodes_loopback() {
        // ::1 in /proc/net/tcp6 form: four little-endian u32 words.
        let addr = format_proc_addr("00000000000000000000000001000000").unwrap();
        assert_eq!(addr, "::1");
    }

    #[test]
    fn proc_net_dev_fields() {
        let dev = "Inter-|   Receive                                                |  Transmit\n face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed\n    lo: 100 2 0 0 0 0 0 0 200 3 0 0 0 0 0 0\n  eth0: 1000 10 0 0 0 0 0 0 2000 20 0 0 0 0 0 0\n";
        for line in dev.lines().skip(2) {
            let (name, rest) = line.split_once(':').unwrap();
            let nums: Vec<u64> = rest
                .split_whitespace()
                .filter_map(|f| f.parse().ok())
                .collect();
            assert_eq!(nums[0], if name.trim() == "lo" { 100 } else { 1000 });
            assert_eq!(nums[8], if name.trim() == "lo" { 200 } else { 2000 });
        }
    }
}
