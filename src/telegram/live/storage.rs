//! Cheap, read-only TDLib storage snapshots. Never walks user directories.
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const EXTRA: &str = "skitgram_storage";
const TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Totals {
    pub files: Option<u64>,
    pub database: Option<u64>,
    pub count: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Snapshot {
    Idle,
    Loading,
    Ready(Totals),
    Failed,
}

#[derive(Default)]
pub(super) struct Requests {
    sequence: u64,
    pending: Option<(u64, Instant)>,
}

pub(super) fn owns(value: &Value) -> bool {
    value["@extra"].get(EXTRA).is_some()
}

impl Requests {
    pub fn begin(&mut self, now: Instant) -> Option<Value> {
        if self.pending.is_some() {
            return None;
        }
        self.sequence = self.sequence.checked_add(1)?;
        self.pending = Some((self.sequence, now + TIMEOUT));
        Some(json!({
            "@type": "getStorageStatisticsFast", "@extra": { (EXTRA): self.sequence }
        }))
    }

    pub fn invalidate(&mut self) {
        self.pending = None;
    }

    pub fn expire(&mut self, now: Instant) -> bool {
        if self.pending.is_some_and(|(_, deadline)| now >= deadline) {
            self.invalidate();
            true
        } else {
            false
        }
    }

    pub fn reply(&mut self, value: &Value, now: Instant) -> Option<Snapshot> {
        let request = value["@extra"][EXTRA].as_u64()?;
        let (expected, deadline) = self.pending?;
        if expected != request {
            return None;
        }
        self.invalidate();
        if now >= deadline || value["@type"] != "storageStatisticsFast" {
            return Some(Snapshot::Failed);
        }
        Some(Snapshot::Ready(Totals {
            files: value["files_size"].as_u64(),
            database: value["database_size"].as_u64(),
            count: value["file_count"].as_u64(),
        }))
    }
}

/// Format a known TDLib estimate with fixed IEC unit symbols and an ASCII decimal
/// point. Keep exact u64 values until final display rounding; unknown stays typed.
pub(super) fn format_bytes(bytes: u64) -> String {
    const BASE: u64 = 1024;
    const UNITS: [&str; 7] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
    let mut unit = 0;
    let mut divisor = 1u64;
    while unit + 1 < UNITS.len() && bytes / divisor >= BASE {
        divisor *= BASE;
        unit += 1;
    }
    if unit == 0 {
        return format!("{bytes} B");
    }
    let rounded_tenths = |divisor: u64| {
        let scale = u128::from(divisor);
        (u128::from(bytes) * 10 + scale / 2) / scale
    };
    let mut tenths = rounded_tenths(divisor);
    if unit + 1 < UNITS.len() && tenths >= u128::from(BASE) * 10 {
        unit += 1;
        tenths = rounded_tenths(divisor * BASE);
    }
    format!("{}.{} {}", tenths / 10, tenths % 10, UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(query: Value) -> Value {
        json!({
            "@type": "storageStatisticsFast", "@extra": query["@extra"],
            "files_size": 0, "database_size": 5368709120_u64
        })
    }

    #[test]
    fn only_fast_read_and_a_single_pending_request() {
        let now = Instant::now();
        let mut requests = Requests::default();
        let request = requests.begin(now).unwrap();
        assert_eq!(request["@type"], "getStorageStatisticsFast");
        assert_eq!(request.as_object().unwrap().len(), 2);
        assert!(owns(&request));
        assert!(requests.begin(now).is_none());
        let reply = response(request);
        assert_eq!(requests.reply(&reply, now), Some(Snapshot::Ready(Totals {
            files: Some(0), database: Some(5368709120), count: None,
        })));
        assert!(requests.reply(&reply, now).is_none()); // duplicate
    }

    #[test]
    fn account_switch_and_unrelated_or_delayed_replies_do_not_replace_new_sample() {
        let now = Instant::now();
        let mut requests = Requests::default();
        let old = response(requests.begin(now).unwrap());
        requests.invalidate();
        assert!(requests.reply(&old, now).is_none());
        let current = response(requests.begin(now).unwrap());
        assert_ne!(old["@extra"], current["@extra"]);
        assert!(requests.reply(&old, now).is_none());
        assert!(!owns(&json!({"@extra":"devices"})));
        assert!(requests.reply(&json!({"@extra":"devices"}), now).is_none());
        assert!(matches!(requests.reply(&current, now), Some(Snapshot::Ready(_))));
    }

    #[test]
    fn timeout_and_error_allow_retry_without_accepting_old_result() {
        let now = Instant::now();
        let mut requests = Requests::default();
        let old = response(requests.begin(now).unwrap());
        assert!(!requests.expire(now + TIMEOUT - Duration::from_millis(1)));
        assert!(requests.expire(now + TIMEOUT));
        assert!(!requests.expire(now + TIMEOUT));
        let retry = requests.begin(now + TIMEOUT).unwrap();
        assert!(requests.reply(&old, now + TIMEOUT).is_none());
        let error = json!({"@type": "error", "@extra": retry["@extra"], "message": "fake failure"});
        assert_eq!(requests.reply(&error, now + TIMEOUT), Some(Snapshot::Failed));
        let late = response(requests.begin(now + TIMEOUT).unwrap());
        assert_eq!(requests.reply(&late, now + TIMEOUT * 2), Some(Snapshot::Failed));
        assert!(requests.begin(now + TIMEOUT * 2).is_some());
    }

    #[test]
    fn distinct_missing_and_zero_and_large_values() {
        let now = Instant::now();
        let mut requests = Requests::default();
        let req = requests.begin(now).unwrap();
        let partial = json!({
            "@type": "storageStatisticsFast", "@extra": req["@extra"],
            "files_size": -1, "database_size": null, "file_count": 0
        });
        assert_eq!(requests.reply(&partial, now), Some(Snapshot::Ready(Totals {
            files: None, database: None, count: Some(0),
        })));
    }

    #[test]
    fn iec_storage_display_rounds_exact_integers_at_boundaries() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(1023), "1023 B");
        assert_eq!(format_bytes(1024), "1.0 KiB");
        assert_eq!(format_bytes(1536), "1.5 KiB");
        assert_eq!(format_bytes((1 << 20) - 52), "1023.9 KiB");
        assert_eq!(format_bytes((1 << 20) - 51), "1.0 MiB");
        assert_eq!(format_bytes(1 << 20), "1.0 MiB");
        assert_eq!(format_bytes(5 << 30), "5.0 GiB");
        assert_eq!(format_bytes(1 << 50), "1.0 PiB");
        let halfway = (1u64 << 53) + (1u64 << 48);
        assert_eq!(format_bytes(halfway - 1), "8.2 PiB");
        assert_eq!(format_bytes(halfway), "8.3 PiB");
        assert_eq!(format_bytes(halfway + 1), "8.3 PiB");
        assert_eq!(format_bytes(u64::MAX), "16.0 EiB");
    }
}
