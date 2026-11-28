//! Connectivity observation: configured SSH host reachability
//! (spec §4.6).
//!
//! Contract: `docs/specs/connectivity-collector.md` (REQ-CON-01..07,
//! REQ-SEC-02). Only explicitly configured `[[ssh.hosts]]` entries are
//! probed; `~/.ssh/config` is never enumerated (REQ-CON-01). Probes run
//! the user's existing OpenSSH client with an argument array — never a
//! shell string — under a Collector-managed deadline (REQ-CON-03/04).
//! No credentials or secrets are stored (REQ-SEC-02).

pub mod collector;
mod probe;

/// `connectivity.probe_kind` value stored for every probe row.
pub const PROBE_KIND: &str = "ssh_exec";

/// Status classes (REQ-CON-05). OpenSSH stderr is treated as a
/// heuristic signal only; unclassifiable results are `unknown_failure`.
pub const STATUS_REACHABLE: &str = "reachable";
pub const STATUS_TIMEOUT: &str = "timeout";
pub const STATUS_REFUSED: &str = "connection_refused";
pub const STATUS_DNS: &str = "dns_failure";
pub const STATUS_AUTH: &str = "authentication_failed";
pub const STATUS_HOST_KEY: &str = "host_key_error";
pub const STATUS_PROXY: &str = "proxy_failure";
pub const STATUS_REMOTE_CMD: &str = "remote_command_failed";
pub const STATUS_UNKNOWN: &str = "unknown_failure";
pub const STATUS_NOT_CHECKED: &str = "not_checked";

/// Failure backoff: first failure waits 30 min, subsequent failures 60
/// min (REQ-CON-06). The normal 15 min cadence is the category interval.
pub const BACKOFF_FIRST_FAILURE_MS: i64 = 30 * 60_000;
pub const BACKOFF_REPEAT_FAILURE_MS: i64 = 60 * 60_000;
/// Authentication and host-key failures get a long backoff: a config
/// change or explicit re-check (`res refresh connectivity`) is preferred
/// over retrying, to avoid hammering the target's auth log (REQ-CON-06).
pub const BACKOFF_CREDENTIAL_MS: i64 = 24 * 3_600_000;

/// Whether a probe status counts as a failure for backoff purposes.
/// `not_checked` rows defer to the preserved schedule and are not
/// themselves failures.
pub fn is_failure(status: &str) -> bool {
    !matches!(status, STATUS_REACHABLE | STATUS_NOT_CHECKED)
}

/// Delay until the next probe after a completed probe (REQ-CON-06).
/// `consecutive_failures` is the count *after* this result.
pub fn next_probe_delay_ms(status: &str, consecutive_failures: i64) -> i64 {
    if status == STATUS_REACHABLE {
        return 0; // caller substitutes the normal interval
    }
    match status {
        STATUS_AUTH | STATUS_HOST_KEY => BACKOFF_CREDENTIAL_MS,
        _ if consecutive_failures <= 1 => BACKOFF_FIRST_FAILURE_MS,
        _ => BACKOFF_REPEAT_FAILURE_MS,
    }
}
