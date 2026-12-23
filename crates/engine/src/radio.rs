//! ADR-095: messages to a contact over the LoRa radio, when neither the relay
//! nor their device nearby can be reached. The same Olm envelopes again: what
//! went over the air still goes to the relay later, unless the contact says
//! inside Olm that they read it. A plain word on the air decides nothing.

use super::*;
use crate::lora::{Heard, Station};
use termchat_core::proto::{LORA_LEVEL, LORA_MAX_PARTS, LORA_PART, NearHave};

/// The longest text that fits the smallest envelope, in bytes.
pub const LORA_TEXT: usize = 380;
/// The other ways must be gone for this long.
const ALONE: Duration = Duration::from_secs(30);
/// Messages past what the contact said they read. Olm keeps 40 skipped keys:
/// with forged words on the air, more could cost older ones for good.
const AHEAD: u64 = 20;
/// The same for what we read, which goes ahead of the messages before it.
const AHEAD_FIRST: u64 = 35;
/// Messages encrypted and waiting while the radio is the only way; the rest
/// waits as it was written, so that what we read is never far behind.
const QUEUE: usize = 16;
/// We say what we read after so many messages, or so long after the first.
const SAY_AFTER: u32 = 10;
const SAY_WITHIN: Duration = Duration::from_secs(600);

/// What the settings and the status line show.
#[derive(Clone, Debug, PartialEq)]
pub enum RadioView {
    Off,
    Connecting,
    /// Nothing is sent, and why.
    Problem(String),
    Ready {
        /// The board tells the network where it is.
        place_known: bool,
        /// The board passes the channel on to the internet.
        uplink: bool,
    },
}

pub(super) struct Radio {
    on: bool,
    station: Station,
    #[cfg(not(target_os = "android"))]
    board: Option<crate::board::Board>,
    #[cfg(not(target_os = "android"))]
    events: Option<Receiver<crate::board::BoardEvent>>,
    view: RadioView,
    /// Our own packets, for the tests to carry.
    #[cfg(test)]
    pub(super) sent: Vec<Vec<u8>>,
    /// Since when a contact cannot be reached by another way.
    alone: BTreeMap<Ed25519Key, Instant>,
    /// Messages read since we last said so, and the first one's time.
    unsaid: BTreeMap<Ed25519Key, (u32, Instant)>,
    /// `Lora` messages on their way, by client id.
    telling: BTreeMap<u64, Ed25519Key>,
    /// Whose turn it is, so that one chat does not hold the air.
    turn: usize,
    /// The envelope being read came over the air.
    pub(super) receiving: bool,
    /// And did not open with the contact tried.
    pub(super) missed: bool,
    /// The tests' clock runs ahead of the real one.
    #[cfg(test)]
    pub(super) ahead: Duration,
}

impl Radio {
    pub(super) fn new(on: bool) -> Self {
        Self {
            on,
            station: Station::new(|| getrandom::u32().unwrap_or(0)),
            #[cfg(not(target_os = "android"))]
            board: None,
            #[cfg(not(target_os = "android"))]
            events: None,
            view: RadioView::Off,
            #[cfg(test)]
            sent: Vec::new(),
            alone: BTreeMap::new(),
            unsaid: BTreeMap::new(),
            telling: BTreeMap::new(),
            turn: 0,
            receiving: false,
            missed: false,
            #[cfg(test)]
            ahead: Duration::ZERO,
        }
    }

    fn now(&self) -> Instant {
        #[cfg(test)]
        return Instant::now() + self.ahead;
        #[cfg(not(test))]
        Instant::now()
    }

    fn ready(&self) -> bool {
        matches!(self.view, RadioView::Ready { .. })
    }
}

impl Engine {
    pub fn radio_view(&self) -> &RadioView {
        &self.radio.view
    }

    /// Turns the radio on or off for the contacts: they are told.
    pub fn set_radio(&mut self, on: bool) {
        let told = self.data.contacts.iter().any(|c| c.lora.ours);
        if on == self.radio.on && (on || !told) {
            return;
        }
        self.radio.on = on;
        if !on {
            self.radio_stop();
        }
        for i in 0..self.data.contacts.len() {
            if self.data.contacts[i].lora.ours || (on && self.near_person(i)) {
                self.radio_owe(i, near::due());
            }
        }
        self.persist();
    }

    fn radio_owe(&mut self, i: usize, due: u64) {
        let c = &mut self.data.contacts[i];
        (c.lora.owed, c.lora.due) = (true, Some(due));
        // One on its way says less than this one will.
        let key = c.key;
        self.radio.telling.retain(|_, k| *k != key);
    }

    /// Lets go of the board.
    pub fn radio_stop(&mut self) {
        #[cfg(not(target_os = "android"))]
        {
            self.radio.board = None;
            self.radio.events = None;
        }
        self.radio.view = RadioView::Off;
        self.radio.station.reset();
    }

    /// Turns the radio on with the board at `place`; a place that makes no
    /// sense tells the contacts nothing.
    #[cfg(not(target_os = "android"))]
    pub fn radio_use(&mut self, place: &str) -> Result<(), String> {
        crate::board::Place::parse(place)?;
        self.set_radio(true);
        self.radio_open(place)
    }

    /// Uses the board at `place`, a USB port or an address.
    #[cfg(not(target_os = "android"))]
    pub(super) fn radio_open(&mut self, place: &str) -> Result<(), String> {
        if !self.radio.on {
            return Err("the LoRa radio is off in the settings".into());
        }
        if !self.is_primary() {
            return Err("the LoRa radio works on your main device".into());
        }
        let place = crate::board::Place::parse(place)?;
        self.radio_stop();
        let (tx, rx) = mpsc::channel(64);
        let nowhere = Link {
            who: [0; 32],
            relay: String::new(),
        };
        let out = crate::board::Out {
            events: tx,
            wake: self.events_tx.clone(),
            wake_with: (nowhere, Event::Nearby),
        };
        self.radio.board = Some(crate::board::Board::start(place, out)?);
        self.radio.events = Some(rx);
        self.radio.view = RadioView::Connecting;
        Ok(())
    }

    /// After an unlock: as the setting says.
    #[cfg(not(target_os = "android"))]
    pub fn radio_resume(&mut self) -> Result<(), String> {
        let settings = crate::settings::Settings::load(&crate::settings::path(&self.path));
        match settings.lora {
            Some(place) if self.radio.on && self.is_primary() => self.radio_open(&place),
            _ => Ok(()),
        }
    }

    /// Both have the radio on and know it of each other.
    pub(super) fn lora_ready(&self, i: usize) -> bool {
        let l = &self.data.contacts[i].lora;
        self.radio.on && l.ours && l.theirs && self.near_person(i)
    }

    /// The board works, and the contact has one too.
    pub fn radio_with(&self, key: &Ed25519Key) -> bool {
        self.radio.ready() && self.index(key).is_some_and(|i| self.lora_ready(i))
    }

    /// The radio is the only way to them now: a longer text than
    /// [`LORA_TEXT`] waits.
    pub fn radio_alone(&self, key: &Ed25519Key) -> bool {
        let since = self.radio.alone.get(key);
        let now = self.radio.now();
        self.radio_with(key) && since.is_some_and(|t| now.duration_since(*t) >= ALONE)
    }

    /// What to know before writing `text` to them over the radio.
    pub fn radio_hint(&self, key: &Ed25519Key, text: &str) -> Option<String> {
        if !self.radio_alone(key) {
            return None;
        }
        if text.len() > LORA_TEXT {
            return Some("Too long for the radio: it waits for the relay".into());
        }
        let wait = self.radio.station.waits(self.radio.now(), 580)?;
        let minutes = wait.as_secs().div_ceil(60);
        Some(format!("The radio had its hour: next in {minutes} min"))
    }

    /// The state of the radio, for the settings.
    pub fn radio_says(&self) -> String {
        match &self.radio.view {
            RadioView::Off => "off".into(),
            RadioView::Connecting => "looking for the board…".into(),
            RadioView::Problem(why) => why.clone(),
            RadioView::Ready {
                place_known,
                uplink,
            } => {
                let mut says = String::from("on");
                if *place_known {
                    says += "; the board tells the network where it is: turn its position off in the Meshtastic app";
                }
                if *uplink {
                    says +=
                        "; the board passes this channel on to the internet: turn MQTT uplink off";
                }
                says
            }
        }
    }

    /// What a person reads before turning it on.
    pub fn radio_notice() -> &'static str {
        "Experimental: we have not tried it on real boards. Tell us how it went.\n\nShort texts to a contact go through a Meshtastic board when neither the relay nor their device nearby can be reached. Both of you need a board, with the same channel and a key of its own set in the Meshtastic app.\n\nAnyone within kilometres can hear that this board transmits, when and how much, and can find where it is. The text, the names and the keys stay hidden. Do not turn it on where being found is a danger."
    }

    /// We read a message of theirs, whatever way it came.
    pub(super) fn radio_read(&mut self, key: &Ed25519Key) {
        if self.index(key).is_some_and(|i| self.lora_ready(i)) {
            let first = self.radio.now();
            self.radio.unsaid.entry(*key).or_insert((0, first)).0 += 1;
        }
    }

    /// Contact `i` told us whether theirs is on, and what they read.
    pub(super) fn radio_heard(&mut self, i: usize, on: bool, have: Vec<NearHave>) {
        if !self.near_person(i) {
            return;
        }
        let l = &mut self.data.contacts[i].lora;
        let news = on && !l.theirs;
        (l.theirs, l.have) = (on, have.clone());
        if news && self.radio.on {
            // New to them, or they started over: they may not have ours.
            self.radio_owe(i, near::due());
        }
        self.near_they_have(i, have);
    }

    /// Sends contact `i` our `Lora` if they have not heard it.
    pub(super) fn radio_tell(&mut self, i: usize) -> Result<(), String> {
        let c = &self.data.contacts[i];
        let key = c.key;
        let going = self.radio.telling.values().any(|k| *k == key);
        if !c.lora.owed || going || c.understands < LORA_LEVEL || !self.near_person(i) {
            return Ok(());
        }
        let on = self.radio.on;
        let Some(slot) = self.slot_for(&key) else {
            return Ok(());
        };
        let have = match on {
            true => self.core_at(slot).progress(&key),
            false => Vec::new(),
        };
        self.data.contacts[i].lora.due = None;
        self.radio.unsaid.remove(&key);
        let id = self.transmit(&key, Body::Lora { on, have })?;
        self.radio.telling.insert(id, key);
        // Theirs may answer over the air before the relay says it has this.
        self.data.contacts[i].lora.ours = on;
        Ok(())
    }

    pub(super) fn radio_told(&mut self, client_id: u64) {
        if let Some(key) = self.radio.telling.remove(&client_id)
            && let Some(i) = self.index(&key)
        {
            self.data.contacts[i].lora.owed = false;
            self.persist();
        }
    }

    #[cfg(not(target_os = "android"))]
    pub(super) fn radio_events(&mut self, observe: &mut dyn FnMut(Ed25519Key, &str)) {
        use crate::board::BoardEvent;
        for _ in 0..4 {
            let Some(Ok(ev)) = self.radio.events.as_mut().map(Receiver::try_recv) else {
                return;
            };
            match ev {
                BoardEvent::Up(about) => {
                    self.radio.station.reset();
                    self.radio.station.modem = about.modem;
                    self.radio.view = match about.problem() {
                        Some(why) => RadioView::Problem(why.into()),
                        None => RadioView::Ready {
                            place_known: about.place_known,
                            uplink: about.uplink,
                        },
                    };
                }
                BoardEvent::Down(why) => {
                    self.radio.station.reset();
                    self.radio.view = RadioView::Problem(clean(&why));
                }
                BoardEvent::Packet { node, payload } => {
                    self.radio_packet(node, &payload, observe);
                }
                BoardEvent::Refused(why) => {
                    self.note(format!("the LoRa board refused a packet ({why})"));
                }
            }
        }
    }

    #[cfg(target_os = "android")]
    pub(super) fn radio_events(&mut self, _: &mut dyn FnMut(Ed25519Key, &str)) {}

    /// A packet off the air: from anyone at all.
    pub(super) fn radio_packet(
        &mut self,
        node: u32,
        packet: &[u8],
        observe: &mut dyn FnMut(Ed25519Key, &str),
    ) {
        let now = self.radio.now();
        match self.radio.station.hear(now, node, packet) {
            Some(Heard::Got((key, client_id))) => {
                let Some(i) = self.index(&key) else { return };
                let c = &mut self.data.contacts[i];
                let kept = c.near.kept.iter_mut().find(|k| k.client_id == client_id);
                let Some(k) = kept else { return };
                k.radio = true;
                let id = k.msg;
                if let Some(m) = c
                    .messages
                    .iter_mut()
                    .find(|m| m.mine && id.is_some() && m.id == id)
                {
                    m.radio = true;
                }
                self.persist();
            }
            Some(Heard::Envelope { node, id, bytes }) => {
                let Ok(envelope) = proto::Envelope::decode(&bytes) else {
                    return;
                };
                // The first messages of a session name their sender: ours
                // never go this way, and one that did is not from us.
                if envelope.olm_type != 1 {
                    return;
                }
                let known = (self.data.read_envelopes).contains(&envelope_digest(&envelope));
                let people: Vec<Ed25519Key> = (0..self.data.contacts.len())
                    .filter(|&i| self.lora_ready(i))
                    .map(|i| self.data.contacts[i].key)
                    .collect();
                for who in people {
                    (self.radio.receiving, self.radio.missed) = (true, false);
                    let saved = self.receive(who, &envelope, observe);
                    self.radio.receiving = false;
                    if !self.radio.missed {
                        let who = (!known).then_some(who);
                        match saved {
                            true => self.radio_opened(node, id, who),
                            // We say so once it is on disk.
                            false => self.unsaved.push(Unsaved::Radio(node, id, who)),
                        }
                        break;
                    }
                }
                for device in std::mem::take(&mut self.restarts) {
                    self.reshare_after_restart(device);
                }
            }
            None => {}
        }
    }

    pub(super) fn radio_opened(&mut self, node: u32, id: u32, who: Option<Ed25519Key>) {
        let now = self.radio.now();
        self.radio.station.opened(now, node, id, who);
    }

    pub(super) fn radio_tick(&mut self) {
        let clock = now();
        for i in 0..self.data.contacts.len() {
            let c = &self.data.contacts[i];
            if c.lora.is_empty() && !self.radio.on {
                continue;
            }
            if !self.near_person(i) {
                self.data.contacts[i].lora = data::Lora::default();
                continue;
            }
            let key = c.key;
            // Someone we have not told: a new contact, or an app that learnt it.
            if self.radio.on && !c.lora.ours && !c.lora.owed && c.understands >= LORA_LEVEL {
                self.radio_owe(i, near::due());
            }
            let t = self.radio.now();
            let say = (self.radio.unsaid.get(&key)).is_some_and(|(n, first)| {
                *n >= SAY_AFTER || t.duration_since(*first) >= SAY_WITHIN
            });
            if say {
                self.radio.unsaid.remove(&key);
                self.radio_owe(i, clock);
            }
            let c = &self.data.contacts[i];
            let due = c.lora.owed && c.lora.due.is_none_or(|t| t <= clock);
            let going = self.radio.telling.values().any(|k| *k == key);
            if due && !going && c.understands >= LORA_LEVEL && self.has_session(&key) {
                // Not behind the queued messages: those may wait for this.
                if let Err(e) = self.radio_tell(i) {
                    self.note(e);
                }
            }
        }
        if self.radio.view != RadioView::Off && !self.is_primary() {
            // Linked to another device meanwhile.
            self.radio_stop();
        }
        if !self.radio.ready() {
            return;
        }
        let now = self.radio.now();
        let kept: BTreeSet<(Ed25519Key, u64)> = (self.data.contacts.iter())
            .flat_map(|c| c.near.kept.iter().map(|k| (c.key, k.client_id)))
            .collect();
        self.radio.station.keep(|which| kept.contains(which));
        self.radio_offer(now);
        for packet in self.radio.station.tick(now) {
            #[cfg(test)]
            self.radio.sent.push(packet.clone());
            #[cfg(target_os = "android")]
            drop(packet);
            #[cfg(not(target_os = "android"))]
            if let Some(b) = &self.radio.board {
                b.send(packet);
            }
        }
    }

    /// Gives the station the next message, from the contact whose turn it is.
    fn radio_offer(&mut self, now: Instant) {
        let n = self.data.contacts.len();
        for step in 0..n {
            let i = (self.radio.turn + step) % n;
            let key = self.data.contacts[i].key;
            if !self.lora_ready(i) || self.radio_other_way(i) {
                self.radio.alone.remove(&key);
                continue;
            }
            let since = *self.radio.alone.entry(key).or_insert(now);
            if now.duration_since(since) < ALONE {
                continue;
            }
            let Some((client_id, envelope)) = self.radio_next(i, now) else {
                continue;
            };
            if self.radio.station.offer(now, (key, client_id), &envelope) {
                self.radio.turn = i + 1;
                return;
            }
        }
    }

    /// Enough messages wait for the radio to carry them.
    pub(super) fn radio_full(&self, i: usize, waiting: usize) -> bool {
        waiting >= QUEUE && self.lora_ready(i) && !self.radio_other_way(i)
    }

    fn radio_other_way(&self, i: usize) -> bool {
        let key = self.data.contacts[i].key;
        let relay = (self.out_addr(i)).and_then(|a| self.live(&key, &a.relay_url));
        self.nearby_with(&key) || relay.is_some_and(|l| l.connected)
    }

    /// What we read, the newest word of it, or else the oldest message for
    /// contact `i`. One that nobody answered holds up the ones after it.
    fn radio_next(&self, i: usize, now: Instant) -> Option<(u64, Vec<u8>)> {
        let c = &self.data.contacts[i];
        let first = |k: &&data::Kept| k.air == data::Air::First;
        let word = c.near.kept.iter().rfind(first).into_iter();
        let texts = c.near.kept.iter().filter(|k| k.air == data::Air::Yes);
        for k in word.chain(texts).filter(|k| !k.relayed && !k.radio) {
            let Some((session, seq)) = k.seq else {
                continue;
            };
            // What they may lack of this session, this one included.
            let read = c.lora.have.iter().find(|h| h.session == session);
            let lacks = read.map_or(seq, |h| seq.saturating_sub(h.last) + h.missing.len() as u64);
            let most = if first(&k) { AHEAD_FIRST } else { AHEAD };
            if lacks > most {
                continue;
            }
            let Some(envelope) = near::opened(k).filter(|e| e.olm_type == 1) else {
                continue;
            };
            let bytes = envelope.encode();
            // A long one waits for another way.
            if bytes.len() > LORA_PART * LORA_MAX_PARTS {
                continue;
            }
            let which = (c.key, k.client_id);
            match self.radio.station.due(now, &which) {
                true => return Some((k.client_id, bytes)),
                // A word that did not get through does not hold up the texts.
                false if first(&k) => continue,
                false => return None,
            }
        }
        None
    }
}

#[cfg(test)]
#[path = "radio_tests.rs"]
mod tests;
