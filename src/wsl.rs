//! Windows/WSL interop (spec §4.7, REQ-WSL-01..05).
//!
//! Contract: `docs/specs/wsl-interop.md`.
//!
//! - WSL and Windows keep separate SQLite databases by construction
//!   (`paths::resolve_dirs`); this module never opens the other side's
//!   DB and never triggers measurement there (REQ-WSL-01/02/04).
//! - When running under WSL, the *collector* references Windows-side
//!   stored state by invoking the Windows-side `res.exe disk --json`
//!   (a pure read on the Windows side) under its own bounded deadline
//!   and stores the result in the local DB (Issue #102). Read commands
//!   replay the stored snapshot — they never spawn processes or wait on
//!   interop. Missing, timed-out, or failing `res.exe` yields a stored
//!   `HOST_CAPACITY_UNKNOWN` state while local state stays fully usable
//!   (REQ-WSL-02, AT-17).
//! - The WSL virtual disk's physical backing volume is resolved from
//!   the real VHDX location (registry `Lxss\BasePath`), never from a
//!   fixed drive assumption; unresolvable placement is reported
//!   explicitly (REQ-WSL-03).
//! - Nothing here starts a stopped WSL instance from Windows; downtime
//!   is simply an observation gap (REQ-WSL-05).

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Deadline for each Windows-side interop call during collection
/// (Issue #102). Fetching happens on the periodic collector, not the
/// read path, so the budget can cover a cold `res.exe` start; reads
/// never wait on it.
pub const HOST_COLLECT_TIMEOUT: Duration = Duration::from_secs(20);

/// One Windows volume as reported by `res.exe disk --json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WinVolume {
    pub mount_point: String,
    pub fs_type: Option<String>,
    pub total_bytes: Option<i64>,
    pub available_bytes: Option<i64>,
    pub used_bytes: Option<i64>,
    /// Observation time recorded by the Windows side — kept separate
    /// from any WSL-side timestamps (REQ-WSL-04).
    pub observed_at: Option<i64>,
}

/// VHDX backing-volume correlation (REQ-WSL-03).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct VhdxCorrelation {
    /// Registered distro base path containing `ext4.vhdx`, if found.
    pub base_path: Option<String>,
    /// Windows volume mount point backing `base_path` (e.g. `D:\`).
    pub backing_mount_point: Option<String>,
    /// `true` only when base path, drive, and volume all resolved.
    pub correlated: bool,
    /// Why correlation is incomplete, when it is.
    pub reason: Option<String>,
}

/// Result of one host-capacity reference attempt.
#[derive(Clone, Debug)]
pub enum HostCapacity {
    /// Not running under WSL; no host reference applies.
    NotApplicable,
    /// `res.exe` missing, timed out, errored, or returned unusable data.
    Unavailable { reason: String },
    /// Windows volumes retrieved; VHDX correlation may still be partial.
    Volumes {
        volumes: Vec<WinVolume>,
        vhdx: VhdxCorrelation,
    },
}

impl HostCapacity {
    /// Whether physical host capacity for the WSL disk is fully known.
    pub fn fully_known(&self) -> bool {
        matches!(
            self,
            HostCapacity::Volumes { vhdx, .. } if vhdx.correlated
        )
    }

    /// Reason host capacity is not fully known, for diagnostics.
    pub fn unknown_reason(&self) -> Option<String> {
        match self {
            HostCapacity::NotApplicable => None,
            HostCapacity::Unavailable { reason } => Some(reason.clone()),
            HostCapacity::Volumes { vhdx, .. } => {
                if vhdx.correlated {
                    None
                } else {
                    Some(
                        vhdx.reason
                            .clone()
                            .unwrap_or_else(|| "vhdx placement unknown".to_string()),
                    )
                }
            }
        }
    }
}

/// Run `program args...` with stdout/stderr captured and a hard deadline.
/// Returns `(exit_code, stdout, stderr, timed_out)`; `timed_out` means
/// the process was killed at the deadline.
fn run_deadline(
    program: &str,
    args: &[&str],
    timeout: Duration,
) -> io::Result<(Option<i32>, String, String, bool)> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    timed_out = true;
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        }
    }
    let out: Output = child.wait_with_output()?;
    Ok((
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        timed_out,
    ))
}

/// Windows `System32` directories reachable through drvfs, discovered
/// under `/mnt/<drive>` so non-`C:` boot drives are covered (Issue #122).
/// These exist whenever WSL interop is enabled, independent of the PATH
/// snapshot baked into scheduler launchers.
pub(crate) fn system32_dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir("/mnt") {
        for entry in entries.flatten() {
            let p = entry.path().join("Windows").join("System32");
            if p.is_dir() {
                out.push(p);
            }
        }
    }
    out
}

fn system32_candidates(name: &str) -> Vec<String> {
    system32_dirs()
        .iter()
        .map(|d| d.join(name))
        .filter(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
        .collect()
}

/// First `name` found under the given PATH directories.
fn lookup_in_path_dirs(dirs: &[PathBuf], name: &str) -> Option<String> {
    dirs.iter()
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
}

/// Convert a drive-letter Windows path (`D:\dir\tool.exe`) into its
/// drvfs form (`/mnt/d/dir/tool.exe`). Returns `None` for UNC paths or
/// anything not drive-letter rooted.
fn windows_path_to_wsl(path: &str) -> Option<String> {
    let mut chars = path.chars();
    let drive = chars.next()?;
    if !drive.is_ascii_alphabetic() || chars.next()? != ':' {
        return None;
    }
    let rest = chars.as_str().trim_start_matches(['\\', '/']);
    if rest.is_empty() {
        return None;
    }
    Some(format!(
        "/mnt/{}/{}",
        drive.to_ascii_lowercase(),
        rest.replace('\\', "/")
    ))
}

/// Ordered local candidates for a Windows interop tool: explicit env
/// override (`RES_WINDOWS_EXE`, `res.exe` only) -> bare `name` (PATH
/// resolved at exec time) -> PATH directory scan -> well-known
/// System32. `where.exe` on the Windows PATH is tried lazily by
/// `run_windows_tool` only when all of these fail to spawn.
fn interop_candidates(name: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if name == "res.exe"
        && let Ok(v) = std::env::var("RES_WINDOWS_EXE")
        && !v.trim().is_empty()
    {
        out.push(v);
    }
    out.push(name.to_string());
    if let Some(paths) = std::env::var_os("PATH") {
        let dirs: Vec<PathBuf> = std::env::split_paths(&paths).collect();
        if let Some(p) = lookup_in_path_dirs(&dirs, name)
            && !out.contains(&p)
        {
            out.push(p);
        }
    }
    for p in system32_candidates(name) {
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// `where.exe` implicitly searches the process working directory before
/// PATH (Issue #124). WSL interop inherits the WSL cwd as the Windows
/// cwd, so a same-named executable planted in the directory res runs
/// from would be picked up and executed. Candidates inside the working
/// directory are skipped; PATH-resident installs still resolve because
/// `where.exe` only ever searches cwd + PATH.
fn in_working_dir(path: &str, cwd: &Path) -> bool {
    let Some(parent) = Path::new(path).parent() else {
        return false;
    };
    match parent.canonicalize() {
        Ok(p) => p == cwd,
        Err(_) => parent == cwd,
    }
}

/// Run a Windows interop tool with `args` under the collect deadline,
/// trying each resolution candidate until one spawns (Issue #122). A
/// candidate that spawns but fails or times out is authoritative — the
/// remaining candidates are only for spawn-level `ENOENT`-class
/// failures. When local resolution fails entirely, `where.exe` on the
/// Windows PATH is consulted so installs whose directory never reached
/// the WSL PATH snapshot still resolve.
fn run_windows_tool(name: &str, args: &[&str]) -> io::Result<(Option<i32>, String, String, bool)> {
    let mut last_err: Option<io::Error> = None;
    for prog in interop_candidates(name) {
        match run_deadline(&prog, args, HOST_COLLECT_TIMEOUT) {
            Ok(r) => return Ok(r),
            Err(e) => last_err = Some(e),
        }
    }
    let cwd = std::env::current_dir().and_then(|p| p.canonicalize()).ok();
    for where_exe in system32_candidates("where.exe") {
        let found = run_deadline(&where_exe, &[name], HOST_COLLECT_TIMEOUT)
            .ok()
            .filter(|(code, _, _, timed_out)| *code == Some(0) && !*timed_out)
            .map(|(_, stdout, _, _)| stdout);
        let Some(stdout) = found else { continue };
        for line in stdout.lines() {
            let p = line.trim();
            let Some(wsl) = windows_path_to_wsl(p) else {
                continue;
            };
            if !Path::new(&wsl).is_file() {
                continue;
            }
            if let Some(cwd) = &cwd
                && in_working_dir(&wsl, cwd)
            {
                continue;
            }
            match run_deadline(&wsl, args, HOST_COLLECT_TIMEOUT) {
                Ok(r) => return Ok(r),
                Err(e) => last_err = Some(e),
            }
        }
    }
    Err(last_err.unwrap_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("{name} not found via PATH, System32, or where.exe"),
        )
    }))
}

/// Parse `res.exe disk --json` stdout into Windows volumes.
fn parse_disk_json(stdout: &str) -> Option<Vec<WinVolume>> {
    let v: serde_json::Value = serde_json::from_str(stdout).ok()?;
    let arr = v.get("data")?.get("volumes")?.as_array()?;
    let mut out = Vec::new();
    for item in arr {
        let s = |k: &str| item.get(k).and_then(|x| x.as_str()).map(str::to_string);
        let n = |k: &str| item.get(k).and_then(|x| x.as_i64());
        out.push(WinVolume {
            mount_point: s("mount_point")?,
            fs_type: s("fs_type"),
            total_bytes: n("total_bytes"),
            available_bytes: n("available_bytes"),
            used_bytes: n("used_bytes"),
            observed_at: n("observed_at"),
        });
    }
    Some(out)
}

/// One `Lxss\{guid}` registry block relevant to VHDX correlation.
struct LxssDistro {
    name: String,
    base_path: String,
    /// `DefaultUid` REG_DWORD — used to identify our own distro when
    /// `WSL_DISTRO_NAME` is absent (e.g. systemd --user services).
    default_uid: Option<u32>,
}

/// Parse `reg.exe query ... Lxss /s` output into distro entries.
/// Values may contain spaces; `splitn` keeps them intact.
fn parse_lxss_registry(stdout: &str) -> Vec<LxssDistro> {
    let mut out = Vec::new();
    let mut name: Option<String> = None;
    let mut base: Option<String> = None;
    let mut uid: Option<u32> = None;
    let flush = |name: &mut Option<String>,
                 base: &mut Option<String>,
                 uid: &mut Option<u32>,
                 out: &mut Vec<LxssDistro>| {
        if let (Some(n), Some(b)) = (name.take(), base.take()) {
            out.push(LxssDistro {
                name: n,
                base_path: b,
                default_uid: uid.take(),
            });
        } else {
            *name = None;
            *base = None;
            *uid = None;
        }
    };
    for line in stdout.lines() {
        if line.starts_with("HKEY_") {
            flush(&mut name, &mut base, &mut uid, &mut out);
            continue;
        }
        let mut parts = line.split_whitespace();
        let (Some(key), Some(kind)) = (parts.next(), parts.next()) else {
            continue;
        };
        let value = parts.collect::<Vec<_>>().join(" ");
        if key.eq_ignore_ascii_case("DistributionName") && kind == "REG_SZ" {
            name = Some(value);
        } else if key.eq_ignore_ascii_case("BasePath") && kind == "REG_SZ" {
            base = Some(value);
        } else if key.eq_ignore_ascii_case("DefaultUid") && kind == "REG_DWORD" {
            uid = value
                .strip_prefix("0x")
                .or_else(|| value.strip_prefix("0X"))
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| value.parse::<u32>().ok());
        }
    }
    flush(&mut name, &mut base, &mut uid, &mut out);
    out
}

/// Match a Windows base path like `C:\Users\...` to a reported volume.
fn backing_volume<'a>(base_path: &str, volumes: &'a [WinVolume]) -> Option<&'a WinVolume> {
    // Drive-letter prefix only — never assume C: (REQ-WSL-03).
    let drive = base_path.get(..2)?.trim_end_matches(':');
    if drive.len() != 1 || !drive.chars().next()?.is_ascii_alphabetic() {
        return None;
    }
    let want = format!("{drive}:");
    volumes.iter().find(|v| {
        v.mount_point
            .trim_end_matches('\\')
            .eq_ignore_ascii_case(&want)
    })
}

/// Current process uid for Lxss `DefaultUid` matching. `u32::MAX` on
/// non-Unix targets where the fallback can never match.
#[cfg(unix)]
fn own_uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

#[cfg(not(unix))]
fn own_uid() -> u32 {
    u32::MAX
}

/// Resolve the VHDX base path for this WSL distro via `reg.exe`.
fn vhdx_base_path() -> Result<String, String> {
    let distro = std::env::var("WSL_DISTRO_NAME").ok();
    let (code, stdout, stderr, timed_out) = run_windows_tool(
        "reg.exe",
        &[
            "query",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss",
            "/s",
        ],
    )
    .map_err(|e| format!("reg.exe failed: {e}"))?;
    if timed_out {
        return Err("reg.exe timed out".to_string());
    }
    if code != Some(0) {
        return Err(format!(
            "reg.exe exited {:?}: {}",
            code,
            stderr.trim().chars().take(120).collect::<String>()
        ));
    }
    let entries = parse_lxss_registry(&stdout);
    let picked = match &distro {
        Some(name) => entries
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(name))
            .or_else(|| entries.first()),
        None => {
            if entries.len() == 1 {
                entries.first()
            } else {
                // `WSL_DISTRO_NAME` is absent in service contexts
                // (e.g. systemd --user units). Fall back to the
                // registry DefaultUid when it identifies exactly one
                // distro; otherwise stay ambiguous rather than risk
                // correlating the wrong VHDX.
                let uid = own_uid();
                let mut matches = entries.iter().filter(|e| e.default_uid == Some(uid));
                match (matches.next(), matches.next()) {
                    (Some(e), None) => Some(e),
                    _ => None,
                }
            }
        }
    };
    picked
        .map(|e| e.base_path.clone())
        .ok_or_else(|| "no matching Lxss distro registration".to_string())
}

/// Reference the Windows host's stored state from inside WSL.
/// Called only by the collector (Issue #102): read commands replay the
/// stored result instead. Never measures anything on the Windows side
/// (REQ-WSL-02/04).
pub fn query_host_capacity() -> HostCapacity {
    if !crate::paths::is_wsl() {
        return HostCapacity::NotApplicable;
    }
    let (code, stdout, stderr, timed_out) = match run_windows_tool("res.exe", &["disk", "--json"]) {
        Ok(r) => r,
        Err(e) => {
            return HostCapacity::Unavailable {
                reason: format!("res.exe not runnable: {e}"),
            };
        }
    };
    if timed_out {
        return HostCapacity::Unavailable {
            reason: format!(
                "res.exe timed out after {}ms",
                HOST_COLLECT_TIMEOUT.as_millis()
            ),
        };
    }
    if code != Some(0) {
        return HostCapacity::Unavailable {
            reason: format!(
                "res.exe exited {:?}: {}",
                code,
                stderr.trim().chars().take(120).collect::<String>()
            ),
        };
    }
    let Some(volumes) = parse_disk_json(&stdout) else {
        return HostCapacity::Unavailable {
            reason: "res.exe returned unparseable output".to_string(),
        };
    };

    // VHDX placement -> physical backing volume (REQ-WSL-03).
    let mut vhdx = VhdxCorrelation::default();
    match vhdx_base_path() {
        Ok(base) => {
            vhdx.base_path = Some(base.clone());
            match backing_volume(&base, &volumes) {
                Some(v) => {
                    vhdx.backing_mount_point = Some(v.mount_point.clone());
                    vhdx.correlated = true;
                }
                None => {
                    vhdx.reason = Some(format!(
                        "no reported volume backs {}",
                        base.get(..2).unwrap_or("?")
                    ));
                }
            }
        }
        Err(e) => vhdx.reason = Some(e),
    }

    HostCapacity::Volumes { volumes, vhdx }
}

/// Convert a fetch result into the storable batch entry (Issue #102).
/// `None` for `NotApplicable` — non-WSL runs store nothing.
pub fn host_capacity_entry(
    cap: &HostCapacity,
    fetched_at: i64,
) -> Option<crate::storage::WslHostEntry> {
    match cap {
        HostCapacity::NotApplicable => None,
        HostCapacity::Unavailable { reason } => Some(crate::storage::WslHostEntry {
            status: "unavailable".to_string(),
            reason: Some(reason.clone()),
            volumes_json: "[]".to_string(),
            vhdx_json: "{}".to_string(),
            fetched_at,
        }),
        HostCapacity::Volumes { volumes, vhdx } => Some(crate::storage::WslHostEntry {
            status: "ok".to_string(),
            reason: None,
            volumes_json: serde_json::to_string(volumes).unwrap_or_else(|_| "[]".to_string()),
            vhdx_json: serde_json::to_string(vhdx).unwrap_or_else(|_| "{}".to_string()),
            fetched_at,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_disk_json_volumes() {
        let json = r#"{"schema_version":1,"data":{"volumes":[
            {"volume_key":"C:\\","mount_point":"C:\\","fs_type":"NTFS",
             "total_bytes":100,"available_bytes":40,"used_bytes":60,
             "observed_at":123}]}}"#;
        let vols = parse_disk_json(json).unwrap();
        assert_eq!(vols.len(), 1);
        assert_eq!(vols[0].mount_point, "C:\\");
        assert_eq!(vols[0].available_bytes, Some(40));
        assert_eq!(vols[0].observed_at, Some(123));
    }

    #[test]
    fn rejects_non_envelope_json() {
        assert!(parse_disk_json("not json").is_none());
        assert!(parse_disk_json(r#"{"data":{}}"#).is_none());
    }

    #[test]
    fn parses_lxss_registry_blocks() {
        let text = "\
HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Lxss\\{a}
    DistributionName    REG_SZ    Ubuntu
    BasePath    REG_SZ    C:\\Users\\me\\AppData\\Local\\Packages\\X\\LocalState
    DefaultUid    REG_DWORD    0x3e8
    Flags    REG_DWORD    0xf
HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Lxss\\{b}
    DistributionName    REG_SZ    Debian
    BasePath    REG_SZ    D:\\wsl\\debian
    DefaultUid    REG_DWORD    0x0
";
        let entries = parse_lxss_registry(text);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "Ubuntu");
        assert!(entries[0].base_path.contains("LocalState"));
        assert_eq!(entries[0].default_uid, Some(1000));
        assert_eq!(entries[1].base_path, "D:\\wsl\\debian");
        assert_eq!(entries[1].default_uid, Some(0));
    }

    #[test]
    fn backing_volume_uses_actual_drive() {
        let vols = vec![
            WinVolume {
                mount_point: "C:\\".into(),
                fs_type: None,
                total_bytes: None,
                available_bytes: Some(1),
                used_bytes: None,
                observed_at: None,
            },
            WinVolume {
                mount_point: "D:\\".into(),
                fs_type: None,
                total_bytes: None,
                available_bytes: Some(2),
                used_bytes: None,
                observed_at: None,
            },
        ];
        assert_eq!(
            backing_volume("D:\\wsl\\debian", &vols)
                .unwrap()
                .mount_point,
            "D:\\"
        );
        assert!(backing_volume("E:\\nope", &vols).is_none());
        assert!(backing_volume("relative/path", &vols).is_none());
    }

    #[test]
    fn host_capacity_entry_maps_variants() {
        // Non-WSL stores nothing.
        assert!(host_capacity_entry(&HostCapacity::NotApplicable, 1).is_none());

        let e = host_capacity_entry(
            &HostCapacity::Unavailable {
                reason: "res.exe timed out".into(),
            },
            42,
        )
        .unwrap();
        assert_eq!(e.status, "unavailable");
        assert_eq!(e.reason.as_deref(), Some("res.exe timed out"));
        assert_eq!(e.fetched_at, 42);

        let vols = vec![WinVolume {
            mount_point: "C:\\".into(),
            fs_type: Some("NTFS".into()),
            total_bytes: Some(100),
            available_bytes: Some(40),
            used_bytes: Some(60),
            observed_at: Some(7),
        }];
        let vhdx = VhdxCorrelation {
            correlated: true,
            backing_mount_point: Some("C:\\".into()),
            ..Default::default()
        };
        let e = host_capacity_entry(
            &HostCapacity::Volumes {
                volumes: vols,
                vhdx,
            },
            43,
        )
        .unwrap();
        assert_eq!(e.status, "ok");
        // Round-trips through the stored JSON shapes.
        let back: Vec<WinVolume> = serde_json::from_str(&e.volumes_json).unwrap();
        assert_eq!(back[0].mount_point, "C:\\");
        assert_eq!(back[0].observed_at, Some(7));
        let v: VhdxCorrelation = serde_json::from_str(&e.vhdx_json).unwrap();
        assert!(v.correlated);
        assert_eq!(v.backing_mount_point.as_deref(), Some("C:\\"));
    }

    #[test]
    fn windows_path_to_wsl_converts_drive_paths() {
        assert_eq!(
            windows_path_to_wsl(r"C:\Users\me\.cargo\bin\res.exe"),
            Some("/mnt/c/Users/me/.cargo/bin/res.exe".to_string())
        );
        assert_eq!(
            windows_path_to_wsl("D:/tools/res.exe"),
            Some("/mnt/d/tools/res.exe".to_string())
        );
        assert_eq!(windows_path_to_wsl(r"\\wsl$\Ubuntu\x"), None);
        assert_eq!(windows_path_to_wsl("relative\\path.exe"), None);
        assert_eq!(windows_path_to_wsl("C:"), None);
    }

    #[test]
    fn lookup_in_path_dirs_finds_executable_file() {
        let dir = std::env::temp_dir().join(format!("res-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("fake-tool.exe");
        std::fs::write(&exe, b"x").unwrap();
        let dirs = vec![dir.clone(), PathBuf::from("/nonexistent-res-dir")];
        assert_eq!(
            lookup_in_path_dirs(&dirs, "fake-tool.exe").as_deref(),
            Some(exe.to_string_lossy().as_ref())
        );
        assert!(lookup_in_path_dirs(&dirs, "missing.exe").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn in_working_dir_matches_only_direct_children() {
        let dir = std::env::temp_dir().join(format!("res-test-cwd-{}", std::process::id()));
        let sub = dir.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let cwd = dir.canonicalize().unwrap();
        let exe = dir.join("res.exe");
        std::fs::write(&exe, b"x").unwrap();
        assert!(in_working_dir(exe.to_str().unwrap(), &cwd));
        let nested = sub.join("res.exe");
        std::fs::write(&nested, b"x").unwrap();
        assert!(!in_working_dir(nested.to_str().unwrap(), &cwd));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_reason_covers_all_unavailable_cases() {
        assert_eq!(
            HostCapacity::Unavailable { reason: "x".into() }
                .unknown_reason()
                .as_deref(),
            Some("x")
        );
        assert!(!HostCapacity::NotApplicable.fully_known());
        assert!(HostCapacity::NotApplicable.unknown_reason().is_none());
    }
}
