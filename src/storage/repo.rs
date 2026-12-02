//! Database handle and repository operations.
//!
//! Contract: `docs/specs/storage.md`. All writes go through
//! `commit_batch` in a single `BEGIN IMMEDIATE` transaction; reads use
//! short-lived query connections and never hold transactions open.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use super::model::*;
use super::retention;
use super::schema;
use super::{DbKind, StorageError, StorageResult, open_connection};

/// True when `ancestor` is a proper path-prefix of `path` — the next
/// character after the prefix must be a separator so `/a/b` does not
/// contain `/a/bc`. The separator set is platform-specific: `\` is a
/// separator only on Windows; on Unix it is a valid filename character
/// (Issue #142).
fn path_strictly_contains(ancestor: &str, path: &str) -> bool {
    path.len() > ancestor.len()
        && path.starts_with(ancestor)
        && path[ancestor.len()..]
            .chars()
            .next()
            .is_some_and(std::path::is_separator)
}

/// A opened database handle. `Writer` connections may initialize and
/// migrate; `Query` connections are read-only by pragma.
pub struct Db {
    conn: Connection,
    kind: DbKind,
    path: PathBuf,
    /// REQ-DATA-16 failsafe: when set, `commit_batch` drops bulk rows
    /// (samples/inventory/snapshots/connectivity) and keeps only the
    /// minimal observation + state + volume update.
    failsafe: bool,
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
            failsafe: false,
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
            failsafe: false,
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

    /// Mutable connection for maintenance operations (retention,
    /// checkpoint). Writer connections only in practice.
    pub fn conn_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }

    /// Enable/disable the REQ-DATA-16 failsafe write restriction.
    /// Callers decide activation (volume free space vs budget); the DB
    /// only enforces it.
    pub fn set_failsafe(&mut self, on: bool) {
        self.failsafe = on;
    }

    pub fn failsafe(&self) -> bool {
        self.failsafe
    }

    /// Apply the retention policy (REQ-DATA-14/16). Writer only.
    pub fn apply_retention(&mut self, now_ms: i64) -> StorageResult<retention::RetentionStats> {
        retention::apply_transaction(&mut self.conn, now_ms)
    }

    /// Low-frequency capacity maintenance: WAL checkpoint always,
    /// `VACUUM` only when the main DB file exceeds `db_budget_bytes`.
    /// Runs at most once per `retention::MAINTENANCE_INTERVAL_MS`.
    /// Returns `true` when maintenance actually ran.
    pub fn maybe_maintain(&mut self, now_ms: i64, db_budget_bytes: u64) -> StorageResult<bool> {
        let last: Option<i64> = self
            .conn
            .query_row(
                "SELECT value FROM schema_meta WHERE key='last_maintenance_at'",
                [],
                |r| r.get::<_, String>(0).map(|s| s.parse::<i64>().unwrap_or(0)),
            )
            .optional()
            .map_err(StorageError::from)?;
        if let Some(t) = last
            && now_ms - t < retention::MAINTENANCE_INTERVAL_MS
        {
            return Ok(false);
        }
        // Checkpoint first so VACUUM sees the smallest possible file.
        self.conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .map_err(StorageError::from)?;
        let db_len = std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
        if db_len > db_budget_bytes {
            // Rare, explicit reclaim — never per-commit (REQ-DATA-16).
            self.conn
                .execute_batch("VACUUM")
                .map_err(StorageError::from)?;
        }
        self.conn
            .execute(
                "INSERT OR REPLACE INTO schema_meta (key, value) VALUES ('last_maintenance_at', ?1)",
                [now_ms.to_string()],
            )
            .map_err(StorageError::from)?;
        Ok(true)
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
        // REQ-DATA-16 failsafe: under disk pressure keep only the minimal
        // observation + collection_state + volume_snapshot update; bulk
        // rows are dropped so the last good snapshot stays readable.
        let mut owned;
        let batch = if self.failsafe {
            owned = batch.clone();
            let dropped = !owned.samples.is_empty()
                || !owned.inventory.is_empty()
                || !owned.processes.is_empty()
                || !owned.ports.is_empty()
                || !owned.interfaces.is_empty()
                || !owned.connectivity.is_empty();
            owned.samples.clear();
            owned.inventory.clear();
            owned.processes.clear();
            owned.ports.clear();
            owned.interfaces.clear();
            owned.connectivity.clear();
            if dropped {
                if owned.observation.outcome == Outcome::Success {
                    owned.observation.outcome = Outcome::Partial;
                }
                if owned.observation.error_code.is_none() {
                    owned.observation.error_code = Some("failsafe_disk_critical".to_string());
                }
            }
            &owned
        } else {
            batch
        };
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
                    "INSERT INTO volume_snapshot
                     (observation_id, volume_key, mount_point, fs_type,
                      volume_id, total_bytes, available_bytes, used_bytes)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                )
                .map_err(StorageError::from)?;
            for v in &batch.volumes {
                stmt.execute(params![
                    obs.observation_id,
                    v.volume_key,
                    v.mount_point,
                    v.fs_type,
                    v.volume_id,
                    v.total_bytes,
                    v.available_bytes,
                    v.used_bytes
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
                      cpu_usage, memory_bytes, cpu_time_ms)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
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
                    p.memory_bytes,
                    p.cpu_time_ms
                ])
                .map_err(StorageError::from)?;
            }
        }
        {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO interface_snapshot
                     (observation_id, ifname, link_state, if_kind,
                      rx_bytes, tx_bytes)
                     VALUES (?1,?2,?3,?4,?5,?6)",
                )
                .map_err(StorageError::from)?;
            for i in &batch.interfaces {
                stmt.execute(params![
                    obs.observation_id,
                    i.ifname,
                    i.link_state,
                    i.if_kind,
                    i.rx_bytes,
                    i.tx_bytes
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

        // Stored WSL→Windows host capacity (Issue #102): tiny single-row
        // metadata, kept even under the failsafe like collection_state.
        if let Some(h) = &batch.wsl_host {
            tx.execute(
                "INSERT OR REPLACE INTO wsl_host_state
                 (id, status, reason, volumes_json, vhdx_json, fetched_at)
                 VALUES (1,?1,?2,?3,?4,?5)",
                params![
                    h.status,
                    h.reason,
                    h.volumes_json,
                    h.vhdx_json,
                    h.fetched_at
                ],
            )
            .map_err(StorageError::from)?;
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

    /// Latest sample for one metric belonging to a single observation.
    /// Diagnostics that judge "the newest data observation" must read the
    /// samples that observation actually wrote; `samples_since` alone can
    /// pair a fresh `partial` observation's timestamp with an older
    /// observation's values (Issue #125).
    pub fn latest_sample_in_observation(
        &self,
        observation_id: &str,
        metric: &str,
        resource_key: Option<&str>,
    ) -> StorageResult<Option<SamplePoint>> {
        self.conn
            .query_row(
                "SELECT metric, resource_key, observed_at, value, unit, quality
                 FROM samples
                 WHERE observation_id=?1 AND metric=?2
                   AND (?3 IS NULL OR resource_key=?3)
                 ORDER BY observed_at DESC
                 LIMIT 1",
                params![observation_id, metric, resource_key],
                |r| {
                    Ok(SamplePoint {
                        metric: r.get(0)?,
                        resource_key: r.get(1)?,
                        observed_at: r.get(2)?,
                        value: r.get(3)?,
                        unit: r.get(4)?,
                        quality: r.get(5)?,
                    })
                },
            )
            .optional()
            .map_err(StorageError::from)
    }

    /// Newest observation that actually carries data (`success`/`partial`),
    /// regardless of what the latest *attempt* was. Read paths use this so
    /// a failed latest run does not hide the last good snapshot.
    pub fn latest_data_observation(
        &self,
        category: Category,
        scope_key: &str,
    ) -> StorageResult<Option<ObservationRow>> {
        self.conn
            .query_row(
                "SELECT observation_id, category, scope_key, started_at,
                        finished_at, outcome, error_code, duration_ms
                 FROM observations
                 WHERE category=?1 AND scope_key=?2
                   AND outcome IN ('success','partial')
                 ORDER BY started_at DESC, finished_at DESC
                 LIMIT 1",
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

    /// Process rows of one observation.
    pub fn process_snapshots(&self, observation_id: &str) -> StorageResult<Vec<ProcessRow>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT pid, process_started_at, parent_pid, process_name,
                        executable_path, working_directory, cpu_usage,
                        memory_bytes, cpu_time_ms
                 FROM process_snapshot WHERE observation_id=?1
                 ORDER BY pid",
            )
            .map_err(StorageError::from)?;
        let rows = stmt
            .query_map(params![observation_id], |r| {
                Ok(ProcessRow {
                    pid: r.get(0)?,
                    process_started_at: r.get(1)?,
                    parent_pid: r.get(2)?,
                    process_name: r.get(3)?,
                    executable_path: r.get(4)?,
                    working_directory: r.get(5)?,
                    cpu_usage: r.get(6)?,
                    memory_bytes: r.get(7)?,
                    cpu_time_ms: r.get(8)?,
                })
            })
            .map_err(StorageError::from)?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(StorageError::from)
    }

    /// Port rows of one observation.
    pub fn port_snapshots(&self, observation_id: &str) -> StorageResult<Vec<PortRow>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT protocol, local_address, local_port, socket_state,
                        pid, process_started_at
                 FROM port_snapshot WHERE observation_id=?1
                 ORDER BY protocol, local_port, local_address",
            )
            .map_err(StorageError::from)?;
        let rows = stmt
            .query_map(params![observation_id], |r| {
                Ok(PortRow {
                    protocol: r.get(0)?,
                    local_address: r.get(1)?,
                    local_port: r.get(2)?,
                    socket_state: r.get(3)?,
                    pid: r.get(4)?,
                    process_started_at: r.get(5)?,
                })
            })
            .map_err(StorageError::from)?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(StorageError::from)
    }

    /// Interface rows of one observation.
    pub fn interface_snapshots(&self, observation_id: &str) -> StorageResult<Vec<InterfaceRow>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT ifname, link_state, if_kind, rx_bytes, tx_bytes
                 FROM interface_snapshot WHERE observation_id=?1
                 ORDER BY ifname",
            )
            .map_err(StorageError::from)?;
        let rows = stmt
            .query_map(params![observation_id], |r| {
                Ok(InterfaceRow {
                    ifname: r.get(0)?,
                    link_state: r.get(1)?,
                    if_kind: r.get(2)?,
                    rx_bytes: r.get(3)?,
                    tx_bytes: r.get(4)?,
                })
            })
            .map_err(StorageError::from)?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(StorageError::from)
    }

    /// Number of stored inventory rows for one observation.
    pub fn inventory_snapshot_count(&self, observation_id: &str) -> StorageResult<u64> {
        let n: i64 = self
            .conn
            .query_row(
                "SELECT count(*) FROM storage_inventory WHERE observation_id=?1",
                params![observation_id],
                |r| r.get(0),
            )
            .map_err(StorageError::from)?;
        Ok(n as u64)
    }

    /// Top-N inventory rows of one observation, same ordering as
    /// `inventory_snapshots` (largest `apparent_bytes` first).
    pub fn inventory_snapshots_top(
        &self,
        observation_id: &str,
        limit: usize,
    ) -> StorageResult<Vec<InventoryRow>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT root_key, path, category, apparent_bytes,
                        allocated_bytes, size_quality, last_modified_at
                 FROM storage_inventory WHERE observation_id=?1
                 ORDER BY apparent_bytes DESC, path
                 LIMIT ?2",
            )
            .map_err(StorageError::from)?;
        let rows = stmt
            .query_map(params![observation_id, limit as i64], |r| {
                Ok(InventoryRow {
                    root_key: r.get(0)?,
                    path: r.get(1)?,
                    category: r.get(2)?,
                    apparent_bytes: r.get(3)?,
                    allocated_bytes: r.get(4)?,
                    size_quality: r.get(5)?,
                    last_modified_at: r.get(6)?,
                })
            })
            .map_err(StorageError::from)?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(StorageError::from)
    }

    /// Large-entry summary for one category of an observation's
    /// inventory: rows with `apparent_bytes >= min_apparent_bytes`,
    /// counted and summed in SQL, plus the `top` largest rows. Read
    /// paths use this instead of loading every inventory row (Issue #102).
    ///
    /// `apparent_bytes` on each row is the cumulative subtree size, so
    /// a plain SUM double-counts whenever an ancestor and its
    /// descendant are both selected (Issue #139). The qualifying set is
    /// bounded by `MAX_ENTRIES_TOTAL`, so fetch it whole and count each
    /// byte once: a row contributes only when no other qualifying row's
    /// path strictly contains it.
    pub fn inventory_large_summary(
        &self,
        observation_id: &str,
        category: &str,
        min_apparent_bytes: i64,
        top: usize,
    ) -> StorageResult<InventoryLargeSummary> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT root_key, path, category, apparent_bytes,
                        allocated_bytes, size_quality, last_modified_at
                 FROM storage_inventory
                 WHERE observation_id=?1 AND category=?2
                   AND apparent_bytes>=?3
                 ORDER BY apparent_bytes DESC, path",
            )
            .map_err(StorageError::from)?;
        let rows = stmt
            .query_map(params![observation_id, category, min_apparent_bytes], |r| {
                Ok(InventoryRow {
                    root_key: r.get(0)?,
                    path: r.get(1)?,
                    category: r.get(2)?,
                    apparent_bytes: r.get(3)?,
                    allocated_bytes: r.get(4)?,
                    size_quality: r.get(5)?,
                    last_modified_at: r.get(6)?,
                })
            })
            .map_err(StorageError::from)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(StorageError::from)?;

        let count = rows.len() as u64;
        let mut seen_paths = std::collections::HashSet::new();
        let mut total = 0i64;
        for (i, row) in rows.iter().enumerate() {
            // Identical paths under different root_keys describe the
            // same directory; count the bytes once.
            if !seen_paths.insert(row.path.as_str()) {
                continue;
            }
            let nested = rows
                .iter()
                .enumerate()
                .any(|(j, other)| j != i && path_strictly_contains(&other.path, &row.path));
            if !nested {
                total += row.apparent_bytes.unwrap_or(0);
            }
        }
        let top_rows = rows.into_iter().take(top).collect();
        Ok(InventoryLargeSummary {
            count,
            apparent_bytes_total: total,
            top_rows,
        })
    }

    /// Storage-inventory rows of one observation, largest first.
    pub fn inventory_snapshots(&self, observation_id: &str) -> StorageResult<Vec<InventoryRow>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT root_key, path, category, apparent_bytes,
                        allocated_bytes, size_quality, last_modified_at
                 FROM storage_inventory WHERE observation_id=?1
                 ORDER BY apparent_bytes DESC, path",
            )
            .map_err(StorageError::from)?;
        let rows = stmt
            .query_map(params![observation_id], |r| {
                Ok(InventoryRow {
                    root_key: r.get(0)?,
                    path: r.get(1)?,
                    category: r.get(2)?,
                    apparent_bytes: r.get(3)?,
                    allocated_bytes: r.get(4)?,
                    size_quality: r.get(5)?,
                    last_modified_at: r.get(6)?,
                })
            })
            .map_err(StorageError::from)?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(StorageError::from)
    }

    /// All sample points recorded by one observation (scan counters,
    /// per-root totals, etc.).
    pub fn samples_of_observation(&self, observation_id: &str) -> StorageResult<Vec<SamplePoint>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT metric, resource_key, observed_at, value, unit, quality
                 FROM samples WHERE observation_id=?1
                 ORDER BY metric, resource_key",
            )
            .map_err(StorageError::from)?;
        let rows = stmt
            .query_map(params![observation_id], |r| {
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

    /// Volume rows of one observation.
    pub fn volume_snapshots(&self, observation_id: &str) -> StorageResult<Vec<VolumeRow>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT volume_key, mount_point, fs_type, volume_id,
                        total_bytes, available_bytes, used_bytes
                 FROM volume_snapshot WHERE observation_id=?1
                 ORDER BY mount_point",
            )
            .map_err(StorageError::from)?;
        let rows = stmt
            .query_map(params![observation_id], |r| {
                Ok(VolumeRow {
                    volume_key: r.get(0)?,
                    mount_point: r.get(1)?,
                    fs_type: r.get(2)?,
                    volume_id: r.get(3)?,
                    total_bytes: r.get(4)?,
                    available_bytes: r.get(5)?,
                    used_bytes: r.get(6)?,
                })
            })
            .map_err(StorageError::from)?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(StorageError::from)
    }

    /// Volume rows of the latest observation for (category, scope).
    pub fn latest_volumes(
        &self,
        category: Category,
        scope_key: &str,
    ) -> StorageResult<Vec<VolumeRow>> {
        let Some(obs) = self.latest_observation(category, scope_key)? else {
            return Ok(Vec::new());
        };
        self.volume_snapshots(&obs.observation_id)
    }

    /// Aggregate stats for one metric (optionally one resource) over
    /// `observed_at >= since_ms` (REQ-SYS-04). `None` when no points exist.
    pub fn sample_stats(
        &self,
        metric: &str,
        resource_key: Option<&str>,
        since_ms: i64,
    ) -> StorageResult<Option<SampleStats>> {
        let row = self
            .conn
            .query_row(
                "SELECT count(value), min(value), max(value), avg(value),
                        min(observed_at), max(observed_at)
                 FROM samples
                 WHERE metric=?1 AND observed_at>=?2
                   AND (?3 IS NULL OR resource_key=?3)",
                params![metric, since_ms, resource_key],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, Option<f64>>(1)?,
                        r.get::<_, Option<f64>>(2)?,
                        r.get::<_, Option<f64>>(3)?,
                        r.get::<_, Option<i64>>(4)?,
                        r.get::<_, Option<i64>>(5)?,
                    ))
                },
            )
            .optional()
            .map_err(StorageError::from)?;
        let Some((count, min, max, avg, first_at, last_at)) = row else {
            return Ok(None);
        };
        if count == 0 {
            return Ok(None);
        }
        // First/last values by observed_at for the period delta.
        let first_value = self
            .conn
            .query_row(
                "SELECT value FROM samples
                 WHERE metric=?1 AND observed_at>=?2
                   AND (?3 IS NULL OR resource_key=?3)
                 ORDER BY observed_at ASC, id ASC LIMIT 1",
                params![metric, since_ms, resource_key],
                |r| r.get::<_, Option<f64>>(0),
            )
            .optional()
            .map_err(StorageError::from)?
            .flatten();
        let last_value = self
            .conn
            .query_row(
                "SELECT value FROM samples
                 WHERE metric=?1 AND observed_at>=?2
                   AND (?3 IS NULL OR resource_key=?3)
                 ORDER BY observed_at DESC, id DESC LIMIT 1",
                params![metric, since_ms, resource_key],
                |r| r.get::<_, Option<f64>>(0),
            )
            .optional()
            .map_err(StorageError::from)?
            .flatten();
        Ok(Some(SampleStats {
            count: count as u64,
            min,
            max,
            avg,
            first_value,
            last_value,
            first_at,
            last_at,
        }))
    }

    /// Per-resource stats for one metric over a window (e.g. disk history
    /// per volume).
    pub fn sample_stats_by_resource(
        &self,
        metric: &str,
        since_ms: i64,
    ) -> StorageResult<Vec<(String, SampleStats)>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT resource_key FROM samples
                 WHERE metric=?1 AND observed_at>=?2
                 GROUP BY resource_key",
            )
            .map_err(StorageError::from)?;
        let keys: Vec<String> = stmt
            .query_map(params![metric, since_ms], |r| r.get(0))
            .map_err(StorageError::from)?
            .collect::<Result<_, _>>()
            .map_err(StorageError::from)?;
        let mut out = Vec::with_capacity(keys.len());
        for key in keys {
            if let Some(stats) = self.sample_stats(metric, Some(&key), since_ms)? {
                out.push((key, stats));
            }
        }
        Ok(out)
    }

    /// Connectivity rows of one observation.
    pub fn connectivity_results(
        &self,
        observation_id: &str,
    ) -> StorageResult<Vec<ConnectivityResult>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT target_key, probe_kind, status, duration_ms, error_code,
                        consecutive_failures, next_probe_at
                 FROM connectivity WHERE observation_id=?1
                 ORDER BY target_key",
            )
            .map_err(StorageError::from)?;
        let rows = stmt
            .query_map(params![observation_id], |r| {
                Ok(ConnectivityResult {
                    target_key: r.get(0)?,
                    probe_kind: r.get(1)?,
                    status: r.get(2)?,
                    duration_ms: r.get(3)?,
                    error_code: r.get(4)?,
                    consecutive_failures: r.get(5)?,
                    next_probe_at: r.get(6)?,
                })
            })
            .map_err(StorageError::from)?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(StorageError::from)
    }

    /// Latest real probe status per target, excluding `not_checked`
    /// deferral rows (REQ-CON-06 backoff must not hide an ongoing
    /// failure from diagnostics).
    pub fn latest_connectivity_statuses(&self) -> StorageResult<Vec<ConnectivityStatus>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT c.target_key, c.status, c.consecutive_failures,
                        c.next_probe_at, o.finished_at
                 FROM connectivity c
                 JOIN observations o ON o.observation_id = c.observation_id
                 WHERE c.status != 'not_checked'
                 ORDER BY o.finished_at DESC, c.id DESC",
            )
            .map_err(StorageError::from)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })
            .map_err(StorageError::from)?;
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for row in rows {
            let (target_key, status, consecutive_failures, next_probe_at, observed_at) =
                row.map_err(StorageError::from)?;
            if seen.insert(target_key.clone()) {
                out.push(ConnectivityStatus {
                    target_key,
                    status,
                    consecutive_failures,
                    next_probe_at,
                    observed_at,
                });
            }
        }
        Ok(out)
    }

    /// Latest stored WSL→Windows host capacity snapshot (single row,
    /// Issue #102). `Ok(None)` when never collected or when the DB
    /// predates schema v4 (query-side DBs are not migrated).
    pub fn wsl_host_state(&self) -> StorageResult<Option<WslHostStateRow>> {
        let exists: i64 = self
            .conn
            .query_row(
                "SELECT count(*) FROM sqlite_master
                 WHERE type='table' AND name='wsl_host_state'",
                [],
                |r| r.get(0),
            )
            .map_err(StorageError::from)?;
        if exists == 0 {
            return Ok(None);
        }
        self.conn
            .query_row(
                "SELECT status, reason, volumes_json, vhdx_json, fetched_at
                 FROM wsl_host_state WHERE id=1",
                [],
                |r| {
                    Ok(WslHostStateRow {
                        status: r.get(0)?,
                        reason: r.get(1)?,
                        volumes_json: r.get(2)?,
                        vhdx_json: r.get(3)?,
                        fetched_at: r.get(4)?,
                    })
                },
            )
            .optional()
            .map_err(StorageError::from)
    }

    /// All `collection_state` rows (status overview).
    pub fn all_collection_states(&self) -> StorageResult<Vec<CollectionState>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT category, scope_key, last_attempt_at, last_success_at,
                        latest_observation_id, last_outcome, next_due_at
                 FROM collection_state ORDER BY category, scope_key",
            )
            .map_err(StorageError::from)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(CollectionState {
                    category: Category::parse(&r.get::<_, String>(0)?).unwrap_or(Category::System),
                    scope_key: r.get(1)?,
                    last_attempt_at: r.get(2)?,
                    last_success_at: r.get(3)?,
                    latest_observation_id: r.get(4)?,
                    last_outcome: r
                        .get::<_, Option<String>>(5)?
                        .and_then(|s| Outcome::parse(&s)),
                    next_due_at: r.get(6)?,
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
    fn failsafe_drops_bulk_rows_keeps_state() {
        let dir = tmpdir();
        let mut db = Db::open_writer(&dir.join("t.sqlite3")).unwrap();
        db.set_failsafe(true);
        let mut b = batch("fs-1", 1000, 2000);
        b.volumes.push(VolumeEntry {
            volume_key: "/".into(),
            mount_point: "/".into(),
            fs_type: None,
            volume_id: None,
            total_bytes: Some(1),
            available_bytes: Some(1),
            used_bytes: Some(0),
        });
        db.commit_batch(&b).unwrap();
        // Samples dropped; volume snapshot + observation kept.
        assert!(
            db.samples_since("cpu.percent", Some("host"), 0, 10)
                .unwrap()
                .is_empty()
        );
        let vols = db.volume_snapshots("fs-1").unwrap();
        assert_eq!(vols.len(), 1);
        let latest = db
            .latest_observation(Category::System, "local")
            .unwrap()
            .unwrap();
        assert_eq!(latest.outcome, Outcome::Partial);
        assert_eq!(latest.error_code.as_deref(), Some("failsafe_disk_critical"));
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

    fn inv_entry(category: &str, name: &str, bytes: Option<i64>) -> InventoryEntry {
        InventoryEntry {
            root_key: "/root".to_string(),
            path: format!("/root/{name}"),
            category: category.to_string(),
            apparent_bytes: bytes,
            allocated_bytes: None,
            size_quality: None,
            last_modified_at: None,
        }
    }

    #[test]
    fn inventory_count_top_and_large_summary() {
        let dir = tmpdir();
        let mut db = Db::open_writer(&dir.join("t.sqlite3")).unwrap();
        let gib = 1024 * 1024 * 1024;
        let mut b = batch("inv-1", 1000, 2000);
        b.observation.category = Category::Inventory;
        b.observation.scope_key = "/root".to_string();
        b.inventory = vec![
            inv_entry("rust-build-artifact", "target-a", Some(3 * gib)),
            inv_entry("rust-build-artifact", "target-b", Some(2 * gib)),
            inv_entry("package-cache", "npm", Some(gib / 2)),
            inv_entry("other", "misc", Some(100)),
            inv_entry("other", "empty", None),
        ];
        db.commit_batch(&b).unwrap();

        assert_eq!(db.inventory_snapshot_count("inv-1").unwrap(), 5);
        let top = db.inventory_snapshots_top("inv-1", 2).unwrap();
        assert_eq!(top.len(), 2);
        assert_eq!(top[0].apparent_bytes, Some(3 * gib));
        assert_eq!(top[1].apparent_bytes, Some(2 * gib));

        let sum = db
            .inventory_large_summary("inv-1", "rust-build-artifact", gib, 5)
            .unwrap();
        assert_eq!(sum.count, 2);
        assert_eq!(sum.apparent_bytes_total, 5 * gib);
        assert_eq!(sum.top_rows.len(), 2);
        assert_eq!(sum.top_rows[0].apparent_bytes, Some(3 * gib));

        // Below-threshold category and NULL sizes never match.
        let none = db
            .inventory_large_summary("inv-1", "package-cache", gib, 5)
            .unwrap();
        assert_eq!(none.count, 0);
        assert_eq!(none.apparent_bytes_total, 0);
        assert!(none.top_rows.is_empty());
    }

    #[test]
    fn inventory_large_summary_dedupes_nested_paths() {
        let dir = tmpdir();
        let mut db = Db::open_writer(&dir.join("t.sqlite3")).unwrap();
        let gib = 1024 * 1024 * 1024;
        let entry = |path: &str, bytes: i64| InventoryEntry {
            root_key: "/root".to_string(),
            path: path.to_string(),
            category: "package-cache".to_string(),
            apparent_bytes: Some(bytes),
            allocated_bytes: None,
            size_quality: None,
            last_modified_at: None,
        };
        let mut b = batch("inv-nested", 1000, 2000);
        b.observation.category = Category::Inventory;
        b.observation.scope_key = "/root".to_string();
        b.inventory = vec![
            // Ancestor and descendant carry the same cumulative size;
            // only the outermost row may contribute to the total.
            entry("/root/cache", gib),
            entry("/root/cache/webpack", gib),
            entry("/root/cache/webpack/sub", gib),
            entry("/root/other-cache", gib / 2),
            // Same byte prefix but not a path ancestor: must still count.
            entry("/root/cache-extra", gib / 4),
            // `\` is a filename character on Unix (sibling, counts) but
            // a separator on Windows (descendant of /root/cache, skipped).
            entry("/root/cache\\extra", gib / 8),
        ];
        db.commit_batch(&b).unwrap();

        let sum = db
            .inventory_large_summary("inv-nested", "package-cache", 1, 10)
            .unwrap();
        assert_eq!(sum.count, 6);
        #[cfg(windows)]
        let backslash_sibling = 0;
        #[cfg(not(windows))]
        let backslash_sibling = gib / 8;
        assert_eq!(
            sum.apparent_bytes_total,
            gib + gib / 2 + gib / 4 + backslash_sibling
        );
        assert_eq!(sum.top_rows.len(), 6);
    }

    #[test]
    fn wsl_host_state_roundtrip() {
        let dir = tmpdir();
        let mut db = Db::open_writer(&dir.join("t.sqlite3")).unwrap();
        assert!(db.wsl_host_state().unwrap().is_none());

        let mut b = batch("sys-1", 1000, 2000);
        b.wsl_host = Some(WslHostEntry {
            status: "ok".to_string(),
            reason: None,
            volumes_json: "[{\"mount_point\":\"C:\\\\\"}]".to_string(),
            vhdx_json: "{\"correlated\":true}".to_string(),
            fetched_at: 1500,
        });
        db.commit_batch(&b).unwrap();
        let row = db.wsl_host_state().unwrap().unwrap();
        assert_eq!(row.status, "ok");
        assert_eq!(row.fetched_at, 1500);
        assert!(row.volumes_json.contains("C:"));

        // A later batch replaces the single row.
        let mut b2 = batch("sys-2", 3000, 4000);
        b2.wsl_host = Some(WslHostEntry {
            status: "unavailable".to_string(),
            reason: Some("res.exe timed out".to_string()),
            volumes_json: "[]".to_string(),
            vhdx_json: "{}".to_string(),
            fetched_at: 3500,
        });
        db.commit_batch(&b2).unwrap();
        let row = db.wsl_host_state().unwrap().unwrap();
        assert_eq!(row.status, "unavailable");
        assert_eq!(row.reason.as_deref(), Some("res.exe timed out"));
        assert_eq!(row.fetched_at, 3500);
    }
}
