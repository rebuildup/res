//! Lifecycle commands: `setup`, `doctor`, `uninstall` (REQ-OPS-01/02/03).
//!
//! Contract: `docs/specs/lifecycle.md`. `setup` initializes config/data/DB
//! and registers the OS scheduler idempotently; `doctor` performs
//! side-effect-free health checks; `uninstall` removes only the scheduler
//! registration (and optionally the data directory), never other tools'
//! registrations or settings.

use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::config::{self, Config, ConfigError};
use crate::output::{self, AppResult, Envelope, EnvironmentInfo, ExitCode, Failure};
use crate::paths::{self, ResDirs};
use crate::scheduler;
use crate::storage::{Db, StorageError};

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn storage_failure(e: StorageError) -> Failure {
    Failure::new(crate::storage::exit_code_for(&e), e.to_string())
}

fn emit_lifecycle(
    json: bool,
    cfg: &Config,
    data: serde_json::Value,
    human: impl FnOnce(),
) -> AppResult<ExitCode> {
    if json {
        let env = EnvironmentInfo::current(cfg.identity.as_ref());
        let mut envl = Envelope::new(env, data);
        // REQ-SEC-03: sanitize machine-readable payload too.
        output::sanitize_json(&mut envl.data);
        println!(
            "{}",
            envl.to_json()
                .map_err(|e| Failure::runtime(e.to_string()))?
        );
    } else {
        human();
    }
    Ok(ExitCode::Ok)
}

/// Load config for lifecycle commands. `Ok(None)` means the file is
/// missing so `doctor` can say "not configured" instead of failing.
fn load_config(dirs: &ResDirs) -> Result<Option<Config>, Failure> {
    match Config::load(&dirs.config_path()) {
        Ok(c) => Ok(Some(c)),
        Err(ConfigError::Missing) => Ok(None),
        Err(e) => Err(Failure::runtime(format!("config: {e}"))),
    }
}

// ------------------------------------------------------------------ setup

pub fn run_setup(json: bool) -> AppResult<ExitCode> {
    let dirs = paths::resolve_dirs();
    for d in [
        dirs.data_dir.clone(),
        dirs.config_dir.clone(),
        dirs.locks_dir(),
        dirs.ephemeral_dir(),
    ] {
        std::fs::create_dir_all(&d)
            .map_err(|e| Failure::runtime(format!("create {}: {e}", d.display())))?;
    }

    // Config: create with identity when missing; fill identity when an
    // existing file predates it. Never overwrite other user settings.
    let config_path = dirs.config_path();
    let (mut cfg, config_created) = match load_config(&dirs)? {
        Some(c) => (c, false),
        None => (Config::default(), true),
    };
    let had_identity = cfg.identity.is_some();
    config::ensure_identity(&mut cfg);
    cfg.validate()
        .map_err(|e| Failure::runtime(format!("config invalid: {e}")))?;
    if config_created || !had_identity {
        let text = cfg
            .to_toml()
            .map_err(|e| Failure::runtime(format!("serialize config: {e}")))?;
        std::fs::write(&config_path, text)
            .map_err(|e| Failure::runtime(format!("write {}: {e}", config_path.display())))?;
    }

    // DB initialization: open_writer runs schema migrations; registering
    // the environment row makes `doctor`/`status` meaningful immediately.
    let db = Db::open_writer(&dirs.db_path()).map_err(storage_failure)?;
    let schema_version = db.schema_version().map_err(storage_failure)?;
    crate::collector::register_environment(&db, &cfg).map_err(storage_failure)?;
    drop(db);

    // Scheduler registration (idempotent). An unsupported platform or a
    // failed registration is reported, not hidden — setup still completes
    // the local initialization so the user can fix and re-run.
    // A temporary HOME (agent-session scratch space) would leave the
    // registration pointing at paths that vanish with the session
    // (Issue #128), so registration is skipped rather than creating a
    // silently broken job.
    let sched = scheduler::detect();
    let home_temporary = paths::home_is_temporary();
    let scheduler_result = if home_temporary {
        Err("HOME is a temporary directory; scheduler registration skipped — re-run `res setup` from a regular session".to_string())
    } else {
        sched.register(&dirs)
    };

    let enabled: Vec<&str> = [
        ("system", cfg.collection.system.enabled),
        ("runtime", cfg.collection.runtime.enabled),
        ("inventory", cfg.collection.inventory.enabled),
        ("connectivity", cfg.collection.connectivity.enabled),
    ]
    .into_iter()
    .filter(|(_, e)| *e)
    .map(|(n, _)| n)
    .collect();

    let data = serde_json::json!({
        "config_path": config_path,
        "config_created": config_created,
        "data_dir": dirs.data_dir,
        "db_path": dirs.db_path(),
        "schema_version": schema_version,
        "scheduler": {
            "kind": sched.kind_name(),
            "registration": scheduler::REGISTRATION_NAME,
            "result": scheduler_result.as_ref().ok(),
            "error": scheduler_result.as_ref().err(),
        },
        "home_temporary": home_temporary,
        "enabled_categories": enabled,
    });

    emit_lifecycle(json, &cfg, data, || {
        println!("res setup");
        println!(
            "  config: {} ({})",
            config_path.display(),
            if config_created {
                "created"
            } else {
                "existing"
            }
        );
        println!("  data:   {}", dirs.data_dir.display());
        println!(
            "  db:     {} (schema v{})",
            dirs.db_path().display(),
            schema_version
        );
        println!("  scheduler: {}", sched.kind_name());
        if home_temporary {
            println!("    warning: HOME looks like a temporary directory");
        }
        match &scheduler_result {
            Ok(detail) => println!("    registered: {detail}"),
            Err(e) => println!("    registration failed: {e}"),
        }
        println!("  enabled categories: {}", enabled.join(", "));
    })
}

// ----------------------------------------------------------------- doctor

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum CheckStatus {
    Ok,
    Warn,
    Fail,
    Unknown,
}

#[derive(Serialize)]
struct Check {
    name: &'static str,
    status: CheckStatus,
    detail: String,
}

fn dir_size(path: &std::path::Path) -> u64 {
    let mut total = 0u64;
    if let Ok(entries) = std::fs::read_dir(path) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                total += dir_size(&p);
            } else if let Ok(m) = std::fs::metadata(&p) {
                total += m.len();
            }
        }
    }
    total
}

pub fn run_doctor(json: bool) -> AppResult<ExitCode> {
    let dirs = paths::resolve_dirs();
    let mut checks: Vec<Check> = Vec::new();
    let mut cfg_opt: Option<Config> = None;

    // CLI version.
    checks.push(Check {
        name: "cli_version",
        status: CheckStatus::Ok,
        detail: env!("CARGO_PKG_VERSION").to_string(),
    });

    // SQLite library version (from the query-side connection when the DB
    // exists; otherwise report the compiled-in version).
    let db_path = dirs.db_path();
    let db_exists = db_path.exists();
    let mut sqlite_version = rusqlite::version().to_string();
    let mut db_usable = false;
    if db_exists {
        match Db::open_query(&db_path) {
            Ok(db) => {
                db_usable = true;
                if let Ok(v) = db
                    .conn()
                    .query_row("SELECT sqlite_version()", [], |r| r.get::<_, String>(0))
                {
                    sqlite_version = v;
                }
            }
            Err(e) => {
                checks.push(Check {
                    name: "db_usable",
                    status: CheckStatus::Fail,
                    detail: format!("cannot open {}: {e}", db_path.display()),
                });
            }
        }
    }
    checks.push(Check {
        name: "sqlite_version",
        status: CheckStatus::Ok,
        detail: sqlite_version,
    });
    if db_usable && !checks.iter().any(|c| c.name == "db_usable") {
        checks.push(Check {
            name: "db_usable",
            status: CheckStatus::Ok,
            detail: format!("{} (schema v{})", db_path.display(), {
                Db::open_query(&db_path)
                    .and_then(|d| d.schema_version())
                    .unwrap_or(0)
            }),
        });
    } else if !db_exists {
        checks.push(Check {
            name: "db_usable",
            status: CheckStatus::Warn,
            detail: format!("{} does not exist (run res setup)", db_path.display()),
        });
    }

    // Config validity — an invalid file is a failed check, never an
    // abort (doctor is read-only diagnosis, REQ-OPS-02).
    match Config::load(&dirs.config_path()) {
        Ok(c) => {
            cfg_opt = Some(c);
            checks.push(Check {
                name: "config",
                status: CheckStatus::Ok,
                detail: format!("{} (valid)", dirs.config_path().display()),
            });
        }
        Err(ConfigError::Missing) => checks.push(Check {
            name: "config",
            status: CheckStatus::Warn,
            detail: format!("{} missing (defaults in use)", dirs.config_path().display()),
        }),
        Err(ConfigError::Invalid(e)) => checks.push(Check {
            name: "config",
            status: CheckStatus::Fail,
            detail: format!("{}: {e}", dirs.config_path().display()),
        }),
        Err(ConfigError::Io(e)) => checks.push(Check {
            name: "config",
            status: CheckStatus::Fail,
            detail: format!("{}: {e}", dirs.config_path().display()),
        }),
    }

    // Scheduler registration. `is_registered` only proves the OS knows
    // the job; `registration_drift` additionally verifies the recorded
    // paths still match the current canonical dirs (Issue #128).
    let sched = scheduler::detect();
    match sched.is_registered(&dirs) {
        Ok(true) => match sched.registration_drift(&dirs) {
            Ok(Some(detail)) => checks.push(Check {
                name: "scheduler",
                status: CheckStatus::Warn,
                detail,
            }),
            Ok(None) => checks.push(Check {
                name: "scheduler",
                status: CheckStatus::Ok,
                detail: format!(
                    "{} registered ({})",
                    sched.kind_name(),
                    scheduler::REGISTRATION_NAME
                ),
            }),
            Err(e) => checks.push(Check {
                name: "scheduler",
                status: CheckStatus::Unknown,
                detail: format!("registered but drift check failed: {e}"),
            }),
        },
        Ok(false) => checks.push(Check {
            name: "scheduler",
            status: CheckStatus::Warn,
            detail: format!("{}: not registered (run res setup)", sched.kind_name()),
        }),
        Err(e) => checks.push(Check {
            name: "scheduler",
            status: CheckStatus::Unknown,
            detail: e,
        }),
    }

    // Last measurement + errors + enabled categories need the DB.
    let mut last_success: Option<i64> = None;
    let mut failed_categories: Vec<String> = Vec::new();
    if let Ok(db) = Db::open_query(&db_path)
        && let Ok(states) = db.all_collection_states()
    {
        last_success = states.iter().filter_map(|s| s.last_success_at).max();
        failed_categories = states
            .iter()
            .filter(|s| s.last_outcome.map(|o| o.as_str()) == Some("failed"))
            // Orphaned scopes (state rows for scope keys the current
            // config can no longer emit) are not live failures.
            .filter(|s| {
                cfg_opt.as_ref().is_none_or(|c| {
                    crate::collector::expected_scope_keys(c, s.category).contains(&s.scope_key)
                })
            })
            .map(|s| format!("{}:{}", s.category.as_str(), s.scope_key))
            .collect();
        failed_categories.sort();
        failed_categories.dedup();
    }
    match last_success {
        Some(t) => {
            let age_min = (now_ms() - t).max(0) / 60_000;
            checks.push(Check {
                name: "last_measurement",
                status: CheckStatus::Ok,
                detail: format!("{} min ago", age_min),
            });
        }
        None => checks.push(Check {
            name: "last_measurement",
            status: CheckStatus::Warn,
            detail: "no successful observation recorded".to_string(),
        }),
    }
    checks.push(Check {
        name: "measurement_errors",
        status: if failed_categories.is_empty() {
            CheckStatus::Ok
        } else {
            CheckStatus::Warn
        },
        detail: if failed_categories.is_empty() {
            "none".to_string()
        } else {
            failed_categories.join(", ")
        },
    });

    // State storage capacity vs configured budgets.
    let cfg = cfg_opt.clone().unwrap_or_default();
    let data_bytes = dir_size(&dirs.data_dir);
    let budget = cfg.storage.total_budget_mib * 1024 * 1024;
    checks.push(Check {
        name: "storage_capacity",
        status: if budget > 0 && data_bytes > budget {
            CheckStatus::Warn
        } else {
            CheckStatus::Ok
        },
        detail: format!(
            "data dir {:.1} MiB / budget {} MiB",
            data_bytes as f64 / (1024.0 * 1024.0),
            cfg.storage.total_budget_mib
        ),
    });

    // REQ-DATA-16 failsafe state (Issue #88): a live probe so `doctor`
    // shows whether observation writes are currently paused.
    let failsafe = crate::capacity::failsafe_active(&db_path, &cfg.storage);
    checks.push(Check {
        name: "storage_failsafe",
        status: if failsafe {
            CheckStatus::Warn
        } else {
            CheckStatus::Ok
        },
        detail: if failsafe {
            "disk failsafe active — bulk writes paused".to_string()
        } else {
            "off".to_string()
        },
    });

    let enabled: Vec<String> = [
        ("system", cfg.collection.system.enabled),
        ("runtime", cfg.collection.runtime.enabled),
        ("inventory", cfg.collection.inventory.enabled),
        ("connectivity", cfg.collection.connectivity.enabled),
    ]
    .into_iter()
    .filter(|(_, e)| *e)
    .map(|(n, _)| n.to_string())
    .collect();
    checks.push(Check {
        name: "enabled_categories",
        status: CheckStatus::Ok,
        detail: if enabled.is_empty() {
            "none".to_string()
        } else {
            enabled.join(", ")
        },
    });

    let cfg_for_env = cfg_opt.clone().unwrap_or_default();
    let checks_json = serde_json::to_value(&checks).unwrap_or(serde_json::Value::Null);
    let data = serde_json::json!({
        "checks": checks_json,
        "data_dir": dirs.data_dir,
        "config_path": dirs.config_path(),
        "db_path": db_path,
    });

    emit_lifecycle(json, &cfg_for_env, data, || {
        println!("res doctor");
        for c in checks {
            let status = serde_json::to_value(c.status)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default();
            println!("  {:<20} {:<7} {}", c.name, status, c.detail);
        }
    })
}

// --------------------------------------------------------------- uninstall

pub fn run_uninstall(json: bool, delete_data: bool) -> AppResult<ExitCode> {
    let dirs = paths::resolve_dirs();
    let sched = scheduler::detect();
    let scheduler_result = sched.unregister(&dirs);

    let mut removed = Vec::new();
    if delete_data && dirs.data_dir.exists() {
        std::fs::remove_dir_all(&dirs.data_dir)
            .map_err(|e| Failure::runtime(format!("remove {}: {e}", dirs.data_dir.display())))?;
        removed.push(dirs.data_dir.display().to_string());
    }

    let cfg = Config::default();
    let data = serde_json::json!({
        "scheduler": {
            "kind": sched.kind_name(),
            "result": scheduler_result.as_ref().ok(),
            "error": scheduler_result.as_ref().err(),
        },
        "data_dir": dirs.data_dir,
        "config_path": dirs.config_path(),
        "delete_data": delete_data,
        "removed": removed,
        "kept": ["config.toml"],
    });

    emit_lifecycle(json, &cfg, data, || {
        println!("res uninstall");
        match &scheduler_result {
            Ok(detail) => println!("  scheduler: {detail}"),
            Err(e) => println!("  scheduler: {e}"),
        }
        if delete_data {
            println!("  removed data dir: {}", dirs.data_dir.display());
        } else {
            println!("  kept data dir: {}", dirs.data_dir.display());
        }
        println!("  kept config: {}", dirs.config_path().display());
    })
}
