//! Settings of ours that contacts are told, each on a word of its own: that we
//! take calls (ADR-098) and video in them (ADR-107), that we take no voice messages (ADR-100).

use super::*;
use crate::data::{Choice, ChoiceTold};
use termchat_core::proto::{CALLS_LEVEL, NO_VOICE_LEVEL, VIDEO_LEVEL};

/// What the sender reads on the microphone, or when one cannot go.
pub const NO_VOICE_PLEASE: &str = "This contact does not take voice messages";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum About {
    Calls,
    NoVoice,
    Video,
}

const ALL: [About; 3] = [About::Calls, About::NoVoice, About::Video];

impl About {
    fn level(self) -> u16 {
        match self {
            Self::Calls => CALLS_LEVEL,
            Self::NoVoice => NO_VOICE_LEVEL,
            Self::Video => VIDEO_LEVEL,
        }
    }

    fn body(self, on: bool) -> Body {
        match self {
            Self::Calls => Body::Calls { on },
            Self::NoVoice => Body::NoVoice { on },
            Self::Video => Body::Video { on },
        }
    }

    fn of(self, c: &Contact) -> &Choice {
        match self {
            Self::Calls => &c.calls,
            Self::NoVoice => &c.no_voice,
            Self::Video => &c.video,
        }
    }

    fn of_mut(self, c: &mut Contact) -> &mut Choice {
        match self {
            Self::Calls => &mut c.calls,
            Self::NoVoice => &mut c.no_voice,
            Self::Video => &mut c.video,
        }
    }
}

/// What contacts are being told in this run.
#[derive(Default)]
pub(super) struct Choices {
    /// ADR-100: no voice messages, please.
    no_voice: bool,
    /// On their way, by client id.
    pub(super) telling: BTreeMap<u64, (Ed25519Key, About, ChoiceTold)>,
    /// When a contact is told, if nothing goes to them before.
    pub(super) due: BTreeMap<(Ed25519Key, About), u64>,
}

impl Choices {
    pub(super) fn new(no_voice: bool) -> Self {
        Self {
            no_voice,
            ..Self::default()
        }
    }
}

/// The newest received document `id` of `author`.
fn newest(msgs: &[Msg], author: Option<Ed25519Key>, id: u32) -> Option<usize> {
    msgs.iter()
        .rposition(|m| !m.mine && m.author == author && m.file.as_ref().is_some_and(|f| f.id == id))
}

/// Erases a voice message; nothing is left for a script to write.
fn refuse(m: &mut Msg) {
    m.file.iter_mut().for_each(FileMsg::refuse_voice);
    (m.unfetched, m.kept) = (false, false);
}

impl Engine {
    /// ADR-100: take no voice messages, or take them again; the contacts are
    /// told.
    pub fn set_no_voice(&mut self, on: bool) {
        self.choices.no_voice = on;
    }

    /// Contact `i` asked for no voice messages.
    pub fn refuses_voice(&self, i: usize) -> bool {
        (self.data.contacts.get(i)).is_some_and(|c| c.no_voice.theirs)
    }

    /// On a linked device, the word of the main one (ADR-100, amendment 1).
    pub(super) fn takes_no_voice(&self) -> bool {
        match self.data.primary.as_ref().map(|p| self.index(&p.ed25519)) {
            Some(main) => main.is_some_and(|i| self.refuses_voice(i)),
            None => self.choices.no_voice,
        }
    }

    /// Contact `i`, or our main device, says whether to send voice messages.
    pub(super) fn no_voice_heard(&mut self, i: usize, on: bool) {
        let c = &self.data.contacts[i];
        if !c.own || self.data.primary.as_ref().map(|p| p.ed25519) == Some(c.key) {
            self.data.contacts[i].no_voice.theirs = on;
        }
    }

    /// Document `id` from contact `i` is whole. If it is a voice message and
    /// we take none, it is erased and they are told again: they may not have
    /// heard (ADR-100, amendment 2). Checked as for playing, whole: what
    /// only looks like one stays a document. `true` if erased.
    pub(super) fn unwanted_voice(&mut self, i: usize, id: u32) -> bool {
        if !self.takes_no_voice() {
            return false;
        }
        let row = newest(&self.data.contacts[i].messages, None, id);
        let Some(m) = row.filter(|&m| self.play_voice(i, m).is_ok()) else {
            return false;
        };
        refuse(&mut self.data.contacts[i].messages[m]);
        self.choice_unsure(i, About::NoVoice);
        true
    }

    /// The same for one in group `g` from `author`; nobody is told.
    pub(super) fn unwanted_group_voice(&mut self, g: usize, author: Ed25519Key, id: u32) {
        if !self.takes_no_voice() {
            return;
        }
        let row = newest(&self.data.groups[g].messages, Some(author), id);
        if let Some(m) = row.filter(|&m| self.play_group_voice(g, m).is_ok()) {
            refuse(&mut self.data.groups[g].messages[m]);
        }
    }

    pub(super) fn choice_tick(&mut self) {
        if !self.is_primary() {
            return;
        }
        let clock = now();
        for i in 0..self.data.contacts.len() {
            let key = self.data.contacts[i].key;
            for about in ALL {
                if !self.owes_choice(i, about) {
                    self.choices.due.remove(&(key, about));
                    continue;
                }
                // The wait hides from the relay that all contacts are told at
                // once; a device of ours is one, and gets notes any time.
                let own = self.data.contacts[i].own;
                let due = self.choices.due.entry((key, about));
                if *due.or_insert_with(|| if own { clock } else { near::due() }) <= clock
                    && self.has_session(&key)
                    && let Err(e) = self.choice_tell(i, about)
                {
                    let again = clock + near::REFUSED_WAIT;
                    self.choices.due.insert((key, about), again);
                    self.note(e);
                }
            }
        }
    }

    /// What contact `i` should have heard: our setting, on the devices of
    /// theirs that are listed now.
    fn choice_word(&self, i: usize, about: About) -> ChoiceTold {
        let on = match about {
            About::Calls => self.calls.on,
            About::NoVoice => self.choices.no_voice,
            About::Video => self.takes_video(),
        };
        let devices = self.data.contacts[i].their_devices.as_ref();
        ChoiceTold {
            on,
            devices: devices.filter(|_| on).map_or(0, |d| d.no),
        }
    }

    pub(super) fn owes_choice(&self, i: usize, about: About) -> bool {
        let c = &self.data.contacts[i];
        let word = self.choice_word(i, about);
        c.understands >= about.level()
            && about.of(c).told.unwrap_or_default() != word
            && !(self.choices.telling.values()).any(|t| *t == (c.key, about, word))
            && (self.callable(i) || about == About::NoVoice && c.own && self.lists(&c.key))
            && self.is_primary()
            // With Tor on, a relay without an onion address has no link:
            // nothing is encrypted for it.
            && (self.out_addr(i)).is_some_and(|a| self.live(&c.key, &a.relay_url).is_some())
    }

    /// Contact `i` may not have what we told them. One who never heard a
    /// word hears nothing now either.
    pub(super) fn choice_unsure(&mut self, i: usize, about: About) {
        let c = &mut self.data.contacts[i];
        if let Some(told) = &mut about.of_mut(c).told {
            // No list has this number, so any word is owed again.
            told.devices = u64::MAX;
        }
        let key = c.key;
        (self.choices.telling).retain(|_, (k, a, _)| (*k, *a) != (key, about));
    }

    /// They started over: every word again.
    pub(super) fn choices_unsure(&mut self, i: usize) {
        for about in ALL {
            self.choice_unsure(i, about);
        }
    }

    /// The relay refused `client_id` for good: later again.
    pub(super) fn choice_refused(&mut self, client_id: u64) {
        if let Some((key, about, _)) = self.choices.telling.remove(&client_id) {
            let again = now() + near::REFUSED_WAIT;
            self.choices.due.insert((key, about), again);
        }
    }

    /// Tells contact `i` what they have not heard yet.
    pub(super) fn choices_tell(&mut self, i: usize) -> Result<(), String> {
        ALL.into_iter().try_for_each(|a| self.choice_tell(i, a))
    }

    fn choice_tell(&mut self, i: usize, about: About) -> Result<(), String> {
        if !self.owes_choice(i, about) {
            return Ok(());
        }
        let word = self.choice_word(i, about);
        let c = &mut self.data.contacts[i];
        let key = c.key;
        // From here they may know it, whether or not we hear so.
        about.of_mut(c).told.get_or_insert_default().devices = u64::MAX;
        let id = self.transmit_each(&key, about.body(word.on), false)?;
        (self.choices.telling).retain(|_, (k, a, _)| (*k, *a) != (key, about));
        self.choices.telling.insert(id, (key, about, word));
        Ok(())
    }

    pub(super) fn choice_told(&mut self, client_id: u64) {
        if let Some((key, about, word)) = self.choices.telling.remove(&client_id)
            && let Some(i) = self.index(&key)
        {
            about.of_mut(&mut self.data.contacts[i]).told = Some(word);
            self.persist();
        }
    }
}

#[cfg(test)]
#[path = "choice_tests.rs"]
mod tests;
