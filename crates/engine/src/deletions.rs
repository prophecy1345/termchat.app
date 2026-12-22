//! ADR-090: a queue deletion is remembered until the relay answers it, and
//! goes again on a connection of its own.

use super::*;
use crate::data::Undeleted;

/// Deletions remembered at once; the oldest goes first.
const MAX_UNDELETED: usize = 100;
/// The relay drops a queue nobody used for this long by itself (ADR-005).
const GIVE_UP: u64 = 90 * 86_400;
/// Between two tries of the same deletion.
const RETRY_EVERY: Duration = Duration::from_secs(3600);

/// The tries of this run; what waits is in the state.
#[derive(Default)]
pub(super) struct Retries {
    /// The one on its way: its connection, its queue, when to stop waiting.
    now: Option<(Link, Live, QueueId, Instant)>,
    tried: BTreeMap<QueueId, Instant>,
}

/// The synthetic owner of a retry's link, as groups and joins have: tied to
/// the queue, so no identity or contact shares its connection or circuit.
fn delete_who(recv_id: &QueueId) -> Ed25519Key {
    let mut who = [0xde; 32];
    who[..16].copy_from_slice(recv_id);
    who
}

impl Engine {
    /// Saved with whatever forgets the queue, by the caller.
    pub(super) fn remember_deletion(&mut self, q: &Queue) {
        let list = &mut self.data.undeleted;
        if list.len() >= MAX_UNDELETED {
            list.remove(0);
        }
        list.push(Undeleted {
            queue: q.clone(),
            at: now(),
        });
    }

    /// The relay has no such queue any more.
    pub(super) fn deletion_done(&mut self, recv_id: &QueueId) {
        let before = self.data.undeleted.len();
        self.data.undeleted.retain(|u| u.queue.recv_id != *recv_id);
        if self.data.undeleted.len() != before {
            self.persist();
        }
    }

    /// Whether `ev` came on a retry's connection; an answer ends the retry.
    pub(super) fn deletion_event(&mut self, link: &Link, ev: &Event) -> bool {
        let Some((_, _, recv_id, _)) = self.deletions.now.as_ref().filter(|(l, ..)| l == link)
        else {
            return false;
        };
        let recv_id = *recv_id;
        let gone = match ev {
            Event::Frame(ServerFrame::QueueDeleted { recv_id: r }) => *r == recv_id,
            // Nothing else was asked on this connection.
            Event::Frame(ServerFrame::Error { code, .. }) => *code == ErrorCode::UnknownQueue,
            _ => false,
        };
        if gone {
            self.deletions.now = None;
            self.deletion_done(&recv_id);
        }
        true
    }

    /// One at a time: the first deletion whose first try had its time and
    /// that did not go again within the hour.
    pub(super) fn retry_deletions(&mut self) {
        if self.gone {
            return;
        }
        let t = Instant::now();
        if (self.deletions.now.as_ref()).is_some_and(|(.., until)| t < *until) {
            return;
        }
        self.deletions.now = None;
        let at = now();
        let before = self.data.undeleted.len();
        (self.data.undeleted).retain(|u| at.saturating_sub(u.at) < GIVE_UP);
        if self.data.undeleted.len() != before {
            self.persist();
        }
        let due = |u: &&Undeleted| {
            let tried = self.deletions.tried.get(&u.queue.recv_id);
            at.saturating_sub(u.at) >= RETIRE_TIMEOUT.as_secs()
                && tried.is_none_or(|last| last.elapsed() >= RETRY_EVERY)
        };
        let Some(q) = (self.data.undeleted.iter().find(due)).map(|u| u.queue.clone()) else {
            return;
        };
        self.deletions.tried.insert(q.recv_id, t);
        let link = Link {
            who: delete_who(&q.recv_id),
            relay: q.relay_url.clone(),
        };
        // ADR-014: under Tor, not at the same moment as our other links.
        let delay = match self.data.tor {
            true => spread(),
            false => Duration::ZERO,
        };
        let (data, path, tx) = (&self.data, &self.path, &self.events_tx);
        // Not dialled (Tor on, a relay with no onion address): next hour.
        let Ok(live) = start(&link, q.onion_url.as_deref(), data, path, tx, delay) else {
            return;
        };
        let _ = live.relay.send(ClientFrame::DeleteQueue {
            recv_id: q.recv_id,
            token: q.token,
        });
        self.deletions.now = Some((link, live, q.recv_id, t + delay + RETIRE_TIMEOUT));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue(n: u8) -> Queue {
        Queue {
            relay_url: "ws://127.0.0.1:9/".into(),
            onion_url: None,
            recv_id: [n; 16],
            send_id: [n; 16],
            token: [n; 32],
        }
    }

    #[tokio::test]
    async fn an_unanswered_deletion_goes_again_once_an_hour_on_its_own_link() {
        let (mut e, dir) = super::super::tests::offline("deletions");
        e.data.shared_link = true;
        e.remember_deletion(&queue(1));
        e.retry_deletions();
        assert!(e.deletions.now.is_none(), "the first try still has time");
        e.data.undeleted[0].at -= 60;
        e.retry_deletions();
        let (link, _, _, until) = e.deletions.now.as_mut().unwrap();
        *until = Instant::now();
        let link = link.clone();
        assert_eq!(link.who, delete_who(&[1; 16]));
        assert!(!e.links.contains_key(&link));
        // Silence ends the try, not the deletion; the next one can go.
        e.remember_deletion(&queue(2));
        e.data.undeleted[1].at -= 60;
        e.retry_deletions();
        assert_eq!(e.deletions.now.as_ref().unwrap().2, [2; 16]);
        assert_eq!(e.data.undeleted.len(), 2);
        let link = e.deletions.now.as_ref().unwrap().0.clone();
        let unknown = |client_id| ServerFrame::Error {
            client_id,
            code: ErrorCode::UnknownQueue,
        };
        let other = ServerFrame::QueueDeleted { recv_id: [1; 16] };
        e.on_relay((link.clone(), Event::Disconnected));
        e.on_relay((link.clone(), Event::Frame(other)));
        assert_eq!(e.data.undeleted.len(), 2, "not an answer to this one");
        e.on_relay((link, Event::Frame(unknown(None))));
        assert_eq!(e.data.undeleted.len(), 1);
        e.retry_deletions();
        assert!(e.deletions.now.is_none(), "the first waits for its hour");
        // Backups hold none; the relay dropped it by itself after 90 days.
        let mut backup = e.data.clone();
        backup.strip_conversations();
        assert!(backup.undeleted.is_empty());
        e.data.undeleted[0].at -= GIVE_UP;
        e.retry_deletions();
        assert!(e.data.undeleted.is_empty());
        for n in 0..=MAX_UNDELETED {
            e.remember_deletion(&queue(n as u8));
        }
        assert_eq!(e.data.undeleted.len(), MAX_UNDELETED);
        assert_eq!(e.data.undeleted[0].queue.recv_id, [1; 16]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
