//! Bounded recursive directory-size scanner (REQ-INV-01/03/05).
//!
//! One pass over a configured root, accumulating apparent (logical) and
//! allocated (physical, where the platform exposes it) sizes bottom-up.
//! Guarantees:
//!
//! - symlinks are never followed (cycle-safe by construction);
//! - directories on a different filesystem/device than the root are not
//!   descended into (cross-FS expansion is opt-in via separate roots);
//! - the scan stops at `deadline`; partial totals still propagate upward
//!   so ancestors report what was actually measured;
//! - unreadable entries are counted, never fatal;
//! - the root itself is measured but never emitted as a candidate.

use std::collections::{HashMap, HashSet};
use std::fs::Metadata;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Instant, UNIX_EPOCH};

/// Accumulated size facts for one path.
#[derive(Clone, Copy, Debug, Default)]
pub struct SizeInfo {
    /// Sum of logical file sizes (apparent bytes, REQ-INV-03).
    pub apparent_bytes: u64,
    /// Sum of filesystem-allocated bytes; `None` when the platform or
    /// individual files cannot provide it — never faked.
    pub allocated_bytes: Option<u64>,
    /// Newest mtime observed inside the subtree, epoch milliseconds.
    pub last_modified_at: Option<i64>,
}

/// One selectable inventory candidate (directory or notable file).
#[derive(Clone, Debug)]
pub struct Candidate {
    pub path: PathBuf,
    pub is_dir: bool,
    pub info: SizeInfo,
}

/// Counters describing how complete the scan was.
#[derive(Clone, Copy, Debug, Default)]
pub struct ScanStats {
    /// Directory entries actually opened.
    pub dirs_seen: u64,
    /// Filesystem entries inspected (files + dirs + skipped links).
    pub entries_seen: u64,
    /// Entries that could not be stat'ed or read.
    pub errors: u64,
    /// Directories skipped because they live on another filesystem.
    pub fs_boundaries: u64,
    /// The run deadline was reached; totals are partial.
    pub timed_out: bool,
}

impl ScanStats {
    /// `false` when errors occurred or the deadline cut the scan short —
    /// the result must not be published as a complete inventory
    /// (REQ-INV-05, AT-12).
    pub fn complete(&self) -> bool {
        self.errors == 0 && !self.timed_out
    }
}

/// Result of scanning one root.
#[derive(Debug)]
pub struct ScanOutcome {
    /// Total measured size of the root itself.
    pub root_total: SizeInfo,
    /// All measured directories (except the root) plus notable files,
    /// unsorted. Selection/capping is the caller's job.
    pub candidates: Vec<Candidate>,
    pub stats: ScanStats,
}

#[derive(Default)]
struct Acc {
    apparent: u64,
    allocated: u64,
    alloc_unknown: bool,
    max_mtime: Option<i64>,
}

impl Acc {
    fn add_file(&mut self, apparent: u64, allocated: Option<u64>, mtime: Option<i64>) {
        self.apparent += apparent;
        match allocated {
            Some(a) => self.allocated += a,
            None => self.alloc_unknown = true,
        }
        if let Some(m) = mtime {
            self.max_mtime = Some(self.max_mtime.map_or(m, |cur| cur.max(m)));
        }
    }

    fn add_dir(&mut self, info: &SizeInfo) {
        self.apparent += info.apparent_bytes;
        match info.allocated_bytes {
            Some(a) => self.allocated += a,
            None => self.alloc_unknown = true,
        }
        if let Some(m) = info.last_modified_at {
            self.max_mtime = Some(self.max_mtime.map_or(m, |cur| cur.max(m)));
        }
    }

    fn into_info(self) -> SizeInfo {
        SizeInfo {
            apparent_bytes: self.apparent,
            // Any unknown allocation makes the whole subtree estimate.
            allocated_bytes: if self.alloc_unknown {
                None
            } else {
                Some(self.allocated)
            },
            last_modified_at: self.max_mtime,
        }
    }
}

enum Frame {
    /// Open the directory, accumulate its files, schedule children.
    Enter(PathBuf),
    /// Emit the directory's total and propagate it to its parent.
    Finish(PathBuf),
}

fn mtime_ms(md: &Metadata) -> Option<i64> {
    md.modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_millis() as i64)
}

/// Filesystem identity used for cross-FS boundary detection.
///
/// - unix: `st_dev` of the directory.
/// - windows: the path prefix (drive letter / UNC share). Volume
///   mount points and junctions are reparse points and are already
///   skipped by the no-symlink rule, so prefix comparison covers the
///   remaining multi-volume case.
/// - other: `None` — no boundary filtering.
fn fs_key(path: &Path, md: &Metadata) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = path;
        Some(md.dev().to_string())
    }
    #[cfg(windows)]
    {
        let _ = md;
        path.components().find_map(|c| match c {
            std::path::Component::Prefix(p) => Some(p.as_os_str().to_string_lossy().into_owned()),
            _ => None,
        })
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, md);
        None
    }
}

#[cfg(unix)]
fn allocated_size(md: &Metadata) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    Some(md.blocks().saturating_mul(512))
}

#[cfg(not(unix))]
fn allocated_size(_md: &Metadata) -> Option<u64> {
    // No std API exposes per-file allocation on Windows/other targets;
    // callers record `allocated_bytes = NULL` (REQ-INV-03).
    None
}

/// File names/extensions that are inventory candidates on their own
/// (everything else contributes only to its parent directory's total).
fn is_notable_file(path: &Path) -> bool {
    if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
        let ext = ext.to_lowercase();
        if matches!(
            ext.as_str(),
            "vhd" | "vhdx" | "vmdk" | "qcow2" | "img" | "log"
        ) {
            return true;
        }
    }
    false
}

/// Scan `root` recursively until `deadline`.
///
/// Returns `Err` only when the root itself cannot be inspected; all
/// in-scan failures are counted in `stats.errors`.
pub fn scan_root(root: &Path, deadline: Instant) -> io::Result<ScanOutcome> {
    let root_md = std::fs::symlink_metadata(root)?;
    if !root_md.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("inventory root is not a directory: {}", root.display()),
        ));
    }
    let root_fs = fs_key(root, &root_md);

    let mut stats = ScanStats::default();
    // Per-directory running totals: own files plus propagated children.
    let mut acc: HashMap<PathBuf, Acc> = HashMap::new();
    // Directories whose read_dir actually ran (never-opened dirs are not
    // emitted as candidates).
    let mut opened: HashSet<PathBuf> = HashSet::new();
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut root_total = SizeInfo::default();
    let mut timed_out = false;

    let mut stack = vec![Frame::Enter(root.to_path_buf())];
    let mut since_check = 0u32;

    while let Some(frame) = stack.pop() {
        match frame {
            Frame::Enter(dir) => {
                stats.dirs_seen += 1;
                // Deadline checked per directory; a timed-out subtree
                // still finalizes with whatever was measured so far.
                if timed_out || Instant::now() >= deadline {
                    timed_out = true;
                    stack.push(Frame::Finish(dir));
                    continue;
                }
                // Finish(dir) must sit below every child frame: push it
                // before scheduling children (LIFO => children first).
                stack.push(Frame::Finish(dir.clone()));
                let rd = match std::fs::read_dir(&dir) {
                    Ok(r) => r,
                    Err(_) => {
                        stats.errors += 1;
                        continue;
                    }
                };
                opened.insert(dir.clone());
                for entry in rd {
                    stats.entries_seen += 1;
                    since_check += 1;
                    if since_check >= 512 {
                        since_check = 0;
                        if Instant::now() >= deadline {
                            timed_out = true;
                            break;
                        }
                    }
                    let entry = match entry {
                        Ok(e) => e,
                        Err(_) => {
                            stats.errors += 1;
                            continue;
                        }
                    };
                    // file_type() does not traverse symlinks: links are
                    // counted but never followed (REQ-INV-05).
                    let ftype = match entry.file_type() {
                        Ok(t) => t,
                        Err(_) => {
                            stats.errors += 1;
                            continue;
                        }
                    };
                    if ftype.is_symlink() {
                        continue;
                    }
                    let child_path = entry.path();
                    let md = match entry.metadata() {
                        Ok(m) => m,
                        Err(_) => {
                            stats.errors += 1;
                            continue;
                        }
                    };
                    let mtime = mtime_ms(&md);
                    if ftype.is_dir() {
                        // Cross-filesystem boundary: expansion is explicit
                        // opt-in via separate configured roots (REQ-INV-05).
                        if let (Some(r), Some(c)) =
                            (root_fs.as_deref(), fs_key(&child_path, &md).as_deref())
                            && r != c
                        {
                            stats.fs_boundaries += 1;
                            continue;
                        }
                        stack.push(Frame::Enter(child_path));
                    } else if ftype.is_file() {
                        let apparent = md.len();
                        let allocated = allocated_size(&md);
                        acc.entry(dir.clone())
                            .or_default()
                            .add_file(apparent, allocated, mtime);
                        if is_notable_file(&child_path) {
                            let mut one = Acc::default();
                            one.add_file(apparent, allocated, mtime);
                            candidates.push(Candidate {
                                path: child_path,
                                is_dir: false,
                                info: one.into_info(),
                            });
                        }
                    }
                    // Other types (sockets, fifos, devices) are ignored.
                }
            }
            Frame::Finish(dir) => {
                // Only directories that were actually opened become
                // candidates; unreadable/timed-out dirs still propagate
                // whatever partial total they accumulated (usually zero).
                let info = acc.remove(&dir).unwrap_or_default().into_info();
                if dir.as_path() == root {
                    root_total = info;
                } else if opened.contains(&dir) {
                    candidates.push(Candidate {
                        path: dir.clone(),
                        is_dir: true,
                        info,
                    });
                }
                // Propagate to the parent accumulator when the parent is
                // inside the scanned root.
                if let Some(parent) = dir.parent()
                    && parent.starts_with(root)
                {
                    acc.entry(parent.to_path_buf()).or_default().add_dir(&info);
                }
            }
        }
    }
    stats.timed_out = timed_out;

    Ok(ScanOutcome {
        root_total,
        candidates,
        stats,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "res-scan-test-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn scans_nested_sizes_and_classifies_candidates() {
        let root = tmpdir();
        let target = root.join("proj").join("target");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("big.bin"), vec![0u8; 4096]).unwrap();
        let nm = root.join("proj").join("node_modules");
        std::fs::create_dir_all(&nm).unwrap();
        std::fs::write(nm.join("pkg.js"), vec![0u8; 2048]).unwrap();
        // Symlink must not be followed.
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, root.join("link")).unwrap();

        let out = scan_root(&root, Instant::now() + std::time::Duration::from_secs(30)).unwrap();
        assert!(out.stats.complete());
        assert!(out.root_total.apparent_bytes >= 4096 + 2048);
        let t = out
            .candidates
            .iter()
            .find(|c| c.path == target)
            .expect("target dir candidate");
        assert!(t.is_dir);
        assert!(t.info.apparent_bytes >= 4096);
        assert!(out.candidates.iter().any(|c| c.path == nm));
        // No candidate for the symlink itself.
        assert!(!out.candidates.iter().any(|c| c.path == root.join("link")));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn deadline_marks_incomplete() {
        let root = tmpdir();
        std::fs::create_dir_all(root.join("a").join("b")).unwrap();
        std::fs::write(root.join("a").join("b").join("f"), b"x").unwrap();
        let out = scan_root(&root, Instant::now()).unwrap();
        assert!(!out.stats.complete());
        assert!(out.stats.timed_out);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn missing_root_is_error() {
        let res = scan_root(
            Path::new("/definitely/not/here/res-test"),
            Instant::now() + std::time::Duration::from_secs(1),
        );
        assert!(res.is_err());
    }
}
