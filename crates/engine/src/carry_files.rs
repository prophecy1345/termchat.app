//! ADR-097, amendment 2: documents in a file carried by hand. Each is
//! encrypted with a Megolm session of its own, whose key goes to the contact
//! over Olm. Reading and writing the file needs no engine: only the steps
//! before and after do.

use std::fs::File;
use std::io::{Read, Write};

use super::large::{DocumentRead, DocumentSource, MAX_SPOOLED_THEIRS, aad};
use super::*;
use crate::data::{CarryDoc, CarryKey, Large, Seen};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use termchat_core::proto::{
    CARRY_FILES_LEVEL, Carried, CarriedReader, LARGE_CHUNK, MAX_CARRIED_FILE_BYTES,
    MAX_CARRIED_FILES, carried_piece_len, carried_pieces, large_chunks,
};
use termchat_core::{DocumentOpener, DocumentSealer, DocumentSession, seal_record};

/// Keys of one contact's documents that wait for their file.
const MAX_CARRY_KEYS: usize = 64;
const DAMAGED: &str = "this is not a file with messages, or it is damaged";

/// A file for a contact, ready to be written.
pub struct CarryOut {
    /// A name for it, which tells nothing.
    pub name: String,
    /// What the person should know: documents that are not in it.
    pub left: Option<String>,
    pub(super) start: Vec<u8>,
    pub(super) documents: Vec<(DocumentSealer, DocumentRead)>,
    pub(super) wrote: CarryWrote,
}

/// Whose documents a finished file holds, for `Engine::carry_wrote`.
pub struct CarryWrote {
    pub(super) contact: Ed25519Key,
    pub(super) ids: Vec<u32>,
}

impl CarryOut {
    /// Holds one document in memory at a time.
    pub fn write(self, out: &mut dyn Write) -> Result<CarryWrote, String> {
        let failed = |e: std::io::Error| format!("cannot save: {e}");
        out.write_all(&self.start).map_err(failed)?;
        for (mut sealer, mut read) in self.documents {
            let bytes = read.read().ok_or("a document has changed: save again")?;
            let pieces = carried_pieces(bytes.len().div_ceil(LARGE_CHUNK));
            out.write_all(&pieces.map_err(|e| e.to_string())?)
                .map_err(failed)?;
            for piece in bytes.chunks(LARGE_CHUNK) {
                let piece = sealer.seal(piece).map_err(|e| e.to_string())?;
                let len = carried_piece_len(piece.len()).map_err(|e| e.to_string())?;
                out.write_all(&len).map_err(failed)?;
                out.write_all(&piece).map_err(failed)?;
            }
        }
        Ok(self.wrote)
    }
}

/// A file someone brought: its envelopes, and its documents still unread.
pub struct CarryIn<R> {
    input: R,
    reader: CarriedReader,
    pub(super) envelopes: Vec<proto::Envelope>,
    /// The pieces of the document that comes next.
    pieces: Option<u16>,
}

impl<R: Read> CarryIn<R> {
    /// Reads up to the first document.
    pub fn start(input: R) -> Result<Self, String> {
        let mut file = Self {
            input,
            reader: CarriedReader::default(),
            envelopes: Vec::new(),
            pieces: None,
        };
        while let Some((found, _)) = file.next()? {
            match found {
                Carried::Envelope(e) => file.envelopes.push(e),
                Carried::File(pieces) => {
                    file.pieces = Some(pieces);
                    break;
                }
                Carried::Piece => return Err(DAMAGED.into()),
            }
        }
        Ok(file)
    }

    /// The next thing in it with its bytes; `None` where it rightly ends.
    fn next(&mut self) -> Result<Option<(Carried, Vec<u8>)>, String> {
        let short = |e: std::io::Error| match e.kind() {
            std::io::ErrorKind::UnexpectedEof => DAMAGED.to_string(),
            _ => data::unreadable(e),
        };
        while self.reader.need() > 0 {
            let mut bytes = vec![0; self.reader.need()];
            self.input.read_exact(&mut bytes).map_err(short)?;
            let found = self.reader.feed(&bytes).map_err(|e| match e {
                proto::Error::UnsupportedVersion => "this file is from a newer termchat.app",
                _ => DAMAGED,
            })?;
            if let Some(found) = found {
                return Ok(Some((found, bytes)));
            }
        }
        match self.input.read_exact(&mut [0]) {
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(None),
            Err(e) => Err(short(e)),
            Ok(()) => Err(DAMAGED.into()),
        }
    }

    /// Puts the documents we have keys for into the spool. The engine takes
    /// them from there (`carry_take`), or they are gone again.
    pub fn documents(mut self, mut keys: CarryKeys) -> CarryArrived {
        let mut out = CarryArrived::default();
        let mut unread = 0;
        while let Some(pieces) = self.pieces.take() {
            let next = (self.document(pieces, &mut keys, &mut out, &mut unread))
                .and_then(|()| self.next());
            match next {
                Ok(Some((Carried::File(pieces), _))) => self.pieces = Some(pieces),
                Ok(None) => {}
                _ => {
                    let why = "The file is damaged or cut short: the rest of it was not read.";
                    out.notes.push(why.into());
                }
            }
        }
        // One we wait for may be among them. Never which: anyone can make a
        // file that opens nothing (security audit 2026-12-24, finding 1).
        if unread > 0 && !keys.keys.is_empty() {
            let (what, them) = match unread {
                1 => ("1 document".into(), "it"),
                n => (format!("{n} documents"), "them"),
            };
            out.notes.push(format!(
                "{what} in this file did not open: you may have {them} already, or the file is damaged."
            ));
        }
        out.guard = Some(keys.guard);
        out
    }

    /// Reads one document to its end, whatever becomes of it.
    fn document(
        &mut self,
        pieces: u16,
        keys: &mut CarryKeys,
        out: &mut CarryArrived,
        unread: &mut usize,
    ) -> Result<(), String> {
        let mut coming: Option<Coming> = None;
        for n in 0..pieces {
            drop(keys.guard.enter()?);
            let Some((Carried::Piece, piece)) = self.next()? else {
                return Err(DAMAGED.into());
            };
            if n == 0 {
                let opens = |(_, k): &(Ed25519Key, CarryKey)| {
                    // First what costs nothing: a stranger's file may be full of them.
                    if large_chunks(k.size) != usize::from(pieces) {
                        return None;
                    }
                    let key = Zeroizing::new(B64.decode(&k.key).ok()?);
                    let mut opener = DocumentOpener::new(&key, k.size).ok()?;
                    let first = opener.open(&piece).ok()?;
                    Some((opener, first))
                };
                let found = (keys.keys.iter().enumerate())
                    .find_map(|(at, k)| opens(k).map(|(opener, first)| (at, opener, first)));
                let Some((at, opener, first)) = found else {
                    *unread += 1;
                    continue;
                };
                let (contact, key) = keys.keys.remove(at);
                if key.size as usize > keys.room {
                    out.notes.push(no_room(&key));
                    continue;
                }
                match Coming::new(contact, key, opener, keys) {
                    Ok(c) => coming = Some(c),
                    Err(why) => {
                        out.notes.push(why);
                        continue;
                    }
                }
                if let Some(c) = &mut coming {
                    c.doc.picture = crate::picture::is_image(&first);
                    if crate::voice_file::packets(&first, c.doc.key.size as usize).is_some() {
                        c.doc.voice = VoiceMark::New;
                    }
                    if let Err(e) = c.keep(&keys.seal, 0, &first) {
                        out.notes.push(e);
                        coming = None;
                    }
                }
            } else if let Some(c) = &mut coming {
                let kept = match c.opener.open(&piece) {
                    Ok(data) => c.keep(&keys.seal, n, &data),
                    Err(_) => Err(format!("{} is damaged in this file.", shown(&c.doc.key))),
                };
                if let Err(why) = kept {
                    out.notes.push(why);
                    coming = None;
                }
            }
        }
        if let Some(c) = coming {
            match c.file.sync_all() {
                Ok(()) => {
                    keys.room -= c.doc.key.size as usize;
                    out.documents.push(c.doc);
                }
                Err(e) => out.notes.push(cannot_keep(&c.doc.key, &e)),
            }
        }
        Ok(())
    }
}

fn shown(k: &CarryKey) -> String {
    clean(&k.name)
}

fn no_room(k: &CarryKey) -> String {
    format!(
        "{} did not fit: save or discard the documents you have, then open the file again.",
        shown(k)
    )
}

fn cannot_keep(k: &CarryKey, e: &dyn std::fmt::Display) -> String {
    format!("{} could not be kept: {e}", shown(k))
}

/// The keys of all documents that may be in a file, and where they go.
pub struct CarryKeys {
    keys: Vec<(Ed25519Key, CarryKey)>,
    spool: PathBuf,
    seal: FileKey,
    room: usize,
    guard: Arc<Gate>,
}

/// While it lives the spool is not swept: documents are just coming. A wipe
/// shuts it, and no file is made in the spool after that.
#[derive(Default)]
pub(super) struct Gate(std::sync::Mutex<bool>);

impl Gate {
    fn enter(&self) -> Result<std::sync::MutexGuard<'_, bool>, String> {
        let shut = self.0.lock().unwrap_or_else(|e| e.into_inner());
        match *shut {
            true => Err("this account is closing".into()),
            false => Ok(shut),
        }
    }

    pub(super) fn shut(&self) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
    }
}

/// A document on its way from a file into the spool.
struct Coming {
    // Closed before `doc` removes it.
    file: File,
    opener: DocumentOpener,
    doc: Arrived,
}

impl Coming {
    fn new(
        contact: Ed25519Key,
        key: CarryKey,
        opener: DocumentOpener,
        keys: &CarryKeys,
    ) -> Result<Self, String> {
        let mut name = [0; 12];
        getrandom::fill(&mut name).map_err(|e| cannot_keep(&key, &e))?;
        let spool: String = name.iter().map(|b| format!("{b:02x}")).collect();
        let path = keys.spool.join(&spool);
        // Held until the file is there for the wipe to find.
        let _open = keys.guard.enter()?;
        // Not `create_private`: after a wipe it would bring the folder back.
        let file = data::open_new(&path).map_err(|e| cannot_keep(&key, &e))?;
        Ok(Self {
            file,
            opener,
            doc: Arrived {
                contact,
                key,
                spool,
                path: Some(path),
                picture: false,
                voice: VoiceMark::No,
            },
        })
    }

    fn keep(&mut self, seal: &FileKey, index: u16, data: &[u8]) -> Result<(), String> {
        let key = &self.doc.key;
        let record =
            seal_record(seal, &aad(key.id, index), data).map_err(|e| cannot_keep(key, &e))?;
        self.file
            .write_all(&record)
            .map_err(|e| cannot_keep(key, &e))
    }
}

/// A whole document in the spool; dropped, it is gone.
struct Arrived {
    contact: Ed25519Key,
    key: CarryKey,
    spool: String,
    path: Option<PathBuf>,
    picture: bool,
    voice: VoiceMark,
}

impl Drop for Arrived {
    fn drop(&mut self) {
        if let Some(path) = &self.path {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// What came out of a file, for the engine to take.
#[derive(Default)]
pub struct CarryArrived {
    documents: Vec<Arrived>,
    /// For the person: what did not arrive, and why.
    notes: Vec<String>,
    guard: Option<Arc<Gate>>,
}

/// The messages of a file that were read: from whom, and how many.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CarryNews {
    pub(super) from: Option<Ed25519Key>,
    pub(super) messages: usize,
}

/// What came of a file's messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CarryStep {
    /// Nothing was read yet, the documents neither: earlier messages may
    /// still be on the relay. Ask, with waiting as the default.
    Gap(String),
    Read(CarryNews),
}

/// A document of ours the contact may still lack, also one that is partly
/// over the relay: a file has all of it again.
pub(super) fn waits(m: &Msg) -> bool {
    m.mine
        && m.file.as_ref().is_some_and(|f| {
            let going = match &f.large {
                Some(l) => !l.stopped,
                None => m.status == Status::Queued,
            };
            going && f.held()
        })
}

impl Engine {
    /// Whether documents to contact `i` can go in a file.
    pub(super) fn carry_files_ready(&self, i: usize) -> bool {
        self.carry_ready(i) && self.data.contacts[i].understands >= CARRY_FILES_LEVEL
    }

    /// The bytes of document `f` of ours.
    fn ours(&self, f: &FileMsg) -> Option<DocumentRead> {
        Some(DocumentRead(match f.spool() {
            Some(spool) => DocumentSource::Spool {
                path: self.spool_path(spool),
                key: self.key.clone(),
                id: f.id,
                size: f.size,
                parts: large_chunks(f.size) as u16,
            },
            None => DocumentSource::Inline(Some(Zeroizing::new(f.data.clone()?))),
        }))
    }

    /// A small document that waited in the spool starts over the relay: its
    /// bytes go where all small ones are.
    pub(super) fn leave_spool(&mut self, i: usize, m: usize) -> Result<(), String> {
        let Some(f) = self.data.contacts[i].messages[m].file.as_ref() else {
            return Ok(());
        };
        if f.large.is_some() || f.spool().is_none() {
            return Ok(());
        }
        let bytes = self.ours(f).and_then(|mut read| read.read());
        let mut bytes = bytes.ok_or("the document's copy is damaged")?;
        if let Some(f) = self.data.contacts[i].messages[m].file.as_mut() {
            f.data = Some(std::mem::take(&mut *bytes));
            f.carry.iter_mut().for_each(|c| c.spool.clear());
        }
        Ok(())
    }

    /// The documents of contact `i` for a file, oldest first, their keys on
    /// the way; and what the person should know of the others.
    #[allow(clippy::type_complexity)]
    pub(super) fn carry_documents(
        &mut self,
        i: usize,
    ) -> Result<
        (
            Vec<(DocumentSealer, DocumentRead)>,
            Vec<u32>,
            Option<String>,
        ),
        String,
    > {
        let key = self.data.contacts[i].key;
        let rows = self.data.contacts[i].messages.iter().enumerate();
        let mut rows: Vec<usize> = rows.filter(|(_, m)| waits(m)).map(|(n, _)| n).collect();
        let all = rows.len();
        let some = |n: usize| match n {
            1 => "1 document waits".to_string(),
            n => format!("{n} documents wait"),
        };
        if !self.carry_files_ready(i) {
            let why = || format!("{} for the relay: their app is older.", some(all));
            return Ok((Vec::new(), Vec::new(), (all > 0).then(why)));
        }
        let mut room = MAX_CARRIED_FILE_BYTES;
        rows.retain(|&m| {
            let file = self.data.contacts[i].messages[m].file.as_ref();
            let size = file.map_or(0, |f| f.size as usize);
            let fits = size <= room;
            room -= if fits { size } else { 0 };
            fits
        });
        rows.truncate(MAX_CARRIED_FILES);
        let kept: Vec<u64> = (self.data.contacts[i].near.kept.iter())
            .map(|k| k.client_id)
            .collect();
        let (mut out, mut ids) = (Vec::new(), Vec::new());
        for &m in &rows {
            let msg = &mut self.data.contacts[i].messages[m];
            let expires_in = msg.timer();
            let Some(f) = msg.file.as_mut() else { continue };
            let carry = f.carry.get_or_insert_with(CarryDoc::default);
            // The relay may have taken the key while files were off: they
            // have it or not, and the same one twice changes nothing.
            let going = |id| kept.contains(&id);
            if !carry.key_there && !carry.key_id.is_some_and(going) {
                // Before the key goes: it is saved with it.
                let new = carry.session.is_none();
                let session = carry.session.get_or_insert_with(DocumentSession::new);
                let body = Body::CarryFile {
                    id: f.id,
                    name: f.name.clone(),
                    size: f.size,
                    expires_in,
                    key: proto::SecretBytes(std::mem::take(&mut *session.key())),
                };
                let sent = self.transmit(&key, body);
                let file = self.data.contacts[i].messages[m].file.as_mut();
                if let Some(c) = file.and_then(|f| f.carry.as_mut()) {
                    match &sent {
                        Ok(id) => c.key_id = Some(*id),
                        Err(_) if new => c.session = None,
                        Err(_) => {}
                    }
                }
                sent?;
            }
            let Some(f) = self.data.contacts[i].messages[m].file.as_ref() else {
                continue;
            };
            let session = f.carry.as_ref().and_then(|c| c.session.as_ref());
            if let (Some(session), Some(read)) = (session, self.ours(f)) {
                out.push((session.sealer(), read));
                ids.push(f.id);
            }
        }
        if !out.is_empty() && !self.persist() {
            return Err(self.take_note());
        }
        let left = all - out.len();
        let why = || format!("{} for the next file.", some(left));
        Ok((out, ids, (left > 0).then(why)))
    }

    /// The file is finished: how long its documents wait counts from now.
    pub fn carry_wrote(&mut self, wrote: CarryWrote) {
        let Some(i) = self.index(&wrote.contact) else {
            return;
        };
        let files = (self.data.contacts[i].messages.iter_mut())
            .filter(|m| m.mine)
            .filter_map(|m| m.file.as_mut());
        for f in files.filter(|f| wrote.ids.contains(&f.id)) {
            f.carry.iter_mut().for_each(|c| c.at = now());
        }
        if !wrote.ids.is_empty() {
            self.persist();
        }
    }

    /// The contact has all of our document `id`, from a file.
    pub(super) fn carried_whole(&mut self, i: usize, id: u32, next: u16) -> bool {
        let row = self.data.contacts[i].messages.iter_mut().find(|m| {
            let file = m.file.as_ref().filter(|f| m.mine && f.id == id);
            file.is_some_and(|f| {
                let carried = f.carry.as_ref().is_some_and(|c| c.session.is_some());
                carried && usize::from(next) == large_chunks(f.size)
            })
        });
        let Some(m) = row else { return false };
        if let Some(f) = m.file.as_mut() {
            f.forget();
            f.carry = None;
            f.done = f.parts() as u16;
            if let Some(l) = f.large.as_mut() {
                (l.held, l.wanted, l.acked, l.accepted) = (false, true, next, next);
            }
        }
        m.mark_sent();
        // Saved first: the state on the disk still names the copy.
        self.persist();
        self.sweep_spool();
        true
    }

    /// The key of a document contact `i` puts into a file for us.
    pub(super) fn carry_key_came(&mut self, i: usize, body: Body) {
        let Body::CarryFile {
            id,
            name,
            size,
            expires_in,
            mut key,
        } = body
        else {
            return;
        };
        let key = Zeroizing::new(std::mem::take(&mut key.0));
        let c = &mut self.data.contacts[i];
        let done = |f: &FileMsg| f.complete() || f.large.as_ref().is_some_and(|l| l.declined);
        let here = |m: &Msg| !m.mine && m.file.as_ref().is_some_and(|f| f.id == id && done(f));
        if c.carry_keys.iter().any(|k| k.id == id) || c.messages.iter().any(here) {
            return;
        }
        c.carry_keys.push(CarryKey {
            id,
            name,
            size,
            expires_in,
            key: B64.encode(&*key),
        });
        if c.carry_keys.len() > MAX_CARRY_KEYS {
            c.carry_keys.remove(0);
        }
    }

    /// What document `id` of contact `i`, begun over the relay, already
    /// takes in the spool: one from a file comes in its place.
    fn begun_size(&self, i: usize, id: u32) -> usize {
        let theirs = self.data.contacts[i].messages.iter().filter(|m| !m.mine);
        let mut files = theirs.filter_map(|m| m.file.as_ref());
        let begun = |f: &&FileMsg| f.id == id && f.large.as_ref().is_some_and(|l| l.held);
        files.find(begun).map_or(0, |f| f.size as usize)
    }

    /// After a file's messages: what its documents need.
    pub fn carry_keys(&mut self) -> CarryKeys {
        let guard = self.arriving.upgrade().unwrap_or_default();
        self.arriving = Arc::downgrade(&guard);
        let people = (0..self.data.contacts.len()).filter(|&i| self.near_person(i));
        let (mut keys, mut begun) = (Vec::new(), 0);
        for i in people {
            let c = &self.data.contacts[i];
            for k in &c.carry_keys {
                begun += self.begun_size(i, k.id);
                keys.push((c.key, k.clone()));
            }
        }
        let spool = data::spool_dir(&self.path);
        // If that fails, so does every document, and says why.
        if !self.gone {
            let _ = data::private_dir(&spool);
        }
        CarryKeys {
            keys,
            spool,
            seal: self.key.clone(),
            // `carry_take` counts again, by what really came.
            room: (MAX_SPOOLED_THEIRS + begun).saturating_sub(self.data.spooled_theirs()),
            guard,
        }
    }

    /// Takes the documents of a file into their chats, tells their senders,
    /// and says to the person what came.
    pub fn carry_take(
        &mut self,
        news: CarryNews,
        mut arrived: CarryArrived,
    ) -> Result<String, String> {
        if self.gone {
            return Err("this account is closing".into());
        }
        let mut from = news.from;
        let mut documents = 0;
        let mut refused = false;
        for doc in &mut arrived.documents {
            // Things may have changed since the keys were given out.
            let Some(i) = self.index(&doc.contact).filter(|&i| self.near_person(i)) else {
                continue;
            };
            let (id, size) = (doc.key.id, doc.key.size);
            let waiting = &self.data.contacts[i].carry_keys;
            if !waiting.iter().any(|k| k.id == id && k.key == doc.key.key) {
                continue;
            }
            let others = self.data.spooled_theirs() - self.begun_size(i, id);
            if others + size as usize > MAX_SPOOLED_THEIRS {
                arrived.notes.push(no_room(&doc.key));
                continue;
            }
            doc.path = None;
            let parts = large_chunks(size) as u16;
            let mut file = FileMsg::new(
                &doc.key.name,
                size,
                None,
                Some(Large {
                    held: true,
                    wanted: true,
                    spool: doc.spool.clone(),
                    ..Default::default()
                }),
            )?;
            (file.id, file.done, file.picture) = (id, parts, doc.picture);
            file.voice = doc.voice;
            // ADR-100 amendment 2: as `unwanted_voice`.
            if self.takes_no_voice() && file.refuse_voice() {
                refused = true;
                self.choice_unsure(i, choice::About::NoVoice);
            }
            // Offered, or begun over the relay: the same row goes on.
            let c = &mut self.data.contacts[i];
            let begun = |m: &&mut Msg| !m.mine && m.file.as_ref().is_some_and(|f| f.id == id);
            match c.messages.iter_mut().find(begun) {
                Some(m) => {
                    m.replace_text(file.name.clone());
                    (m.file, m.status) = (Some(file), Status::Received);
                }
                None => {
                    let at = now();
                    let mut m = Msg::default();
                    (m.at, m.status) = (at, Status::Received);
                    m.expires_at = doc.key.expires_in.map(|s| at + u64::from(s));
                    m.text = file.name.clone();
                    m.file = Some(file);
                    c.messages.push(m);
                    if self.open != Some(doc.contact) {
                        c.unread += 1;
                    }
                }
            }
            self.ack_due(i, id, parts);
            self.got(i, Seen::File(id));
            from = from.or(Some(doc.contact));
            self.carry.unsaid.push((doc.contact, id, parts));
            documents += 1;
        }
        // Saved first: the sender drops their copy at our word.
        if (documents > 0 && !self.persist()) || !self.carry_say() {
            return Err(self.take_note());
        }
        if refused {
            // The guard keeps every spool file; these all have their rows now.
            arrived.guard = None;
            self.sweep_spool();
        }
        let some = |n: usize, what: &str| match n {
            0 => None,
            1 => Some(format!("1 {what}")),
            n => Some(format!("{n} {what}s")),
        };
        let what = [
            some(news.messages, "new message"),
            some(documents, "document"),
        ];
        let what: Vec<String> = what.into_iter().flatten().collect();
        let name = from.and_then(|k| self.index(&k));
        let name = name.map(|i| self.name(&self.data.contacts[i]));
        let says = match (name, what.is_empty()) {
            (Some(name), false) => format!("{} from {name}", what.join(" and ")),
            (Some(name), true) => format!("Read the file from {name}: no new messages"),
            (None, _) => "Nothing new for you in this file".into(),
        };
        let notes = std::mem::take(&mut arrived.notes);
        Ok([vec![says], notes].concat().join("\n"))
    }
}

#[cfg(test)]
#[path = "carry_files_tests.rs"]
mod tests;
