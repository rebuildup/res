//! Logical data model (spec §3.3) and schema migrations.

use rusqlite::Connection;

use super::StorageResult;

/// On-disk schema version. Bump on any DDL change; migrations are additive.
pub const SCHEMA_VERSION: u32 = 4;

const SCHEMA_V1: &str = "
CREATE TABLE IF NOT EXISTS environment (
    environment_id       TEXT PRIMARY KEY,
    device_id            TEXT NOT NULL,
    host_environment_id  TEXT,
    hostname             TEXT,
    platform             TEXT NOT NULL,
    architecture         TEXT NOT NULL,
    created_at           INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS observations (
    observation_id TEXT PRIMARY KEY,
    category       TEXT NOT NULL,
    scope_key      TEXT NOT NULL,
    started_at     INTEGER NOT NULL,
    finished_at    INTEGER NOT NULL,
    outcome        TEXT NOT NULL,
    error_code     TEXT,
    duration_ms    INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_observations_category_scope
    ON observations (category, scope_key, started_at);

CREATE TABLE IF NOT EXISTS samples (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    observation_id TEXT NOT NULL REFERENCES observations(observation_id),
    metric         TEXT NOT NULL,
    resource_key   TEXT NOT NULL,
    observed_at    INTEGER NOT NULL,
    value          REAL,
    unit           TEXT,
    quality        TEXT
);
CREATE INDEX IF NOT EXISTS idx_samples_metric_resource
    ON samples (metric, resource_key, observed_at);

CREATE TABLE IF NOT EXISTS storage_inventory (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    observation_id   TEXT NOT NULL REFERENCES observations(observation_id),
    root_key         TEXT NOT NULL,
    path             TEXT NOT NULL,
    category         TEXT NOT NULL,
    apparent_bytes   INTEGER,
    allocated_bytes  INTEGER,
    size_quality     TEXT,
    last_modified_at INTEGER
);
CREATE INDEX IF NOT EXISTS idx_inventory_root
    ON storage_inventory (root_key, apparent_bytes DESC);

CREATE TABLE IF NOT EXISTS process_snapshot (
    id                 INTEGER PRIMARY KEY AUTOINCREMENT,
    observation_id     TEXT NOT NULL REFERENCES observations(observation_id),
    pid                INTEGER NOT NULL,
    process_started_at INTEGER,
    parent_pid         INTEGER,
    process_name       TEXT,
    executable_path    TEXT,
    working_directory  TEXT,
    cpu_usage          REAL,
    memory_bytes       INTEGER
);
CREATE INDEX IF NOT EXISTS idx_process_obs ON process_snapshot (observation_id);

CREATE TABLE IF NOT EXISTS port_snapshot (
    id                 INTEGER PRIMARY KEY AUTOINCREMENT,
    observation_id     TEXT NOT NULL REFERENCES observations(observation_id),
    protocol           TEXT NOT NULL,
    local_address      TEXT NOT NULL,
    local_port         INTEGER NOT NULL,
    socket_state       TEXT NOT NULL,
    pid                INTEGER,
    process_started_at INTEGER
);
CREATE INDEX IF NOT EXISTS idx_port_obs ON port_snapshot (observation_id);

CREATE TABLE IF NOT EXISTS connectivity (
    id                   INTEGER PRIMARY KEY AUTOINCREMENT,
    observation_id       TEXT NOT NULL REFERENCES observations(observation_id),
    target_key           TEXT NOT NULL,
    probe_kind           TEXT NOT NULL,
    status               TEXT NOT NULL,
    duration_ms          INTEGER,
    error_code           TEXT,
    consecutive_failures INTEGER NOT NULL DEFAULT 0,
    next_probe_at        INTEGER
);
CREATE INDEX IF NOT EXISTS idx_connectivity_target
    ON connectivity (target_key);

CREATE TABLE IF NOT EXISTS collection_state (
    category              TEXT NOT NULL,
    scope_key             TEXT NOT NULL,
    last_attempt_at       INTEGER,
    last_success_at       INTEGER,
    latest_observation_id TEXT,
    last_outcome          TEXT,
    next_due_at           INTEGER,
    PRIMARY KEY (category, scope_key)
);

CREATE TABLE IF NOT EXISTS schema_meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
INSERT OR IGNORE INTO schema_meta (key, value)
    VALUES ('schema_version', '1');
";

/// v2: per-observation volume metadata (REQ-SYS-01). Numeric capacity is
/// also stored as `samples` for history; this table keeps the descriptive
/// fields (mount point, fs type, volume identity) that samples cannot hold.
const SCHEMA_V2: &str = "
CREATE TABLE IF NOT EXISTS volume_snapshot (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    observation_id TEXT NOT NULL REFERENCES observations(observation_id),
    volume_key     TEXT NOT NULL,
    mount_point    TEXT NOT NULL,
    fs_type        TEXT,
    volume_id      TEXT,
    total_bytes    INTEGER,
    available_bytes INTEGER,
    used_bytes     INTEGER
);
CREATE INDEX IF NOT EXISTS idx_volume_obs ON volume_snapshot (observation_id);
";

/// v3: runtime observation (REQ-RUN-01/04).
/// - `process_snapshot.cpu_time_ms`: cumulative CPU time so interval usage
///   can be derived between observations (nullable; older rows stay NULL).
/// - `interface_snapshot`: latest NIC state/counters per observation.
const SCHEMA_V3: &str = "
CREATE TABLE IF NOT EXISTS interface_snapshot (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    observation_id TEXT NOT NULL REFERENCES observations(observation_id),
    ifname         TEXT NOT NULL,
    link_state     TEXT,
    if_kind        TEXT,
    rx_bytes       INTEGER,
    tx_bytes       INTEGER
);
CREATE INDEX IF NOT EXISTS idx_interface_obs ON interface_snapshot (observation_id);
";

/// v4: read-path performance + stored WSL→Windows host capacity
/// (Issue #102, REQ-WSL-02/03/04).
/// - `observation_id` indexes on `samples`, `storage_inventory`, and
///   `connectivity`: read commands fetch rows per observation, and
///   without these every lookup was a full table scan.
/// - `wsl_host_state`: single-row snapshot written by the WSL system
///   collector; read commands replay it and never spawn `res.exe`.
const SCHEMA_V4: &str = "
CREATE INDEX IF NOT EXISTS idx_samples_observation
    ON samples (observation_id);
CREATE INDEX IF NOT EXISTS idx_inventory_observation
    ON storage_inventory (observation_id);
CREATE INDEX IF NOT EXISTS idx_connectivity_observation
    ON connectivity (observation_id);

CREATE TABLE IF NOT EXISTS wsl_host_state (
    id           INTEGER PRIMARY KEY CHECK (id = 1),
    status       TEXT NOT NULL,
    reason       TEXT,
    volumes_json TEXT NOT NULL,
    vhdx_json    TEXT NOT NULL,
    fetched_at   INTEGER NOT NULL
);
";

/// Apply pending migrations. Writer connections only.
pub(crate) fn migrate(conn: &Connection) -> StorageResult<()> {
    conn.execute_batch(SCHEMA_V1)
        .map_err(|e| super::StorageError::Migration(e.to_string()))?;
    conn.execute_batch(SCHEMA_V2)
        .map_err(|e| super::StorageError::Migration(e.to_string()))?;
    conn.execute_batch(SCHEMA_V3)
        .map_err(|e| super::StorageError::Migration(e.to_string()))?;
    conn.execute_batch(SCHEMA_V4)
        .map_err(|e| super::StorageError::Migration(e.to_string()))?;
    // SQLite has no ADD COLUMN IF NOT EXISTS; check first.
    let has_cpu_time: bool = conn
        .prepare("PRAGMA table_info(process_snapshot)")
        .and_then(|mut s| {
            s.query_map([], |r| r.get::<_, String>(1))
                .map(|mut rows| rows.any(|r| r.map(|n| n == "cpu_time_ms").unwrap_or(false)))
        })
        .map_err(|e| super::StorageError::Migration(e.to_string()))?;
    if !has_cpu_time {
        conn.execute(
            "ALTER TABLE process_snapshot ADD COLUMN cpu_time_ms INTEGER",
            [],
        )
        .map_err(|e| super::StorageError::Migration(e.to_string()))?;
    }
    conn.execute(
        "INSERT OR REPLACE INTO schema_meta (key, value) VALUES ('schema_version', ?1)",
        [SCHEMA_VERSION.to_string()],
    )
    .map_err(|e| super::StorageError::Migration(e.to_string()))?;
    Ok(())
}

/// Read the stored schema version; 0 when the meta table is absent.
pub(crate) fn stored_schema_version(conn: &Connection) -> StorageResult<u32> {
    let exists: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='schema_meta'",
            [],
            |r| r.get(0),
        )
        .map_err(super::StorageError::from)?;
    if exists == 0 {
        return Ok(0);
    }
    let v: Option<String> = conn
        .query_row(
            "SELECT value FROM schema_meta WHERE key='schema_version'",
            [],
            |r| r.get(0),
        )
        .ok();
    Ok(v.and_then(|s| s.parse().ok()).unwrap_or(0))
}
