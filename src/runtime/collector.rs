//! Runtime Collector: process/port/NIC observation (spec §4.4).
//!
//! Contract: `docs/specs/runtime-collector.md` (REQ-RUN-01..04,
//! REQ-COL-02). Measures outside any DB transaction; commits via the
//! collector framework's `commit_batch`. Per-process `cpu_usage` is the
//! interval percentage derived from cumulative `cpu_time_ms` counters
//! against the previous data observation — the first observation has
//! no baseline and stores `None`, never zero (REQ-DATA-13).
//! Command lines and environment variables are never collected
//! (REQ-SEC-02).

use std::collections::HashMap;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use super::{RuntimeSnapshot, apply_cpu_usage, probe};
use crate::collector::{ObserveContext, ObserveError};
use crate::paths::resolve_dirs;
use crate::storage::{
    Category, Db, InterfaceEntry, Observation, ObservationBatch, Outcome, PortEntry, Sample,
};

const SCOPE: &str = "local";

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Previous data observation's process rows + its finish time, used as
/// the CPU-interval baseline. Best-effort: a missing DB means "no
/// baseline", not an error.
fn previous_processes() -> Option<(Vec<crate::storage::ProcessRow>, i64)> {
    let db = Db::open_query(&resolve_dirs().db_path()).ok()?;
    let obs = db
        .latest_data_observation(Category::Runtime, SCOPE)
        .ok()??;
    let rows = db.process_snapshots(&obs.observation_id).ok()?;
    Some((rows, obs.finished_at))
}

/// Backfill `process_started_at` on port rows from the process table
/// (PID-reuse disambiguation, spec §11.6).
fn backfill_port_owners(ports: &mut [PortEntry], processes: &[crate::storage::ProcessEntry]) {
    let map: HashMap<i64, Option<i64>> = processes
        .iter()
        .map(|p| (p.pid, p.process_started_at))
        .collect();
    for p in ports.iter_mut() {
        if p.process_started_at.is_none()
            && let Some(pid) = p.pid
        {
            p.process_started_at = map.get(&pid).copied().flatten();
        }
    }
}

/// Build the observation batch for one runtime probe.
pub fn build_batch(snap: &RuntimeSnapshot, started_at: i64, finished_at: i64) -> ObservationBatch {
    let processes = snap.processes.clone();
    let mut ports = snap.ports.clone();
    backfill_port_owners(&mut ports, &processes);

    let mut samples = Vec::new();
    for i in &snap.interfaces {
        for (metric, val) in [
            ("network.rx_bytes", i.rx_bytes),
            ("network.tx_bytes", i.tx_bytes),
        ] {
            if let Some(v) = val {
                samples.push(Sample {
                    metric: metric.to_string(),
                    resource_key: i.ifname.clone(),
                    observed_at: finished_at,
                    value: Some(v as f64),
                    unit: Some("bytes".to_string()),
                    quality: Some("exact".to_string()),
                });
            }
        }
    }

    let interfaces: Vec<InterfaceEntry> = snap
        .interfaces
        .iter()
        .map(|i| InterfaceEntry {
            ifname: i.ifname.clone(),
            link_state: i.link_state.clone(),
            if_kind: i.if_kind.clone(),
            rx_bytes: i.rx_bytes.map(|v| v.min(i64::MAX as u64) as i64),
            tx_bytes: i.tx_bytes.map(|v| v.min(i64::MAX as u64) as i64),
        })
        .collect();

    let partial = snap.process_error.is_some()
        || snap.port_error.is_some()
        || snap.net_error.is_some()
        || snap.processes.is_empty()
        || snap.ports.is_empty()
        || snap.interfaces.is_empty();

    ObservationBatch {
        observation: Observation {
            observation_id: uuid::Uuid::new_v4().to_string(),
            category: Category::Runtime,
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
        processes,
        ports,
        interfaces,
        ..Default::default()
    }
}

/// `Collector::observe` implementation for the `runtime` category.
pub fn observe_runtime(
    ctx: &ObserveContext<'_>,
    _db: &Db,
) -> Result<Vec<ObservationBatch>, ObserveError> {
    let started = now_ms();
    let mut snap = probe(ctx.deadline);

    if !snap.has_data() {
        return Err(ObserveError(format!(
            "runtime probe failed: {}",
            [
                snap.process_error.as_deref(),
                snap.port_error.as_deref(),
                snap.net_error.as_deref()
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("; ")
        )));
    }

    let finished = now_ms();
    // Interval CPU% needs the previous snapshot's cumulative counters.
    if let Some((prev_rows, prev_finished)) = previous_processes() {
        apply_cpu_usage(&mut snap.processes, &prev_rows, prev_finished, finished);
    }

    let mut batch = build_batch(&snap, started, finished);
    // Preserve deadline pressure as partial, not failure.
    if Instant::now() >= ctx.deadline && batch.observation.outcome == Outcome::Success {
        batch.observation.outcome = Outcome::Partial;
        batch.observation.error_code = Some("deadline_exceeded".to_string());
    }
    Ok(vec![batch])
}
