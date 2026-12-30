//! ADR-098: who calls whom, over the chat, and ADR-107: whose camera is on.
//! The voice itself is `voice.rs`, the video `video.rs`.

use super::choice::About;
use super::*;
use crate::video::{self, CallCamera, CallScreen, VideoNow};
use crate::voice::{self, CallAudio};
use termchat_core::proto::{CallEnd, CallRoom};
use termchat_core::{CallOpener, CallSealer};

/// How long it rings.
const RING: Duration = Duration::from_secs(45);
/// An offer further than this from now, in seconds, does not ring: it came
/// late, or says a time to come so as to ring whenever it is read.
const LATE: u64 = 60;
/// They answer a camera by themselves; later than this they never will.
const VIDEO_ANSWER: Duration = Duration::from_secs(20);
/// So many new video rooms of theirs at once, then one in ten seconds.
const VIDEO_ROOMS: u64 = 5;

/// Calls in this run. No `Debug`: a call holds keys.
pub(super) struct Calls {
    pub(super) on: bool,
    video: bool,
    now: Option<Call>,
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
    /// The relay of its rooms.
    relay: Option<String>,
    video: Option<Video>,
    /// Rooms we named for it: a late answer for one of them is no new camera.
    video_rooms: Vec<CallRoom>,
    /// How often they named one.
    video_asked: u64,
}

/// The second connection of a call, from the first camera on.
struct Video {
    room: CallRoom,
    /// Ours, until their key is here too.
    ours: Option<CallSealer>,
    since: Instant,
    flow: video::Shared,
    ends: Option<(CallCamera, CallScreen)>,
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
    pub(super) fn new(on: bool, video: bool) -> Self {
        Self {
            on,
            video,
            now: None,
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

/// Makes the interface look again.
fn call_news(wake: &Sender<RelayEvent>) {
    let nowhere = Link {
        who: [0; 32],
        relay: String::new(),
    };
    let _ = wake.try_send((nowhere, Event::Nearby));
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
        "You can call a contact who has calls on too, and they can call you. Your contacts are told that you take calls.\n\nThe voice is end-to-end encrypted and goes through the relay of the one who calls. That relay learns that two addresses had a call, when and for how long. It does not learn who you are or anything you say. Your contact does not see your IP address."
    }

    /// Both have calls on.
    pub fn calls_with(&self, key: &Ed25519Key) -> bool {
        self.calls.on
            && (self.index(key))
                .is_some_and(|i| self.data.contacts[i].calls.theirs && self.callable(i))
    }

    pub(super) fn callable(&self, i: usize) -> bool {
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
            relay: None,
            video: None,
            video_rooms: Vec::new(),
            video_asked: 0,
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
                    self.choice_unsure(i, About::Calls);
                }
                self.data.contacts[i].calls.theirs = on;
            }
            Body::Video { on } => {
                if on && !self.data.contacts[i].video.theirs {
                    self.choice_unsure(i, About::Video);
                }
                self.data.contacts[i].video.theirs = on;
            }
            Body::CallVideo { room, video, key } => {
                self.video_heard(&who, device, room, video, &key.0);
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
            relay: None,
            video: None,
            video_rooms: Vec::new(),
            video_asked: 0,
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

    fn call_dialer(
        &self,
        relay: &str,
        onion: Option<&str>,
    ) -> Result<crate::relay::Dialer, String> {
        let (url, dial) = route(relay, onion, &self.data, &self.path)?;
        crate::relay::Dialer::new(url, dial).map_err(|_| "bad relay URL".into())
    }

    /// Both keys are known: into the room.
    fn join_room(&mut self, room: CallRoom, relay: &str, onion: Option<&str>) {
        let onion = self.call_onion(relay, onion);
        let to = match self.call_dialer(relay, onion.as_deref()) {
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
            let ready = || {
                let _ = tx.try_send(());
                call_news(&wake);
            };
            voice::run(to, room, (ours, theirs), sound, ready).await;
            drop(tx);
            call_news(&wake);
        });
        call.stage = CallStage::Connecting;
        call.relay = Some(relay.into());
        call.audio = Some(audio);
        call.line = Some(Line {
            news,
            task: task.abort_handle(),
        });
    }

    /// Turns video in calls on or off; the contacts are told.
    pub fn set_video(&mut self, on: bool) {
        self.calls.video = on;
        if !on && let Some(call) = &mut self.calls.now {
            call.video = None;
        }
    }

    /// What a person reads before turning it on.
    pub fn video_notice() -> &'static str {
        "In a call with a contact who has video on too, each of you can turn the camera on. It is off until you press Camera, and you see theirs only after you press Show. Your contacts are told that you take video.\n\nThe video is end-to-end encrypted and goes through the same relay as the voice. That relay also learns that there is video, when each camera is on, and which of two picture sizes it uses. It does not see the picture, or whether anything moves in it.\n\nEach camera takes up to 180 MB an hour. There is no video over Tor."
    }

    /// ADR-107: not over Tor.
    pub(super) fn takes_video(&self) -> bool {
        self.calls.on && self.calls.video && !self.data.tor
    }

    /// Both have video on.
    pub fn video_with(&self, key: &Ed25519Key) -> bool {
        self.takes_video()
            && self.calls_with(key)
            && (self.index(key)).is_some_and(|i| self.data.contacts[i].video.theirs)
    }

    /// The camera of call `id`, on or off.
    pub fn set_camera(&mut self, id: u64, on: bool) -> Result<(), String> {
        let call = self.calls.now.as_ref().filter(|c| c.id == id);
        let call = call.ok_or("that call is over")?;
        if let Some(v) = &call.video {
            v.flow.set_camera(on);
            return Ok(());
        }
        if !on {
            return Ok(());
        }
        let who = call.who;
        if !self.video_with(&who) {
            return Err("this contact does not take video".into());
        }
        let &[(device, _)] = call.rooms.as_slice() else {
            return Err("the call is not connected yet".into());
        };
        if call.stage != CallStage::Talking {
            return Err("the call is not connected yet".into());
        }
        let v = self.offer_video(&who, &device, new_room()?)?;
        v.flow.set_camera(true);
        if let Some(call) = &mut self.calls.now {
            call.video_rooms.push(v.room);
            call.video = Some(v);
        }
        Ok(())
    }

    /// Shows their camera in call `id`, or stops decoding it.
    pub fn show_video(&mut self, id: u64, on: bool) {
        let call = self.calls.now.as_ref().filter(|c| c.id == id);
        if let Some(v) = call.and_then(|c| c.video.as_ref()) {
            v.flow.show(on);
        }
    }

    /// The video of the call of now, once either side turned a camera on.
    pub fn video(&self) -> Option<VideoNow> {
        Some(self.calls.now.as_ref()?.video.as_ref()?.flow.now())
    }

    /// Its two ends, given once for each connection.
    pub fn call_video(&mut self) -> Option<(CallCamera, CallScreen)> {
        self.calls.now.as_mut()?.video.as_mut()?.ends.take()
    }

    /// Tells them our key for `room`.
    fn offer_video(
        &mut self,
        who: &Ed25519Key,
        device: &Ed25519Key,
        video: CallRoom,
    ) -> Result<Video, String> {
        let rooms = self.calls.now.as_ref().map(|c| c.rooms.as_slice());
        let Some(&[(_, room)]) = rooms else {
            return Err("that call is over".into());
        };
        let ours = CallSealer::new();
        let key = proto::SecretBytes(ours.key().to_vec());
        self.call_say(who, device, Body::CallVideo { room, video, key })?;
        Ok(Video {
            room: video,
            ours: Some(ours),
            since: Instant::now(),
            flow: video::Shared::new(),
            ends: None,
            line: None,
        })
    }

    /// Their camera, or their answer to ours.
    fn video_heard(
        &mut self,
        who: &Ed25519Key,
        device: Ed25519Key,
        room: CallRoom,
        video: CallRoom,
        key: &[u8],
    ) {
        let Ok(theirs) = CallOpener::new(key) else {
            return;
        };
        if !self.video_with(who) {
            return;
        }
        let Some(call) = (self.calls.now.as_ref()).filter(|c| {
            matches!(c.stage, CallStage::Connecting | CallStage::Talking)
                && c.rooms.contains(&(device, room))
        }) else {
            return;
        };
        let mut camera = false;
        if let Some(v) = &call.video {
            let waits = v.ours.is_some();
            if v.room == video {
                // Twice: the first one counts.
                if waits {
                    self.join_video(theirs);
                }
                return;
            }
            // Both pressed at once: the smaller room stays.
            if waits && v.room < video {
                return;
            }
            // Else theirs is over, and ours will be.
            camera = v.flow.now().ours;
        }
        let since = call.since.map_or(0, |t| t.elapsed().as_secs());
        if call.video_rooms.contains(&video) || call.video_asked >= VIDEO_ROOMS + since / 10 {
            return;
        }
        if let Some(call) = &mut self.calls.now {
            call.video_asked += 1;
        }
        match self.offer_video(who, &device, video) {
            Ok(v) => {
                v.flow.set_camera(camera);
                if let Some(call) = &mut self.calls.now {
                    call.video = Some(v);
                }
                self.join_video(theirs);
            }
            Err(e) => self.note(e),
        }
    }

    /// Both keys for the video are known: into its room.
    fn join_video(&mut self, theirs: CallOpener) {
        let relay = self.calls.now.as_ref().and_then(|c| c.relay.clone());
        let Some(to) = relay.and_then(|url| self.call_dialer(&url, None).ok()) else {
            return;
        };
        let wake = self.events_tx.clone();
        let Some(v) = (self.calls.now.as_mut()).and_then(|c| c.video.as_mut()) else {
            return;
        };
        let Some(ours) = v.ours.take() else {
            return;
        };
        let (camera, screen, pictures) = video::ends(&v.flow);
        let (tx, news) = mpsc::channel(1);
        let (room, flow) = (v.room, v.flow.clone());
        let task = tokio::spawn(async move {
            let changed = || call_news(&wake);
            video::run(to, room, (ours, theirs), flow, pictures, changed).await;
            drop(tx);
            call_news(&wake);
        });
        v.ends = Some((camera, screen));
        v.line = Some(Line {
            news,
            task: task.abort_handle(),
        });
        call_news(&self.events_tx);
    }

    /// Video that ended by itself, or may not go on.
    fn video_events(&mut self) {
        let Some(call) = &self.calls.now else {
            return;
        };
        let Some(v) = &call.video else {
            return;
        };
        let over = match &v.line {
            Some(line) => line.news.is_closed(),
            None => v.since.elapsed() > VIDEO_ANSWER,
        };
        if !over && self.video_with(&call.who) {
            return;
        }
        if let Some(call) = &mut self.calls.now {
            call.video = None;
        }
        // The voice may have ended with it, only not heard of yet.
        self.note("the video ended");
    }

    /// What the lines say.
    pub(super) fn call_events(&mut self) {
        self.video_events();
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
    }
}

#[cfg(test)]
#[path = "call_tests.rs"]
mod tests;
