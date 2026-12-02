//! OS-standard scheduler integration (REQ-OPS-01/03, REQ-COL-01/07).
//!
//! Contract: `docs/specs/scheduler.md`. One registration per user asks the
//! OS scheduler to run `res collect` periodically; categories self-throttle
//! via `next_due_at`, so a single frequent tick is correct (REQ-COL-07).
//!
//! - Windows: Task Scheduler (`schtasks`) running a generated `wscript`
//!   wrapper so no console window is allocated (P0-08 R8: an interactive
//!   task gives a console-subsystem exe a console; S4U needs elevation,
//!   so the windowless host approach is used instead).
//! - Linux/WSL: `systemd --user` timer + oneshot service. WSL without an
//!   active systemd user session reports unsupported rather than faking
//!   support (spec §29).
//! - macOS: launchd user agent (`~/Library/LaunchAgents`).
//!
//! Registrations never embed a versioned executable path as the primary
//! command (Issue #71): the Windows wrapper and the unix launcher script
//! resolve `res` via PATH at run time and fall back to the exe captured
//! at setup, so `mise upgrade` / `cargo install` updates / old-version
//! directory removal keep autonomous observation working.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::paths::ResDirs;

/// Scheduler-facing registration name (task name / systemd unit stem).
pub const REGISTRATION_NAME: &str = "res-collect";

/// Scheduler tick period. Categories self-throttle via `next_due_at`
/// (REQ-COL-07), so the tick only bounds how late a due category can
/// start. The binding constraint is freshness: the shortest category
/// interval is 300s and data goes stale at 2x interval (600s), so the
/// worst-case observation gap `interval + tick + run` must stay well
/// under 600s. 240s gives ~59s of margin (Issue #39 cumulative cost:
/// 360 spawns/day instead of 1440).
pub const TICK_SECONDS: u64 = 240;

/// Which OS scheduler mechanism `res` uses on this platform.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scheduler {
    /// Windows Task Scheduler, per-user, no elevation.
    WindowsTask,
    /// `systemd --user` timer (Linux and WSL with systemd).
    SystemdUserTimer,
    /// macOS launchd user agent (`~/Library/LaunchAgents`).
    Launchd,
    /// Platform recognized but integration not implemented.
    Unsupported(&'static str),
}

/// Detect the scheduler for the current platform.
pub fn detect() -> Scheduler {
    #[cfg(target_os = "windows")]
    {
        Scheduler::WindowsTask
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Scheduler::SystemdUserTimer
    }
    #[cfg(target_os = "macos")]
    {
        Scheduler::Launchd
    }
}

impl Scheduler {
    /// Short identifier for reports and JSON output.
    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::WindowsTask => "windows-task-scheduler",
            Self::SystemdUserTimer => "systemd-user-timer",
            Self::Launchd => "launchd-user-agent",
            Self::Unsupported(_) => "unsupported",
        }
    }

    /// Whether our registration currently exists.
    /// `Err` means the check itself failed (e.g. systemctl unavailable).
    pub fn is_registered(&self, dirs: &ResDirs) -> Result<bool, String> {
        match self {
            Self::WindowsTask => windows::is_registered(),
            Self::SystemdUserTimer => systemd::is_registered(dirs),
            Self::Launchd => launchd::is_registered(dirs),
            Self::Unsupported(reason) => Err((*reason).to_string()),
        }
    }

    /// (Re-)create the registration. Idempotent: running twice leaves a
    /// single registration (REQ-OPS-01, AT-27). Returns a human-readable
    /// description of what was registered.
    pub fn register(&self, dirs: &ResDirs) -> Result<String, String> {
        match self {
            Self::WindowsTask => windows::register(dirs),
            Self::SystemdUserTimer => systemd::register(dirs),
            Self::Launchd => launchd::register(dirs),
            Self::Unsupported(reason) => Err((*reason).to_string()),
        }
    }

    /// Remove only the registration this tool created (REQ-OPS-03).
    /// User data (DB, config) is handled by the caller.
    pub fn unregister(&self, dirs: &ResDirs) -> Result<String, String> {
        match self {
            Self::WindowsTask => windows::unregister(dirs),
            Self::SystemdUserTimer => systemd::unregister(dirs),
            Self::Launchd => launchd::unregister(dirs),
            Self::Unsupported(reason) => Err((*reason).to_string()),
        }
    }

    /// Verify that the live registration still references resources under
    /// the current canonical directories (Issue #128).
    ///
    /// `Ok(None)` means verified consistent, nothing registered, or the
    /// mechanism cannot drift this way (systemd discovers units by
    /// directory, it does not store the registering path). `Ok(Some)` is
    /// a human-readable description of the drift; `Err` means the check
    /// itself failed.
    pub fn registration_drift(&self, dirs: &ResDirs) -> Result<Option<String>, String> {
        match self {
            Self::WindowsTask => windows::registration_drift(dirs),
            Self::SystemdUserTimer | Self::Unsupported(_) => Ok(None),
            Self::Launchd => launchd::registration_drift(dirs),
        }
    }
}

fn current_exe() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|e| format!("cannot resolve own executable path: {e}"))
}

/// POSIX single-quote escaping for embedding arbitrary strings in `sh`.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Stable per-user launcher script inside the data dir. Scheduled jobs
/// point at this fixed path instead of the versioned executable, so
/// registrations survive install-method and version changes (mise
/// upgrade, `cargo install` updates, old-version directory removal).
/// At run time the script prefers `res` resolved via the PATH captured
/// at setup and falls back to the executable seen by `res setup`.
fn launcher_path(dirs: &ResDirs) -> PathBuf {
    dirs.data_dir.join("res-collect.sh")
}

/// PATH entries that act as version-manager shim directories (mise,
/// asdf, …). A snapshot PATH can place a *versioned* install dir ahead
/// of these (mise's hook-env expands `installs/<tool>/<version>`),
/// which would pin scheduled collection to the version active at setup
/// time even after `mise upgrade` (Issue #135). Probing shim dirs for
/// `res` first keeps the launcher on the runtime-resolved version.
fn shim_dirs(path_env: &str) -> Vec<String> {
    path_env
        .split(':')
        .filter(|d| {
            !d.is_empty()
                && std::path::Path::new(d)
                    .file_name()
                    .is_some_and(|n| n == "shims")
        })
        .map(str::to_string)
        .collect()
}

fn launcher_script(path_env: &str, exe: &Path, shims: &[String]) -> String {
    let mut script = format!(
        "#!/bin/sh\n\
         # Generated by `res setup`; do not edit.\n\
         # Prefer `res` resolved via PATH so versioned install paths\n\
         # (e.g. mise) stay valid across upgrades; fall back to the\n\
         # executable captured at setup time.\n\
         export PATH={}\n",
        sh_quote(path_env),
    );
    if !shims.is_empty() {
        script.push_str(
            "# Shim dirs first: the snapshot PATH may pin a versioned\n\
             # install dir ahead of them (Issue #135).\n\
             _res=''\n\
             for _d in",
        );
        for d in shims {
            script.push(' ');
            script.push_str(&sh_quote(d));
        }
        script.push_str(
            "; do\n\
             \x20   if [ -x \"$_d/res\" ]; then _res=\"$_d/res\"; break; fi\n\
             done\n\
             if [ -z \"$_res\" ] && command -v res >/dev/null 2>&1; then _res=res; fi\n\
             if [ -n \"$_res\" ] && \"$_res\" --version >/dev/null 2>&1; then\n\
             \x20   exec \"$_res\" collect\n\
             fi\n",
        );
    } else {
        script.push_str("if res --version >/dev/null 2>&1; then\n\x20   exec res collect\nfi\n");
    }
    // Version-manager installs keep `latest`/`global` symlinks next to the
    // versioned directory; probing them keeps the fallback alive after
    // `mise prune`/upgrade removes the captured version (Issue #144).
    for cand in stable_fallbacks(exe) {
        script.push_str(&format!(
            "if [ -x {} ] && {} --version >/dev/null 2>&1; then\n\x20   exec {} collect\nfi\n",
            sh_quote(&cand.to_string_lossy()),
            sh_quote(&cand.to_string_lossy()),
            sh_quote(&cand.to_string_lossy()),
        ));
    }
    script.push_str(&format!(
        "exec {} collect\n",
        sh_quote(&exe.to_string_lossy())
    ));
    script
}

/// Version-agnostic sibling executables of a version-manager install:
/// `<tool>/latest/<rel>` and `<tool>/global/<rel>` derived from a captured
/// `<tool>/<version>/<rel>` path, where `<rel>` preserves any intermediate
/// directories (`res` or `bin/res` for cargo-backend installs). The version
/// directory is the nearest ancestor whose name starts with a digit
/// (`0.1.9`, `3000.15.14~…`), so plain install roots like `~/.cargo/bin`
/// or `/usr/bin` yield no candidates.
fn stable_fallbacks(exe: &Path) -> Vec<PathBuf> {
    let mut dir = exe.parent();
    let mut hops = 0;
    let version_dir = loop {
        let Some(d) = dir else { return Vec::new() };
        if hops > 3 {
            return Vec::new();
        }
        if d.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()))
        {
            break d;
        }
        dir = d.parent();
        hops += 1;
    };
    let Ok(rel) = exe.strip_prefix(version_dir) else {
        return Vec::new();
    };
    let Some(tool_root) = version_dir.parent() else {
        return Vec::new();
    };
    ["latest", "global"]
        .iter()
        .map(|v| tool_root.join(v).join(rel))
        .filter(|p| p.as_path() != exe)
        .collect()
}

fn write_launcher(dirs: &ResDirs) -> Result<PathBuf, String> {
    let exe = current_exe()?;
    std::fs::create_dir_all(&dirs.data_dir).map_err(|e| format!("create data dir: {e}"))?;
    let path = launcher_path(dirs);
    // Snapshot the interactive PATH: service managers (systemd/launchd)
    // hand processes a minimal PATH that lacks shim directories.
    let mut path_env = std::env::var("PATH").unwrap_or_default();
    if crate::paths::is_wsl() {
        // WSL interop tools (`res.exe`, `reg.exe`) resolve through PATH
        // during collection; when `appendWindowsPath` is disabled or
        // setup ran with a minimal PATH, the snapshot lacks the Windows
        // directories and host-capacity correlation silently degrades
        // (Issue #122). Append the well-known System32 dir(s) so the
        // service context can always reach them.
        let have: Vec<String> = path_env.split(':').map(str::to_string).collect();
        for dir in crate::wsl::system32_dirs() {
            let s = dir.to_string_lossy().into_owned();
            if !have.contains(&s) {
                if !path_env.is_empty() {
                    path_env.push(':');
                }
                path_env.push_str(&s);
            }
        }
    }
    let script = launcher_script(&path_env, &exe, &shim_dirs(&path_env));
    std::fs::write(&path, script).map_err(|e| format!("write {}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("chmod {}: {e}", path.display()))?;
    }
    Ok(path)
}

fn remove_launcher(dirs: &ResDirs) {
    let path = launcher_path(dirs);
    if path.exists() {
        let _ = std::fs::remove_file(&path);
    }
}

/// Normalize a path for drift comparison. `canonicalize` resolves
/// symlinks (`/var` -> `/private/var` on macOS) but fails for paths that
/// no longer exist — precisely the drift case — so fall back to
/// canonicalizing the deepest existing ancestor and re-appending the
/// missing components.
fn normalize_path(path: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon;
    }
    let mut missing: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = path.to_path_buf();
    while let Some(name) = cur.file_name() {
        missing.push(name.to_os_string());
        if !cur.pop() {
            break;
        }
        if cur.exists()
            && let Ok(canon) = std::fs::canonicalize(&cur)
        {
            let mut out = canon;
            for comp in missing.iter().rev() {
                out.push(comp);
            }
            return out;
        }
    }
    path.to_path_buf()
}

fn run_ok(program: &str, args: &[String]) -> Result<(), String> {
    let status = Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .status()
        .map_err(|e| format!("{program}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{program} exited with {status}"))
    }
}

// ------------------------------------------------------------- Windows

// Both platform modules compile everywhere (std only); `detect()` selects
// the one that can actually run on this OS.
mod windows {
    use std::path::Path;

    use super::*;

    /// Wrapper script invoked by Task Scheduler; runs `res collect` with
    /// window style 0 so no console window appears (P0-08 R8).
    fn wrapper_path(dirs: &ResDirs) -> PathBuf {
        dirs.data_dir.join("run-hidden.vbs")
    }

    /// VBS invoked by Task Scheduler; resolves `res` via PATH at run
    /// time so versioned install paths (e.g. mise) survive upgrades,
    /// falling back to the exe captured at setup. The `res --version`
    /// probe covers both "not on PATH" and "shim present but its
    /// versioned target is gone", so the fallback only fires when PATH
    /// resolution cannot produce a runnable `res`.
    pub(super) fn vbs_script(exe: &Path) -> String {
        // VBS string literal: double quotes are escaped by doubling.
        let exe_vbs = exe.to_string_lossy().replace('"', "\"\"");
        let fallbacks = stable_fallbacks(exe);
        // Each successful probe ends the script via WScript.Quit so at most
        // one `collect` runs; FileExists guards WshShell.Run against
        // "file not found" runtime errors on absent candidates.
        let mut script = String::from(
            "Set sh = CreateObject(\"Wscript.Shell\")\r\n\
             Set fso = CreateObject(\"Scripting.FileSystemObject\")\r\n\
             If sh.Run(\"cmd /c res --version >nul 2>&1\", 0, True) = 0 Then\r\n\
             \x20   sh.Run \"cmd /c res collect\", 0, True\r\n\
             \x20   WScript.Quit\r\n\
             End If\r\n",
        );
        // Version-manager installs keep `latest`/`global` links next to the
        // versioned directory; probe them so the fallback survives
        // `mise prune`/upgrade removing the captured version (Issue #144).
        for cand in &fallbacks {
            let cand_vbs = cand.to_string_lossy().replace('"', "\"\"");
            script.push_str(&format!(
                "If fso.FileExists(\"{cand_vbs}\") Then\r\n\
                 \x20   If sh.Run(\"\"\"{cand_vbs}\"\" --version\", 0, True) = 0 Then\r\n\
                 \x20       sh.Run \"\"\"{cand_vbs}\"\" collect\", 0, True\r\n\
                 \x20       WScript.Quit\r\n\
                 \x20   End If\r\n\
                 End If\r\n"
            ));
        }
        script.push_str(&format!(
            "sh.Run \"\"\"{exe_vbs}\"\" collect\", 0, True\r\n"
        ));
        script
    }

    fn write_wrapper(dirs: &ResDirs) -> Result<PathBuf, String> {
        let exe = current_exe()?;
        std::fs::create_dir_all(&dirs.data_dir).map_err(|e| format!("create data dir: {e}"))?;
        let path = wrapper_path(dirs);
        let script = vbs_script(&exe);
        std::fs::write(&path, script).map_err(|e| format!("write {}: {e}", path.display()))?;
        Ok(path)
    }

    pub fn is_registered() -> Result<bool, String> {
        let status = Command::new("schtasks")
            .args(["/query", "/tn", REGISTRATION_NAME])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map_err(|e| format!("schtasks not available: {e}"))?;
        Ok(status.success())
    }

    pub fn register(dirs: &ResDirs) -> Result<String, String> {
        let vbs = write_wrapper(dirs)?;
        // /sc minute /mo N: tick every N minutes; categories
        // self-throttle. N derives from TICK_SECONDS.
        // /f: overwrite an existing registration -> idempotent (AT-27).
        let action = format!("wscript.exe //nologo //B \"{}\"", vbs.display());
        let mo = (TICK_SECONDS / 60).max(1).to_string();
        let status = Command::new("schtasks")
            .args([
                "/create",
                "/tn",
                REGISTRATION_NAME,
                "/tr",
                &action,
                "/sc",
                "minute",
                "/mo",
                &mo,
                "/f",
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .status()
            .map_err(|e| format!("schtasks /create: {e}"))?;
        if !status.success() {
            return Err(format!("schtasks /create exited with {status}"));
        }
        Ok(format!(
            "task '{REGISTRATION_NAME}' -> wscript {} (every {}s, hidden)",
            vbs.display(),
            TICK_SECONDS
        ))
    }

    pub fn unregister(dirs: &ResDirs) -> Result<String, String> {
        let was = is_registered()?;
        if was {
            run_ok(
                "schtasks",
                &[
                    "/delete".to_string(),
                    "/tn".to_string(),
                    REGISTRATION_NAME.to_string(),
                    "/f".to_string(),
                ],
            )?;
        }
        // Remove only our generated wrapper; never touch other tasks.
        let vbs = wrapper_path(dirs);
        if vbs.exists() {
            let _ = std::fs::remove_file(&vbs);
        }
        Ok(if was {
            format!("task '{REGISTRATION_NAME}' deleted")
        } else {
            "no res task registered".to_string()
        })
    }

    /// Extract the wrapper path embedded in the task action's
    /// `//B "<path>"` argument from `schtasks /query /xml` output.
    /// XML character entities in the path (`&amp;`, `&quot;`, …) are
    /// decoded so the result compares equal to the real directory name.
    pub(super) fn wrapper_path_from_xml(xml: &str) -> Option<PathBuf> {
        let marker = "//B \"";
        let start = xml.find(marker)? + marker.len();
        let end = xml[start..].find('"')? + start;
        Some(PathBuf::from(xml_unescape(&xml[start..end])))
    }

    /// Minimal XML entity decode for the five predefined entities;
    /// `schtasks /xml` escapes paths with these.
    fn xml_unescape(s: &str) -> String {
        s.replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&")
    }

    /// Drift check (Issue #128): the task action stores an absolute
    /// wrapper path captured at setup; if setup ran under a temporary
    /// profile the wrapper can vanish while the task stays registered.
    pub fn registration_drift(dirs: &ResDirs) -> Result<Option<String>, String> {
        let output = Command::new("schtasks")
            .args(["/query", "/tn", REGISTRATION_NAME, "/xml"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .map_err(|e| format!("schtasks /query: {e}"))?;
        if !output.status.success() {
            // The caller verified registration first; a failed re-query
            // (e.g. the task vanished mid-check) is an inspection
            // failure, not proof of no drift.
            return Err(format!("schtasks /query exited with {}", output.status));
        }
        let xml = String::from_utf8_lossy(&output.stdout);
        let Some(registered) = wrapper_path_from_xml(&xml) else {
            return Ok(Some(format!(
                "task '{REGISTRATION_NAME}' is registered but its wrapper path could not be determined"
            )));
        };
        let expected = wrapper_path(dirs);
        if normalize_path(&registered) == normalize_path(&expected) {
            Ok(None)
        } else {
            Ok(Some(format!(
                "task '{REGISTRATION_NAME}' runs {} but the current wrapper path is {} — re-run `res setup`",
                registered.display(),
                expected.display()
            )))
        }
    }
}

// ------------------------------------------------------------ systemd

mod systemd {
    use super::*;

    fn unit_dir() -> Result<PathBuf, String> {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            return Ok(PathBuf::from(xdg).join("systemd").join("user"));
        }
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| "HOME is not set".to_string())?;
        Ok(home.join(".config").join("systemd").join("user"))
    }

    fn service_path() -> Result<PathBuf, String> {
        Ok(unit_dir()?.join(format!("{REGISTRATION_NAME}.service")))
    }

    fn timer_path() -> Result<PathBuf, String> {
        Ok(unit_dir()?.join(format!("{REGISTRATION_NAME}.timer")))
    }

    /// Probe whether `systemctl --user` is usable (D-Bus session + user
    /// manager). WSL without systemd or without an active user session
    /// fails here and is reported as unsupported — never assumed (spec §29).
    fn user_manager_available() -> Result<(), String> {
        let output = Command::new("systemctl")
            .args(["--user", "show-environment"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .output()
            .map_err(|e| format!("systemctl not available: {e}"))?;
        if output.status.success() {
            Ok(())
        } else {
            let err = String::from_utf8_lossy(&output.stderr);
            Err(format!(
                "systemd user session unavailable ({}): {}",
                output.status,
                err.trim()
            ))
        }
    }

    pub fn is_registered(_dirs: &ResDirs) -> Result<bool, String> {
        user_manager_available()?;
        let status = Command::new("systemctl")
            .args([
                "--user",
                "is-enabled",
                &format!("{REGISTRATION_NAME}.timer"),
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map_err(|e| format!("systemctl: {e}"))?;
        Ok(status.success())
    }

    pub fn register(dirs: &ResDirs) -> Result<String, String> {
        user_manager_available()?;
        let launcher = write_launcher(dirs)?;
        // ExecStart resolves `res` via PATH at run time (stable across
        // versioned installs); see write_launcher.
        let exe_arg = format!("\"{}\"", launcher.display());
        let service = format!(
            "[Unit]\nDescription=res device resource collection\n\n\
             [Service]\nType=oneshot\nExecStart={exe_arg}\n"
        );
        // OnCalendar minute-step derived from TICK_SECONDS (240s -> */4).
        let step = (TICK_SECONDS / 60).max(1);
        let timer = format!(
            "[Unit]\nDescription=res device resource collection timer\n\n\
             [Timer]\nOnCalendar=*:0/{step}\nPersistent=true\nUnit=res-collect.service\n\n\
             [Install]\nWantedBy=timers.target\n"
        );
        let dir = unit_dir()?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
        std::fs::write(service_path()?, service).map_err(|e| format!("write service unit: {e}"))?;
        std::fs::write(timer_path()?, timer).map_err(|e| format!("write timer unit: {e}"))?;
        run_ok("systemctl", &["--user".into(), "daemon-reload".into()])?;
        run_ok(
            "systemctl",
            &[
                "--user".into(),
                "enable".into(),
                "--now".into(),
                format!("{REGISTRATION_NAME}.timer"),
            ],
        )?;
        Ok(format!(
            "systemd user timer '{REGISTRATION_NAME}.timer' enabled (every {}s)",
            TICK_SECONDS
        ))
    }

    pub fn unregister(_dirs: &ResDirs) -> Result<String, String> {
        let was = is_registered(_dirs).unwrap_or(false);
        if was {
            // Best-effort stop/disable; unit files are removed below either way.
            let _ = run_ok(
                "systemctl",
                &[
                    "--user".into(),
                    "disable".into(),
                    "--now".into(),
                    format!("{REGISTRATION_NAME}.timer"),
                ],
            );
        }
        for p in [service_path(), timer_path()].into_iter().flatten() {
            if p.exists() {
                let _ = std::fs::remove_file(&p);
            }
        }
        remove_launcher(_dirs);
        let _ = run_ok("systemctl", &["--user".into(), "daemon-reload".into()]);
        Ok(if was {
            format!("systemd timer '{REGISTRATION_NAME}.timer' disabled and removed")
        } else {
            "no res timer registered".to_string()
        })
    }
}

// ------------------------------------------------------------- launchd

mod launchd {
    use std::path::Path;

    use super::*;

    /// launchd label / plist name. Kept identical to the other
    /// schedulers' `res-collect` registration name (scheduler.md).
    const LABEL: &str = "res-collect";

    fn home_dir() -> Result<PathBuf, String> {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| "HOME is not set".to_string())
    }

    fn plist_path() -> Result<PathBuf, String> {
        Ok(home_dir()?
            .join("Library")
            .join("LaunchAgents")
            .join(format!("{LABEL}.plist")))
    }

    /// `gui/<uid>` domain for the logged-in user session.
    fn domain() -> Result<String, String> {
        let out = Command::new("id")
            .arg("-u")
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .map_err(|e| format!("id: {e}"))?;
        if !out.status.success() {
            return Err(format!("id -u exited with {}", out.status));
        }
        let uid = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if uid.is_empty() {
            return Err("id -u returned empty".to_string());
        }
        Ok(format!("gui/{uid}"))
    }

    fn launchctl(args: &[String]) -> Result<(), String> {
        run_ok("launchctl", args)
    }

    /// Minimal XML escaping for paths embedded in the plist.
    fn xml_escape(s: &str) -> String {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    }

    fn plist_xml(launcher: &Path, log: &Path) -> String {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <plist version=\"1.0\">\n<dict>\n\
             \x20 <key>Label</key><string>{LABEL}</string>\n\
             \x20 <key>ProgramArguments</key>\n\
             \x20 <array>\n\
             \x20  <string>{launcher}</string>\n\
             \x20 </array>\n\
             \x20 <key>StartInterval</key><integer>{tick}</integer>\n\
             \x20 <key>RunAtLoad</key><false/>\n\
             \x20 <key>StandardOutPath</key><string>{log}</string>\n\
             \x20 <key>StandardErrorPath</key><string>{log}</string>\n\
             \x20 <key>EnvironmentVariables</key>\n\
             \x20 <dict>\n\
             \x20  <key>PATH</key><string>/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin</string>\n\
             \x20 </dict>\n\
             </dict>\n</plist>\n",
            launcher = xml_escape(&launcher.to_string_lossy()),
            log = xml_escape(&log.to_string_lossy()),
            tick = TICK_SECONDS,
        )
    }

    pub fn is_registered(_dirs: &ResDirs) -> Result<bool, String> {
        let domain = domain()?;
        let status = Command::new("launchctl")
            .args(["print", &format!("{domain}/{LABEL}")])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map_err(|e| format!("launchctl not available: {e}"))?;
        Ok(status.success())
    }

    pub fn register(dirs: &ResDirs) -> Result<String, String> {
        let domain = domain()?;
        let plist = plist_path()?;
        if let Some(parent) = plist.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create {}: {e}", parent.display()))?;
        }
        std::fs::create_dir_all(&dirs.data_dir).map_err(|e| format!("create data dir: {e}"))?;
        let log = dirs.data_dir.join("scheduler.log");
        let launcher = write_launcher(dirs)?;
        std::fs::write(&plist, plist_xml(&launcher, &log))
            .map_err(|e| format!("write {}: {e}", plist.display()))?;

        // Idempotent: drop any prior registration before bootstrapping.
        let _ = launchctl(&["bootout".into(), format!("{domain}/{LABEL}")]);
        let boot = launchctl(&[
            "bootstrap".into(),
            domain.clone(),
            plist.to_string_lossy().into_owned(),
        ]);
        if boot.is_err() {
            // Older macOS without `bootstrap`: legacy load -w path.
            launchctl(&[
                "load".into(),
                "-w".into(),
                plist.to_string_lossy().into_owned(),
            ])?;
        }
        Ok(format!(
            "launchd agent '{LABEL}' registered in {domain} (every {}s)",
            TICK_SECONDS
        ))
    }

    pub fn unregister(dirs: &ResDirs) -> Result<String, String> {
        let was = is_registered(dirs).unwrap_or(false);
        if was {
            let domain = domain()?;
            let _ = launchctl(&["bootout".into(), format!("{domain}/{LABEL}")]);
        }
        if let Ok(p) = plist_path()
            && p.exists()
        {
            let _ = std::fs::remove_file(&p);
        }
        remove_launcher(dirs);
        Ok(if was {
            format!("launchd agent '{LABEL}' removed")
        } else {
            "no res launchd agent registered".to_string()
        })
    }

    /// Extract the plist path launchd recorded for the job from
    /// `launchctl print` output (`path = <plist>`).
    pub(super) fn plist_path_from_print(output: &str) -> Option<PathBuf> {
        output.lines().find_map(|line| {
            line.trim()
                .strip_prefix("path = ")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        })
    }

    /// Drift check (Issue #128): `launchctl bootstrap` records the plist
    /// path it was given, so a setup run under a temporary HOME leaves a
    /// registration pointing into deleted scratch space while
    /// `is_registered` still reports success.
    pub fn registration_drift(_dirs: &ResDirs) -> Result<Option<String>, String> {
        let domain = domain()?;
        let output = Command::new("launchctl")
            .args(["print", &format!("{domain}/{LABEL}")])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .map_err(|e| format!("launchctl print: {e}"))?;
        if !output.status.success() {
            // Same contract as the Windows backend: a failed re-query
            // after a positive registration check is an inspection
            // failure, not proof of no drift.
            return Err(format!("launchctl print exited with {}", output.status));
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let Some(registered) = plist_path_from_print(&text) else {
            return Ok(Some(format!(
                "launchd agent '{LABEL}' is registered but its plist path could not be determined"
            )));
        };
        let expected = plist_path()?;
        if normalize_path(&registered) == normalize_path(&expected) {
            Ok(None)
        } else {
            Ok(Some(format!(
                "launchd agent '{LABEL}' is registered from {} but the current plist path is {} — re-run `res setup`",
                registered.display(),
                expected.display()
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn registration_name_is_stable() {
        assert_eq!(REGISTRATION_NAME, "res-collect");
    }

    #[test]
    fn vbs_wrapper_quotes_exe_path() {
        // The generated VBS must embed the fallback exe path as a
        // doubled-quote literal so paths with spaces still parse, and
        // must prefer `res` resolved via PATH at run time.
        let script = windows::vbs_script(Path::new("C:\\Program Files\\res\\res.exe"));
        assert!(script.contains("cmd /c res collect"));
        assert!(script.contains("\"\"\"C:\\Program Files\\res\\res.exe\"\" collect\""));
    }

    #[test]
    fn vbs_wrapper_probes_stable_fallbacks() {
        // Versioned mise install: the VBS must probe `latest`/`global`
        // siblings before the captured versioned exe (Issue #144), and
        // every opened If must be closed.
        let exe = Path::new("C:\\Users\\u\\AppData\\Local\\mise\\installs\\res\\0.1.9\\res.exe");
        let script = windows::vbs_script(exe);
        assert!(script.contains("res collect"));
        // Backslash separators only parse on Windows; the fallback probes
        // exist only there.
        #[cfg(windows)]
        {
            assert!(script.contains("installs\\res\\latest\\res.exe"));
            assert!(script.contains("installs\\res\\global\\res.exe"));
            assert_eq!(
                script.matches("If ").count(),
                script.matches("End If").count()
            );
        }
    }

    #[test]
    fn launchd_print_extracts_plist_path() {
        let out = "gui/501/res-collect = {\n\tpath = /tmp/scratch/home/Library/LaunchAgents/res-collect.plist\n\tprogram = /bin/sh\n}";
        assert_eq!(
            launchd::plist_path_from_print(out),
            Some(PathBuf::from(
                "/tmp/scratch/home/Library/LaunchAgents/res-collect.plist"
            ))
        );
        // `stdout path =` style lines must not be mistaken for the plist.
        let out2 = "\tstdout path = /tmp/x.log\n\tpath = /real/plist\n";
        assert_eq!(
            launchd::plist_path_from_print(out2),
            Some(PathBuf::from("/real/plist"))
        );
        assert_eq!(launchd::plist_path_from_print("no paths here"), None);
    }

    #[test]
    fn schtasks_xml_extracts_wrapper_path() {
        let xml = r#"<Task><Actions><Exec><Command>wscript.exe</Command><Arguments>//nologo //B "C:\Users\x\AppData\Local\res\run-hidden.vbs"</Arguments></Exec></Actions></Task>"#;
        assert_eq!(
            windows::wrapper_path_from_xml(xml),
            Some(PathBuf::from(
                "C:\\Users\\x\\AppData\\Local\\res\\run-hidden.vbs"
            ))
        );
        assert_eq!(windows::wrapper_path_from_xml("<Task/>"), None);
    }

    #[test]
    fn schtasks_xml_decodes_entities_in_wrapper_path() {
        // `schtasks /xml` escapes `&`, `<`, `>`, quotes in paths; the
        // extracted path must decode back to the real directory name or
        // drift comparison false-positives.
        let xml =
            r#"<Task><Arguments>//nologo //B "C:\R&amp;D\res\run-hidden.vbs"</Arguments></Task>"#;
        assert_eq!(
            windows::wrapper_path_from_xml(xml),
            Some(PathBuf::from("C:\\R&D\\res\\run-hidden.vbs"))
        );
    }

    #[test]
    fn shim_dirs_finds_shim_entries_only() {
        let path = "/a/b:/home/u/.local/share/mise/installs/x/1.0:\
                    /home/u/.local/share/mise/shims:/usr/bin:/home/u/.asdf/shims";
        assert_eq!(
            shim_dirs(path),
            vec![
                "/home/u/.local/share/mise/shims".to_string(),
                "/home/u/.asdf/shims".to_string()
            ]
        );
        assert!(shim_dirs("/usr/bin:/bin").is_empty());
    }

    #[test]
    fn launcher_script_probes_shims_before_path() {
        let exe = Path::new("/opt/res/res");
        let shims = vec!["/home/u/.local/share/mise/shims".to_string()];
        let script = launcher_script(
            "/ver/dir:/home/u/.local/share/mise/shims:/usr/bin",
            exe,
            &shims,
        );
        assert!(script.contains("for _d in '/home/u/.local/share/mise/shims'; do"));
        assert!(script.contains("[ -x \"$_d/res\" ]"));
        assert!(script.contains("exec \"$_res\" collect"));
        assert!(script.ends_with("exec '/opt/res/res' collect\n"));
    }

    #[test]
    fn launcher_script_without_shims_keeps_path_probe() {
        let script = launcher_script("/usr/bin:/bin", Path::new("/opt/res/res"), &[]);
        assert!(script.contains("if res --version >/dev/null 2>&1; then"));
        assert!(script.contains("exec res collect"));
        assert!(!script.contains("for _d in"));
    }

    #[test]
    fn stable_fallbacks_probe_latest_and_global() {
        // mise-style install: <tool>/<version>/<bin> -> <tool>/{latest,global}/<bin>
        let tool = Path::new("/home/u/.local/share/mise/installs/res");
        let exe = tool.join("0.1.9").join("res");
        let fbs = stable_fallbacks(&exe);
        assert_eq!(
            fbs,
            vec![
                tool.join("latest").join("res"),
                tool.join("global").join("res"),
            ]
        );
        // cargo-backend layout keeps the binary under <version>/bin.
        let cargo_tool = Path::new("/home/u/.local/share/mise/installs/res");
        let cargo_exe = cargo_tool.join("0.1.9").join("bin").join("res");
        assert_eq!(
            stable_fallbacks(&cargo_exe),
            vec![
                cargo_tool.join("latest").join("bin").join("res"),
                cargo_tool.join("global").join("bin").join("res"),
            ]
        );
        // Non-versioned install roots yield no candidates.
        assert!(stable_fallbacks(Path::new("/home/u/.cargo/bin/res")).is_empty());
        assert!(stable_fallbacks(Path::new("/usr/bin/res")).is_empty());
    }

    #[test]
    fn launcher_script_probes_stable_fallbacks_before_exe() {
        // The captured exe is the last resort; `latest`/`global` siblings
        // must be probed first so `mise prune` cannot strand collect.
        let tool = Path::new("/home/u/.local/share/mise/installs/res");
        let exe = tool.join("0.1.9").join("res");
        let script = launcher_script("/usr/bin:/bin", &exe, &[]);
        let exe_str = exe.to_string_lossy().into_owned();
        for v in ["latest", "global"] {
            let cand = tool.join(v).join("res").to_string_lossy().into_owned();
            let pos = script.find(&format!("'{cand}'")).unwrap();
            assert!(pos < script.rfind(&format!("exec '{exe_str}' collect")).unwrap());
        }
        assert!(
            script
                .trim_end()
                .ends_with(&format!("exec '{exe_str}' collect"))
        );
    }

    #[test]
    fn normalize_path_handles_missing_leaf() {
        // A drifted path no longer exists; normalization must still
        // produce a stable comparison value rather than failing.
        let p = std::env::temp_dir().join("res-test-nonexistent/deep/file");
        let n = normalize_path(&p);
        assert!(n.ends_with("res-test-nonexistent/deep/file"));
    }
}
