//! Domain types mirroring the logical model (spec §3.3, §3.4).
//! Timestamps are UTC epoch milliseconds; durations use monotonic clocks
//! in-process and are stored as `duration_ms`.

use serde::{Deserialize, Serialize};

/// Observation categories (spec §4.1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    #[default]
    System,
    Runtime,
    Inventory,
    Connectivity,
}

impl Category {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Runtime => "runtime",
            Self::Inventory => "inventory",
            Self::Connectivity => "connectivity",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "system" => Self::System,
            "runtime" => Self::Runtime,
            "inventory" => Self::Inventory,
            "connectivity" => Self::Connectivity,
            _ => return None,
        })
    }
}

/// Batch outcome recorded on the observation and `collection_state`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    #[default]
    Success,
    Partial,
    Failed,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Partial => "partial",
            Self::Failed => "failed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "success" => Self::Success,
            "partial" => Self::Partial,
            "failed" => Self::Failed,
            _ => return None,
        })
    }
}

/// Whether a value could be obtained at all (REQ-DATA-11/13).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Availability {
    Available,
    Unavailable,
    Unsupported,
}

impl Availability {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Unavailable => "unavailable",
            Self::Unsupported => "unsupported",
        }
    }
}

/// Age of the underlying observation relative to its category deadline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Freshness {
    Fresh,
    Stale,
    Unknown,
}

impl Freshness {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fresh => "fresh",
            Self::Stale => "stale",
            Self::Unknown => "unknown",
        }
    }
}

/// Header row of one observation batch.
#[derive(Clone, Debug, Default)]
pub struct Observation {
    pub observation_id: String,
    pub category: Category,
    /// Scope discriminator, e.g. `local`, a connectivity target group, or an
    /// inventory root key. One `collection_state` row per (category, scope).
    pub scope_key: String,
    /// UTC epoch milliseconds when collection started.
    pub started_at: i64,
    /// UTC epoch milliseconds when collection finished.
    pub finished_at: i64,
    pub outcome: Outcome,
    pub error_code: Option<String>,
    pub duration_ms: i64,
}

/// One numeric sample point.
#[derive(Clone, Debug)]
pub struct Sample {
    pub metric: String,
    pub resource_key: String,
    /// UTC epoch milliseconds of the observation itself.
    pub observed_at: i64,
    /// `None` means unavailable — never coerced to zero (REQ-DATA-13).
    pub value: Option<f64>,
    pub unit: Option<String>,
    /// e.g. `exact`, `estimated`; opaque to storage.
    pub quality: Option<String>,
}

/// One storage inventory entry (REQ-INV-*).
#[derive(Clone, Debug)]
pub struct InventoryEntry {
    pub root_key: String,
    pub path: String,
    /// Deterministic class, e.g. `rust-build-artifact`, `other`.
    pub category: String,
    pub apparent_bytes: Option<i64>,
    pub allocated_bytes: Option<i64>,
    pub size_quality: Option<String>,
    pub last_modified_at: Option<i64>,
}

/// One observed storage volume (REQ-SYS-01). Numeric capacity is also
/// mirrored into `samples` for history; this row keeps descriptive fields.
#[derive(Clone, Debug)]
pub struct VolumeEntry {
    /// Stable key within the observation, e.g. the mount point.
    pub volume_key: String,
    pub mount_point: String,
    pub fs_type: Option<String>,
    /// Platform volume identity (e.g. device path, volume serial).
    pub volume_id: Option<String>,
    pub total_bytes: Option<i64>,
    pub available_bytes: Option<i64>,
    pub used_bytes: Option<i64>,
}

/// One process snapshot row. Command line and environment are never stored
/// (REQ-SEC-02). `cpu_time_ms` is the cumulative CPU time in milliseconds;
/// `cpu_usage` is the interval percentage derived by the collector.
#[derive(Clone, Debug, Default)]
pub struct ProcessEntry {
    pub pid: i64,
    pub process_started_at: Option<i64>,
    pub parent_pid: Option<i64>,
    pub process_name: Option<String>,
    pub executable_path: Option<String>,
    pub working_directory: Option<String>,
    /// CPU percent of one logical processor over the interval since the
    /// previous observation; `None` on first observation or PID reuse.
    pub cpu_usage: Option<f64>,
    pub memory_bytes: Option<i64>,
    /// Cumulative CPU time in milliseconds (platform counter units
    /// normalized); `None` when the OS does not expose it.
    pub cpu_time_ms: Option<i64>,
}

/// Read model of a `process_snapshot` row.
#[derive(Clone, Debug, Default)]
pub struct ProcessRow {
    pub pid: i64,
    pub process_started_at: Option<i64>,
    pub parent_pid: Option<i64>,
    pub process_name: Option<String>,
    pub executable_path: Option<String>,
    pub working_directory: Option<String>,
    pub cpu_usage: Option<f64>,
    pub memory_bytes: Option<i64>,
    pub cpu_time_ms: Option<i64>,
}

/// One network interface snapshot row (REQ-RUN-04). Counters are
/// cumulative octets since interface creation; deltas are derived by
/// readers. Per-interface rows only — never summed across interfaces.
#[derive(Clone, Debug, Default)]
pub struct InterfaceEntry {
    pub ifname: String,
    /// OS link state, e.g. `up`/`down`/`unknown`; `None` when unavailable.
    pub link_state: Option<String>,
    /// Coarse class, e.g. `physical`/`loopback`/`virtual`/`tunnel`.
    pub if_kind: Option<String>,
    pub rx_bytes: Option<i64>,
    pub tx_bytes: Option<i64>,
}

/// Read model of an `interface_snapshot` row.
#[derive(Clone, Debug, Default)]
pub struct InterfaceRow {
    pub ifname: String,
    pub link_state: Option<String>,
    pub if_kind: Option<String>,
    pub rx_bytes: Option<i64>,
    pub tx_bytes: Option<i64>,
}

/// Read model of a `port_snapshot` row.
#[derive(Clone, Debug, Default)]
pub struct PortRow {
    pub protocol: String,
    pub local_address: String,
    pub local_port: i64,
    pub socket_state: String,
    pub pid: Option<i64>,
    pub process_started_at: Option<i64>,
}

/// One port snapshot row (TCP LISTEN / UDP bind).
#[derive(Clone, Debug, Default)]
pub struct PortEntry {
    pub protocol: String,
    pub local_address: String,
    pub local_port: i64,
    pub socket_state: String,
    pub pid: Option<i64>,
    pub process_started_at: Option<i64>,
}

/// One connectivity probe result.
#[derive(Clone, Debug)]
pub struct ConnectivityResult {
    pub target_key: String,
    pub probe_kind: String,
    /// Status class per REQ-CON-05.
    pub status: String,
    pub duration_ms: Option<i64>,
    pub error_code: Option<String>,
    pub consecutive_failures: i64,
    pub next_probe_at: Option<i64>,
}

/// Latest *real* probe status per target (`not_checked` deferral rows
/// excluded) — the input for SSH_* diagnostics.
#[derive(Clone, Debug)]
pub struct ConnectivityStatus {
    pub target_key: String,
    pub status: String,
    pub consecutive_failures: i64,
    pub next_probe_at: Option<i64>,
    /// `finished_at` of the observation that produced the row.
    pub observed_at: i64,
}

/// WSL→Windows host capacity snapshot committed with a `system` batch
/// (Issue #102, REQ-WSL-02/03/04). `volumes_json`/`vhdx_json` hold the
/// serialized `wsl::WinVolume` list and `wsl::VhdxCorrelation` object;
/// storage stays format-agnostic so the wsl module owns the shape.
#[derive(Clone, Debug)]
pub struct WslHostEntry {
    /// `ok` | `unavailable` (never `not_applicable` — non-WSL stores nothing).
    pub status: String,
    pub reason: Option<String>,
    pub volumes_json: String,
    pub vhdx_json: String,
    /// WSL-side collection time (UTC epoch ms) — kept distinct from the
    /// Windows-side per-volume `observed_at` inside `volumes_json`
    /// (REQ-WSL-04).
    pub fetched_at: i64,
}

/// Read model of the single-row `wsl_host_state` table.
#[derive(Clone, Debug)]
pub struct WslHostStateRow {
    pub status: String,
    pub reason: Option<String>,
    pub volumes_json: String,
    pub vhdx_json: String,
    pub fetched_at: i64,
}

/// Per-category large-entry summary over one observation's inventory:
/// match count, apparent-byte total, and the largest rows. Diagnostics
/// use this so read paths never load every inventory row (Issue #102).
#[derive(Clone, Debug, Default)]
pub struct InventoryLargeSummary {
    pub count: u64,
    pub apparent_bytes_total: i64,
    pub top_rows: Vec<InventoryRow>,
}

/// A complete observation batch. All rows commit atomically or not at all
/// (REQ-DATA-08).
#[derive(Clone, Debug, Default)]
pub struct ObservationBatch {
    pub observation: Observation,
    pub samples: Vec<Sample>,
    pub volumes: Vec<VolumeEntry>,
    pub inventory: Vec<InventoryEntry>,
    pub processes: Vec<ProcessEntry>,
    pub ports: Vec<PortEntry>,
    pub interfaces: Vec<InterfaceEntry>,
    pub connectivity: Vec<ConnectivityResult>,
    /// Stored WSL→Windows host capacity snapshot; `Some` only on WSL
    /// system batches (Issue #102).
    pub wsl_host: Option<WslHostEntry>,
    /// When the next scheduled run of this (category, scope) is due.
    pub next_due_at: Option<i64>,
}

/// Read model of `collection_state`.
#[derive(Clone, Debug)]
pub struct CollectionState {
    pub category: Category,
    pub scope_key: String,
    pub last_attempt_at: Option<i64>,
    pub last_success_at: Option<i64>,
    pub latest_observation_id: Option<String>,
    pub last_outcome: Option<Outcome>,
    pub next_due_at: Option<i64>,
}

/// The single observation environment row (1 DB = 1 environment).
#[derive(Clone, Debug)]
pub struct EnvironmentRecord {
    pub device_id: String,
    pub environment_id: String,
    pub host_environment_id: Option<String>,
    pub hostname: Option<String>,
    pub platform: String,
    pub architecture: String,
    /// UTC epoch milliseconds when the environment was registered.
    pub created_at: i64,
}

/// Read model of an `observations` row.
#[derive(Clone, Debug)]
pub struct ObservationRow {
    pub observation_id: String,
    pub category: Category,
    pub scope_key: String,
    pub started_at: i64,
    pub finished_at: i64,
    pub outcome: Outcome,
    pub error_code: Option<String>,
    pub duration_ms: i64,
}

/// Read model of a `samples` row.
#[derive(Clone, Debug)]
pub struct SamplePoint {
    pub metric: String,
    pub resource_key: String,
    pub observed_at: i64,
    pub value: Option<f64>,
    pub unit: Option<String>,
    pub quality: Option<String>,
}

/// Aggregate statistics over sample points in a window (REQ-SYS-04).
#[derive(Clone, Debug)]
pub struct SampleStats {
    pub count: u64,
    pub min: Option<f64>,
    pub max: Option<f64>,
    /// Arithmetic mean of sample values — NOT time-weighted (spec §5.3).
    pub avg: Option<f64>,
    pub first_value: Option<f64>,
    pub last_value: Option<f64>,
    pub first_at: Option<i64>,
    pub last_at: Option<i64>,
}

impl SampleStats {
    /// Period change = last - first observed value.
    pub fn delta(&self) -> Option<f64> {
        match (self.first_value, self.last_value) {
            (Some(a), Some(b)) => Some(b - a),
            _ => None,
        }
    }
}

/// Read model of a `storage_inventory` row.
#[derive(Clone, Debug, Default)]
pub struct InventoryRow {
    pub root_key: String,
    pub path: String,
    pub category: String,
    pub apparent_bytes: Option<i64>,
    pub allocated_bytes: Option<i64>,
    pub size_quality: Option<String>,
    pub last_modified_at: Option<i64>,
}

/// Read model of a `volume_snapshot` row.
#[derive(Clone, Debug)]
pub struct VolumeRow {
    pub volume_key: String,
    pub mount_point: String,
    pub fs_type: Option<String>,
    pub volume_id: Option<String>,
    pub total_bytes: Option<i64>,
    pub available_bytes: Option<i64>,
    pub used_bytes: Option<i64>,
}
