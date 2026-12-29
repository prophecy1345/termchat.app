//! ADR-103: the list of books, places and bookmarks on our own devices.
//! Every message says what is so now, with a version: it may come twice or
//! late, and all devices end with the same.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use termchat_core::proto::{
    BOOK_PAGES_LEVEL, BOOKS_LEVEL, BookEntry, BookHighlight, BookMark, BookPlace, BookState,
    BookVersion, Ed25519Key, MAX_BOOKS_SENT, MAX_DEVICES, MAX_MARKS_SENT,
};

use super::*;

const MAX_ELSEWHERE: usize = MAX_BOOKS * (MAX_DEVICES - 1);
/// Set apart on every device, all are kept.
const MAX_MARKS: usize = MAX_BOOKMARKS * MAX_DEVICES;
/// In all books: a broken device must not grow the list without end.
const MAX_ALL_MARKS: usize = MAX_BOOKS * MAX_BOOKMARKS;
const MAX_UNMARKED: usize = 400;
const MAX_GONE: usize = 400;
/// How often a device asks the others for all they have: what was lost on
/// the way, or while it was away, comes then.
const ASK_AGAIN: u64 = 86_400;
/// A place goes out this long after the last move, and while reading at
/// least this often.
const STILL: Duration = Duration::from_secs(10);
const READING: Duration = Duration::from_secs(30);
/// Bytes of entries in one message, below the 16 KiB bucket.
const PACKED: usize = 12 << 10;

/// Another device of ours, as far as books go.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Peer {
    key: Ed25519Key,
    /// It syncs its books, too.
    on: bool,
    /// When it was last asked for all it has.
    asked: u64,
    /// Something changed here while the relay was away: it is sent all.
    #[serde(default)]
    behind: bool,
}

pub(super) fn millis() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// No later than this may a version from another device be: a broken one
/// must not leave us without a later one for good. Counted from when this was
/// written, should the clock here be behind.
fn latest() -> u64 {
    const WRITTEN: u64 = 1_798_416_000_000;
    const TEN_YEARS: u64 = 315_576_000_000;
    millis().max(WRITTEN).saturating_add(TEN_YEARS)
}

/// A version later than `seen`, whatever the clocks say.
pub(super) fn later(seen: BookVersion, device: Ed25519Key) -> BookVersion {
    BookVersion {
        at: millis().max(seen.at.saturating_add(1)),
        device,
    }
}

fn wire(place: Place, version: BookVersion) -> BookPlace {
    BookPlace {
        chapter: place.chapter,
        paragraph: place.paragraph,
        version,
    }
}

fn local(place: &BookPlace) -> Place {
    Place {
        chapter: place.chapter,
        paragraph: place.paragraph,
    }
}

/// Text of another device, as if it came from a book.
fn short(text: &str) -> String {
    clean(text).chars().take(MAX_TITLE).collect()
}

/// Drops the oldest past `max`.
fn trim<T, K: Ord>(all: &mut Vec<T>, max: usize, age: impl Fn(&T) -> K) {
    while all.len() > max {
        let Some(n) = (0..all.len()).min_by_key(|n| age(&all[*n])) else {
            return;
        };
        all.remove(n);
    }
}

/// `items` in lists of at most `max`, each within a message.
pub(super) fn packed<T>(items: Vec<T>, max: usize, size: impl Fn(&T) -> usize) -> Vec<Vec<T>> {
    let mut out: Vec<Vec<T>> = Vec::new();
    let mut room = 0;
    for item in items {
        let bytes = size(&item);
        match out.last_mut() {
            Some(last) if bytes <= room && last.len() < max => {
                room -= bytes;
                last.push(item);
            }
            _ => {
                room = PACKED.saturating_sub(bytes);
                out.push(vec![item]);
            }
        }
    }
    out
}

fn lists(books: Vec<BookEntry>) -> impl Iterator<Item = Body> {
    let size = |b: &BookEntry| match &b.state {
        BookState::Here { title, author, .. } => title.len() + author.len() + 100,
        _ => 40,
    };
    let lists = packed(books, MAX_BOOKS_SENT, size);
    lists.into_iter().map(|books| Body::BookList { books })
}

fn marks(marks: Vec<BookMark>) -> impl Iterator<Item = Body> {
    let size = |m: &BookMark| m.words.as_ref().map_or(0, String::len) + 80;
    let marks = packed(marks, MAX_MARKS_SENT, size);
    marks.into_iter().map(|marks| Body::BookMarks { marks })
}

impl BookInfo {
    pub(super) fn place_it(&mut self, place: Place, device: Ed25519Key) {
        (self.place, self.version) = (place, later(self.version, device));
    }

    /// The later place wins; before versions, the further one.
    fn take_place(&mut self, place: Place, version: BookVersion) -> bool {
        let newer = (version, place) > (self.version, self.place);
        if newer {
            (self.place, self.version) = (place, version);
        }
        newer
    }

    /// What device `me` changed last in a book that is only elsewhere: the
    /// others may not have heard of it.
    fn ours(&self, me: Ed25519Key) -> (Option<BookPlace>, Vec<BookMark>, Vec<BookHighlight>) {
        let place = (self.version.device == me).then(|| wire(self.place, self.version));
        let mut marks = self.marks();
        marks.retain(|m| m.place.version.device == me);
        let mut highlights = self.highlights_sent();
        highlights.retain(|h| h.version.device == me);
        (place, marks, highlights)
    }

    /// All bookmarks, those taken away too.
    fn marks(&self) -> Vec<BookMark> {
        let live = (self.bookmarks.iter()).map(|m| (m.place, m.version, Some(m.words.clone())));
        let gone = self.unmarked.iter().map(|(p, v)| (*p, *v, None));
        let all = live.chain(gone).map(|(place, version, words)| BookMark {
            id: self.id,
            place: wire(place, version),
            words,
        });
        all.collect()
    }

    /// The last version of the bookmark at `place`, there or taken away.
    pub(super) fn mark_seen(&self, place: Place) -> Option<BookVersion> {
        let live = self.bookmarks.iter().find(|m| m.place == place);
        let gone = self.unmarked.iter().find(|(p, _)| *p == place);
        live.map(|m| m.version).max(gone.map(|(_, v)| *v))
    }

    /// Our own change of a bookmark; `None`: it goes.
    pub(super) fn mark(
        &mut self,
        place: Place,
        words: Option<String>,
        device: Ed25519Key,
    ) -> BookMark {
        let version = later(self.mark_seen(place).unwrap_or_default(), device);
        self.take_mark(place, words.clone(), version);
        BookMark {
            id: self.id,
            place: wire(place, version),
            words,
        }
    }

    fn take_mark(&mut self, place: Place, words: Option<String>, version: BookVersion) -> bool {
        if self.mark_seen(place).is_some_and(|seen| seen >= version) {
            return false;
        }
        let at = self.bookmarks.binary_search_by_key(&place, |m| m.place);
        if words.is_some() && at.is_err() && self.bookmarks.len() >= MAX_MARKS {
            return false;
        }
        self.unmarked.retain(|(p, _)| *p != place);
        match (at, words) {
            (Ok(n), Some(words)) => {
                self.bookmarks[n] = Bookmark {
                    place,
                    words,
                    version,
                }
            }
            (Err(n), Some(words)) => self.bookmarks.insert(
                n,
                Bookmark {
                    place,
                    words,
                    version,
                },
            ),
            (at, None) => {
                if let Ok(n) = at {
                    self.bookmarks.remove(n);
                }
                self.unmarked.push((place, version));
                trim(&mut self.unmarked, MAX_UNMARKED, |(_, v)| *v);
            }
        }
        true
    }

    fn entry(&self) -> BookEntry {
        BookEntry {
            id: self.id,
            at: millis(),
            state: BookState::Here {
                title: short(&self.title),
                author: short(&self.author),
                size: self.bytes(),
                place: wire(self.place, self.version),
            },
        }
    }

    /// Device `key` has the book, or has it no more. `false`: old news.
    fn held(&mut self, key: Ed25519Key, at: u64, here: bool) -> bool {
        if (self.on.iter()).any(|(k, seen, _)| *k == key && *seen > at) {
            return false;
        }
        self.on.retain(|(k, ..)| *k != key);
        self.on.push((key, at, here));
        trim(&mut self.on, MAX_DEVICES, |(_, at, _)| *at);
        true
    }

    /// Our other devices that have it.
    pub(super) fn holders(&self) -> Vec<Ed25519Key> {
        let has = self.on.iter().filter(|(.., here)| *here);
        has.map(|(k, ..)| *k).collect()
    }

    /// Whether another device of ours has it.
    pub fn is_elsewhere(&self) -> bool {
        self.on.iter().any(|(.., here)| *here)
    }
}

impl Index {
    pub(super) fn syncs(&self, key: &Ed25519Key) -> bool {
        self.sync && self.peers.iter().any(|p| p.on && p.key == *key)
    }

    pub(super) fn known(&mut self, id: &BookId) -> Option<&mut BookInfo> {
        let mut all = self.books.iter_mut().chain(&mut self.elsewhere);
        all.find(|b| b.id == *id)
    }

    /// ADR-104: the copy that took over from `id`, or `id` itself.
    pub(super) fn heir(&self, id: &BookId) -> BookId {
        let mut now = *id;
        // `replace` lets no circle in; a damaged list must not hang us.
        for _ in 0..self.replaced.len() {
            match self.replaced.iter().find(|(old, _)| *old == now) {
                Some((_, new)) => now = *new,
                None => break,
            }
        }
        now
    }

    /// The place, the bookmarks and the highlights of `old`, those taken away
    /// too, go to `new`, with their versions. What to say of the news there.
    pub(super) fn hand_over(&mut self, old: &BookId, new: &BookId) -> Vec<Body> {
        let Some(from) = self.known(old).cloned() else {
            return Vec::new();
        };
        let Some(to) = self.known(new) else {
            return Vec::new();
        };
        if to.take_place(from.place, from.version) {
            to.owed = true;
        }
        let mut news = from.marks();
        news.retain_mut(|m| {
            m.id = *new;
            to.take_mark(local(&m.place), m.words.clone(), m.place.version)
        });
        let mut highlights = from.highlights_sent();
        highlights.retain_mut(|h| {
            h.id = *new;
            to.take_highlight(h.into())
        });
        marks(news).chain(notes::bodies(highlights)).collect()
    }

    /// Copy `new` takes over from `old`, which goes from every device. `None`:
    /// not now. Else whether a file goes, and what was news for `new`.
    pub(super) fn replace(&mut self, old: BookId, new: BookId) -> Option<(bool, Vec<Body>)> {
        let heir = self.heir(&new);
        if heir == old {
            return None;
        }
        if self.is_gone(&old) {
            // Gone by the word of an older version: late changes find the way.
            let first = self.heir(&old) == old;
            if first {
                self.replaced.push((old, new));
            }
            return first.then(|| (false, Vec::new()));
        }
        // Its heir may be gone by now: then there is nothing to hand over to.
        if self.known(&heir).is_none() && !self.is_gone(&heir) {
            return None;
        }
        let news = self.hand_over(&old, &heir);
        let had = self.remove_everywhere(old, millis());
        self.replaced.push((old, new));
        Some((had, news))
    }

    fn is_gone(&self, id: &BookId) -> bool {
        self.gone.iter().any(|(gone, _)| gone == id)
    }

    /// What another device hears is gone. Of a replaced copy it hears apart;
    /// an older version, `!takes_pages`, keeps that until it is updated, but
    /// not when the person removed the one after it as well (ADR-104).
    fn gone_for(&self, takes_pages: bool) -> impl Iterator<Item = BookEntry> {
        let told = move |(id, _): &&(BookId, u64)| {
            let heir = self.heir(id);
            heir == *id || (!takes_pages && self.is_gone(&heir))
        };
        self.gone.iter().filter(told).map(|(id, at)| BookEntry {
            id: *id,
            at: *at,
            state: BookState::Gone,
        })
    }

    /// Off every device, for good. `true`: its file here goes, too.
    fn remove_everywhere(&mut self, id: BookId, at: u64) -> bool {
        let had = self.books.iter().any(|b| b.id == id);
        self.books.retain(|b| b.id != id);
        self.elsewhere.retain(|b| b.id != id);
        self.getting.take_if(|g| g.id == id);
        self.gone.retain(|(gone, _)| *gone != id);
        self.gone.push((id, at));
        trim(&mut self.gone, MAX_GONE, |(_, at)| *at);
        let gone = &self.gone;
        (self.replaced).retain(|(old, _)| gone.iter().any(|(id, _)| id == old));
        had
    }

    /// The file goes from here; the book stays listed while another has it.
    pub(super) fn remove_here(&mut self, id: &BookId) {
        let Some(n) = self.books.iter().position(|b| b.id == *id) else {
            return;
        };
        let book = self.books.remove(n);
        if self.sync {
            self.left.retain(|(left, _)| left != id);
            self.left.push((*id, millis()));
            trim(&mut self.left, MAX_GONE, |(_, at)| *at);
        }
        if self.sync && book.is_elsewhere() && self.elsewhere.len() < MAX_ELSEWHERE {
            self.elsewhere.push(book);
        }
    }

    /// Device `from` said this. The files to erase are added to `erase`.
    fn take_entry(&mut self, from: Ed25519Key, e: BookEntry, erase: &mut Vec<BookId>) -> bool {
        if self.is_gone(&e.id) {
            // Said before it heard of the other copy.
            return match e.state {
                BookState::Here { place, .. } => self.take_moved(&e.id, &place),
                _ => false,
            };
        }
        match e.state {
            BookState::Gone => {
                // Not later than now: ours must not be the oldest and go first.
                if self.remove_everywhere(e.id, e.at.min(millis())) {
                    erase.push(e.id);
                }
                true
            }
            BookState::NotHere => {
                let news = (self.known(&e.id)).is_some_and(|b| b.held(from, e.at, false));
                self.elsewhere.retain(BookInfo::is_elsewhere);
                if news {
                    self.pass_on(&from);
                }
                news
            }
            BookState::Here {
                title,
                author,
                size,
                place,
            } => {
                if self.known(&e.id).is_none() {
                    if self.elsewhere.len() >= MAX_ELSEWHERE {
                        return false;
                    }
                    let records = u32::try_from(size.div_ceil(PART as u64)).unwrap_or(u32::MAX);
                    let (title, author) = (short(&title), short(&author));
                    let info = BookInfo::new(e.id, title, author, records, Piece(0, 0));
                    self.elsewhere.push(info);
                }
                self.known(&e.id).is_some_and(|b| {
                    let moved = b.take_place(local(&place), place.version);
                    b.held(from, e.at, true) || moved
                })
            }
        }
    }

    fn take_moved(&mut self, id: &BookId, place: &BookPlace) -> bool {
        let id = self.heir(id);
        self.known(&id).is_some_and(|b| {
            let newer = b.take_place(local(place), place.version);
            // Ours is not the last word any more.
            b.owed &= !newer;
            newer
        })
    }

    fn take_marks(&mut self, marks: Vec<BookMark>) -> bool {
        let all = self.books.iter().chain(&self.elsewhere);
        let mut room = MAX_ALL_MARKS.saturating_sub(all.map(|b| b.bookmarks.len()).sum());
        let mut news = false;
        for m in marks {
            let words = m.words.as_deref().map(short);
            if words.is_some() && room == 0 {
                continue;
            }
            let id = self.heir(&m.id);
            let taken = self
                .known(&id)
                .is_some_and(|b| b.take_mark(local(&m.place), words, m.place.version));
            room -= usize::from(taken && m.words.is_some());
            news |= taken;
        }
        news
    }

    /// Nothing of what other devices said stays.
    fn leave(&mut self) {
        self.sync = false;
        self.peers.clear();
        self.elsewhere.clear();
        self.left.clear();
        self.getting = None;
        for b in &mut self.books {
            b.on.clear();
        }
    }

    /// If device `from` was sending a book it has no more, another one goes
    /// on with it, or it stops.
    fn pass_on(&mut self, from: &Ed25519Key) {
        let Some(g) = self.getting.as_mut().filter(|g| g.from == *from) else {
            return;
        };
        let book = self.elsewhere.iter().find(|b| b.id == g.id);
        let holders = book.map_or_else(Vec::new, BookInfo::holders);
        if holders.contains(from) {
            return;
        }
        match holders.first() {
            Some(next) => g.from = *next,
            None => self.getting = None,
        }
    }

    /// Device `key` syncs no more, or is not ours.
    fn drop_device(&mut self, key: &Ed25519Key) {
        self.peers.retain(|p| p.key != *key);
        for b in self.books.iter_mut().chain(&mut self.elsewhere) {
            b.on.retain(|(k, ..)| k != key);
        }
        self.elsewhere.retain(BookInfo::is_elsewhere);
        self.pass_on(key);
    }
}

/// The place in a book that is open, beside the one in the list, which our
/// other devices change, too.
pub struct Follow {
    /// Our place when it was last kept. Unmoved, it is no news, and must not
    /// win over the other device's.
    kept: Place,
    /// Our place at the last tick.
    last: Place,
    /// The place in the list as we last saw it.
    listed: Place,
    /// Where another device stopped: the open book does not jump there.
    pub away: Option<Place>,
}

impl Follow {
    /// The book opens at `place`.
    pub fn new(place: Place) -> Self {
        Self {
            kept: place,
            last: place,
            listed: place,
            away: None,
        }
    }

    /// Once a second, the reader being at `here`: keeps that when it stands
    /// still. `false`: the book was removed on another device.
    pub fn tick(&mut self, engine: &mut Engine, id: &BookId, here: Place) -> bool {
        let books = engine.books_here();
        let Some(listed) = books.iter().find(|b| b.id == *id).map(|b| b.place) else {
            return false;
        };
        if listed != self.listed {
            self.listed = listed;
            self.away = (listed != here).then_some(listed);
        }
        if std::mem::replace(&mut self.last, here) == here
            && let Err(e) = self.keep(engine, id, here)
        {
            engine.note(e);
        }
        true
    }

    /// Our place, if the reader moved.
    pub fn keep(&mut self, engine: &mut Engine, id: &BookId, here: Place) -> Result<(), String> {
        if here != self.kept {
            engine.set_place(id, here)?;
            (self.kept, self.listed) = (here, here);
        }
        Ok(())
    }
}

impl Engine {
    /// Whether books sync with our other devices, as `books` last read it.
    pub fn books_sync(&self) -> bool {
        self.shelf.as_ref().is_some_and(|index| index.sync)
    }

    /// Whether there is a device to sync with: no switch without one.
    pub fn has_linked_device(&self) -> bool {
        let mut all = self.data.contacts.iter();
        !self.removed() && all.any(|c| c.own && !c.left && self.lists(&c.key))
    }

    pub fn set_books_sync(&mut self, on: bool) -> Result<(), String> {
        if on && !self.books_on {
            return Err("Books is off".into());
        }
        if self.shelf()?.sync == on {
            return Ok(());
        }
        if on {
            self.change_shelf(|index| {
                index.sync = true;
                Ok(())
            })?;
            self.book_tick();
            return Ok(());
        }
        let peers = self.book_peers();
        self.change_shelf(|index| {
            index.leave();
            Ok(())
        })?;
        self.settle_book();
        let waiting = &mut self.data.books_off;
        waiting.retain(|k| !peers.contains(k));
        waiting.extend(peers);
        self.persist();
        self.tell_books_off();
        Ok(())
    }

    /// Books goes off, `erase`: and all of them go from this device. An
    /// error: it is still on.
    pub fn books_off(&mut self, erase: bool) -> Result<(), String> {
        if erase {
            self.erase_books()?;
        } else if self.shelf().is_ok() {
            // With a damaged list nothing syncs anyway.
            self.set_books_sync(false)?;
        }
        self.books_on = false;
        Ok(())
    }

    /// Our other devices hear that this one syncs no more, each once its
    /// relay can be reached; Books may be off by then.
    fn tell_books_off(&mut self) {
        // On again before they heard: they are asked for their books instead.
        if self.gone || self.data.books_off.is_empty() || self.shelf().is_ok_and(|index| index.sync)
        {
            return;
        }
        let mut waiting = std::mem::take(&mut self.data.books_off);
        waiting.retain(|k| self.lists(k));
        let up: Vec<_> = (waiting.iter().filter(|k| !self.own_away(k)))
            .copied()
            .collect();
        self.data.books_off = waiting;
        for key in up {
            self.data.books_off.retain(|k| *k != key);
            self.book_send(
                key,
                Body::BookSync {
                    on: false,
                    again: false,
                },
            );
        }
    }

    /// Books on our other devices only.
    pub fn books_elsewhere(&self) -> &[BookInfo] {
        self.shelf.as_ref().map_or(&[], |index| &index.elsewhere)
    }

    /// Off all our devices that sync, this one included.
    pub fn remove_book_everywhere(&mut self, id: &BookId) -> Result<(), String> {
        let at = millis();
        let had = self.change_shelf(|index| {
            index.known(id).ok_or(NO_BOOK)?;
            Ok(index.remove_everywhere(*id, at))
        })?;
        self.settle_book();
        self.share_books(vec![BookEntry {
            id: *id,
            at,
            state: BookState::Gone,
        }]);
        match had {
            true => self.erase_book_file(id),
            false => Ok(()),
        }
    }

    /// ADR-104: `new` took over from `old` here. Its place and bookmarks go
    /// first, then the others do the same with what they have.
    pub(super) fn book_replaced(&mut self, old: &BookId, new: &BookId) {
        self.book_added(new);
        let book = self.books_here().iter().find(|b| b.id == *new);
        let bodies: Vec<_> = (book.into_iter())
            .flat_map(|b| marks(b.marks()).chain(notes::bodies(b.highlights_sent())))
            .collect();
        for body in bodies {
            self.share(&body);
        }
        let (old, new) = (*old, *new);
        self.share(&Body::BookReplaced { old, new });
    }

    /// A device with an older version hears nothing of highlights, and keeps a
    /// replaced copy until it is updated: it would tell others that it is gone.
    fn takes_pages(&self, key: &Ed25519Key) -> bool {
        let device = self.index(key).map(|i| &self.data.contacts[i]);
        device.is_some_and(|c| c.understands >= BOOK_PAGES_LEVEL)
    }

    /// ADR-104: a device of ours reads highlights from now, it was updated.
    pub(crate) fn catch_up_books(&mut self, i: usize, previous: u16) {
        let c = &self.data.contacts[i];
        let (key, reads) = (c.key, c.own && c.understands >= BOOK_PAGES_LEVEL);
        if reads
            && previous < BOOK_PAGES_LEVEL
            && self.books_on
            && self.shelf().is_ok_and(|index| index.syncs(&key))
        {
            self.share_all(key);
        }
    }

    pub(super) fn book_added(&mut self, id: &BookId) {
        let books = self.books_here().iter().filter(|b| b.id == *id);
        let entries = books.map(BookInfo::entry).collect();
        self.share_books(entries);
    }

    pub(super) fn book_not_here(&mut self, id: &BookId) {
        self.share_books(vec![BookEntry {
            id: *id,
            at: millis(),
            state: BookState::NotHere,
        }]);
    }

    pub(super) fn book_marked(&mut self, mark: BookMark) {
        self.share(&Body::BookMarks { marks: vec![mark] });
    }

    /// A place changed: it goes out soon, not with every page.
    pub(super) fn book_moved(&mut self) {
        let now = Instant::now();
        let first = self.book_move.map_or(now, |(first, _)| first);
        self.book_move = Some((first, now));
    }

    /// Sends the places changed here now: the book closes, or the app locks.
    pub fn share_places(&mut self) {
        self.book_move = None;
        let owed = |b: &BookInfo| b.owed;
        let mut all = self.books_here().iter().chain(self.books_elsewhere());
        if !all.any(owed) {
            return;
        }
        let places = self.change_shelf(|index| {
            // One removed here a moment ago is elsewhere already.
            let all = index.books.iter_mut().chain(&mut index.elsewhere);
            Ok(all
                .filter(|b| b.owed)
                .map(|b| {
                    b.owed = false;
                    (b.id, wire(b.place, b.version))
                })
                .collect::<Vec<_>>())
        });
        match places {
            Ok(places) => {
                for (id, place) in places {
                    self.share(&Body::BookPlace { id, place });
                }
            }
            Err(e) => self.note(e),
        }
    }

    /// Our other devices that take books.
    fn book_devices(&self) -> Vec<Ed25519Key> {
        let takes = |c: &&Contact| c.own && !c.left && c.understands >= BOOKS_LEVEL;
        let keys = self.data.contacts.iter().filter(takes).map(|c| c.key);
        keys.filter(|k| self.lists(k) && self.has_session(k))
            .collect()
    }

    /// Those of them that sync.
    fn book_peers(&self) -> Vec<Ed25519Key> {
        let Some(index) = &self.shelf else {
            return Vec::new();
        };
        let mut keys = self.book_devices();
        keys.retain(|k| index.syncs(k));
        keys
    }

    fn book_send(&mut self, key: Ed25519Key, body: Body) {
        if let Err(e) = self.transmit(&key, body.clone()) {
            self.note(e);
            // As a note: that device's outbox tries again.
            if let Some(i) = self.index(&key) {
                self.data.contacts[i].outbox.push(body);
            }
        }
    }

    /// What goes to `key` would wait in memory: the relay it reads from is
    /// out of reach, which need not be ours.
    pub(in crate::engine) fn own_away(&self, key: &Ed25519Key) -> bool {
        let to = self.index(key).and_then(|i| self.out_addr(i));
        !to.and_then(|a| self.live(key, &a.relay_url))
            .is_some_and(|l| l.connected)
    }

    /// What waits for a relay is only in memory, and a lock drops it: so a
    /// device out of reach is marked instead, and gets everything later.
    pub(super) fn share(&mut self, body: &Body) {
        let new = matches!(
            body,
            Body::BookHighlights { .. } | Body::BookReplaced { .. }
        );
        let (up, away): (Vec<_>, Vec<_>) =
            (self.book_peers().into_iter()).partition(|k| !self.own_away(k));
        for key in up {
            if !new || self.takes_pages(&key) {
                self.book_send(key, body.clone());
            }
        }
        let marked = self.merge_shelf(|index| {
            let peers = index.peers.iter_mut();
            let fresh = peers.filter(|p| away.contains(&p.key) && !p.behind);
            fresh.map(|p| p.behind = true).count() > 0
        });
        if let Err(e) = marked {
            self.note(e);
        }
    }

    /// Sends all to the devices that were out of reach.
    fn catch_up(&mut self) {
        let peers = self.shelf.iter().flat_map(|index| &index.peers);
        let behind = peers.filter(|p| p.behind && !self.own_away(&p.key));
        let behind: Vec<_> = behind.map(|p| p.key).collect();
        for key in behind {
            let marked = self.merge_shelf(|index| {
                let mut peers = index.peers.iter_mut();
                let peer = peers.find(|p| p.key == key);
                peer.is_some_and(|p| std::mem::take(&mut p.behind))
            });
            if marked.is_ok() {
                self.answer_books(key);
                self.share_all(key);
            }
        }
    }

    /// We sync, too.
    fn answer_books(&mut self, key: Ed25519Key) {
        self.book_send(
            key,
            Body::BookSync {
                on: true,
                again: false,
            },
        );
    }

    fn share_books(&mut self, books: Vec<BookEntry>) {
        for body in lists(books) {
            self.share(&body);
        }
    }

    /// All there is here, for one device.
    fn share_all(&mut self, key: Ed25519Key) {
        let takes_pages = self.takes_pages(&key);
        let Some(index) = &self.shelf else { return };
        let mut replaced = index.replaced.clone();
        replaced.retain(|_| takes_pages);
        let gone = index.gone_for(takes_pages);
        // Had again since: the entry of the book itself is the later one.
        let left = index.left.iter().map(|(id, at)| BookEntry {
            id: *id,
            at: *at,
            state: BookState::NotHere,
        });
        let here = index.books.iter().map(BookInfo::entry);
        let entries = left.chain(here).chain(gone);
        let mut all_marks: Vec<_> = index.books.iter().flat_map(BookInfo::marks).collect();
        let mut highlights: Vec<_> =
            (index.books.iter().flat_map(BookInfo::highlights_sent)).collect();
        // Changed here, then removed from this device only.
        let mut places = Vec::new();
        for b in &index.elsewhere {
            let (place, ours, highlighted) = b.ours(self.me());
            highlights.extend(highlighted);
            places.extend(place.map(|place| Body::BookPlace { id: b.id, place }));
            all_marks.extend(ours);
        }
        highlights.retain(|_| takes_pages);
        // The books first: a mark of a book not heard of is dropped.
        let bodies: Vec<_> = lists(entries.collect())
            .chain(places)
            .chain(marks(all_marks))
            .chain(notes::bodies(highlights))
            .chain(
                replaced
                    .iter()
                    .map(|&(old, new)| Body::BookReplaced { old, new }),
            )
            .collect();
        for body in bodies {
            self.book_send(key, body);
        }
    }

    /// From a device of ours, which the caller has checked.
    pub(in crate::engine) fn book_in(&mut self, from: Ed25519Key, mut body: Body) {
        if !self.books_on || !self.shelf().is_ok_and(|index| index.sync) {
            return;
        }
        let latest = latest();
        let sane = |v: &BookVersion| v.at <= latest;
        match &mut body {
            Body::BookList { books } => books.retain(|e| {
                let place = match &e.state {
                    BookState::Here { place, .. } => sane(&place.version),
                    _ => true,
                };
                e.at <= latest && place
            }),
            Body::BookMarks { marks } => marks.retain(|m| sane(&m.place.version)),
            Body::BookHighlights { highlights } => highlights.retain(|h| sane(&h.version)),
            Body::BookPlace { place, .. } if !sane(&place.version) => return,
            _ => {}
        }
        let away = self.own_away(&from);
        if !matches!(
            body,
            Body::BookSync { .. }
                | Body::BookList { .. }
                | Body::BookPlace { .. }
                | Body::BookMarks { .. }
                | Body::BookReplaced { .. }
                | Body::BookHighlights { .. }
        ) {
            return self.book_moves(from, body);
        }
        let mut erase = Vec::new();
        let mut reply = (false, false);
        let mut ours = None;
        let done = self.merge_shelf(|index| match body {
            // Late, from a device that said it syncs no more.
            Body::BookList { .. }
            | Body::BookPlace { .. }
            | Body::BookMarks { .. }
            | Body::BookReplaced { .. }
            | Body::BookHighlights { .. }
                if !index.syncs(&from) =>
            {
                false
            }
            Body::BookSync { on: false, .. } => {
                index.drop_device(&from);
                true
            }
            Body::BookSync { on: true, again } => {
                let peer = index.peers.iter_mut().find(|p| p.key == from);
                let knew = peer.as_ref().is_some_and(|p| p.on);
                let all = again || !knew;
                // Out of reach, it gets the answer and all later.
                let behind = all && away;
                match peer {
                    Some(p) => (p.on, p.behind) = (true, p.behind || behind),
                    None => index.peers.push(Peer {
                        key: from,
                        on: true,
                        asked: 0,
                        behind,
                    }),
                }
                reply = (again && !away, all && !away);
                !knew || behind
            }
            Body::BookList { books } => {
                let mut news = false;
                for e in books {
                    news |= index.take_entry(from, e, &mut erase);
                }
                news
            }
            Body::BookPlace { id, place } => index.take_moved(&id, &place),
            Body::BookMarks { marks } => index.take_marks(marks),
            Body::BookHighlights { highlights } => index.take_highlights(highlights),
            Body::BookReplaced { old, new } => match index.replace(old, new) {
                Some((had, news)) => {
                    erase.extend(had.then_some(old));
                    ours = Some(news);
                    true
                }
                None => false,
            },
            _ => false,
        });
        if let Err(e) = done {
            return self.note(e);
        }
        if self.settle_book() {
            self.note("the book on its way here is not on your other device any more");
        }
        for id in erase {
            if let Err(e) = self.erase_book_file(&id) {
                self.note(e);
            }
        }
        if let Some(news) = ours {
            for body in news {
                self.share(&body);
            }
            self.share_places();
        }
        let (answer, all) = reply;
        if answer {
            self.answer_books(from);
        }
        if all {
            self.share_all(from);
        }
    }

    /// As `change_shelf`, saved only if `merge` says there is news.
    fn merge_shelf(&mut self, merge: impl FnOnce(&mut Index) -> bool) -> Result<(), String> {
        let mut index = self.shelf()?.clone();
        if merge(&mut index) {
            save_index(&data::books_dir(&self.path), &self.key, &index)?;
            self.shelf = Some(index);
        }
        Ok(())
    }

    /// Asks devices that were not asked for a day, and sends places.
    pub(in crate::engine) fn book_tick(&mut self) {
        self.tell_books_off();
        if !self.books_on || self.gone || !self.data.contacts.iter().any(|c| c.own) {
            return;
        }
        if !self.shelf().is_ok_and(|index| index.sync) {
            return;
        }
        if self.removed() {
            // Nothing comes any more, and what is here stays. Unsaved, the
            // next tick tries again, without a word each time.
            let _ = self.merge_shelf(|index| {
                index.leave();
                true
            });
            self.settle_book();
            return;
        }
        let now = now();
        let ours = self.book_devices();
        let left: Vec<_> = (self.shelf.iter().flat_map(|index| &index.peers))
            .map(|p| p.key)
            .filter(|k| !self.lists(k))
            .collect();
        let peers = self.shelf.as_ref().map_or(&[][..], |index| &index.peers);
        let fresh = |k: &Ed25519Key| {
            (peers.iter()).any(|p| p.key == *k && now.abs_diff(p.asked) < ASK_AGAIN)
        };
        let ask: Vec<_> = (ours.into_iter())
            .filter(|k| !fresh(k) && !self.own_away(k))
            .collect();
        if !ask.is_empty() || !left.is_empty() {
            let saved = self.merge_shelf(|index| {
                left.iter().for_each(|k| index.drop_device(k));
                for key in &ask {
                    match index.peers.iter_mut().find(|p| p.key == *key) {
                        Some(p) => p.asked = now,
                        None => index.peers.push(Peer {
                            key: *key,
                            on: false,
                            asked: now,
                            behind: false,
                        }),
                    }
                }
                true
            });
            // Unsaved, it would be asked again on every tick.
            if saved.is_ok() {
                for key in ask {
                    self.data.books_off.retain(|k| *k != key);
                    self.book_send(
                        key,
                        Body::BookSync {
                            on: true,
                            again: true,
                        },
                    );
                }
            }
        }
        let due = self
            .book_move
            .is_none_or(|(first, last)| last.elapsed() >= STILL || first.elapsed() >= READING);
        if due {
            self.share_places();
        }
        self.catch_up();
        self.settle_book();
        self.get_tick();
    }
}

#[cfg(test)]
#[path = "book_sync_tests.rs"]
mod tests;
