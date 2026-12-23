//! ADR-097: messages carried by hand, in a file. The same Olm envelopes as
//! nearby and from the same store (ADR-091), for contacts with no network at
//! all between them. The caller reads and writes the file.

use super::*;
use termchat_core::proto::{CARRY_LEVEL, MAX_CARRIED, NearHave, read_carried, write_carried};

/// The newest envelopes of a file, tried with each contact to see whose it
/// is. A forged one costs up to 0.4 ms for each session, so not all of them;
/// a newest one read before means the older ones were too.
const TRIED: usize = 8;

/// Carrying by hand in this run; what waits is in `data::Near`.
pub(super) struct Carry {
    on: bool,
    /// What we last told each contact we have, in a file or not.
    told: BTreeMap<Ed25519Key, Vec<NearHave>>,
    /// The envelope being read came in a file.
    pub(super) receiving: bool,
    /// A file is being written: it takes what the radio would hold back.
    pub(super) writing: bool,
}

/// What came of opening a file; the text is for the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CarryRead {
    Done(String),
    /// Nothing was read yet: earlier messages may still be on the relay.
    /// Ask, with waiting as the default, and call again with `anyway`.
    Gap(String),
}

impl Carry {
    pub(super) fn new(on: bool) -> Self {
        Self {
            on,
            told: BTreeMap::new(),
            receiving: false,
            writing: false,
        }
    }
}

impl Engine {
    /// Off, what no relay took stays until the relay takes it.
    pub fn set_carry(&mut self, on: bool) {
        self.carry.on = on;
    }

    /// What a person reads before turning it on.
    pub fn carry_notice() -> &'static str {
        "Messages a contact has not confirmed can go in a file: carry it to them on a USB stick or a memory card, and they open it in their termchat.app. For when neither of you has a network. Texts only, no documents and no groups. You must have written to each other before.\n\nWhoever finds the file sees that it is from termchat.app, how many messages are in it and about how long they are. The text, the names and the keys stay hidden. A deleted file can often be recovered from a stick."
    }

    /// Whether messages to this contact can go in a file.
    pub fn carry_with(&self, key: &Ed25519Key) -> bool {
        self.index(key).is_some_and(|i| self.carry_ready(i))
    }

    pub(super) fn carry_ready(&self, i: usize) -> bool {
        self.carry.on && self.data.contacts[i].understands >= CARRY_LEVEL && self.near_person(i)
    }

    /// Everything contact `key` has not confirmed: a name for the file, which
    /// tells nothing, and its bytes.
    pub fn carry_write(&mut self, key: &Ed25519Key) -> Result<(String, Vec<u8>), String> {
        let i = (self.index(key))
            .filter(|&i| self.carry_ready(i))
            .ok_or("messages to this contact cannot go in a file")?;
        self.carry.writing = true;
        self.flush(i);
        self.carry.writing = false;
        let slot = self.slot_for(key).ok_or(MISSING_PROFILE)?;
        let have = self.core_at(slot).progress(key);
        let news = have.iter().any(|h| h.last > 0) && self.carry.told.get(key) != Some(&have);
        if news {
            self.transmit(key, Body::Carry { have: have.clone() })?;
            self.carry.told.insert(*key, have);
        }
        let kept = &self.data.contacts[i].near.kept;
        let all: Vec<proto::Envelope> = (kept.iter().filter(|k| k.seq.is_some()))
            .filter_map(near::opened)
            .collect();
        // The first messages of a session name their sender. Older ones of
        // that kind went by the relay before the contact answered.
        if all.last().is_some_and(|e| e.olm_type != 1) {
            return Err("write to each other over the relay first".into());
        }
        let mut all: Vec<_> = all.into_iter().filter(|e| e.olm_type == 1).collect();
        if all.is_empty() {
            return Err("nothing waits for this contact".into());
        }
        all.truncate(MAX_CARRIED);
        let bytes = write_carried(&all).map_err(|e| e.to_string())?;
        let name = getrandom::u32().map_err(|e| e.to_string())?;
        Ok((format!("{name:08x}.pack"), bytes))
    }

    /// Reads a file someone brought. `anyway`: also past earlier messages
    /// that have not come.
    pub fn carry_read(&mut self, file: &[u8], anyway: bool) -> Result<CarryRead, String> {
        if !self.carry.on {
            return Err("carrying messages by hand is off in the settings".into());
        }
        if !self.is_primary() {
            return Err("open it on your main device".into());
        }
        let mut envelopes = read_carried(file).map_err(|e| match e {
            proto::Error::UnsupportedVersion => "this file is from a newer termchat.app",
            _ => "this is not a file with messages, or it is damaged",
        })?;
        // What an earlier try read is not safe yet: that is not "nothing new".
        if self.save_failed && !self.persist() {
            return Err(self.take_note());
        }
        envelopes.retain(|e| !self.data.read_envelopes.contains(&envelope_digest(e)));
        let newest = &envelopes[envelopes.len().saturating_sub(TRIED)..];
        let found = (0..self.data.contacts.len()).find_map(|i| {
            let key = self.data.contacts[i].key;
            let slot = self.slot_for(&key).filter(|_| self.near_person(i))?;
            let core = self.core_at(slot);
            if core.check_carried(&key, newest).0.is_empty() {
                return None;
            }
            let (new, missing) = core.check_carried(&key, &envelopes);
            Some((i, new, missing))
        });
        let Some((i, new, missing)) = found else {
            let none = "Nothing new for you in this file";
            return Ok(CarryRead::Done(none.into()));
        };
        let (key, name) = {
            let c = &self.data.contacts[i];
            (c.key, self.name(c))
        };
        if missing > 0 && !anyway {
            let (are, them) = match missing {
                1 => (" has", "it"),
                _ => ("s have", "them"),
            };
            return Ok(CarryRead::Gap(format!(
                "{missing} earlier message{are} not come from {name} yet. Opening this file now may lose {them}."
            )));
        }
        let theirs = |x: &Self| {
            let rows = x.index(&key).map(|i| &x.data.contacts[i].messages);
            let rows = rows.into_iter().flatten();
            rows.filter(|m| !m.mine && m.status != Status::System)
                .count()
        };
        let before = theirs(self);
        let mut saved = true;
        for n in new {
            self.carry.receiving = true;
            saved &= self.receive(key, &envelopes[n], &mut |_, _| {});
            self.carry.receiving = false;
        }
        if !saved && !self.persist() {
            return Err(self.take_note());
        }
        Ok(CarryRead::Done(match theirs(self).saturating_sub(before) {
            0 => format!("Read the file from {name}: no new messages"),
            1 => format!("1 new message from {name}"),
            n => format!("{n} new messages from {name}"),
        }))
    }
}

#[cfg(test)]
#[path = "carry_tests.rs"]
mod tests;
