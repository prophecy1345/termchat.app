//! ADR-103, stage 2: a book on its way between our own devices. The device
//! that gets it drives: it says from which part on, and asks again when
//! nothing comes. The one that has it keeps nothing on the disk.

use std::time::Duration;

use termchat_core::proto::{
    BookTransfer, LARGE_CHUNK, LARGE_WINDOW, MAX_BOOK_BYTES, large_chunk_len, large_chunks,
};

use super::*;
use crate::books::Recheck;
use crate::engine::large::{self, FASTER_BURST, FASTER_EVERY, FASTER_RELAY};

/// A part in the file it waits in, filled up as a book's records are.
const WAITS: usize = LARGE_CHUNK + RECORD_OVERHEAD;
const ACK_EVERY: u16 = 16;
/// Asked again after this long without a part, then after twice as long.
const STALL: Duration = Duration::from_secs(30);
const MAX_STALL: Duration = Duration::from_secs(3600);
/// Read into memory at once: a chapter and the contents, as JSON. Our own
/// are far smaller.
const MAX_CHAPTER_JSON: u32 = 16 << 20;
const MAX_CHAPTERS_JSON: u64 = 64 << 20;
const MAX_LIST: u32 = 8 << 20;
const BROKEN: &str = "the book did not arrive whole: get it again";

/// The book asked for, in the list: a restart goes on with it.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Getting {
    pub(super) id: BookId,
    pub(super) from: Ed25519Key,
    /// The name of the file its parts wait in, too.
    transfer: BookTransfer,
    /// Zero until the other device has answered.
    size: u32,
    /// How many of the last bytes are the contents.
    list: u32,
}

impl Getting {
    fn new(id: BookId, from: Ed25519Key) -> Result<Self, String> {
        Ok(Self {
            id,
            from,
            transfer: new_id()?,
            size: 0,
            list: 0,
        })
    }

    pub(super) fn file(&self) -> String {
        file_name(&self.transfer)
    }

    pub(super) fn records(&self) -> u32 {
        self.size.div_ceil(PART as u32)
    }

    fn whole(&self, next: u16) -> bool {
        self.size > 0 && usize::from(next) >= large_chunks(self.size)
    }
}

struct Get {
    transfer: BookTransfer,
    /// Who was asked last.
    asked: Option<Ed25519Key>,
    /// Those who cannot send it now: they are not asked again.
    refused: Vec<Ed25519Key>,
    /// Parts below it are on the disk.
    next: u16,
    heard: Instant,
    /// How often it was asked for since without an answer.
    tries: u32,
    /// All parts are here: they are checked on a thread.
    taking: Option<AddingBook>,
    /// It failed, and the list could not be saved without it: nothing more
    /// until a restart, or the person stops it.
    stuck: bool,
}

impl Get {
    fn new(transfer: BookTransfer, next: u16) -> Self {
        Self {
            transfer,
            asked: None,
            refused: Vec::new(),
            next,
            heard: Instant::now(),
            tries: 0,
            taking: None,
            stuck: false,
        }
    }

    fn heard(&mut self) {
        (self.heard, self.tries) = (Instant::now(), 0);
    }

    /// Nothing came for too long. Each of the `givers` gets the same time.
    fn stalled(&self, givers: usize) -> bool {
        let rounds = self.tries / givers.max(1) as u32;
        let wait = STALL.saturating_mul(1 << rounds.min(7)).min(MAX_STALL);
        self.heard.elapsed() >= wait
    }
}

struct Give {
    to: Ed25519Key,
    id: BookId,
    transfer: BookTransfer,
    size: u32,
    next: u16,
    acked: u16,
    book: BookReader,
}

/// Books moving now; a restart loses nothing by losing this.
#[derive(Default)]
pub(in crate::engine) struct Moving {
    get: Option<Get>,
    give: Vec<Give>,
}

/// A book from another device of ours, read out of its bytes by `get`; the
/// last `list` of `size` are the contents. That device may be stolen or
/// broken: every limit of a book from a file holds here, too. `picture`
/// keeps the next picture, `None` one that cannot be shown.
fn received(
    (size, list): (u32, u32),
    mut get: impl FnMut(Piece) -> Result<Zeroizing<Vec<u8>>, String>,
    mut picture: impl FnMut(Option<&[u8]>) -> Result<(), String>,
) -> Result<Book, String> {
    let at = size.checked_sub(list).ok_or(BROKEN)?;
    if list > MAX_LIST {
        return Err(TOO_LARGE.into());
    }
    let json = get(Piece(at.into(), list))?;
    let contents: Contents = serde_json::from_slice(&json).map_err(|_| BROKEN)?;
    if contents.pictures.len() > crate::books::MAX_PICTURES {
        return Err(TOO_LARGE.into());
    }
    for piece in &contents.pictures {
        let bytes = match piece {
            Some(p) if p.1 as usize <= crate::picture::AI_OUTPUT => Some(get(*p)?),
            _ => None,
        };
        let shown = bytes.as_ref().filter(|b| crate::picture::is_kept(b));
        picture(shown.map(|b| b.as_slice()))?;
    }
    let json: u64 = contents.chapters.iter().map(|(_, p)| u64::from(p.1)).sum();
    if json > MAX_CHAPTERS_JSON {
        return Err(TOO_LARGE.into());
    }
    let mut check = Recheck::new(contents.pictures.len(), contents.notes.len());
    let mut chapters = Vec::new();
    for (_, piece) in contents.chapters {
        if piece.1 > MAX_CHAPTER_JSON {
            return Err(TOO_LARGE.into());
        }
        let mut chapter: Chapter = serde_json::from_slice(&get(piece)?).map_err(|_| BROKEN)?;
        check.chapter(&mut chapter)?;
        chapters.push(chapter);
    }
    if chapters.is_empty() || !crate::books::notes_lead(&contents.notes, &chapters) {
        return Err(BROKEN.into());
    }
    Ok(Book {
        chapters,
        notes: contents.notes,
        lang: crate::books::language(&contents.lang),
        ..Book::default()
    })
}

/// For the fuzz target: `received` over bytes in memory.
#[doc(hidden)]
pub fn check_received(bytes: &[u8], list: u32) -> Result<Book, String> {
    let size = u32::try_from(bytes.len()).map_err(|_| TOO_LARGE)?;
    let get = |Piece(at, len): Piece| {
        let at = usize::try_from(at).map_err(|_| BROKEN)?;
        let end = at.checked_add(len as usize).ok_or(BROKEN)?;
        Ok(Zeroizing::new(bytes.get(at..end).ok_or(BROKEN)?.to_vec()))
    };
    let mut room = MAX_PICTURE_BYTES;
    received((size, list), get, |p| {
        let len = p.map_or(0, |p| p.len() as u64);
        room = room.checked_sub(len).ok_or(TOO_LARGE)?;
        Ok(())
    })
}

impl AddingBook {
    /// Checks a book that has come, and writes it as one of ours.
    fn take_in(
        mut waits: BookReader,
        size: (u32, u32),
        (title, author): (String, String),
        writer: BookWriter,
    ) -> Self {
        Self::run(writer, move |mut writer, stop, _| {
            let go = |p| match stop.load(Ordering::Relaxed) {
                true => Err(CANNOT.into()),
                false => waits.get(p),
            };
            let book = received(size, go, |p| writer.picture(p))?;
            writer.finish(&Book {
                title,
                author,
                ..book
            })
        })
    }
}

impl Engine {
    /// Asks another device of ours for a book that is only there. One at a
    /// time; it goes on after a restart.
    pub fn get_book(&mut self, id: &BookId) -> Result<(), String> {
        if !self.books_on {
            return Err("Books is off".into());
        }
        let index = self.shelf()?;
        if index.getting.is_some() {
            return Err("wait until the other book is here, or stop it".into());
        }
        let book = index.elsewhere.iter().find(|b| b.id == *id);
        let book = book.ok_or(NO_BOOK)?;
        room(index, book.records)?;
        // The one heard last is the likeliest to be on now; `ask_next` goes on.
        let has = book.on.iter().filter(|(.., here)| *here);
        let from = has.max_by_key(|(_, at, _)| *at).map(|(k, ..)| *k);
        let from = from.ok_or("no other device has this book now")?;
        let getting = Getting::new(*id, from)?;
        let transfer = getting.transfer;
        self.change_shelf(|index| {
            index.getting = Some(getting);
            Ok(())
        })?;
        self.books_moving.get = Some(Get::new(transfer, 0));
        self.ask_book();
        Ok(())
    }

    /// The book on its way here, and how much of it is here, in percent.
    pub fn getting_book(&self) -> Option<(BookId, u8)> {
        let getting = self.shelf.as_ref()?.getting.as_ref()?;
        let next = self.books_moving.get.as_ref().map_or(0, |g| g.next);
        let all = large_chunks(getting.size).max(1);
        Some((getting.id, (usize::from(next) * 100 / all).min(99) as u8))
    }

    /// Stops the book on its way here; it stays on the other device.
    pub fn stop_book(&mut self) -> Result<(), String> {
        let stopped = self.change_shelf(|index| Ok(index.getting.take()))?;
        self.settle_book();
        if let Some(g) = stopped {
            let transfer = g.transfer;
            let _ = self.transmit(&g.from, Body::BookStop { transfer });
        }
        Ok(())
    }

    /// It cannot come, and `why`.
    fn fail_book(&mut self, why: String) {
        if self.stop_book().is_err()
            && let Some(get) = &mut self.books_moving.get
        {
            (get.stuck, get.taking) = (true, None);
        }
        self.note(why);
    }

    /// If the list says that no book is on its way, its parts go. `true`:
    /// they did.
    pub(super) fn settle_book(&mut self) -> bool {
        let listed = self.shelf.as_ref().and_then(|index| index.getting.as_ref());
        let listed = listed.map(|g| g.transfer);
        let Some(get) = (self.books_moving.get).take_if(|g| Some(g.transfer) != listed) else {
            return false;
        };
        let _ = data::shred(&data::books_dir(&self.path).join(file_name(&get.transfer)));
        true
    }

    /// The book is on the shelf: its parts go. Not overwritten, which takes
    /// long: the same text stays here.
    pub(super) fn book_came(&mut self) {
        if let Some(get) = self.books_moving.get.take() {
            let parts = data::books_dir(&self.path).join(file_name(&get.transfer));
            let _ = std::fs::remove_file(parts);
        }
    }

    /// Asks for the book from the first part that is not here. What gets
    /// lost is asked for again, so this needs no outbox.
    fn ask_book(&mut self) {
        let getting = self.shelf.as_ref().and_then(|index| index.getting.clone());
        if let (Some(g), Some(get)) = (getting, &mut self.books_moving.get) {
            get.asked = Some(g.from);
            let want = Body::BookWant {
                id: g.id,
                transfer: g.transfer,
                next: get.next,
            };
            let _ = self.transmit(&g.from, want);
        }
    }

    /// Who else could send the book on its way here, in a fixed order.
    fn givers(&self) -> Vec<Ed25519Key> {
        let index = self.shelf.as_ref();
        let id = index.and_then(|index| index.getting.as_ref()).map(|g| g.id);
        let refused = (self.books_moving.get.as_ref()).map_or(&[][..], |g| &g.refused);
        let book = (self.books_elsewhere().iter()).find(|b| Some(b.id) == id);
        let mut all = book.map_or_else(Vec::new, BookInfo::holders);
        all.retain(|k| !refused.contains(k));
        all.sort_unstable();
        all
    }

    /// Asks the next device that has the book, from the first part that is
    /// not here: the copies are the same, and one that is not says another
    /// size, or fails the check of the whole. `false`: none is left, or the
    /// change cannot be saved.
    fn ask_next(&mut self) -> bool {
        let getting = self.shelf.as_ref().and_then(|index| index.getting.clone());
        let (Some(g), givers) = (getting, self.givers()) else {
            return false;
        };
        let after = givers.iter().find(|k| **k > g.from);
        let Some(&next) = after.or(givers.first()) else {
            return false;
        };
        if next != g.from {
            let saved = self.change_shelf(|index| {
                if let Some(g) = &mut index.getting {
                    g.from = next;
                }
                Ok(())
            });
            if saved.is_err() {
                return false;
            }
            // Should it be back later: it need not send any more.
            let transfer = g.transfer;
            let _ = self.transmit(&g.from, Body::BookStop { transfer });
        }
        self.ask_book();
        true
    }

    /// Goes on with the book on its way here.
    pub(super) fn get_tick(&mut self) {
        let Some(getting) = self.shelf.as_ref().and_then(|index| index.getting.clone()) else {
            return;
        };
        let givers = self.givers().len();
        let get = match &mut self.books_moving.get {
            Some(get) => get,
            // After a restart: from the parts on the disk.
            none => {
                let path = data::books_dir(&self.path).join(getting.file());
                let len = std::fs::symlink_metadata(path).map_or(0, |m| m.len());
                let next = u16::try_from(len / WAITS as u64).unwrap_or(0);
                *none = Some(Get::new(getting.transfer, next));
                return self.ask_book();
            }
        };
        if get.stuck {
            return;
        }
        if let Some(taking) = &get.taking {
            match taking.finished() {
                None => {}
                Some(Ok(book)) => {
                    if let Err(e) = self.add_book(book) {
                        self.fail_book(e);
                    }
                }
                Some(Err(e)) => self.fail_book(e),
            }
        } else if getting.whole(get.next) {
            match self.take_book(&getting) {
                Ok(taking) => {
                    if let Some(get) = &mut self.books_moving.get {
                        get.taking = Some(taking);
                    }
                }
                Err(e) => self.fail_book(e),
            }
        } else if get.asked != Some(getting.from) {
            // The one that was sending has it no more.
            get.heard();
            self.ask_book();
        } else if get.stalled(givers) {
            (get.heard, get.tries) = (Instant::now(), get.tries.saturating_add(1));
            self.ask_next();
        }
    }

    fn take_book(&mut self, g: &Getting) -> Result<AddingBook, String> {
        let book = self.books_elsewhere().iter().find(|b| b.id == g.id);
        let book = book.ok_or(NO_BOOK)?;
        let names = (book.title.clone(), book.author.clone());
        let path = data::books_dir(&self.path).join(g.file());
        let waits = BookReader {
            file: File::open(path).map_err(cannot_keep)?,
            key: self.key.clone(),
            id: g.transfer,
            records: large_chunks(g.size) as u32,
            part: LARGE_CHUNK,
            contents: Contents::default(),
        };
        let writer = self.book_writer(g.id)?;
        Ok(AddingBook::take_in(waits, (g.size, g.list), names, writer))
    }

    /// From a device of ours that syncs its books, which the caller checked.
    pub(super) fn book_moves(&mut self, from: Ed25519Key, body: Body) {
        match body {
            Body::BookWant { id, transfer, next } => {
                self.books_moving.give.retain(|g| g.to != from);
                let answer = match self.give_book(from, id, transfer, next) {
                    Some((size, list)) => Body::BookStart {
                        transfer,
                        size,
                        list,
                    },
                    None => Body::BookStop { transfer },
                };
                let _ = self.transmit(&from, answer);
            }
            Body::BookAck { transfer, next } => {
                let mut give = self.books_moving.give.iter_mut();
                if let Some(g) = give.find(|g| g.to == from && g.transfer == transfer) {
                    g.acked = g.acked.max(next.min(g.next));
                }
            }
            Body::BookStart {
                transfer,
                size,
                list,
            } => self.book_starts(from, transfer, (size, list)),
            Body::BookPart {
                transfer,
                index,
                data,
            } => self.book_part(from, transfer, index, data),
            Body::BookStop { transfer } => {
                (self.books_moving.give).retain(|g| g.to != from || g.transfer != transfer);
                if self.awaited(&from, &transfer).is_some() {
                    if let Some(get) = &mut self.books_moving.get {
                        get.refused.push(from);
                        get.heard();
                    }
                    if !self.ask_next() {
                        self.fail_book("your other device cannot send this book now".into());
                    }
                }
            }
            _ => {}
        }
    }

    /// The transfer we asked `from` for, if it is this one.
    fn awaited(&self, from: &Ed25519Key, transfer: &BookTransfer) -> Option<&Getting> {
        let getting = self.shelf.as_ref()?.getting.as_ref()?;
        if self.books_moving.get.as_ref().is_some_and(|g| g.stuck) {
            return None;
        }
        (getting.from == *from && getting.transfer == *transfer).then_some(getting)
    }

    fn book_starts(&mut self, from: Ed25519Key, transfer: BookTransfer, (size, list): (u32, u32)) {
        let Some(now) = self.awaited(&from, &transfer) else {
            return;
        };
        if (now.size, now.list) != (size, list) {
            // What came before the first answer, or out of another copy.
            let fits = self.change_shelf(|index| {
                let mut getting = index.getting.take().ok_or(NO_BOOK)?;
                (getting.size, getting.list) = (size, list);
                room(index, getting.records())?;
                index.getting = Some(getting);
                Ok(())
            });
            if let Err(e) = fits {
                return self.fail_book(e);
            }
            let restart = self.books_moving.get.as_mut().filter(|g| g.next > 0);
            if let Some(get) = restart {
                (get.next, get.taking) = (0, None);
                self.ask_book();
            }
        }
        if let Some(get) = &mut self.books_moving.get {
            get.heard();
        }
    }

    fn book_part(&mut self, from: Ed25519Key, transfer: BookTransfer, index: u16, data: Vec<u8>) {
        let mut data = Zeroizing::new(data);
        let Some(size) = self.awaited(&from, &transfer).map(|g| g.size) else {
            return;
        };
        // One that came before, or after a gap: that is asked for again.
        let next = self.books_moving.get.as_ref().map(|g| g.next);
        if next != Some(index) || large_chunk_len(size, index) != Some(data.len()) {
            return;
        }
        data.resize(LARGE_CHUNK, 0);
        let path = data::books_dir(&self.path).join(file_name(&transfer));
        let written = seal_record(&self.key, &aad(&transfer, index.into()), &data)
            .map_err(cannot_keep)
            .and_then(|record| {
                large::put_record(&path, index, &record, WAITS).map_err(cannot_keep)
            });
        if let Err(e) = written {
            return self.fail_book(e);
        }
        let Some(get) = &mut self.books_moving.get else {
            return;
        };
        get.next += 1;
        get.heard();
        let next = get.next;
        if next % ACK_EVERY == 0 || usize::from(next) == large_chunks(size) {
            let _ = self.transmit(&from, Body::BookAck { transfer, next });
        }
    }

    /// Gets ready to send a book of ours; its size, and that of its contents.
    fn give_book(
        &mut self,
        to: Ed25519Key,
        id: BookId,
        transfer: BookTransfer,
        next: u16,
    ) -> Option<(u32, u32)> {
        let info = self.books_here().iter().find(|b| b.id == id)?;
        let Piece(at, list) = info.contents;
        // The contents are the last there is.
        let size = u32::try_from(at.checked_add(list.into())?).ok()?;
        if size > MAX_BOOK_BYTES || usize::from(next) > large_chunks(size) {
            return None;
        }
        let book = BookReader {
            file: File::open(data::books_dir(&self.path).join(file_name(&id))).ok()?,
            key: self.key.clone(),
            id,
            records: info.records,
            part: PART,
            contents: Contents::default(),
        };
        self.books_moving.give.push(Give {
            to,
            id,
            transfer,
            size,
            next,
            acked: next,
            book,
        });
        Some((size, list))
    }

    /// Parts our other devices asked for, as the pace and the window allow.
    /// `true` if anything went.
    pub(in crate::engine) fn send_book_parts(&mut self) -> bool {
        if self.books_moving.give.is_empty() {
            return false;
        }
        let mut sent = false;
        for mut g in std::mem::take(&mut self.books_moving.give) {
            match self.send_book_to(&mut g, &mut sent) {
                Ok(true) => self.books_moving.give.push(g),
                Ok(false) => {}
                Err(()) => {
                    sent = true;
                    let transfer = g.transfer;
                    let _ = self.transmit(&g.to, Body::BookStop { transfer });
                }
            }
        }
        sent
    }

    /// `false`: that is all, or the other device has to ask again. An error:
    /// it cannot have the book.
    fn send_book_to(&mut self, g: &mut Give, sent: &mut bool) -> Result<bool, ()> {
        let syncs = self.shelf.as_ref().is_some_and(|index| index.syncs(&g.to));
        if !self.books_on || !syncs || !self.books_here().iter().any(|b| b.id == g.id) {
            return Err(());
        }
        let all = large_chunks(g.size);
        if usize::from(g.acked) >= all {
            return Ok(false);
        }
        let Some(i) = self.index(&g.to).filter(|_| self.lists(&g.to)) else {
            return Ok(false);
        };
        if self.near_waits(i) || self.near_full(i) {
            return Ok(true);
        }
        let relay = self.out_addr(i).map(|a| a.relay_url.clone());
        let live = relay.and_then(|r| self.live(&g.to, &r));
        match live.filter(|l| l.connected).and_then(|l| l.version) {
            None => return Ok(true),
            Some(v) if v < FASTER_RELAY => return Err(()),
            Some(_) => {}
        }
        large::refill(&mut self.large_budget, FASTER_EVERY, FASTER_BURST);
        while self.large_budget.0 >= 1.0
            && usize::from(g.next) < all
            && g.next - g.acked < LARGE_WINDOW
        {
            let len = large_chunk_len(g.size, g.next).ok_or(())?;
            let at = u64::from(g.next) * LARGE_CHUNK as u64;
            let data = g.book.get(Piece(at, len as u32)).map_err(drop)?;
            let part = Body::BookPart {
                transfer: g.transfer,
                index: g.next,
                data: data.to_vec(),
            };
            self.large_budget.0 -= 1.0;
            *sent = true;
            if self.transmit(&g.to, part).is_err() {
                return Ok(false);
            }
            g.next += 1;
        }
        Ok(true)
    }
}

#[cfg(test)]
#[path = "book_transfer_tests.rs"]
mod tests;
