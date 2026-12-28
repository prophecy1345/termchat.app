//! ADR-102: a book someone added, parsed once into plain paragraphs. The file
//! comes from anywhere: everything here is bounded, and nothing of it is kept
//! but text and the pictures it names.

#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use quick_xml::Reader;
use quick_xml::escape::{resolve_predefined_entity, resolve_xml_entity, unescape};
use quick_xml::events::{BytesStart, Event};
use serde::{Deserialize, Serialize};
use termchat_proto::is_unsafe_char;

#[path = "epub.rs"]
mod epub;

/// The document limit (ADR-043).
pub const MAX_FILE: usize = termchat_proto::MAX_LARGE_FILE_BYTES as usize;
pub const MAX_TEXT: usize = 16 << 20;
pub const MAX_CHAPTERS: usize = 5_000;
pub const MAX_PARAGRAPH: usize = 64 << 10;
pub const MAX_PICTURES: usize = 1_000;
/// Paragraphs and spans together: each costs far more memory than the few
/// bytes of markup that make it.
pub const MAX_PIECES: usize = 300_000;
/// A chapter is opened whole, so a book without titles is cut here.
pub const MAX_CHAPTER: usize = 256 << 10;
/// Characters in a book's or a chapter's title, and in the authors.
pub const MAX_TITLE: usize = 200;
/// Footnotes in a book.
pub const MAX_NOTES: usize = 20_000;
/// Names of places, and links to them; of a longer name, or past that many,
/// there is no footnote. An EPUB puts the file's name before each.
const MAX_LINKS: usize = 100_000;
const MAX_NAME: usize = 200;
const MAX_DEPTH: usize = 64;
const MAX_BINARIES: usize = 10_000;

pub const CANNOT: &str = "this book cannot be opened";
pub const TOO_LARGE: &str = "this book is too large";
const ENCODING: &str =
    "this book's text encoding is not supported: only UTF-8 and windows-1251 are";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Text,
    Heading,
    Quote,
    Verse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub text: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bold: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub italic: bool,
    /// ADR-104: a footnote's mark: its number in the book's notes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<u32>,
}

/// ADR-104: where a footnote's text is: the chapter, the first paragraph, and
/// how many, at least one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Note(pub u32, pub u32, pub u32);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Paragraph {
    /// No spans: an empty line.
    Text { kind: Kind, spans: Vec<Span> },
    /// A number in the book's pictures; `None`: it is not in the file.
    Picture(Option<u32>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chapter {
    pub title: String,
    pub paragraphs: Vec<Paragraph>,
}

impl Paragraph {
    pub(crate) const EMPTY: Self = Self::Text {
        kind: Kind::Text,
        spans: Vec::new(),
    };

    /// Its words alone.
    pub fn plain(&self) -> String {
        match self {
            Self::Text { spans, .. } => spans.iter().map(|s| s.text.as_str()).collect(),
            Self::Picture(_) => String::new(),
        }
    }

    pub fn chars(&self) -> usize {
        match self {
            Self::Text { spans, .. } => spans.iter().map(|s| s.text.chars().count()).sum(),
            Self::Picture(_) => 0,
        }
    }

    /// Whether space follows it.
    pub fn spaced(&self) -> bool {
        match self {
            Self::Text { kind, spans } => *kind != Kind::Verse && !spans.is_empty(),
            Self::Picture(_) => true,
        }
    }
}

impl Chapter {
    /// Characters of text in it.
    pub(crate) fn chars(&self) -> u32 {
        let all: usize = self.paragraphs.iter().map(Paragraph::chars).sum();
        u32::try_from(all).unwrap_or(u32::MAX)
    }

    /// The first words from paragraph `n` on, or the title: a bookmark's name.
    pub fn words(&self, n: usize) -> String {
        let mut texts = self.paragraphs.iter().skip(n).map(Paragraph::plain);
        (texts.find(|t: &String| !t.trim().is_empty())).unwrap_or_else(|| self.title.clone())
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Book {
    pub title: String,
    pub author: String,
    pub chapters: Vec<Chapter>,
    pub notes: Vec<Note>,
    /// As the book names it, `ru` or `en-GB`; empty: it does not.
    pub lang: String,
}

/// A parsed book and the pictures it shows, still as they came: they go
/// through `picture::reencode` (Android: the sandbox) before they are kept.
/// `None`: not a picture we decode.
#[derive(Default)]
pub struct Parsed {
    pub book: Book,
    pub pictures: Vec<Option<Vec<u8>>>,
}

/// Whether the first bytes look like a book. Parses nothing. An archive may
/// start with any file, so there the name counts too.
pub fn is_book(name: &str, bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(1024)];
    let has = |what: &[u8]| head.windows(what.len()).any(|w| w == what);
    match epub::first_name(head) {
        Some(b"mimetype") => has(b"application/epub+zip"),
        Some(first) => {
            let name = name.to_ascii_lowercase();
            first.starts_with(b"META-INF/")
                || first.to_ascii_lowercase().ends_with(b".fb2")
                || name.ends_with(".epub")
                || name.ends_with(".fb2.zip")
        }
        None => has(b"<FictionBook"),
    }
}

/// Parses a book. Slow: not for the interface thread. `cancel` stops it.
pub fn read(bytes: &[u8], cancel: &AtomicBool) -> Result<Parsed, String> {
    if bytes.len() > MAX_FILE {
        return Err(TOO_LARGE.into());
    }
    catch_unwind(AssertUnwindSafe(|| match epub::first_name(bytes) {
        Some(_) => epub::read(bytes, cancel),
        None => fb2(bytes, cancel),
    }))
    .unwrap_or_else(|_| Err(CANNOT.into()))
}

fn fb2(bytes: &[u8], cancel: &AtomicBool) -> Result<Parsed, String> {
    Fb2::default().read(&decode(bytes)?, cancel)
}

/// The file as UTF-8. Many Russian FB2 files are in windows-1251.
fn decode(bytes: &[u8]) -> Result<Cow<'_, str>, String> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let head = &bytes[..bytes.len().min(200)];
    let head = String::from_utf8_lossy(head).to_ascii_lowercase();
    let name = head
        .strip_prefix("<?xml")
        .and_then(|h| h.split_once("?>"))
        .and_then(|(h, _)| h.split_once("encoding"))
        .and_then(|(_, h)| h.trim_start().strip_prefix('='))
        .and_then(|h| h.trim_start().split(['"', '\'']).nth(1));
    match name {
        None | Some("utf-8" | "utf8") => std::str::from_utf8(bytes)
            .map(Cow::Borrowed)
            .map_err(|_| ENCODING.into()),
        Some("windows-1251" | "cp1251") => {
            Ok(Cow::Owned(bytes.iter().map(|&b| cp1251(b)).collect()))
        }
        Some(_) => Err(ENCODING.into()),
    }
}

fn cp1251(b: u8) -> char {
    const HIGH: [char; 64] = [
        'Ђ', 'Ѓ', '‚', 'ѓ', '„', '…', '†', '‡', '€', '‰', 'Љ', '‹', 'Њ', 'Ќ', 'Ћ', 'Џ', //
        'ђ', '‘', '’', '“', '”', '•', '–', '—', '\u{fffd}', '™', 'љ', '›', 'њ', 'ќ', 'ћ',
        'џ', //
        '\u{a0}', 'Ў', 'ў', 'Ј', '¤', 'Ґ', '¦', '§', 'Ё', '©', 'Є', '«', '¬', '\u{ad}', '®',
        'Ї', //
        '°', '±', 'І', 'і', 'ґ', 'µ', '¶', '·', 'ё', '№', 'є', '»', 'ј', 'Ѕ', 'ѕ', 'ї',
    ];
    match b {
        0..=0x7f => b.into(),
        0x80..=0xbf => HIGH[usize::from(b - 0x80)],
        // А to я, in order.
        0xc0.. => char::from_u32(0x410 + u32::from(b - 0xc0)).unwrap_or('\u{fffd}'),
    }
}

/// Adds to a one-line text of at most `MAX_TITLE` characters.
fn add_short(to: &mut String, text: &str) {
    let mut room = MAX_TITLE.saturating_sub(to.chars().count());
    for c in text.chars() {
        let space = c.is_whitespace();
        if room == 0 {
            break;
        }
        if (space && (to.is_empty() || to.ends_with(' '))) || (!space && is_unsafe_char(c)) {
            continue;
        }
        to.push(if space { ' ' } else { c });
        room -= 1;
    }
}

/// ADR-103: the limits of `Pages`, for chapters another device of ours read.
#[derive(Default)]
pub(crate) struct Recheck {
    pictures: usize,
    notes: usize,
    chapters: usize,
    text: usize,
    pieces: usize,
}

impl Recheck {
    /// How many pictures and notes the book has.
    pub(crate) fn new(pictures: usize, notes: usize) -> Self {
        Self {
            pictures,
            notes,
            ..Self::default()
        }
    }

    /// Cleans the book's next chapter; an error: this is no book of ours.
    pub(crate) fn chapter(&mut self, c: &mut Chapter) -> Result<(), String> {
        let mut title = String::new();
        add_short(&mut title, &c.title);
        c.title = title;
        let mut size = 0;
        for p in &mut c.paragraphs {
            self.pieces += 1;
            match p {
                Paragraph::Picture(n) => {
                    *n = n.filter(|n| (*n as usize) < self.pictures);
                }
                Paragraph::Text { spans, .. } => {
                    self.pieces += spans.len();
                    let mut long = 0;
                    for s in spans.iter_mut() {
                        s.text.retain(|c| !is_unsafe_char(c));
                        long += s.text.len();
                        s.note = s.note.filter(|n| (*n as usize) < self.notes);
                    }
                    spans.retain(|s| !s.text.is_empty());
                    if long > MAX_PARAGRAPH {
                        return Err(TOO_LARGE.into());
                    }
                    size += long;
                }
            }
        }
        self.chapters += 1;
        self.text += size;
        // A chapter ends with the paragraph that goes over its limit.
        let over = self.chapters > MAX_CHAPTERS
            || self.pieces > MAX_PIECES
            || self.text > MAX_TEXT
            || size > MAX_CHAPTER + MAX_PARAGRAPH;
        match over {
            true => Err(TOO_LARGE.into()),
            false => Ok(()),
        }
    }
}

/// Whether each note leads to paragraphs that are there.
pub(crate) fn notes_lead(notes: &[Note], chapters: &[Chapter]) -> bool {
    notes.len() <= MAX_NOTES
        && notes.iter().all(|&Note(chapter, first, count)| {
            let there = (chapters.get(chapter as usize)).map_or(0, |c| c.paragraphs.len());
            count > 0 && u64::from(first) + u64::from(count) <= there as u64
        })
}

/// A language as a book names it: letters, digits and hyphens only.
pub(crate) fn language(s: &str) -> String {
    let plain = |c: &char| c.is_ascii_alphanumeric() || *c == '-';
    s.chars().filter(plain).take(16).collect()
}

/// A place in the book that has a name.
#[derive(Clone, Copy)]
struct Anchor {
    chapter: usize,
    first: usize,
    end: usize,
    /// Among an FB2 book's notes: those chapters go after all others.
    in_notes: bool,
}

/// ADR-104: links inside the book, until it is known which are footnotes.
#[derive(Default)]
struct Links {
    /// Names that links lead to, by number. A link the book itself calls a
    /// footnote has another number than a plain one to the same place.
    wanted: HashMap<(String, bool), u32>,
    /// By that number: it is one of the former.
    told: Vec<bool>,
    /// EPUB: a number or a sign may be a footnote though the book is silent.
    marks: bool,
    places: HashMap<String, usize>,
    anchors: Vec<Option<Anchor>>,
    /// Anchors of the paragraph that comes next.
    pending: Vec<usize>,
    in_notes: bool,
}

/// `[12]`, `*`: what stands for a footnote.
fn is_mark(text: &str) -> bool {
    let text = text.trim_matches(|c: char| c.is_whitespace() || "[](){}.".contains(c));
    let sign = |c: char| c.is_ascii_digit() || "*†‡§¹²³⁰⁴⁵⁶⁷⁸⁹".contains(c);
    (1..=4).contains(&text.chars().count()) && text.chars().all(sign)
}

impl Links {
    /// A link to the place named `to`, and its number.
    fn link(&mut self, to: String, told: bool) -> Option<u32> {
        let next = self.told.len();
        if to.len() > MAX_NAME {
            return None;
        }
        let to = (to, told);
        if let Some(&n) = self.wanted.get(&to) {
            return Some(n);
        }
        if next >= MAX_LINKS {
            return None;
        }
        self.told.push(told);
        self.wanted.insert(to, next as u32);
        Some(next as u32)
    }

    /// What follows has this name; the first of two keeps it.
    fn anchor(&mut self, name: String) -> Option<usize> {
        let n = self.anchors.len();
        if n >= MAX_LINKS || name.len() > MAX_NAME || self.places.contains_key(&name) {
            return None;
        }
        self.places.insert(name, n);
        self.anchors.push(None);
        self.pending.push(n);
        Some(n)
    }

    /// A paragraph was added: the last one of the last of `chapters`.
    /// An empty line has no name: what follows it does.
    fn added(&mut self, chapters: &[Chapter]) {
        if chapters.last().and_then(|c| c.paragraphs.last()) == Some(&Paragraph::EMPTY) {
            return;
        }
        for n in self.pending.drain(..) {
            let chapter = chapters.len().saturating_sub(1);
            let end = chapters.last().map_or(0, |c| c.paragraphs.len());
            self.anchors[n] = Some(Anchor {
                chapter,
                first: end.saturating_sub(1),
                end,
                in_notes: self.in_notes,
            });
        }
    }

    /// The element with this name is over; a note ends with its chapter. If
    /// nothing was in it, what follows is not its text.
    fn close(&mut self, n: usize, chapters: &[Chapter]) {
        self.pending.retain(|p| *p != n);
        if let Some(a) = &mut self.anchors[n] {
            a.end = chapters
                .get(a.chapter)
                .map_or(a.end, |c| c.paragraphs.len());
        }
    }

    /// Leaves the numbers of real footnotes in `chapters`, the first `body`
    /// of which are not notes.
    fn settle(self, chapters: &mut [Chapter], body: usize) -> Result<Vec<Note>, String> {
        let mut leads: Vec<Option<Anchor>> = vec![None; self.told.len()];
        for ((name, _), n) in &self.wanted {
            let anchor = self.places.get(name).and_then(|a| self.anchors[*a]);
            leads[*n as usize] = anchor.map(|a| Anchor {
                chapter: a.chapter + if a.in_notes { body } else { 0 },
                ..a
            });
        }
        // Not a chapter that a page of contents leads to.
        let heading = |a: &Anchor| {
            let there = chapters
                .get(a.chapter)
                .and_then(|c| c.paragraphs.get(a.first));
            matches!(
                there,
                Some(Paragraph::Text {
                    kind: Kind::Heading,
                    ..
                })
            )
        };
        let headings: Vec<bool> = (leads.iter())
            .map(|a| a.as_ref().is_some_and(heading))
            .collect();
        // Two links to one place lead to one note.
        let mut numbers = HashMap::new();
        let mut notes = Vec::new();
        for (c, chapter) in chapters.iter_mut().enumerate() {
            for (p, paragraph) in chapter.paragraphs.iter_mut().enumerate() {
                let Paragraph::Text { spans, .. } = paragraph else {
                    continue;
                };
                for span in spans {
                    let Some(n) = span.note.take().map(|n| n as usize) else {
                        continue;
                    };
                    let Some(a) = leads[n] else { continue };
                    // A link back from a note leads up.
                    let mark = self.marks
                        && !headings[n]
                        && (a.chapter, a.first) > (c, p)
                        && is_mark(&span.text);
                    if !(self.told[n] || a.in_notes || mark) {
                        continue;
                    }
                    let count = (a.end - a.first) as u32;
                    let note = Note(a.chapter as u32, a.first as u32, count);
                    let number = *numbers.entry(note).or_insert_with(|| {
                        notes.push(note);
                        notes.len() as u32 - 1
                    });
                    if notes.len() > MAX_NOTES {
                        return Err(TOO_LARGE.into());
                    }
                    span.note = Some(number);
                }
            }
        }
        Ok(notes)
    }
}

/// What a piece of text looks like.
#[derive(Clone, Copy, Default, PartialEq)]
struct Face {
    bold: bool,
    italic: bool,
    /// The number of the link it is, in `Links`.
    link: Option<u32>,
}

/// Collects paragraphs and chapters, and keeps the limits.
#[derive(Default)]
struct Pages {
    chapters: Vec<Chapter>,
    spans: Vec<Span>,
    /// Bytes in the paragraph and in the chapter being made.
    paragraph: usize,
    chapter: usize,
    text: usize,
    pieces: usize,
    /// Pictures by the name the book gives them.
    names: HashMap<String, u32>,
    links: Links,
}

impl Pages {
    fn piece(&mut self) -> Result<(), String> {
        self.pieces += 1;
        match self.pieces > MAX_PIECES {
            true => Err(TOO_LARGE.into()),
            false => Ok(()),
        }
    }

    fn open(&mut self, title: &str) -> Result<(), String> {
        self.chapter = 0;
        if let Some(last) = self.chapters.last_mut()
            && last.paragraphs.is_empty()
        {
            last.title = title.into();
            return Ok(());
        }
        if self.chapters.len() >= MAX_CHAPTERS {
            return Err(TOO_LARGE.into());
        }
        self.chapters.push(Chapter {
            title: title.into(),
            ..Chapter::default()
        });
        Ok(())
    }

    fn last(&mut self) -> Result<&mut Chapter, String> {
        if self.chapters.is_empty() || self.chapter > MAX_CHAPTER {
            self.open("")?;
        }
        self.chapters.last_mut().ok_or_else(|| CANNOT.into())
    }

    fn push(&mut self, p: Paragraph) -> Result<(), String> {
        self.piece()?;
        self.last()?.paragraphs.push(p);
        self.links.added(&self.chapters);
        Ok(())
    }

    fn text(&mut self, text: &str, kind: Kind, face: Face) -> Result<(), String> {
        let Face { bold, italic, link } = face;
        for c in text.chars() {
            let space = matches!(c, ' ' | '\n' | '\t' | '\r');
            let after_space = (self.spans.last()).is_none_or(|s| s.text.ends_with(' '));
            if (space && after_space) || (!space && is_unsafe_char(c)) {
                continue;
            }
            if self.paragraph + c.len_utf8() > MAX_PARAGRAPH {
                self.end(kind)?;
            }
            if (self.spans.last())
                .is_none_or(|s| (s.bold, s.italic, s.note) != (bold, italic, link))
            {
                self.piece()?;
                self.spans.push(Span {
                    text: String::new(),
                    bold,
                    italic,
                    note: link,
                });
            }
            if let Some(span) = self.spans.last_mut() {
                span.text.push(if space { ' ' } else { c });
            }
            self.paragraph += c.len_utf8();
            self.text += c.len_utf8();
            if self.text > MAX_TEXT {
                return Err(TOO_LARGE.into());
            }
        }
        Ok(())
    }

    /// Ends the paragraph being made, if there is one.
    fn end(&mut self, kind: Kind) -> Result<(), String> {
        let mut spans = std::mem::take(&mut self.spans);
        let size = std::mem::take(&mut self.paragraph);
        if let Some(last) = spans.last_mut()
            && last.text.ends_with(' ')
        {
            last.text.pop();
            if last.text.is_empty() {
                spans.pop();
            }
        }
        if spans.is_empty() {
            return Ok(());
        }
        spans.shrink_to_fit();
        self.push(Paragraph::Text { kind, spans })?;
        self.chapter += size;
        Ok(())
    }

    /// One empty line, never two, and none at the start of a chapter.
    fn blank(&mut self) -> Result<(), String> {
        let last = self.chapters.last().and_then(|c| c.paragraphs.last());
        match last {
            None => Ok(()),
            Some(Paragraph::Text { spans, .. }) if spans.is_empty() => Ok(()),
            Some(_) => self.push(Paragraph::EMPTY),
        }
    }

    /// `name`: the picture inside the book; `None`: an address elsewhere.
    fn picture(&mut self, name: Option<&str>) -> Result<(), String> {
        let number = match name {
            None => None,
            Some(name) => Some(match self.names.get(name) {
                Some(&n) => n,
                None if self.names.len() >= MAX_PICTURES => return Err(TOO_LARGE.into()),
                None => {
                    let n = self.names.len() as u32;
                    self.names.insert(name.into(), n);
                    n
                }
            }),
        };
        self.push(Paragraph::Picture(number))
    }
}

/// Where in an FB2 file an element is.
#[derive(Clone, Copy, PartialEq)]
enum Area {
    /// Nothing inside is read.
    Skip,
    Root,
    Description,
    TitleInfo,
    Cover,
    BookTitle,
    Lang,
    Author,
    AuthorName,
    Body,
    Binary,
}

/// An open element: what the text in it is.
#[derive(Clone, Copy)]
struct Open {
    area: Area,
    kind: Kind,
    face: Face,
    /// The place in the book this element names.
    anchor: Option<usize>,
    /// Starts and ends a paragraph.
    block: bool,
    /// An empty line follows it.
    gap: bool,
    /// A section or a body: a title right in it names a chapter.
    section: bool,
    /// Inside such a title.
    names: bool,
}

#[derive(Default)]
struct Fb2<'a> {
    pages: Pages,
    /// Chapters of the body, while the notes are being read.
    body: Vec<Chapter>,
    notes: Vec<Chapter>,
    in_notes: bool,
    title: String,
    author: String,
    lang: String,
    binary: Option<String>,
    binaries: HashMap<String, &'a str>,
}

fn attribute(e: &BytesStart, name: &str) -> Option<String> {
    // Without the check for repeated names: it compares each with each.
    let mut all = e.attributes();
    let found = all
        .with_checks(false)
        .flatten()
        .find(|a| a.key.local_name().as_ref() == name.as_bytes())?;
    let value = String::from_utf8_lossy(&found.value);
    match unescape(&value) {
        Ok(v) => Some(v.into_owned()),
        Err(_) => Some(value.into_owned()),
    }
}

/// What reads one kind of XML file; `Open` is what it knows of an open element.
trait Sink<'a> {
    type Open: Copy;
    fn start(&mut self, up: Self::Open, e: &BytesStart) -> Result<Self::Open, String>;
    fn end(&mut self, _: Self::Open) -> Result<(), String> {
        Ok(())
    }
    fn text(&mut self, o: Self::Open, text: Cow<'a, str>) -> Result<(), String>;
}

/// Goes through a whole XML file. A broken or cut one is an error.
fn walk<'a, S: Sink<'a>>(
    text: &'a str,
    cancel: &AtomicBool,
    root: (&str, S::Open),
    to: &mut S,
) -> Result<(), String> {
    let mut reader = Reader::from_str(text);
    let config = reader.config_mut();
    config.expand_empty_elements = true;
    config.allow_dangling_amp = true;
    // The HTML names are for EPUB alone.
    let named = match root.0 {
        "FictionBook" => resolve_xml_entity,
        _ => resolve_predefined_entity,
    };
    let mut open: Vec<S::Open> = Vec::new();
    let mut begun = false;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let text = match reader.read_event().map_err(|_| CANNOT)? {
            Event::Start(e) => {
                let next = match open.last() {
                    Some(o) => to.start(*o, &e)?,
                    None if !begun && e.local_name().as_ref() == root.0.as_bytes() => {
                        begun = true;
                        root.1
                    }
                    None => return Err(CANNOT.into()),
                };
                if open.len() >= MAX_DEPTH {
                    return Err(CANNOT.into());
                }
                open.push(next);
                continue;
            }
            Event::End(_) => {
                to.end(open.pop().ok_or(CANNOT)?)?;
                continue;
            }
            Event::Text(t) => t.decode().map_err(|_| CANNOT)?,
            Event::CData(t) => t.decode().map_err(|_| CANNOT)?,
            Event::GeneralRef(r) => {
                let name = r.decode().map_err(|_| CANNOT)?;
                match (r.resolve_char_ref(), named(&name)) {
                    (Ok(Some(c)), _) => Cow::Owned(c.into()),
                    (_, Some(s)) => Cow::Borrowed(s),
                    // Never looked up: it stays as written.
                    _ => Cow::Owned(format!("&{name};")),
                }
            }
            // The DTD is not read.
            Event::DocType(_) | Event::Decl(_) | Event::PI(_) | Event::Comment(_) => continue,
            Event::Empty(_) => return Err(CANNOT.into()),
            Event::Eof => break,
        };
        if let Some(o) = open.last() {
            to.text(*o, text)?;
        }
    }
    match open.is_empty() && begun {
        true => Ok(()),
        false => Err(CANNOT.into()),
    }
}

/// The book, once its chapters are read; `pictures` in the order of `names`.
fn whole(
    mut chapters: Vec<Chapter>,
    mut notes: Vec<Note>,
    [title, author, lang]: [&str; 3],
    pictures: Vec<Option<Vec<u8>>>,
) -> Result<Parsed, String> {
    // Chapters with nothing in them go; notes keep leading where they did.
    let mut kept = 0;
    let numbers: Vec<u32> = (chapters.iter())
        .map(|c| {
            kept += u32::from(!c.paragraphs.is_empty());
            kept.saturating_sub(1)
        })
        .collect();
    for Note(chapter, ..) in &mut notes {
        *chapter = numbers[*chapter as usize];
    }
    chapters.retain(|c| !c.paragraphs.is_empty());
    for c in &mut chapters {
        c.title.truncate(c.title.trim_end().len());
    }
    if chapters.is_empty() {
        return Err("there is no text in this book".into());
    }
    if chapters.len() > MAX_CHAPTERS {
        return Err(TOO_LARGE.into());
    }
    // As for a book from another device: a mistake of ours is not kept.
    if !notes_lead(&notes, &chapters) {
        return Err(CANNOT.into());
    }
    Ok(Parsed {
        book: Book {
            title: title.trim_end().into(),
            author: author.trim_end_matches([' ', ',']).into(),
            chapters,
            notes,
            lang: language(lang),
        },
        pictures,
    })
}

impl<'a> Fb2<'a> {
    fn read(mut self, text: &'a str, cancel: &AtomicBool) -> Result<Parsed, String> {
        let root = Open {
            area: Area::Root,
            kind: Kind::Text,
            face: Face::default(),
            anchor: None,
            block: false,
            gap: false,
            section: false,
            names: false,
        };
        walk(text, cancel, ("FictionBook", root), &mut self)?;
        self.finish()
    }

    /// An element of the text itself.
    fn element(&mut self, up: Open, o: &mut Open, name: &[u8]) -> Result<(), String> {
        o.block = true;
        match name {
            b"body" | b"section" => o.section = true,
            b"title" => {
                o.kind = Kind::Heading;
                o.names = up.section && !self.in_notes;
            }
            b"subtitle" => o.kind = Kind::Heading,
            b"cite" | b"epigraph" | b"annotation" => o.kind = Kind::Quote,
            b"poem" | b"stanza" => (o.kind, o.gap) = (Kind::Verse, true),
            b"p" | b"v" | b"text-author" | b"date" | b"tr" => {}
            b"empty-line" => o.gap = true,
            b"strong" => (o.block, o.face.bold) = (false, true),
            b"emphasis" => (o.block, o.face.italic) = (false, true),
            _ => o.block = false,
        }
        if o.block {
            self.pages.end(up.kind)?;
        }
        if o.names && !up.names {
            self.pages.open("")?;
        }
        // Cells of a table row, and lines of a chapter's title.
        if matches!(name, b"td" | b"th") {
            self.pages.text(" ", o.kind, Face::default())?;
        }
        if o.names
            && o.block
            && let Some(c) = self.pages.chapters.last_mut()
        {
            add_short(&mut c.title, " ");
        }
        Ok(())
    }

    /// Bodies named so hold the notes: one chapter, after all others.
    fn notes_from(&mut self, notes: bool) -> Result<(), String> {
        if notes != self.in_notes {
            self.in_notes = notes;
            self.pages.links.in_notes = notes;
            let (from, to) = match notes {
                true => (&mut self.body, &mut self.notes),
                false => (&mut self.notes, &mut self.body),
            };
            *from = std::mem::replace(&mut self.pages.chapters, std::mem::take(to));
        }
        if notes && self.pages.chapters.is_empty() {
            self.pages.open("Notes")?;
        }
        Ok(())
    }

    fn finish(mut self) -> Result<Parsed, String> {
        self.notes_from(false)?;
        let mut chapters = std::mem::take(&mut self.pages.chapters);
        let body = chapters.len();
        chapters.append(&mut self.notes);
        let notes = std::mem::take(&mut self.pages.links).settle(&mut chapters, body)?;
        let mut pictures = vec![None; self.pages.names.len()];
        for (name, &n) in &self.pages.names {
            pictures[n as usize] = self.binaries.get(name).and_then(|b| {
                let packed: Vec<u8> = b.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
                let picture = B64.decode(packed).ok()?;
                crate::picture::is_image(&picture).then_some(picture)
            });
        }
        let names = [&*self.title, &*self.author, &*self.lang];
        whole(chapters, notes, names, pictures)
    }
}

impl<'a> Sink<'a> for Fb2<'a> {
    type Open = Open;

    fn start(&mut self, up: Open, e: &BytesStart) -> Result<Open, String> {
        let name = e.local_name();
        let name = name.as_ref();
        let area = match (up.area, name) {
            (Area::Root, b"description") => Area::Description,
            (Area::Root, b"body") => Area::Body,
            (Area::Root, b"binary") => Area::Binary,
            (Area::Description, b"title-info") => Area::TitleInfo,
            (Area::TitleInfo, b"book-title") => Area::BookTitle,
            (Area::TitleInfo, b"author") => Area::Author,
            (Area::TitleInfo, b"lang") => Area::Lang,
            (Area::TitleInfo, b"coverpage") => Area::Cover,
            (Area::Author, b"first-name" | b"middle-name" | b"last-name" | b"nickname") => {
                Area::AuthorName
            }
            (Area::Cover, _) => Area::Cover,
            (Area::Body, _) => Area::Body,
            _ => Area::Skip,
        };
        let mut o = Open {
            area,
            anchor: None,
            block: false,
            gap: false,
            section: false,
            ..up
        };
        match area {
            Area::Author if !self.author.is_empty() => add_short(&mut self.author, ", "),
            Area::AuthorName if !self.author.is_empty() => add_short(&mut self.author, " "),
            Area::Binary => {
                if self.binaries.len() >= MAX_BINARIES {
                    return Err(TOO_LARGE.into());
                }
                self.binary = attribute(e, "id");
            }
            Area::Cover | Area::Body if name == b"image" => {
                self.pages.end(up.kind)?;
                let to = attribute(e, "href");
                self.pages
                    .picture(to.as_deref().and_then(|t| t.strip_prefix('#')))?;
            }
            Area::Body => {
                if up.area == Area::Root {
                    let name = attribute(e, "name").unwrap_or_default().to_lowercase();
                    self.notes_from(matches!(&*name, "notes" | "comments" | "footnotes"))?;
                }
                self.element(up, &mut o, name)?;
                if name == b"a" {
                    let to = attribute(e, "href");
                    let to = to.and_then(|t| t.strip_prefix('#').map(String::from));
                    let told = attribute(e, "type").is_some_and(|t| t == "note");
                    o.face.link = to.and_then(|t| self.pages.links.link(t, told));
                }
                if let Some(id) = attribute(e, "id") {
                    o.anchor = self.pages.links.anchor(id).filter(|_| o.block);
                }
            }
            _ => {}
        }
        Ok(o)
    }

    fn end(&mut self, o: Open) -> Result<(), String> {
        if o.area == Area::Binary {
            self.binary = None;
        }
        if o.block {
            self.pages.end(o.kind)?;
        }
        if let Some(n) = o.anchor {
            self.pages.links.close(n, &self.pages.chapters);
        }
        if o.gap {
            self.pages.blank()?;
        }
        Ok(())
    }

    fn text(&mut self, o: Open, text: Cow<'a, str>) -> Result<(), String> {
        match o.area {
            Area::Binary => {
                if let (Some(name), Cow::Borrowed(t)) = (&self.binary, text) {
                    self.binaries.entry(name.clone()).or_insert(t);
                }
            }
            Area::BookTitle => add_short(&mut self.title, &text),
            Area::Lang => add_short(&mut self.lang, &text),
            Area::AuthorName => add_short(&mut self.author, &text),
            Area::Body => {
                if o.names
                    && let Some(c) = self.pages.chapters.last_mut()
                {
                    add_short(&mut c.title, &text);
                }
                self.pages.text(&text, o.kind, o.face)?;
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "books_tests.rs"]
pub(crate) mod tests;
