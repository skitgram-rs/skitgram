//! Read-only active sessions. Only fields shown in device rows leave the worker.
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const EXTRA: &str = "skitgram_devices";
const TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub device: String,
    pub client: String,
    pub system: String,
    pub current: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Snapshot {
    Idle,
    Loading,
    Ready(Vec<Row>),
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

fn label(row: &Value, key: &str) -> String {
    row[key]
        .as_str()
        .unwrap_or("")
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(128)
        .collect()
}

fn joined(left: String, right: String) -> String {
    match (left.is_empty(), right.is_empty()) {
        (true, _) => right,
        (_, true) => left,
        _ if right
            .get(..left.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(&left))
            && right[left.len()..]
                .chars()
                .next()
                .is_none_or(|c| !c.is_alphabetic()) => right,
        _ => format!("{left} {right}"),
    }
}

fn rows(value: &Value) -> Option<Vec<Row>> {
    if value["@type"] != "sessions" {
        return None;
    }
    // Preserve TDLib's ordering, including when the current session is not first.
    value["sessions"]
        .as_array()?
        .iter()
        .map(|session| {
            session.as_object()?;
            Some(Row {
                device: label(session, "device_model"),
                client: joined(
                    label(session, "application_name"),
                    label(session, "application_version"),
                ),
                system: joined(label(session, "platform"), label(session, "system_version")),
                current: session["is_current"].as_bool().unwrap_or(false),
            })
        })
        .collect()
}

impl Requests {
    pub fn begin(&mut self, now: Instant) -> Option<Value> {
        if self.pending.is_some() {
            return None;
        }
        self.sequence = self.sequence.checked_add(1)?;
        self.pending = Some((self.sequence, now + TIMEOUT));
        Some(json!({
            "@type": "getActiveSessions", "@extra": { (EXTRA): self.sequence }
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
        if now >= deadline {
            return Some(Snapshot::Failed);
        }
        Some(rows(value).map_or(Snapshot::Failed, Snapshot::Ready))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(query: Value, sessions: Value) -> Value {
        json!({"@type": "sessions", "@extra": query["@extra"], "sessions": sessions})
    }

    #[test]
    fn one_read_request_and_server_order_without_private_network_fields() {
        let now = Instant::now();
        let mut req = Requests::default();
        let request = req.begin(now).unwrap();
        assert_eq!(request["@type"], "getActiveSessions");
        assert_eq!(request.as_object().unwrap().len(), 2);
        assert!(owns(&request));
        assert!(req.begin(now).is_none());
        let reply = response(request, json!([
            {"device_model":"Synthetic Phone","application_name":"Client A",
             "platform":"Android","system_version":"15","is_current":false,
             "id":"191","ip_address":"192.0.2.1","location":"not forwarded"},
            {"device_model":"Synthetic PC","application_name":"Client B",
             "application_version":"1.0","platform":"Windows",
             "system_version":"Windows 11","is_current":true},
            {"device_model":"Synthetic Tablet","is_current":false}
        ]));
        assert_eq!(req.reply(&reply, now), Some(Snapshot::Ready(vec![
            Row {device:"Synthetic Phone".into(),client:"Client A".into(),system:"Android 15".into(),current:false},
            Row {device:"Synthetic PC".into(),client:"Client B 1.0".into(),system:"Windows 11".into(),current:true},
            Row {device:"Synthetic Tablet".into(),client:String::new(),system:String::new(),current:false},
        ])));
        assert!(req.reply(&reply, now).is_none());
    }

    #[test]
    fn empty_success_differs_from_bad_packets_and_transport_errors() {
        let now = Instant::now();
        let mut req = Requests::default();
        for (fields, expected) in [(json!([]), Snapshot::Ready(Vec::new())),
            (Value::Null, Snapshot::Failed), (json!([19]), Snapshot::Failed)]
        {
            let packet = response(req.begin(now).unwrap(), fields);
            assert_eq!(req.reply(&packet, now), Some(expected));
        }
        let query = req.begin(now).unwrap();
        let error = json!({"@type":"error","@extra":query["@extra"],"message":"synthetic"});
        assert_eq!(req.reply(&error, now), Some(Snapshot::Failed));
    }

    #[test]
    fn account_reset_timeout_and_unrelated_packets_cannot_restore_old_sessions() {
        let now = Instant::now();
        let mut req = Requests::default();
        let old_owner = response(req.begin(now).unwrap(), json!([]));
        req.invalidate();
        let current = response(req.begin(now).unwrap(), json!([]));
        assert_ne!(old_owner["@extra"], current["@extra"]);
        assert!(req.reply(&old_owner, now).is_none());
        assert!(!owns(&json!({"@extra":{"skitgram_storage":2}})));
        assert!(!req.expire(now + TIMEOUT - Duration::from_millis(1)));
        assert!(req.expire(now + TIMEOUT));
        assert!(!req.expire(now + TIMEOUT));
        let retry = response(req.begin(now + TIMEOUT).unwrap(), json!([]));
        assert!(req.reply(&current, now + TIMEOUT).is_none());
        assert_eq!(req.reply(&retry, now + TIMEOUT * 2), Some(Snapshot::Failed));
    }

    #[test]
    fn labels_are_bounded_and_missing_fields_are_not_invented() {
        let packet = json!({"@type":"sessions","sessions":[{"device_model":format!("Foo\n{}","ё".repeat(140))},{"is_current":true}]});
        let v = rows(&packet).unwrap();
        assert_eq!(v[0].device.chars().count(),128);
        assert!(!v[0].device.contains('\n'));
        assert!(v[1].device.is_empty() && v[1].system.is_empty() && v[1].client.is_empty());
        assert!(v[1].current);
    }
}
