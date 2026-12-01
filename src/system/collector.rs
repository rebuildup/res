//! System Collector: disk/CPU/memory observation (spec §4.3).
//!
//! Contract: `docs/specs/system-collector.md` (REQ-SYS-01..04, REQ-COL-02).
//! Measures outside any DB transaction; commits via the collector
//! framework's `commit_batch`. CPU utilization is derived from cumulative
//! OS counters — the previous counters are read back from stored samples,
//! so each scheduled process computes the delta without sleeping
//! (REQ-SYS-02). First run has no previous counters: usage is recorded as
//! unavailable, never zero.

use std::time::{Instant, SystemTime, UNIX_EPOCH};

use super::{CpuCounters, SystemSnapshot, cpu_usage_pct, probe};
use crate::collector::{ObserveContext, ObserveError};
use crate::paths::resolve_dirs;
use crate::storage::{Category, Db, Observation, ObservationBatch, Outcome, Sample, VolumeEntry};

const SCOPE: &str = "local";
const HOST: &str = "host";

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

/// Latest stored value of a numeric sample, if any.
fn latest_value(db: Option<&Db>, metric: &str) -> Option<f64> {
    db?.samples_since(metric, Some(HOST), 0, 1)
        .ok()?
        .into_iter()
        .next()?
        .value
}

/// Read the previous CPU counters committed by the last successful run.
/// Best-effort: a missing/corrupt DB simply means "no previous reading".
fn previous_counters() -> Option<CpuCounters> {
    let db = Db::open_query(&resolve_dirs().db_path()).ok()?;
    let total = latest_value(Some(&db), "cpu.counter.total")? as u64;
    let idle = latest_value(Some(&db), "cpu.counter.idle")? as u64;
    Some(CpuCounters { total, idle })
}

/// Build the observation batch for one system probe.
pub fn build_batch(
    snap: &SystemSnapshot,
    started_at: i64,
    finished_at: i64,
    prev: Option<CpuCounters>,
) -> ObservationBatch {
    let mut samples = Vec::new();

    // --- CPU ---
    let usage = match (&snap.cpu, prev) {
        (Some(cpu), Some(p)) => cpu_usage_pct(&p, &cpu.counters),
        _ => None,
    };
    push_sample(
        &mut samples,
        "cpu.usage_pct",
        HOST,
        usage,
        "percent",
        finished_at,
    );
    push_sample(
        &mut samples,
        "cpu.logical_count",
        HOST,
        snap.cpu
            .as_ref()
            .and_then(|c| c.logical_count)
            .map(|v| v as f64),
        "count",
        finished_at,
    );
    push_sample(
        &mut samples,
        "cpu.load_1m",
        HOST,
        snap.cpu.as_ref().and_then(|c| c.load_1m),
        "load",
        finished_at,
    );
    push_sample(
        &mut samples,
        "cpu.load_5m",
        HOST,
        snap.cpu.as_ref().and_then(|c| c.load_5m),
        "load",
        finished_at,
    );
    push_sample(
        &mut samples,
        "cpu.load_15m",
        HOST,
        snap.cpu.as_ref().and_then(|c| c.load_15m),
        "load",
        finished_at,
    );
    if let Some(cpu) = &snap.cpu {
        push_sample(
            &mut samples,
            "cpu.counter.total",
            HOST,
            Some(cpu.counters.total as f64),
            "ticks",
            finished_at,
        );
        push_sample(
            &mut samples,
            "cpu.counter.idle",
            HOST,
            Some(cpu.counters.idle as f64),
            "ticks",
            finished_at,
        );
    }

    // --- Memory ---
    let mem = snap.memory.as_ref();
    let used_pct = mem.and_then(|m| match (m.total_bytes, m.available_bytes) {
        (Some(t), Some(a)) if t > 0 => Some((t - a.min(t)) as f64 / t as f64 * 100.0),
        _ => None,
    });
    push_sample(
        &mut samples,
        "memory.total_bytes",
        HOST,
        mem.and_then(|m| m.total_bytes).map(|v| v as f64),
        "bytes",
        finished_at,
    );
    push_sample(
        &mut samples,
        "memory.available_bytes",
        HOST,
        mem.and_then(|m| m.available_bytes).map(|v| v as f64),
        "bytes",
        finished_at,
    );
    push_sample(
        &mut samples,
        "memory.swap_total_bytes",
        HOST,
        mem.and_then(|m| m.swap_total_bytes).map(|v| v as f64),
        "bytes",
        finished_at,
    );
    push_sample(
        &mut samples,
        "memory.swap_available_bytes",
        HOST,
        mem.and_then(|m| m.swap_available_bytes).map(|v| v as f64),
        "bytes",
        finished_at,
    );
    push_sample(
        &mut samples,
        "memory.used_pct",
        HOST,
        used_pct,
        "percent",
        finished_at,
    );
    push_sample(
        &mut samples,
        "memory.pressure_avg10",
        HOST,
        mem.and_then(|m| m.pressure_avg10),
        "percent",
        finished_at,
    );
    push_sample(
        &mut samples,
        "memory.reclaimable_bytes",
        HOST,
        mem.and_then(|m| m.reclaimable_bytes).map(|v| v as f64),
        "bytes",
        finished_at,
    );

    // --- Volumes (REQ-SYS-01) ---
    let volumes: Vec<VolumeEntry> = snap.volumes.clone();
    for v in &volumes {
        for (metric, val) in [
            ("storage.total_bytes", v.total_bytes),
            ("storage.available_bytes", v.available_bytes),
            ("storage.used_bytes", v.used_bytes),
        ] {
            push_sample(
                &mut samples,
                metric,
                &v.mount_point,
                val.map(|x| x as f64),
                "bytes",
                finished_at,
            );
        }
    }

    let partial = snap.cpu.is_none()
        || snap.memory.is_none()
        || !snap.volume_errors.is_empty()
        || volumes.is_empty();

    ObservationBatch {
        observation: Observation {
            observation_id: uuid::Uuid::new_v4().to_string(),
            category: Category::System,
            scope_key: SCOPE.to_string(),
            started_at,
            finished_at,
            outcome: if partial {
                Outcome::Partial
            } else {
                Outcome::Success
            },
            error_code: partial.then(|| "partial_observation".to_string()),
            duration_ms: finished_at - started_at,
        },
        samples,
        volumes,
        ..Default::default()
    }
}

/// `Collector::observe` implementation for the `system` category.
pub fn observe_system(
    ctx: &ObserveContext<'_>,
    _db: &Db,
) -> Result<Vec<ObservationBatch>, ObserveError> {
    let started = now_ms();
    let snap = probe(ctx.deadline);

    if snap.cpu.is_none() && snap.memory.is_none() && snap.volumes.is_empty() {
        return Err(ObserveError(format!(
            "system probe failed: {}",
            [snap.cpu_error.as_deref(), snap.memory_error.as_deref()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("; ")
        )));
    }

    let prev = previous_counters();
    let finished = now_ms();
    let mut batch = build_batch(&snap, started, finished, prev);
    // Preserve deadline pressure as partial, not failure. Evaluated
    // before the WSL host fetch: that call has its own deadline and
    // must not mark the local measurement as overrun (Issue #102).
    let measurement_overran = Instant::now() >= ctx.deadline;
    if measurement_overran && batch.observation.outcome == Outcome::Success {
        batch.observation.outcome = Outcome::Partial;
        batch.observation.error_code = Some("deadline_exceeded".to_string());
    }

    // WSL→Windows host reference (Issue #102, REQ-WSL-02): fetched here
    // on the collection side under `wsl::HOST_COLLECT_TIMEOUT` and
    // stored with the batch. Read commands replay the stored row and
    // never spawn `res.exe` themselves.
    if crate::paths::is_wsl() {
        let cap = crate::wsl::query_host_capacity();
        batch.wsl_host = crate::wsl::host_capacity_entry(&cap, now_ms());
    }
    Ok(vec![batch])
}
