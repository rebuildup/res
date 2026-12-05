//! Inventory Collector: configured development-directory capacity
//! observation (spec §4.5).
//!
//! Contract: `docs/specs/inventory-collector.md` (REQ-INV-01..07,
//! REQ-COL-02). One observation batch per configured `[[inventory.roots]]`
//! entry (`scope_key` = expanded root path). Scanning happens outside
//! any DB transaction; each batch commits through the collector
//! framework's `commit_batch`. Partial scans (deadline, unreadable
//! entries) are recorded as `partial` outcomes with scan counters —
//! never published as a complete inventory (REQ-INV-05, AT-12).

use std::collections::HashSet;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use super::scan::{self, ScanOutcome};
use crate::collector::{ObserveContext, ObserveError};
use crate::config::expanded_inventory_roots;
use crate::storage::{
    Category, Db, InventoryEntry, Observation, ObservationBatch, Outcome, Sample,
};

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn push_sample(
    samples: &mut Vec<Sample>,
    metric: &str,
    resource: &str,
    value: Option<f64>,
    unit: &str,
    observed_at: i64,
) {
    samples.push(Sample {
        metric: metric.to_string(),
        resource_key: resource.to_string(),
        observed_at,
        value,
        unit: Some(unit.to_string()),
        quality: Some("exact".to_string()),
    });
}

fn sat_i64(v: u64) -> i64 {
    v.min(i64::MAX as u64) as i64
}

/// Select up to `limit` candidates by apparent size (desc, path asc for
/// determinism) and build storage rows. Classification is deterministic
/// (REQ-INV-04); `"other"` directories that are git worktree roots are
/// upgraded via a bounded `.git` existence check.
fn select_entries(
    outcome: &ScanOutcome,
    root_key: &str,
    limit: usize,
) -> (Vec<InventoryEntry>, u64) {
    let mut cands: Vec<&scan::Candidate> = outcome.candidates.iter().collect();
    cands.sort_by(|a, b| {
        b.info
            .apparent_bytes
            .cmp(&a.info.apparent_bytes)
            .then(a.path.cmp(&b.path))
    });
    let omitted = cands.len().saturating_sub(limit) as u64;
    let entries = cands
        .into_iter()
        .take(limit)
        .map(|c| InventoryEntry {
            root_key: root_key.to_string(),
            path: c.path.to_string_lossy().into_owned(),
            category: crate::inventory::classify_git_aware(&c.path, c.is_dir).to_string(),
            apparent_bytes: Some(sat_i64(c.info.apparent_bytes)),
            allocated_bytes: c.info.allocated_bytes.map(sat_i64),
            // Physical allocation measured => exact; apparent-only => estimate.
            size_quality: Some(
                if c.info.allocated_bytes.is_some() {
                    "exact"
                } else {
                    "estimated"
                }
                .to_string(),
            ),
            last_modified_at: c.info.last_modified_at,
        })
        .collect();
    (entries, omitted)
}

/// Scan-counter samples shared by every per-root batch (REQ-INV-02:
/// measurement method, precision, and scan completeness are mandatory
/// outputs).
fn scan_samples(
    samples: &mut Vec<Sample>,
    root_key: &str,
    outcome: Option<&ScanOutcome>,
    stored: u64,
    omitted: u64,
    observed_at: i64,
) {
    let (complete, dirs, entries, errors, boundaries, timed_out, root_app, root_alloc) =
        match outcome {
            Some(o) => (
                o.stats.complete(),
                o.stats.dirs_seen,
                o.stats.entries_seen,
                o.stats.errors,
                o.stats.fs_boundaries,
                o.stats.timed_out,
                Some(o.root_total.apparent_bytes),
                o.root_total.allocated_bytes,
            ),
            None => (false, 0, 0, 0, 0, false, None, None),
        };
    push_sample(
        samples,
        "inventory.scan.complete",
        root_key,
        Some(if complete { 1.0 } else { 0.0 }),
        "flag",
        observed_at,
    );
    push_sample(
        samples,
        "inventory.scan.entries_seen",
        root_key,
        Some(entries as f64),
        "count",
        observed_at,
    );
    push_sample(
        samples,
        "inventory.scan.dirs_seen",
        root_key,
        Some(dirs as f64),
        "count",
        observed_at,
    );
    push_sample(
        samples,
        "inventory.scan.errors",
        root_key,
        Some(errors as f64),
        "count",
        observed_at,
    );
    push_sample(
        samples,
        "inventory.scan.fs_boundaries",
        root_key,
        Some(boundaries as f64),
        "count",
        observed_at,
    );
    push_sample(
        samples,
        "inventory.scan.timed_out",
        root_key,
        Some(if timed_out { 1.0 } else { 0.0 }),
        "flag",
        observed_at,
    );
    push_sample(
        samples,
        "inventory.entries.stored",
        root_key,
        Some(stored as f64),
        "count",
        observed_at,
    );
    push_sample(
        samples,
        "inventory.entries.omitted",
        root_key,
        Some(omitted as f64),
        "count",
        observed_at,
    );
    push_sample(
        samples,
        "inventory.root.apparent_bytes",
        root_key,
        root_app.map(|v| v as f64),
        "bytes",
        observed_at,
    );
    push_sample(
        samples,
        "inventory.root.allocated_bytes",
        root_key,
        root_alloc.map(|v| v as f64),
        "bytes",
        observed_at,
    );
}

fn batch_for(
    root_key: &str,
    started_at: i64,
    finished_at: i64,
    outcome: Outcome,
    error_code: Option<&str>,
    inventory: Vec<InventoryEntry>,
    samples: Vec<Sample>,
) -> ObservationBatch {
    ObservationBatch {
        observation: Observation {
            observation_id: uuid::Uuid::new_v4().to_string(),
            category: Category::Inventory,
            scope_key: root_key.to_string(),
            started_at,
            finished_at,
            outcome,
            error_code: error_code.map(str::to_string),
            duration_ms: finished_at - started_at,
        },
        samples,
        inventory,
        ..Default::default()
    }
}

/// Entry budget share for each scanned root.
///
/// The shared budget is split so that every scanned root keeps a share: the
/// early roots may take up to the per-root cap, but only while the roots
/// after them still fit in the budget. The total never exceeds
/// `MAX_ENTRIES_TOTAL` and no root exceeds `TOP_PER_ROOT` (REQ-INV-02).
fn fair_entry_quotas(roots: usize) -> Vec<usize> {
    let budget = crate::inventory::MAX_ENTRIES_TOTAL;
    let per_root = crate::inventory::TOP_PER_ROOT;
    if roots == 0 {
        return Vec::new();
    }
    let mut quotas = Vec::with_capacity(roots);
    if roots > budget {
        // More roots than the budget can cover: every root keeps one entry
        // until the budget is used up.
        let mut allocated = 0usize;
        for _ in 0..roots {
            let quota = usize::from(allocated < budget);
            quotas.push(quota);
            allocated += quota;
        }
        return quotas;
    }
    // Smallest share that every scanned root keeps.
    let min_share = (budget / roots).clamp(1, per_root);
    let mut allocated = 0usize;
    for index in 0..roots {
        let roots_after = roots - index - 1;
        let reserve_after = min_share * roots_after;
        let quota = budget
            .saturating_sub(allocated)
            .saturating_sub(reserve_after)
            .min(per_root);
        quotas.push(quota);
        allocated += quota;
    }
    quotas
}

/// `Collector::observe` implementation for the `inventory` category.
pub fn observe_inventory(
    ctx: &ObserveContext<'_>,
    db: &Db,
) -> Result<Vec<ObservationBatch>, ObserveError> {
    observe_inventory_with(ctx, db, scan::scan_root)
}

fn observe_inventory_with(
    ctx: &ObserveContext<'_>,
    _db: &Db,
    scan_root: impl Fn(&std::path::Path, Instant) -> std::io::Result<ScanOutcome>,
) -> Result<Vec<ObservationBatch>, ObserveError> {
    let started = now_ms();
    let roots = expanded_inventory_roots(ctx.config);

    // No configured roots is a valid empty state, not a failure: report
    // one success batch so scheduled runs do not raise COLLECTION_FAILED.
    if roots.is_empty() {
        let finished = now_ms();
        let mut samples = Vec::new();
        push_sample(
            &mut samples,
            "inventory.roots.configured",
            "local",
            Some(0.0),
            "count",
            finished,
        );
        return Ok(vec![batch_for(
            "local",
            started,
            finished,
            Outcome::Success,
            None,
            Vec::new(),
            samples,
        )]);
    }

    let mut batches = Vec::new();

    // Pre-compute each root's plan so the shared run deadline can be
    // fairly divided across the roots that will actually be scanned.
    // Without this, one huge root (e.g. `~/AppData`) can consume the
    // whole deadline and leave every later root with `deadline_exhausted`
    // and no measurement at all. Each scan gets at most
    // `remaining_time / roots_left`; roots that finish early donate
    // their unused share to later roots.
    enum RootPlan {
        /// Canonical duplicate of an earlier root: no batch, no scan.
        Skip,
        /// Existing directory: eligible for scanning.
        Scan,
        /// Missing or not a directory: failed batch, no scan.
        Missing,
    }
    let mut plans = Vec::with_capacity(roots.len());
    let mut seen_canonical: HashSet<std::path::PathBuf> = HashSet::new();
    for (path, _label) in &roots {
        let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
        if !seen_canonical.insert(canon) {
            plans.push(RootPlan::Skip);
            continue;
        }
        let is_dir = std::fs::symlink_metadata(path)
            .map(|m| m.is_dir())
            .unwrap_or(false);
        plans.push(if is_dir {
            RootPlan::Scan
        } else {
            RootPlan::Missing
        });
    }
    let total_scans = plans.iter().filter(|p| matches!(p, RootPlan::Scan)).count();
    let mut scans_started = 0usize;

    // Fair allocation of the shared entry budget across the roots that will
    // be scanned. A first-come-first-served budget lets the early roots take
    // everything: with fifteen configured roots the first ten consume the
    // whole budget and the remaining roots are reported as
    // `entry_budget_exhausted` without any observation, so the device looks
    // unobserved where it is not. Every scanned root keeps a share of the
    // budget (REQ-INV-02 caps stay unchanged: 50 per root, 500 in total).
    let quotas = fair_entry_quotas(total_scans);
    let mut quota_index = 0usize;
    // Budget handed out so far and entries actually stored, so that the
    // unused part of an earlier root's share can carry over to a later root.
    let mut quota_granted = 0usize;
    let mut stored_entries = 0usize;

    for ((path, _label), plan) in roots.iter().zip(plans.iter()) {
        // root_key is the expanded path: stable across runs and unique
        // per configured root (REQ-CFG-02 scope separation).
        let root_key = path.to_string_lossy().into_owned();

        let finished = now_ms();

        match plan {
            RootPlan::Skip => continue,
            RootPlan::Missing => {
                let mut samples = Vec::new();
                scan_samples(&mut samples, &root_key, None, 0, 0, finished);
                batches.push(batch_for(
                    &root_key,
                    started,
                    finished,
                    Outcome::Failed,
                    Some("inventory_root_unavailable"),
                    Vec::new(),
                    samples,
                ));
                continue;
            }
            RootPlan::Scan => {}
        }

        // This root's share of the entry budget. The slot is consumed even
        // when the share is empty, so that a later root is not read with the
        // same (empty) share again.
        let quota = quotas.get(quota_index).copied().unwrap_or(0);
        quota_index += 1;
        if quota == 0 {
            let mut samples = Vec::new();
            scan_samples(&mut samples, &root_key, None, 0, 0, finished);
            batches.push(batch_for(
                &root_key,
                started,
                finished,
                Outcome::Partial,
                Some("entry_budget_exhausted"),
                Vec::new(),
                samples,
            ));
            continue;
        }

        // Past the shared deadline: no further IO, honest partial record.
        if Instant::now() >= ctx.deadline {
            let mut samples = Vec::new();
            scan_samples(&mut samples, &root_key, None, 0, 0, finished);
            batches.push(batch_for(
                &root_key,
                started,
                finished,
                Outcome::Partial,
                Some("deadline_exhausted"),
                Vec::new(),
                samples,
            ));
            continue;
        }

        // Fair-share slice of the remaining run deadline for this scan.
        // `scans_started` counts scans already begun, so `roots_left`
        // includes the current root.
        let roots_left = (total_scans - scans_started).max(1) as u32;
        scans_started += 1;
        let now = Instant::now();
        let slice = ctx.deadline.saturating_duration_since(now) / roots_left;
        let scan_deadline = (now + slice).min(ctx.deadline);

        let outcome = scan_root(path, scan_deadline);
        let finished = now_ms();

        match outcome {
            Err(_) => {
                let mut samples = Vec::new();
                scan_samples(&mut samples, &root_key, None, 0, 0, finished);
                batches.push(batch_for(
                    &root_key,
                    started,
                    finished,
                    Outcome::Failed,
                    Some("inventory_scan_error"),
                    Vec::new(),
                    samples,
                ));
            }
            Ok(scan_out) => {
                // This root's share plus what earlier roots left unused,
                // within the per-root cap and the remaining run budget.
                let leftover = quota_granted.saturating_sub(stored_entries);
                let budget_left =
                    crate::inventory::MAX_ENTRIES_TOTAL.saturating_sub(stored_entries);
                let limit = quota
                    .saturating_add(leftover)
                    .min(crate::inventory::TOP_PER_ROOT)
                    .min(budget_left);
                let (entries, omitted) = select_entries(&scan_out, &root_key, limit);
                stored_entries += entries.len();
                quota_granted += quota;

                let mut samples = Vec::new();
                scan_samples(
                    &mut samples,
                    &root_key,
                    Some(&scan_out),
                    entries.len() as u64,
                    omitted,
                    finished,
                );

                let complete = scan_out.stats.complete();
                batches.push(batch_for(
                    &root_key,
                    started,
                    finished,
                    if complete {
                        Outcome::Success
                    } else {
                        Outcome::Partial
                    },
                    if complete {
                        None
                    } else if scan_out.stats.timed_out {
                        Some("deadline_exceeded")
                    } else {
                        Some("scan_incomplete")
                    },
                    entries,
                    samples,
                ));
            }
        }
    }

    if batches.is_empty() {
        // All roots were canonical duplicates of earlier ones — nothing
        // new to record; treat as a no-op success via the empty-roots
        // shape is wrong here, so report a minimal local batch instead.
        let finished = now_ms();
        let mut samples = Vec::new();
        push_sample(
            &mut samples,
            "inventory.roots.configured",
            "local",
            Some(roots.len() as f64),
            "count",
            finished,
        );
        return Ok(vec![batch_for(
            "local",
            started,
            finished,
            Outcome::Success,
            None,
            Vec::new(),
            samples,
        )]);
    }

    // Deadline pressure on the whole run is already reflected per-root.
    Ok(batches)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collector::ObserveContext;
    use crate::config::{Config, InventoryConfig, InventoryRoot};
    use crate::inventory::scan::{ScanOutcome, ScanStats, SizeInfo};
    use std::path::PathBuf;

    fn tmpdir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "res-inv-col-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn db() -> Db {
        Db::open_writer(&tmpdir().join("t.sqlite3")).unwrap()
    }

    fn ctx_for(cfg: &Config, deadline_secs: u64) -> ObserveContext<'_> {
        ObserveContext {
            deadline: Instant::now() + std::time::Duration::from_secs(deadline_secs),
            started_at_ms: now_ms(),
            config: cfg,
            trigger: crate::collector::Trigger::Manual,
        }
    }

    fn cfg_with_roots(roots: Vec<InventoryRoot>) -> Config {
        Config {
            inventory: InventoryConfig { roots },
            ..Config::default()
        }
    }

    #[test]
    fn observes_configured_root_with_classified_entries() {
        let root = tmpdir();
        let target = root.join("proj").join("target");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("big.bin"), vec![0u8; 8192]).unwrap();

        let cfg = cfg_with_roots(vec![InventoryRoot {
            path: root.clone(),
            label: None,
        }]);
        let ctx = ctx_for(&cfg, 30);
        let batches = observe_inventory(&ctx, &db()).unwrap();
        assert_eq!(batches.len(), 1);
        let b = &batches[0];
        assert_eq!(b.observation.category, Category::Inventory);
        assert_eq!(b.observation.scope_key, root.to_string_lossy().as_ref());
        assert_eq!(b.observation.outcome, Outcome::Success);
        let entry = b
            .inventory
            .iter()
            .find(|e| e.path.ends_with("target"))
            .expect("target entry");
        assert_eq!(entry.category, "rust-build-artifact");
        assert!(entry.apparent_bytes.unwrap() >= 8192);
        assert!(
            b.samples
                .iter()
                .any(|s| s.metric == "inventory.scan.complete" && s.value == Some(1.0))
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn every_configured_root_keeps_a_share_of_the_entry_budget() {
        // Twelve roots at the per-root cap need 600 entries while the run
        // budget is 500. A first-come-first-served budget would leave the
        // last roots without any observation.
        let mut roots = Vec::new();
        let mut dirs = Vec::new();
        for _ in 0..12 {
            let dir = tmpdir();
            let artifact = dir.join("target");
            std::fs::create_dir_all(&artifact).unwrap();
            std::fs::write(artifact.join("big.bin"), vec![0u8; 8192]).unwrap();
            dirs.push(dir.clone());
            roots.push(InventoryRoot {
                path: dir,
                label: None,
            });
        }
        let cfg = cfg_with_roots(roots);
        let ctx = ctx_for(&cfg, 60);
        let batches = observe_inventory(&ctx, &db()).unwrap();
        assert_eq!(batches.len(), 12);
        let mut total = 0usize;
        for (batch, dir) in batches.iter().zip(dirs.iter()) {
            assert_eq!(batch.observation.scope_key, dir.to_string_lossy().as_ref());
            assert!(
                !batch.inventory.is_empty(),
                "root {} was left without any observation",
                dir.display()
            );
            total += batch.inventory.len();
        }
        assert!(
            total <= crate::inventory::MAX_ENTRIES_TOTAL,
            "stored {total} entries, above the run budget"
        );
        for dir in dirs {
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn unused_budget_from_earlier_roots_carries_to_later_roots() {
        // Eleven roots with a single candidate each leave most of their
        // share unused. The last root holds more candidates than its own
        // share and must be able to use what the earlier roots left.
        let mut roots = Vec::new();
        let mut dirs = Vec::new();
        for _ in 0..11 {
            let dir = tmpdir();
            let artifact = dir.join("target");
            std::fs::create_dir_all(&artifact).unwrap();
            std::fs::write(artifact.join("big.bin"), vec![0u8; 8192]).unwrap();
            dirs.push(dir.clone());
            roots.push(InventoryRoot {
                path: dir,
                label: None,
            });
        }
        let big = tmpdir();
        for index in 0..60 {
            let pkg = big.join(format!("pkg{index}"));
            std::fs::create_dir_all(&pkg).unwrap();
            std::fs::write(pkg.join("big.bin"), vec![0u8; 8192]).unwrap();
        }
        dirs.push(big.clone());
        roots.push(InventoryRoot {
            path: big.clone(),
            label: None,
        });

        let cfg = cfg_with_roots(roots);
        let ctx = ctx_for(&cfg, 120);
        let batches = observe_inventory(&ctx, &db()).unwrap();
        let last = batches
            .iter()
            .find(|b| b.observation.scope_key == big.to_string_lossy().as_ref())
            .expect("batch for the last root");
        assert_eq!(
            last.inventory.len(),
            crate::inventory::TOP_PER_ROOT,
            "the last root must use the budget the earlier roots left unused"
        );
        for dir in dirs {
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn entry_quotas_stay_within_the_run_budget_even_beyond_it() {
        // More roots than the budget can cover: the surplus roots get no
        // share, and the shares that exist never exceed the budget.
        let quotas = fair_entry_quotas(600);
        assert_eq!(quotas.len(), 600);
        assert_eq!(
            quotas[0], 1,
            "a root inside the budget keeps at least one entry"
        );

        assert!(quotas.iter().all(|q| *q <= crate::inventory::TOP_PER_ROOT));
        assert!(
            quotas.iter().sum::<usize>() <= crate::inventory::MAX_ENTRIES_TOTAL,
            "the shares must stay within the run budget"
        );
        // Each root owns its own slot: the roots that fit in the budget keep
        // one entry each, the surplus roots keep none.
        assert!(
            quotas[..crate::inventory::MAX_ENTRIES_TOTAL]
                .iter()
                .all(|q| *q > 0)
        );
        assert!(
            quotas[crate::inventory::MAX_ENTRIES_TOTAL..]
                .iter()
                .all(|q| *q == 0)
        );
    }

    #[test]
    fn missing_root_records_failed_batch() {
        let cfg = cfg_with_roots(vec![InventoryRoot {
            path: PathBuf::from("/definitely/missing/res-root"),
            label: None,
        }]);
        let ctx = ctx_for(&cfg, 30);
        let batches = observe_inventory(&ctx, &db()).unwrap();
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].observation.outcome, Outcome::Failed);
        assert_eq!(
            batches[0].observation.error_code.as_deref(),
            Some("inventory_root_unavailable")
        );
    }

    #[test]
    fn duplicate_roots_scan_once() {
        let root = tmpdir();
        let cfg = cfg_with_roots(vec![
            InventoryRoot {
                path: root.clone(),
                label: None,
            },
            InventoryRoot {
                path: root.clone(),
                label: Some("dup".to_string()),
            },
        ]);
        let ctx = ctx_for(&cfg, 30);
        let batches = observe_inventory(&ctx, &db()).unwrap();
        assert_eq!(batches.len(), 1);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn no_roots_is_success_not_failure() {
        let cfg = Config::default();
        let ctx = ctx_for(&cfg, 30);
        let batches = observe_inventory(&ctx, &db()).unwrap();
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].observation.outcome, Outcome::Success);
        assert_eq!(batches[0].observation.scope_key, "local");
    }

    #[test]
    fn past_deadline_marks_partial_without_io() {
        let root = tmpdir();
        let cfg = cfg_with_roots(vec![InventoryRoot {
            path: root.clone(),
            label: None,
        }]);
        let mut ctx = ctx_for(&cfg, 30);
        ctx.deadline = Instant::now() - std::time::Duration::from_secs(1);
        let batches = observe_inventory(&ctx, &db()).unwrap();
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].observation.outcome, Outcome::Partial);
        assert_eq!(
            batches[0].observation.error_code.as_deref(),
            Some("deadline_exhausted")
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn huge_root_cannot_starve_later_roots() {
        // A slow first root must not consume the whole shared deadline:
        // fair-share slices guarantee the later root is still measured.
        // The injected scan consumes exactly the deadline it is given, so
        // the test does not depend on filesystem speed or entry counts.
        let slow = tmpdir();
        let fast = tmpdir();
        let slow_for_scan = slow.clone();

        let cfg = cfg_with_roots(vec![
            InventoryRoot {
                path: slow.clone(),
                label: None,
            },
            InventoryRoot {
                path: fast.clone(),
                label: None,
            },
        ]);
        let db = db();
        let mut ctx = ctx_for(&cfg, 30);
        ctx.deadline = Instant::now() + std::time::Duration::from_millis(200);
        let batches = observe_inventory_with(&ctx, &db, move |path, deadline| {
            if path == slow_for_scan.as_path() {
                std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
                Ok(ScanOutcome {
                    root_total: SizeInfo::default(),
                    candidates: Vec::new(),
                    stats: ScanStats {
                        timed_out: true,
                        ..Default::default()
                    },
                })
            } else {
                Ok(ScanOutcome {
                    root_total: SizeInfo::default(),
                    candidates: Vec::new(),
                    stats: ScanStats::default(),
                })
            }
        })
        .unwrap();

        assert_eq!(batches.len(), 2);
        let slow_batch = batches
            .iter()
            .find(|b| b.observation.scope_key == slow.to_string_lossy().as_ref())
            .expect("slow root batch");
        assert_eq!(slow_batch.observation.outcome, Outcome::Partial);
        assert_eq!(
            slow_batch.observation.error_code.as_deref(),
            Some("deadline_exceeded")
        );

        let fast_batch = batches
            .iter()
            .find(|b| b.observation.scope_key == fast.to_string_lossy().as_ref())
            .expect("fast root batch");
        // Without fair-share the slow root could sleep until the whole run
        // deadline and the fast root would get deadline_exhausted.
        assert_eq!(fast_batch.observation.error_code, None);
        assert_eq!(fast_batch.observation.outcome, Outcome::Success);
        std::fs::remove_dir_all(&slow).unwrap();
        std::fs::remove_dir_all(&fast).unwrap();
    }
}
