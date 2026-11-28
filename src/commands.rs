//! Read commands: `status`, `disk`, `cpu`, `memory` (spec §5.2).
//!
//! Contract: `docs/specs/read-queries.md`. These commands are pure reads
//! (REQ-CLI-01): they open a query connection (`query_only=ON`), never
//! create/migrate the DB, never measure, and report stored data with its
//! own observed_at/freshness — stale data is shown as stale, never
//! refreshed silently (REQ-COL-02).

use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::cli::{CpuArgs, DiskArgs, MemoryArgs};
use crate::config::Config;
use crate::diagnostics::{self, Finding};
use crate::freshness::classify;
use crate::output::{AppResult, Envelope, EnvironmentInfo, ExitCode, Failure};
use crate::paths::{self, ResDirs};
use crate::storage::{
    Category, Db, Freshness, ObservationRow, SamplePoint, SampleStats, StorageError, StorageResult,
    VolumeRow,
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
        let st = states
            .iter()
            .find(|s| s.category == cat && s.scope_key == "local");
        categories.push(CategoryStatus {
            category: cat.as_str().to_string(),
            scope_key: "local".to_string(),
            freshness: classify(st.and_then(|s| s.last_success_at), interval_s, now),
            last_outcome: st
                .and_then(|s| s.last_outcome)
                .map(|o| o.as_str().to_string())
                .unwrap_or_else(|| "never".to_string()),
            last_attempt_at: st.and_then(|s| s.last_attempt_at),
            last_success_at: st.and_then(|s| s.last_success_at),
            next_due_at: st.and_then(|s| s.next_due_at),
        });
    }
    let findings = diagnostics::evaluate(&db, &cfg, now);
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
    let limit = args.top.unwrap_or(usize::MAX);
    let shown: Vec<&VolumeView> = filtered.into_iter().take(limit).collect();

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

    let data = serde_json::json!({
        "since_seconds": since_seconds,
        "aggregation": "arithmetic_mean_of_samples",
        "volumes": shown,
        "history": history,
    });

    let findings = diagnostics::evaluate(&db, &cfg, now)
        .into_iter()
        .filter(|f| f.code.starts_with("DISK_"))
        .collect::<Vec<_>>();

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
