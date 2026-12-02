//! Deterministic diagnostics derived from stored observations
//! (spec §5.1, REQ-DIA-01..05).
//!
//! Contract: `docs/specs/diagnostics.md`. Rules are plain typed
//! functions — no rule engine or DSL (REQ-DIA-03). This module implements
//! the initial rule set for the `system` category:
//! `DISK_LOW`, `DISK_CRITICAL`, `DISK_DECLINING`, `MEMORY_LOW`,
//! `CPU_SUSTAINED_HIGH`, `DATA_STALE`, `COLLECTION_FAILED`,
//! `WSL_CACHE_RETAINED`.
//! Inventory/connectivity/runtime codes land with their collectors.

use serde::Serialize;

use crate::config::Config;
use crate::freshness::{classify, stale_after_ms};
use crate::storage::{
    Category, CollectionState, Db, Freshness, Outcome, SamplePoint, StorageResult,
};

/// Diagnostic severity (REQ-DIA-02). Declaration order is severity rank.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Warning,
    Critical,
}

/// One diagnostic finding (REQ-DIA-01).
#[derive(Clone, Debug, Serialize)]
pub struct Finding {
    pub code: String,
    pub severity: Severity,
    /// What the finding is about (volume mount point, `host`, category).
    pub target: String,
    /// UTC epoch ms of the underlying observation.
    pub observed_at: i64,
    pub freshness: Freshness,
    /// Observed facts only — never conclusions about causality (REQ-DIA-05).
    pub evidence: serde_json::Value,
    pub message: String,
    /// Suggested next step, e.g. a `res` command. Never an action command.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cli: Option<String>,
}

impl Finding {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        code: &str,
        severity: Severity,
        target: impl Into<String>,
        observed_at: i64,
        freshness: Freshness,
        evidence: serde_json::Value,
        message: impl Into<String>,
        cli: Option<String>,
    ) -> Self {
        // Externally-sourced text (targets, messages, CLI hints) is
        // sanitized so findings cannot carry control characters into
        // human or agent output (REQ-SEC-03).
        Self {
            code: code.to_string(),
            severity,
            target: crate::output::sanitize_field(&target.into()),
            observed_at,
            freshness,
            evidence,
            message: crate::output::sanitize_field(&message.into()),
            cli: cli.map(|c| crate::output::sanitize_field(&c)),
        }
    }
}

/// Diagnostic codes implemented by this module (REQ-DIA-03 subset).
pub const CODES: &[&str] = &[
    "DISK_LOW",
    "DISK_CRITICAL",
    "DISK_DECLINING",
    "LARGE_BUILD_ARTIFACTS",
    "LARGE_CACHE",
    "MEMORY_LOW",
    "WSL_CACHE_RETAINED",
    "CPU_SUSTAINED_HIGH",
    "DATA_STALE",
    "COLLECTION_FAILED",
    "INVENTORY_INCOMPLETE",
    "SSH_UNREACHABLE",
    "SSH_AUTH_FAILED",
];

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
const MIB: f64 = 1024.0 * 1024.0;
/// DISK_DECLINING fires on an info-level note when available space drops
/// by at least this much within the trailing 24 h window.
const DECLINE_WINDOW_MS: i64 = 24 * 3600 * 1000;
const DECLINE_MIN_BYTES: i64 = 1024 * 1024 * 1024; // 1 GiB

fn interval_ms(cfg: &Config, cat: Category) -> u64 {
    let s = match cat {
        Category::System => &cfg.collection.system,
        Category::Runtime => &cfg.collection.runtime,
        Category::Inventory => &cfg.collection.inventory,
        Category::Connectivity => &cfg.collection.connectivity,
    };
    s.interval_seconds * 1000
}

/// Evaluate all implemented rules against the DB. `now_ms` is injected for
/// deterministic tests.
pub fn evaluate(db: &Db, cfg: &Config, now_ms: i64) -> Vec<Finding> {
    let mut out = Vec::new();
    let _ = collection_rules(db, cfg, now_ms, &mut out);
    let _ = system_rules(db, cfg, now_ms, &mut out);
    let _ = inventory_rules(db, cfg, now_ms, &mut out);
    let _ = connectivity_rules(db, cfg, now_ms, &mut out);
    out.sort_by(|a, b| {
        b.severity
            .partial_cmp(&a.severity)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.code.cmp(&b.code))
            .then(a.target.cmp(&b.target))
    });
    out
}

fn collection_rules(
    db: &Db,
    cfg: &Config,
    now_ms: i64,
    out: &mut Vec<Finding>,
) -> StorageResult<()> {
    let states = db.all_collection_states()?;
    for st in &states {
        // Skip orphaned scopes (e.g. `local` rows left behind after
        // inventory roots / ssh hosts were configured): they can never
        // refresh, so they would emit DATA_STALE forever.
        if !crate::collector::expected_scope_keys(cfg, st.category).contains(&st.scope_key) {
            continue;
        }
        category_rules(db, cfg, st, now_ms, out)?;
    }
    Ok(())
}

fn category_rules(
    db: &Db,
    cfg: &Config,
    st: &CollectionState,
    now_ms: i64,
    out: &mut Vec<Finding>,
) -> StorageResult<()> {
    let interval_s = interval_ms(cfg, st.category) / 1000;
    let Some(attempt_at) = st.last_attempt_at else {
        return Ok(()); // never ran: nothing to diagnose yet
    };
    // DATA_STALE judges the freshness of the newest *data* observation.
    // `partial` batches are data observations too (storage.md), so a
    // scope that only ever completes partially — e.g. inventory roots
    // too large for the run deadline — is fresh, not stale; its
    // incompleteness is reported separately by INVENTORY_INCOMPLETE
    // (Issue #107).
    let data_at = db
        .latest_data_observation(st.category, &st.scope_key)?
        .map(|o| o.finished_at)
        .or(st.last_success_at);
    let freshness = classify(data_at, interval_s, now_ms);
    let stale_after = stale_after_ms(interval_s);

    // COLLECTION_FAILED: the newest attempt failed (REQ-DIA-03).
    if st.last_outcome == Some(Outcome::Failed) {
        out.push(Finding::new(
            "COLLECTION_FAILED",
            Severity::Warning,
            st.category.as_str(),
            attempt_at,
            freshness,
            serde_json::json!({
                "last_attempt_at": attempt_at,
                "last_success_at": st.last_success_at,
                "last_outcome": "failed",
            }),
            format!(
                "{} collection failed; last success may be stale",
                st.category.as_str()
            ),
            Some(format!("res refresh {}", st.category.as_str())),
        ));
    }

    // DATA_STALE: newest data (success or partial) older than the stale
    // boundary, or no data ever recorded and attempts themselves stale.
    let data_stale = data_at.map(|t| now_ms - t > stale_after).unwrap_or(false);
    let never_data_stale = data_at.is_none() && now_ms - attempt_at > stale_after;
    if data_stale || never_data_stale {
        out.push(Finding::new(
            "DATA_STALE",
            Severity::Warning,
            st.category.as_str(),
            data_at.unwrap_or(attempt_at),
            Freshness::Stale,
            serde_json::json!({
                "last_data_at": data_at,
                "last_success_at": st.last_success_at,
                "last_attempt_at": attempt_at,
                "stale_after_ms": stale_after,
            }),
            format!("{} observation data is stale", st.category.as_str()),
            Some(format!("res refresh {}", st.category.as_str())),
        ));
    }
    Ok(())
}

fn system_rules(db: &Db, cfg: &Config, now_ms: i64, out: &mut Vec<Finding>) -> StorageResult<()> {
    let interval_s = cfg.collection.system.interval_seconds;
    let Some(obs) = db.latest_data_observation(Category::System, "local")? else {
        return Ok(());
    };
    let observed_at = obs.finished_at;
    let freshness = classify(Some(observed_at), interval_s, now_ms);

    disk_rules(db, cfg, &obs, observed_at, freshness, now_ms, out)?;
    memory_rules(db, cfg, &obs, freshness, out)?;
    wsl_cache_rule(db, crate::paths::is_wsl(), &obs, freshness, out)?;
    cpu_rule(db, cfg, now_ms, out)?;
    Ok(())
}

fn disk_rules(
    db: &Db,
    cfg: &Config,
    obs: &crate::storage::ObservationRow,
    observed_at: i64,
    freshness: Freshness,
    now_ms: i64,
    out: &mut Vec<Finding>,
) -> StorageResult<()> {
    let volumes = db.volume_snapshots(&obs.observation_id)?;
    let th = &cfg.thresholds.disk;
    for v in &volumes {
        let (Some(total), Some(avail)) = (v.total_bytes, v.available_bytes) else {
            continue;
        };
        if total <= 0 {
            continue;
        }
        let free_gib = avail as f64 / GIB;
        let free_pct = avail as f64 / total as f64 * 100.0;
        // Absolute thresholds apply only to volumes large enough for them
        // to be meaningful (REQ-DIA-04: no unconditional application to
        // small system partitions).
        let big_enough_warn = (total as f64) >= th.warn_free_gib * GIB * 4.0;
        let big_enough_crit = (total as f64) >= th.crit_free_gib * GIB * 4.0;
        let warn =
            free_pct <= th.warn_free_pct || (big_enough_warn && free_gib <= th.warn_free_gib);
        let crit =
            free_pct <= th.crit_free_pct || (big_enough_crit && free_gib <= th.crit_free_gib);
        if crit {
            out.push(Finding::new(
                "DISK_CRITICAL",
                Severity::Critical,
                &v.mount_point,
                observed_at,
                freshness,
                serde_json::json!({
                    "available_bytes": avail, "total_bytes": total,
                    "available_pct": free_pct,
                }),
                format!("{} is critically low on free space", v.mount_point),
                Some(format!("res disk --volume {}", v.mount_point)),
            ));
        } else if warn {
            out.push(Finding::new(
                "DISK_LOW",
                Severity::Warning,
                &v.mount_point,
                observed_at,
                freshness,
                serde_json::json!({
                    "available_bytes": avail, "total_bytes": total,
                    "available_pct": free_pct,
                }),
                format!("{} is low on free space", v.mount_point),
                Some(format!("res disk --volume {}", v.mount_point)),
            ));
        }
    }

    // DISK_DECLINING: info-level trend note over the trailing 24 h.
    let stats =
        db.sample_stats_by_resource("storage.available_bytes", now_ms - DECLINE_WINDOW_MS)?;
    for (mount, st) in stats {
        let Some(delta) = st.delta() else { continue };
        if delta <= -DECLINE_MIN_BYTES as f64 && st.count >= 2 {
            out.push(Finding::new(
                "DISK_DECLINING",
                Severity::Info,
                &mount,
                st.last_at.unwrap_or(now_ms),
                classify(st.last_at, cfg.collection.system.interval_seconds, now_ms),
                serde_json::json!({
                    "available_delta_bytes": delta,
                    "window": "24h",
                    "sample_count": st.count,
                }),
                format!(
                    "{mount} available space declined by {} GiB over 24h",
                    (-delta / GIB)
                ),
                Some(format!("res disk --volume {mount}")),
            ));
        }
    }
    Ok(())
}

fn memory_rules(
    db: &Db,
    cfg: &Config,
    obs: &crate::storage::ObservationRow,
    freshness: Freshness,
    out: &mut Vec<Finding>,
) -> StorageResult<()> {
    // Scope samples to the judged observation so a failsafe `partial`
    // run cannot pair its fresh timestamp with an older run's values
    // (same contract as `wsl_cache_rule`, Issue #125).
    let avail = db.latest_sample_in_observation(
        &obs.observation_id,
        "memory.available_bytes",
        Some("host"),
    )?;
    let total =
        db.latest_sample_in_observation(&obs.observation_id, "memory.total_bytes", Some("host"))?;
    let (Some(av), Some(t)) = (avail, total) else {
        return Ok(());
    };
    let (Some(avail_b), Some(total_b)) = (av.value, t.value) else {
        return Ok(());
    };
    if total_b <= 0.0 {
        return Ok(());
    }
    let th = &cfg.thresholds.memory;
    let avail_mib = avail_b / MIB;
    let avail_pct = avail_b / total_b * 100.0;
    let big_enough_warn = total_b >= th.warn_available_mib as f64 * MIB * 4.0;
    let big_enough_crit = total_b >= th.crit_available_mib as f64 * MIB * 4.0;
    let warn = avail_pct <= th.warn_available_pct
        || (big_enough_warn && avail_mib <= th.warn_available_mib as f64);
    let crit = avail_pct <= th.crit_available_pct
        || (big_enough_crit && avail_mib <= th.crit_available_mib as f64);
    if warn || crit {
        out.push(Finding::new(
            "MEMORY_LOW",
            if crit {
                Severity::Critical
            } else {
                Severity::Warning
            },
            "host",
            obs.finished_at,
            freshness,
            serde_json::json!({
                "available_bytes": avail_b, "total_bytes": total_b,
                "available_pct": avail_pct,
            }),
            format!("available memory is low ({avail_mib:.0} MiB, {avail_pct:.1}%)"),
            Some("res memory".to_string()),
        ));
    }
    Ok(())
}

/// WSL_CACHE_RETAINED (Issue #120): on WSL2 the guest's reclaimable page
/// cache stays inside the VM and is returned to the Windows host only
/// lazily (`autoMemoryReclaim`). When it grows large relative to guest
/// RAM it is the pool that starves the host even though the guest's own
/// `MemAvailable` looks healthy. Advisory info — res never drops caches
/// itself; the message carries the manual mitigation.
fn wsl_cache_rule(
    db: &Db,
    is_wsl: bool,
    obs: &crate::storage::ObservationRow,
    freshness: Freshness,
    out: &mut Vec<Finding>,
) -> StorageResult<()> {
    if !is_wsl {
        return Ok(());
    }
    // Samples must belong to the observation being judged: a failsafe
    // `partial` observation writes no samples, and pairing its fresh
    // timestamp with an older observation's values would misreport
    // stale numbers as current (Issue #125).
    let reclaim = db.latest_sample_in_observation(
        &obs.observation_id,
        "memory.reclaimable_bytes",
        Some("host"),
    )?;
    let total =
        db.latest_sample_in_observation(&obs.observation_id, "memory.total_bytes", Some("host"))?;
    let (Some(r), Some(t)) = (reclaim, total) else {
        return Ok(());
    };
    let (Some(r_b), Some(t_b)) = (r.value, t.value) else {
        return Ok(());
    };
    if t_b <= 0.0 {
        return Ok(());
    }
    // Conservative thresholds: only the regime where the retained cache
    // is both absolutely large and a major share of guest RAM — the
    // conditions under which the Windows host was observed starving.
    const MIN_RECLAIMABLE_GIB: f64 = 8.0;
    const MIN_RECLAIMABLE_PCT: f64 = 35.0;
    let reclaim_gib = r_b / GIB;
    let reclaim_pct = r_b / t_b * 100.0;
    if reclaim_gib < MIN_RECLAIMABLE_GIB || reclaim_pct < MIN_RECLAIMABLE_PCT {
        return Ok(());
    }
    out.push(Finding::new(
        "WSL_CACHE_RETAINED",
        Severity::Info,
        "host",
        obs.finished_at,
        freshness,
        serde_json::json!({
            "reclaimable_bytes": r_b, "total_bytes": t_b,
            "reclaimable_pct": reclaim_pct,
        }),
        format!(
            "WSL guest retains {reclaim_gib:.1} GiB of reclaimable memory — page cache plus reclaimable slab ({reclaim_pct:.0}% of RAM); \
             WSL2 returns it to the Windows host only lazily, so the host can run short on memory \
             while the guest looks healthy — `sync && echo 3 | sudo tee /proc/sys/vm/drop_caches` releases it promptly"
        ),
        Some("res memory".to_string()),
    ));
    Ok(())
}

/// CPU_SUSTAINED_HIGH (REQ-DIA-04 + R9): fires only when the newest
/// `sustained_observations` points are all fresh, all at/above threshold,
/// and every adjacent gap is within `interval * max_gap_interval_multiple`.
/// A gap (sleep, missed run, collection failure) suppresses the finding.
fn cpu_rule(db: &Db, cfg: &Config, now_ms: i64, out: &mut Vec<Finding>) -> StorageResult<()> {
    let th = &cfg.thresholds.cpu;
    let interval_s = cfg.collection.system.interval_seconds;
    let need = th.sustained_observations as usize;
    if need == 0 {
        return Ok(());
    }
    // Look back far enough to cover `need` observations plus slack.
    let lookback = (interval_s * 8 * 1000) as i64;
    let points = db.samples_since(
        "cpu.usage_pct",
        Some("host"),
        now_ms - lookback,
        need * 2 + 4,
    )?;
    let points: Vec<&SamplePoint> = points.iter().filter(|p| p.value.is_some()).collect();
    if points.len() < need {
        return Ok(());
    }
    // samples_since is newest-first; keep the newest `need`.
    let window: Vec<&&SamplePoint> = points.iter().take(need).collect();
    let stale_after = stale_after_ms(interval_s);
    let max_gap = interval_s * th.max_gap_interval_multiple as u64 * 1000;

    // All points fresh and above threshold.
    for p in &window {
        let v = p.value.unwrap();
        if now_ms - p.observed_at > stale_after || v < th.sustained_pct {
            return Ok(());
        }
    }
    // Adjacent gaps bounded (newest -> older).
    for pair in window.windows(2) {
        let gap = pair[0].observed_at.abs_diff(pair[1].observed_at);
        if gap > max_gap {
            return Ok(());
        }
    }

    let newest = window[0];
    out.push(Finding::new(
        "CPU_SUSTAINED_HIGH",
        Severity::Warning,
        "host",
        newest.observed_at,
        Freshness::Fresh,
        serde_json::json!({
            "cpu_usage_pct": window.iter().map(|p| p.value.unwrap()).collect::<Vec<_>>(),
            "observed_at": window.iter().map(|p| p.observed_at).collect::<Vec<_>>(),
            "threshold_pct": th.sustained_pct,
            "required_observations": need,
        }),
        format!(
            "CPU usage stayed at or above {:.0}% across {} consecutive fresh observations",
            th.sustained_pct, need
        ),
        Some("res cpu".to_string()),
    ));
    Ok(())
}

// ------------------------------------------------------------- inventory

/// An inventory entry at or above this size is a "large" review
/// candidate. Observation-only hint (REQ-INV-07): never a deletion
/// verdict.
const LARGE_ENTRY_BYTES: i64 = 1024 * 1024 * 1024; // 1 GiB
/// How many example paths a LARGE_* finding carries in evidence.
const LARGE_EVIDENCE_PATHS: usize = 5;

/// Inventory rules (REQ-INV-02/05/07, REQ-DIA-03): evaluated against the
/// latest *data* observation of every configured inventory scope.
fn inventory_rules(
    db: &Db,
    cfg: &Config,
    now_ms: i64,
    out: &mut Vec<Finding>,
) -> StorageResult<()> {
    let states = db.all_collection_states()?;
    let expected = crate::collector::expected_scope_keys(cfg, Category::Inventory);
    for st in states
        .iter()
        .filter(|s| s.category == Category::Inventory && expected.contains(&s.scope_key))
    {
        // "local" is the synthetic no-roots-configured batch, not a scan.
        if st.scope_key == "local" {
            continue;
        }
        let Some(obs) = db.latest_data_observation(Category::Inventory, &st.scope_key)? else {
            continue;
        };
        let freshness = classify(
            Some(obs.finished_at),
            cfg.collection.inventory.interval_seconds,
            now_ms,
        );
        let samples = db.samples_of_observation(&obs.observation_id)?;
        let scan_complete = samples
            .iter()
            .find(|s| s.metric == "inventory.scan.complete" && s.value.is_some())
            .and_then(|s| s.value);
        let complete = scan_complete == Some(1.0);

        // INVENTORY_INCOMPLETE: partial outcome or an explicit
        // scan-complete=0 marker (deadline, unreadable entries, budget).
        if obs.outcome == Outcome::Partial || !complete {
            let stats = |m: &str| samples.iter().find(|s| s.metric == m).and_then(|s| s.value);
            out.push(Finding::new(
                "INVENTORY_INCOMPLETE",
                Severity::Warning,
                &st.scope_key,
                obs.finished_at,
                freshness,
                serde_json::json!({
                    "outcome": obs.outcome.as_str(),
                    "error_code": obs.error_code,
                    "scan_complete": scan_complete,
                    "entries_seen": stats("inventory.scan.entries_seen"),
                    "errors": stats("inventory.scan.errors"),
                    "timed_out": stats("inventory.scan.timed_out"),
                }),
                format!("inventory scan of {} is incomplete", st.scope_key),
                Some(format!("res disk --volume {}", st.scope_key)),
            ));
        }

        // LARGE_BUILD_ARTIFACTS / LARGE_CACHE: review candidates only —
        // observed size is not reclaimable space and says nothing about
        // whether the content is still needed (REQ-INV-03/07). Count,
        // total, and evidence paths come from SQL so read paths never
        // load every inventory row (Issue #102).
        for (code, pred, label) in [
            (
                "LARGE_BUILD_ARTIFACTS",
                "rust-build-artifact",
                "build artifacts",
            ),
            ("LARGE_CACHE", "package-cache", "package caches"),
        ] {
            let sum = db.inventory_large_summary(
                &obs.observation_id,
                pred,
                LARGE_ENTRY_BYTES,
                LARGE_EVIDENCE_PATHS,
            )?;
            if sum.count == 0 {
                continue;
            }
            out.push(Finding::new(
                code,
                Severity::Info,
                &st.scope_key,
                obs.finished_at,
                freshness,
                serde_json::json!({
                    "category": pred,
                    "entry_count": sum.count,
                    "apparent_bytes_total": sum.apparent_bytes_total,
                    "top_paths": sum.top_rows.iter()
                        .map(|e| serde_json::json!({
                            "path": e.path,
                            "apparent_bytes": e.apparent_bytes,
                        }))
                        .collect::<Vec<_>>(),
                }),
                format!(
                    "{} under {} total {:.1} GiB — review candidates, not deletion verdicts",
                    label,
                    st.scope_key,
                    sum.apparent_bytes_total as f64 / (1024.0 * 1024.0 * 1024.0)
                ),
                Some(format!("res disk --volume {}", st.scope_key)),
            ));
        }
    }
    Ok(())
}

/// SSH reachability findings (REQ-DIA-03, REQ-CON-05/06). Uses the
/// latest *real* probe status per target so `not_checked` backoff rows
/// do not mask an ongoing failure.
fn connectivity_rules(
    db: &Db,
    cfg: &Config,
    now_ms: i64,
    out: &mut Vec<Finding>,
) -> StorageResult<()> {
    let interval_s = cfg.collection.connectivity.interval_seconds;
    let expected = crate::collector::expected_scope_keys(cfg, Category::Connectivity);
    for st in db
        .latest_connectivity_statuses()?
        .into_iter()
        .filter(|s| expected.contains(&s.target_key))
    {
        let (code, message) = match st.status.as_str() {
            "authentication_failed" | "host_key_error" => (
                "SSH_AUTH_FAILED",
                format!("ssh host {}: {}", st.target_key, st.status),
            ),
            s if crate::connectivity::is_failure(s) => (
                "SSH_UNREACHABLE",
                format!("ssh host {} unreachable: {}", st.target_key, st.status),
            ),
            _ => continue,
        };
        out.push(Finding::new(
            code,
            Severity::Warning,
            &st.target_key,
            st.observed_at,
            classify(Some(st.observed_at), interval_s, now_ms),
            serde_json::json!({
                "status": st.status,
                "consecutive_failures": st.consecutive_failures,
                "next_probe_at": st.next_probe_at,
            }),
            message,
            Some(format!("res ssh --host {}", st.target_key)),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{InventoryEntry, Observation, ObservationBatch, Sample};
    use std::path::PathBuf;

    fn tmpdir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "res-diag-test-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn commit(db: &mut Db, id: &str, started: i64, finished: i64, samples: Vec<Sample>) {
        db.commit_batch(&ObservationBatch {
            observation: Observation {
                observation_id: id.to_string(),
                category: Category::System,
                scope_key: "local".to_string(),
                started_at: started,
                finished_at: finished,
                outcome: Outcome::Success,
                error_code: None,
                duration_ms: finished - started,
            },
            samples,
            ..Default::default()
        })
        .unwrap();
    }

    fn cpu_sample(obs_at: i64, value: f64) -> Sample {
        Sample {
            metric: "cpu.usage_pct".to_string(),
            resource_key: "host".to_string(),
            observed_at: obs_at,
            value: Some(value),
            unit: Some("percent".to_string()),
            quality: None,
        }
    }

    #[test]
    fn cpu_sustained_high_fires_on_three_fresh_close_points() {
        let dir = tmpdir();
        let mut db = Db::open_writer(&dir.join("t.sqlite3")).unwrap();
        let now = 1_000_000_000i64;
        // interval 300s -> stale_after 600s, max_gap 600s
        for (i, t) in [now - 550_000, now - 300_000, now - 100_000]
            .iter()
            .enumerate()
        {
            commit(
                &mut db,
                &format!("o{i}"),
                *t - 1000,
                *t,
                vec![cpu_sample(*t, 90.0)],
            );
        }
        let cfg = Config::default();
        let findings = evaluate(&db, &cfg, now);
        assert!(findings.iter().any(|f| f.code == "CPU_SUSTAINED_HIGH"));
    }

    #[test]
    fn cpu_sustained_high_suppressed_by_gap() {
        let dir = tmpdir();
        let mut db = Db::open_writer(&dir.join("t.sqlite3")).unwrap();
        let now = 1_000_000_000i64;
        // Middle point is 2h old relative to newest -> gap > 600s.
        for (i, t) in [now - 8_000_000, now - 7_700_000, now - 100_000]
            .iter()
            .enumerate()
        {
            commit(
                &mut db,
                &format!("o{i}"),
                *t - 1000,
                *t,
                vec![cpu_sample(*t, 95.0)],
            );
        }
        let cfg = Config::default();
        let findings = evaluate(&db, &cfg, now);
        assert!(!findings.iter().any(|f| f.code == "CPU_SUSTAINED_HIGH"));
    }

    #[test]
    fn cpu_sustained_high_suppressed_by_stale_point() {
        let dir = tmpdir();
        let mut db = Db::open_writer(&dir.join("t.sqlite3")).unwrap();
        let now = 1_000_000_000i64;
        // Oldest of the three is beyond stale_after (600s).
        for (i, t) in [now - 700_000, now - 500_000, now - 100_000]
            .iter()
            .enumerate()
        {
            commit(
                &mut db,
                &format!("o{i}"),
                *t - 1000,
                *t,
                vec![cpu_sample(*t, 95.0)],
            );
        }
        // Make the oldest stale by evaluating far in the future instead:
        // now - 700_000 is within 600_000? 700_000 > 600_000 -> stale. Good.
        let cfg = Config::default();
        let findings = evaluate(&db, &cfg, now);
        assert!(!findings.iter().any(|f| f.code == "CPU_SUSTAINED_HIGH"));
    }

    #[test]
    fn cpu_sustained_high_needs_all_above_threshold() {
        let dir = tmpdir();
        let mut db = Db::open_writer(&dir.join("t.sqlite3")).unwrap();
        let now = 1_000_000_000i64;
        for (i, (t, v)) in [
            (now - 700_000, 90.0),
            (now - 400_000, 50.0), // below 85%
            (now - 100_000, 95.0),
        ]
        .iter()
        .enumerate()
        {
            commit(
                &mut db,
                &format!("o{i}"),
                *t - 1000,
                *t,
                vec![cpu_sample(*t, *v)],
            );
        }
        let cfg = Config::default();
        let findings = evaluate(&db, &cfg, now);
        assert!(!findings.iter().any(|f| f.code == "CPU_SUSTAINED_HIGH"));
    }

    #[test]
    fn collection_failed_and_data_stale() {
        let dir = tmpdir();
        let mut db = Db::open_writer(&dir.join("t.sqlite3")).unwrap();
        let now = 1_000_000_000i64;
        // success at now-2h, then a failed attempt now-1min
        commit(&mut db, "ok", now - 7_200_000, now - 7_199_000, vec![]);
        db.commit_batch(&ObservationBatch {
            observation: Observation {
                observation_id: "bad".into(),
                category: Category::System,
                scope_key: "local".into(),
                started_at: now - 60_000,
                finished_at: now - 59_000,
                outcome: Outcome::Failed,
                error_code: Some("collection_failed".into()),
                duration_ms: 1000,
            },
            ..Default::default()
        })
        .unwrap();
        let cfg = Config::default();
        let findings = evaluate(&db, &cfg, now);
        assert!(findings.iter().any(|f| f.code == "COLLECTION_FAILED"));
        assert!(findings.iter().any(|f| f.code == "DATA_STALE"));
    }

    #[allow(clippy::too_many_arguments)]
    fn commit_inventory(
        db: &mut Db,
        id: &str,
        scope: &str,
        started: i64,
        finished: i64,
        outcome: Outcome,
        entries: Vec<InventoryEntry>,
        scan_complete: Option<f64>,
    ) {
        let mut samples = Vec::new();
        if let Some(v) = scan_complete {
            samples.push(Sample {
                metric: "inventory.scan.complete".to_string(),
                resource_key: scope.to_string(),
                observed_at: finished,
                value: Some(v),
                unit: Some("flag".to_string()),
                quality: None,
            });
        }
        db.commit_batch(&ObservationBatch {
            observation: Observation {
                observation_id: id.to_string(),
                category: Category::Inventory,
                scope_key: scope.to_string(),
                started_at: started,
                finished_at: finished,
                outcome,
                error_code: None,
                duration_ms: finished - started,
            },
            samples,
            inventory: entries,
            ..Default::default()
        })
        .unwrap();
    }

    fn cfg_with_root(path: &str) -> Config {
        let mut cfg = Config::default();
        cfg.inventory.roots.push(crate::config::InventoryRoot {
            path: PathBuf::from(path),
            label: None,
        });
        cfg
    }

    fn inv_entry(category: &str, bytes: i64) -> InventoryEntry {
        InventoryEntry {
            root_key: "/scan/root".to_string(),
            path: format!("/scan/root/{category}"),
            category: category.to_string(),
            apparent_bytes: Some(bytes),
            allocated_bytes: None,
            size_quality: Some("estimated".to_string()),
            last_modified_at: None,
        }
    }

    #[test]
    fn large_build_artifacts_and_cache_fire() {
        let dir = tmpdir();
        let mut db = Db::open_writer(&dir.join("t.sqlite3")).unwrap();
        let now = 1_000_000_000i64;
        let gib = 1024 * 1024 * 1024;
        commit_inventory(
            &mut db,
            "inv1",
            "/scan/root",
            now - 2000,
            now - 1000,
            Outcome::Success,
            vec![
                inv_entry("rust-build-artifact", 3 * gib),
                inv_entry("package-cache", 2 * gib),
                inv_entry("other", 100),
            ],
            Some(1.0),
        );
        let findings = evaluate(&db, &cfg_with_root("/scan/root"), now);
        assert!(findings.iter().any(|f| f.code == "LARGE_BUILD_ARTIFACTS"));
        assert!(findings.iter().any(|f| f.code == "LARGE_CACHE"));
        assert!(!findings.iter().any(|f| f.code == "INVENTORY_INCOMPLETE"));
    }

    #[test]
    fn inventory_incomplete_fires_on_partial() {
        let dir = tmpdir();
        let mut db = Db::open_writer(&dir.join("t.sqlite3")).unwrap();
        let now = 1_000_000_000i64;
        commit_inventory(
            &mut db,
            "inv2",
            "/scan/root",
            now - 2000,
            now - 1000,
            Outcome::Partial,
            vec![inv_entry("other", 100)],
            Some(0.0),
        );
        let findings = evaluate(&db, &cfg_with_root("/scan/root"), now);
        let f = findings
            .iter()
            .find(|f| f.code == "INVENTORY_INCOMPLETE")
            .expect("INVENTORY_INCOMPLETE");
        assert_eq!(f.severity, Severity::Warning);
    }

    #[test]
    fn fresh_partial_inventory_is_not_data_stale() {
        let dir = tmpdir();
        let mut db = Db::open_writer(&dir.join("t.sqlite3")).unwrap();
        let now = 1_000_000_000i64;
        commit_inventory(
            &mut db,
            "inv-partial-fresh",
            "/scan/root",
            now - 2000,
            now - 1000,
            Outcome::Partial,
            vec![inv_entry("other", 100)],
            Some(0.0),
        );
        let findings = evaluate(&db, &cfg_with_root("/scan/root"), now);
        assert!(findings.iter().any(|f| f.code == "INVENTORY_INCOMPLETE"));
        assert!(!findings.iter().any(|f| f.code == "DATA_STALE"));
    }

    #[test]
    fn stale_partial_inventory_is_data_stale() {
        let dir = tmpdir();
        let mut db = Db::open_writer(&dir.join("t.sqlite3")).unwrap();
        let now = 1_000_000_000i64;
        // inventory interval 3600s -> stale_after 7200s; data at now-3h.
        commit_inventory(
            &mut db,
            "inv-partial-stale",
            "/scan/root",
            now - 10_801_000,
            now - 10_800_000,
            Outcome::Partial,
            vec![inv_entry("other", 100)],
            Some(0.0),
        );
        let findings = evaluate(&db, &cfg_with_root("/scan/root"), now);
        assert!(findings.iter().any(|f| f.code == "DATA_STALE"));
    }

    #[test]
    fn small_complete_inventory_is_quiet() {
        let dir = tmpdir();
        let mut db = Db::open_writer(&dir.join("t.sqlite3")).unwrap();
        let now = 1_000_000_000i64;
        commit_inventory(
            &mut db,
            "inv3",
            "/scan/root",
            now - 2000,
            now - 1000,
            Outcome::Success,
            vec![inv_entry("rust-build-artifact", 1024)],
            Some(1.0),
        );
        let findings = evaluate(&db, &cfg_with_root("/scan/root"), now);
        assert!(!findings.iter().any(|f| f.code.starts_with("LARGE_")));
        assert!(!findings.iter().any(|f| f.code == "INVENTORY_INCOMPLETE"));
    }

    #[test]
    fn orphaned_local_inventory_scope_does_not_emit_data_stale() {
        let dir = tmpdir();
        let mut db = Db::open_writer(&dir.join("t.sqlite3")).unwrap();
        let now = 1_000_000_000i64;
        // Orphaned `local` scope left behind from before roots were
        // configured: last success far beyond the stale boundary
        // (inventory interval 3600s -> stale_after 7200s).
        commit_inventory(
            &mut db,
            "inv-orphan",
            "local",
            now - 50_000_000,
            now - 49_999_000,
            Outcome::Success,
            vec![],
            Some(1.0),
        );
        // The live per-root scope is fresh.
        commit_inventory(
            &mut db,
            "inv-live",
            "/scan/root",
            now - 2000,
            now - 1000,
            Outcome::Success,
            vec![inv_entry("other", 100)],
            Some(1.0),
        );
        let findings = evaluate(&db, &cfg_with_root("/scan/root"), now);
        assert!(!findings.iter().any(|f| f.code == "DATA_STALE"));
        assert!(!findings.iter().any(|f| f.code == "COLLECTION_FAILED"));
    }

    fn mem_sample(metric: &str, obs_at: i64, bytes: f64) -> Sample {
        Sample {
            metric: metric.to_string(),
            resource_key: "host".to_string(),
            observed_at: obs_at,
            value: Some(bytes),
            unit: Some("bytes".to_string()),
            quality: None,
        }
    }

    fn wsl_cache_fixtures(db: &mut Db, reclaimable: f64, total: f64, at: i64) {
        commit(
            db,
            "wsl-cache",
            at - 1000,
            at,
            vec![
                mem_sample("memory.reclaimable_bytes", at, reclaimable),
                mem_sample("memory.total_bytes", at, total),
            ],
        );
    }

    fn system_obs(id: &str, finished: i64) -> crate::storage::ObservationRow {
        crate::storage::ObservationRow {
            observation_id: id.to_string(),
            category: Category::System,
            scope_key: "local".to_string(),
            started_at: finished - 1000,
            finished_at: finished,
            outcome: Outcome::Success,
            error_code: None,
            duration_ms: 1000,
        }
    }

    #[test]
    fn wsl_cache_fires_on_large_reclaimable_share() {
        let dir = tmpdir();
        let mut db = Db::open_writer(&dir.join("t.sqlite3")).unwrap();
        let at = 1_000_000_000i64;
        // 10 GiB reclaimable of 20 GiB total = 50% — above both thresholds.
        wsl_cache_fixtures(&mut db, 10.0 * GIB, 20.0 * GIB, at);
        let mut out = Vec::new();
        wsl_cache_rule(
            &db,
            true,
            &system_obs("wsl-cache", at),
            Freshness::Fresh,
            &mut out,
        )
        .unwrap();
        let f = out.iter().find(|f| f.code == "WSL_CACHE_RETAINED");
        assert!(f.is_some());
        assert_eq!(f.unwrap().severity, Severity::Info);
    }

    #[test]
    fn wsl_cache_quiet_below_thresholds() {
        let dir = tmpdir();
        let mut db = Db::open_writer(&dir.join("t.sqlite3")).unwrap();
        let at = 1_000_000_000i64;
        // 4 GiB reclaimable of 32 GiB = 12.5% — below both thresholds.
        wsl_cache_fixtures(&mut db, 4.0 * GIB, 32.0 * GIB, at);
        let mut out = Vec::new();
        wsl_cache_rule(
            &db,
            true,
            &system_obs("wsl-cache", at),
            Freshness::Fresh,
            &mut out,
        )
        .unwrap();
        assert!(!out.iter().any(|f| f.code == "WSL_CACHE_RETAINED"));
    }

    #[test]
    fn wsl_cache_quiet_off_wsl() {
        let dir = tmpdir();
        let mut db = Db::open_writer(&dir.join("t.sqlite3")).unwrap();
        let at = 1_000_000_000i64;
        wsl_cache_fixtures(&mut db, 19.0 * GIB, 23.0 * GIB, at);
        let mut out = Vec::new();
        wsl_cache_rule(
            &db,
            false,
            &system_obs("wsl-cache", at),
            Freshness::Fresh,
            &mut out,
        )
        .unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn wsl_cache_ignores_samples_from_other_observations() {
        let dir = tmpdir();
        let mut db = Db::open_writer(&dir.join("t.sqlite3")).unwrap();
        let at = 1_000_000_000i64;
        // Older observation carried large reclaimable values; the newest
        // data observation is a failsafe `partial` run that wrote no
        // samples. The finding must not resurrect the old numbers under
        // the new observation's timestamp (Issue #125).
        wsl_cache_fixtures(&mut db, 19.0 * GIB, 23.0 * GIB, at - 60_000);
        db.commit_batch(&ObservationBatch {
            observation: Observation {
                observation_id: "wsl-cache-partial".to_string(),
                category: Category::System,
                scope_key: "local".to_string(),
                started_at: at - 1000,
                finished_at: at,
                outcome: Outcome::Partial,
                error_code: Some("failsafe".to_string()),
                duration_ms: 1000,
            },
            ..Default::default()
        })
        .unwrap();
        let mut out = Vec::new();
        wsl_cache_rule(
            &db,
            true,
            &system_obs("wsl-cache-partial", at),
            Freshness::Fresh,
            &mut out,
        )
        .unwrap();
        assert!(!out.iter().any(|f| f.code == "WSL_CACHE_RETAINED"));
    }

    #[test]
    fn finding_new_sanitizes_externally_sourced_text() {
        let f = Finding::new(
            "TEST",
            Severity::Info,
            "tar\u{1b}[31mget",
            0,
            Freshness::Fresh,
            serde_json::json!({}),
            "msg\nwith\ttab",
            Some("res disk\u{7}".to_string()),
        );
        assert_eq!(f.target, "target");
        assert_eq!(f.message, "msg with tab");
        assert_eq!(f.cli.as_deref(), Some("res disk"));
    }
}
