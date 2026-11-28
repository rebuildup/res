//! Process exit codes, the JSON envelope, and output sanitization.
//!
//! Contract: `docs/specs/cli.md` (REQ-CLI-04/05/06, REQ-SEC-03).

use std::fmt;

use serde::Serialize;

/// CLI schema version carried in the JSON envelope.
pub const ENVELOPE_SCHEMA_VERSION: u32 = 1;

/// Exit codes defined by REQ-CLI-04.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum ExitCode {
    /// Normal completion.
    Ok = 0,
    /// Runtime error.
    RuntimeError = 1,
    /// Invalid arguments (also produced by clap itself).
    Usage = 2,
    /// Target data or configuration does not exist.
    NotFound = 3,
    /// Database unusable or corrupt.
    Database = 4,
    /// Observation processing failed or partially failed.
    ObservationFailed = 5,
}

impl ExitCode {
    pub fn code(self) -> i32 {
        self as i32
    }
}

impl fmt::Display for ExitCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.code())
    }
}

/// Error type carrying the contract exit code and a user-facing message.
#[derive(Debug)]
pub struct Failure {
    pub code: ExitCode,
    pub message: String,
}

impl Failure {
    pub fn new(code: ExitCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: sanitize_field(&message.into()),
        }
    }

    pub fn runtime(message: impl Into<String>) -> Self {
        Self::new(ExitCode::RuntimeError, message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(ExitCode::NotFound, message)
    }

    pub fn database(message: impl Into<String>) -> Self {
        Self::new(ExitCode::Database, message)
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for Failure {}

pub type AppResult<T> = Result<T, Failure>;

/// Environment identifiers reported in the JSON envelope (spec §2.4).
#[derive(Clone, Debug, Default, Serialize)]
pub struct EnvironmentInfo {
    pub device_id: Option<String>,
    pub environment_id: Option<String>,
    pub host_environment_id: Option<String>,
    pub hostname: Option<String>,
    pub platform: String,
    pub architecture: String,
}

impl EnvironmentInfo {
    /// Best-effort environment descriptor; IDs are `None` before setup.
    pub fn current(identity: Option<&crate::config::IdentityConfig>) -> Self {
        Self {
            device_id: identity.and_then(|i| i.device_id.clone()),
            environment_id: identity.and_then(|i| i.environment_id.clone()),
            host_environment_id: identity.and_then(|i| i.host_environment_id.clone()),
            hostname: whoami::hostname().ok().map(|h| sanitize_field(&h)),
            platform: platform_name(),
            architecture: std::env::consts::ARCH.to_string(),
        }
    }
}

fn platform_name() -> String {
    if crate::paths::is_wsl() {
        "wsl".to_string()
    } else {
        std::env::consts::OS.to_string()
    }
}

/// Common JSON output envelope (REQ-CLI-06).
#[derive(Clone, Debug, Serialize)]
pub struct Envelope {
    pub schema_version: u32,
    pub environment: EnvironmentInfo,
    pub generated_at: String,
    pub data: serde_json::Value,
    pub findings: Vec<serde_json::Value>,
    pub issues: Vec<String>,
}

impl Envelope {
    pub fn new(environment: EnvironmentInfo, data: serde_json::Value) -> Self {
        Self {
            schema_version: ENVELOPE_SCHEMA_VERSION,
            environment,
            generated_at: chrono::Utc::now().to_rfc3339(),
            data,
            findings: Vec::new(),
            issues: Vec::new(),
        }
    }

    pub fn to_json(&self) -> serde_json::Result<String> {
        serde_json::to_string_pretty(self)
    }
}

/// Strip ANSI escape sequences and neutralize control characters so
/// externally-sourced text cannot corrupt CLI output or agent context
/// (REQ-SEC-03). `\n`, `\r`, `\t` collapse to a single space; other control
/// characters are removed.
pub fn sanitize_field(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            match chars.peek().copied() {
                // CSI: ESC [ params intermediates final-byte
                Some('[') => {
                    chars.next();
                    for c in chars.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&c) {
                            break;
                        }
                    }
                }
                // OSC: ESC ] ... terminated by BEL or ESC \
                Some(']') => {
                    chars.next();
                    let mut prev_esc = false;
                    for c in chars.by_ref() {
                        if c == '\u{7}' {
                            break;
                        }
                        if prev_esc && c == '\\' {
                            break;
                        }
                        prev_esc = c == '\u{1b}';
                    }
                }
                // Other two-byte escape: drop the introducer and the next char.
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
            continue;
        }
        match c {
            '\n' | '\r' | '\t' => out.push(' '),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Recursively sanitize every string inside a JSON value so externally
/// sourced text (paths, process names, SSH errors) cannot carry control
/// characters or ANSI escapes into `--json` output consumed by agents
/// (REQ-SEC-03).
pub fn sanitize_json(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(s) => *s = sanitize_field(s),
        serde_json::Value::Array(a) => a.iter_mut().for_each(sanitize_json),
        serde_json::Value::Object(o) => o.values_mut().for_each(sanitize_json),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes_match_contract() {
        assert_eq!(ExitCode::Ok.code(), 0);
        assert_eq!(ExitCode::RuntimeError.code(), 1);
        assert_eq!(ExitCode::Usage.code(), 2);
        assert_eq!(ExitCode::NotFound.code(), 3);
        assert_eq!(ExitCode::Database.code(), 4);
        assert_eq!(ExitCode::ObservationFailed.code(), 5);
    }

    #[test]
    fn sanitize_strips_ansi_and_controls() {
        assert_eq!(sanitize_field("plain"), "plain");
        assert_eq!(sanitize_field("\u{1b}[31mred\u{1b}[0m"), "red");
        assert_eq!(sanitize_field("a\nb\tc"), "a b c");
        assert_eq!(sanitize_field("a\u{7}b"), "ab");
        assert_eq!(sanitize_field("\u{1b}]0;title\u{7}text"), "text");
        assert_eq!(sanitize_field("trailing\u{1b}"), "trailing");
    }

    #[test]
    fn envelope_serializes_contract_fields() {
        let env = Envelope::new(
            EnvironmentInfo {
                device_id: Some("d".into()),
                environment_id: Some("e".into()),
                host_environment_id: None,
                hostname: Some("host".into()),
                platform: "windows".into(),
                architecture: "x86_64".into(),
            },
            serde_json::json!({"ok": true}),
        );
        let v: serde_json::Value = serde_json::from_str(&env.to_json().unwrap()).unwrap();
        assert_eq!(v["schema_version"], 1);
        assert_eq!(v["environment"]["device_id"], "d");
        assert!(v["generated_at"].is_string());
        assert_eq!(v["data"]["ok"], true);
        assert!(v["findings"].is_array());
        assert!(v["issues"].is_array());
    }

    #[test]
    fn sanitize_json_recurses_into_nested_values() {
        let mut v = serde_json::json!({
            "path": "/a\u{1b}[31m/b",
            "list": ["x\ny", {"k": "c\u{7}d"}],
            "n": 3,
        });
        sanitize_json(&mut v);
        assert_eq!(v["path"], "/a/b");
        assert_eq!(v["list"][0], "x y");
        assert_eq!(v["list"][1]["k"], "cd");
        assert_eq!(v["n"], 3);
    }
}
