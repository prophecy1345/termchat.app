//! ADR-095, "How it is tested without boards": stations on an air that loses,
//! repeats, delays and reorders, with a clock of its own.

use super::*;
use std::collections::BTreeSet;

/// The same numbers for the same seed, so a failure can be repeated.
pub struct Dice(u64);

impl Dice {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn roll(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    pub fn chance(&mut self, percent: u64) -> bool {
        self.roll() % 100 < percent
    }
}

fn random() -> u32 {
    getrandom::u32().unwrap_or(0)
}

const LONG_FAST: Modem = Modem {
    spread: 11,
    bandwidth: 250_000.0,
    coding: 5,
};

struct Side {
    station: Station,
    who: Ed25519Key,
    /// Still to send, by number.
    queue: BTreeMap<u64, Vec<u8>>,
    /// What they say came.
    carried: BTreeSet<u64>,
    read: Vec<Vec<u8>>,
    air: Vec<(Instant, Duration)>,
}

struct World {
    sides: Vec<Side>,
    now: Instant,
    dice: Dice,
    loss: u64,
    /// On its way: when, from which side, the packet.
    flying: Vec<(Instant, usize, Vec<u8>)>,
    heard: Vec<Vec<u8>>,
}

/// Message `n` of side `from`: as long as our shortest envelope.
fn message(from: usize, n: u64) -> Vec<u8> {
    let mut m = vec![from as u8; 580];
    m[..8].copy_from_slice(&n.to_le_bytes());
    m
}

impl World {
    fn new(seed: u64, loss: u64, counts: &[u64]) -> Self {
        let side = |(from, count): (usize, &u64)| {
            let mut station = Station::new(random);
            station.modem = LONG_FAST;
            Side {
                station,
                who: [from as u8; 32],
                queue: (0..*count).map(|n| (n, message(from, n))).collect(),
                carried: BTreeSet::new(),
                read: Vec::new(),
                air: Vec::new(),
            }
        };
        Self {
            sides: counts.iter().enumerate().map(side).collect(),
            now: Instant::now(),
            dice: Dice::new(seed),
            loss,
            flying: Vec::new(),
            heard: Vec::new(),
        }
    }

    fn fly(&mut self, from: usize, packet: Vec<u8>) {
        // Up to 10 s in the mesh, and sometimes twice.
        for _ in 0..1 + u64::from(self.dice.chance(10)) {
            let at = self.now + Duration::from_millis(self.dice.roll() % 10_000);
            self.flying.push((at, from, packet.clone()));
        }
    }

    fn step(&mut self) {
        self.now += Duration::from_secs(1);
        let now = self.now;
        for n in 0..self.sides.len() {
            let s = &mut self.sides[n];
            // To the other side; a third one only listens.
            let to = [1 - n.min(1) as u8; 32];
            if let Some((number, m)) = s.queue.iter().find(|(k, _)| !s.carried.contains(k)) {
                s.station.offer(now, (to, *number), m);
            }
            let packets = s.station.tick(now);
            for p in &packets {
                assert!(p.len() <= 227, "too long for the board");
                s.air.push((now, LONG_FAST.air(p.len())));
            }
            for p in packets {
                self.heard.push(p.clone());
                self.fly(n, p);
            }
        }
        let (land, fly) = std::mem::take(&mut self.flying)
            .into_iter()
            .partition::<Vec<_>, _>(|(at, ..)| *at <= now);
        self.flying = fly;
        for (_, from, packet) in land {
            for n in (0..self.sides.len()).filter(|n| *n != from) {
                if !self.dice.chance(self.loss) {
                    self.land(n, from as u32, &packet);
                }
            }
        }
    }

    fn land(&mut self, at: usize, node: u32, packet: &[u8]) {
        let now = self.now;
        let from = self.sides[1 - at.min(1)].who;
        let s = &mut self.sides[at];
        match s.station.hear(now, node, packet) {
            // Side 0 and 1 write to each other: only theirs opens.
            Some(Heard::Envelope { node, id, bytes }) => {
                // As if by Olm: every byte is theirs, or it does not open.
                let number = bytes[..8].try_into().map_or(0, u64::from_le_bytes);
                if at < 2 && number < 1000 && bytes == message(1 - at, number) {
                    // A repeat is known by its digest, as the engine does.
                    let new = !s.read.contains(&bytes);
                    if new {
                        s.read.push(bytes);
                    }
                    s.station.opened(now, node, id, new.then_some(from));
                }
            }
            Some(Heard::Got((_, number))) => {
                s.carried.insert(number);
            }
            None => {}
        }
    }

    fn done(&self) -> bool {
        self.sides.iter().all(|s| s.carried.len() == s.queue.len())
    }

    fn run(&mut self, most: Duration) -> bool {
        let end = self.now + most;
        while !self.done() {
            if self.now >= end {
                return false;
            }
            self.step();
        }
        true
    }

    /// Everything that was said to have come is there, once and whole.
    fn whole(&self) {
        for (n, s) in self.sides.iter().take(2).enumerate() {
            let there = &self.sides[1 - n].read;
            for number in &s.carried {
                let m = message(n, *number);
                let times = there.iter().filter(|r| **r == m).count();
                assert_eq!(times, 1, "message {number} of side {n}");
            }
        }
    }

    /// No hour of anyone holds more than we allow ourselves.
    fn quiet(&self) {
        for s in &self.sides {
            for (at, _) in &s.air {
                let hour = s.air.iter().filter(|(t, _)| t >= at && *t < *at + HOUR);
                let sum: Duration = hour.map(|(_, d)| *d).sum();
                assert!(sum <= AIR, "{sum:?} in an hour");
            }
        }
    }
}

/// The numbers of the ADR: measured on Meshtastic's own firmware.
#[test]
fn a_packet_takes_as_long_as_the_board_says() {
    let full = LONG_FAST.air(227).as_secs_f64();
    assert!((2.0..2.3).contains(&full), "{full}");
    let text: f64 = [208, 208, 188]
        .map(|n| LONG_FAST.air(n).as_secs_f64())
        .iter()
        .sum();
    assert!((5.0..6.5).contains(&text), "{text}");
    // Never nothing, never a panic, whatever a board claims.
    for spread in [0, 5, 12, u32::MAX] {
        for bandwidth in [0.0, -1.0, 7_800.0, 1_625_000.0] {
            let odd = Modem {
                spread,
                bandwidth,
                coding: 5,
            };
            assert!(odd.air(200) > Duration::ZERO);
        }
    }
}

#[test]
fn a_clear_air_carries_everything_once() {
    let mut w = World::new(1, 0, &[20, 20]);
    assert!(w.run(HOUR * 2));
    w.whole();
    w.quiet();
    let parts = w.heard.iter().filter(|p| p[1] == 0).count();
    assert_eq!(parts, 40 * 3, "a part went twice for nothing");
}

/// 30% of the packets are lost for each listener, some come twice, all come
/// in any order: hundreds of messages arrive, once and whole.
#[test]
fn a_bad_air_loses_and_doubles_nothing() {
    for seed in 1..=8 {
        let mut w = World::new(seed, 30, &[40, 40, 0]);
        let all = w.run(HOUR * 48);
        w.whole();
        w.quiet();
        assert!(
            all,
            "seed {seed}: {} and {}",
            w.sides[0].carried.len(),
            w.sides[1].carried.len()
        );
    }
}

/// Nobody hears us: tries for a day, then silence until they are heard again.
#[test]
fn an_empty_air_is_left_alone() {
    let mut w = World::new(3, 100, &[1, 0]);
    assert!(!w.run(HOUR * 30));
    let tries = w.heard.len();
    assert_eq!(tries, 3 * (1 + TRIES));
    assert!(w.sides[0].station.parked(&([1; 32], 0)));
    // Back in range, but silent: still nothing from us.
    w.loss = 0;
    assert!(!w.run(HOUR * 5));
    assert_eq!(w.heard.len(), tries);
    // They write: ours goes at once.
    w.sides[1].queue.insert(0, message(1, 0));
    assert!(w.run(HOUR));
    w.whole();
}

/// Anyone can forge `Got` and `Want`, repeat what they heard and send junk.
/// It stops a repeat or costs some air; it never makes a message look read
/// that was not, beyond the plain word, and never breaks the hour.
#[test]
fn a_forger_gains_little() {
    for seed in 1..=4 {
        let mut w = World::new(seed, 10, &[10, 10]);
        for _ in 0..HOUR.as_secs() * 24 {
            w.step();
            if w.dice.chance(20) && !w.heard.is_empty() {
                let old = w.dice.roll() as usize % w.heard.len();
                let mut p = w.heard[old].clone();
                match w.dice.roll() % 5 {
                    // Word for word, from another board.
                    0 => {}
                    // One bit of it.
                    1 => {
                        let at = w.dice.roll() as usize % p.len();
                        p[at] ^= 1 << (w.dice.roll() % 8);
                    }
                    2 => p = [&p[..1], &[1], &p[2..6], &[7]].concat(),
                    3 => p.truncate(w.dice.roll() as usize % p.len()),
                    _ => p = (0..208).map(|_| w.dice.roll() as u8).collect(),
                }
                // From a board of its own, or in the name of one of theirs.
                let node = [0, 1, 666][w.dice.roll() as usize % 3];
                for at in 0..2 {
                    w.land(at, node, &p);
                }
            }
            if w.done() {
                break;
            }
        }
        // Nothing that was read is anything but a message of theirs.
        for (n, s) in w.sides.iter().enumerate() {
            for r in &s.read {
                assert!(r.len() == 580 && r[8..].iter().all(|b| usize::from(*b) == 1 - n));
            }
        }
        w.quiet();
    }
}

#[test]
fn forged_wants_and_floods_are_bounded() {
    let mut s = Station::new(random);
    s.modem = LONG_FAST;
    let mut now = Instant::now();
    assert!(s.offer(now, ([1; 32], 1), &message(0, 1)));
    assert!(!s.offer(now, ([1; 32], 2), &message(0, 2)), "one at a time");
    let mut sent = 0;
    let mut id = None;
    for _ in 0..600 {
        now += Duration::from_secs(1);
        for p in s.tick(now) {
            sent += 1;
            if let Ok(LoraFrame::Part { id: i, .. }) = LoraFrame::decode(&p) {
                id = Some(i);
            }
        }
        if let Some(id) = id {
            let want = LoraFrame::Want { id, missing: 15 };
            assert_eq!(s.hear(now, 5, &want.encode()), None);
        }
    }
    // The message, thrice again for the asking, then by itself.
    assert!(sent <= 3 * (1 + usize::from(MAX_WANTS)) * 3, "{sent}");
    // Beginnings without an end from thousands of boards.
    for n in 0..10_000 {
        let part = LoraFrame::Part {
            id: n,
            index: 0,
            count: 4,
            data: vec![0; 200],
        };
        assert_eq!(s.hear(now, n, &part.encode()), None);
    }
    assert!(s.incoming.len() <= MAX_INCOMING);
    // Nobody we know: we ask for nothing.
    for _ in 0..200 {
        now += Duration::from_secs(1);
        let asked = s.tick(now);
        assert!(asked.iter().all(|p| p[1] == 0), "asked a stranger");
    }
}

/// Two parts of two messages under one name do not make a message.
#[test]
fn parts_of_different_counts_do_not_mix() {
    let mut s = Station::new(random);
    let now = Instant::now();
    let parts = LoraFrame::split(9, &message(0, 0)).unwrap();
    let other = LoraFrame::split(9, &[1; 300]).unwrap();
    assert_eq!(s.hear(now, 1, &parts[0].encode()), None);
    assert_eq!(s.hear(now, 1, &other[1].encode()), None);
    assert_eq!(s.hear(now, 1, &parts[2].encode()), None);
    let whole = s.hear(now, 1, &parts[1].encode());
    let want = Heard::Envelope {
        node: 1,
        id: 9,
        bytes: message(0, 0),
    };
    assert_eq!(whole, Some(want));
}

/// Audit 2026-12-23, finding 13: what is not needed any more leaves the queue,
/// and what belongs to others stays.
#[test]
fn nothing_useless_goes_on_the_air() {
    let start = Instant::now();
    let second = |n| start + Duration::from_secs(n);
    let begin = || {
        let mut s = Station::new(random);
        s.modem = LONG_FAST;
        assert!(s.offer(start, ([1; 32], 1), &message(0, 1)));
        assert_eq!(s.tick(start).len(), 1, "one part at a time");
        s
    };
    // By another way meanwhile.
    let mut s = begin();
    s.answer(start, LoraFrame::Got { id: 77 });
    s.keep(|_| false);
    let rest: Vec<_> = (1..60).flat_map(|n| s.tick(second(n))).collect();
    assert_eq!(rest, [LoraFrame::Got { id: 77 }.encode()]);
    // Asleep until the try was over.
    let mut s = begin();
    assert!(s.tick(second(600)).is_empty());
    // The last part came just before we asked for it.
    let mut s = Station::new(random);
    s.modem = LONG_FAST;
    let parts = LoraFrame::split(2, &[7; 300]).unwrap();
    let hello = LoraFrame::split(1, &[7; 100]).unwrap();
    s.hear(start, 5, &hello[0].encode()).unwrap();
    s.opened(start, 5, 1, Some([9; 32]));
    assert_eq!(s.hear(start, 5, &parts[0].encode()), None);
    s.out.clear();
    s.tick(second(60));
    assert!(s.out.iter().any(|(_, p)| p[1] == 1), "it asks");
    assert!(s.hear(second(60), 5, &parts[1].encode()).is_some());
    s.opened(second(60), 5, 2, Some([9; 32]));
    let rest: Vec<_> = (60..120).flat_map(|n| s.tick(second(n))).collect();
    assert_eq!(rest, [LoraFrame::Got { id: 2 }.encode()]);
}
