//! ADR-098: who calls whom, over the chat. The voice itself is `voice.rs`.

use super::*;
use crate::voice::{self, CallAudio};
use termchat_core::proto::{CALLS_LEVEL, CallEnd, CallRoom};
use termchat_core::{CallOpener, CallSealer};

/// How long it rings.
const RING: Duration = Duration::from_secs(45);
/// An offer further than this from now, in seconds, does not ring: it came
/// late, or says a time to come so as to ring whenever it is read.
const LATE: u64 = 60;

/// Calls in this run. No `Debug`: a call holds keys.
pub(super) struct Calls {
    on: bool,
    now: Option<Call>,
    /// `Calls` messages on their way, by client id.
    telling: BTreeMap<u64, (Ed25519Key, data::CallsTold)>,
    /// When a contact is told, if nothing goes to them before.
    due: BTreeMap<Ed25519Key, u64>,
    last_id: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallStage {
    /// Ours; it rings at theirs.
    Calling,
    /// Theirs; it rings here.
    Ringing,
    Connecting,
    Talking,
}

struct Call {
    /// A button pressed for one call must not act on the next.
    id: u64,
    who: Ed25519Key,
    stage: CallStage,
    /// The devices of theirs it is with, each with a room of its own, so that
    /// two that answer at once never meet in one.
    rooms: Vec<(Ed25519Key, CallRoom)>,
    /// When it stops ringing.
    until: Instant,
    since: Option<Instant>,
    ours: Option<CallSealer>,
    theirs: Option<CallOpener>,
    audio: Option<CallAudio>,
    line: Option<Line>,
}

struct Line {
    news: Receiver<()>,
    task: tokio::task::AbortHandle,
}

impl Drop for Line {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Calls {
    pub(super) fn new(on: bool) -> Self {
        Self {
            on,
            now: None,
            telling: BTreeMap::new(),
            due: BTreeMap::new(),
            last_id: 0,
        }
    }
}

fn new_room() -> Result<CallRoom, String> {
    let mut room = [0; 32];
    getrandom::fill(&mut room).map_err(|e| e.to_string())?;
    Ok(room)
}

/// "4 min", "35 s", "1 h 5 min".
fn lasted(time: Duration) -> String {
    match time.as_secs() {
        s @ 0..60 => format!("{s} s"),
        s @ 60..3600 => format!("{} min", s / 60),
        s => format!("{} h {} min", s / 3600, s / 60 % 60),
    }
}

impl Engine {
    /// Turns calls on or off; the contacts are told.
    pub fn set_calls(&mut self, on: bool) {
        self.calls.on = on;
        if !on {
            self.hang_up();
        }
    }

    /// What a person reads before turning it on.
    pub fn calls_notice() -> &'static str {
        "Experimental. You can call a contact who has calls on too, and they can call you. Your contacts are told that you take calls.\n\nThe voice is end-to-end encrypted and goes through the relay of the one who calls. That relay learns that two addresses had a call, when and for how long. It does not learn who you are or anything you say. Your contact does not see your IP address."
    }

    /// Both have calls on.
    pub fn calls_with(&self, key: &Ed25519Key) -> bool {
        self.calls.on
            && (self.index(key))
                .is_some_and(|i| self.data.contacts[i].calls.theirs && self.callable(i))
    }

    fn callable(&self, i: usize) -> bool {
        let c = &self.data.contacts[i];
        !c.own && !c.notes && !c.ai && self.wants_queue(i)
    }

    /// The call of now: with whom, and how far it is.
    pub fn call(&self) -> Option<(Ed25519Key, CallStage)> {
        self.calls.now.as_ref().map(|c| (c.who, c.stage))
    }

    /// Names the call of now in this run; calls that crossed stay one.
    pub fn call_id(&self) -> Option<u64> {
        self.calls.now.as_ref().map(|c| c.id)
    }

    fn new_call_id(&mut self) -> u64 {
        self.calls.last_id += 1;
        self.calls.last_id
    }

    /// Since both hear each other.
    pub fn call_time(&self) -> Option<Duration> {
        self.calls.now.as_ref()?.since.map(|t| t.elapsed())
    }

    /// The sound of the call of now, given once, from `Connecting` on.
    pub fn call_audio(&mut self) -> Option<CallAudio> {
        self.calls.now.as_mut()?.audio.take()
    }

    pub fn start_call(&mut self, key: &Ed25519Key) -> Result<(), String> {
        if !self.calls_with(key) {
            return Err("this contact does not take calls".into());
        }
        if self.calls.now.is_some() {
            return Err("you are in a call".into());
        }
        let live = (self.index(key).and_then(|i| self.out_addr(i)))
            .and_then(|a| self.live(key, &a.relay_url));
        if !live.is_some_and(|l| l.connected) {
            return Err("no connection to the relay".into());
        }
        let ours = CallSealer::new();
        let mut rooms = Vec::new();
        let mut why = "no device of theirs can be reached yet".to_string();
        for device in self.call_devices(key) {
            let room = new_room()?;
            let offer = Body::CallOffer {
                room,
                at: now(),
                key: proto::SecretBytes(ours.key().to_vec()),
            };
            match self.call_say(key, &device, offer) {
                Ok(()) => rooms.push((device, room)),
                Err(e) => why = e,
            }
        }
        if rooms.is_empty() {
            return Err(why);
        }
        self.calls.now = Some(Call {
            id: self.new_call_id(),
            who: *key,
            stage: CallStage::Calling,
            rooms,
            until: Instant::now() + RING,
            since: None,
            ours: Some(ours),
            theirs: None,
            audio: None,
            line: None,
        });
        Ok(())
    }

    /// Answers call `id`, and no other that came meanwhile.
    pub fn answer_call(&mut self, id: u64) -> Result<(), String> {
        if self.call_id() != Some(id) {
            return Err("that call is over".into());
        }
        let Some(call) = (self.calls.now.as_mut()).filter(|c| c.stage == CallStage::Ringing) else {
            return Err("nobody is calling".into());
        };
        let (who, ours) = (call.who, CallSealer::new());
        let &[(device, room)] = call.rooms.as_slice() else {
            return Err("nobody is calling".into());
        };
        let answer = Body::CallAnswer {
            room,
            key: proto::SecretBytes(ours.key().to_vec()),
        };
        call.ours = Some(ours);
        let to = self.index(&who).and_then(|i| self.call_addr(i, &device));
        let to = to.ok_or(NEEDS_INVITE)?;
        self.call_say(&who, &device, answer)?;
        self.join_room(room, &to.relay_url, to.onion_url.as_deref());
        Ok(())
    }

    /// The same for call `id` alone.
    pub fn hang_up_call(&mut self, id: u64) {
        if self.call_id() == Some(id) {
            self.hang_up();
        }
    }

    /// Ends the call of now, or declines it while it rings.
    pub fn hang_up(&mut self) {
        let Some(stage) = self.calls.now.as_ref().map(|c| c.stage) else {
            return;
        };
        match stage {
            CallStage::Ringing => self.end_call(CallEnd::Declined, "call, declined"),
            CallStage::Calling => self.end_call(CallEnd::Over, "call, cancelled"),
            _ => self.end_call(CallEnd::Over, "call, no connection"),
        }
    }

    /// Tells every device still in it `why`, and leaves a line in the chat:
    /// how long it was, or `line` if they never heard each other.
    fn end_call(&mut self, why: CallEnd, line: &str) {
        let Some(call) = self.calls.now.take() else {
            return;
        };
        for (device, room) in &call.rooms {
            // The ringing and the room end by themselves without it.
            let _ = self.call_say(&call.who, device, Body::CallEnd { room: *room, why });
        }
        let time = call.since.map(|t| t.elapsed());
        if let Some(i) = self.index(&call.who) {
            let line = time.map_or(line.into(), |t| format!("call, {}", lasted(t)));
            self.system(i, line);
            self.persist();
        }
    }

    fn missed_call(&mut self, i: usize) {
        let key = self.data.contacts[i].key;
        self.system(i, "missed call");
        if self.open != Some(key) {
            self.data.contacts[i].unread += 1;
        }
        self.happened.push(Happened::Alert {
            key,
            request: false,
        });
    }

    /// The devices of contact `key` that can ring: a session is up.
    fn call_devices(&self, key: &Ed25519Key) -> Vec<Ed25519Key> {
        let (Some(i), Some(slot)) = (self.index(key), self.slot_for(key)) else {
            return Vec::new();
        };
        let others = self.copies_of(i).into_iter().map(|(d, _)| d);
        std::iter::once(*key)
            .chain(others.filter(|d| !self.lists(d)))
            .filter(|d| self.core_at(slot).has_session(d))
            .collect()
    }

    /// Where `device` of contact `i` reads us.
    fn call_addr(&self, i: usize, device: &Ed25519Key) -> Option<Addr> {
        if self.data.contacts[i].key == *device {
            return self.out_addr(i).cloned();
        }
        let mut others = self.copies_of(i).into_iter();
        others.find(|(d, _)| d == device).map(|(_, a)| a)
    }

    /// `body` to one device of theirs, now or never: nothing of a call is
    /// stored, and nothing waits for a session.
    fn call_say(
        &mut self,
        key: &Ed25519Key,
        device: &Ed25519Key,
        body: Body,
    ) -> Result<(), String> {
        let i = self.index(key).ok_or(MISSING_PROFILE)?;
        // Ahead of many kept messages it would cost Olm their keys.
        if self.near_waits(i) {
            return Err("earlier messages have to go first".into());
        }
        if key == device {
            return self.transmit(key, body).map(|_| ());
        }
        let slot = self.slot_for(key).ok_or(MISSING_PROFILE)?;
        let to = self.call_addr(i, device).ok_or(NEEDS_INVITE)?;
        let envelope = self.core_at(slot).encrypt(device, body);
        let envelope = envelope.map_err(|e| e.to_string())?;
        let next = &mut self.data.contacts[i].next_client_id;
        let client_id = *next;
        *next += 1;
        if !self.persist() {
            return Err(self.take_note());
        }
        let live = self.live(key, &to.relay_url).ok_or("relay link closed")?;
        let frame = ClientFrame::Send {
            client_id,
            send_id: to.send_id,
            envelope,
        };
        live.relay
            .send(frame)
            .map_err(|_| "relay link closed".into())
    }

    /// Something about calls came from `device` of contact `i`.
    pub(super) fn call_heard(&mut self, i: usize, device: Ed25519Key, body: Body) {
        let who = self.data.contacts[i].key;
        if !self.callable(i) {
            return;
        }
        match body {
            Body::Calls { on } => {
                if on && !self.data.contacts[i].calls.theirs {
                    // New to them, or they started over: they may not have ours.
                    self.calls_unsure(i);
                }
                self.data.contacts[i].calls.theirs = on;
            }
            Body::CallOffer { room, at, key } if self.calls.on => {
                self.offered(i, device, room, at, &key.0);
            }
            Body::CallAnswer { room, key } => {
                let Some(call) = (self.calls.now.as_mut())
                    .filter(|c| c.stage == CallStage::Calling && c.rooms.contains(&(device, room)))
                else {
                    return;
                };
                let Ok(theirs) = CallOpener::new(&key.0) else {
                    return;
                };
                call.theirs = Some(theirs);
                let others = std::mem::replace(&mut call.rooms, vec![(device, room)]);
                for (d, room) in others.iter().filter(|(d, _)| *d != device) {
                    let why = CallEnd::Elsewhere;
                    let _ = self.call_say(&who, d, Body::CallEnd { room: *room, why });
                }
                // The room is where they write to us, as they see it.
                let Some(q) = self.data.contacts[i].mine.clone() else {
                    return self.hang_up();
                };
                self.join_room(room, &q.relay_url, q.onion_url.as_deref());
            }
            Body::CallEnd { room, why } => {
                let Some(call) =
                    (self.calls.now.as_mut()).filter(|c| c.rooms.contains(&(device, room)))
                else {
                    return;
                };
                call.rooms.retain(|(d, _)| *d != device);
                match (call.stage, why) {
                    (CallStage::Ringing, CallEnd::Over) => {
                        self.calls.now = None;
                        self.missed_call(i);
                    }
                    (CallStage::Ringing, _) => {
                        self.end_call(why, "call, taken on another device");
                    }
                    // Another device of theirs may still ring.
                    (CallStage::Calling, CallEnd::Busy) if !call.rooms.is_empty() => {}
                    (CallStage::Calling, CallEnd::Busy) => self.end_call(why, "call, busy"),
                    (CallStage::Calling, _) => {
                        self.end_call(CallEnd::Elsewhere, "call, declined");
                    }
                    _ => self.end_call(CallEnd::Over, "call, no connection"),
                }
            }
            _ => {}
        }
    }

    fn offered(&mut self, i: usize, device: Ed25519Key, room: CallRoom, at: u64, key: &[u8]) {
        let c = &self.data.contacts[i];
        let who = c.key;
        let quiet = muted(c.muted_until) || (self.dnd() && !c.dnd_notify);
        let Ok(theirs) = CallOpener::new(key) else {
            return;
        };
        if now().abs_diff(at) > LATE {
            return self.missed_call(i);
        }
        let mut crossed = false;
        if let Some(call) = &self.calls.now {
            // We called each other: the smaller key's call goes on.
            crossed = call.who == who && call.stage == CallStage::Calling;
            // Ours as they know it: on a linked device, the main one's.
            let main = self.data.primary.as_ref().map(|p| p.ed25519);
            let me = c.profile.or(main).unwrap_or_else(|| self.me());
            if crossed && me < who {
                return;
            }
            if !crossed {
                let why = CallEnd::Busy;
                let _ = self.call_say(&who, &device, Body::CallEnd { room, why });
                return self.missed_call(i);
            }
        }
        if quiet && !crossed {
            return self.missed_call(i);
        }
        let crossed_id = self.calls.now.as_ref().map(|c| c.id);
        if let Some(ours) = self.calls.now.take() {
            for (d, room) in ours.rooms {
                let why = CallEnd::Elsewhere;
                let _ = self.call_say(&who, &d, Body::CallEnd { room, why });
            }
        }
        let id = crossed_id.unwrap_or_else(|| self.new_call_id());
        self.calls.now = Some(Call {
            id,
            who,
            stage: CallStage::Ringing,
            rooms: vec![(device, room)],
            until: Instant::now() + RING,
            since: None,
            ours: None,
            theirs: Some(theirs),
            audio: None,
            line: None,
        });
        // Whoever pressed Call wants to talk.
        if crossed && let Err(e) = self.answer_call(id) {
            self.note(e);
        }
    }

    /// The onion address for a call: at home our own, as `start_links` has it
    /// for the chats. A contact's record may lack it, and the chat still works.
    fn call_onion(&self, relay: &str, onion: Option<&str>) -> Option<String> {
        match same_url(relay, &self.data.relay_url) {
            true => self.data.onion_url.clone(),
            false => onion.map(Into::into),
        }
    }

    /// Both keys are known: into the room.
    fn join_room(&mut self, room: CallRoom, relay: &str, onion: Option<&str>) {
        let onion = self.call_onion(relay, onion);
        let way = route(relay, onion.as_deref(), &self.data, &self.path);
        let to = way.and_then(|(url, dial)| {
            crate::relay::Dialer::new(url, dial).map_err(|_| "bad relay URL".into())
        });
        let to = match to {
            Ok(to) => to,
            Err(e) => {
                self.note(e);
                return self.hang_up();
            }
        };
        let wake = self.events_tx.clone();
        let Some(call) = &mut self.calls.now else {
            return;
        };
        let (Some(ours), Some(theirs)) = (call.ours.take(), call.theirs.take()) else {
            return;
        };
        let (audio, sound) = voice::sound();
        let (tx, news) = mpsc::channel(1);
        // The end is the channel closing, whatever the reason.
        let task = tokio::spawn(async move {
            let nowhere = || Link {
                who: [0; 32],
                relay: String::new(),
            };
            let ready = || {
                let _ = tx.try_send(());
                let _ = wake.try_send((nowhere(), Event::Nearby));
            };
            voice::run(to, room, (ours, theirs), sound, ready).await;
            drop(tx);
            let _ = wake.try_send((nowhere(), Event::Nearby));
        });
        call.stage = CallStage::Connecting;
        call.audio = Some(audio);
        call.line = Some(Line {
            news,
            task: task.abort_handle(),
        });
    }

    /// What the line says.
    pub(super) fn call_events(&mut self) {
        let Some(call) = &mut self.calls.now else {
            return;
        };
        let Some(line) = &mut call.line else {
            return;
        };
        if line.news.try_recv().is_ok() {
            call.stage = CallStage::Talking;
            call.since = Some(Instant::now());
        }
        if line.news.is_closed() && line.news.is_empty() {
            self.end_call(CallEnd::Over, "call, no connection");
        }
    }

    pub(super) fn call_tick(&mut self) {
        self.call_events();
        if let Some(call) = &self.calls.now {
            let (stage, over) = (call.stage, Instant::now() >= call.until);
            let i = self.index(&call.who).filter(|&i| self.callable(i));
            match (i, stage) {
                // Blocked or deleted meanwhile.
                (None, _) => self.hang_up(),
                (_, CallStage::Calling) if over => self.end_call(CallEnd::Over, "call, no answer"),
                (Some(i), CallStage::Ringing) if over => {
                    self.calls.now = None;
                    self.missed_call(i);
                    self.persist();
                }
                _ => {}
            }
        }
        if !self.is_primary() {
            return;
        }
        let clock = now();
        for i in 0..self.data.contacts.len() {
            let c = &self.data.contacts[i];
            let key = c.key;
            if !self.owes_calls(i) {
                self.calls.due.remove(&key);
                continue;
            }
            let due = *self.calls.due.entry(key).or_insert_with(near::due);
            if due <= clock
                && self.has_session(&key)
                && let Err(e) = self.calls_tell(i)
            {
                self.calls.due.insert(key, clock + near::REFUSED_WAIT);
                self.note(e);
            }
        }
    }

    /// What contact `i` should have heard: our setting, on the devices of
    /// theirs that are listed now.
    fn calls_word(&self, i: usize) -> data::CallsTold {
        let devices = self.data.contacts[i].their_devices.as_ref();
        data::CallsTold {
            on: self.calls.on,
            devices: devices.filter(|_| self.calls.on).map_or(0, |d| d.no),
        }
    }

    fn owes_calls(&self, i: usize) -> bool {
        let c = &self.data.contacts[i];
        let word = self.calls_word(i);
        c.understands >= CALLS_LEVEL
            && c.calls.told.unwrap_or_default() != word
            && !(self.calls.telling.values()).any(|(k, w)| *k == c.key && *w == word)
            && self.callable(i)
            && self.is_primary()
            // With Tor on, a relay without an onion address has no link:
            // nothing is encrypted for it.
            && (self.out_addr(i)).is_some_and(|a| self.live(&c.key, &a.relay_url).is_some())
    }

    /// Contact `i` may not have what we told them. One who never heard of
    /// our calls hears nothing now either.
    pub(super) fn calls_unsure(&mut self, i: usize) {
        let c = &mut self.data.contacts[i];
        if let Some(told) = &mut c.calls.told {
            // No list has this number, so any word is owed again.
            told.devices = u64::MAX;
        }
        let key = c.key;
        self.calls.telling.retain(|_, (k, _)| *k != key);
    }

    /// The relay refused `client_id` for good: later again.
    pub(super) fn calls_refused(&mut self, client_id: u64) {
        if let Some((key, _)) = self.calls.telling.remove(&client_id) {
            self.calls.due.insert(key, now() + near::REFUSED_WAIT);
        }
    }

    /// Tells contact `i` whether we take calls, if they have not heard it.
    pub(super) fn calls_tell(&mut self, i: usize) -> Result<(), String> {
        if !self.owes_calls(i) {
            return Ok(());
        }
        let (key, word) = (self.data.contacts[i].key, self.calls_word(i));
        // From here they may know it, whether or not we hear so.
        self.data.contacts[i]
            .calls
            .told
            .get_or_insert_default()
            .devices = u64::MAX;
        let id = self.transmit_each(&key, Body::Calls { on: word.on }, false)?;
        self.calls.telling.retain(|_, (k, _)| *k != key);
        self.calls.telling.insert(id, (key, word));
        Ok(())
    }

    pub(super) fn calls_told(&mut self, client_id: u64) {
        if let Some((key, word)) = self.calls.telling.remove(&client_id)
            && let Some(i) = self.index(&key)
        {
            self.data.contacts[i].calls.told = Some(word);
            self.persist();
        }
    }
}

#[cfg(test)]
#[path = "call_tests.rs"]
mod tests;
