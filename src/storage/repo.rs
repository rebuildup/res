//! Database handle and repository operations.
//!
//! Contract: `docs/specs/storage.md`. All writes go through
//! `commit_batch` in a single `BEGIN IMMEDIATE` transaction; reads use
//! short-lived query connections and never hold transactions open.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use super::model::*;
use super::schema;
use super::{DbKind, StorageError, StorageResult, open_connection};

/// A opened database handle. `Writer` connections may initialize and
/// migrate; `Query` connections are read-only by pragma.
pub struct Db {
    conn: Connection,
    kind: DbKind,
    path: PathBuf,
}

impl Db {
    /// Open (creating if needed) the writer connection and run migrations.
    /// This is the only path allowed to create or change the database.
    pub fn open_writer(path: &Path) -> StorageResult<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| StorageError::Other(format!("create data dir: {e}")))?;
        }
        let conn = open_connection(path, DbKind::Writer)?;
        schema::migrate(&conn)?;
        Ok(Self {
            conn,
            kind: DbKind::Writer,
            path: path.to_path_buf(),
        })
    }

    /// Open a query connection. Fails with `StorageError::Missing` when the
    /// DB does not exist; never creates, migrates, or mutates journal state.
    pub fn open_query(path: &Path) -> StorageResult<Self> {
        let conn = open_connection(path, DbKind::Query)?;
        Ok(Self {
            conn,
            kind: DbKind::Query,
            path: path.to_path_buf(),
        })
    }

    pub fn kind(&self) -> DbKind {
        self.kind
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Raw connection for callers that manage their own short transactions.
    /// Writers must use `BEGIN IMMEDIATE`; queries must not write.
    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Stored schema version (0 when the DB predates `schema_meta`).
    pub fn schema_version(&self) -> StorageResult<u32> {
        schema::stored_schema_version(&self.conn)
    }

    /// Register or refresh the single observation environment row
    /// (1 DB = 1 environment, REQ-DATA-02). Writer connections only.
    pub fn register_environment(&self, env: &EnvironmentRecord) -> StorageResult<()> {
        self.conn
            .execute(
                "INSERT OR REPLACE INTO environment
                 (environment_id, device_id, host_environment_id, hostname,
                  platform, architecture, created_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7)",
                params![
                    env.environment_id,
                    env.device_id,
                    env.host_environment_id,
                    env.hostname,
                    env.platform,
                    env.architecture,
                    env.created_at
                ],
            )
            .map_err(StorageError::from)?;
        Ok(())
    }

    /// Commit a complete observation batch atomically (REQ-DATA-08).
    ///
    /// Returns `true` when this batch advanced
    /// `collection_state.latest_observation_id`; older `started_at`
    /// batches are recorded but never rewind the pointer.
    pub fn commit_batch(&mut self, batch: &ObservationBatch) -> StorageResult<bool> {
        if self.kind == DbKind::Query {
            return Err(StorageError::Other(
                "query connections cannot commit batches".to_string(),
            ));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(StorageError::from)?;

        let obs = &batch.observation;
        tx.execute(
            "INSERT INTO observations
             (observation_id, category, scope_key, started_at, finished_at,
              outcome, error_code, duration_ms)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![
                obs.observation_id,
                obs.category.as_str(),
                obs.scope_key,
                obs.started_at,
                obs.finished_at,
                obs.outcome.as_str(),
                obs.error_code,
                obs.duration_ms
            ],
        )
        .map_err(StorageError::from)?;

        {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO samples
                     (observation_id, metric, resource_key, observed_at,
                      value, unit, quality)
                     VALUES (?1,?2,?3,?4,?5,?6,?7)",
                )
                .map_err(StorageError::from)?;
            for s in &batch.samples {
                stmt.execute(params![
                    obs.observation_id,
                    s.metric,
                    s.resource_key,
                    s.observed_at,
                    s.value,
                    s.unit,
                    s.quality
                ])
                .map_err(StorageError::from)?;
            }
        }
        {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO storage_inventory
                     (observation_id, root_key, path, category,
                      apparent_bytes, allocated_bytes, size_quality,
                      last_modified_at)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                )
                .map_err(StorageError::from)?;
            for e in &batch.inventory {
                stmt.execute(params![
                    obs.observation_id,
                    e.root_key,
                    e.path,
                    e.category,
                    e.apparent_bytes,
                    e.allocated_bytes,
                    e.size_quality,
                    e.last_modified_at
                ])
                .map_err(StorageError::from)?;
            }
        }
        {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO process_snapshot
                     (observation_id, pid, process_started_at, parent_pid,
                      process_name, executable_path, working_directory,
                      cpu_usage, memory_bytes)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                )
                .map_err(StorageError::from)?;
            for p in &batch.processes {
                stmt.execute(params![
                    obs.observation_id,
                    p.pid,
                    p.process_started_at,
                    p.parent_pid,
                    p.process_name,
                    p.executable_path,
                    p.working_directory,
                    p.cpu_usage,
                    p.memory_bytes
                ])
                .map_err(StorageError::from)?;
            }
        }
        {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO port_snapshot
                     (observation_id, protocol, local_address, local_port,
                      socket_state, pid, process_started_at)
                     VALUES (?1,?2,?3,?4,?5,?6,?7)",
                )
                .map_err(StorageError::from)?;
            for p in &batch.ports {
                stmt.execute(params![
                    obs.observation_id,
                    p.protocol,
                    p.local_address,
                    p.local_port,
                    p.socket_state,
                    p.pid,
                    p.process_started_at
                ])
                .map_err(StorageError::from)?;
            }
        }
        {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO connectivity
                     (observation_id, target_key, probe_kind, status,
                      duration_ms, error_code, consecutive_failures,
                      next_probe_at)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                )
                .map_err(StorageError::from)?;
            for c in &batch.connectivity {
                stmt.execute(params![
                    obs.observation_id,
                    c.target_key,
                    c.probe_kind,
                    c.status,
                    c.duration_ms,
                    c.error_code,
                    c.consecutive_failures,
                    c.next_probe_at
                ])
                .map_err(StorageError::from)?;
            }
        }

        let advanced = Self::update_collection_state(&tx, batch)?;
        tx.commit().map_err(StorageError::from)?;
        Ok(advanced)
    }

    /// Upsert `collection_state` for the batch's (category, scope).
    /// The latest pointer only moves forward by `started_at` ordering.
    fn update_collection_state(
        tx: &rusqlite::Transaction<'_>,
        batch: &ObservationBatch,
    ) -> StorageResult<bool> {
        let obs = &batch.observation;
        let cat = obs.category.as_str();
        let scope = &obs.scope_key;

        let current: Option<(Option<String>, Option<i64>, Option<i64>)> = tx
            .query_row(
                "SELECT latest_observation_id,
                        (SELECT started_at FROM observations o
                          WHERE o.observation_id = collection_state.latest_observation_id),
                        last_success_at
                 FROM collection_state
                 WHERE category = ?1 AND scope_key = ?2",
                params![cat, scope],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(StorageError::from)?;

        let (prev_latest_id, prev_started, prev_success) = match current {
            Some((id, started, success)) => (id, started.unwrap_or(i64::MIN), success),
            None => (None, i64::MIN, None),
        };
        let advanced = obs.started_at >= prev_started;
        let latest_id = if advanced {
            Some(obs.observation_id.as_str())
        } else {
            prev_latest_id.as_deref()
        };
        let last_success_at = if advanced && obs.outcome == Outcome::Success {
            Some(obs.finished_at)
        } else {
            prev_success
        };

        tx.execute(
            "INSERT INTO collection_state
             (category, scope_key, last_attempt_at, last_success_at,
              latest_observation_id, last_outcome, next_due_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7)
             ON CONFLICT(category, scope_key) DO UPDATE SET
               last_attempt_at = excluded.last_attempt_at,
               last_success_at = excluded.last_success_at,
               latest_observation_id = excluded.latest_observation_id,
               last_outcome = excluded.last_outcome,
               next_due_at = excluded.next_due_at",
            params![
                cat,
                scope,
                obs.finished_at,
                last_success_at,
                latest_id,
                obs.outcome.as_str(),
                batch.next_due_at
            ],
        )
        .map_err(StorageError::from)?;
        Ok(advanced)
    }

    /// Read `collection_state` for one (category, scope).
    pub fn collection_state(
        &self,
        category: Category,
        scope_key: &str,
    ) -> StorageResult<Option<CollectionState>> {
        self.conn
            .query_row(
                "SELECT category, scope_key, last_attempt_at, last_success_at,
                        latest_observation_id, last_outcome, next_due_at
                 FROM collection_state WHERE category=?1 AND scope_key=?2",
                params![category.as_str(), scope_key],
                |r| {
                    Ok(CollectionState {
                        category: Category::parse(&r.get::<_, String>(0)?)
                            .unwrap_or(Category::System),
                        scope_key: r.get(1)?,
                        last_attempt_at: r.get(2)?,
                        last_success_at: r.get(3)?,
                        latest_observation_id: r.get(4)?,
                        last_outcome: r
                            .get::<_, Option<String>>(5)?
                            .and_then(|s| Outcome::parse(&s)),
                        next_due_at: r.get(6)?,
                    })
                },
            )
            .optional()
            .map_err(StorageError::from)
    }

    /// The latest observation for a (category, scope), if any.
    pub fn latest_observation(
        &self,
        category: Category,
        scope_key: &str,
    ) -> StorageResult<Option<ObservationRow>> {
        self.conn
            .query_row(
                "SELECT o.observation_id, o.category, o.scope_key,
                        o.started_at, o.finished_at, o.outcome,
                        o.error_code, o.duration_ms
                 FROM collection_state cs
                 JOIN observations o
                   ON o.observation_id = cs.latest_observation_id
                 WHERE cs.category=?1 AND cs.scope_key=?2",
                params![category.as_str(), scope_key],
                |r| {
                    Ok(ObservationRow {
                        observation_id: r.get(0)?,
                        category: Category::parse(&r.get::<_, String>(1)?)
                            .unwrap_or(Category::System),
                        scope_key: r.get(2)?,
                        started_at: r.get(3)?,
                        finished_at: r.get(4)?,
                        outcome: Outcome::parse(&r.get::<_, String>(5)?).unwrap_or(Outcome::Failed),
                        error_code: r.get(6)?,
                        duration_ms: r.get(7)?,
                    })
                },
            )
            .optional()
            .map_err(StorageError::from)
    }

    /// Samples for one metric (optionally one resource) since `since_ms`,
    /// newest first, capped at `limit`.
    pub fn samples_since(
        &self,
        metric: &str,
        resource_key: Option<&str>,
        since_ms: i64,
        limit: usize,
    ) -> StorageResult<Vec<SamplePoint>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT metric, resource_key, observed_at, value, unit, quality
                 FROM samples
                 WHERE metric=?1 AND observed_at>=?2
                   AND (?3 IS NULL OR resource_key=?3)
                 ORDER BY observed_at DESC
                 LIMIT ?4",
            )
            .map_err(StorageError::from)?;
        let rows = stmt
            .query_map(params![metric, since_ms, resource_key, limit as i64], |r| {
                Ok(SamplePoint {
                    metric: r.get(0)?,
                    resource_key: r.get(1)?,
                    observed_at: r.get(2)?,
                    value: r.get(3)?,
                    unit: r.get(4)?,
                    quality: r.get(5)?,
                })
            })
            .map_err(StorageError::from)?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(StorageError::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::Availability;

    fn tmpdir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "res-repo-test-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn batch(id: &str, started: i64, finished: i64) -> ObservationBatch {
        ObservationBatch {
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
            samples: vec![Sample {
                metric: "cpu.percent".to_string(),
                resource_key: "host".to_string(),
                observed_at: finished,
                value: Some(12.5),
                unit: Some("percent".to_string()),
                quality: Some("exact".to_string()),
            }],
            next_due_at: Some(finished + 300_000),
            ..Default::default()
        }
    }

    #[test]
    fn commit_batch_is_atomic_and_visible() {
        let dir = tmpdir();
        let mut db = Db::open_writer(&dir.join("t.sqlite3")).unwrap();
        let advanced = db.commit_batch(&batch("obs-1", 1000, 2000)).unwrap();
        assert!(advanced);

        let latest = db
            .latest_observation(Category::System, "local")
            .unwrap()
            .unwrap();
        assert_eq!(latest.observation_id, "obs-1");
        let state = db
            .collection_state(Category::System, "local")
            .unwrap()
            .unwrap();
        assert_eq!(state.last_success_at, Some(2000));
        assert_eq!(state.next_due_at, Some(302_000));

        let samples = db
            .samples_since("cpu.percent", Some("host"), 0, 10)
            .unwrap();
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].value, Some(12.5));
    }

    #[test]
    fn older_batch_does_not_rewind_latest() {
        let dir = tmpdir();
        let mut db = Db::open_writer(&dir.join("t.sqlite3")).unwrap();
        db.commit_batch(&batch("new", 5000, 6000)).unwrap();
        // Older started_at committed later: recorded, pointer stays.
        let mut old = batch("old", 1000, 2000);
        old.observation.outcome = Outcome::Failed;
        old.observation.error_code = Some("boom".to_string());
        let advanced = db.commit_batch(&old).unwrap();
        assert!(!advanced);

        let latest = db
            .latest_observation(Category::System, "local")
            .unwrap()
            .unwrap();
        assert_eq!(latest.observation_id, "new");
        // last_success_at must not move backwards to the old batch.
        let state = db
            .collection_state(Category::System, "local")
            .unwrap()
            .unwrap();
        assert_eq!(state.last_success_at, Some(6000));
        // But the failed attempt is still recorded as last outcome.
        assert_eq!(state.last_outcome, Some(Outcome::Failed));
    }

    #[test]
    fn failed_batch_keeps_previous_success() {
        let dir = tmpdir();
        let mut db = Db::open_writer(&dir.join("t.sqlite3")).unwrap();
        db.commit_batch(&batch("ok", 1000, 2000)).unwrap();
        let mut bad = batch("bad", 3000, 4000);
        bad.observation.outcome = Outcome::Failed;
        bad.samples.clear();
        db.commit_batch(&bad).unwrap();
        let state = db
            .collection_state(Category::System, "local")
            .unwrap()
            .unwrap();
        assert_eq!(state.last_success_at, Some(2000));
        assert_eq!(state.last_outcome, Some(Outcome::Failed));
        // Latest pointer still advanced (newer started_at), outcome=failed.
        let latest = db
            .latest_observation(Category::System, "local")
            .unwrap()
            .unwrap();
        assert_eq!(latest.observation_id, "bad");
        assert_eq!(latest.outcome, Outcome::Failed);
    }

    #[test]
    fn query_connection_reads_committed_data() {
        let dir = tmpdir();
        let path = dir.join("t.sqlite3");
        {
            let mut w = Db::open_writer(&path).unwrap();
            w.commit_batch(&batch("obs-q", 100, 200)).unwrap();
        }
        let q = Db::open_query(&path).unwrap();
        let latest = q
            .latest_observation(Category::System, "local")
            .unwrap()
            .unwrap();
        assert_eq!(latest.observation_id, "obs-q");
    }

    #[test]
    fn availability_and_freshness_types_serialize() {
        assert_eq!(Availability::Unavailable.as_str(), "unavailable");
        assert_eq!(Freshness::Stale.as_str(), "stale");
        let j = serde_json::to_string(&Availability::Unsupported).unwrap();
        assert_eq!(j, "\"unsupported\"");
    }
}
