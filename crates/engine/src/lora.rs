//! ADR-095: envelopes over a radio that loses, repeats and reorders what it
//! carries, and that everyone within kilometres can hear and forge. No clock,
//! no board and no keys of its own: the caller brings the time, carries the
//! packets and opens the envelopes, so all of it is tested without a radio.

use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

use termchat_core::proto::{Ed25519Key, LORA_MAX_PARTS, LoraFrame};

/// The most time on the air within an hour, by our own count.
const AIR: Duration = Duration::from_secs(360);
const HOUR: Duration = Duration::from_secs(3600);
/// Times the missing parts of one message go again when asked for.
const MAX_WANTS: u8 = 3;
/// Waits before a message nobody answered goes again: these, then an hour
/// each for a day. After that it waits until something is heard from the
/// contact. Without the hours two sides that gave up at once would each wait
/// for the other for ever.
const AGAIN: [Duration; 3] = [
    Duration::from_secs(120),
    Duration::from_secs(300),
    Duration::from_secs(900),
];
const TRIES: usize = AGAIN.len() + 24;
/// The same `Got` goes at most this often.
const GOT_EVERY: Duration = Duration::from_secs(10);
/// Unfinished messages at once, and finished ones remembered.
const MAX_INCOMING: usize = 32;
const MAX_DONE: usize = 256;
/// Unfinished messages are given up after this.
const STALE: Duration = Duration::from_secs(3600);
/// Meshtastic's own bytes around ours in a packet.
const OVERHEAD: usize = 24;

/// How the board sends: what a packet costs in time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Modem {
    pub spread: u32,
    pub bandwidth: f64,
    /// 5 to 8, for 4/5 to 4/8.
    pub coding: u32,
}

impl Default for Modem {
    /// The slowest preset: what we do not know costs no more than this.
    fn default() -> Self {
        Self {
            spread: 12,
            bandwidth: 125_000.0,
            coding: 8,
        }
    }
}

impl Modem {
    /// Semtech's formula, with Meshtastic's preamble of 16 symbols.
    pub fn air(&self, payload: usize) -> Duration {
        let symbol = f64::from(1u32 << self.spread.min(16)) / self.bandwidth.max(1.0);
        let slow = if symbol > 0.016 { 2 } else { 0 };
        let sf = f64::from(self.spread);
        let bits = 8.0 * (payload + OVERHEAD) as f64 - 4.0 * sf + 28.0 + 16.0;
        let blocks = (bits / (4.0 * (sf - f64::from(slow)).max(1.0)))
            .ceil()
            .max(0.0);
        Duration::from_secs_f64((28.25 + blocks * f64::from(self.coding)) * symbol)
    }
}

/// A message of ours: the contact and our number for it.
pub type Which = (Ed25519Key, u64);

#[derive(Debug, PartialEq)]
pub enum Heard {
    /// A whole envelope, perhaps for us. The caller tries to open it and says
    /// so with [`Station::opened`]. One that is not for us is dropped, and
    /// tried again if it comes again: a forged part may have been in it.
    Envelope { node: u32, id: u32, bytes: Vec<u8> },
    /// Someone says our message came: we stop repeating it.
    Got(Which),
}

struct Sending {
    which: Which,
    id: u32,
    parts: Vec<Vec<u8>>,
    wants: u8,
    until: Instant,
}

struct Incoming {
    parts: Vec<Option<Vec<u8>>>,
    wants: u8,
    last: Instant,
}

/// A message that went out and was not answered yet.
struct Again {
    id: u32,
    tries: usize,
    next: Instant,
}

pub struct Station {
    pub modem: Modem,
    /// Packets to give to the board, each at its time.
    out: Vec<(Instant, Vec<u8>)>,
    /// When ours were on the air, and for how long.
    air: VecDeque<(Instant, Duration)>,
    /// The board is busy with ours until then.
    busy: Option<Instant>,
    sending: Option<Sending>,
    again: BTreeMap<Which, Again>,
    incoming: BTreeMap<(u32, u32), Incoming>,
    /// Whole messages that were for us, and when we last said so.
    done: VecDeque<((u32, u32), Instant)>,
    /// Boards our contacts wrote from.
    known: BTreeMap<u32, Ed25519Key>,
    random: fn() -> u32,
}

impl Station {
    pub fn new(random: fn() -> u32) -> Self {
        Self {
            modem: Modem::default(),
            out: Vec::new(),
            air: VecDeque::new(),
            busy: None,
            sending: None,
            again: BTreeMap::new(),
            incoming: BTreeMap::new(),
            done: VecDeque::new(),
            known: BTreeMap::new(),
            random,
        }
    }

    /// Up to `most` at random, so that not everyone answers at once.
    fn jitter(&self, most: Duration) -> Duration {
        most.mul_f64(f64::from((self.random)() % 1000) / 1000.0)
    }

    /// Whether `cost` more fits in this hour; if not, for how long it waits.
    fn wait_for(&self, now: Instant, cost: Duration) -> Option<Duration> {
        let hour = (self.air.iter()).filter(|(at, _)| now.saturating_duration_since(*at) < HOUR);
        let used: Duration = hour.clone().map(|(_, d)| *d).sum();
        let mut over = (used + cost).saturating_sub(AIR);
        if over.is_zero() {
            return None;
        }
        for (at, took) in hour {
            over = over.saturating_sub(*took);
            if over.is_zero() {
                return Some((*at + HOUR).saturating_duration_since(now));
            }
        }
        Some(HOUR)
    }

    fn cost(&self, parts: &[Vec<u8>]) -> Duration {
        parts.iter().map(|p| self.modem.air(p.len())).sum()
    }

    /// How long a message of `len` bytes would wait for the air, if at all.
    pub fn waits(&self, now: Instant, len: usize) -> Option<Duration> {
        let parts = LoraFrame::split(0, &vec![0; len])?;
        let parts: Vec<Vec<u8>> = parts.iter().map(LoraFrame::encode).collect();
        let cost = self.cost(&parts);
        self.wait_for(now, cost)
    }

    /// Starts to send an envelope, if nothing else is on its way and its turn
    /// has come. `false`: not now.
    pub fn offer(&mut self, now: Instant, which: Which, envelope: &[u8]) -> bool {
        if self.sending.is_some() || self.again.get(&which).is_some_and(|a| a.next > now) {
            return false;
        }
        let id = self.again.get(&which).map_or_else(self.random, |a| a.id);
        let Some(parts) = LoraFrame::split(id, envelope) else {
            return false;
        };
        let parts: Vec<Vec<u8>> = parts.iter().map(LoraFrame::encode).collect();
        let cost = self.cost(&parts);
        if self.wait_for(now, cost).is_some() {
            return false;
        }
        for p in &parts {
            self.out.push((now, p.clone()));
        }
        self.sending = Some(Sending {
            which,
            id,
            parts,
            wants: 0,
            until: now + self.patience(cost),
        });
        true
    }

    /// How long to wait for an answer: others repeat each packet, up to three
    /// times, and the answer itself comes after a pause.
    fn patience(&self, cost: Duration) -> Duration {
        cost * 5 + Duration::from_secs(20)
    }

    /// It was tried, and only a word from the contact brings it back.
    #[cfg(test)]
    fn parked(&self, which: &Which) -> bool {
        self.again.get(which).is_some_and(|a| a.tries > TRIES)
    }

    /// Whether it may start now, but for the air.
    pub fn due(&self, now: Instant, which: &Which) -> bool {
        self.sending.is_none() && self.again.get(which).is_none_or(|a| a.next <= now)
    }

    /// Only these are still to go: the others came, or went by another way.
    pub fn keep(&mut self, mut still: impl FnMut(&Which) -> bool) {
        self.again.retain(|which, _| still(which));
        if let Some(s) = self.sending.take_if(|s| !still(&s.which)) {
            self.unsend(s.id);
        }
    }

    /// The parts of `id` that did not go yet are not worth the air any more.
    fn unsend(&mut self, id: u32) {
        self.out.retain(|(_, p)| !part_of(p, id));
    }

    /// A packet from the board of `node`.
    pub fn hear(&mut self, now: Instant, node: u32, bytes: &[u8]) -> Option<Heard> {
        match LoraFrame::decode(bytes).ok()? {
            LoraFrame::Part {
                id,
                index,
                count,
                data,
            } => self.part(now, (node, id), index, count, data),
            LoraFrame::Want { id, missing } => {
                self.wanted(now, id, missing);
                None
            }
            LoraFrame::Got { id } => {
                let which = match &self.sending {
                    Some(s) if s.id == id => s.which,
                    // Later than we waited.
                    _ => *(self.again.iter().find(|(_, a)| a.id == id)?.0),
                };
                self.again.remove(&which);
                self.sending.take_if(|s| s.which == which);
                self.unsend(id);
                Some(Heard::Got(which))
            }
        }
    }

    fn part(
        &mut self,
        now: Instant,
        key: (u32, u32),
        index: u8,
        count: u8,
        data: Vec<u8>,
    ) -> Option<Heard> {
        if let Some((_, said)) = self.done.iter_mut().find(|(k, _)| *k == key) {
            // Our answer was lost: once more, whatever part came.
            if now.saturating_duration_since(*said) >= GOT_EVERY {
                *said = now;
                self.answer(now, LoraFrame::Got { id: key.1 });
            }
            return None;
        }
        if !self.incoming.contains_key(&key) && self.incoming.len() >= MAX_INCOMING {
            // The oldest gives way: someone fills the air.
            let oldest = self.incoming.iter().min_by_key(|(_, i)| i.last)?.0;
            let oldest = *oldest;
            self.incoming.remove(&oldest);
        }
        let i = self.incoming.entry(key).or_insert_with(|| Incoming {
            parts: vec![None; count.into()],
            wants: 0,
            last: now,
        });
        if i.parts.len() != usize::from(count) {
            return None;
        }
        i.last = now;
        i.parts[usize::from(index)] = Some(data);
        if i.parts.iter().any(Option::is_none) {
            return None;
        }
        let bytes = i.parts.iter().flatten().flatten().copied().collect();
        self.incoming.remove(&key);
        // Nor what we were about to ask for.
        let asks = |p: &[u8]| matches!(LoraFrame::decode(p), Ok(LoraFrame::Want { id, .. }) if id == key.1);
        self.out.retain(|(_, p)| !asks(p));
        Some(Heard::Envelope {
            node: key.0,
            id: key.1,
            bytes,
        })
    }

    fn wanted(&mut self, now: Instant, id: u32, missing: u8) {
        let Some(s) = self.sending.as_ref().filter(|s| s.id == id) else {
            return;
        };
        let parts: Vec<Vec<u8>> = (s.parts.iter().enumerate())
            .filter(|(n, _)| missing & (1 << n) != 0)
            .map(|(_, p)| p.clone())
            .collect();
        let cost = self.cost(&parts);
        if parts.is_empty() || s.wants >= MAX_WANTS || self.wait_for(now, cost).is_some() {
            return;
        }
        let until = now + self.patience(cost);
        if let Some(s) = &mut self.sending {
            s.wants += 1;
            s.until = until;
        }
        self.out.extend(parts.into_iter().map(|p| (now, p)));
    }

    fn answer(&mut self, now: Instant, frame: LoraFrame) {
        let bytes = frame.encode();
        if self.out.iter().any(|(_, p)| *p == bytes) {
            return;
        }
        let at = now + Duration::from_millis(500) + self.jitter(Duration::from_secs(3));
        self.out.push((at, bytes));
    }

    /// The envelope was from `who`, or one we read before, and is safe on disk.
    pub fn opened(&mut self, now: Instant, node: u32, id: u32, who: Option<Ed25519Key>) {
        if self.done.len() >= MAX_DONE {
            self.done.pop_front();
        }
        self.done.push_back(((node, id), now));
        self.answer(now, LoraFrame::Got { id });
        // Anyone can repeat what they heard, from any board.
        let Some(who) = who else { return };
        if self.known.len() < MAX_DONE || self.known.contains_key(&node) {
            self.known.insert(node, who);
        }
        // They can be heard: what we gave up on has a chance again.
        for (which, a) in &mut self.again {
            if which.0 == who && a.tries >= AGAIN.len() {
                (a.tries, a.next) = (0, now);
            }
        }
    }

    /// What to give the board now. Call it often: every second or so.
    pub fn tick(&mut self, now: Instant) -> Vec<Vec<u8>> {
        if let Some(s) = self.sending.take_if(|s| s.until <= now) {
            self.unsend(s.id);
            let a = self.again.entry(s.which).or_insert(Again {
                id: s.id,
                tries: 0,
                next: now,
            });
            // After the last it is parked: `opened` brings it back.
            a.next = now
                + match AGAIN.get(a.tries) {
                    Some(wait) => *wait,
                    None if a.tries < TRIES => HOUR,
                    None => HOUR * 24 * 365,
                };
            a.tries += 1;
        }
        self.incoming
            .retain(|_, i| now.saturating_duration_since(i.last) < STALE);
        // Parts that did not come, from a board a contact wrote from: someone
        // else's message is not ours to ask for.
        let pause = Duration::from_secs(15) + self.modem.air(200) * 4;
        let mut asks = Vec::new();
        for ((node, id), i) in &mut self.incoming {
            let quiet = now.saturating_duration_since(i.last) >= pause;
            if quiet && i.wants < MAX_WANTS && self.known.contains_key(node) {
                i.wants += 1;
                i.last = now;
                let missing = (i.parts.iter().enumerate())
                    .filter(|(_, p)| p.is_none())
                    .fold(0, |m, (n, _)| m | 1 << n);
                asks.push(LoraFrame::Want { id: *id, missing });
            }
        }
        for ask in asks {
            self.answer(now, ask);
        }
        let mut go = Vec::new();
        while self.busy.is_none_or(|t| t <= now) {
            let ready = |(at, _): &(Instant, Vec<u8>)| *at <= now;
            let Some(n) = self.out.iter().position(ready) else {
                break;
            };
            let (_, packet) = self.out.remove(n);
            let cost = self.modem.air(packet.len());
            if self.wait_for(now, cost).is_some() {
                // The hour is full: an answer is not worth breaking it.
                continue;
            }
            (self.air).retain(|(at, _)| now.saturating_duration_since(*at) < HOUR);
            self.air.push_back((now, cost));
            self.busy = Some(now + cost);
            go.push(packet);
        }
        go
    }

    /// The board is gone, with all it had to send.
    pub fn reset(&mut self) {
        self.out.clear();
        self.sending = None;
        self.busy = None;
    }
}

fn part_of(packet: &[u8], of: u32) -> bool {
    matches!(LoraFrame::decode(packet), Ok(LoraFrame::Part { id, .. }) if id == of)
}

const _: () = assert!(LORA_MAX_PARTS <= 8, "one bit for each part");

#[cfg(test)]
#[path = "lora_tests.rs"]
pub(crate) mod tests;
