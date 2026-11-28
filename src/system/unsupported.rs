//! Fallback probe for platforms without a dedicated adapter (e.g. macOS
//! until its adapter lands). All sections report unavailable so queries
//! show `unavailable` rather than fabricated zeros (REQ-DATA-13).

use super::SystemSnapshot;

pub fn probe() -> SystemSnapshot {
    SystemSnapshot {
        cpu_error: Some("cpu probe unsupported on this platform".to_string()),
        memory_error: Some("memory probe unsupported on this platform".to_string()),
        volume_errors: vec!["volume probe unsupported on this platform".to_string()],
        ..Default::default()
    }
}
