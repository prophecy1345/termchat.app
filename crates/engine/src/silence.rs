//! ADR-106: a message that goes out if the person goes silent. One device of
//! theirs, the keeper, holds the text and sends it; the others only tell it
//! that they were used.

use super::event_time::show_event_time;
use super::*;
use crate::data::{SilencePlan, SilenceTold, SilenceWatch};
use termchat_core::proto::SILENCE_LEVEL;

/// Days without a sign of life the setup offers.
pub const SILENCE_DAYS: [u16; 5] = [2, 3, 7, 14, 30];
pub const MAX_SILENCE_CONTACTS: usize = 5;
/// Beside every button that turns it on.
pub const SILENCE_NOTICE: &str =
    "This is not an emergency service. It sends only if this device is on, online and unlocked.";
/// The person's own text, in bytes.
pub const MAX_SILENCE_TEXT: usize = 4000;

const DAY: u64 = 86_400;
/// The warning stands so long, online, before anything goes.
const WARNING: u32 = 86_400;
/// Between two signs of life, and between two answers to them.
const GAP: u64 = 12 * 3600;
/// A sign without an answer goes again, sooner once the warning stands.
const RETRY: Duration = Duration::from_secs(3600);
const RETRY_WARNED: Duration = Duration::from_secs(60);
/// What one tick adds to the warning at most: a stopped program is not running.
const STEP: Duration = Duration::from_secs(60);
/// After sleep the links look alive and may be dead: a sign of life that waits
/// at the relay is heard, or the loss of a link noticed, before anything goes.
const HOLD: Duration = Duration::from_secs(10);
/// While the warning stands, it is said again this often.
const AGAIN: u64 = 3600;
/// Sleep between two contacts with the relay counts up to this: a phone back
/// from days without a network does not send at once.
const MAX_SLEPT: Duration = Duration::from_secs(2 * AGAIN);
/// What a crash may forget of the warning, and of the last use.
const SAVE_WARNED: u32 = 600;
const SAVE_USED: u64 = 3600;
/// The messages leave within so many seconds of each other.
const SPREAD: u64 = 60;
/// How far ahead of our clock the number of a setup may be.
const MAX_AHEAD: u64 = 10 * 366 * DAY;

/// What of this is only in memory.
#[derive(Default)]
pub(super) struct SilenceRun {
    /// The last step: by `clock`, and by the wall clock.
    ticked: Option<(Duration, u64)>,
    /// The time had run out at the last step.
    standing: bool,
    /// Sleep that counts once the relay proves to be in reach.
    slept: Duration,
    /// Nothing goes for so long.
    hold: Duration,
    /// Less than a second of the warning.
    ran: Duration,
    /// The last sign that went to the keeper: when (`clock`), and of which use.
    tried: Option<(Duration, u64)>,
    /// Its frame, until the relay has it.
    unsent: Option<u64>,
    /// The person was here, also before we heard that a keeper asks for it.
    here: u64,
    /// The warning was said by a program without a screen.
    said: bool,
    /// Our devices to tell who the keeper is.
    asked: BTreeSet<Ed25519Key>,
    /// When each contact's message goes.
    go: BTreeMap<Ed25519Key, u64>,
    saved_used: u64,
    saved_warned: u32,
}

/// What the settings of each device show while it is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SilenceView {
    /// The device that sends.
    pub keeper: Ed25519Key,
    /// When the warning starts, in Unix seconds, as the keeper last said.
    pub due: u64,
    /// The last sign of life; only the keeper knows it.
    pub seen: Option<u64>,
    /// The time ran out: any sign of life stops it.
    pub warning: bool,
}

/// Time that passed, whatever the wall clock was set to. On Android also while
/// the phone slept: it wakes for moments only, and the warning on its screen
/// stands all the while. A computer that slept showed nothing to anybody.
#[cfg(target_os = "android")]
fn clock() -> Duration {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Boottime);
    Duration::try_from(t).unwrap_or_default()
}

#[cfg(not(target_os = "android"))]
fn clock() -> Duration {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed()
}

/// When an app that may be asleep looks again: at `due`, then each hour.
pub fn silence_alarm(due: u64, now: u64) -> u64 {
    match now.checked_sub(due) {
        None => due,
        Some(late) => due.saturating_add((late / AGAIN + 1).saturating_mul(AGAIN)),
    }
}

/// Asked before the automatic lock goes on where the message is kept.
pub const SILENCE_LOCK: &str =
    "This device keeps the message for when you go silent. Once it locks, it sends nothing.";

/// The same for a phone: there the lock never goes off (ADR-012).
pub const SILENCE_STAY: &str = "A locked app sends nothing, and this phone locks it in the background. First turn on \"Stay connected in the background\" in Settings, Notifications.\n\nBetter still, keep the message on a computer that is always on.";

/// Why an app that locks by itself after `minutes` cannot keep the message.
pub fn silence_locks(minutes: u64) -> String {
    format!(
        "A locked app sends nothing, and this one locks after {} min idle. First set the automatic lock to \"never\" in Settings, Security.\n\nBetter still, keep the message on a linked computer that is always on: set it up there, then leave \"termchat daemon\" running. Whoever takes that computer can read the chats on it.",
        minutes.clamp(1, 30)
    )
}

/// How the message starts, for its reader and for us to find it again.
const FIRST_WORDS: &str = "Sent automatically: ";

/// The message as the contacts get it.
pub fn silence_message(days: u16, text: &str) -> String {
    let first = format!("{FIRST_WORDS}I have not opened termchat.app for {days} days.");
    match text.trim() {
        "" => first,
        text => format!("{first}\n\n{text}"),
    }
}

impl Engine {
    /// What is on, in words, the same in every app. Empty: off.
    pub fn silence_says(&self) -> String {
        let Some(on) = self.silence() else {
            return String::new();
        };
        let mut text = match self.silence_plan() {
            Some(plan) => {
                let to = self.silence_names(&plan.to);
                let seen = show_event_time(self.data.silence.used);
                format!("This device keeps the message for {to}.\nLast sign of you: {seen}")
            }
            None => format!(
                "Your device {} keeps the message. It has to be on, online and unlocked.",
                self.silence_device(&on.keeper)
            ),
        };
        text += &format!(
            "\nThe warning starts: {}. The message goes a day later.",
            show_event_time(on.due)
        );
        if self.silence_plan().is_some() {
            text += &format!("\n\n{SILENCE_NOTICE}");
        }
        text + &self.silence_deaf_text()
    }

    /// What turning it on means, for the question before it. The message
    /// itself comes after (`silence_message`).
    pub fn silence_asks(&self, to: &[Ed25519Key], days: u16) -> String {
        let mut text = SILENCE_NOTICE.to_string();
        if let Some(on) = self.silence().filter(|s| s.keeper != self.me()) {
            text += &format!(
                "\n\nYour device {} keeps one now: it turns off once it hears of this.",
                self.silence_device(&on.keeper)
            );
        }
        text += &self.silence_deaf_text();
        text += &format!(
            "\n\nThey are not told now. Tell them yourself what to do then.\n\nAfter {days} days without you every device of yours warns for a day, then this goes to {}:",
            self.silence_names(to)
        );
        text
    }

    /// Who got the message, and when.
    pub fn silence_went(&self) -> String {
        let mut text = String::from("You were silent for days. Your message:");
        for (k, at) in self.silence_sent() {
            let who = self.silence_names(&[*k]);
            let sent = self.index(k).and_then(|i| {
                let mut all = self.data.contacts[i].messages.iter().rev();
                all.find(|m| m.mine && m.text.starts_with(FIRST_WORDS))
            });
            let how = match sent.map(|m| &m.status) {
                Some(Status::Queued | Status::Sending(_)) => {
                    "not sent yet, waits for the relay".into()
                }
                Some(Status::Failed(why)) => format!("not sent: {why}"),
                _ => format!("sent {}", show_event_time(*at)),
            };
            text += &format!("\n{who} · {how}");
        }
        text + "\nIt is off now. \"I am back\" sends them one line saying so."
    }

    fn silence_names(&self, keys: &[Ed25519Key]) -> String {
        let name = |k| match self.index(k) {
            Some(i) => self.name(&self.data.contacts[i]),
            None => "a deleted contact".into(),
        };
        keys.iter().map(name).collect::<Vec<_>>().join(", ")
    }

    /// Our device `k`, by its label.
    fn silence_device(&self, k: &Ed25519Key) -> String {
        let row = self.device_rows().into_iter().find(|(x, _)| x == k);
        row.map(|(_, label)| label)
            .filter(|l| !l.is_empty())
            .unwrap_or_else(|| termchat_core::fingerprint(k)[..11].into())
    }

    fn silence_deaf_text(&self) -> String {
        let deaf = self.silence_deaf();
        if deaf.is_empty() {
            return String::new();
        }
        let names: Vec<_> = deaf.iter().map(|k| self.silence_device(k)).collect();
        format!(
            "\n\nUpdate termchat.app there, or using it will not count: {}.",
            names.join(", ")
        )
    }

    /// `None`: off.
    pub fn silence(&self) -> Option<SilenceView> {
        let w = self.data.silence.watch?;
        let due = w.due?;
        Some(SilenceView {
            keeper: w.device,
            due,
            seen: self.silence_plan().map(|_| self.data.silence.used),
            warning: now() >= due,
        })
    }

    /// What this device keeps, if it is the keeper.
    pub fn silence_plan(&self) -> Option<&SilencePlan> {
        self.data.silence.plan.as_ref()
    }

    /// Our devices whose version gives no sign of life.
    pub fn silence_deaf(&self) -> Vec<Ed25519Key> {
        let own = self.data.contacts.iter().filter(|c| c.own);
        own.filter(|c| self.lists(&c.key) && c.understands < SILENCE_LEVEL)
            .map(|c| c.key)
            .collect()
    }

    /// Whether contact `i` can get the message.
    pub fn silence_takes(&self, i: usize) -> Result<(), String> {
        let c = self.writable(i)?;
        if c.notes || c.ai || self.is_request(&c.key) {
            return Err("choose people from your contacts".into());
        }
        if c.request_pending || c.theirs.is_none() {
            return Err("they have not accepted your request yet".into());
        }
        if c.no_history {
            return Err("a chat without history keeps nothing for later".into());
        }
        Ok(())
    }

    /// Makes this device the keeper, or changes what it keeps. Another
    /// keeper goes off once it hears of it: ask first.
    pub fn keep_silence(&mut self, to: &[usize], text: &str, days: u16) -> Result<(), String> {
        if !SILENCE_DAYS.contains(&days) {
            return Err("choose 2, 3, 7, 14 or 30 days".into());
        }
        if text.len() > MAX_SILENCE_TEXT {
            return Err("message too long".into());
        }
        let mut keys = Vec::new();
        for &i in to {
            self.silence_takes(i)?;
            let c = &self.data.contacts[i];
            if !keys.contains(&c.key) {
                keys.push(c.key);
            }
        }
        if keys.is_empty() || keys.len() > MAX_SILENCE_CONTACTS {
            return Err(format!("choose 1 to {MAX_SILENCE_CONTACTS} contacts"));
        }
        let t = now();
        let last = self.data.silence.watch.map_or(0, |w| w.seq);
        let before = self.data.silence.clone();
        self.data.silence = data::Silence {
            watch: Some(SilenceWatch {
                seq: t.max(last + 1),
                device: self.me(),
                due: Some(t + u64::from(days) * DAY),
            }),
            plan: Some(SilencePlan {
                to: keys,
                text: text.trim().into(),
                days,
                ..Default::default()
            }),
            used: t,
            ..Default::default()
        };
        if !self.persist() {
            self.data.silence = before;
            return Err(self.take_note());
        }
        self.silence_run = SilenceRun::default();
        Ok(())
    }

    /// Turns it off, on the keeper.
    pub fn stop_silence(&mut self) -> Result<(), String> {
        if self.data.silence.plan.is_none() {
            return Err("turn it off on the device that keeps the message".into());
        }
        let before = self.data.silence.clone();
        self.silence_over();
        if !self.persist() {
            self.data.silence = before;
            return Err(self.take_note());
        }
        Ok(())
    }

    /// The person is here: a password typed, a key, a click, a touch. Never
    /// for what a script does or the app does by itself. Cheap.
    pub fn person_here(&mut self) {
        self.silence_run.here = now();
        let s = &mut self.data.silence;
        let Some(w) = s.watch.as_mut().filter(|w| w.due.is_some()) else {
            return;
        };
        s.used = self.silence_run.here;
        // The keeper knows at once; the others wait for its word.
        if let Some(plan) = &s.plan {
            w.due = Some(s.used + u64::from(plan.days) * DAY);
        }
    }

    /// `person_here` for an engine that is open already: the password proves
    /// that it is them, not a script. `false`: it was the duress password,
    /// and everything is erased.
    pub fn alive(&mut self, password: &[u8]) -> Result<bool, String> {
        use device_state::StateOpenError::Core;
        match device_state::load_state(&self.path, password, self.device.as_ref()) {
            Ok(_) => {
                self.person_here();
                Ok(true)
            }
            Err(Core(CoreError::Duress)) => {
                self.finish_wipe("");
                // As at unlock: what cannot be erased is cut to nothing.
                if !self.gone {
                    wipe_state(&self.path, self.device.as_ref());
                    self.gone = true;
                    self.happened.push(Happened::Wiped(String::new()));
                }
                Ok(false)
            }
            Err(Core(CoreError::WrongPassword)) => Err("wrong password".into()),
            Err(e) => Err(e.text()),
        }
    }

    /// The keeper is this device, or the relay has our word for it, or it
    /// need not be told.
    pub fn sign_given(&self) -> bool {
        let run = &self.silence_run;
        (run.tried.is_some() && run.unsent.is_none()) || !self.owes_sign(now())
    }

    /// The relay has frame `client_id`.
    pub(super) fn sign_accepted(&mut self, client_id: u64) {
        self.silence_run.unsent.take_if(|id| *id == client_id);
    }

    /// For a program without a screen: `true` once when the warning starts.
    /// Not to someone who was here just now: the keeper hears of that.
    pub fn silence_warns(&mut self) -> bool {
        let here = self.silence_run.here;
        let warning = self.silence().is_some_and(|s| s.warning && here < s.due);
        !std::mem::replace(&mut self.silence_run.said, warning) && warning
    }

    /// Who got the message, and when; until `silence_seen`.
    pub fn silence_sent(&self) -> &[(Ed25519Key, u64)] {
        match self.data.silence.plan {
            Some(_) => &[],
            None => &self.data.silence.sent,
        }
    }

    pub fn silence_seen(&mut self) {
        self.data.silence.sent.clear();
        self.persist();
    }

    /// The button "I am back": one line to those who got the message.
    pub fn silence_back(&mut self) -> Result<(), String> {
        while let Some(&(key, at)) = self.silence_sent().first() {
            // Gone from the list in the save that sends it.
            self.data.silence.sent.remove(0);
            if let Some(i) = self.index(&key).filter(|&i| self.writable(i).is_ok())
                && let Err(e) = self.send(i, "I am back.")
            {
                self.data.silence.sent.insert(0, (key, at));
                return Err(e);
            }
        }
        self.persist();
        Ok(())
    }

    /// Off on this device, the keeper; the others hear it from `tell_watch`.
    fn silence_over(&mut self) {
        let s = &mut self.data.silence;
        s.plan = None;
        if let Some(w) = &mut s.watch {
            w.due = None;
        }
        self.silence_run = SilenceRun::default();
    }

    /// Our device `i` was used at `at`, `ago` seconds before it said so.
    pub(super) fn sign_heard(&mut self, i: usize, at: u64, ago: u64) {
        // Amendment 2: what did not wait at the relay was sent just now, so
        // the two clocks need not agree. Else a clock ahead buys no time.
        let at = match self.caught_up(i) {
            true => now().saturating_sub(ago),
            false => at.min(now()),
        };
        let s = &mut self.data.silence;
        if s.plan.is_some() {
            s.used = s.used.max(at);
        }
        // It asks because it does not know better, so it is answered, also by
        // one that is the keeper no more: a lost word heals here.
        self.silence_run.asked.insert(self.data.contacts[i].key);
    }

    /// Our device `i` says who keeps the message. The latest setup wins on
    /// every device, in whatever order they hear of it.
    pub(super) fn watch_heard(&mut self, i: usize, heard: SilenceWatch) {
        let me = self.me();
        if heard.seq > now().saturating_add(MAX_AHEAD)
            || !(heard.device == me || self.lists(&heard.device))
        {
            return;
        }
        let from = self.data.contacts[i].key;
        let s = &mut self.data.silence;
        let order = |w: &SilenceWatch| (w.seq, w.device);
        match &mut s.watch {
            Some(w) if order(w) > order(&heard) => {
                self.silence_run.asked.insert(from);
            }
            Some(w) if order(w) == order(&heard) => {
                if w.due.is_none() {
                    // Off is for good: a setup after it has a later number.
                    if heard.due.is_some() {
                        self.silence_run.asked.insert(from);
                    }
                } else if w.device != me {
                    w.due = match heard.due {
                        Some(due) if w.device != from => w.due.max(Some(due)),
                        due => due,
                    };
                    if w.device == from
                        && heard.due > Some(now())
                        && let Some((_, at)) = self.silence_run.tried.take()
                    {
                        s.known = at;
                    }
                }
            }
            w => {
                *w = Some(heard);
                s.known = 0;
                // Whoever unlocked us before this word came was here too.
                s.used = s.used.max(self.silence_run.here);
                if heard.device == me {
                    // Of ours, and we know nothing of it: it is off.
                    w.iter_mut().for_each(|w| w.due = None);
                    self.silence_run.asked.insert(from);
                }
                if s.plan.take().is_some() {
                    self.silence_run = SilenceRun::default();
                    self.happened.push(Happened::Notice(
                        "If I go silent: set up later on another device of yours, so the message kept here is erased.".into(),
                    ));
                }
            }
        }
    }

    pub(super) fn silence_tick(&mut self) {
        let (at, t) = (clock(), now());
        let last = self.silence_run.ticked.replace((at, t));
        // What was told may have been lost with the program that told it, and
        // a device that knows of no keeper gives no signs: once more.
        if last.is_none() && self.silence().is_some() {
            (self.data.contacts.iter_mut()).for_each(|c| c.silence_told = None);
        }
        let (was, wall) = last.unwrap_or((at, t));
        let mut ran = at.saturating_sub(was);
        if ran > STEP || t.abs_diff(wall) > STEP.as_secs() {
            self.silence_woke(ran);
            ran = Duration::ZERO;
        }
        self.silence_step(t, ran);
    }

    /// The device slept, or its clock was set. `slept`: by `clock`.
    fn silence_woke(&mut self, slept: Duration) {
        let run = &mut self.silence_run;
        run.hold = HOLD;
        // A phone often wakes for a second, too short to reach the relay.
        if run.standing {
            run.slept = run.slept.saturating_add(slept).min(MAX_SLEPT);
        }
        if self.silence().is_some() {
            self.links.values().for_each(|l| l.relay.check());
        }
    }

    /// `ran`: the time this program ran since the last step.
    fn silence_step(&mut self, t: u64, ran: Duration) {
        let Some(w) = self.data.silence.watch.filter(|_| !self.gone) else {
            return;
        };
        let me = self.me();
        // Taken off our list, the keeper or this device: nothing is kept.
        if self.removed() || (w.device != me && !self.lists(&w.device)) {
            self.data.silence = data::Silence::default();
            self.silence_run = SilenceRun::default();
            self.persist();
            if w.due.is_some() {
                self.happened.push(Happened::Notice(
                    "If I go silent is off: the device that kept the message was removed.".into(),
                ));
            }
            return;
        }
        if w.due.is_some() {
            // A clock set back must not leave us silent for years.
            let s = &mut self.data.silence;
            s.used = s.used.min(t);
            s.known = s.known.min(t);
            self.silence_run.saved_used = self.silence_run.saved_used.min(t);
            match w.device == me {
                true => {
                    self.silence_prune();
                    self.keep_step(t, ran);
                }
                false => self.sign_step(t),
            }
            let used = self.data.silence.used;
            if used >= self.silence_run.saved_used.saturating_add(SAVE_USED) {
                self.silence_run.saved_used = used;
                self.persist();
            }
        }
        self.tell_watch();
    }

    /// On the keeper: the warning, then the messages.
    fn keep_step(&mut self, t: u64, ran: Duration) {
        let s = &mut self.data.silence;
        let (Some(w), Some(plan)) = (&mut s.watch, &mut s.plan) else {
            return;
        };
        let due = s.used + u64::from(plan.days) * DAY;
        w.due = Some(due);
        self.silence_run.standing = t >= due;
        if t < due {
            self.silence_run.slept = Duration::ZERO;
            self.silence_run.go.clear();
            self.silence_run.saved_warned = 0;
            if std::mem::take(&mut plan.warned) > 0 && s.sent.is_empty() {
                self.persist();
            } else if !s.sent.is_empty() {
                // Back while the messages were leaving: the rest stay.
                self.silence_over();
                self.persist();
            }
            return;
        }
        if !self.silence_online() {
            return;
        }
        let ran = ran.min(STEP);
        self.silence_run.hold = self.silence_run.hold.saturating_sub(ran);
        if !self.silence_run.hold.is_zero() {
            return;
        }
        let slept = std::mem::take(&mut self.silence_run.slept);
        let Some(plan) = &mut self.data.silence.plan else {
            return;
        };
        if plan.warned < WARNING {
            self.silence_run.ran += ran + slept;
            let whole = self.silence_run.ran.as_secs();
            self.silence_run.ran -= Duration::from_secs(whole);
            plan.warned = plan.warned.saturating_add(whole.min(WARNING.into()) as u32);
            if plan.warned >= self.silence_run.saved_warned + SAVE_WARNED {
                self.silence_run.saved_warned = plan.warned;
                self.persist();
            }
            return;
        }
        for key in plan.to.clone() {
            let at = *(self.silence_run.go.entry(key))
                .or_insert_with(|| t + getrandom::u64().unwrap_or(0) % SPREAD);
            if at <= t && !self.silence_send(key, t) {
                return;
            }
        }
        if (self.data.silence.plan.as_ref()).is_some_and(|p| p.to.is_empty()) {
            self.silence_over();
            self.persist();
        }
    }

    /// The message to `key`. `false`: not saved, so not sent; try again.
    fn silence_send(&mut self, key: Ed25519Key, t: u64) -> bool {
        let before = self.data.silence.clone();
        let i = self.index(&key);
        let s = &mut self.data.silence;
        let (Some(plan), Some(i)) = (&mut s.plan, i) else {
            return true;
        };
        let text = silence_message(plan.days, &plan.text);
        // Taken off in the save that sends it: a crash sends to nobody twice.
        plan.to.retain(|k| *k != key);
        s.sent.push((key, t));
        let Err(e) = self.send(i, &text) else {
            return true;
        };
        self.data.silence = before;
        if self.writable(i).is_ok() {
            return false;
        }
        if let Some(plan) = &mut self.data.silence.plan {
            plan.to.retain(|k| *k != key);
        }
        self.note(format!("a message was not sent: {e}"));
        true
    }

    /// Who cannot be written to any more is taken off.
    fn silence_prune(&mut self) {
        let Some(plan) = &self.data.silence.plan else {
            return;
        };
        let takes = |k: &Ed25519Key| {
            self.index(k)
                .map(|i| &self.data.contacts[i])
                .is_some_and(|c| !c.blocked && !c.left && !c.no_history)
        };
        let to: Vec<_> = plan.to.iter().copied().filter(takes).collect();
        if to.len() == plan.to.len() {
            return;
        }
        if to.is_empty() && self.data.silence.sent.is_empty() {
            self.silence_over();
            self.happened.push(Happened::Notice(
                "If I go silent is off: nobody is left to get the message.".into(),
            ));
        } else if let Some(plan) = &mut self.data.silence.plan {
            plan.to = to;
        }
        self.persist();
    }

    /// No sign of life waits for us at the relay.
    fn silence_online(&self) -> bool {
        self.links.values().any(|l| l.connected)
            && (0..self.data.contacts.len()).all(|i| {
                let c = &self.data.contacts[i];
                !c.own || !self.lists(&c.key) || self.caught_up(i)
            })
    }

    /// Another device is the keeper and has to hear that this one was used.
    fn owes_sign(&self, t: u64) -> bool {
        let s = &self.data.silence;
        let due = s
            .watch
            .filter(|w| w.device != self.me())
            .and_then(|w| w.due);
        due.is_some_and(|due| {
            s.used > s.known && (t >= due || s.used >= s.known.saturating_add(GAP))
        })
    }

    /// On the others: the keeper hears that this one was used.
    fn sign_step(&mut self, t: u64) {
        if !self.owes_sign(t) {
            return;
        }
        let s = &self.data.silence;
        let (Some(w), used) = (s.watch, s.used) else {
            return;
        };
        let warned = w.due.is_some_and(|due| t >= due);
        let wait = if warned { RETRY_WARNED } else { RETRY };
        if (self.silence_run.tried).is_some_and(|(at, _)| clock().saturating_sub(at) < wait) {
            return;
        }
        let ago = t.saturating_sub(used);
        if let Some(id) = self.silence_tell(w.device, Body::SignOfLife { at: used, ago }) {
            self.silence_run.tried = Some((clock(), used));
            self.silence_run.unsent = Some(id);
        }
    }

    /// The keeper's word goes to each of our devices when it changed, and
    /// ours to who asked.
    fn tell_watch(&mut self) {
        let Some(w) = self.data.silence.watch else {
            return;
        };
        let word = SilenceTold {
            seq: w.seq,
            due: w.due,
        };
        let keeper = w.device == self.me();
        let owed = |c: &Contact| {
            c.own
                && c.understands >= SILENCE_LEVEL
                && self.lists(&c.key)
                && (self.silence_run.asked.contains(&c.key)
                    || keeper
                        && c.silence_told.is_none_or(|told| match (told.due, w.due) {
                            _ if told.seq != w.seq => true,
                            (Some(a), Some(b)) => a.abs_diff(b) >= GAP,
                            (a, b) => a != b,
                        }))
        };
        let keys: Vec<_> = (self.data.contacts.iter().filter(|c| owed(c)))
            .map(|c| c.key)
            .collect();
        for key in keys {
            let body = Body::SilenceWatch {
                seq: w.seq,
                device: w.device,
                due: w.due,
            };
            if self.silence_tell(key, body).is_some()
                && let Some(i) = self.index(&key)
            {
                self.silence_run.asked.remove(&key);
                self.data.contacts[i].silence_told = Some(word);
                self.persist();
            }
        }
    }

    /// To a device of ours, if its relay can be reached now: the frame's id.
    fn silence_tell(&mut self, key: Ed25519Key, body: Body) -> Option<u64> {
        if self.own_away(&key) || !self.has_session(&key) {
            return None;
        }
        self.transmit(&key, body).ok()
    }
}

#[cfg(test)]
#[path = "silence_tests.rs"]
mod tests;
