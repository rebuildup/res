//! Agent Plugin hook entry point (REQ-PLG-01..10, REQ-PRN-04/08).
//!
//! Contract: `docs/specs/plugin.md`. `res hook <runtime>` is invoked by the
//! agent runtime's hook configuration. It reads stored observations only —
//! never measures (REQ-PLG-09, AT-21) — decides whether a notification is
//! due, renders it inside the token/byte budget (REQ-PLG-08), and prints it
//! in the runtime's context-injection format.
//!
//! Fail-open (REQ-PLG-10, AT-26): every failure path exits 0 with no
//! output; hook exit codes are never used to gate development commands.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::commands::build_context;
use crate::config::Config;
use crate::diagnostics::{Finding, Severity};
use crate::output::sanitize_field;
use crate::paths::ResDirs;
use crate::storage::Db;

/// Supported hook runtimes. Others are rejected at the CLI layer; an
/// adapter is only listed here once its event/output contract is
/// verified against the real runtime (spec §25 — no fictional adapters).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Runtime {
    /// Claude Code: `SessionStart`/`UserPromptSubmit` hooks emitting
    /// `{"hookSpecificOutput":{"hookEventName":..,"additionalContext":..}}`.
    ClaudeCode,
    /// Codex: same `hookSpecificOutput`/`additionalContext` contract as
    /// Claude Code (verified against the Codex hooks reference).
    Codex,
    /// Plain-text stdout (runtime-agnostic fallback / testing).
    Plain,
}

impl Runtime {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "claude-code" => Some(Self::ClaudeCode),
            "codex" => Some(Self::Codex),
            "plain" => Some(Self::Plain),
            _ => None,
        }
    }
}

// ------------------------------------------------------------- budgets

/// REQ-PLG-08 byte caps (UTF-8). Token targets are approximated by bytes;
/// details always remain available via `res context`.
const BUDGET_SESSION_BYTES: usize = 512;
const BUDGET_ALERT_BYTES: usize = 1024;
const BUDGET_CRITICAL_BYTES: usize = 2048;
/// Findings rendered per notification before truncation.
const MAX_FINDINGS: usize = 4;
/// Ephemeral notification-state TTL (REQ-PLG-06/R7).
const STATE_TTL_MS: i64 = 24 * 60 * 60 * 1000;

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

// ---------------------------------------------------------------- state

/// Per-session dedup state (REQ-PLG-06): only the fields the contract
/// allows — last check time, last notified codes+severity, content id,
/// last critical renotify time, unavailable flag.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct SessionState {
    #[serde(default)]
    last_check_at: Option<i64>,
    /// code -> severity rank last notified (0=info 1=warning 2=critical).
    #[serde(default)]
    notified: BTreeMap<String, u8>,
    #[serde(default)]
    content_hash: Option<u64>,
    #[serde(default)]
    last_critical_notify_at: Option<i64>,
    #[serde(default)]
    unavailable_notified: bool,
}

fn state_path(dirs: &ResDirs, session_id: &str) -> PathBuf {
    // Session ids are runtime-generated; keep the filename safe.
    let safe: String = session_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let safe = if safe.is_empty() { "default" } else { &safe };
    dirs.ephemeral_dir()
        .join(format!("plugin-state-{safe}.json"))
}

fn load_state(path: &Path) -> SessionState {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_state(path: &Path, state: &SessionState) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_string(state).unwrap_or_default())?;
    std::fs::rename(&tmp, path)?;
    // REQ-PLG-06/R7: on write, collect ephemeral files past the TTL.
    gc_ephemeral(path.parent().unwrap_or(path), STATE_TTL_MS);
    Ok(())
}

/// Remove ephemeral files older than `ttl_ms`. Files only; directories
/// are left alone. Best-effort — GC failure never blocks notification.
fn gc_ephemeral(dir: &Path, ttl_ms: i64) {
    let now = now_ms();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if !p.is_file() {
            continue;
        }
        let age = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| now - d.as_millis() as i64)
            .unwrap_or(0);
        if age > ttl_ms {
            let _ = std::fs::remove_file(&p);
        }
    }
}

/// Gate sentinel touched on every hook invocation; the optional gate
/// script uses its mtime to skip spawning `res` more often than the
/// configured check interval (REQ-PLG-09).
fn touch_gate(dirs: &ResDirs) {
    let path = dirs.ephemeral_dir().join("res-plugin-gate");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(&path, b"");
}

// ------------------------------------------------------------ evaluation

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NotifyKind {
    /// First environment summary for this session.
    SessionStart,
    /// New finding, severity rise, resolution, or critical renotify.
    Change,
}

struct Decision {
    kind: NotifyKind,
    /// Findings to render (empty for Unavailable/session-ok).
    findings: Vec<Finding>,
    /// True when a critical finding drives the renotify path.
    critical_renotify: bool,
}

fn sev_rank(s: Severity) -> u8 {
    match s {
        Severity::Info => 0,
        Severity::Warning => 1,
        Severity::Critical => 2,
    }
}

/// Decide whether this hook invocation produces a notification
/// (REQ-PLG-07). Pure function over current findings + prior state.
fn decide(
    ctx_findings: &[Finding],
    state: &SessionState,
    now: i64,
    cfg: &Config,
    is_session_event: bool,
) -> Option<Decision> {
    // "Important" = warning or critical. Info findings ride along in the
    // rendered list but never trigger notifications alone.
    let mut important: Vec<&Finding> = ctx_findings
        .iter()
        .filter(|f| f.severity >= Severity::Warning)
        .collect();
    important.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then(a.code.cmp(&b.code))
            .then(a.target.cmp(&b.target))
    });

    let findings: Vec<Finding> = important
        .iter()
        .take(MAX_FINDINGS)
        .map(|f| (*f).clone())
        .collect();

    // Session-start events always inject the short environment summary
    // and bypass the minimum check interval (REQ-PLG-01/02).
    if is_session_event || state.last_check_at.is_none() {
        return Some(Decision {
            kind: NotifyKind::SessionStart,
            findings,
            critical_renotify: false,
        });
    }

    // PLG-02: minimum interval between checks for non-session hooks.
    if let Some(last) = state.last_check_at
        && now - last < (cfg.notification.min_check_interval_minutes.max(1) as i64) * 60_000
    {
        return None;
    }

    let current: BTreeMap<String, (u8, Severity)> = important
        .iter()
        .map(|f| (f.code.clone(), (sev_rank(f.severity), f.severity)))
        .collect();

    let mut reasons: Vec<String> = Vec::new();
    // New codes or severity increases.
    for (code, (rank, _)) in &current {
        match state.notified.get(code) {
            None => reasons.push(format!("new:{code}")),
            Some(old) if rank > old => reasons.push(format!("up:{code}")),
            _ => {}
        }
    }
    // Resolved important problems.
    for code in state.notified.keys() {
        if !current.contains_key(code) {
            reasons.push(format!("resolved:{code}"));
        }
    }
    // Critical renotify interval (REQ-PLG-07, default 60 min).
    let has_critical = current.values().any(|(_, s)| *s == Severity::Critical);
    let mut critical_renotify = false;
    if has_critical
        && let Some(last) = state.last_critical_notify_at
        && now - last >= (cfg.notification.critical_renotify_minutes.max(1) as i64) * 60_000
    {
        critical_renotify = true;
        reasons.push("renotify".to_string());
    }

    if reasons.is_empty() {
        return None;
    }

    Some(Decision {
        kind: NotifyKind::Change,
        findings,
        critical_renotify,
    })
}

// -------------------------------------------------------------- render

fn gib(bytes: Option<f64>) -> String {
    bytes
        .map(|b| format!("{:.1} GiB", b / (1024.0 * 1024.0 * 1024.0)))
        .unwrap_or_else(|| "n/a".to_string())
}

fn metric(ctx: &crate::commands::ContextData, key: &str) -> Option<f64> {
    ctx.headline.get(key)?.get("value")?.as_f64()
}

/// Short environment summary line (PLG-03/04). Facts only; paths are
/// basename-truncated but stay identifiable.
fn render(ctx: &crate::commands::ContextData, decision: &Decision, now: i64) -> String {
    let env = crate::output::EnvironmentInfo::current(None);
    let platform = if crate::paths::is_wsl() {
        "wsl".to_string()
    } else {
        env.platform.clone()
    };

    let disk = ctx.data["headline"]["disk_fullest_volume"].clone();
    let disk_txt = if disk.is_null() {
        "disk: n/a".to_string()
    } else {
        let mount = sanitize_field(disk["mount_point"].as_str().unwrap_or("?"));
        let pct = disk["used_pct"].as_f64().unwrap_or(0.0);
        let avail = gib(disk["available_bytes"].as_f64());
        format!("disk: {mount} {pct:.0}% used ({avail} free)")
    };
    let mem_avail = gib(metric(ctx, "memory.available_bytes"));
    let cpu = metric(ctx, "cpu.usage_pct")
        .map(|v| format!("{v:.0}%"))
        .unwrap_or_else(|| "n/a".to_string());

    let ssh_ok = ctx.ssh.iter().filter(|h| h.status == "reachable").count();
    let ssh_total = ctx.ssh.len();

    let mut lines = vec![format!(
        "[Resource Utility] {} {} | {} | mem {} avail | cpu {} | ssh {}/{} ok",
        platform, env.architecture, disk_txt, mem_avail, cpu, ssh_ok, ssh_total
    )];

    // Freshness of the underlying observations (PLG-05): never present
    // stale values as current.
    let sys_age = ctx
        .categories
        .iter()
        .find(|c| c.category == "system")
        .and_then(|c| c.last_success_at)
        .map(|t| format!("{}m", ((now - t).max(0)) / 60_000));
    if let Some(age) = sys_age {
        lines.push(format!("system data: {age} old"));
    }

    if !decision.findings.is_empty() {
        lines.push("Findings:".to_string());
        for f in &decision.findings {
            let sev = serde_json::to_value(f.severity)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default();
            let target = short_target(&f.target);
            let msg = truncate_chars(&sanitize_field(&f.message), 90);
            lines.push(format!("  {sev} {} {}: {}", f.code, target, msg));
        }
        let extra = ctx
            .findings
            .iter()
            .filter(|f| f.severity >= Severity::Warning)
            .count()
            .saturating_sub(decision.findings.len());
        if extra > 0 {
            lines.push(format!("  … +{extra} more (res context)"));
        }
        // Largest known artifact for storage findings (PLG-04 concreteness).
        if decision
            .findings
            .iter()
            .any(|f| f.code.starts_with("DISK_") || f.code.starts_with("LARGE_"))
            && let Some(h) = ctx.highlights.first()
            && let Some(e) = h.entries.first()
        {
            let size = e
                .apparent_bytes
                .map(|b| format!("{:.1} GiB", b as f64 / (1024.0 * 1024.0 * 1024.0)))
                .unwrap_or_else(|| "?".to_string());
            lines.push(format!(
                "largest known artifact: {} ({size})",
                short_path(&e.path)
            ));
        }
        lines.push(format!(
            "Details: run `{}` for stored detail | Guidance: resource-efficiency",
            detail_command(&decision.findings)
        ));
    }
    lines.join("\n")
}

/// Pick the read command that best matches the notified findings so the
/// footer points agents at problem-specific detail, not just the generic
/// context summary.
fn detail_command(findings: &[Finding]) -> &'static str {
    const MAP: &[(&str, &str)] = &[
        ("DISK_", "res disk"),
        ("LARGE_", "res disk"),
        ("SSH_", "res ssh"),
        ("PORT_", "res ports"),
        ("MEMORY_", "res memory"),
        ("CPU_", "res cpu"),
    ];
    for (prefix, cmd) in MAP {
        if findings.iter().any(|f| f.code.starts_with(prefix)) {
            return cmd;
        }
    }
    "res context"
}

/// Keep targets/paths identifiable but bounded (REQ-PLG-08).
fn short_target(t: &str) -> String {
    let t = sanitize_field(t);
    if t.chars().count() > 40 {
        let tail: String = t
            .chars()
            .rev()
            .take(37)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        format!("…{tail}")
    } else {
        t
    }
}

fn short_path(p: &str) -> String {
    let p = sanitize_field(p);
    // Keep the last two components so the artifact stays identifiable.
    let parts: Vec<&str> = p.rsplit(['/', '\\']).take(2).collect();
    if parts.len() == 2 {
        format!("{}/{}", parts[1], parts[0])
    } else {
        p
    }
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max.saturating_sub(1)).collect();
    format!("{cut}…")
}

/// Enforce the byte budget by dropping trailing finding lines first,
/// then truncating the summary line (REQ-PLG-08). `res context` always
/// remains the detailed reference.
fn fit_budget(text: &str, cap: usize) -> String {
    if text.len() <= cap {
        return text.to_string();
    }
    // Drop lines from the end until it fits, keeping the header.
    let mut lines: Vec<&str> = text.lines().collect();
    while lines.len() > 1 && lines.join("\n").len() + 16 > cap {
        lines.pop();
    }
    let mut out = lines.join("\n");
    if out.len() > cap {
        out = truncate_chars(&out, cap.saturating_sub(16));
        out.push_str("\n… (res context)");
    }
    out
}

fn budget_for(decision: &Decision) -> usize {
    match decision.kind {
        NotifyKind::SessionStart if decision.findings.is_empty() => BUDGET_SESSION_BYTES,
        _ if decision
            .findings
            .iter()
            .any(|f| f.severity == Severity::Critical) =>
        {
            BUDGET_CRITICAL_BYTES
        }
        _ => BUDGET_ALERT_BYTES,
    }
}

// --------------------------------------------------------------- output

#[derive(Deserialize)]
struct HookInput {
    #[serde(default)]
    hook_event_name: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
}

/// Hook entry point. Always exits 0 — output is best-effort context
/// injection only (REQ-PLG-10).
pub fn run_hook(runtime: Runtime) {
    if let Err(e) = hook_inner(runtime) {
        // Fail-open: report on stderr, never block the runtime.
        eprintln!("res hook: {e}");
    }
}

fn hook_inner(runtime: Runtime) -> Result<bool, String> {
    // Hook payload on stdin (best-effort): event name + session id.
    let mut input = String::new();
    let _ = std::io::Read::read_to_string(&mut std::io::stdin(), &mut input);
    let hook_input: HookInput = serde_json::from_str(input.trim()).unwrap_or(HookInput {
        hook_event_name: None,
        session_id: None,
    });
    let event = hook_input.hook_event_name.unwrap_or_default();
    let is_session_event = event == "SessionStart";
    let session_id = hook_input
        .session_id
        .unwrap_or_else(|| "default".to_string());

    let dirs = crate::paths::resolve_dirs();
    touch_gate(&dirs);
    let state_path = state_path(&dirs, &session_id);
    let mut state = load_state(&state_path);
    let now = now_ms();

    // Load config (defaults when absent — a missing config must not
    // break the hook, REQ-PLG-10).
    let (cfg, _) =
        Config::load_or_default(&dirs.config_path()).map_err(|e| format!("config: {e}"))?;

    // PLG-02 early gate: a non-session event inside the minimum check
    // interval cannot produce a notification. Skip the DB open, the
    // context build, and the state write entirely — this is the
    // per-prompt cumulative cost path (Issue #39).
    if !is_session_event
        && let Some(last) = state.last_check_at
        && now - last < (cfg.notification.min_check_interval_minutes.max(1) as i64) * 60_000
    {
        return Ok(false);
    }

    // Open DB read-only. Missing/corrupt -> Unavailable notification
    // (once), never a normal "all ok" (PLG-05/07).
    let db = match Db::open_query(&dirs.db_path()) {
        Ok(db) => db,
        Err(_) => {
            if !state.unavailable_notified {
                let text = "[Resource Utility] state unavailable: cannot read observation DB. \
                            run `res doctor`";
                emit(runtime, &event, text);
                state.unavailable_notified = true;
                state.last_check_at = Some(now);
                let _ = save_state(&state_path, &state);
                return Ok(true);
            }
            state.last_check_at = Some(now);
            let _ = save_state(&state_path, &state);
            return Ok(false);
        }
    };

    let ctx = build_context(&db, &cfg, &dirs, now).map_err(|e| e.to_string())?;

    let Some(decision) = decide(&ctx.findings, &state, now, &cfg, is_session_event) else {
        // Record the check only when one actually ran — an invocation
        // suppressed by the minimum interval must not slide the window.
        let interval_ms = (cfg.notification.min_check_interval_minutes.max(1) as i64) * 60_000;
        if state
            .last_check_at
            .is_none_or(|last| now - last >= interval_ms)
        {
            state.last_check_at = Some(now);
        }
        let _ = save_state(&state_path, &state);
        return Ok(false);
    };

    let text = render(&ctx, &decision, now);
    let text = fit_budget(&text, budget_for(&decision));
    let hash = fnv1a(text.as_bytes());

    // Identical content already delivered -> stay silent (PLG-03).
    if state.content_hash == Some(hash) && decision.kind != NotifyKind::SessionStart {
        state.last_check_at = Some(now);
        let _ = save_state(&state_path, &state);
        return Ok(false);
    }

    emit(runtime, &event, &text);

    // Update dedup state: notified codes+severity snapshot, content id,
    // critical renotify clock (REQ-PLG-06 allowed fields only).
    state.last_check_at = Some(now);
    state.content_hash = Some(hash);
    // Snapshot ALL currently-important findings (not only the rendered
    // subset) so resolution detection compares like-for-like.
    state.notified = ctx
        .findings
        .iter()
        .filter(|f| f.severity >= Severity::Warning)
        .map(|f| (f.code.clone(), sev_rank(f.severity)))
        .collect();
    if decision.critical_renotify
        || decision
            .findings
            .iter()
            .any(|f| f.severity == Severity::Critical)
    {
        state.last_critical_notify_at = Some(now);
    }
    state.unavailable_notified = false;
    let _ = save_state(&state_path, &state);
    Ok(true)
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Print the notification in the runtime's injection format.
fn emit(runtime: Runtime, event: &str, text: &str) {
    match runtime {
        Runtime::Plain => println!("{text}"),
        Runtime::ClaudeCode | Runtime::Codex => {
            let hook_event = if event.is_empty() {
                "SessionStart"
            } else {
                event
            };
            let out = serde_json::json!({
                "hookSpecificOutput": {
                    "hookEventName": hook_event,
                    "additionalContext": text,
                }
            });
            println!("{}", out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostics::Finding;
    use crate::storage::Freshness;

    fn finding(code: &str, sev: Severity) -> Finding {
        Finding {
            code: code.to_string(),
            severity: sev,
            target: "t".to_string(),
            observed_at: 0,
            freshness: Freshness::Fresh,
            evidence: serde_json::json!({}),
            message: format!("{code} happened"),
            cli: None,
        }
    }

    #[test]
    fn first_check_always_notifies() {
        let cfg = Config::default();
        let state = SessionState::default();
        let d = decide(&[], &state, 1_000_000, &cfg, false).unwrap();
        assert_eq!(d.kind, NotifyKind::SessionStart);
    }

    #[test]
    fn within_interval_stays_silent() {
        let cfg = Config::default();
        let state = SessionState {
            last_check_at: Some(1_000_000),
            ..Default::default()
        };
        // 5 minutes later, non-session event, min interval 15 min.
        assert!(decide(&[], &state, 1_000_000 + 300_000, &cfg, false).is_none());
        // Session events bypass the interval.
        assert!(decide(&[], &state, 1_000_000 + 300_000, &cfg, true).is_some());
    }

    #[test]
    fn new_and_escalated_findings_notify() {
        let cfg = Config::default();
        let mut state = SessionState {
            last_check_at: Some(0),
            ..Default::default()
        };
        let now = 3_600_000; // past interval
        // new warning
        let fs = vec![finding("DISK_LOW", Severity::Warning)];
        assert!(decide(&fs, &state, now, &cfg, false).is_some());
        // same state again -> silent (codes already notified)
        state.notified = BTreeMap::from([("DISK_LOW".to_string(), 1u8)]);
        assert!(decide(&fs, &state, now + 1, &cfg, false).is_none());
        // severity rise -> notify
        let fs2 = vec![finding("DISK_LOW", Severity::Critical)];
        assert!(decide(&fs2, &state, now + 1, &cfg, false).is_some());
        // resolution -> notify
        state.notified = BTreeMap::from([("DISK_LOW".to_string(), 2u8)]);
        assert!(decide(&[], &state, now + 1, &cfg, false).is_some());
    }

    #[test]
    fn footer_points_to_problem_specific_command() {
        assert_eq!(
            detail_command(&[finding("DISK_CRITICAL", Severity::Critical)]),
            "res disk"
        );
        assert_eq!(
            detail_command(&[finding("LARGE_CACHE", Severity::Warning)]),
            "res disk"
        );
        assert_eq!(
            detail_command(&[finding("SSH_UNREACHABLE", Severity::Warning)]),
            "res ssh"
        );
        assert_eq!(
            detail_command(&[finding("PORT_IN_USE", Severity::Warning)]),
            "res ports"
        );
        assert_eq!(
            detail_command(&[finding("MEMORY_LOW", Severity::Warning)]),
            "res memory"
        );
        assert_eq!(
            detail_command(&[finding("CPU_SUSTAINED_HIGH", Severity::Warning)]),
            "res cpu"
        );
        assert_eq!(
            detail_command(&[finding("DATA_STALE", Severity::Warning)]),
            "res context"
        );
        assert_eq!(detail_command(&[]), "res context");
    }

    #[test]
    fn budget_truncates() {
        let long = "x".repeat(5000);
        let out = fit_budget(&long, 512);
        assert!(out.len() <= 600);
        assert!(out.contains("res context"));
    }

    #[test]
    fn gc_removes_old_files() {
        let dir = std::env::temp_dir().join(format!("res-gc-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let old = dir.join("old.tmp");
        std::fs::write(&old, b"x").unwrap();
        // Backdate mtime by 25h.
        set_mtime(
            &old,
            SystemTime::now() - std::time::Duration::from_secs(25 * 3600),
        );
        let new = dir.join("new.tmp");
        std::fs::write(&new, b"y").unwrap();
        gc_ephemeral(&dir, STATE_TTL_MS);
        assert!(!old.exists());
        assert!(new.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn set_mtime(p: &Path, t: SystemTime) {
        let f = std::fs::File::options().write(true).open(p).unwrap();
        f.set_modified(t).unwrap();
    }
}
