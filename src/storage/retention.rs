//! Retention and capacity reclamation (REQ-DATA-14/15/16).
//!
//! Contract: `docs/specs/retention.md`. Runs inside the writer
//! connection, in one `BEGIN IMMEDIATE` transaction, at most once per
//! collect invocation — never on the query path.

use rusqlite::{Connection, Transaction, TransactionBehavior};

use super::{StorageError, StorageResult};

/// Numeric timeseries retention: 7 days (REQ-DATA-14).
pub const RETENTION_MS: i64 = 7 * 24 * 3600 * 1000;
/// Minimum interval between maintenance passes (checkpoint/VACUUM).
pub const MAINTENANCE_INTERVAL_MS: i64 = 24 * 3600 * 1000;

/// Rows removed by one retention pass.
#[derive(Clone, Copy, Debug, Default)]
pub struct RetentionStats {
    pub samples: u64,
    pub storage_inventory: u64,
    pub process_snapshot: u64,
    pub port_snapshot: u64,
    pub volume_snapshot: u64,
    pub interface_snapshot: u64,
    pub connectivity: u64,
    pub observations: u64,
}

impl RetentionStats {
    pub fn total(&self) -> u64 {
        self.samples
            + self.storage_inventory
            + self.process_snapshot
            + self.port_snapshot
            + self.volume_snapshot
            + self.interface_snapshot
            + self.connectivity
            + self.observations
    }
}

/// Observation ids that carry the latest *data* (`success`/`partial`)
/// result per (category, scope). These are always kept — the last good
/// snapshot stays readable even when it is older than the retention
/// window (REQ-DATA-16 failsafe intent).
const LATEST_DATA_OBS: &str = "
    SELECT o.observation_id FROM observations o
    JOIN (
        SELECT category, scope_key, MAX(started_at) AS ms
        FROM observations
        WHERE outcome IN ('success','partial')
        GROUP BY category, scope_key
    ) l ON o.category = l.category AND o.scope_key = l.scope_key
       AND o.started_at = l.ms";

/// Apply the retention policy at `now_ms`.
///
/// - `samples`: numeric timeseries older than 7 days are deleted.
/// - `storage_inventory`/`process_snapshot`/`port_snapshot`/
///   `volume_snapshot`/`interface_snapshot`: latest-success-result tables —
///   only rows of the latest data observation per (category, scope) survive.
/// - `connectivity`: latest result + up to 7 days of history.
/// - `observations`: headers older than 7 days are deleted unless they
///   are a latest-data observation.
pub fn apply(tx: &Transaction<'_>, now_ms: i64) -> StorageResult<RetentionStats> {
    let cutoff = now_ms - RETENTION_MS;

    let samples = tx
        .execute("DELETE FROM samples WHERE observed_at < ?1", [cutoff])
        .map_err(StorageError::from)? as u64;

    // Latest-result tables keep only the newest data observation's rows.
    let mut latest_counts = [0u64; 5];
    for (i, table) in [
        "storage_inventory",
        "process_snapshot",
        "port_snapshot",
        "volume_snapshot",
        "interface_snapshot",
    ]
    .iter()
    .enumerate()
    {
        latest_counts[i] = tx
            .execute(
                &format!("DELETE FROM {table} WHERE observation_id NOT IN ({LATEST_DATA_OBS})"),
                [],
            )
            .map_err(StorageError::from)? as u64;
    }
    let [
        storage_inventory,
        process_snapshot,
        port_snapshot,
        volume_snapshot,
        interface_snapshot,
    ] = latest_counts;

    let connectivity = tx
        .execute(
            &format!(
                "DELETE FROM connectivity WHERE observation_id NOT IN (
                     SELECT observation_id FROM observations WHERE started_at >= ?1
                     UNION {LATEST_DATA_OBS})",
            ),
            [cutoff],
        )
        .map_err(StorageError::from)? as u64;

    let observations = tx
        .execute(
            &format!(
                "DELETE FROM observations WHERE finished_at < ?1
                   AND observation_id NOT IN ({LATEST_DATA_OBS})"
            ),
            [cutoff],
        )
        .map_err(StorageError::from)? as u64;

    Ok(RetentionStats {
        samples,
        storage_inventory,
        process_snapshot,
        port_snapshot,
        volume_snapshot,
        interface_snapshot,
        connectivity,
        observations,
    })
}

/// Run `apply` inside a `BEGIN IMMEDIATE` transaction on `conn`.
pub fn apply_transaction(conn: &mut Connection, now_ms: i64) -> StorageResult<RetentionStats> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(StorageError::from)?;
    let st = apply(&tx, now_ms)?;
    tx.commit().map_err(StorageError::from)?;
    Ok(st)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::Db;
    use crate::storage::model::*;
    use std::path::PathBuf;

    fn tmpdir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "res-ret-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn batch(id: &str, started: i64, finished: i64, outcome: Outcome) -> ObservationBatch {
        ObservationBatch {
            observation: Observation {
                observation_id: id.to_string(),
                category: Category::System,
                scope_key: "local".to_string(),
                started_at: started,
                finished_at: finished,
                outcome,
                error_code: None,
                duration_ms: finished - started,
            },
            samples: vec![Sample {
                metric: "cpu.usage_pct".to_string(),
                resource_key: "host".to_string(),
                observed_at: finished,
                value: Some(10.0),
                unit: Some("percent".to_string()),
                quality: None,
            }],
            volumes: vec![VolumeEntry {
                volume_key: "/".to_string(),
                mount_point: "/".to_string(),
                fs_type: Some("ext4".to_string()),
                volume_id: None,
                total_bytes: Some(100),
                available_bytes: Some(50),
                used_bytes: Some(50),
            }],
            ..Default::default()
        }
    }

    #[test]
    fn retention_keeps_latest_and_drops_old() {
        let dir = tmpdir();
        let mut db = Db::open_writer(&dir.join("t.sqlite3")).unwrap();
        let now = 10_000_000_000i64;
        let old = now - RETENTION_MS - 1000;
        // old success, then new success
        db.commit_batch(&batch("old", old - 10, old, Outcome::Success))
            .unwrap();
        db.commit_batch(&batch("new", now - 10, now, Outcome::Success))
            .unwrap();

        let st = apply_transaction(db.conn_mut(), now).unwrap();
        assert!(st.samples >= 1);
        assert!(st.observations >= 1);
        // Latest data obs ("new") and its volume rows survive.
        assert!(
            db.volume_snapshots("new")
                .unwrap()
                .iter()
                .any(|v| v.mount_point == "/")
        );
        assert!(db.volume_snapshots("old").unwrap().is_empty());
        // Old observation header is gone; new remains.
        assert!(
            db.latest_observation(Category::System, "local")
                .unwrap()
                .is_some()
        );
    }
}
