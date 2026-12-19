//! One TDLib owner, one background request per file. Consumers describe their
//! current needs again on every pass; a scrolled-away row holds no permit.
//! "synchronous" only defers TDLib's JSON reply, never blocks this worker.
use super::*;

pub(super) const CAPACITY: usize = 6;
const TIMEOUT: Duration = Duration::from_secs(20);
pub(super) const SMALL: u64 = 1 << 20;
pub(super) const PROFILE: u64 = 4_000_000;

#[derive(Clone, Copy, Debug)]
struct Need {
    id: i64,
    priority: u8,
    limit: u64,
}
struct Transfer {
    id: i64,
    serial: u64,
    since: Instant,
}

#[derive(Default)]
pub(super) struct Pool {
    wants: Vec<Need>,
    active: Vec<Transfer>,
    serial: u64,
}

impl Pool {
    pub fn offer(&mut self, id: i64, priority: u8, limit: u64) {
        if id <= 0 {
            return;
        }
        if let Some(old) = self.wants.iter_mut().find(|f| f.id == id) {
            old.priority = old.priority.max(priority);
            old.limit = old.limit.max(limit);
        } else {
            self.wants.push(Need {
                id,
                priority,
                limit,
            });
        }
    }

    // A display observer. Neither offered/queued needs nor the original player count.
    #[cfg(target_os = "android")]
    pub fn active_ids(&self) -> impl Iterator<Item = i64> + '_ {
        self.active.iter().map(|transfer| transfer.id)
    }

    pub fn busy(&self) -> bool {
        !self.active.is_empty()
    }
    pub fn expire(&mut self, now: Instant, mut failed: impl FnMut(i64)) {
        self.active.retain(|f| {
            if now.saturating_duration_since(f.since) < TIMEOUT {
                return true;
            }
            failed(f.id);
            false
        });
    }

    pub fn submit(&mut self, playing: Option<i64>, mut send: impl FnMut(Value)) {
        self.wants.retain(|n| Some(n.id) != playing);
        self.wants.sort_by_key(|n| std::cmp::Reverse(n.priority));
        let active = &mut self.active;
        // Don't preempt work with a live subscriber, especially a player.
        // TDLib cancels only calls which have not reached the server yet.
        active.retain(|f|{
            if self.wants.iter().any(|w|w.id==f.id) {return true}
            if Some(f.id)!=playing {
                send(json!({"@type":"cancelDownloadFile","file_id":f.id,"only_if_pending":true,"@extra":{"unwatch":true}}));
            }
            false
        });
        // Reserve two places for visible chat holes even on a busy profile.
        let mut low = self
            .wants
            .iter()
            .filter(|n| n.priority < 9 && active.iter().any(|f| f.id == n.id))
            .count();
        for n in self.wants.drain(..) {
            if active.len() >= CAPACITY || (n.priority < 9 && low >= CAPACITY - 2) {
                continue;
            }
            if active.iter().any(|f| f.id == n.id) {
                continue;
            }
            low += usize::from(n.priority < 9);
            self.serial = self.serial.wrapping_add(1);
            active.push(Transfer {
                id: n.id,
                serial: self.serial,
                since: Instant::now(),
            });
            send(
                json!({"@type":"downloadFile","file_id":n.id,"priority":n.priority,
                "limit":n.limit,"synchronous":true,
                "@extra":{"background":n.id,"serial":self.serial}}),
            );
        }
    }

    // Match by transfer token as well as file_id. Old replies must not drop
    // a request for the same file after a quick A -> B -> A.
    pub fn complete(&mut self, v: &Value) -> Option<(i64, bool)> {
        let x = &v["@extra"];
        let id = x["background"].as_i64()?;
        let i = self
            .active
            .iter()
            .position(|f| f.id == id && x["serial"] == f.serial)?;
        self.active.swap_remove(i);
        let ok = v["@type"] == "file"
            && v["id"] == id
            && v["local"]["is_downloading_completed"] == true
            && v["local"]["path"].as_str().is_some_and(|p| !p.is_empty());
        Some((id, ok))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn priorities_shared_subscriptions_and_deadlines() {
        let mut pool = Pool::default();
        for id in 1..=8 {
            pool.offer(id, 2, SMALL)
        }
        pool.offer(7, 3, PROFILE);
        pool.offer(7, 14, SMALL);
        pool.offer(8, 14, SMALL);
        let mut q = Vec::new();
        pool.submit(Some(8), |v| q.push(v));
        assert_eq!(q.len(), 5);
        assert_eq!(q[0]["file_id"], 7);
        assert_eq!(q[0]["limit"], PROFILE);
        assert_eq!(q[0]["priority"], 14);
        assert_eq!(q.iter().filter(|v| v["file_id"] == 7).count(), 1);
        assert!(q.iter().all(|v| v["file_id"] != 8));
        for id in 1..=8 {
            pool.offer(id, 2, SMALL)
        }
        pool.offer(9, 14, SMALL);
        pool.offer(10, 9, SMALL);
        q.clear();
        pool.submit(Some(8), |v| q.push(v));
        assert_eq!(q.len(), 1);
        assert_eq!(pool.active.len(), CAPACITY);
        q.clear();
        pool.offer(1, 2, SMALL);
        pool.submit(Some(7), |v| q.push(v));
        assert_eq!(q.len(), 4);
        assert!(q.iter().all(|v| v["@type"] == "cancelDownloadFile"
            && v["only_if_pending"] == true
            && v["file_id"] != 7
            && v["file_id"] != 1));
        let mut timed = vec![];
        pool.expire(Instant::now() + TIMEOUT, |id| timed.push(id));
        assert_eq!(timed, vec![1]);
        assert!(pool.active.is_empty());
    }
    #[test]
    fn late_reply_cannot_clear_a_different_transfer() {
        let mut pool = Pool::default();
        let mut replies = vec![];
        for id in [42, 51, 42] {
            pool.offer(id, 14, SMALL);
            pool.submit(None, |v| {
                if v["@type"] == "downloadFile" {
                    replies.push(v["@extra"].clone())
                }
            });
        }
        assert_eq!(replies.len(), 3);
        assert!(pool
            .complete(&json!({"@type":"error","@extra":replies[0]}))
            .is_none());
        assert_eq!(pool.complete(&json!({"@type":"file","id":43,"@extra":replies[2],"local":{"is_downloading_completed":true,"path":"x"}})),Some((42,false)));
        assert!(pool.active.is_empty());
    }
}
