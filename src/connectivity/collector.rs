//! Connectivity Collector: scheduled SSH reachability probes for
//! explicitly configured hosts (spec §4.6).
//!
//! Contract: `docs/specs/connectivity-collector.md` (REQ-CON-01..07).
//! One observation batch per configured `[[ssh.hosts]]` entry
//! (`scope_key` = `target_key` = host alias). Probe results — including
//! failures — are data, so a completed probe commits `success`; batches
//! are `failed` only when the probe could not run at all (e.g. no `ssh`
//! binary). Backoff state (`consecutive_failures`, `next_probe_at`) lives
//! on the connectivity row; scheduled runs defer in-backoff hosts as
//! `not_checked` while manual `res refresh connectivity` always probes
//! (explicit re-check, REQ-CON-06).

use std::collections::HashSet;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::probe;
use super::{PROBE_KIND, STATUS_NOT_CHECKED, STATUS_REACHABLE, next_probe_delay_ms};
use crate::collector::{ObserveContext, ObserveError, Trigger};
use crate::storage::{
    Category, ConnectivityResult, Db, Observation, ObservationBatch, Outcome, Sample,
};

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Previous probe row for one host scope (latest *data* observation).
fn previous_result(db: &Db, scope: &str) -> Option<ConnectivityResult> {
    let obs = db
        .latest_data_observation(Category::Connectivity, scope)
        .ok()??;
    let rows = db.connectivity_results(&obs.observation_id).ok()?;
    // One row per host scope; fall back to the first row for scopes
    // recorded before per-host target keys existed.
    if let Some(r) = rows.iter().find(|r| r.target_key == scope) {
        return Some(r.clone());
    }
    rows.first().cloned()
}

fn batch_for(
    scope: &str,
    started_at: i64,
    finished_at: i64,
    outcome: Outcome,
    error_code: Option<&str>,
    connectivity: Vec<ConnectivityResult>,
    samples: Vec<Sample>,
) -> ObservationBatch {
    ObservationBatch {
        observation: Observation {
            observation_id: uuid::Uuid::new_v4().to_string(),
            category: Category::Connectivity,
            scope_key: scope.to_string(),
            started_at,
            finished_at,
            outcome,
            error_code: error_code.map(str::to_string),
            duration_ms: finished_at - started_at,
        },
        samples,
        connectivity,
        ..Default::default()
    }
}

fn result_row(
    host: &str,
    status: &str,
    duration_ms: Option<i64>,
    error_code: Option<String>,
    consecutive_failures: i64,
    next_probe_at: Option<i64>,
) -> ConnectivityResult {
    ConnectivityResult {
        target_key: host.to_string(),
        probe_kind: PROBE_KIND.to_string(),
        status: status.to_string(),
        duration_ms,
        error_code,
        consecutive_failures,
        next_probe_at,
    }
}

fn push_host_count(samples: &mut Vec<Sample>, n: u64, observed_at: i64) {
    samples.push(Sample {
        metric: "connectivity.hosts.configured".to_string(),
        resource_key: "local".to_string(),
        observed_at,
        value: Some(n as f64),
        unit: Some("count".to_string()),
        quality: Some("exact".to_string()),
    });
}

/// `Collector::observe` implementation for the `connectivity` category.
pub fn observe_connectivity(
    ctx: &ObserveContext<'_>,
    db: &Db,
) -> Result<Vec<ObservationBatch>, ObserveError> {
    let started = ctx.started_at_ms;
    let interval_ms = ctx.config.collection.connectivity.interval_seconds as i64 * 1000;
    let per_host = Duration::from_secs(ctx.config.collection.connectivity.deadline_seconds.max(1));

    // Explicit hosts only; an empty list is a valid empty state (CON-01).
    let mut seen = HashSet::new();
    let hosts: Vec<&crate::config::SshHost> = ctx
        .config
        .ssh
        .hosts
        .iter()
        .filter(|h| seen.insert(h.host.clone()))
        .collect();

    if hosts.is_empty() {
        let finished = now_ms();
        let mut samples = Vec::new();
        push_host_count(&mut samples, 0, finished);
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

    let host_count = hosts.len() as u64;
    let mut batches = Vec::new();
    for host in &hosts {
        let scope = host.host.clone();
        let now = now_ms();
        let prev = previous_result(db, &scope);
        let (prev_failures, prev_next_probe) = prev
            .as_ref()
            .map(|r| (r.consecutive_failures, r.next_probe_at))
            .unwrap_or((0, None));

        // Backoff deferral: scheduled runs skip hosts whose stored
        // next_probe_at is still in the future. Manual refresh is an
        // explicit re-check and always probes (REQ-CON-06).
        let deferred =
            ctx.trigger == Trigger::Scheduled && prev_next_probe.is_some_and(|t| t > now);

        if deferred {
            let finished = now_ms();
            let mut samples = Vec::new();
            push_host_count(&mut samples, host_count, finished);
            batches.push(batch_for(
                &scope,
                started,
                finished,
                Outcome::Success,
                None,
                vec![result_row(
                    &scope,
                    STATUS_NOT_CHECKED,
                    None,
                    None,
                    prev_failures,
                    prev_next_probe,
                )],
                samples,
            ));
            continue;
        }

        // Run deadline exhausted: honest deferral, no probe attempted.
        if Instant::now() >= ctx.deadline {
            let finished = now_ms();
            let mut samples = Vec::new();
            push_host_count(&mut samples, host_count, finished);
            batches.push(batch_for(
                &scope,
                started,
                finished,
                Outcome::Partial,
                Some("deadline_exhausted"),
                vec![result_row(
                    &scope,
                    STATUS_NOT_CHECKED,
                    None,
                    None,
                    prev_failures,
                    prev_next_probe,
                )],
                samples,
            ));
            continue;
        }

        // Per-host probe budget bounded by both the per-host deadline and
        // the remaining run deadline (REQ-CON-04).
        let probe_deadline = (Instant::now() + per_host).min(ctx.deadline);
        let outcome = probe::run(&host.host, &host.probe_command, probe_deadline);
        let finished = now_ms();

        if outcome.spawn_failed {
            // ssh binary missing: environment failure, not host data.
            let mut samples = Vec::new();
            push_host_count(&mut samples, host_count, finished);
            batches.push(batch_for(
                &scope,
                started,
                finished,
                Outcome::Failed,
                outcome.error_code.as_deref(),
                vec![result_row(
                    &scope,
                    outcome.status,
                    Some(outcome.duration_ms),
                    outcome.error_code.clone(),
                    prev_failures,
                    prev_next_probe,
                )],
                samples,
            ));
            continue;
        }

        let reachable = outcome.status == STATUS_REACHABLE;
        let failures = if reachable {
            0
        } else {
            prev_failures.saturating_add(1)
        };
        // REQ-CON-06: reachable -> normal interval; failures -> backoff.
        let delay = if reachable {
            interval_ms
        } else {
            next_probe_delay_ms(outcome.status, failures)
        };
        let next_probe_at = Some(finished + delay);

        let mut samples = Vec::new();
        push_host_count(&mut samples, host_count, finished);
        batches.push(batch_for(
            &scope,
            started,
            finished,
            // A completed probe is a successful observation even when the
            // host is unreachable — the status row carries the result.
            Outcome::Success,
            None,
            vec![result_row(
                &scope,
                outcome.status,
                Some(outcome.duration_ms),
                outcome.error_code.clone(),
                failures,
                next_probe_at,
            )],
            samples,
        ));
    }

    Ok(batches)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collector::ObserveContext;
    use crate::config::{Config, SshConfig, SshHost};
    use crate::storage::Db;

    fn tmpdir() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "res-con-test-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn ctx_for(cfg: &Config, trigger: Trigger) -> ObserveContext<'_> {
        ObserveContext {
            deadline: Instant::now() + Duration::from_secs(60),
            started_at_ms: now_ms(),
            config: cfg,
            trigger,
        }
    }

    fn cfg_with_hosts(hosts: Vec<SshHost>) -> Config {
        Config {
            ssh: SshConfig { hosts },
            ..Config::default()
        }
    }

    #[test]
    fn empty_hosts_is_success_not_failure() {
        let cfg = Config::default();
        let db = Db::open_writer(&tmpdir().join("t.sqlite3")).unwrap();
        let ctx = ctx_for(&cfg, Trigger::Scheduled);
        let batches = observe_connectivity(&ctx, &db).unwrap();
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].observation.scope_key, "local");
        assert_eq!(batches[0].observation.outcome, Outcome::Success);
        assert!(batches[0].connectivity.is_empty());
    }

    #[test]
    fn duplicate_hosts_probe_once() {
        let cfg = cfg_with_hosts(vec![
            SshHost {
                host: "dup".to_string(),
                probe_command: "true".to_string(),
            },
            SshHost {
                host: "dup".to_string(),
                probe_command: "true".to_string(),
            },
        ]);
        let db = Db::open_writer(&tmpdir().join("t.sqlite3")).unwrap();
        let ctx = ctx_for(&cfg, Trigger::Scheduled);
        let batches = observe_connectivity(&ctx, &db).unwrap();
        assert_eq!(batches.len(), 1);
    }

    #[test]
    fn unreachable_host_records_failure_status() {
        // Port 1 on localhost refuses instantly; use it as host via
        // ssh config alias is not possible in tests, so probe a bogus
        // host that fails DNS quickly is environment-dependent — instead
        // verify the batch shape with a host that cannot resolve.
        let cfg = cfg_with_hosts(vec![SshHost {
            host: "nonexistent.invalid".to_string(),
            probe_command: "true".to_string(),
        }]);
        let db = Db::open_writer(&tmpdir().join("t.sqlite3")).unwrap();
        let ctx = ctx_for(&cfg, Trigger::Scheduled);
        let batches = observe_connectivity(&ctx, &db).unwrap();
        assert_eq!(batches.len(), 1);
        let b = &batches[0];
        assert_eq!(b.observation.outcome, Outcome::Success);
        let row = &b.connectivity[0];
        assert_ne!(row.status, STATUS_REACHABLE);
        assert!(row.consecutive_failures >= 1);
        assert!(row.next_probe_at.unwrap() > now_ms());
    }

    #[test]
    fn backoff_defers_scheduled_but_not_manual() {
        let cfg = cfg_with_hosts(vec![SshHost {
            host: "backoff-host".to_string(),
            probe_command: "true".to_string(),
        }]);
        let dir = tmpdir();
        let mut db = Db::open_writer(&dir.join("t.sqlite3")).unwrap();
        // Seed a prior failure with next_probe_at far in the future.
        let now = now_ms();
        db.commit_batch(&ObservationBatch {
            observation: Observation {
                observation_id: "seed".to_string(),
                category: Category::Connectivity,
                scope_key: "backoff-host".to_string(),
                started_at: now - 1000,
                finished_at: now - 500,
                outcome: Outcome::Success,
                error_code: None,
                duration_ms: 500,
            },
            connectivity: vec![result_row(
                "backoff-host",
                "timeout",
                Some(3000),
                None,
                2,
                Some(now + 3_600_000),
            )],
            ..Default::default()
        })
        .unwrap();

        // Scheduled run defers without probing.
        let ctx = ctx_for(&cfg, Trigger::Scheduled);
        let batches = observe_connectivity(&ctx, &db).unwrap();
        assert_eq!(batches[0].connectivity[0].status, STATUS_NOT_CHECKED);
        assert_eq!(batches[0].connectivity[0].consecutive_failures, 2);

        // Manual refresh is an explicit re-check: it probes (the probe
        // itself will fail for this bogus host, resetting nothing yet).
        let ctx = ctx_for(&cfg, Trigger::Manual);
        let batches = observe_connectivity(&ctx, &db).unwrap();
        assert_ne!(batches[0].connectivity[0].status, STATUS_NOT_CHECKED);
    }
}
