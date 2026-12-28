//! ADR-104: text marked in books, with a colour and a note, on all our
//! devices; and a passage quoted in a message, found again by its words.

use termchat_core::proto::{
    BOOK_HIGHLIGHT_COLOURS, BookHighlight, BookHighlightLook, MAX_DEVICES, MAX_HIGHLIGHT_NOTE,
    MAX_HIGHLIGHTS_SENT,
};

use super::sync::{later, packed};
use super::*;
use crate::books::MAX_PIECES;
use crate::markdown::{Block, Span};
use crate::pages::{Looking, Spot};

const MAX_HIGHLIGHTS: usize = 500;
/// Set apart on every device, all are kept.
const MAX_ALL_IN_BOOK: usize = MAX_HIGHLIGHTS * MAX_DEVICES;
/// Those taken away, in a book.
const MAX_TAKEN: usize = 1_000;
/// The highlights and notes of all books together, in bytes.
const MAX_BYTES: usize = 2 << 20;
/// Characters in a note, and in a quote.
pub const MAX_HIGHLIGHT: usize = 2_000;
pub const MAX_QUOTE: usize = 2_000;
/// Characters of a highlight shown in the list of them.
const EXCERPT: usize = 120;

pub const HIGHLIGHT_NAMES: [&str; BOOK_HIGHLIGHT_COLOURS as usize] =
    ["Yellow", "Green", "Blue", "Pink"];

impl BookColours {
    /// What stands behind text marked in `colour`; `dark`: the app's theme is.
    pub fn highlight(self, colour: u8, dark: bool) -> u32 {
        let on_dark = match self {
            Self::Theme => dark,
            Self::Paper | Self::Sepia => false,
            Self::Night => true,
        };
        let all = match on_dark {
            true => [0x5c4d0d, 0x1f4d2a, 0x1d436b, 0x5c2440],
            false => [0xf6e08a, 0xb9e4a8, 0xa9d3f5, 0xf5b8cf],
        };
        // A colour we do not know is still a mark.
        all[usize::from(colour) % all.len()]
    }
}

/// Marked text: from one character of a chapter up to another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Highlight {
    pub chapter: u32,
    pub from: Spot,
    pub to: Spot,
    /// Of `HIGHLIGHT_NAMES`.
    pub colour: u8,
    pub note: String,
    version: BookVersion,
    /// Taken away, or another device would bring it back.
    gone: bool,
}

impl Highlight {
    pub fn new(chapter: u32, from: Spot, to: Spot, colour: u8, note: &str) -> Self {
        Self {
            chapter,
            from,
            to,
            colour,
            note: note.into(),
            version: BookVersion::default(),
            gone: false,
        }
    }

    fn at(&self) -> (u32, Spot, Spot) {
        (self.chapter, self.from, self.to)
    }

    /// As another device hears of it, taken away or not.
    fn sent(&self, id: BookId) -> BookHighlight {
        let spot = |s: Spot| (s.paragraph, s.into);
        BookHighlight {
            id,
            chapter: self.chapter,
            from: spot(self.from),
            to: spot(self.to),
            version: self.version,
            look: (!self.gone).then(|| BookHighlightLook {
                colour: self.colour,
                note: self.note.clone(),
            }),
        }
    }

    /// About what it takes in the list, saved or sent.
    fn bytes(&self) -> usize {
        100 + self.note.len()
    }
}

/// The characters of paragraph `n`, `len` of them, in text `from..to`.
pub fn part_of(n: u32, len: u32, from: Spot, to: Spot) -> Option<(u32, u32)> {
    let edge = |s: Spot| match s.paragraph.cmp(&n) {
        std::cmp::Ordering::Less => 0,
        std::cmp::Ordering::Equal => s.into.min(len),
        std::cmp::Ordering::Greater => len,
    };
    let (a, b) = (edge(from), edge(to));
    (a < b).then_some((a, b))
}

impl From<&mut BookHighlight> for Highlight {
    fn from(h: &mut BookHighlight) -> Self {
        let spot = |(paragraph, into)| Spot { paragraph, into };
        let note = h.look.as_ref().map(|l| fit_note(&l.note));
        Self {
            chapter: h.chapter,
            from: spot(h.from),
            to: spot(h.to),
            colour: h.look.as_ref().map_or(0, |l| l.colour),
            gone: note.is_none(),
            note: note.unwrap_or_default(),
            version: h.version,
        }
    }
}

/// A note as we keep it, whoever wrote it.
fn fit_note(note: &str) -> String {
    clean_text(note).chars().take(MAX_HIGHLIGHT).collect()
}

/// In messages, each within its limits.
pub(super) fn bodies(all: Vec<BookHighlight>) -> impl Iterator<Item = Body> {
    let size = |h: &BookHighlight| h.look.as_ref().map_or(0, |l| l.note.len()) + 100;
    let all = packed(all, MAX_HIGHLIGHTS_SENT, size);
    (all.into_iter()).map(|highlights| Body::BookHighlights { highlights })
}

impl BookInfo {
    pub fn highlights(&self) -> impl Iterator<Item = &Highlight> {
        self.highlights.iter().filter(|h| !h.gone)
    }

    /// All of them, those taken away too, for another device.
    pub(super) fn highlights_sent(&self) -> Vec<BookHighlight> {
        self.highlights.iter().map(|h| h.sent(self.id)).collect()
    }

    /// The highlight of exactly this text: marked again, it keeps its note.
    pub fn highlight_at(&self, chapter: u32, from: Spot, to: Spot) -> Option<&Highlight> {
        self.highlights().find(|h| h.at() == (chapter, from, to))
    }

    fn highlight_bytes(&self) -> usize {
        self.highlights.iter().map(Highlight::bytes).sum()
    }

    /// The later one wins. `false`: old news, or there is no room.
    pub(super) fn take_highlight(&mut self, h: Highlight) -> bool {
        // No paragraph is that long, no book has so many.
        let nowhere =
            |s: Spot| s.into as usize > MAX_PARAGRAPH || s.paragraph as usize > MAX_PIECES;
        if h.from >= h.to || nowhere(h.from) || nowhere(h.to) {
            return false;
        }
        let at = self.highlights.binary_search_by_key(&h.at(), Highlight::at);
        if at.is_ok_and(|n| self.highlights[n].version >= h.version) {
            return false;
        }
        let there = at.is_ok_and(|n| !self.highlights[n].gone);
        if !h.gone && !there && self.highlights().count() >= MAX_ALL_IN_BOOK {
            return false;
        }
        match at {
            Ok(n) => self.highlights[n] = h,
            Err(n) => self.highlights.insert(n, h),
        }
        while self.highlights.iter().filter(|h| h.gone).count() > MAX_TAKEN {
            let taken = self.highlights.iter().enumerate().filter(|(_, h)| h.gone);
            let Some((oldest, _)) = taken.min_by_key(|(_, h)| h.version) else {
                break;
            };
            self.highlights.remove(oldest);
        }
        true
    }

    /// How many bytes more it takes with `h`.
    fn grows_by(&self, h: &Highlight) -> usize {
        let there = self.highlights.iter().find(|o| o.at() == h.at());
        h.bytes().saturating_sub(there.map_or(0, Highlight::bytes))
    }
}

impl Index {
    fn highlight_room(&self) -> usize {
        let all = self.books.iter().chain(&self.elsewhere);
        MAX_BYTES.saturating_sub(all.map(BookInfo::highlight_bytes).sum())
    }

    pub(super) fn take_highlights(&mut self, all: Vec<BookHighlight>) -> bool {
        let mut room = self.highlight_room();
        let mut news = false;
        for mut h in all {
            let id = self.heir(&h.id);
            let Some(book) = self.known(&id) else {
                continue;
            };
            let h = Highlight::from(&mut h);
            let more = book.grows_by(&h);
            if more <= room && book.take_highlight(h) {
                room -= more;
                news = true;
            }
        }
        news
    }
}

impl Engine {
    /// Marks text in a book, or changes the colour and the note of the mark
    /// at the same characters.
    pub fn set_highlight(&mut self, id: &BookId, h: Highlight) -> Result<(), String> {
        if h.from >= h.to || h.colour >= BOOK_HIGHLIGHT_COLOURS {
            return Err("no text is selected".into());
        }
        if h.note.chars().count() > MAX_HIGHLIGHT || h.note.len() > MAX_HIGHLIGHT_NOTE {
            return Err(format!("a note is at most {MAX_HIGHLIGHT} characters"));
        }
        self.change_highlight(id, h)
    }

    pub fn remove_highlight(&mut self, id: &BookId, h: &Highlight) -> Result<(), String> {
        let gone = Highlight {
            note: String::new(),
            gone: true,
            ..h.clone()
        };
        self.change_highlight(id, gone)
    }

    fn change_highlight(&mut self, id: &BookId, mut h: Highlight) -> Result<(), String> {
        let me = self.me();
        h.note = fit_note(&h.note);
        let sent = self.change_shelf(|index| {
            let room = index.highlight_room();
            let book = find(index, id)?;
            let there = book.highlights.iter().find(|o| o.at() == h.at());
            if h.gone && there.is_none_or(|o| o.gone) {
                return Ok(None);
            }
            if there.is_none_or(|o| o.gone) && book.highlights().count() >= MAX_HIGHLIGHTS {
                return Err(format!("at most {MAX_HIGHLIGHTS} highlights in a book"));
            }
            if book.grows_by(&h) > room {
                return Err("the highlights and notes of all books are at their limit".into());
            }
            h.version = later(there.map_or_else(Default::default, |o| o.version), me);
            let sent = h.sent(*id);
            Ok(book.take_highlight(h).then_some(sent))
        })?;
        for body in bodies(sent.into_iter().collect()) {
            self.share(&body);
        }
        Ok(())
    }

    /// Looks for the words quoted in a message in the books on this device.
    pub fn find_quote(&mut self, message: &str) -> Result<QuoteSearch, String> {
        let words = quoted(message).ok_or("there is no quote in this message")?;
        let (dir, key) = (data::books_dir(&self.path), self.key.clone());
        let mut books: Vec<_> = (self.shelf()?.books.iter())
            .map(|b| {
                // One title may begin another: the longer match is the one.
                let source = b.source();
                let named = message.lines().any(|l| {
                    let rest = l.strip_prefix("— ").and_then(|l| l.strip_prefix(&source));
                    rest.is_some_and(|r| r.is_empty() || r.starts_with(", "))
                });
                (
                    std::cmp::Reverse(if named { source.len() } else { 0 }),
                    b.id,
                    b.records,
                    b.contents,
                )
            })
            .collect();
        // The one it names first.
        books.sort_by_key(|(named, ..)| *named);
        Ok(QuoteSearch(Looking::start(move |stop| {
            for (_, id, records, contents) in books {
                // One that is damaged does not hide the others.
                let found = BookReader::open(&dir, key.clone(), id, records, contents)
                    .and_then(|mut book| book.find(&words, 1, stop));
                if stop.load(Ordering::Relaxed) {
                    return Err("stopped".into());
                }
                if let Some(found) = found.ok().and_then(|mut f| f.pop()) {
                    return Ok(Some((id, found)));
                }
            }
            Ok(None)
        })))
    }
}

/// Dropped, it stops.
pub struct QuoteSearch(Looking<Option<(BookId, Found)>>);

impl QuoteSearch {
    /// `None`: not ready. Else the book and the place, if there is one.
    pub fn poll(&self) -> Option<Result<Option<(BookId, Found)>, String>> {
        self.0.poll()
    }
}

impl Chapter {
    /// The text `from..to`, a paragraph on each line.
    pub fn text(&self, from: Spot, to: Spot) -> String {
        let first = from.paragraph as usize;
        let all = self.paragraphs.iter().enumerate().skip(first);
        let parts = all
            .take_while(|(n, _)| *n <= to.paragraph as usize)
            .filter_map(|(n, p)| {
                let (a, b) = part_of(n as u32, p.chars() as u32, from, to)?;
                let text = p.plain();
                let text = text.chars().skip(a as usize).take((b - a) as usize);
                Some(text.collect::<String>())
            });
        parts.collect::<Vec<_>>().join("\n")
    }
}

impl BookReader {
    /// The first words of each highlight, for the list of them.
    pub fn excerpts<'a>(&mut self, all: impl Iterator<Item = &'a Highlight>) -> Vec<String> {
        let mut open: Option<(u32, Chapter)> = None;
        all.map(|h| {
            if open.as_ref().is_none_or(|(n, _)| *n != h.chapter) {
                open = self.chapter(h.chapter).ok().map(|c| (h.chapter, c));
            }
            let text = open.as_ref().map(|(_, c)| c.text(h.from, h.to));
            let line = text.unwrap_or_default().replace('\n', " ");
            line.chars().take(EXCERPT).collect()
        })
        .collect()
    }
}

/// Book text in a message: what would be Markdown there is not.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        // An emoji or an address, not the colon of a sentence.
        let colon = c == ':'
            && chars
                .peek()
                .is_some_and(|n| n.is_alphanumeric() || *n == '/');
        if colon || matches!(c, '\\' | '*' | '_' | '~' | '`' | '[' | '<') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

impl BookInfo {
    /// The title and the author, as a quote names them.
    fn source(&self) -> String {
        let all = [&self.title, &self.author].map(|s| escape(s.trim()));
        let all: Vec<_> = all.into_iter().filter(|s| !s.is_empty()).collect();
        all.join(", ")
    }

    /// `text` of this book as a quote for the message field.
    pub fn quote(&self, chapter: &str, text: &str) -> Result<String, String> {
        if text.trim().is_empty() {
            return Err("no text is selected".into());
        }
        if text.chars().count() > MAX_QUOTE {
            return Err(format!("a quote is at most {MAX_QUOTE} characters"));
        }
        let lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
        let quote: String = lines.map(|l| format!("> {}\n", escape(l))).collect();
        let source = [self.source(), escape(chapter.trim())];
        let source: Vec<_> = source.into_iter().filter(|s| !s.is_empty()).collect();
        Ok(format!("{quote}— {}", source.join(", ")))
    }
}

fn span_text(span: &Span) -> &str {
    match span {
        Span::Plain { text }
        | Span::Bold { text }
        | Span::Italic { text }
        | Span::Strike { text }
        | Span::Code { text }
        | Span::Link { label: text, .. }
        | Span::Emoji {
            reference: text, ..
        } => text,
    }
}

/// The words to look for of the passage quoted in a message: its first line
/// long enough to be found by, or the longest there is.
pub fn quoted(message: &str) -> Option<String> {
    let blocks = crate::markdown::parse(message)?;
    let lines = blocks.iter().filter_map(|b| match b {
        Block::Quote { spans } => Some(spans.iter().map(span_text).collect::<String>()),
        _ => None,
    });
    let mut lines: Vec<_> = lines.filter(|l| !l.trim().is_empty()).collect();
    let long = |l: &String| l.chars().count() >= 40;
    match lines.iter().position(long) {
        Some(n) => Some(lines.swap_remove(n)),
        None => lines.into_iter().max_by_key(|l| l.chars().count()),
    }
}

#[cfg(test)]
#[path = "book_notes_tests.rs"]
mod tests;
