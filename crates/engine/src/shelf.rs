//! ADR-102: the books kept on this device. A folder beside the state: one
//! file of sealed records for each book, and `index`, one sealed record with
//! the list, the places and the bookmarks.

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;

use serde::{Deserialize, Serialize};
use termchat_core::proto::{BookId as Id, BookVersion};
use termchat_core::store::{BACKUP_HEAD, backup_main};
use termchat_core::{RECORD_OVERHEAD, open_record, seal_record};

use super::*;
use crate::books::{Book, CANNOT, Chapter, MAX_PARAGRAPH, MAX_TITLE, Note, Paragraph, TOO_LARGE};
use crate::picture::AiImage;

#[path = "book_notes.rs"]
pub(super) mod notes;

#[path = "book_sync.rs"]
mod sync;
pub use sync::Follow;
#[path = "book_transfer.rs"]
mod transfer;

pub(super) use transfer::Moving;
#[doc(hidden)]
pub use transfer::check_received;

/// What one record holds; the last is filled up, so a file tells its size
/// only to this much.
const PART: usize = 64 << 10;
const RECORD: usize = PART + RECORD_OVERHEAD;
const MAX_BOOKS: usize = 200;
const MAX_SHELF: u64 = 256 << 20;
const MAX_BOOKMARKS: usize = 200;
/// A book's pictures together, as we store them.
const MAX_PICTURE_BYTES: u64 = 64 << 20;
const INDEX_AAD: &[u8] = b"book index";
const DAMAGED: &str = "this book's copy is damaged";
const NO_BOOK: &str = "this book is not here any more";

pub type BookId = Id;

/// Where in a book: a chapter and a paragraph in it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Place {
    pub chapter: u32,
    pub paragraph: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmark {
    pub place: Place,
    /// The first words there.
    pub words: String,
    /// ADR-103. Books of 0.99.0 have none.
    #[serde(default)]
    version: BookVersion,
}

/// A piece of a book's file: where it starts and how long it is.
#[derive(Clone, Copy, Serialize, Deserialize)]
struct Piece(u64, u32);

#[derive(Clone, Serialize, Deserialize)]
pub struct BookInfo {
    pub id: BookId,
    pub title: String,
    pub author: String,
    pub place: Place,
    pub bookmarks: Vec<Bookmark>,
    /// Zero for a book only on another device: about its size there.
    records: u32,
    contents: Piece,
    /// ADR-103: which change of `place` this is.
    #[serde(default)]
    version: BookVersion,
    /// `place` changed here, and our other devices were not told yet.
    #[serde(default)]
    owed: bool,
    /// Bookmarks taken away, or another device would bring them back.
    #[serde(default)]
    unmarked: Vec<(Place, BookVersion)>,
    /// ADR-104: by place; those taken away, too.
    #[serde(default)]
    highlights: Vec<notes::Highlight>,
    /// Our other devices: when each last said whether it has the book.
    #[serde(default)]
    on: Vec<(Ed25519Key, u64, bool)>,
    /// ADR-104: when it was last opened here, in milliseconds. Not sent.
    #[serde(default)]
    opened: u64,
}

impl BookInfo {
    fn new(id: BookId, title: String, author: String, records: u32, contents: Piece) -> Self {
        Self {
            id,
            title,
            author,
            place: Place::default(),
            bookmarks: Vec::new(),
            records,
            contents,
            version: BookVersion::default(),
            owed: false,
            unmarked: Vec::new(),
            highlights: Vec::new(),
            on: Vec::new(),
            opened: 0,
        }
    }

    /// About how large it is.
    pub fn bytes(&self) -> u64 {
        u64::from(self.records) * PART as u64
    }

    /// For a backup: other devices are linked anew after a restore, and when
    /// a book was opened stays on this one.
    pub(super) fn alone(mut self) -> Self {
        self.opened = 0;
        self.on.clear();
        self.owed = false;
        self
    }
}

pub const BOOK_SIZES: std::ops::RangeInclusive<u8> = 12..=32;

/// The colours a book is read in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BookColours {
    #[default]
    Theme,
    Paper,
    Sepia,
    Night,
}

impl BookColours {
    pub const ALL: [Self; 4] = [Self::Theme, Self::Paper, Self::Sepia, Self::Night];

    pub fn name(self) -> &'static str {
        match self {
            Self::Theme => "as in the theme",
            Self::Paper => "paper",
            Self::Sepia => "sepia",
            Self::Night => "night",
        }
    }

    /// Background and text, 0xRRGGBB; `None`: the theme's own.
    pub fn pair(self) -> Option<(u32, u32)> {
        match self {
            Self::Theme => None,
            Self::Paper => Some((0xfbfaf5, 0x1f1f1f)),
            Self::Sepia => Some((0xf4ecd8, 0x433422)),
            Self::Night => Some((0x121212, 0xc8c8c8)),
        }
    }

    /// ADR-104: for a footnote's mark and a bookmark; `None`: the theme's.
    pub fn accent(self) -> Option<u32> {
        match self {
            Self::Theme => None,
            Self::Paper => Some(0x1a5fb4),
            Self::Sepia => Some(0x8a3b12),
            Self::Night => Some(0x8ab4f8),
        }
    }

    pub fn next(self) -> Self {
        let at = Self::ALL.iter().position(|c| *c == self).unwrap_or(0);
        Self::ALL[(at + 1) % Self::ALL.len()]
    }
}

/// ADR-104: three steps, for the space between lines and the margins.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BookStep {
    Small,
    #[default]
    Normal,
    Large,
}

impl BookStep {
    pub const ALL: [Self; 3] = [Self::Small, Self::Normal, Self::Large];

    pub fn name(self) -> &'static str {
        self.pick(["small", "normal", "large"])
    }

    pub fn pick<T>(self, [small, normal, large]: [T; 3]) -> T {
        match self {
            Self::Small => small,
            Self::Normal => normal,
            Self::Large => large,
        }
    }

    pub fn next(self) -> Self {
        self.pick([Self::Normal, Self::Large, Self::Small])
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BookFont {
    #[default]
    Sans,
    Serif,
    Mono,
}

impl BookFont {
    pub const ALL: [Self; 3] = [Self::Sans, Self::Serif, Self::Mono];

    pub fn name(self) -> &'static str {
        match self {
            Self::Sans => "sans",
            Self::Serif => "serif",
            Self::Mono => "mono",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Sans => Self::Serif,
            Self::Serif => Self::Mono,
            Self::Mono => Self::Sans,
        }
    }
}

/// ADR-104: how a page looks besides its size and colours; this device's own.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BookStyle {
    pub spacing: BookStep,
    pub margins: BookStep,
    pub justified: bool,
    pub font: BookFont,
}

impl BookStyle {
    /// The height of a line, in sizes of its text.
    pub fn line(self) -> f32 {
        self.spacing.pick([1.25, 1.45, 1.75])
    }
}

/// ADR-104: the order of the list of books.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BookOrder {
    /// Opened last first.
    #[default]
    Recent,
    Title,
    Author,
}

impl BookOrder {
    pub const ALL: [Self; 3] = [Self::Recent, Self::Title, Self::Author];

    pub fn name(self) -> &'static str {
        match self {
            Self::Recent => "recent",
            Self::Title => "title",
            Self::Author => "author",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Recent => Self::Title,
            Self::Title => Self::Author,
            Self::Author => Self::Recent,
        }
    }

    fn sort(self, books: &mut [&BookInfo]) {
        let low = |s: &str| s.to_lowercase();
        match self {
            Self::Recent => books.sort_by_key(|b| std::cmp::Reverse(b.opened)),
            Self::Title => books.sort_by_cached_key(|b| (low(&b.title), low(&b.author))),
            // Those without one come last.
            Self::Author => {
                books.sort_by_cached_key(|b| (b.author.is_empty(), low(&b.author), low(&b.title)))
            }
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Index {
    books: Vec<BookInfo>,
    #[serde(default)]
    colours: BookColours,
    /// 0: not chosen.
    #[serde(default)]
    size: u8,
    #[serde(default)]
    style: BookStyle,
    #[serde(default)]
    order: BookOrder,
    /// ADR-103: books sync with our other devices, those that do so too.
    #[serde(default)]
    sync: bool,
    #[serde(default)]
    peers: Vec<sync::Peer>,
    /// Books that are only on other devices; there is no file here.
    #[serde(default)]
    elsewhere: Vec<BookInfo>,
    /// Removed from every device, and when, in milliseconds.
    #[serde(default)]
    gone: Vec<(BookId, u64)>,
    /// ADR-104: of those, the ones another copy took over from, and which.
    #[serde(default)]
    replaced: Vec<(BookId, BookId)>,
    /// Removed from this device only, and when: a device that was out of
    /// reach hears it later.
    #[serde(default)]
    left: Vec<(BookId, u64)>,
    /// The book on its way here from another device.
    #[serde(default)]
    getting: Option<transfer::Getting>,
}

impl Index {
    /// Later than every other, whatever the clock did.
    fn opened_now(&self) -> u64 {
        let last = self.books.iter().map(|b| b.opened).max().unwrap_or(0);
        sync::millis().max(last.saturating_add(1))
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Contents {
    chapters: Vec<(String, Piece)>,
    /// `None`: a picture that cannot be shown.
    pictures: Vec<Option<Piece>>,
    /// ADR-104. Books of 0.100.1 and before have none of these.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    notes: Vec<Note>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    lang: String,
    /// Characters of text in each chapter.
    #[serde(default)]
    chars: Vec<u32>,
}

/// ADR-104: characters on a page of the book, the same on every screen.
pub const BOOK_PAGE: u64 = 1_800;
/// What a search in a book finds, and the most of a query it looks at.
pub const MAX_FOUND: usize = 500;
const MAX_QUERY: usize = 200;
/// A note is shown up to the paragraph that goes over this many bytes; the
/// rest is in its chapter.
const MAX_NOTE: usize = MAX_PARAGRAPH;

/// A place where a book has the words looked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub place: Place,
    /// The first character in that paragraph, and how many.
    pub at: u32,
    pub len: u32,
    /// The words around, and where in them the found ones begin.
    pub around: String,
    pub begins: u32,
}

/// As letters are compared: one for one, so that places stay.
fn fold(c: char) -> char {
    match c.to_lowercase().next().unwrap_or(c) {
        'ё' => 'е',
        '\u{a0}' => ' ',
        c => c,
    }
}

fn aad(id: &BookId, record: u32) -> Vec<u8> {
    [b"book".as_slice(), id, &record.to_le_bytes()].concat()
}

fn file_name(id: &BookId) -> String {
    id.iter().map(|b| format!("{b:02x}")).collect()
}

/// A file that goes unless it is kept.
struct NewFile(Option<PathBuf>);

impl Drop for NewFile {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Writes a parsed book away from the engine; dropped, the file is gone.
pub struct BookWriter {
    // Closed before `made` removes it.
    file: File,
    made: NewFile,
    key: FileKey,
    id: BookId,
    part: Zeroizing<Vec<u8>>,
    records: u32,
    at: u64,
    pictures: Vec<Option<Piece>>,
    picture_bytes: u64,
}

/// A book in its file, for `Engine::add_book`.
pub struct WrittenBook {
    made: NewFile,
    info: BookInfo,
}

fn cannot_keep(e: impl std::fmt::Display) -> String {
    format!("the book could not be kept: {e}")
}

impl BookWriter {
    /// The book's next picture, from `picture::reencode` or
    /// `prepare_ai_pixels`; `None`: it cannot be shown.
    pub fn picture(&mut self, bytes: Option<&[u8]>) -> Result<(), String> {
        let piece = match bytes {
            None => None,
            Some(bytes) => {
                self.picture_bytes += bytes.len() as u64;
                if self.picture_bytes > MAX_PICTURE_BYTES {
                    return Err(TOO_LARGE.into());
                }
                Some(self.put(bytes)?)
            }
        };
        self.pictures.push(piece);
        Ok(())
    }

    /// After all pictures: the text, and the file is whole.
    pub fn finish(mut self, book: &Book) -> Result<WrittenBook, String> {
        let mut contents = Contents {
            chapters: Vec::with_capacity(book.chapters.len()),
            pictures: std::mem::take(&mut self.pictures),
            notes: book.notes.clone(),
            lang: book.lang.clone(),
            chars: book.chapters.iter().map(Chapter::chars).collect(),
        };
        for c in &book.chapters {
            let json = Zeroizing::new(serde_json::to_vec(c).map_err(cannot_keep)?);
            contents.chapters.push((c.title.clone(), self.put(&json)?));
        }
        let json = Zeroizing::new(serde_json::to_vec(&contents).map_err(cannot_keep)?);
        let contents = self.put(&json)?;
        if !self.part.is_empty() {
            self.part.resize(PART, 0);
            self.seal()?;
        }
        self.file.sync_all().map_err(cannot_keep)?;
        let title = match book.title.is_empty() {
            true => "Untitled".into(),
            false => book.title.clone(),
        };
        let author = book.author.clone();
        Ok(WrittenBook {
            info: BookInfo::new(self.id, title, author, self.records, contents),
            made: self.made,
        })
    }

    fn put(&mut self, mut bytes: &[u8]) -> Result<Piece, String> {
        let len = u32::try_from(bytes.len()).map_err(|_| TOO_LARGE)?;
        let piece = Piece(self.at, len);
        self.at += u64::from(len);
        while !bytes.is_empty() {
            let (now, later) = bytes.split_at(bytes.len().min(PART - self.part.len()));
            self.part.extend_from_slice(now);
            bytes = later;
            if self.part.len() == PART {
                self.seal()?;
            }
        }
        Ok(piece)
    }

    fn seal(&mut self) -> Result<(), String> {
        let record = seal_record(&self.key, &aad(&self.id, self.records), &self.part)
            .map_err(cannot_keep)?;
        self.file.write_all(&record).map_err(cannot_keep)?;
        self.records += 1;
        self.part.clear();
        Ok(())
    }
}

/// A panic there ends the book, not the app.
pub const BOOK_THREAD: &str = "book";

/// A book on its way to the shelf, on a thread of its own. Dropped, it stops,
/// and what was written goes.
pub struct AddingBook {
    cancel: Arc<AtomicBool>,
    percent: Arc<AtomicU32>,
    done: mpsc::Receiver<Result<WrittenBook, String>>,
}

impl AddingBook {
    /// `read` brings the book's file, `own` makes our copy of a picture:
    /// `picture::reencode`, or Android's sandbox. Both on that thread.
    pub fn start(
        writer: BookWriter,
        read: impl FnOnce() -> Result<Zeroizing<Vec<u8>>, String> + Send + 'static,
        own: impl Fn(&[u8]) -> Result<AiImage, String> + Send + 'static,
    ) -> Self {
        Self::run(writer, move |mut writer, stop, step| {
            let parsed = crate::books::read(&read()?, stop)?;
            let all = parsed.pictures.len().max(1);
            for (n, picture) in parsed.pictures.into_iter().enumerate() {
                if stop.load(Ordering::Relaxed) {
                    return Err(CANNOT.into());
                }
                step.store((n * 100 / all) as u32, Ordering::Relaxed);
                let made = picture.and_then(|p| own(&p).ok());
                writer.picture(made.as_ref().map(|p| p.bytes.as_slice()))?;
            }
            writer.finish(&parsed.book)
        })
    }

    fn run(
        writer: BookWriter,
        work: impl FnOnce(BookWriter, &AtomicBool, &AtomicU32) -> Result<WrittenBook, String>
        + Send
        + 'static,
    ) -> Self {
        let (send, done) = mpsc::channel();
        let (cancel, percent) = (Arc::<AtomicBool>::default(), Arc::<AtomicU32>::default());
        let (stop, step) = (cancel.clone(), percent.clone());
        let worker = std::thread::Builder::new().name(BOOK_THREAD.into());
        let started = worker.spawn(move || {
            let _ = send.send(work(writer, &stop, &step));
        });
        // Not started: `finished` finds the channel closed.
        drop(started);
        Self {
            cancel,
            percent,
            done,
        }
    }

    pub fn percent(&self) -> u32 {
        self.percent.load(Ordering::Relaxed)
    }

    /// For `Engine::add_book`, once it is ready.
    pub fn finished(&self) -> Option<Result<WrittenBook, String>> {
        match self.done.try_recv() {
            Ok(done) => Some(done),
            Err(mpsc::TryRecvError::Empty) => None,
            // It panicked.
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(CANNOT.into())),
        }
    }
}

impl Drop for AddingBook {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// An open book: reads chapters and pictures away from the engine.
pub struct BookReader {
    file: File,
    key: FileKey,
    id: BookId,
    records: u32,
    /// What each of them holds.
    part: usize,
    contents: Contents,
}

impl BookReader {
    pub fn chapter_titles(&self) -> impl ExactSizeIterator<Item = &str> {
        self.contents.chapters.iter().map(|(t, _)| t.as_str())
    }

    fn open(
        dir: &Path,
        key: FileKey,
        id: BookId,
        records: u32,
        contents: Piece,
    ) -> Result<Self, String> {
        let path = dir.join(file_name(&id));
        let mut reader = Self {
            file: File::open(path).map_err(|e| format!("cannot read this book: {e}"))?,
            key,
            id,
            records,
            part: PART,
            contents: Contents::default(),
        };
        let json = reader.get(contents)?;
        reader.contents = serde_json::from_slice(&json).map_err(|_| DAMAGED)?;
        let chapters = reader.contents.chapters.len();
        if reader.contents.chars.len() != chapters {
            // shortcut: counted at each opening, about 0.1 s for the longest
            // book; keep the count in the list if old books open slowly.
            reader.contents.chars = (0..chapters as u32)
                .map(|n| Ok(reader.chapter(n)?.chars()))
                .collect::<Result<_, String>>()?;
        }
        Ok(reader)
    }

    pub fn chapter(&mut self, n: u32) -> Result<Chapter, String> {
        let &(_, piece) = self.contents.chapters.get(n as usize).ok_or(DAMAGED)?;
        serde_json::from_slice(&self.get(piece)?).map_err(|_| DAMAGED.into())
    }

    /// How much of the book is before `place`, by the length of its text;
    /// `paragraphs`: in that chapter. 100 only when the end is in view.
    pub fn percent(&self, place: Place, paragraphs: usize, end: bool) -> u8 {
        let chapters = &self.contents.chapters;
        let at = place.chapter as usize;
        if end && at + 1 >= chapters.len() {
            return 100;
        }
        let size = |(_, Piece(_, len)): &(String, Piece)| u64::from(*len);
        let all: u64 = chapters.iter().map(size).sum();
        let before: u64 = chapters.iter().take(at).map(size).sum();
        let of = paragraphs.max(1) as u64;
        let here = chapters.get(at).map_or(0, size) * u64::from(place.paragraph).min(of) / of;
        ((before + here) * 100 / all.max(1)).min(99) as u8
    }

    pub fn lang(&self) -> &str {
        &self.contents.lang
    }

    /// Where footnote `n` is.
    pub fn note_at(&self, n: u32) -> Result<Note, String> {
        let note = self.contents.notes.get(n as usize);
        note.copied().ok_or_else(|| DAMAGED.into())
    }

    /// Footnote `n`: where it is, and its text.
    pub fn note(&mut self, n: u32) -> Result<(Place, Vec<Paragraph>), String> {
        let Note(chapter, paragraph, count) = self.note_at(n)?;
        let mut room = MAX_NOTE;
        let all = self.chapter(chapter)?.paragraphs.into_iter();
        let mut text: Vec<_> = (all.skip(paragraph as usize).take(count as usize))
            .take_while(|p| {
                let left = room.checked_sub(p.plain().len());
                room = left.unwrap_or(0);
                left.is_some()
            })
            .collect();
        // No empty line at the end.
        while text.last().is_some_and(|p| *p == Paragraph::EMPTY) {
            text.pop();
        }
        match text.is_empty() {
            true => Err(DAMAGED.into()),
            false => Ok((Place { chapter, paragraph }, text)),
        }
    }

    /// Pages of the book: `BOOK_PAGE` characters each, whatever the screen.
    pub fn pages(&self) -> u32 {
        let all: u64 = self.contents.chars.iter().map(|n| u64::from(*n)).sum();
        u32::try_from(all.div_ceil(BOOK_PAGE).max(1)).unwrap_or(u32::MAX)
    }

    /// The pages of the book, from 1, that screens ending at these characters
    /// of chapter `n` show: each a paragraph, and how far in it.
    pub fn page_numbers(
        &self,
        n: u32,
        chapter: &Chapter,
        ends: impl IntoIterator<Item = (u32, u32)>,
    ) -> Vec<u32> {
        let before = self.contents.chars.iter().take(n as usize);
        let mut before: u64 = before.map(|n| u64::from(*n)).sum();
        // Characters before each paragraph, and before the end.
        let mut starts = vec![before];
        starts.extend(chapter.paragraphs.iter().map(|p| {
            before += p.chars() as u64;
            before
        }));
        let (last, pages) = (starts.len() - 1, self.pages());
        let page = |(paragraph, into): (u32, u32)| {
            let at = starts[last.min(paragraph as usize)] + u64::from(into);
            let page = at.div_ceil(BOOK_PAGE).max(1);
            u32::try_from(page).unwrap_or(u32::MAX).min(pages)
        };
        ends.into_iter().map(page).collect()
    }

    /// The first character of page `page` of the book: its paragraph, and how
    /// far in it. Page 1 is the very beginning, pictures too.
    pub fn page_start(&mut self, page: u32) -> Result<(Place, u32), String> {
        let mut left = u64::from(page.clamp(1, self.pages()) - 1) * BOOK_PAGE;
        if left == 0 {
            return Ok(Default::default());
        }
        for chapter in 0..self.contents.chars.len() {
            let len = u64::from(self.contents.chars[chapter]);
            if left >= len {
                left -= len;
                continue;
            }
            let chapter = chapter as u32;
            for (n, p) in self.chapter(chapter)?.paragraphs.iter().enumerate() {
                let len = p.chars() as u64;
                if left < len {
                    let paragraph = n as u32;
                    return Ok((Place { chapter, paragraph }, left as u32));
                }
                left -= len;
            }
        }
        Err(DAMAGED.into())
    }

    /// Every place with these words, whatever their case, up to `MAX_FOUND`.
    /// Slow in a long book: on a reader of its own, off the interface thread.
    pub fn search(&mut self, words: &str, stop: &AtomicBool) -> Result<Vec<Found>, String> {
        self.find(words, MAX_FOUND, stop)
    }

    fn find(&mut self, words: &str, max: usize, stop: &AtomicBool) -> Result<Vec<Found>, String> {
        let words: Vec<&str> = words.split_whitespace().collect();
        let words: String = (words.join(" ").chars().map(fold).take(MAX_QUERY)).collect();
        let len = words.chars().count();
        let mut found = Vec::new();
        if len == 0 {
            return Ok(found);
        }
        for chapter in 0..self.contents.chapters.len() as u32 {
            for (n, p) in self.chapter(chapter)?.paragraphs.iter().enumerate() {
                if stop.load(Ordering::Relaxed) {
                    return Err("stopped".into());
                }
                let text = p.plain();
                let folded: String = text.chars().map(fold).collect();
                let (mut bytes, mut at) = (0, 0);
                for (byte, _) in folded.match_indices(&words) {
                    at += folded[bytes..byte].chars().count();
                    bytes = byte;
                    let begins = at.min(40);
                    found.push(Found {
                        place: Place {
                            chapter,
                            paragraph: n as u32,
                        },
                        at: at as u32,
                        len: len as u32,
                        around: (text.chars().skip(at - begins).take(begins + len + 80)).collect(),
                        begins: begins as u32,
                    });
                    if found.len() >= max {
                        return Ok(found);
                    }
                }
            }
        }
        Ok(found)
    }

    /// Whether both have the same words and pictures in the same places.
    fn same(&mut self, other: &mut Self) -> Result<bool, String> {
        if self.contents.chars != other.contents.chars {
            return Ok(false);
        }
        // One picture may be in many places.
        let mut alike = HashSet::new();
        for n in 0..self.contents.chapters.len() as u32 {
            let (a, b) = (self.chapter(n)?.paragraphs, other.chapter(n)?.paragraphs);
            if a.len() != b.len() {
                return Ok(false);
            }
            for (a, b) in a.iter().zip(&b) {
                let same = match (a, b) {
                    (Paragraph::Text { .. }, Paragraph::Text { .. }) => a.plain() == b.plain(),
                    (Paragraph::Picture(None), Paragraph::Picture(None)) => true,
                    (Paragraph::Picture(Some(a)), Paragraph::Picture(Some(b))) => {
                        !alike.insert((*a, *b)) || self.picture(*a)? == other.picture(*b)?
                    }
                    _ => false,
                };
                if !same {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    /// A picture made by our own encoder; `None`: it cannot be shown.
    pub fn picture(&mut self, n: u32) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        let piece = *self.contents.pictures.get(n as usize).ok_or(DAMAGED)?;
        piece.map(|p| self.get(p)).transpose()
    }

    fn get(&mut self, Piece(at, len): Piece) -> Result<Zeroizing<Vec<u8>>, String> {
        let part = self.part as u64;
        let record = self.part + RECORD_OVERHEAD;
        let end = at.checked_add(len.into()).ok_or(DAMAGED)?;
        if end > u64::from(self.records) * part {
            return Err(DAMAGED.into());
        }
        let mut out = Zeroizing::new(Vec::with_capacity(len as usize));
        let mut sealed = vec![0; record];
        let mut at = at;
        while at < end {
            let n = at / part;
            let broken = |_| DAMAGED.to_string();
            self.file
                .seek(SeekFrom::Start(n * record as u64))
                .map_err(broken)?;
            self.file.read_exact(&mut sealed).map_err(broken)?;
            let open =
                open_record(&self.key, &aad(&self.id, n as u32), &sealed).map_err(|_| DAMAGED)?;
            let to = (end - n * part).min(part) as usize;
            out.extend_from_slice(open.get((at % part) as usize..to).ok_or(DAMAGED)?);
            at = (n + 1) * part;
        }
        Ok(out)
    }
}

impl Engine {
    fn shelf(&mut self) -> Result<&mut Index, String> {
        if self.gone {
            return Err("this account is closing".into());
        }
        if self.shelf.is_none() {
            let dir = data::books_dir(&self.path);
            let new = data::new_books_dir(&self.path);
            if new.exists() {
                // A restore made it. If it broke off before its state was in
                // place, this state's key does not open the list.
                let ours = read_index(&new, &self.key)?;
                let moved = match matches!(ours, Listed::Whole(_)) {
                    true => data::erase_dir(&dir).and_then(|()| std::fs::rename(&new, &dir)),
                    false => data::erase_dir(&new),
                };
                moved.map_err(|e| format!("cannot restore your books: {e}"))?;
            }
            let index = match read_index(&dir, &self.key)? {
                Listed::Whole(index) => *index,
                Listed::None => Index::default(),
                Listed::Damaged => return Err("the list of your books is damaged".into()),
            };
            // Left by a crash while a book was added or removed.
            let mut keep: BTreeSet<_> = index.books.iter().map(|b| file_name(&b.id)).collect();
            keep.insert("index".into());
            keep.extend(index.getting.iter().map(transfer::Getting::file));
            data::sweep(&dir, &keep);
            self.shelf = Some(index);
        }
        self.shelf.as_mut().ok_or_else(|| CANNOT.into())
    }

    /// Changes the list; if it cannot be saved, nothing has changed.
    fn change_shelf<T>(
        &mut self,
        change: impl FnOnce(&mut Index) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut index = self.shelf()?.clone();
        let out = change(&mut index)?;
        save_index(&data::books_dir(&self.path), &self.key, &index)?;
        self.shelf = Some(index);
        Ok(out)
    }

    pub fn books(&mut self) -> Result<&[BookInfo], String> {
        Ok(&self.shelf()?.books)
    }

    /// Switches the section and saves that. Books that came back from a
    /// backup turn it on without asking.
    pub fn set_books(&mut self, on: bool) -> Result<(), String> {
        // Settings written after a wipe would tell of the app.
        if self.gone {
            return Err("this account is closing".into());
        }
        let path = crate::settings::path(&self.path);
        let mut settings = crate::settings::Settings::load(&path);
        settings.books = on;
        (settings.save(&path)).map_err(|e| format!("cannot save settings: {e}"))?;
        self.books_on = on;
        Ok(())
    }

    /// The list as `books` last read it, for drawing.
    pub fn books_here(&self) -> &[BookInfo] {
        self.shelf.as_ref().map_or(&[], |index| &index.books)
    }

    pub fn book_colours(&self) -> BookColours {
        (self.shelf.as_ref()).map_or_else(Default::default, |index| index.colours)
    }

    /// The size of a book's text, in points.
    pub fn book_size(&self) -> u8 {
        match self.shelf.as_ref().map_or(0, |index| index.size) {
            0 => 18,
            size => size.clamp(*BOOK_SIZES.start(), *BOOK_SIZES.end()),
        }
    }

    pub fn set_book_size(&mut self, size: u8) -> Result<(), String> {
        self.change_shelf(|index| {
            index.size = size;
            Ok(())
        })
    }

    pub fn set_book_colours(&mut self, colours: BookColours) -> Result<(), String> {
        self.change_shelf(|index| {
            index.colours = colours;
            Ok(())
        })
    }

    pub fn book_style(&self) -> BookStyle {
        (self.shelf.as_ref()).map_or_else(Default::default, |index| index.style)
    }

    pub fn set_book_style(&mut self, style: BookStyle) -> Result<(), String> {
        self.change_shelf(|index| {
            index.style = style;
            Ok(())
        })
    }

    pub fn book_order(&self) -> BookOrder {
        (self.shelf.as_ref()).map_or_else(Default::default, |index| index.order)
    }

    pub fn set_book_order(&mut self, order: BookOrder) -> Result<(), String> {
        self.change_shelf(|index| {
            index.order = order;
            Ok(())
        })
    }

    /// In the order chosen: the books that are here, then those only on our
    /// other devices.
    pub fn books_listed(&self) -> Vec<&BookInfo> {
        let order = self.book_order();
        let mut all: Vec<_> = self.books_here().iter().collect();
        order.sort(&mut all);
        let mut elsewhere: Vec<_> = self.books_elsewhere().iter().collect();
        order.sort(&mut elsewhere);
        all.extend(elsewhere);
        all
    }

    /// The person opened it: first in the list. If that cannot be saved, the
    /// book is read all the same.
    pub fn book_opened(&mut self, id: &BookId) {
        let _ = self.change_shelf(|index| {
            let now = index.opened_now();
            find(index, id)?.opened = now;
            Ok(())
        });
    }

    /// About how much the books add to a backup, in bytes.
    pub fn books_size(&mut self) -> Result<u64, String> {
        let records = |b: &BookInfo| u64::from(b.records) * RECORD as u64;
        Ok(self.shelf()?.books.iter().map(records).sum())
    }

    /// Where a book parsed by `books::read` is written.
    pub fn begin_book(&mut self) -> Result<BookWriter, String> {
        if !self.books_on {
            return Err("Books is off".into());
        }
        room(self.shelf()?, 0)?;
        self.book_writer(new_id()?)
    }

    /// Into a file of another name: one that was stopped may still be there.
    fn book_writer(&self, id: BookId) -> Result<BookWriter, String> {
        let dir = data::books_dir(&self.path);
        data::private_dir(&dir).map_err(cannot_keep)?;
        let path = dir.join(file_name(&new_id()?));
        let file = data::open_new(&path).map_err(cannot_keep)?;
        Ok(BookWriter {
            file,
            made: NewFile(Some(path)),
            key: self.key.clone(),
            id,
            part: Zeroizing::new(Vec::with_capacity(PART)),
            records: 0,
            at: 0,
            pictures: Vec::new(),
            picture_bytes: 0,
        })
    }

    pub fn add_book(&mut self, mut book: WrittenBook) -> Result<BookId, String> {
        let info = book.info.clone();
        let id = info.id;
        // All books may have been erased while this one was written.
        let Some(made) = book.made.0.as_ref().filter(|p| p.exists()) else {
            return Err("the books were erased: add this one again".into());
        };
        // Under its own name before the list names it. Not in the list after
        // all: it goes, as `made` would.
        let path = data::books_dir(&self.path).join(file_name(&id));
        std::fs::rename(made, &path).map_err(cannot_keep)?;
        book.made.0 = Some(path);
        let came = self.change_shelf(|index| {
            let came = index.getting.take_if(|g| g.id == id).is_some();
            room(index, info.records)?;
            // From another device: its place and bookmarks are here already.
            let known = index.elsewhere.iter().position(|b| b.id == id);
            let opened = index.opened_now();
            let listed = match known.map(|n| index.elsewhere.remove(n)) {
                Some(known) => BookInfo {
                    records: info.records,
                    contents: info.contents,
                    ..known
                },
                None => info,
            };
            index.books.push(BookInfo { opened, ..listed });
            index.left.retain(|(left, _)| *left != id);
            Ok(came)
        })?;
        book.made.0 = None;
        if came {
            self.book_came();
        }
        self.book_added(&id);
        Ok(id)
    }

    pub fn open_book(&mut self, id: &BookId) -> Result<BookReader, String> {
        let info = find(self.shelf()?, id)?;
        let (records, contents) = (info.records, info.contents);
        let dir = data::books_dir(&self.path);
        let reader = BookReader::open(&dir, self.key.clone(), *id, records, contents)?;
        // ADR-103: a place from another device may be past the end.
        let book = find(self.shelf()?, id)?;
        if book.place.chapter as usize >= reader.contents.chapters.len() {
            book.place = Place::default();
        }
        Ok(reader)
    }

    /// ADR-104: another book here with the title and the author of `id`.
    pub fn book_twin(&self, id: &BookId) -> Option<BookId> {
        let all = self.books_here();
        let new = all.iter().find(|b| b.id == *id)?;
        let twin = |b: &&BookInfo| b.id != *id && b.title == new.title && b.author == new.author;
        all.iter().find(twin).map(|b| b.id)
    }

    /// `new` takes the place and the bookmarks of `old`, which goes, with the
    /// sync on from all our devices. `false`: they differ, both stay.
    pub fn replace_book(&mut self, old: &BookId, new: &BookId) -> Result<bool, String> {
        let mut books = (self.open_book(old)?, self.open_book(new)?);
        if old == new || !books.0.same(&mut books.1)? {
            return Ok(false);
        }
        self.change_shelf(|index| {
            find(index, old)?;
            find(index, new)?;
            match index.sync {
                true => drop(
                    index
                        .replace(*old, *new)
                        .ok_or("cannot replace this book")?,
                ),
                false => {
                    index.hand_over(old, new);
                    index.remove_here(old);
                }
            }
            Ok(())
        })?;
        self.settle_book();
        self.book_replaced(old, new);
        self.erase_book_file(old)?;
        Ok(true)
    }

    pub fn remove_book(&mut self, id: &BookId) -> Result<(), String> {
        self.change_shelf(|index| {
            find(index, id)?;
            index.remove_here(id);
            Ok(())
        })?;
        self.book_not_here(id);
        self.erase_book_file(id)
    }

    fn erase_book_file(&self, id: &BookId) -> Result<(), String> {
        data::shred(&data::books_dir(&self.path).join(file_name(id)))
            .map_err(|e| format!("the book is off the list, but its file stays: {e}"))
    }

    /// The last step of a backup: says what is not in it.
    pub fn finish_backup(&mut self, written: WrittenBackup) -> Result<(), String> {
        // Erased while it was written: the wipe has not seen this file.
        if self.gone {
            let _ = data::shred(&written.to);
            return Err("this account is closing".into());
        }
        if let Some(note) = written.note {
            self.happened.push(Happened::Notice(note));
        }
        Ok(())
    }

    /// From this device only: our others keep theirs.
    pub fn erase_books(&mut self) -> Result<(), String> {
        // A damaged list must not stand in the way.
        let _ = self.set_books_sync(false);
        self.shelf = None;
        self.books_moving = Moving::default();
        data::erase_books(&self.path).map_err(|e| format!("cannot erase the books: {e}"))
    }

    pub fn set_place(&mut self, id: &BookId, place: Place) -> Result<(), String> {
        if find(self.shelf()?, id)?.place == place {
            return Ok(());
        }
        let me = self.me();
        let sync = self.change_shelf(|index| {
            let sync = index.sync;
            let book = find(index, id)?;
            book.place_it(place, me);
            book.owed = sync;
            Ok(sync)
        })?;
        if sync {
            self.book_moved();
        }
        Ok(())
    }

    /// Adds a bookmark, or takes the one there away. `true`: added.
    pub fn switch_bookmark(
        &mut self,
        id: &BookId,
        place: Place,
        words: &str,
    ) -> Result<bool, String> {
        let me = self.me();
        let mark = self.change_shelf(|index| {
            let book = find(index, id)?;
            let there = book.bookmarks.iter().any(|m| m.place == place);
            if !there && book.bookmarks.len() >= MAX_BOOKMARKS {
                return Err(format!("at most {MAX_BOOKMARKS} bookmarks in a book"));
            }
            let words = (!there).then(|| clean(words).chars().take(MAX_TITLE).collect());
            Ok(book.mark(place, words, me))
        })?;
        let added = mark.words.is_some();
        self.book_marked(mark);
        Ok(added)
    }
}

enum Listed {
    Whole(Box<Index>),
    Damaged,
    None,
}

/// An error: it cannot be read now, and nothing may be erased for that.
fn read_index(dir: &Path, key: &FileKey) -> Result<Listed, String> {
    match std::fs::read(dir.join("index")) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Listed::None),
        Err(e) => Err(format!("cannot read your books: {e}")),
        Ok(sealed) => Ok(open_record(key, INDEX_AAD, &sealed)
            .ok()
            .and_then(|json| serde_json::from_slice(&json).ok())
            .map_or(Listed::Damaged, Listed::Whole)),
    }
}

fn save_index(dir: &Path, key: &FileKey, index: &Index) -> Result<(), String> {
    let json = Zeroizing::new(serde_json::to_vec(index).map_err(cannot_save)?);
    let sealed = seal_record(key, INDEX_AAD, &json).map_err(cannot_save)?;
    // The inner result: it is in place, and only a power cut could undo it.
    let _ =
        data::write_landed(&dir.join("index"), |f| f.write_all(&sealed)).map_err(cannot_save)?;
    Ok(())
}

pub(super) const NO_BACKUP: &str = "not a termchat.app backup";
/// The most a backup's main part takes: it is read into memory, unlike books.
pub(super) const MAX_MAIN: usize = 64 << 20;

/// The main part of a backup, and the file, which goes on with the books.
pub(super) fn read_main(backup: &Path) -> Result<(Vec<u8>, File), String> {
    let cannot = |e| format!("cannot read backup: {e}");
    let mut file = File::open(backup).map_err(cannot)?;
    let mut main = Vec::new();
    let mut read = |n: usize, main: &mut Vec<u8>| {
        let more = (&mut file).take((n - main.len()) as u64).read_to_end(main);
        more.map(drop).map_err(cannot)
    };
    read(BACKUP_HEAD, &mut main)?;
    let end = backup_main(&main).map_err(|_| NO_BACKUP)?;
    if end.is_none_or(|end| end <= MAX_MAIN) {
        read(end.unwrap_or(MAX_MAIN + 1), &mut main)?;
    }
    if end.unwrap_or(main.len()) > MAX_MAIN {
        return Err(format!("{NO_BACKUP}: too large"));
    }
    Ok((main, file))
}

/// The next record of a book, from under one key to under another; `None`:
/// it is damaged or not there.
fn reseal(from: &mut File, keys: (&FileKey, &FileKey), id: &BookId, n: u32) -> Option<Vec<u8>> {
    let mut sealed = vec![0; RECORD];
    from.read_exact(&mut sealed).ok()?;
    let open = open_record(keys.0, &aad(id, n), &sealed).ok()?;
    seal_record(keys.1, &aad(id, n), &open).ok()
}

/// The books of a backup, into the folder a new state takes them from.
/// Says how many were lost; that never stops the restore.
pub(super) fn restore_books(
    state: &Path,
    from: &mut File,
    keys: (&FileKey, &FileKey),
    books: Vec<BookInfo>,
) -> usize {
    let all = books.len();
    let dir = data::new_books_dir(state);
    let _ = data::erase_dir(&dir);
    let write = || -> Result<usize, String> {
        data::private_dir(&dir).map_err(cannot_keep)?;
        let mut index = Index::default();
        for info in books {
            room(&index, info.records)?;
            let path = dir.join(file_name(&info.id));
            let mut out = data::open_new(&path).map_err(cannot_keep)?;
            let mut whole = true;
            for n in 0..info.records {
                match reseal(from, keys, &info.id, n) {
                    Some(record) => out.write_all(&record).map_err(cannot_keep)?,
                    // The rest is read all the same: the next book is after it.
                    None => whole = false,
                }
            }
            if whole {
                out.sync_all().map_err(cannot_keep)?;
                index.books.push(info);
            } else {
                drop(out);
                std::fs::remove_file(&path).map_err(cannot_keep)?;
            }
        }
        save_index(&dir, keys.1, &index)?;
        Ok(index.books.len())
    };
    let kept = match all {
        0 => 0,
        // No room, say: the state needs what there is.
        _ => write().unwrap_or(0),
    };
    if kept == 0 {
        let _ = data::erase_dir(&dir);
    }
    all - kept
}

/// A backup about to be written, away from the engine.
pub struct BackupWriter {
    to: PathBuf,
    main: Vec<u8>,
    books: Vec<BookInfo>,
    dir: PathBuf,
    /// The state's and the backup's.
    keys: (FileKey, FileKey),
    note: Option<String>,
}

/// A backup in its file, for `Engine::finish_backup`.
pub struct WrittenBackup {
    to: PathBuf,
    note: Option<String>,
}

impl BackupWriter {
    pub(super) fn new(
        engine: &Engine,
        to: &Path,
        key: FileKey,
        main: Vec<u8>,
        books: Vec<BookInfo>,
        note: Option<String>,
    ) -> Self {
        Self {
            to: to.into(),
            main,
            books,
            dir: data::books_dir(&engine.path),
            keys: (engine.key.clone(), key),
            note,
        }
    }

    /// Slow with many books: not for the interface thread.
    pub fn write(self) -> Result<WrittenBackup, String> {
        let keys = (&self.keys.0, &self.keys.1);
        let mut lost = 0;
        let written = data::write_landed(&self.to, |out| {
            out.write_all(&self.main)?;
            for book in &self.books {
                let mut from = File::open(self.dir.join(file_name(&book.id))).ok();
                let mut whole = true;
                for n in 0..book.records {
                    let record = from.as_mut().and_then(|f| reseal(f, keys, &book.id, n));
                    whole &= record.is_some();
                    // Opens as damaged, and keeps the place of the next ones.
                    out.write_all(&record.unwrap_or_else(|| vec![0; RECORD]))?;
                }
                lost += usize::from(!whole);
            }
            Ok(())
        });
        written
            .and_then(|synced| synced)
            .map_err(|e| e.to_string())?;
        Ok(WrittenBackup {
            to: self.to,
            note: match lost {
                0 => self.note,
                n => Some(format!(
                    "Damaged, so not in this backup: {n} of {} books. \
                     Your identity and contacts are in it.",
                    self.books.len()
                )),
            },
        })
    }
}

fn cannot_save(e: impl std::fmt::Display) -> String {
    format!("the list of your books could not be saved: {e}")
}

fn find<'a>(index: &'a mut Index, id: &BookId) -> Result<&'a mut BookInfo, String> {
    let mut all = index.books.iter_mut();
    all.find(|b| b.id == *id).ok_or_else(|| NO_BOOK.into())
}

fn new_id() -> Result<BookId, String> {
    let mut id = BookId::default();
    getrandom::fill(&mut id).map_err(cannot_keep)?;
    Ok(id)
}

/// The book on its way here has its room, too.
fn room(index: &Index, records: u32) -> Result<(), String> {
    let coming = index.getting.iter();
    if index.books.len() + coming.len() >= MAX_BOOKS {
        return Err(format!("at most {MAX_BOOKS} books: remove one first"));
    }
    let here = index.books.iter().map(|b| b.records);
    let coming = index.getting.iter().map(transfer::Getting::records);
    let used: u64 = here.chain(coming).map(u64::from).sum();
    if (used + u64::from(records)) * PART as u64 > MAX_SHELF {
        return Err("your books take up to 256 MiB together: remove one first".into());
    }
    Ok(())
}

#[cfg(test)]
#[path = "shelf_tests.rs"]
mod tests;
