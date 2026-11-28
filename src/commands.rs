//! Read commands: `status`, `disk`, `cpu`, `memory` (spec §5.2).
//!
//! Contract: `docs/specs/read-queries.md`. These commands are pure reads
//! (REQ-CLI-01): they open a query connection (`query_only=ON`), never
//! create/migrate the DB, never measure, and report stored data with its
//! own observed_at/freshness — stale data is shown as stale, never
//! refreshed silently (REQ-COL-02).

use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::cli::{CpuArgs, DiskArgs, MemoryArgs, NetworkArgs, PortsArgs, ProcessesArgs, SshArgs};
use crate::config::Config;
use crate::diagnostics::{self, Finding};
use crate::freshness::classify;
use crate::output::{AppResult, Envelope, EnvironmentInfo, ExitCode, Failure};
use crate::paths::{self, ResDirs};
use crate::storage::{
    Category, Db, Freshness, ObservationRow, PortRow, ProcessRow, SamplePoint, SampleStats,
    StorageError, StorageResult, VolumeRow,
};

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Open the query-side DB and load config. Missing DB -> exit 3,
/// unusable DB -> exit 4 (REQ-CLI-04, REQ-DATA-10).
fn open_readonly() -> AppResult<(Db, Config, ResDirs)> {
    let dirs = paths::resolve_dirs();
    let (cfg, _) = Config::load_or_default(&dirs.config_path())
        .map_err(|e| Failure::runtime(format!("config: {e}")))?;
    let db = Db::open_query(&dirs.db_path())
        .map_err(|e| Failure::new(crate::storage::exit_code_for(&e), e.to_string()))?;
    Ok((db, cfg, dirs))
}

fn storage_failure(e: StorageError) -> Failure {
    Failure::new(crate::storage::exit_code_for(&e), e.to_string())
}

fn interval_seconds(cfg: &Config, cat: Category) -> u64 {
    match cat {
        Category::System => cfg.collection.system.interval_seconds,
        Category::Runtime => cfg.collection.runtime.interval_seconds,
        Category::Inventory => cfg.collection.inventory.interval_seconds,
        Category::Connectivity => cfg.collection.connectivity.interval_seconds,
    }
}

/// JSON shape of one observation value (REQ-CLI-06).
#[derive(Serialize)]
struct ObsEntry {
    metric: String,
    resource_key: String,
    value: Option<f64>,
    unit: Option<String>,
    observed_at: i64,
    availability: &'static str,
    freshness: Freshness,
    quality: Option<String>,
}

fn obs_entry(p: &SamplePoint, interval_s: u64, now: i64) -> ObsEntry {
    ObsEntry {
        metric: p.metric.clone(),
        resource_key: p.resource_key.clone(),
        value: p.value,
        unit: p.unit.clone(),
        observed_at: p.observed_at,
        availability: if p.value.is_some() {
            "available"
        } else {
            "unavailable"
        },
        freshness: classify(Some(p.observed_at), interval_s, now),
        quality: p.quality.clone(),
    }
}

/// Latest sample per metric for the host scope.
fn latest_metrics(
    db: &Db,
    metrics: &[&str],
    interval_s: u64,
    now: i64,
) -> StorageResult<Vec<ObsEntry>> {
    let mut out = Vec::new();
    for m in metrics {
        if let Some(p) = db.samples_since(m, Some("host"), 0, 1)?.into_iter().next() {
            out.push(obs_entry(&p, interval_s, now));
        }
    }
    Ok(out)
}

#[derive(Serialize)]
struct StatsEntry {
    resource_key: String,
    metric: String,
    count: u64,
    min: Option<f64>,
    max: Option<f64>,
    /// Arithmetic mean of samples — not time-weighted (spec §5.3).
    avg: Option<f64>,
    first_value: Option<f64>,
    last_value: Option<f64>,
    /// Period change (last - first); negative = decrease.
    delta: Option<f64>,
    first_at: Option<i64>,
    last_at: Option<i64>,
}

fn stats_entry(metric: &str, resource_key: String, s: &SampleStats) -> StatsEntry {
    StatsEntry {
        resource_key,
        metric: metric.to_string(),
        count: s.count,
        min: s.min,
        max: s.max,
        avg: s.avg,
        first_value: s.first_value,
        last_value: s.last_value,
        delta: s.delta(),
        first_at: s.first_at,
        last_at: s.last_at,
    }
}

fn emit(
    json: bool,
    cfg: &Config,
    data: serde_json::Value,
    findings: &[Finding],
    human: impl FnOnce(&[Finding]),
) -> AppResult<ExitCode> {
    if json {
        let env = EnvironmentInfo::current(cfg.identity.as_ref());
        let mut envl = Envelope::new(env, data);
        envl.findings = findings
            .iter()
            .map(|f| serde_json::to_value(f).unwrap_or(serde_json::Value::Null))
            .collect();
        println!(
            "{}",
            envl.to_json()
                .map_err(|e| Failure::runtime(e.to_string()))?
        );
    } else {
        human(findings);
    }
    Ok(ExitCode::Ok)
}

fn print_findings(findings: &[Finding]) {
    for f in findings {
        let sev = serde_json::to_value(f.severity)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default();
        println!("[{}] {}: {}", sev, f.code, f.message);
    }
}

/// HOST_CAPACITY_UNKNOWN (REQ-WSL-02/03, AT-17): emitted directly by
/// read commands on WSL — it reflects a live interop call, not stored
/// data, so it does not belong in `diagnostics::evaluate`.
fn host_capacity_finding(cap: &crate::wsl::HostCapacity, now: i64) -> Option<Finding> {
    let reason = cap.unknown_reason()?;
    Some(Finding {
        code: "HOST_CAPACITY_UNKNOWN".to_string(),
        severity: diagnostics::Severity::Warning,
        target: "windows-host".to_string(),
        observed_at: now,
        freshness: Freshness::Fresh,
        evidence: serde_json::json!({ "reason": reason }),
        message: format!("windows host capacity unknown: {reason}"),
        cli: Some("res disk".to_string()),
    })
}

/// Reference Windows host capacity when running under WSL (REQ-WSL-02).
/// Returns `None` on non-WSL platforms.
fn host_capacity() -> Option<crate::wsl::HostCapacity> {
    crate::paths::is_wsl().then(crate::wsl::query_host_capacity)
}

// ---------------------------------------------------------------- status

#[derive(Serialize)]
struct CategoryStatus {
    category: String,
    scope_key: String,
    freshness: Freshness,
    /// success | partial | failed | never
    last_outcome: String,
    last_attempt_at: Option<i64>,
    last_success_at: Option<i64>,
    next_due_at: Option<i64>,
}

pub fn run_status(json: bool) -> AppResult<ExitCode> {
    let (db, cfg, _dirs) = open_readonly()?;
    let now = now_ms();
    let states = db.all_collection_states().map_err(storage_failure)?;
    let mut categories = Vec::new();
    for cat in [
        Category::System,
        Category::Runtime,
        Category::Inventory,
        Category::Connectivity,
    ] {
        let interval_s = interval_seconds(&cfg, cat);
        // Categories may have multiple scopes (one per inventory root,
        // connectivity target). Freshness uses the newest success across
        // scopes; outcome/timestamps come from the most recent attempt.
        let cat_states: Vec<&crate::storage::CollectionState> =
            states.iter().filter(|s| s.category == cat).collect();
        let last_success = cat_states.iter().filter_map(|s| s.last_success_at).max();
        let rep = cat_states
            .iter()
            .filter(|s| s.last_attempt_at.is_some())
            .max_by_key(|s| s.last_attempt_at.unwrap());
        categories.push(CategoryStatus {
            category: cat.as_str().to_string(),
            scope_key: match cat_states.len() {
                0 => "local".to_string(),
                1 => cat_states[0].scope_key.clone(),
                n => format!("{n} scopes"),
            },
            freshness: classify(last_success, interval_s, now),
            last_outcome: rep
                .and_then(|s| s.last_outcome)
                .map(|o| o.as_str().to_string())
                .unwrap_or_else(|| "never".to_string()),
            last_attempt_at: rep.and_then(|s| s.last_attempt_at),
            last_success_at: last_success,
            next_due_at: cat_states.iter().filter_map(|s| s.next_due_at).min(),
        });
    }
    let mut findings = diagnostics::evaluate(&db, &cfg, now);
    // WSL: reference Windows host capacity on demand; failure surfaces
    // as HOST_CAPACITY_UNKNOWN without failing the command (AT-17).
    if let Some(cap) = host_capacity()
        && let Some(f) = host_capacity_finding(&cap, now)
    {
        findings.push(f);
    }
    let data = serde_json::json!({ "categories": categories });

    if json {
        return emit(json, &cfg, data, &findings, |_| {});
    }
    // Human rendering.
    let env = EnvironmentInfo::current(cfg.identity.as_ref());
    println!(
        "res status — {} / {} ({})",
        env.hostname.as_deref().unwrap_or("unknown"),
        env.platform,
        env.architecture
    );
    for c in categories {
        println!(
            "  {:<13} {:<8} outcome={:<7} last_success={}",
            c.category,
            serde_json::to_value(c.freshness)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default(),
            c.last_outcome,
            c.last_success_at
                .map(|t| format!("{}", t))
                .unwrap_or_else(|| "never".to_string())
        );
    }
    print_findings(&findings);
    Ok(ExitCode::Ok)
}

// ------------------------------------------------------------------ disk

#[derive(Serialize)]
struct VolumeView {
    volume_key: String,
    mount_point: String,
    fs_type: Option<String>,
    volume_id: Option<String>,
    total_bytes: Option<i64>,
    available_bytes: Option<i64>,
    used_bytes: Option<i64>,
    used_pct: Option<f64>,
    observed_at: i64,
    availability: &'static str,
    freshness: Freshness,
}

fn volume_view(v: &VolumeRow, obs: &ObservationRow, interval_s: u64, now: i64) -> VolumeView {
    let used_pct = match (v.total_bytes, v.used_bytes) {
        (Some(t), Some(u)) if t > 0 => Some(u as f64 / t as f64 * 100.0),
        _ => None,
    };
    VolumeView {
        volume_key: v.volume_key.clone(),
        mount_point: v.mount_point.clone(),
        fs_type: v.fs_type.clone(),
        volume_id: v.volume_id.clone(),
        total_bytes: v.total_bytes,
        available_bytes: v.available_bytes,
        used_bytes: v.used_bytes,
        used_pct,
        observed_at: obs.finished_at,
        availability: if v.total_bytes.is_some() && v.available_bytes.is_some() {
            "available"
        } else {
            "unavailable"
        },
        freshness: classify(Some(obs.finished_at), interval_s, now),
    }
}

#[derive(Serialize)]
struct InventoryEntryView {
    path: String,
    category: String,
    apparent_bytes: Option<i64>,
    allocated_bytes: Option<i64>,
    size_quality: Option<String>,
    last_modified_at: Option<i64>,
}

#[derive(Serialize)]
struct InventoryRootView {
    root_key: String,
    observation_id: Option<String>,
    /// success | partial | failed | never
    outcome: String,
    observed_at: Option<i64>,
    freshness: Freshness,
    /// Scan completeness counters from the observation's samples
    /// (REQ-INV-02); `None` fields mean the observation predates them.
    scan_complete: Option<f64>,
    entries_seen: Option<f64>,
    scan_errors: Option<f64>,
    fs_boundaries: Option<f64>,
    scan_timed_out: Option<f64>,
    root_apparent_bytes: Option<f64>,
    root_allocated_bytes: Option<f64>,
    /// Total stored rows for this root's latest data observation.
    entries_total: usize,
    /// Rows actually shown (≤ `--top`, default 10).
    entries: Vec<InventoryEntryView>,
}

fn sample_val(samples: &[crate::storage::SamplePoint], metric: &str) -> Option<f64> {
    samples
        .iter()
        .find(|s| s.metric == metric)
        .and_then(|s| s.value)
}

fn inventory_root_view(
    db: &Db,
    st: &crate::storage::CollectionState,
    interval_s: u64,
    top: usize,
    now: i64,
) -> StorageResult<InventoryRootView> {
    let obs = db.latest_data_observation(Category::Inventory, &st.scope_key)?;
    let (entries_total, entries, samples, observed_at, outcome, obs_id) = match &obs {
        Some(o) => {
            let rows = db.inventory_snapshots(&o.observation_id)?;
            let samples = db.samples_of_observation(&o.observation_id)?;
            let views = rows
                .iter()
                .take(top)
                .map(|e| InventoryEntryView {
                    path: e.path.clone(),
                    category: e.category.clone(),
                    apparent_bytes: e.apparent_bytes,
                    allocated_bytes: e.allocated_bytes,
                    size_quality: e.size_quality.clone(),
                    last_modified_at: e.last_modified_at,
                })
                .collect();
            (
                rows.len(),
                views,
                samples,
                Some(o.finished_at),
                o.outcome.as_str().to_string(),
                Some(o.observation_id.clone()),
            )
        }
        None => (0, Vec::new(), Vec::new(), None, "never".to_string(), None),
    };
    Ok(InventoryRootView {
        root_key: st.scope_key.clone(),
        observation_id: obs_id,
        outcome,
        observed_at,
        freshness: classify(observed_at, interval_s, now),
        scan_complete: sample_val(&samples, "inventory.scan.complete"),
        entries_seen: sample_val(&samples, "inventory.scan.entries_seen"),
        scan_errors: sample_val(&samples, "inventory.scan.errors"),
        fs_boundaries: sample_val(&samples, "inventory.scan.fs_boundaries"),
        scan_timed_out: sample_val(&samples, "inventory.scan.timed_out"),
        root_apparent_bytes: sample_val(&samples, "inventory.root.apparent_bytes"),
        root_allocated_bytes: sample_val(&samples, "inventory.root.allocated_bytes"),
        entries_total,
        entries,
    })
}

pub fn run_disk(json: bool, args: &DiskArgs) -> AppResult<ExitCode> {
    let (db, cfg, _dirs) = open_readonly()?;
    let now = now_ms();
    let interval_s = interval_seconds(&cfg, Category::System);

    let obs = db
        .latest_data_observation(Category::System, "local")
        .map_err(storage_failure)?;
    let volumes: Vec<VolumeView> = match &obs {
        Some(o) => db
            .volume_snapshots(&o.observation_id)
            .map_err(storage_failure)?
            .iter()
            .map(|v| volume_view(v, o, interval_s, now))
            .collect(),
        None => Vec::new(),
    };

    // --volume filter: substring match on mount point or volume key.
    let filtered: Vec<&VolumeView> = volumes
        .iter()
        .filter(|v| match &args.volume {
            Some(q) => v.mount_point.contains(q.as_str()) || v.volume_key.contains(q.as_str()),
            None => true,
        })
        .collect();
    let shown: Vec<&VolumeView> = filtered;

    // --since: per-volume available-space stats.
    let mut history = Vec::new();
    let mut since_seconds = None;
    if let Some(d) = args.since {
        since_seconds = Some(d.as_secs());
        let since_ms = now - d.as_millis() as i64;
        for (key, stats) in db
            .sample_stats_by_resource("storage.available_bytes", since_ms)
            .map_err(storage_failure)?
        {
            history.push(stats_entry("storage.available_bytes", key, &stats));
        }
        history.sort_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then(a.resource_key.cmp(&b.resource_key))
        });
    }

    // --- storage inventory detail (REQ-INV-02) ---
    // One section per configured scan root (collection_state scope). Each
    // root reports its latest *data* observation; partial scans stay
    // visibly partial — never presented as a complete inventory (AT-12).
    let inv_interval_s = interval_seconds(&cfg, Category::Inventory);
    let inv_top = args.top.unwrap_or(crate::inventory::CLI_TOP_PER_ROOT);
    let inv_states = db
        .all_collection_states()
        .map_err(storage_failure)?
        .into_iter()
        .filter(|s| s.category == Category::Inventory)
        .collect::<Vec<_>>();
    let mut inventory_roots: Vec<InventoryRootView> = Vec::new();
    for st in &inv_states {
        if let Some(q) = &args.volume
            && !st.scope_key.contains(q.as_str())
        {
            continue;
        }
        inventory_roots.push(
            inventory_root_view(&db, st, inv_interval_s, inv_top, now).map_err(storage_failure)?,
        );
    }

    // WSL host reference (REQ-WSL-02/03): Windows-side volumes plus VHDX
    // backing correlation, each with the Windows side's own observed_at.
    let host = host_capacity();
    let host_json = host.as_ref().map(|c| match c {
        crate::wsl::HostCapacity::NotApplicable => serde_json::json!({"status": "not_applicable"}),
        crate::wsl::HostCapacity::Unavailable { reason } => {
            serde_json::json!({"status": "unavailable", "reason": reason})
        }
        crate::wsl::HostCapacity::Volumes { volumes, vhdx } => serde_json::json!({
            "status": "ok",
            "source": "res.exe disk --json",
            "volumes": volumes.iter().map(|v| serde_json::json!({
                "mount_point": v.mount_point,
                "fs_type": v.fs_type,
                "total_bytes": v.total_bytes,
                "available_bytes": v.available_bytes,
                "used_bytes": v.used_bytes,
                "observed_at": v.observed_at,
            })).collect::<Vec<_>>(),
            "vhdx": {
                "base_path": vhdx.base_path,
                "backing_mount_point": vhdx.backing_mount_point,
                "correlated": vhdx.correlated,
                "reason": vhdx.reason,
            },
        }),
    });

    let data = serde_json::json!({
        "since_seconds": since_seconds,
        "aggregation": "arithmetic_mean_of_samples",
        "volumes": shown,
        "history": history,
        "inventory": inventory_roots,
        "inventory_top_per_root": inv_top,
        "wsl_host": host_json,
    });

    let mut findings = diagnostics::evaluate(&db, &cfg, now)
        .into_iter()
        .filter(|f| {
            f.code.starts_with("DISK_")
                || matches!(
                    f.code.as_str(),
                    "LARGE_BUILD_ARTIFACTS" | "LARGE_CACHE" | "INVENTORY_INCOMPLETE"
                )
        })
        .collect::<Vec<_>>();
    if let Some(cap) = &host
        && let Some(f) = host_capacity_finding(cap, now)
    {
        findings.push(f);
    }

    if json {
        return emit(json, &cfg, data, &findings, |_| {});
    }
    println!(
        "volumes (observation {})",
        obs.as_ref()
            .map(|o| o.observation_id.as_str())
            .unwrap_or("none")
    );
    if shown.is_empty() {
        println!("  (no volume data — run: res refresh system)");
    }
    for v in &shown {
        let avail = v
            .available_bytes
            .map(|b| format!("{:.1} GiB", b as f64 / (1024.0 * 1024.0 * 1024.0)))
            .unwrap_or_else(|| "n/a".to_string());
        let total = v
            .total_bytes
            .map(|b| format!("{:.1} GiB", b as f64 / (1024.0 * 1024.0 * 1024.0)))
            .unwrap_or_else(|| "n/a".to_string());
        println!(
            "  {:<10} {:<8} avail {:>8} / {:>8}  {} ({})",
            v.mount_point,
            v.fs_type.as_deref().unwrap_or("?"),
            avail,
            total,
            serde_json::to_value(v.freshness)
                .ok()
                .and_then(|x| x.as_str().map(str::to_string))
                .unwrap_or_default(),
            v.availability
        );
    }
    if let Some(d) = args.since {
        println!(
            "\navailable-space stats since {}s (sample mean, not time-weighted):",
            d.as_secs()
        );
        for h in &data["history"].as_array().cloned().unwrap_or_default() {
            println!(
                "  {:<24} n={} min={:?} max={:?} avg={:?} delta={:?}",
                h["resource_key"].as_str().unwrap_or("?"),
                h["count"],
                h["min"],
                h["max"],
                h["avg"],
                h["delta"]
            );
        }
    }
    // Storage inventory detail (REQ-INV-02): per-root top entries with
    // path, category, measured size, observation time and completeness.
    if !inventory_roots.is_empty() {
        println!("\nstorage inventory (top {inv_top} per root):");
        for r in &inventory_roots {
            let complete = r.scan_complete == Some(1.0);
            let state = if complete {
                "complete".to_string()
            } else {
                format!("INCOMPLETE ({})", r.outcome)
            };
            let root_size = r
                .root_apparent_bytes
                .map(|b| format!("{:.1} GiB", b / (1024.0 * 1024.0 * 1024.0)))
                .unwrap_or_else(|| "n/a".to_string());
            println!(
                "  {}  [{}]  root ~{}  ({} entries stored)",
                r.root_key, state, root_size, r.entries_total
            );
            for e in &r.entries {
                let size = e
                    .apparent_bytes
                    .map(|b| format!("{:.1} MiB", b as f64 / (1024.0 * 1024.0)))
                    .unwrap_or_else(|| "n/a".to_string());
                println!("    {:>10}  {:<22} {}", size, e.category, e.path);
            }
            if r.entries_total > r.entries.len() {
                println!(
                    "    … {} more (res disk --top N)",
                    r.entries_total - r.entries.len()
                );
            }
        }
    } else {
        println!("\nstorage inventory: (no scan roots — configure [[inventory.roots]])");
    }
    // Windows host reference section (WSL only, REQ-WSL-03).
    if let Some(crate::wsl::HostCapacity::Volumes { volumes, vhdx }) = &host {
        println!("\nwindows host (via res.exe, separate observation time):");
        for v in volumes {
            let avail = v
                .available_bytes
                .map(|b| format!("{:.1} GiB", b as f64 / (1024.0 * 1024.0 * 1024.0)))
                .unwrap_or_else(|| "n/a".to_string());
            println!(
                "  {:<8} avail {:>8}  observed_at={}",
                v.mount_point,
                avail,
                v.observed_at
                    .map(|t| t.to_string())
                    .unwrap_or_else(|| "?".to_string())
            );
        }
        match (&vhdx.base_path, &vhdx.backing_mount_point) {
            (Some(base), Some(mount)) => println!("  vhdx {} -> backed by {}", base, mount),
            (Some(base), None) => println!(
                "  vhdx {} -> backing volume unknown ({})",
                base,
                vhdx.reason.as_deref().unwrap_or("unresolved")
            ),
            _ => println!(
                "  vhdx placement unknown ({})",
                vhdx.reason.as_deref().unwrap_or("unresolved")
            ),
        }
    } else if let Some(crate::wsl::HostCapacity::Unavailable { reason }) = &host {
        println!("\nwindows host: capacity unknown ({reason})");
    }
    print_findings(&findings);
    Ok(ExitCode::Ok)
}

// ------------------------------------------------------------------- cpu

const CPU_METRICS: &[&str] = &[
    "cpu.usage_pct",
    "cpu.logical_count",
    "cpu.load_1m",
    "cpu.load_5m",
    "cpu.load_15m",
];

pub fn run_cpu(json: bool, args: &CpuArgs) -> AppResult<ExitCode> {
    let (db, cfg, _dirs) = open_readonly()?;
    let now = now_ms();
    let interval_s = interval_seconds(&cfg, Category::System);

    let metrics = latest_metrics(&db, CPU_METRICS, interval_s, now).map_err(storage_failure)?;

    let mut stats = serde_json::Map::new();
    let mut since_seconds = None;
    if let Some(d) = args.since {
        since_seconds = Some(d.as_secs());
        let since_ms = now - d.as_millis() as i64;
        for m in [
            "cpu.usage_pct",
            "cpu.load_1m",
            "cpu.load_5m",
            "cpu.load_15m",
        ] {
            if let Some(s) = db
                .sample_stats(m, Some("host"), since_ms)
                .map_err(storage_failure)?
            {
                stats.insert(
                    m.to_string(),
                    serde_json::to_value(stats_entry(m, "host".to_string(), &s))
                        .unwrap_or(serde_json::Value::Null),
                );
            }
        }
    }

    let data = serde_json::json!({
        "since_seconds": since_seconds,
        "metrics": metrics,
        "stats": stats,
    });

    let findings = diagnostics::evaluate(&db, &cfg, now)
        .into_iter()
        .filter(|f| {
            matches!(
                f.code.as_str(),
                "CPU_SUSTAINED_HIGH" | "DATA_STALE" | "COLLECTION_FAILED"
            )
        })
        .collect::<Vec<_>>();

    if json {
        return emit(json, &cfg, data, &findings, |_| {});
    }
    for m in &metrics {
        let val = m
            .value
            .map(|v| format!("{v:.1}"))
            .unwrap_or_else(|| "n/a".to_string());
        println!(
            "  {:<16} {:>10} {}  ({}, {})",
            m.metric,
            val,
            m.unit.as_deref().unwrap_or(""),
            serde_json::to_value(m.freshness)
                .ok()
                .and_then(|x| x.as_str().map(str::to_string))
                .unwrap_or_default(),
            m.availability
        );
    }
    if let Some(d) = args.since {
        println!(
            "stats since {}s (sample mean, not time-weighted):",
            d.as_secs()
        );
        for (k, v) in &stats {
            println!("  {k}: {}", serde_json::to_string(v).unwrap_or_default());
        }
    }
    print_findings(&findings);
    Ok(ExitCode::Ok)
}

// --------------------------------------------------------------- memory

const MEMORY_METRICS: &[&str] = &[
    "memory.total_bytes",
    "memory.available_bytes",
    "memory.swap_total_bytes",
    "memory.swap_available_bytes",
    "memory.used_pct",
    "memory.pressure_avg10",
];

pub fn run_memory(json: bool, args: &MemoryArgs) -> AppResult<ExitCode> {
    let (db, cfg, _dirs) = open_readonly()?;
    let now = now_ms();
    let interval_s = interval_seconds(&cfg, Category::System);

    let metrics = latest_metrics(&db, MEMORY_METRICS, interval_s, now).map_err(storage_failure)?;

    let mut stats = serde_json::Map::new();
    let mut since_seconds = None;
    if let Some(d) = args.since {
        since_seconds = Some(d.as_secs());
        let since_ms = now - d.as_millis() as i64;
        for m in ["memory.available_bytes", "memory.used_pct"] {
            if let Some(s) = db
                .sample_stats(m, Some("host"), since_ms)
                .map_err(storage_failure)?
            {
                stats.insert(
                    m.to_string(),
                    serde_json::to_value(stats_entry(m, "host".to_string(), &s))
                        .unwrap_or(serde_json::Value::Null),
                );
            }
        }
    }

    let data = serde_json::json!({
        "since_seconds": since_seconds,
        "metrics": metrics,
        "stats": stats,
    });

    let findings = diagnostics::evaluate(&db, &cfg, now)
        .into_iter()
        .filter(|f| {
            matches!(
                f.code.as_str(),
                "MEMORY_LOW" | "DATA_STALE" | "COLLECTION_FAILED"
            )
        })
        .collect::<Vec<_>>();

    if json {
        return emit(json, &cfg, data, &findings, |_| {});
    }
    for m in &metrics {
        let val = m
            .value
            .map(|v| {
                if m.unit.as_deref() == Some("bytes") {
                    format!("{:.1} GiB", v / (1024.0 * 1024.0 * 1024.0))
                } else {
                    format!("{v:.1}")
                }
            })
            .unwrap_or_else(|| "n/a".to_string());
        println!(
            "  {:<24} {:>10} {}  ({}, {})",
            m.metric,
            val,
            m.unit.as_deref().unwrap_or(""),
            serde_json::to_value(m.freshness)
                .ok()
                .and_then(|x| x.as_str().map(str::to_string))
                .unwrap_or_default(),
            m.availability
        );
    }
    if let Some(d) = args.since {
        println!(
            "stats since {}s (sample mean, not time-weighted):",
            d.as_secs()
        );
        for (k, v) in &stats {
            println!("  {k}: {}", serde_json::to_string(v).unwrap_or_default());
        }
    }
    print_findings(&findings);
    Ok(ExitCode::Ok)
}

// ------------------------------------------------------------- processes

#[derive(Serialize)]
struct ProcessView {
    pid: i64,
    process_name: Option<String>,
    executable_path: Option<String>,
    working_directory: Option<String>,
    parent_pid: Option<i64>,
    process_started_at: Option<i64>,
    /// Age at observation time; `None` when start time is unknown.
    process_age_ms: Option<i64>,
    cpu_usage: Option<f64>,
    memory_bytes: Option<i64>,
    observed_at: i64,
    availability: &'static str,
    freshness: Freshness,
}

fn process_view(p: &ProcessRow, obs: &ObservationRow, interval_s: u64, now: i64) -> ProcessView {
    ProcessView {
        pid: p.pid,
        process_name: p.process_name.clone(),
        executable_path: p.executable_path.clone(),
        working_directory: p.working_directory.clone(),
        parent_pid: p.parent_pid,
        process_started_at: p.process_started_at,
        process_age_ms: p.process_started_at.map(|t| obs.finished_at - t),
        cpu_usage: p.cpu_usage,
        memory_bytes: p.memory_bytes,
        observed_at: obs.finished_at,
        availability: "available",
        freshness: classify(Some(obs.finished_at), interval_s, now),
    }
}

pub fn run_processes(json: bool, args: &ProcessesArgs) -> AppResult<ExitCode> {
    let (db, cfg, _dirs) = open_readonly()?;
    let now = now_ms();
    let interval_s = interval_seconds(&cfg, Category::Runtime);

    let obs = db
        .latest_data_observation(Category::Runtime, "local")
        .map_err(storage_failure)?;
    let mut rows: Vec<ProcessView> = match &obs {
        Some(o) => db
            .process_snapshots(&o.observation_id)
            .map_err(storage_failure)?
            .iter()
            .map(|p| process_view(p, o, interval_s, now))
            .collect(),
        None => Vec::new(),
    };

    if let Some(pid) = args.pid {
        rows.retain(|p| p.pid == pid as i64);
    }
    // Sort: requested key desc, missing values last; ties by pid.
    let by_cpu = args.sort.as_deref() != Some("memory");
    rows.sort_by(|a, b| {
        let (av, bv) = if by_cpu {
            (a.cpu_usage, b.cpu_usage)
        } else {
            (
                a.memory_bytes.map(|v| v as f64),
                b.memory_bytes.map(|v| v as f64),
            )
        };
        bv.partial_cmp(&av)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.pid.cmp(&b.pid))
    });
    let limit = args.top.unwrap_or(usize::MAX);
    rows.truncate(limit);

    let data = serde_json::json!({
        "observation_id": obs.as_ref().map(|o| o.observation_id.as_str()),
        "processes": rows,
    });

    let findings = diagnostics::evaluate(&db, &cfg, now)
        .into_iter()
        .filter(|f| matches!(f.code.as_str(), "DATA_STALE" | "COLLECTION_FAILED"))
        .collect::<Vec<_>>();

    if json {
        return emit(json, &cfg, data, &findings, |_| {});
    }
    println!(
        "processes (observation {})",
        obs.as_ref()
            .map(|o| o.observation_id.as_str())
            .unwrap_or("none")
    );
    if rows.is_empty() {
        println!("  (no process data — run: res refresh runtime)");
    }
    for p in &rows {
        let name = p.process_name.as_deref().unwrap_or("?");
        let cpu = p
            .cpu_usage
            .map(|v| format!("{v:.1}%"))
            .unwrap_or_else(|| "n/a".to_string());
        let mem = p
            .memory_bytes
            .map(|b| format!("{:.1} MiB", b as f64 / (1024.0 * 1024.0)))
            .unwrap_or_else(|| "n/a".to_string());
        println!(
            "  {:>7} {:<20} cpu {:>7}  mem {:>9}  {}",
            p.pid,
            name,
            cpu,
            mem,
            serde_json::to_value(p.freshness)
                .ok()
                .and_then(|x| x.as_str().map(str::to_string))
                .unwrap_or_default(),
        );
    }
    print_findings(&findings);
    Ok(ExitCode::Ok)
}

// ------------------------------------------------------------------ ports

#[derive(Serialize)]
struct PortView {
    protocol: String,
    local_address: String,
    local_port: i64,
    socket_state: String,
    pid: Option<i64>,
    process_name: Option<String>,
    executable_path: Option<String>,
    process_started_at: Option<i64>,
    observed_at: i64,
    freshness: Freshness,
}

pub fn run_ports(json: bool, args: &PortsArgs) -> AppResult<ExitCode> {
    let (db, cfg, _dirs) = open_readonly()?;
    let now = now_ms();
    let interval_s = interval_seconds(&cfg, Category::Runtime);

    let obs = db
        .latest_data_observation(Category::Runtime, "local")
        .map_err(storage_failure)?;
    let (ports, procs): (Vec<PortRow>, Vec<ProcessRow>) = match &obs {
        Some(o) => (
            db.port_snapshots(&o.observation_id)
                .map_err(storage_failure)?,
            db.process_snapshots(&o.observation_id)
                .map_err(storage_failure)?,
        ),
        None => (Vec::new(), Vec::new()),
    };
    let by_pid: std::collections::HashMap<i64, &ProcessRow> =
        procs.iter().map(|p| (p.pid, p)).collect();

    let mut rows: Vec<PortView> = ports
        .iter()
        .filter(|p| args.port.is_none_or(|want| p.local_port == want as i64))
        .map(|p| {
            let owner = p.pid.and_then(|pid| by_pid.get(&pid).copied());
            PortView {
                protocol: p.protocol.clone(),
                local_address: p.local_address.clone(),
                local_port: p.local_port,
                socket_state: p.socket_state.clone(),
                pid: p.pid,
                process_name: owner.and_then(|o| o.process_name.clone()),
                executable_path: owner.and_then(|o| o.executable_path.clone()),
                process_started_at: p
                    .process_started_at
                    .or_else(|| owner.and_then(|o| o.process_started_at)),
                observed_at: obs.as_ref().map(|o| o.finished_at).unwrap_or(0),
                freshness: classify(obs.as_ref().map(|o| o.finished_at), interval_s, now),
            }
        })
        .collect();
    rows.sort_by(|a, b| {
        a.local_port
            .cmp(&b.local_port)
            .then(a.protocol.cmp(&b.protocol))
            .then(a.local_address.cmp(&b.local_address))
    });

    // PORT_IN_USE: only meaningful for an explicitly queried port —
    // occupancy alone is a fact, not a conflict (REQ-RUN-03, REQ-DIA-03).
    let mut findings = diagnostics::evaluate(&db, &cfg, now)
        .into_iter()
        .filter(|f| matches!(f.code.as_str(), "DATA_STALE" | "COLLECTION_FAILED"))
        .collect::<Vec<_>>();
    if let Some(port) = args.port
        && !rows.is_empty()
        && let Some(o) = &obs
    {
        findings.push(Finding {
            code: "PORT_IN_USE".to_string(),
            severity: diagnostics::Severity::Info,
            target: format!("{port}").to_string(),
            observed_at: o.finished_at,
            freshness: classify(Some(o.finished_at), interval_s, now),
            evidence: serde_json::json!({
                "port": port,
                "sockets": rows.iter().map(|r| serde_json::json!({
                    "protocol": r.protocol, "local_address": r.local_address,
                    "socket_state": r.socket_state, "pid": r.pid,
                })).collect::<Vec<_>>(),
            }),
            message: format!("port {port} is in use"),
            cli: Some(format!("res ports --port {port}")),
        });
    }

    let data = serde_json::json!({
        "observation_id": obs.as_ref().map(|o| o.observation_id.as_str()),
        "ports": rows,
    });

    if json {
        return emit(json, &cfg, data, &findings, |_| {});
    }
    println!(
        "ports (observation {})",
        obs.as_ref()
            .map(|o| o.observation_id.as_str())
            .unwrap_or("none")
    );
    if rows.is_empty() {
        println!("  (no matching port data — run: res refresh runtime)");
    }
    for p in &rows {
        let owner = match (p.pid, p.process_name.as_deref()) {
            (Some(pid), Some(name)) => format!("pid {pid} ({name})"),
            (Some(pid), None) => format!("pid {pid}"),
            _ => "owner unknown".to_string(),
        };
        println!(
            "  {}/{} {}  {}  {}",
            p.local_port,
            p.protocol.to_uppercase(),
            p.socket_state,
            p.local_address,
            owner,
        );
    }
    print_findings(&findings);
    Ok(ExitCode::Ok)
}

// ------------------------------------------------------------------- ssh

#[derive(Serialize)]
struct SshHostView {
    host: String,
    /// REQ-CON-05 status class, or "never" when no probe exists yet.
    status: String,
    probe_kind: Option<String>,
    duration_ms: Option<i64>,
    consecutive_failures: i64,
    next_probe_at: Option<i64>,
    observed_at: Option<i64>,
    freshness: Freshness,
}

pub fn run_ssh(json: bool, args: &SshArgs) -> AppResult<ExitCode> {
    let (db, cfg, _dirs) = open_readonly()?;
    let now = now_ms();
    let interval_s = interval_seconds(&cfg, Category::Connectivity);

    // Configured hosts only — `~/.ssh/config` is never enumerated
    // (REQ-CON-01). Duplicate aliases collapse to one row.
    let mut seen = std::collections::HashSet::new();
    let mut hosts: Vec<SshHostView> = Vec::new();
    for h in &cfg.ssh.hosts {
        if !seen.insert(h.host.clone()) {
            continue;
        }
        if let Some(q) = &args.host
            && h.host != *q
        {
            continue;
        }
        let obs = db
            .latest_data_observation(Category::Connectivity, &h.host)
            .map_err(storage_failure)?;
        let row = obs.as_ref().and_then(|o| {
            db.connectivity_results(&o.observation_id)
                .ok()?
                .into_iter()
                .find(|r| r.target_key == h.host)
                .or_else(|| {
                    db.connectivity_results(&o.observation_id)
                        .ok()?
                        .into_iter()
                        .next()
                })
        });
        let observed_at = obs.as_ref().map(|o| o.finished_at);
        hosts.push(SshHostView {
            host: h.host.clone(),
            status: row
                .as_ref()
                .map(|r| r.status.clone())
                .unwrap_or_else(|| "never".to_string()),
            probe_kind: row.as_ref().map(|r| r.probe_kind.clone()),
            duration_ms: row.as_ref().and_then(|r| r.duration_ms),
            consecutive_failures: row.as_ref().map(|r| r.consecutive_failures).unwrap_or(0),
            next_probe_at: row.as_ref().and_then(|r| r.next_probe_at),
            observed_at,
            freshness: classify(observed_at, interval_s, now),
        });
    }

    let data = serde_json::json!({
        "hosts": hosts,
        "hosts_configured": cfg.ssh.hosts.len(),
    });

    let findings = diagnostics::evaluate(&db, &cfg, now)
        .into_iter()
        .filter(|f| {
            matches!(
                f.code.as_str(),
                "SSH_UNREACHABLE" | "SSH_AUTH_FAILED" | "DATA_STALE" | "COLLECTION_FAILED"
            )
        })
        .collect::<Vec<_>>();

    if json {
        return emit(json, &cfg, data, &findings, |_| {});
    }
    println!("ssh hosts ({} configured)", cfg.ssh.hosts.len());
    if hosts.is_empty() {
        println!("  (no matching hosts — configure [[ssh.hosts]] in config.toml)");
    }
    for h in &hosts {
        let dur = h
            .duration_ms
            .map(|d| format!("{d}ms"))
            .unwrap_or_else(|| "-".to_string());
        let next = h
            .next_probe_at
            .map(|t| format!("{t}"))
            .unwrap_or_else(|| "-".to_string());
        println!(
            "  {:<24} {:<20} {:>7}  failures={} next_probe_at={} ({})",
            h.host,
            h.status,
            dur,
            h.consecutive_failures,
            next,
            serde_json::to_value(h.freshness)
                .ok()
                .and_then(|x| x.as_str().map(str::to_string))
                .unwrap_or_default(),
        );
    }
    print_findings(&findings);
    Ok(ExitCode::Ok)
}

// --------------------------------------------------------------- network

#[derive(Serialize)]
struct IfaceView {
    ifname: String,
    link_state: Option<String>,
    if_kind: Option<String>,
    rx_bytes: Option<i64>,
    tx_bytes: Option<i64>,
    observed_at: i64,
    freshness: Freshness,
}

#[derive(Serialize)]
struct IfaceStats {
    ifname: String,
    rx_delta_bytes: Option<f64>,
    tx_delta_bytes: Option<f64>,
    first_at: Option<i64>,
    last_at: Option<i64>,
    sample_count: u64,
}

/// Counter deltas treat a decrease as a reset/gap -> unavailable,
/// never a negative transfer (REQ-RUN-04).
fn counter_delta(s: &SampleStats) -> Option<f64> {
    let d = s.delta()?;
    (d >= 0.0).then_some(d)
}

pub fn run_network(json: bool, args: &NetworkArgs) -> AppResult<ExitCode> {
    let (db, cfg, _dirs) = open_readonly()?;
    let now = now_ms();
    let interval_s = interval_seconds(&cfg, Category::Runtime);

    let obs = db
        .latest_data_observation(Category::Runtime, "local")
        .map_err(storage_failure)?;
    let ifaces: Vec<IfaceView> = match &obs {
        Some(o) => db
            .interface_snapshots(&o.observation_id)
            .map_err(storage_failure)?
            .iter()
            .map(|i| IfaceView {
                ifname: i.ifname.clone(),
                link_state: i.link_state.clone(),
                if_kind: i.if_kind.clone(),
                rx_bytes: i.rx_bytes,
                tx_bytes: i.tx_bytes,
                observed_at: o.finished_at,
                freshness: classify(Some(o.finished_at), interval_s, now),
            })
            .collect(),
        None => Vec::new(),
    };

    let mut stats: Vec<IfaceStats> = Vec::new();
    let mut since_seconds = None;
    if let Some(d) = args.since {
        since_seconds = Some(d.as_secs());
        let since_ms = now - d.as_millis() as i64;
        for metric in ["network.rx_bytes", "network.tx_bytes"] {
            let is_rx = metric.ends_with("rx_bytes");
            for (ifname, s) in db
                .sample_stats_by_resource(metric, since_ms)
                .map_err(storage_failure)?
            {
                let delta = counter_delta(&s);
                match stats.iter_mut().find(|e| e.ifname == ifname) {
                    Some(e) => {
                        if is_rx {
                            e.rx_delta_bytes = delta;
                        } else {
                            e.tx_delta_bytes = delta;
                        }
                        e.sample_count = e.sample_count.max(s.count);
                        e.first_at = Some(e.first_at.map_or(s.first_at.unwrap_or(i64::MAX), |f| {
                            f.min(s.first_at.unwrap_or(i64::MAX))
                        }));
                        e.last_at = Some(e.last_at.map_or(s.last_at.unwrap_or(i64::MIN), |l| {
                            l.max(s.last_at.unwrap_or(i64::MIN))
                        }));
                    }
                    None => stats.push(IfaceStats {
                        ifname,
                        rx_delta_bytes: if is_rx { delta } else { None },
                        tx_delta_bytes: if is_rx { None } else { delta },
                        first_at: s.first_at,
                        last_at: s.last_at,
                        sample_count: s.count,
                    }),
                }
            }
        }
        stats.sort_by(|a, b| a.ifname.cmp(&b.ifname));
    }

    let data = serde_json::json!({
        "since_seconds": since_seconds,
        "interfaces": ifaces,
        "transfer_stats": stats,
        "note": "per-interface counters are never summed across interfaces",
    });

    let findings = diagnostics::evaluate(&db, &cfg, now)
        .into_iter()
        .filter(|f| matches!(f.code.as_str(), "DATA_STALE" | "COLLECTION_FAILED"))
        .collect::<Vec<_>>();

    if json {
        return emit(json, &cfg, data, &findings, |_| {});
    }
    println!(
        "interfaces (observation {})",
        obs.as_ref()
            .map(|o| o.observation_id.as_str())
            .unwrap_or("none")
    );
    if ifaces.is_empty() {
        println!("  (no interface data — run: res refresh runtime)");
    }
    for i in &ifaces {
        let rx = i
            .rx_bytes
            .map(|b| format!("{:.2} GiB", b as f64 / (1024.0 * 1024.0 * 1024.0)))
            .unwrap_or_else(|| "n/a".to_string());
        let tx = i
            .tx_bytes
            .map(|b| format!("{:.2} GiB", b as f64 / (1024.0 * 1024.0 * 1024.0)))
            .unwrap_or_else(|| "n/a".to_string());
        println!(
            "  {:<16} {:<8} rx {:>9}  tx {:>9}  {}",
            i.ifname,
            i.link_state.as_deref().unwrap_or("?"),
            rx,
            tx,
            serde_json::to_value(i.freshness)
                .ok()
                .and_then(|x| x.as_str().map(str::to_string))
                .unwrap_or_default(),
        );
    }
    if let Some(d) = args.since {
        println!(
            "\ntransfer deltas since {}s (counter resets -> n/a):",
            d.as_secs()
        );
        for s in &stats {
            println!(
                "  {:<16} rx_delta={:?} tx_delta={:?} n={}",
                s.ifname,
                s.rx_delta_bytes
                    .map(|v| format!("{:.1} MiB", v / (1024.0 * 1024.0))),
                s.tx_delta_bytes
                    .map(|v| format!("{:.1} MiB", v / (1024.0 * 1024.0))),
                s.sample_count,
            );
        }
    }
    print_findings(&findings);
    Ok(ExitCode::Ok)
}
