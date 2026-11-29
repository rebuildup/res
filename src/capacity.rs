//! Capacity accounting and the disk-pressure failsafe (REQ-DATA-15/16).
//!
//! Contract: `docs/specs/retention.md`. The failsafe guards *readability*
//! of the last good snapshot: when free space on the volume holding the
//! data directory drops below `failsafe_min_free_mib`, `commit_batch`
//! stops writing bulk rows (samples/inventory/snapshots/connectivity)
//! and keeps only the minimal observation + collection_state +
//! volume_snapshot update that records `DISK_CRITICAL`-grade state.

use std::path::{Path, PathBuf};

use crate::config::StorageConfig;

const MIB: u64 = 1024 * 1024;

/// Point-in-time capacity numbers for `doctor`/diagnostics.
#[derive(Clone, Debug)]
pub struct CapacityReport {
    pub db_bytes: u64,
    pub wal_bytes: u64,
    pub shm_bytes: u64,
    /// Sum of regular files directly inside the data dir (aux files incl.).
    pub data_dir_bytes: u64,
    pub volume_free_bytes: Option<u64>,
    pub db_budget_bytes: u64,
    pub dir_budget_bytes: u64,
    pub failsafe_min_free_bytes: u64,
    pub failsafe_active: bool,
}

/// Whether the failsafe currently applies. Unknown free space does NOT
/// activate it — a failed probe must not silently stop collection.
pub fn failsafe_active(db_path: &Path, cfg: &StorageConfig) -> bool {
    match volume_free_bytes(db_path) {
        Some(free) => free < cfg.failsafe_min_free_mib * MIB,
        None => false,
    }
}

/// Capacity snapshot of the data directory and its volume.
pub fn report(data_dir: &Path, db_path: &Path, cfg: &StorageConfig) -> CapacityReport {
    let db_bytes = file_len(db_path);
    let wal_bytes = file_len(&sidecar(db_path, "-wal"));
    let shm_bytes = file_len(&sidecar(db_path, "-shm"));
    let data_dir_bytes = dir_bytes(data_dir);
    let volume_free_bytes = volume_free_bytes(db_path);
    let failsafe_active = volume_free_bytes
        .map(|f| f < cfg.failsafe_min_free_mib * MIB)
        .unwrap_or(false);
    CapacityReport {
        db_bytes,
        wal_bytes,
        shm_bytes,
        data_dir_bytes,
        volume_free_bytes,
        db_budget_bytes: cfg.db_budget_mib * MIB,
        dir_budget_bytes: cfg.total_budget_mib * MIB,
        failsafe_min_free_bytes: cfg.failsafe_min_free_mib * MIB,
        failsafe_active,
    }
}

fn file_len(p: &Path) -> u64 {
    std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)
}

fn sidecar(db: &Path, suffix: &str) -> PathBuf {
    let mut s = db.as_os_str().to_os_string();
    s.push(suffix);
    PathBuf::from(s)
}

fn dir_bytes(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.len())
        .sum()
}

/// Free bytes on the volume containing `path`.
#[cfg(unix)]
fn volume_free_bytes(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let dir = if path.is_dir() { path } else { path.parent()? };
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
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
    Some(st.f_bavail as u64 * frsize)
}

/// Free bytes on the volume containing `path` (Windows: resolve the
/// drive root, then `GetDiskFreeSpaceExW`).
#[cfg(windows)]
fn volume_free_bytes(path: &Path) -> Option<u64> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    // Find the volume root ("C:\" or UNC "\\server\share\").
    let s = path.to_string_lossy().replace('/', "\\");
    let root = if let Some(rest) = s.strip_prefix("\\\\") {
        // UNC: \\server\share\
        let mut parts = rest.splitn(3, '\\');
        let (Some(server), Some(share)) = (parts.next(), parts.next()) else {
            return None;
        };
        if server.is_empty() || share.is_empty() {
            return None;
        }
        format!("\\\\{server}\\{share}\\")
    } else {
        let prefix: String = s.chars().take(3).collect();
        if prefix.len() == 3 && prefix.as_bytes()[1] == b':' {
            format!("{}\\", &prefix[..2])
        } else {
            return None;
        }
    };
    let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
    let mut avail: u64 = 0;
    let mut total: u64 = 0;
    let mut free: u64 = 0;
    // SAFETY: wide is NUL-terminated; out-params are valid u64 pointers.
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, &mut total, &mut free) };
    (ok != 0).then_some(avail)
}

#[cfg(not(any(unix, windows)))]
fn volume_free_bytes(_path: &Path) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_counts_files_and_flags_failsafe_boundary() {
        let dir = std::env::temp_dir().join(format!(
            "res-cap-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("resources.sqlite3");
        std::fs::write(&db, vec![0u8; 100]).unwrap();
        std::fs::write(dir.join("resources.sqlite3-wal"), vec![0u8; 50]).unwrap();
        let cfg = StorageConfig {
            failsafe_min_free_mib: u64::MAX / (2 * MIB), // forces active if free known
            ..Default::default()
        };
        let r = report(&dir, &db, &cfg);
        assert_eq!(r.db_bytes, 100);
        assert_eq!(r.wal_bytes, 50);
        assert!(r.data_dir_bytes >= 150);
        assert_eq!(
            r.failsafe_active,
            r.volume_free_bytes
                .map(|f| f < cfg.failsafe_min_free_mib * MIB)
                .unwrap_or(false)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
