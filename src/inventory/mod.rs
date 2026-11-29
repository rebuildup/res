//! Inventory observation: configured development-directory capacity
//! scanning (spec §4.5, INV-01..07).
//!
//! Contract: `docs/specs/inventory-collector.md`. Scanning is
//! deterministic: known path shapes classify entries without any LLM
//! involvement (REQ-INV-04). Results are measured outside DB
//! transactions and committed per scan root through the collector
//! framework's `commit_batch`.

pub mod collector;
mod scan;

/// Deterministic storage-inventory categories (REQ-INV-04).
pub const CATEGORIES: &[&str] = &[
    "rust-build-artifact",
    "javascript-dependency",
    "package-cache",
    "toolchain",
    "git-worktree",
    "log",
    "temporary-artifact",
    "virtual-disk",
    "other",
];

/// Stored entries kept per scan root (REQ-INV-02).
pub const TOP_PER_ROOT: usize = 50;
/// Stored entries kept across all roots in one run (REQ-INV-02).
pub const MAX_ENTRIES_TOTAL: usize = 500;
/// Entries shown per root by `res disk` when `--top` is absent.
pub const CLI_TOP_PER_ROOT: usize = 10;

/// Classify a path into a storage-inventory category.
///
/// Rules are deterministic and name/path-shape based only (REQ-INV-04):
/// no LLM, no content inspection, no guessing from sizes. Ambiguous
/// paths return `"other"`. Matching is case-insensitive on path
/// components.
pub fn classify(path: &std::path::Path) -> &'static str {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();

    // File-level artifact patterns first.
    if let Some(ext) = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_lowercase())
    {
        if matches!(ext.as_str(), "vhd" | "vhdx" | "vmdk" | "qcow2" | "img") {
            return "virtual-disk";
        }
        if ext == "log" {
            return "log";
        }
        if matches!(ext.as_str(), "tmp" | "temp" | "part" | "bak") {
            return "temporary-artifact";
        }
    }

    match name.as_str() {
        "node_modules" | "bower_components" => return "javascript-dependency",
        "target" => return "rust-build-artifact",
        ".git" => return "git-worktree",
        "tmp" | "temp" | ".tmp" | "temporary" | "scratch" => return "temporary-artifact",
        "logs" | "log" => return "log",
        _ => {}
    }

    // Component-level markers anywhere in the path.
    let comps: Vec<String> = path
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .map(|s| s.to_lowercase())
        .collect();

    // Package caches: well-known tool cache locations only.
    for w in comps.windows(2) {
        if (w[0] == ".cargo" && (w[1] == "registry" || w[1] == "git"))
            || (w[0] == "go" && w[1] == "pkg")
            || (w[0] == "pkg" && w[1] == "mod")
        {
            return "package-cache";
        }
    }
    if comps.iter().any(|c| {
        matches!(
            c.as_str(),
            ".npm"
                | "_cacache"
                | ".pnpm-store"
                | "pnpm-store"
                | ".yarn"
                | "npm-cache"
                | ".cache"
                | "pub-cache"
        )
    }) {
        return "package-cache";
    }

    // Toolchains/version managers.
    if comps.iter().any(|c| {
        matches!(
            c.as_str(),
            ".rustup"
                | "rustup"
                | ".nvm"
                | "nvm"
                | ".volta"
                | ".pyenv"
                | "pyenv"
                | ".rbenv"
                | "rbenv"
                | ".sdkman"
                | "sdkman"
                | "asdf"
                | "mise"
                | ".nodenv"
                | "nodenv"
                | ".dotnet"
                | "dotnet"
        )
    }) {
        return "toolchain";
    }

    "other"
}

/// Upgrade `"other"` to `"git-worktree"` when the path is a git working
/// tree root (contains `.git` as dir or file). Only called for selected
/// candidates, so the extra stat is bounded.
pub fn classify_git_aware(path: &std::path::Path, is_dir: bool) -> &'static str {
    let base = classify(path);
    if base == "other" && is_dir {
        // `.git` may be a directory (normal repo) or a file (worktree /
        // submodule). symlink_metadata covers both without following.
        if std::fs::symlink_metadata(path.join(".git")).is_ok() {
            return "git-worktree";
        }
    }
    base
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn classifies_known_shapes() {
        assert_eq!(classify(Path::new("/x/proj/target")), "rust-build-artifact");
        assert_eq!(
            classify(Path::new("/x/proj/node_modules")),
            "javascript-dependency"
        );
        assert_eq!(classify(Path::new("/x/.cargo/registry")), "package-cache");
        assert_eq!(classify(Path::new("/x/.local/share/mise")), "toolchain");
        assert_eq!(classify(Path::new("/x/repo/.git")), "git-worktree");
        assert_eq!(classify(Path::new("/x/proj/logs")), "log");
        assert_eq!(classify(Path::new("/x/app/debug.log")), "log");
        assert_eq!(classify(Path::new("/x/tmp/scratch")), "temporary-artifact");
        assert_eq!(classify(Path::new("/x/disk/disk.vhdx")), "virtual-disk");
        assert_eq!(classify(Path::new("/x/disk/disk.qcow2")), "virtual-disk");
        assert_eq!(classify(Path::new("/x/proj/src")), "other");
    }

    #[test]
    fn classify_git_aware_detects_worktree_root() {
        let dir = std::env::temp_dir().join(format!(
            "res-inv-cls-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        assert_eq!(classify_git_aware(&dir, true), "git-worktree");
        // Non-dir never upgrades.
        assert_eq!(classify_git_aware(&dir, false), "other");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
