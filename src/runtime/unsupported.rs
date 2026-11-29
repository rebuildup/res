//! Fallback runtime probe for unsupported platforms: every section
//! reports unavailable rather than fabricated data (REQ-DATA-13).

use std::time::Instant;

use super::RuntimeSnapshot;

pub fn probe(_deadline: Instant) -> RuntimeSnapshot {
    RuntimeSnapshot {
        process_error: Some("runtime observation unsupported on this platform".to_string()),
        port_error: Some("runtime observation unsupported on this platform".to_string()),
        net_error: Some("runtime observation unsupported on this platform".to_string()),
        ..Default::default()
    }
}
