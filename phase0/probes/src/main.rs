//! Phase 0 verification probes for `res`.
//!
//! Each subcommand answers one question from docs/verification/phase0/README.md
//! and prints JSON lines so results can be captured verbatim as evidence.
//! This crate is verification tooling, not product code.

use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};
use walkdir::WalkDir;

#[derive(Serialize)]
struct Row {
    probe: &'static str,
    key: String,
    value: serde_json::Value,
}

fn emit(probe: &'static str, key: &str, value: serde_json::Value) {
    println!(
        "{}",
        serde_json::to_string(&Row {
            probe,
            key: key.to_string(),
            value
        })
        .unwrap()
    );
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("sqlite") => sqlite_probe(PathBuf::from(args.get(1).expect("sqlite <dir>"))),
        Some("sqlite-writer") => sqlite_writer(
            args.get(1).expect("sqlite-writer <db> <iters>").as_str(),
            args.get(2).and_then(|s| s.parse().ok()).unwrap_or(100),
        ),
        Some("scan") => scan_probe(
            PathBuf::from(args.get(1).expect("scan <path>")),
            args.get(2).and_then(|s| s.parse().ok()).unwrap_or(1),
        ),
        Some("counter-cost") => {
            counter_cost_probe(args.get(1).and_then(|s| s.parse().ok()).unwrap_or(10))
        }
        Some("sqlite-readonly") => {
            sqlite_readonly_probe(PathBuf::from(args.get(1).expect("sqlite-readonly <dir>")))
        }
        Some("sqlite-txmode") => {
            sqlite_txmode_probe(PathBuf::from(args.get(1).expect("sqlite-txmode <dir>")))
        }
        Some("interop-missing") => interop_missing_probe(
            args.get(1)
                .map(String::as_str)
                .unwrap_or("res-nonexistent-p0.exe"),
        ),
        Some("console-window") => console_window_probe(),
        Some("sysinfo") => sysinfo_probe(args.get(1).and_then(|s| s.parse().ok()).unwrap_or(3)),
        _ => {
            eprintln!(
                "usage: res-probes <sqlite <dir> | sqlite-writer <db> <iters> | scan <path> [iters] | counter-cost [iters] | sqlite-readonly <dir> | sqlite-txmode <dir> | interop-missing [exe] | console-window | sysinfo [samples]>"
            );
            std::process::exit(2);
        }
    }
}

// ---------- P0-01: SQLite WAL / concurrency / capacity ----------

fn sqlite_probe(dir: PathBuf) {
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("probe.db");
    let _ = std::fs::remove_file(&db);
    let _ = std::fs::remove_file(dir.join("probe.db-wal"));
    let _ = std::fs::remove_file(dir.join("probe.db-shm"));

    // Journal mode + synchronous baseline.
    let conn = Connection::open(&db).unwrap();
    let journal: String = conn
        .query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))
        .unwrap();
    emit(
        "sqlite",
        "journal_mode_after_set",
        serde_json::json!(journal),
    );
    let sync: i64 = conn
        .query_row("PRAGMA synchronous", [], |r| r.get(0))
        .unwrap();
    emit("sqlite", "synchronous_default", serde_json::json!(sync));
    let wal_autocheckpoint: i64 = conn
        .query_row("PRAGMA wal_autocheckpoint", [], |r| r.get(0))
        .unwrap();
    emit(
        "sqlite",
        "wal_autocheckpoint_default",
        serde_json::json!(wal_autocheckpoint),
    );

    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS samples(ts INTEGER, host TEXT, metric TEXT, value REAL);
         CREATE INDEX IF NOT EXISTS idx_samples_ts ON samples(ts);",
    )
    .unwrap();

    // Single-writer multi-reader concurrency inside one process.
    let mut writer = Connection::open(&db).unwrap();
    writer.busy_timeout(Duration::from_secs(5)).unwrap();
    let n_rows = 2000i64;
    let t = Instant::now();
    {
        let tx = writer.transaction().unwrap();
        {
            let mut st = tx
                .prepare("INSERT INTO samples VALUES (?1, 'w', 'm', ?2)")
                .unwrap();
            for i in 0..n_rows {
                st.execute(rusqlite::params![i, i as f64]).unwrap();
            }
        }
        tx.commit().unwrap();
    }
    emit(
        "sqlite",
        "bulk_insert_2000_rows_ms",
        serde_json::json!(t.elapsed().as_secs_f64() * 1000.0),
    );

    // Concurrent readers while a second writer appends.
    let reader = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    reader.busy_timeout(Duration::from_secs(5)).unwrap();
    let reader2 = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    reader2.busy_timeout(Duration::from_secs(5)).unwrap();

    let t = Instant::now();
    let mut read_ok = 0u32;
    let mut read_err = 0u32;
    for i in 0..500 {
        let res = reader.query_row("SELECT COUNT(*) FROM samples", [], |r| r.get::<_, i64>(0));
        match res {
            Ok(_) => read_ok += 1,
            Err(_) => read_err += 1,
        }
        // interleave a small write batch on the writer connection
        writer
            .execute(
                "INSERT INTO samples VALUES (?1, 'w2', 'm', 0.0)",
                rusqlite::params![10_000 + i],
            )
            .unwrap();
        let _ = reader2.query_row("SELECT COUNT(*) FROM samples", [], |r| r.get::<_, i64>(0));
    }
    emit(
        "sqlite",
        "interleaved_rw_500_rounds",
        serde_json::json!({
            "elapsed_ms": t.elapsed().as_secs_f64() * 1000.0,
            "read_ok": read_ok,
            "read_err": read_err,
        }),
    );

    // Cross-process contention: spawn a child that hammers writes while we read.
    let exe = std::env::current_exe().unwrap();
    let child_dir = dir.join("child");
    std::fs::create_dir_all(&child_dir).unwrap();
    let child_db = dir.join("contended.db");
    // parent creates schema first so child only writes
    {
        let c = Connection::open(&child_db).unwrap();
        c.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE IF NOT EXISTS k(v INTEGER);")
            .unwrap();
    }
    let mut child = Command::new(&exe)
        .args(["sqlite-writer", child_db.to_str().unwrap(), "300"])
        .spawn()
        .unwrap();
    let parent = Connection::open(&child_db).unwrap();
    parent.busy_timeout(Duration::from_secs(10)).unwrap();
    let t = Instant::now();
    let mut ok = 0u32;
    let mut busy = 0u32;
    let mut other = 0u32;
    for _ in 0..300 {
        match parent.execute("INSERT INTO k VALUES (1)", []) {
            Ok(_) => ok += 1,
            Err(e) => match e.sqlite_error_code() {
                Some(rusqlite::ErrorCode::DatabaseBusy) => busy += 1,
                _ => other += 1,
            },
        }
    }
    let status = child.wait().unwrap();
    emit(
        "sqlite",
        "cross_process_contention",
        serde_json::json!({
            "elapsed_ms": t.elapsed().as_secs_f64() * 1000.0,
            "parent_insert_ok": ok,
            "parent_busy_errors": busy,
            "parent_other_errors": other,
            "child_exit": status.code(),
        }),
    );

    // Capacity exhaustion via PRAGMA max_page_count (deterministic SQLITE_FULL,
    // no real disk fill needed).
    let full_db = dir.join("full.db");
    let _ = std::fs::remove_file(&full_db);
    let fconn = Connection::open(&full_db).unwrap();
    fconn.execute_batch("PRAGMA journal_mode=WAL;").unwrap();
    fconn.execute_batch("CREATE TABLE big(data BLOB);").unwrap();
    // ~100 pages * 4KiB default; fill near the cap then probe failure shape.
    let page_count: i64 = fconn
        .query_row("PRAGMA page_count", [], |r| r.get(0))
        .unwrap();
    let page_size: i64 = fconn
        .query_row("PRAGMA page_size", [], |r| r.get(0))
        .unwrap();
    fconn.execute_batch("PRAGMA max_page_count=200;").unwrap();
    let blob = vec![0xABu8; 4000];
    let mut inserted = 0i64;
    let mut full_err: Option<String> = None;
    for _ in 0..1000 {
        match fconn.execute("INSERT INTO big VALUES (?1)", rusqlite::params![blob]) {
            Ok(_) => inserted += 1,
            Err(e) => {
                full_err = Some(format!("{:?} code={:?}", e, e.sqlite_error_code()));
                break;
            }
        }
    }
    emit(
        "sqlite",
        "disk_full_via_max_page_count",
        serde_json::json!({
            "page_size": page_size,
            "page_count_before_cap": page_count,
            "max_page_count": 200,
            "rows_inserted_before_full": inserted,
            "first_error": full_err,
        }),
    );
    // Can we still read after SQLITE_FULL? Is the DB consistent?
    let readable: Result<i64, _> = fconn.query_row("SELECT COUNT(*) FROM big", [], |r| r.get(0));
    emit(
        "sqlite",
        "post_full_read_consistency",
        serde_json::json!({
            "count_readable": readable.ok(),
            "integrity": fconn.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0)).unwrap_or_else(|e| format!("err:{e}")),
        }),
    );
    // Does the connection recover after raising the cap?
    // max_page_count cannot be set below the current page count, so 0 (or any
    // value < page_count) is ignored; recovery requires an explicit larger cap.
    fconn
        .execute_batch("PRAGMA max_page_count=100000;")
        .unwrap();
    let cap_after: i64 = fconn
        .query_row("PRAGMA max_page_count", [], |r| r.get(0))
        .unwrap();
    let recovered = fconn.execute("INSERT INTO big VALUES (?1)", rusqlite::params![blob]);
    emit(
        "sqlite",
        "post_full_recovery",
        serde_json::json!({
            "insert_after_cap_raise_ok": recovered.is_ok(),
            "insert_error": recovered.as_ref().err().map(|e| format!("{e:?}")),
            "max_page_count_after_raise": cap_after,
            "page_count_after": fconn.query_row("PRAGMA page_count", [], |r| r.get::<_, i64>(0)).unwrap_or(-1),
        }),
    );

    // WAL file growth observation: check -wal exists after writes.
    emit(
        "sqlite",
        "wal_file_present",
        serde_json::json!({
            "wal_exists": dir.join("probe.db-wal").exists(),
            "shm_exists": dir.join("probe.db-shm").exists(),
        }),
    );
}

fn sqlite_writer(db: &str, iters: u32) {
    let conn = Connection::open(db).unwrap();
    conn.busy_timeout(Duration::from_secs(10)).unwrap();
    conn.execute_batch("PRAGMA journal_mode=WAL;").unwrap();
    for i in 0..iters {
        let _ = conn.execute("INSERT INTO k VALUES (?1)", rusqlite::params![i]);
    }
}

// ---------- P0-06: storage scan ----------

fn scan_probe(root: PathBuf, iters: u32) {
    for i in 0..iters {
        let t = Instant::now();
        let mut files = 0u64;
        let mut dirs = 0u64;
        let mut bytes = 0u64;
        let mut errors = 0u64;
        for entry in WalkDir::new(&root).follow_links(false) {
            match entry {
                Ok(e) => {
                    let ft = e.file_type();
                    if ft.is_dir() {
                        dirs += 1;
                    } else if ft.is_file() {
                        files += 1;
                        bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
                    }
                }
                Err(_) => errors += 1,
            }
        }
        emit(
            "scan",
            &format!("iter_{i}"),
            serde_json::json!({
                "root": root.display().to_string(),
                "elapsed_ms": t.elapsed().as_secs_f64() * 1000.0,
                "files": files,
                "dirs": dirs,
                "bytes": bytes,
                "errors": errors,
            }),
        );
    }
}

// ---------- P0-02/07: OS counter invocation cost ----------

fn counter_cost_probe(iters: u32) {
    // Measures the cost of the cheapest plausible Windows metric source:
    // spawning `typeperf`/`Get-Counter` per sample is the naive approach; this
    // probe times one Get-Counter invocation and a tight in-process loop for
    // comparison. Run under both Windows and WSL for contrast.
    let t = Instant::now();
    let out = Command::new("powershell")
        .args([
            "-NoProfile",
            "-Command",
            "(Get-Counter '\\Processor(_Total)\\% Processor Time').CounterSamples.CookedValue",
        ])
        .output();
    let elapsed = t.elapsed();
    let (status, stdout, stderr) = match &out {
        Ok(o) => (
            serde_json::json!(o.status.code()),
            serde_json::json!(String::from_utf8_lossy(&o.stdout).trim()),
            serde_json::json!(String::from_utf8_lossy(&o.stderr).trim()),
        ),
        Err(e) => (
            serde_json::json!(null),
            serde_json::json!(null),
            serde_json::json!(e.to_string()),
        ),
    };
    emit(
        "counter-cost",
        "get_counter_single_sample",
        serde_json::json!({
            "elapsed_ms": elapsed.as_secs_f64() * 1000.0,
            "status": status,
            "stdout": stdout,
            "stderr": stderr,
        }),
    );

    let iters = iters.max(1);
    let t = Instant::now();
    let mut acc = 0u64;
    for i in 0..iters {
        acc = acc.wrapping_add(i as u64);
    }
    emit(
        "counter-cost",
        "in_process_loop_baseline",
        serde_json::json!({
            "iters": iters,
            "elapsed_us": t.elapsed().as_secs_f64() * 1e6,
        }),
    );
    let _ = acc;
}

// ---------- P0-02/07: in-process OS metrics via sysinfo ----------

fn sysinfo_probe(samples: u32) {
    use sysinfo::{Disks, System};
    emit(
        "sysinfo",
        "crate_version",
        serde_json::json!(env!("CARGO_PKG_VERSION")),
    );
    let mut sys = System::new();
    sys.refresh_cpu_all();
    sys.refresh_memory();
    let disks = Disks::new_with_refreshed_list();

    // First refresh primes CPU counters; measure steady-state sample cost.
    for i in 0..samples.max(1) {
        let t = Instant::now();
        sys.refresh_cpu_all();
        sys.refresh_memory();
        let cpu: f32 = sys.global_cpu_usage();
        let mem_used = sys.used_memory();
        let mem_total = sys.total_memory();
        let disk_total: u64 = disks.iter().map(|d| d.total_space()).sum();
        let disk_avail: u64 = disks.iter().map(|d| d.available_space()).sum();
        let elapsed = t.elapsed();
        emit(
            "sysinfo",
            &format!("sample_{i}"),
            serde_json::json!({
                "elapsed_us": elapsed.as_secs_f64() * 1e6,
                "global_cpu_usage_pct": cpu,
                "mem_used_bytes": mem_used,
                "mem_total_bytes": mem_total,
                "disk_total_bytes": disk_total,
                "disk_avail_bytes": disk_avail,
                "cpus": sys.cpus().len(),
            }),
        );
        std::thread::sleep(Duration::from_millis(200));
    }
}

// ---------- P0-08 / R1: WAL read-only open modes after clean shutdown ----------

fn sqlite_readonly_probe(dir: PathBuf) {
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("readonly.db");
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{}", db.display(), suffix));
    }

    // Create a WAL database and close the last connection cleanly so that
    // SQLite checkpoints and removes -wal/-shm (the review's failure scenario).
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; CREATE TABLE t(v INTEGER); INSERT INTO t VALUES (1);",
        )
        .unwrap();
        let journal: String = conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        emit(
            "sqlite-readonly",
            "journal_mode",
            serde_json::json!(journal),
        );
    }
    emit(
        "sqlite-readonly",
        "aux_files_after_clean_close",
        serde_json::json!({
            "wal_exists": dir.join("readonly.db-wal").exists(),
            "shm_exists": dir.join("readonly.db-shm").exists(),
        }),
    );

    // Attempt 1: SQLITE_OPEN_READ_ONLY (the naive "read-only query" mapping).
    let ro = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY);
    match &ro {
        Ok(c) => {
            let q = c.query_row("SELECT COUNT(*) FROM t", [], |r| r.get::<_, i64>(0));
            emit(
                "sqlite-readonly",
                "open_readonly_flag",
                serde_json::json!({
                    "open": "ok",
                    "select": q.map_err(|e| e.to_string()),
                }),
            );
        }
        Err(e) => emit(
            "sqlite-readonly",
            "open_readonly_flag",
            serde_json::json!({"open": "err", "error": e.to_string()}),
        ),
    }
    drop(ro);

    // Attempt 2: SQLITE_OPEN_READ_WRITE without CREATE + PRAGMA query_only=ON
    // (the review's recommended contract for read-only queries).
    let rw = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_WRITE);
    match &rw {
        Ok(c) => {
            c.execute_batch("PRAGMA query_only = ON;").unwrap();
            let q = c.query_row("SELECT COUNT(*) FROM t", [], |r| r.get::<_, i64>(0));
            let w = c.execute("INSERT INTO t VALUES (2)", []);
            let qo: i64 = c.query_row("PRAGMA query_only", [], |r| r.get(0)).unwrap();
            emit(
                "sqlite-readonly",
                "open_readwrite_no_create_query_only",
                serde_json::json!({
                    "open": "ok",
                    "query_only_pragma": qo,
                    "select": q.map_err(|e| e.to_string()),
                    "insert_result": w.map_err(|e| e.to_string()),
                }),
            );
        }
        Err(e) => emit(
            "sqlite-readonly",
            "open_readwrite_no_create_query_only",
            serde_json::json!({"open": "err", "error": e.to_string()}),
        ),
    }
}

// ---------- P0-08 / R2: BEGIN IMMEDIATE vs deferred upgrade under contention ----------

fn sqlite_txmode_probe(dir: PathBuf) {
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("txmode.db");
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{}", db.display(), suffix));
    }
    {
        let c = Connection::open(&db).unwrap();
        c.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE k(v INTEGER);")
            .unwrap();
    }

    let holder = Connection::open(&db).unwrap();
    holder.busy_timeout(Duration::from_secs(10)).unwrap();
    // Hold a write transaction open.
    holder.execute_batch("BEGIN IMMEDIATE").unwrap();
    holder.execute("INSERT INTO k VALUES (1)", []).unwrap();

    let deferred = Connection::open(&db).unwrap();
    deferred.busy_timeout(Duration::from_millis(1500)).unwrap();

    // Deferred tx: read first, then attempt write (upgrade) while holder writes.
    deferred.execute_batch("BEGIN DEFERRED").unwrap();
    let _ = deferred.query_row("SELECT COUNT(*) FROM k", [], |r| r.get::<_, i64>(0));
    let t = Instant::now();
    let upgrade = deferred.execute("INSERT INTO k VALUES (2)", []);
    let upgrade_ms = t.elapsed().as_secs_f64() * 1000.0;
    let upgrade_err = upgrade.as_ref().err().map(|e| match e {
        rusqlite::Error::SqliteFailure(f, _) => {
            format!("primary={:?} extended={}", f.code, f.extended_code)
        }
        other => other.to_string(),
    });
    emit(
        "sqlite-txmode",
        "deferred_upgrade_while_writer_active",
        serde_json::json!({
            "elapsed_ms": upgrade_ms,
            "busy_timeout_ms": 1500,
            "result": upgrade.map_err(|e| e.to_string()).map(|_| "ok"),
            "error": upgrade_err,
        }),
    );
    let _ = deferred.execute_batch("ROLLBACK");

    // Immediate tx: BEGIN itself must wait for the writer (busy_timeout applies).
    let immediate = Connection::open(&db).unwrap();
    immediate.busy_timeout(Duration::from_millis(1500)).unwrap();
    let t = Instant::now();
    let begin = immediate.execute_batch("BEGIN IMMEDIATE");
    let begin_ms = t.elapsed().as_secs_f64() * 1000.0;
    emit(
        "sqlite-txmode",
        "begin_immediate_while_writer_active",
        serde_json::json!({
            "elapsed_ms": begin_ms,
            "busy_timeout_ms": 1500,
            "result": begin.map_err(|e| e.to_string()).map(|_| "ok"),
        }),
    );
    let _ = immediate.execute_batch("ROLLBACK");

    // Release the holder; immediate begin should now succeed promptly.
    holder.execute_batch("COMMIT").unwrap();
    let t = Instant::now();
    let begin2 = immediate.execute_batch("BEGIN IMMEDIATE");
    let _ = immediate.execute("INSERT INTO k VALUES (3)", []);
    let _ = immediate.execute_batch("COMMIT");
    emit(
        "sqlite-txmode",
        "begin_immediate_after_writer_commit",
        serde_json::json!({
            "elapsed_ms": t.elapsed().as_secs_f64() * 1000.0,
            "result": begin2.map_err(|e| e.to_string()).map(|_| "ok"),
        }),
    );
}

// ---------- P0-08 / R5: WSL -> Windows exe failure modes ----------

fn interop_missing_probe(exe: &str) {
    // Missing binary: spawn must fail fast, not hang.
    let t = Instant::now();
    let missing = Command::new(exe).args(["status", "--json"]).output();
    emit(
        "interop-missing",
        "nonexistent_exe",
        serde_json::json!({
            "exe": exe,
            "elapsed_ms": t.elapsed().as_secs_f64() * 1000.0,
            "spawn": missing.map(|o| serde_json::json!({"status": o.status.code(), "stdout": String::from_utf8_lossy(&o.stdout), "stderr": String::from_utf8_lossy(&o.stderr)})).map_err(|e| e.to_string()),
        }),
    );

    // Present but failing binary: error propagation and exit code.
    let t = Instant::now();
    let failing = Command::new("cmd.exe").args(["/c", "exit", "3"]).output();
    emit(
        "interop-missing",
        "failing_exe_exit_code",
        serde_json::json!({
            "exe": "cmd.exe",
            "elapsed_ms": t.elapsed().as_secs_f64() * 1000.0,
            "result": failing.map(|o| serde_json::json!({"status": o.status.code()})).map_err(|e| e.to_string()),
        }),
    );
}

// ---------- P0-08 / R8: console window allocation under schedulers ----------

fn console_window_probe() {
    use std::io::IsTerminal;
    #[cfg(windows)]
    let hwnd_is_null = unsafe { windows_sys::Win32::System::Console::GetConsoleWindow() }.is_null();
    #[cfg(not(windows))]
    let hwnd_is_null = true; // no Win32 console concept; treat as "no window"
    emit(
        "console-window",
        "state",
        serde_json::json!({
            "platform": std::env::var("OS").unwrap_or_else(|_| "unknown".into()),
            "stdout_is_terminal": std::io::stdout().is_terminal(),
            "stderr_is_terminal": std::io::stderr().is_terminal(),
            "console_window_absent": hwnd_is_null,
        }),
    );
}
