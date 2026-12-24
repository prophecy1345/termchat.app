//! ADR-097: messages carried by hand, in a file. The same Olm envelopes as
//! nearby and from the same store (ADR-091), for contacts with no network at
//! all between them. The caller reads and writes the file.

use super::*;
use termchat_core::proto::{
    CARRY_LEVEL, MAX_CARRIED, NearHave, write_carried, write_carried_start,
};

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
    /// Documents that came in a file, not saved yet: their `FileAck`s wait.
    pub(super) unsaid: Vec<(Ed25519Key, u32, u16)>,
    /// A file on its way to or from a disk.
    pub(super) work: Option<carry_disk::Work>,
}

/// What came of opening a file; the text is for the person.
#[cfg(test)]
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
            unsaid: Vec::new(),
            work: None,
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
        "Messages and documents a contact has not confirmed can go in a file: carry it to them on a USB stick or a memory card, and they open it in their termchat.app. For when neither of you has a network. Not for groups. You must have written to each other before.\n\nWhoever finds the file sees that it is from termchat.app, how many messages and documents are in it and about how large they are. The text, the names and the keys stay hidden. A deleted file can often be recovered from a stick."
    }

    /// Whether messages to this contact can go in a file.
    pub fn carry_with(&self, key: &Ed25519Key) -> bool {
        self.index(key).is_some_and(|i| self.carry_ready(i))
    }

    pub(super) fn carry_ready(&self, i: usize) -> bool {
        self.carry.on && self.data.contacts[i].understands >= CARRY_LEVEL && self.near_person(i)
    }

    /// The first messages of a session name their sender: no file has them.
    fn carry_begun(&self, i: usize) -> Result<Vec<proto::Envelope>, String> {
        let kept = &self.data.contacts[i].near.kept;
        let all: Vec<_> = (kept.iter().filter(|k| k.seq.is_some()))
            .filter_map(near::opened)
            .collect();
        if all.last().is_some_and(|e| e.olm_type != 1) {
            return Err("write to each other over the relay first".into());
        }
        Ok(all)
    }

    /// Everything contact `key` has not confirmed. The caller writes it.
    pub fn carry_out(&mut self, key: &Ed25519Key) -> Result<CarryOut, String> {
        let i = (self.index(key))
            .filter(|&i| self.carry_ready(i))
            .ok_or("messages to this contact cannot go in a file")?;
        if !self.carry_say() {
            return Err(self.take_note());
        }
        self.carry.writing = true;
        self.flush(i);
        self.carry.writing = false;
        self.carry_begun(i)?;
        let (documents, ids, left) = self.carry_documents(i)?;
        let slot = self.slot_for(key).ok_or(MISSING_PROFILE)?;
        let have = self.core_at(slot).progress(key);
        let news = have.iter().any(|h| h.last > 0) && self.carry.told.get(key) != Some(&have);
        if news {
            self.transmit(key, Body::Carry { have: have.clone() })?;
            self.carry.told.insert(*key, have);
        }
        // Older ones of that kind went by the relay before the contact answered.
        let mut all = self.carry_begun(i)?;
        all.retain(|e| e.olm_type == 1);
        all.truncate(MAX_CARRIED);
        let start = match documents.len() {
            0 if all.is_empty() => {
                let nothing = "nothing waits for this contact";
                return Err(left.unwrap_or_else(|| nothing.into()));
            }
            0 => write_carried(&all),
            n => write_carried_start(&all, n),
        };
        let wrote = CarryWrote { contact: *key, ids };
        let name = getrandom::u32().map_err(|e| e.to_string())?;
        Ok(CarryOut {
            name: format!("{name:08x}.pack"),
            left,
            start: start.map_err(|e| e.to_string())?,
            documents,
            wrote,
        })
    }

    /// Tells the senders of the documents that came in files, once those are
    /// saved: `false` if they cannot be.
    pub(super) fn carry_say(&mut self) -> bool {
        if self.save_failed && !self.persist() {
            return false;
        }
        for (key, id, parts) in std::mem::take(&mut self.carry.unsaid) {
            self.final_ack(key, id, parts);
        }
        true
    }

    /// `carry_out` in memory: a name for the file and its bytes.
    #[cfg(test)]
    pub fn carry_write(&mut self, key: &Ed25519Key) -> Result<(String, Vec<u8>), String> {
        let out = self.carry_out(key)?;
        let (name, mut bytes) = (out.name.clone(), Vec::new());
        let wrote = out.write(&mut bytes)?;
        self.carry_wrote(wrote);
        Ok((name, bytes))
    }

    /// Reads a file someone brought. `anyway`: also past earlier messages
    /// that have not come.
    #[cfg(test)]
    pub fn carry_read(&mut self, file: &[u8], anyway: bool) -> Result<CarryRead, String> {
        self.carry_opens()?;
        let file = CarryIn::start(file)?;
        match self.carry_messages(&file, anyway)? {
            CarryStep::Gap(why) => Ok(CarryRead::Gap(why)),
            CarryStep::Read(news) => {
                let arrived = file.documents(self.carry_keys());
                self.carry_take(news, arrived).map(CarryRead::Done)
            }
        }
    }

    /// Whether files can be opened here at all.
    pub fn carry_opens(&self) -> Result<(), String> {
        if !self.carry.on {
            return Err("carrying messages by hand is off in the settings".into());
        }
        if !self.is_primary() {
            return Err("open it on your main device".into());
        }
        Ok(())
    }

    /// The first step of a file: its messages. Then, without the engine,
    /// `CarryIn::documents` with `carry_keys`, and `carry_take` at the end.
    pub fn carry_messages<R>(
        &mut self,
        file: &CarryIn<R>,
        anyway: bool,
    ) -> Result<CarryStep, String> {
        self.carry_opens()?;
        let mut envelopes = file.envelopes.clone();
        // What an earlier try read is not safe yet: that is not "nothing new".
        if !self.carry_say() {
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
            return Ok(CarryStep::Read(CarryNews::default()));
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
            return Ok(CarryStep::Gap(format!(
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
        Ok(CarryStep::Read(CarryNews {
            from: Some(key),
            messages: theirs(self).saturating_sub(before),
        }))
    }
}

#[cfg(test)]
#[path = "carry_tests.rs"]
pub(super) mod tests;
