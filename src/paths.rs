//! OS-standard data/config directory resolution and the `res` data layout.
//!
//! Contract: `docs/specs/configuration.md` (REQ-DATA-02/03/04, REQ-CFG-02).
//! `RES_DATA_DIR` / `RES_CONFIG_DIR` environment overrides exist for tests and
//! advanced use; they never default into project directories.

use std::env;
use std::path::PathBuf;

/// Resolved per-user directories for one observation environment.
#[derive(Clone, Debug)]
pub struct ResDirs {
    /// Holds `resources.sqlite3`, `locks/`, `ephemeral/`.
    pub data_dir: PathBuf,
    /// Holds `config.toml`.
    pub config_dir: PathBuf,
}

impl ResDirs {
    /// Canonical observation DB path (`<data-dir>/resources.sqlite3`).
    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("resources.sqlite3")
    }

    /// Directory for collector exclusion locks.
    pub fn locks_dir(&self) -> PathBuf {
        self.data_dir.join("locks")
    }

    /// Short-lived notification/dedup state (TTL-collected, not a DB).
    pub fn ephemeral_dir(&self) -> PathBuf {
        self.data_dir.join("ephemeral")
    }

    /// User configuration file (`<config-dir>/config.toml`).
    pub fn config_path(&self) -> PathBuf {
        self.config_dir.join("config.toml")
    }
}

/// Resolve data and config directories for the current OS and user.
///
/// - Windows: data = `%LOCALAPPDATA%\res`, config = `%APPDATA%\res`
/// - macOS: data = `~/Library/Application Support/res`, config = `~/.config/res`
/// - Linux/WSL: data = `$XDG_DATA_HOME/res` or `~/.local/share/res`,
///   config = `$XDG_CONFIG_HOME/res` or `~/.config/res`
///
/// `RES_DATA_DIR` / `RES_CONFIG_DIR` override the respective directory.
pub fn resolve_dirs() -> ResDirs {
    let home = home_dir();
    let (default_data, default_config) = default_dirs(&home);
    ResDirs {
        data_dir: env::var_os("RES_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or(default_data),
        config_dir: env::var_os("RES_CONFIG_DIR")
            .map(PathBuf::from)
            .unwrap_or(default_config),
    }
}

fn default_dirs(home: &std::path::Path) -> (PathBuf, PathBuf) {
    if cfg!(target_os = "windows") {
        let local = env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Local"));
        let roaming = env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Roaming"));
        (local.join("res"), roaming.join("res"))
    } else if cfg!(target_os = "macos") {
        (
            home.join("Library").join("Application Support").join("res"),
            home.join(".config").join("res"),
        )
    } else {
        let data = env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local").join("share"));
        let config = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        (data.join("res"), config.join("res"))
    }
}

fn home_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(profile) = env::var_os("USERPROFILE") {
            return PathBuf::from(profile);
        }
        if let (Some(drive), Some(path)) = (env::var_os("HOMEDRIVE"), env::var_os("HOMEPATH")) {
            let mut p = PathBuf::from(drive);
            p.push(path);
            return p;
        }
    }
    env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Whether the effective home directory looks like ephemeral agent-session
/// scratch space rather than the user's real profile (Issue #128).
///
/// Agent harnesses sandboxed into temporary HOME directories can run
/// `res setup`; scheduler registrations then reference plist/unit/wrapper
/// paths that vanish when the session ends. Setup uses this to skip
/// registration, and the check stays conservative: only well-known temp
/// roots and the process temp dir count.
pub fn home_is_temporary() -> bool {
    let home = home_dir();
    if home.as_os_str().is_empty() {
        return false;
    }
    let temp = env::temp_dir();
    is_temporary_home(&home, &temp)
}

fn is_temporary_home(home: &std::path::Path, temp: &std::path::Path) -> bool {
    // Canonicalize before comparing so non-normalized inputs like
    // `/tmp/../home/alice` cannot produce a false positive; fall back
    // to the raw path when either side cannot be resolved (e.g. a
    // not-yet-created temp HOME).
    let resolve =
        |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let home = resolve(home);
    let temp = resolve(temp);
    if home.starts_with(&temp) {
        return true;
    }
    // macOS per-user temp areas live under /var/folders (symlinked from
    // /private/var/folders); $TMPDIR itself is a deeper sibling, so a
    // temp HOME such as /var/folders/xx/.../tmp.YYY/home is caught by the
    // prefix check rather than starts_with(temp_dir()).
    let s = home.to_string_lossy();
    let s = s.strip_prefix("/private").unwrap_or(&s);
    let under = |prefix: &str| s == prefix || s.starts_with(&format!("{prefix}/"));
    under("/tmp") || under("/var/tmp") || under("/var/folders")
}

/// Detect whether this process runs inside WSL.
pub fn is_wsl() -> bool {
    if cfg!(target_os = "linux") {
        env::var_os("WSL_DISTRO_NAME").is_some()
            || env::var_os("WSL_INTEROP").is_some()
            || std::fs::read_to_string("/proc/version")
                .map(|v| v.to_lowercase().contains("microsoft"))
                .unwrap_or(false)
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn layout_paths() {
        let dirs = ResDirs {
            data_dir: PathBuf::from("/data/res"),
            config_dir: PathBuf::from("/cfg/res"),
        };
        assert_eq!(dirs.db_path(), PathBuf::from("/data/res/resources.sqlite3"));
        assert_eq!(dirs.locks_dir(), PathBuf::from("/data/res/locks"));
        assert_eq!(dirs.ephemeral_dir(), PathBuf::from("/data/res/ephemeral"));
        assert_eq!(dirs.config_path(), PathBuf::from("/cfg/res/config.toml"));
    }

    #[test]
    fn temporary_home_detection() {
        let tmp = PathBuf::from("/tmp");
        // Agent-session scratch homes (Issue #128).
        assert!(is_temporary_home(
            Path::new("/private/var/folders/ab/T/tmp.XyZ/home"),
            &tmp
        ));
        assert!(is_temporary_home(
            Path::new("/var/folders/ab/T/tmp.XyZ/home"),
            &tmp
        ));
        assert!(is_temporary_home(Path::new("/tmp/agent-home"), &tmp));
        assert!(is_temporary_home(Path::new("/tmp"), &tmp));
        // Real profiles must not match.
        assert!(!is_temporary_home(Path::new("/Users/rebui"), &tmp));
        assert!(!is_temporary_home(Path::new("/home/basic"), &tmp));
        // Sibling names that merely share a prefix are not temp roots.
        assert!(!is_temporary_home(Path::new("/tmpfiles/user"), &tmp));
        assert!(!is_temporary_home(Path::new("/var/foldershare/u"), &tmp));
    }
}
