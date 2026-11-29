//! `config.toml` schema, loading, validation, and path expansion.
//!
//! Contract: `docs/specs/configuration.md` (REQ-CFG-01/02).
//! Invalid configuration is reported explicitly; it is never silently
//! replaced by defaults.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Current on-disk configuration schema version.
pub const CONFIG_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub schema_version: u32,
    pub identity: Option<IdentityConfig>,
    pub collection: CollectionConfig,
    pub storage: StorageConfig,
    pub thresholds: ThresholdConfig,
    pub notification: NotificationConfig,
    pub inventory: InventoryConfig,
    pub ssh: SshConfig,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdentityConfig {
    /// Stable per-device identifier generated at install time.
    pub device_id: Option<String>,
    /// Stable identifier of this observation environment (1 DB = 1 env).
    pub environment_id: Option<String>,
    /// Physical host identifier shared across e.g. Windows and its WSL guest.
    pub host_environment_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CollectionConfig {
    pub system: CategorySchedule,
    pub runtime: CategorySchedule,
    pub inventory: CategorySchedule,
    pub connectivity: CategorySchedule,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CategorySchedule {
    pub enabled: bool,
    /// Period between scheduled runs, in seconds.
    pub interval_seconds: u64,
    /// Maximum allowed duration of one collection run, in seconds.
    pub deadline_seconds: u64,
}

impl Default for CategorySchedule {
    fn default() -> Self {
        Self {
            enabled: true,
            interval_seconds: 0,
            deadline_seconds: 0,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StorageConfig {
    /// Primary DB size budget in MiB.
    pub db_budget_mib: u64,
    /// Whole data-directory budget in MiB (aux files included).
    pub total_budget_mib: u64,
    /// Failsafe: pause samples/inventory writes when free space drops below
    /// this many MiB (default = 2 * total_budget_mib per REQ-DATA-16).
    pub failsafe_min_free_mib: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ThresholdConfig {
    pub disk: DiskThresholds,
    pub memory: MemoryThresholds,
    pub cpu: CpuThresholds,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DiskThresholds {
    /// Warning when available space is at or below this many GiB ...
    pub warn_free_gib: f64,
    /// ... or at or below this percentage of total capacity.
    pub warn_free_pct: f64,
    pub crit_free_gib: f64,
    pub crit_free_pct: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MemoryThresholds {
    pub warn_available_mib: u64,
    pub warn_available_pct: f64,
    pub crit_available_mib: u64,
    pub crit_available_pct: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CpuThresholds {
    /// CPU_SUSTAINED_HIGH fires when all recent fresh observations are at or
    /// above this percentage.
    pub sustained_pct: f64,
    /// Number of consecutive fresh observations required.
    pub sustained_observations: u32,
    /// Maximum allowed gap between adjacent observations, as a multiple of
    /// the collection interval.
    pub max_gap_interval_multiple: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NotificationConfig {
    /// Minimum minutes between notification checks.
    pub min_check_interval_minutes: u64,
    /// Re-notification interval for ongoing critical findings, in minutes.
    pub critical_renotify_minutes: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct InventoryConfig {
    // Empty vecs must not serialize as `roots = []`: that key collides
    // with the documented `[[inventory.roots]]` array-of-tables syntax
    // (Issue #46).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roots: Vec<InventoryRoot>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InventoryRoot {
    /// Directory to scan. Supports `~` and `$VAR`/`${VAR}` expansion.
    pub path: PathBuf,
    /// Optional human label shown in reports.
    pub label: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SshConfig {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<SshHost>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SshHost {
    /// Host alias resolved through the user's existing SSH configuration.
    pub host: String,
    /// Remote command used for the reachability probe.
    #[serde(default = "default_probe_command")]
    pub probe_command: String,
}

fn default_probe_command() -> String {
    "true".to_string()
}

#[derive(Debug)]
pub enum ConfigError {
    /// File does not exist; caller decides whether that is acceptable.
    Missing,
    Io(String),
    /// Parse or validation failure; reported verbatim, never defaulted over.
    Invalid(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => write!(f, "config file not found"),
            Self::Io(e) => write!(f, "config I/O error: {e}"),
            Self::Invalid(e) => write!(f, "invalid config: {e}"),
        }
    }
}

impl std::error::Error for ConfigError {}

impl Default for CollectionConfig {
    fn default() -> Self {
        Self {
            system: CategorySchedule {
                enabled: true,
                interval_seconds: 300,
                deadline_seconds: 3,
            },
            runtime: CategorySchedule {
                enabled: true,
                interval_seconds: 600,
                deadline_seconds: 10,
            },
            inventory: CategorySchedule {
                enabled: true,
                interval_seconds: 3600,
                deadline_seconds: 60,
            },
            connectivity: CategorySchedule {
                enabled: true,
                interval_seconds: 900,
                deadline_seconds: 10,
            },
        }
    }
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            db_budget_mib: 16,
            total_budget_mib: 32,
            failsafe_min_free_mib: 64,
        }
    }
}

impl Default for DiskThresholds {
    fn default() -> Self {
        Self {
            warn_free_gib: 20.0,
            warn_free_pct: 10.0,
            crit_free_gib: 5.0,
            crit_free_pct: 2.0,
        }
    }
}

impl Default for MemoryThresholds {
    fn default() -> Self {
        Self {
            warn_available_mib: 2048,
            warn_available_pct: 10.0,
            crit_available_mib: 512,
            crit_available_pct: 3.0,
        }
    }
}

impl Default for CpuThresholds {
    fn default() -> Self {
        Self {
            sustained_pct: 85.0,
            sustained_observations: 3,
            max_gap_interval_multiple: 2,
        }
    }
}

impl Default for NotificationConfig {
    fn default() -> Self {
        Self {
            min_check_interval_minutes: 15,
            critical_renotify_minutes: 60,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            schema_version: CONFIG_SCHEMA_VERSION,
            identity: None,
            collection: CollectionConfig::default(),
            storage: StorageConfig::default(),
            thresholds: ThresholdConfig::default(),
            notification: NotificationConfig::default(),
            inventory: InventoryConfig::default(),
            ssh: SshConfig::default(),
        }
    }
}

impl Config {
    /// Load and validate `config.toml`. Missing file -> `ConfigError::Missing`.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                ConfigError::Missing
            } else {
                ConfigError::Io(e.to_string())
            }
        })?;
        Self::parse(&text)
    }

    /// Load if present, otherwise return defaults marked as not loaded.
    pub fn load_or_default(path: &Path) -> Result<(Self, bool), ConfigError> {
        match Self::load(path) {
            Ok(c) => Ok((c, true)),
            Err(ConfigError::Missing) => Ok((Self::default(), false)),
            Err(e) => Err(e),
        }
    }

    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let cfg: Self = toml::from_str(text).map_err(|e| ConfigError::Invalid(e.to_string()))?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// Semantic checks beyond the type schema.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.schema_version != CONFIG_SCHEMA_VERSION {
            return Err(ConfigError::Invalid(format!(
                "unsupported schema_version {} (expected {CONFIG_SCHEMA_VERSION})",
                self.schema_version
            )));
        }
        let mut problems = Vec::new();
        for (name, s) in [
            ("system", &self.collection.system),
            ("runtime", &self.collection.runtime),
            ("inventory", &self.collection.inventory),
            ("connectivity", &self.collection.connectivity),
        ] {
            if s.enabled && (s.interval_seconds == 0 || s.deadline_seconds == 0) {
                problems.push(format!(
                    "collection.{name}: interval_seconds and deadline_seconds must be > 0"
                ));
            }
        }
        if self.storage.db_budget_mib == 0 || self.storage.total_budget_mib == 0 {
            problems.push("storage budgets must be > 0".to_string());
        }
        if self.thresholds.cpu.sustained_observations == 0 {
            problems.push("thresholds.cpu.sustained_observations must be > 0".to_string());
        }
        for (i, root) in self.inventory.roots.iter().enumerate() {
            if root.path.as_os_str().is_empty() {
                problems.push(format!("inventory.roots[{i}].path is empty"));
            }
        }
        for (i, host) in self.ssh.hosts.iter().enumerate() {
            if host.host.trim().is_empty() {
                problems.push(format!("ssh.hosts[{i}].host is empty"));
            }
            if host.probe_command.trim().is_empty() {
                problems.push(format!("ssh.hosts[{i}].probe_command is empty"));
            }
        }
        if problems.is_empty() {
            Ok(())
        } else {
            Err(ConfigError::Invalid(problems.join("; ")))
        }
    }

    /// Serialize to TOML for `setup`/config writers.
    pub fn to_toml(&self) -> Result<String, toml::ser::Error> {
        toml::to_string_pretty(self)
    }

    /// Expand `~` and `$VAR`/`${VAR}` in a configured path (REQ-CFG-02).
    pub fn expand_path(path: &Path) -> PathBuf {
        expand_tilde_and_env(path)
    }
}

fn expand_tilde_and_env(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    let mut out = String::with_capacity(s.len());
    let mut rest: &str = &s;

    // Leading `~` or `~/` expands to the user home directory.
    if let Some(stripped) = rest.strip_prefix("~/") {
        if let Some(home) = home_dir() {
            out.push_str(&home.to_string_lossy());
            out.push(std::path::MAIN_SEPARATOR);
            rest = stripped;
        } else if let Some(stripped) = rest.strip_prefix('~') {
            rest = stripped;
        }
    } else if rest == "~" && home_dir().is_some() {
        return home_dir().unwrap();
    }

    // `$VAR` / `${VAR}` environment expansion.
    while let Some(pos) = rest.find('$') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 1..];
        if let Some(braced) = after.strip_prefix('{')
            && let Some(end) = braced.find('}')
        {
            let name = &braced[..end];
            out.push_str(&env_var(name).unwrap_or_default());
            rest = &braced[end + 1..];
            continue;
        }
        let name_len = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(after.len());
        if name_len == 0 {
            out.push('$');
            rest = after;
        } else {
            let name = &after[..name_len];
            out.push_str(&env_var(name).unwrap_or_default());
            rest = &after[name_len..];
        }
    }
    out.push_str(rest);
    PathBuf::from(out)
}

fn env_var(name: &str) -> Option<String> {
    // Windows-style %VAR% is not expanded here; `$VAR`/`${VAR}` only.
    std::env::var(name).ok()
}

fn home_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        if let Some(p) = std::env::var_os("USERPROFILE") {
            return Some(PathBuf::from(p));
        }
    }
    std::env::var_os("HOME").map(PathBuf::from)
}

/// Convenience: expanded inventory roots as (path, label) pairs.
pub fn expanded_inventory_roots(cfg: &Config) -> Vec<(PathBuf, Option<String>)> {
    cfg.inventory
        .roots
        .iter()
        .map(|r| (Config::expand_path(&r.path), r.label.clone()))
        .collect()
}

/// Serialize identity fields back into the config (used by setup paths).
pub fn ensure_identity(cfg: &mut Config) {
    let identity = cfg.identity.get_or_insert_with(IdentityConfig::default);
    if identity.device_id.is_none() {
        identity.device_id = Some(uuid::Uuid::new_v4().to_string());
    }
    if identity.environment_id.is_none() {
        identity.environment_id = Some(uuid::Uuid::new_v4().to_string());
    }
    if identity.host_environment_id.is_none() {
        identity.host_environment_id = Some(uuid::Uuid::new_v4().to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_spec_intervals() {
        let cfg = Config::default();
        assert_eq!(cfg.collection.system.interval_seconds, 300);
        assert_eq!(cfg.collection.system.deadline_seconds, 3);
        assert_eq!(cfg.collection.runtime.interval_seconds, 600);
        assert_eq!(cfg.collection.inventory.interval_seconds, 3600);
        assert_eq!(cfg.collection.connectivity.interval_seconds, 900);
        assert_eq!(cfg.storage.db_budget_mib, 16);
        assert_eq!(cfg.storage.total_budget_mib, 32);
        assert_eq!(cfg.storage.failsafe_min_free_mib, 64);
        assert_eq!(cfg.thresholds.disk.warn_free_gib, 20.0);
        assert_eq!(cfg.thresholds.cpu.sustained_observations, 3);
        assert_eq!(cfg.notification.min_check_interval_minutes, 15);
    }

    #[test]
    fn minimal_config_parses_to_defaults() {
        let cfg = Config::parse("schema_version = 1\n").unwrap();
        assert_eq!(cfg.collection.system.interval_seconds, 300);
        assert!(cfg.inventory.roots.is_empty());
        assert!(cfg.ssh.hosts.is_empty());
    }

    #[test]
    fn unknown_field_is_rejected() {
        let err = Config::parse("schema_version = 1\nbogus = 1\n").unwrap_err();
        assert!(matches!(err, ConfigError::Invalid(_)));
    }

    #[test]
    fn wrong_schema_version_is_rejected() {
        let err = Config::parse("schema_version = 99\n").unwrap_err();
        assert!(err.to_string().contains("schema_version"));
    }

    #[test]
    fn invalid_interval_is_rejected() {
        let text = "schema_version = 1\n[collection.system]\ninterval_seconds = 0\n";
        assert!(Config::parse(text).is_err());
    }

    #[test]
    fn ssh_host_defaults_probe_command() {
        let text = "schema_version = 1\n[[ssh.hosts]]\nhost = \"devbox\"\n";
        let cfg = Config::parse(text).unwrap();
        assert_eq!(cfg.ssh.hosts[0].probe_command, "true");
    }

    #[test]
    fn serialized_config_accepts_documented_array_of_tables() {
        // Issue #46: empty roots/hosts must not serialize as
        // `roots = []`/`hosts = []`, which collides with the documented
        // `[[inventory.roots]]`/`[[ssh.hosts]]` syntax on re-parse.
        let cfg = Config::default();
        let text = toml::to_string(&cfg).unwrap();
        assert!(!text.contains("roots = []"));
        assert!(!text.contains("hosts = []"));
        let extended = format!(
            "{text}\n[[inventory.roots]]\npath = \"~/projects\"\n\n\
             [[ssh.hosts]]\nhost = \"devbox\"\n"
        );
        let reparsed = Config::parse(&extended).unwrap();
        assert_eq!(
            reparsed.inventory.roots[0].path,
            PathBuf::from("~/projects")
        );
        assert_eq!(reparsed.ssh.hosts[0].host, "devbox");
    }

    #[test]
    fn ensure_identity_generates_stable_ids() {
        let mut cfg = Config::default();
        ensure_identity(&mut cfg);
        let first = cfg.identity.clone().unwrap();
        assert!(first.device_id.is_some());
        assert!(first.environment_id.is_some());
        assert!(first.host_environment_id.is_some());
        ensure_identity(&mut cfg);
        assert_eq!(cfg.identity.unwrap().device_id, first.device_id);
    }

    #[test]
    fn expand_path_tilde_and_env() {
        // SAFETY: test-only process env mutation before parallel reads.
        unsafe { std::env::set_var("RES_TEST_EXPAND", "expanded") };
        let p = Config::expand_path(Path::new("$RES_TEST_EXPAND/sub"));
        assert_eq!(p, PathBuf::from("expanded/sub"));
        let p = Config::expand_path(Path::new("${RES_TEST_EXPAND}/x"));
        assert_eq!(p, PathBuf::from("expanded/x"));
    }
}
