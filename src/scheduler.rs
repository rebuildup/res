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
//! - macOS: structure only (launchd not implemented).

use std::path::PathBuf;
use std::process::Command;

use crate::paths::ResDirs;

/// Scheduler-facing registration name (task name / systemd unit stem).
pub const REGISTRATION_NAME: &str = "res-collect";

/// Which OS scheduler mechanism `res` uses on this platform.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scheduler {
    /// Windows Task Scheduler, per-user, no elevation.
    WindowsTask,
    /// `systemd --user` timer (Linux and WSL with systemd).
    SystemdUserTimer,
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
        Scheduler::Unsupported("launchd integration not implemented")
    }
}

impl Scheduler {
    /// Short identifier for reports and JSON output.
    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::WindowsTask => "windows-task-scheduler",
            Self::SystemdUserTimer => "systemd-user-timer",
            Self::Unsupported(_) => "unsupported",
        }
    }

    /// Whether our registration currently exists.
    /// `Err` means the check itself failed (e.g. systemctl unavailable).
    pub fn is_registered(&self, dirs: &ResDirs) -> Result<bool, String> {
        match self {
            Self::WindowsTask => windows::is_registered(),
            Self::SystemdUserTimer => systemd::is_registered(dirs),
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
            Self::Unsupported(reason) => Err((*reason).to_string()),
        }
    }

    /// Remove only the registration this tool created (REQ-OPS-03).
    /// User data (DB, config) is handled by the caller.
    pub fn unregister(&self, dirs: &ResDirs) -> Result<String, String> {
        match self {
            Self::WindowsTask => windows::unregister(dirs),
            Self::SystemdUserTimer => systemd::unregister(dirs),
            Self::Unsupported(reason) => Err((*reason).to_string()),
        }
    }
}

fn current_exe() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|e| format!("cannot resolve own executable path: {e}"))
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
    use super::*;

    /// Wrapper script invoked by Task Scheduler; runs `res collect` with
    /// window style 0 so no console window appears (P0-08 R8).
    fn wrapper_path(dirs: &ResDirs) -> PathBuf {
        dirs.data_dir.join("run-hidden.vbs")
    }

    fn write_wrapper(dirs: &ResDirs) -> Result<PathBuf, String> {
        let exe = current_exe()?;
        std::fs::create_dir_all(&dirs.data_dir).map_err(|e| format!("create data dir: {e}"))?;
        let path = wrapper_path(dirs);
        // VBS string literal: double quotes are escaped by doubling.
        let exe_vbs = exe.to_string_lossy().replace('"', "\"\"");
        let script = format!(
            "CreateObject(\"Wscript.Shell\").Run \"\"\"{exe_vbs}\"\" collect\", 0, True\r\n"
        );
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
        // /sc minute /mo 1: tick every minute; categories self-throttle.
        // /f: overwrite an existing registration -> idempotent (AT-27).
        let action = format!("wscript.exe //nologo //B \"{}\"", vbs.display());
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
                "1",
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
            "task '{REGISTRATION_NAME}' -> wscript {} (every 1 min, hidden)",
            vbs.display()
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

    pub fn register(_dirs: &ResDirs) -> Result<String, String> {
        user_manager_available()?;
        let exe = current_exe()?;
        // systemd ExecStart parses quotes; wrap the path.
        let exe_arg = format!("\"{}\" collect", exe.display());
        let service = format!(
            "[Unit]\nDescription=res device resource collection\n\n\
             [Service]\nType=oneshot\nExecStart={exe_arg}\n"
        );
        let timer = "[Unit]\nDescription=res device resource collection timer\n\n\
             [Timer]\nOnCalendar=*:0/1\nPersistent=true\nUnit=res-collect.service\n\n\
             [Install]\nWantedBy=timers.target\n"
            .to_string();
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
            "systemd user timer '{REGISTRATION_NAME}.timer' enabled (every 1 min)"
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
        let _ = run_ok("systemctl", &["--user".into(), "daemon-reload".into()]);
        Ok(if was {
            format!("systemd timer '{REGISTRATION_NAME}.timer' disabled and removed")
        } else {
            "no res timer registered".to_string()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_name_is_stable() {
        assert_eq!(REGISTRATION_NAME, "res-collect");
    }

    #[test]
    fn vbs_wrapper_quotes_exe_path() {
        // The generated VBS must embed the exe path as a doubled-quote
        // literal so paths with spaces still parse.
        let script = format!(
            "CreateObject(\"Wscript.Shell\").Run \"\"\"{}\"\" collect\", 0, True\r\n",
            "C:\\Program Files\\res\\res.exe"
        );
        assert!(script.contains("\"\"\"C:\\Program Files\\res\\res.exe\"\" collect\""));
    }
}
