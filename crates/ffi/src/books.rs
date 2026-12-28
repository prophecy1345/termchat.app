//! ADR-102: Books for the app. A foreign picture is decoded by the app's
//! isolated process; the engine only shrinks and writes anew its pixels.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use termchat_engine::books::{Chapter, Kind, Paragraph};
use termchat_engine::engine::{
    AddingBook, BOOK_SIZES, BookColours, BookFont, BookId, BookInfo, BookReader, Follow,
    HIGHLIGHT_NAMES, Highlight, Place, quoted,
};
use termchat_engine::{Engine, pages, picture};
use zeroize::Zeroizing;

use crate::{Account, Event, Picture, Result, hex, runtime};

/// The platform's isolated image decoder; `None`: it cannot be shown.
#[uniffi::export(with_foreign)]
pub trait PictureDecoder: Send + Sync {
    fn decode(&self, bytes: Vec<u8>) -> Option<Picture>;
}

#[derive(uniffi::Record)]
pub struct BookmarkView {
    pub chapter: u32,
    pub paragraph: u32,
    pub words: String,
}

#[derive(uniffi::Record)]
pub struct BookView {
    pub id: String,
    pub title: String,
    pub author: String,
    /// Where it was left.
    pub chapter: u32,
    pub paragraph: u32,
    pub bookmarks: Vec<BookmarkView>,
    /// About how large it is.
    pub mib: u64,
    /// Another device of ours has it.
    pub elsewhere: bool,
}

/// ADR-103: a book on its way here from another device.
#[derive(uniffi::Record)]
pub struct GettingBook {
    pub id: String,
    pub percent: u8,
}

#[derive(uniffi::Record)]
pub struct PlaceView {
    pub chapter: u32,
    pub paragraph: u32,
}

/// How a book is shown: the text's size, and the colours by name with their
/// background and text (`None`: the theme's).
#[derive(uniffi::Record)]
pub struct BookLook {
    pub size: u8,
    pub colours: String,
    pub back: Option<u32>,
    pub text: Option<u32>,
    pub accent: Option<u32>,
    /// ADR-104: the height of a line, in sizes of its text.
    pub line: f32,
    pub spacing: String,
    /// 0 to 2.
    pub margins: u8,
    pub margins_name: String,
    pub justified: bool,
    pub font: BookFace,
    pub highlights: Vec<HighlightColour>,
}

#[derive(uniffi::Enum)]
pub enum BookFace {
    Sans,
    Serif,
    Mono,
}

/// What of a page's look goes to its next step.
#[derive(uniffi::Enum)]
pub enum BookLookStep {
    Spacing,
    Margins,
    Justified,
    Font,
}

#[derive(uniffi::Record)]
pub struct BookSpan {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    /// ADR-104: a footnote's mark, and which note.
    pub note: Option<u32>,
}

#[derive(uniffi::Enum)]
pub enum BookParagraph {
    Text {
        spans: Vec<BookSpan>,
        heading: bool,
        quote: bool,
        verse: bool,
        /// Space follows it.
        spaced: bool,
    },
    /// `None`: it cannot be shown.
    Picture { number: Option<u32> },
}

/// ADR-104: a footnote: where it is, and its text.
#[derive(uniffi::Record)]
pub struct BookNote {
    pub chapter: u32,
    pub paragraph: u32,
    pub text: Vec<BookParagraph>,
}

/// Where the book has the words looked for: `len` characters from `at`;
/// `begins`: the same in `around`.
#[derive(uniffi::Record)]
pub struct FoundView {
    pub chapter: u32,
    pub paragraph: u32,
    pub at: u32,
    pub len: u32,
    pub around: String,
    pub begins: u32,
}

/// A paragraph or a picture as the app laid it out: the height of each line.
#[derive(uniffi::Record)]
pub struct PageBlock {
    pub lines: Vec<f32>,
    pub after: f32,
    pub heading: bool,
}

/// Where a page begins.
#[derive(uniffi::Record)]
pub struct PageStart {
    pub block: u32,
    pub line: u32,
}

/// The pages of a chapter; there is at least one.
#[uniffi::export]
pub fn cut_pages(blocks: Vec<PageBlock>, height: f32) -> Vec<PageStart> {
    let own = |b: PageBlock| pages::Block {
        lines: b.lines,
        chars: Vec::new(),
        after: b.after,
        heading: b.heading,
    };
    let blocks: Vec<_> = blocks.into_iter().map(own).collect();
    (pages::cut(&blocks, height).into_iter())
        .map(|(block, line)| PageStart { block, line })
        .collect()
}

/// ADR-104: marked text of a chapter, characters `from..to`.
#[derive(uniffi::Record)]
pub struct HighlightView {
    pub chapter: u32,
    pub from: TextPlace,
    pub to: TextPlace,
    /// Of `BookLook.highlights`.
    pub colour: u8,
    /// Empty: none.
    pub note: String,
}

/// A character of a paragraph.
#[derive(uniffi::Record)]
pub struct TextPlace {
    pub paragraph: u32,
    pub into: u32,
}

#[derive(uniffi::Record)]
pub struct HighlightColour {
    pub name: String,
    pub back: u32,
}

/// Where the words of a quote are; `None`: in no book here.
#[derive(uniffi::Record)]
pub struct QuoteAnswer {
    pub book: Option<String>,
    pub place: CharPlace,
    pub len: u32,
}

impl From<HighlightView> for Highlight {
    fn from(h: HighlightView) -> Self {
        Self::new(h.chapter, h.from.into(), h.to.into(), h.colour, &h.note)
    }
}

impl From<TextPlace> for pages::Spot {
    fn from(p: TextPlace) -> Self {
        Self {
            paragraph: p.paragraph,
            into: p.into,
        }
    }
}

impl From<pages::Spot> for TextPlace {
    fn from(s: pages::Spot) -> Self {
        Self {
            paragraph: s.paragraph,
            into: s.into,
        }
    }
}

#[derive(uniffi::Record)]
pub struct Sides {
    pub width: u32,
    pub height: u32,
}

/// A character of a chapter.
#[derive(uniffi::Record)]
pub struct CharPlace {
    pub chapter: u32,
    pub paragraph: u32,
    pub into: u32,
}

fn shown(p: Paragraph) -> BookParagraph {
    let spaced = p.spaced();
    match p {
        Paragraph::Picture(number) => BookParagraph::Picture { number },
        Paragraph::Text { kind, spans } => BookParagraph::Text {
            spans: spans
                .into_iter()
                .map(|s| BookSpan {
                    text: s.text,
                    bold: s.bold,
                    italic: s.italic,
                    note: s.note,
                })
                .collect(),
            heading: kind == Kind::Heading,
            quote: kind == Kind::Quote,
            verse: kind == Kind::Verse,
            spaced,
        },
    }
}

/// A book open for reading. It holds the file key: free it on a lock.
#[derive(uniffi::Object)]
pub struct OpenBook {
    id: BookId,
    reader: Mutex<BookReader>,
    follow: Mutex<Follow>,
    /// Set, the search that runs ends.
    stop: Mutex<Arc<AtomicBool>>,
}

impl OpenBook {
    fn read<T>(&self, f: impl FnOnce(&mut BookReader) -> T) -> T {
        f(&mut self.reader.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn follow<T>(&self, f: impl FnOnce(&mut Follow) -> T) -> T {
        f(&mut self.follow.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Ends the search that runs; what ends the next one.
    fn searching(&self) -> Arc<AtomicBool> {
        let mut stop = self.stop.lock().unwrap_or_else(PoisonError::into_inner);
        stop.store(true, Ordering::Relaxed);
        *stop = Arc::default();
        Arc::clone(&stop)
    }

    fn at(&self, n: u32) -> std::result::Result<Chapter, String> {
        self.read(|r| r.chapter(n))
    }
}

#[uniffi::export]
impl OpenBook {
    /// ADR-103: where another device stopped, while this one is open.
    pub fn away(&self) -> Option<PlaceView> {
        self.follow(|f| f.away).map(|p| PlaceView {
            chapter: p.chapter,
            paragraph: p.paragraph,
        })
    }

    /// The person went there.
    pub fn went(&self) {
        self.follow(|f| f.away = None);
    }

    /// Empty: the chapter has no title.
    pub fn chapters(&self) -> Vec<String> {
        self.read(|r| r.chapter_titles().map(String::from).collect())
    }

    pub fn chapter(&self, n: u32) -> Result<Vec<BookParagraph>> {
        Ok(self.at(n)?.paragraphs.into_iter().map(shown).collect())
    }

    pub fn note(&self, n: u32) -> Result<BookNote> {
        let (place, text) = self.read(|r| r.note(n))?;
        Ok(BookNote {
            chapter: place.chapter,
            paragraph: place.paragraph,
            text: text.into_iter().map(shown).collect(),
        })
    }

    /// Pages of the book, the same on every screen.
    pub fn pages(&self) -> u32 {
        self.read(|r| r.pages())
    }

    /// The page of the book, from 1, on a screen that ends at each of these
    /// places, all in chapter `n`.
    pub fn page_numbers(&self, n: u32, ends: Vec<CharPlace>) -> Result<Vec<u32>> {
        let chapter = self.at(n)?;
        let page = |r: &BookReader, p: &CharPlace| {
            let place = Place {
                chapter: n,
                paragraph: p.paragraph,
            };
            r.page(place, p.into as usize, &chapter)
        };
        Ok(self.read(|r| ends.iter().map(|p| page(r, p)).collect()))
    }

    /// Where page `n` of the book begins.
    pub fn page_place(&self, n: u32) -> Result<CharPlace> {
        let (p, into) = self.read(|r| r.page_start(n))?;
        Ok(CharPlace {
            chapter: p.chapter,
            paragraph: p.paragraph,
            into,
        })
    }

    /// How large picture `n` is; nothing is decoded.
    pub fn picture_sides(&self, n: u32) -> Option<Sides> {
        let bytes = self.read(|r| r.picture(n)).ok()??;
        let (width, height) = picture::sides(&bytes)?;
        Some(Sides { width, height })
    }

    /// The language the book names, or empty.
    pub fn lang(&self) -> String {
        self.read(|r| r.lang().into())
    }

    /// The text of chapter `n` from one character up to another.
    pub fn text(&self, n: u32, from: TextPlace, to: TextPlace) -> Result<String> {
        Ok(self.at(n)?.text(from.into(), to.into()))
    }

    /// The first words of each highlight.
    pub fn excerpts(&self, all: Vec<HighlightView>) -> Vec<String> {
        let all: Vec<Highlight> = all.into_iter().map(Into::into).collect();
        self.read(|r| r.excerpts(all.iter()))
    }

    pub fn stop_search(&self) {
        self.searching();
    }

    /// How much of the book is before this place; `paragraphs`: in the
    /// chapter, `end`: its last line is in view.
    pub fn percent(&self, chapter: u32, paragraph: u32, paragraphs: u32, end: bool) -> u8 {
        let place = Place { chapter, paragraph };
        self.read(|r| r.percent(place, paragraphs as usize, end))
    }

    /// Our own copy of picture `n`, for the decoder.
    pub fn picture(&self, n: u32) -> Result<Option<Vec<u8>>> {
        Ok(self
            .read(|r| r.picture(n))?
            .map(|mut p| std::mem::take(&mut *p)))
    }
}

fn view(b: &BookInfo) -> BookView {
    BookView {
        id: hex(&b.id),
        title: b.title.clone(),
        author: b.author.clone(),
        chapter: b.place.chapter,
        paragraph: b.place.paragraph,
        bookmarks: (b.bookmarks.iter())
            .map(|m| BookmarkView {
                chapter: m.place.chapter,
                paragraph: m.place.paragraph,
                words: m.words.clone(),
            })
            .collect(),
        mib: b.bytes().div_ceil(1 << 20),
        elsewhere: b.is_elsewhere(),
    }
}

fn book_id(id: &str) -> std::result::Result<BookId, String> {
    crate::channel_key(id).map_err(|_| "this book is gone".into())
}

/// The book being added, shared with the account's timer.
pub(crate) type Adding = Arc<Mutex<Option<AddingBook>>>;

/// How far the book being added is, and the one from another device.
type Progress = (Option<u32>, Option<(BookId, u8)>);

/// The progress, and what to say once the added book is on the shelf or not.
pub(crate) fn step(e: &mut Engine, adding: &Adding) -> (Progress, Option<Event>) {
    let getting = e.getting_book();
    let mut adding = adding.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(done) = adding.as_ref().and_then(AddingBook::finished) else {
        let percent = adding.as_ref().map(AddingBook::percent);
        return ((percent, getting), None);
    };
    *adding = None;
    let said = match done.and_then(|book| e.add_book(book)) {
        Ok(id) => {
            let title = e.books_here().iter().find(|b| b.id == id);
            let title = title.map_or("", |b| b.title.as_str());
            match e.book_twin(&id) {
                Some(old) => Event::BookAgain {
                    title: title.into(),
                    old: hex(&old),
                    new: hex(&id),
                },
                None => Event::Note {
                    text: format!("added to Books: {title}"),
                },
            }
        }
        Err(text) => Event::Notice { text },
    };
    ((None, getting), Some(said))
}

impl Account {
    fn start_book(
        &self,
        decoder: Arc<dyn PictureDecoder>,
        read: impl FnOnce() -> std::result::Result<Zeroizing<Vec<u8>>, String> + Send + 'static,
    ) -> Result<()> {
        // The engine first, as the timer does.
        let mut e = self.lock();
        let mut adding = self.adding.lock().unwrap_or_else(PoisonError::into_inner);
        if adding.is_some() {
            return Err(String::from("another book is being added").into());
        }
        let own = move |bytes: &[u8]| {
            let p = decoder.decode(bytes.to_vec()).ok_or("no picture")?;
            let p = picture::Picture {
                width: p.width,
                height: p.height,
                rgba: Zeroizing::new(p.rgba),
            };
            picture::prepare_ai_pixels(p, true)
        };
        *adding = Some(AddingBook::start(e.begin_book()?, read, own));
        Ok(())
    }
}

#[uniffi::export]
impl Account {
    /// Whether the Books section is on. The engine keeps it, not the app's
    /// settings: a backup with books turns it on.
    pub fn books_on(&self) -> bool {
        self.lock().books_on
    }

    /// `erase`: the books go too.
    pub fn set_books(&self, on: bool, erase: bool) -> Result<()> {
        let _rt = runtime().enter();
        let mut e = self.lock();
        if !on {
            self.stop_book();
            e.books_off(erase)?;
        }
        Ok(e.set_books(on)?)
    }

    pub fn books(&self) -> Result<Vec<BookView>> {
        let mut e = self.lock();
        let here = e.books()?.len();
        Ok(e.books_listed().into_iter().take(here).map(view).collect())
    }

    /// ADR-103: those only on our other devices, once `books` was read.
    pub fn books_elsewhere(&self) -> Vec<BookView> {
        let e = self.lock();
        let here = e.books_here().len();
        e.books_listed().into_iter().skip(here).map(view).collect()
    }

    /// Whether books sync; `None`: there is no device to sync with.
    pub fn books_sync(&self) -> Option<bool> {
        let e = self.lock();
        e.has_linked_device().then(|| e.books_sync())
    }

    pub fn set_books_sync(&self, on: bool) -> Result<()> {
        let _rt = runtime().enter();
        Ok(self.lock().set_books_sync(on)?)
    }

    pub fn get_book(&self, id: String) -> Result<()> {
        let _rt = runtime().enter();
        Ok(self.lock().get_book(&book_id(&id)?)?)
    }

    pub fn getting_book(&self) -> Option<GettingBook> {
        let (id, percent) = self.lock().getting_book()?;
        let id = hex(&id);
        Some(GettingBook { id, percent })
    }

    pub fn stop_getting(&self) -> Result<()> {
        let _rt = runtime().enter();
        Ok(self.lock().stop_book()?)
    }

    /// About how much the books add to a backup, in bytes.
    pub fn books_size(&self) -> u64 {
        self.lock().books_size().unwrap_or(0)
    }

    /// Adds a file the person picked; how it went comes as an event.
    pub fn add_book(&self, bytes: Vec<u8>, decoder: Arc<dyn PictureDecoder>) -> Result<()> {
        let bytes = Zeroizing::new(bytes);
        self.start_book(decoder, move || Ok(bytes))
    }

    /// The same for received document `file` (its id).
    pub fn add_received_book(
        &self,
        index: u32,
        fingerprint: String,
        file: u32,
        decoder: Arc<dyn PictureDecoder>,
    ) -> Result<()> {
        let read = self.with_contact(index, &fingerprint, |e, i| {
            let m = e.file_row(i, file).filter(|&m| e.has_book(i, m));
            m.and_then(|m| e.document_read(i, m))
                .ok_or_else(|| crate::GONE.to_string())
        })?;
        let (_, mut read) = read;
        self.start_book(decoder, move || {
            read.read().ok_or_else(|| crate::GONE.to_string())
        })
    }

    /// Percent of the book being added; `None`: none is.
    pub fn book_percent(&self) -> Option<u32> {
        let adding = self.adding.lock().unwrap_or_else(PoisonError::into_inner);
        adding.as_ref().map(AddingBook::percent)
    }

    /// Stops the adding; nothing of the book stays.
    pub fn stop_book(&self) {
        *self.adding.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    pub fn open_book(&self, id: String) -> Result<Arc<OpenBook>> {
        let id = book_id(&id)?;
        let mut e = self.lock();
        let reader = Mutex::new(e.open_book(&id)?);
        e.book_opened(&id);
        // After opening: that mends a place outside the book.
        let info = e.books_here().iter().find(|b| b.id == id);
        let place = info.map(|b| b.place).unwrap_or_default();
        let follow = Mutex::new(Follow::new(place));
        Ok(Arc::new(OpenBook {
            id,
            reader,
            follow,
            stop: Mutex::default(),
        }))
    }

    /// Every place with these words, as many as are shown. Slow; ends with an
    /// error when another search begins or `stop_search` is called.
    pub fn search_book(&self, book: Arc<OpenBook>, words: String) -> Result<Vec<FoundView>> {
        let stop = book.searching();
        // Of its own: the pages are turned meanwhile.
        let mut reader = self.lock().open_book(&book.id)?;
        let found = reader.search(&words, &stop)?.into_iter();
        Ok(found
            .map(|f| FoundView {
                chapter: f.place.chapter,
                paragraph: f.place.paragraph,
                at: f.at,
                len: f.len,
                around: f.around,
                begins: f.begins,
            })
            .collect())
    }

    /// ADR-104: `new` takes the place and the bookmarks of `old`, which goes.
    /// `false`: they differ, both stay.
    pub fn replace_book(&self, old: String, new: String) -> Result<bool> {
        let _rt = runtime().enter();
        Ok(self.lock().replace_book(&book_id(&old)?, &book_id(&new)?)?)
    }

    /// `everywhere`: from all our devices that sync, too.
    pub fn remove_book(&self, id: String, everywhere: bool) -> Result<()> {
        let _rt = runtime().enter();
        let (id, mut e) = (book_id(&id)?, self.lock());
        match everywhere {
            true => e.remove_book_everywhere(&id)?,
            false => e.remove_book(&id)?,
        }
        Ok(())
    }

    /// The place of the open book before it closes, for our other devices too.
    pub fn set_book_place(&self, book: Arc<OpenBook>, chapter: u32, paragraph: u32) -> Result<()> {
        let _rt = runtime().enter();
        let place = Place { chapter, paragraph };
        let mut e = self.lock();
        book.follow(|f| f.keep(&mut e, &book.id, place))?;
        e.share_places();
        Ok(())
    }

    /// Once a second, the open book being at this place. `false`: it was
    /// removed on another device.
    pub fn follow_book(&self, book: Arc<OpenBook>, chapter: u32, paragraph: u32) -> bool {
        let place = Place { chapter, paragraph };
        let mut e = self.lock();
        book.follow(|f| f.tick(&mut e, &book.id, place))
    }

    /// Adds a bookmark, or takes the one there away.
    pub fn switch_bookmark(&self, book: Arc<OpenBook>, chapter: u32, paragraph: u32) -> Result<()> {
        let words = book.at(chapter)?.words(paragraph as usize);
        let place = Place { chapter, paragraph };
        self.lock().switch_bookmark(&book.id, place, &words)?;
        Ok(())
    }

    pub fn highlights(&self, book: Arc<OpenBook>) -> Vec<HighlightView> {
        let e = self.lock();
        let info = e.books_here().iter().find(|b| b.id == book.id);
        let all = info.into_iter().flat_map(BookInfo::highlights);
        all.map(|h| HighlightView {
            chapter: h.chapter,
            from: h.from.into(),
            to: h.to.into(),
            colour: h.colour,
            note: h.note.clone(),
        })
        .collect()
    }

    pub fn set_highlight(&self, book: Arc<OpenBook>, highlight: HighlightView) -> Result<()> {
        let _rt = runtime().enter();
        Ok(self.lock().set_highlight(&book.id, highlight.into())?)
    }

    pub fn remove_highlight(&self, book: Arc<OpenBook>, highlight: HighlightView) -> Result<()> {
        let _rt = runtime().enter();
        let gone = highlight.into();
        Ok(self.lock().remove_highlight(&book.id, &gone)?)
    }

    /// Text of the open book as a quote for the message field.
    pub fn quote_book(
        &self,
        book: Arc<OpenBook>,
        chapter: u32,
        from: TextPlace,
        to: TextPlace,
    ) -> Result<String> {
        let c = book.at(chapter)?;
        let e = self.lock();
        let info = e.books_here().iter().find(|b| b.id == book.id);
        let info = info.ok_or_else(|| String::from("this book is gone"))?;
        Ok(info.quote(&c.title, &c.text(from.into(), to.into()))?)
    }

    /// Whether to offer to look for this message's quote in our books.
    pub fn has_quote(&self, text: String) -> bool {
        self.lock().books_on && quoted(&text).is_some()
    }

    /// Looks for it, off this thread; `quote_answer` says how it went.
    pub fn find_quote(&self, text: String) -> Result<()> {
        let search = self.lock().find_quote(&text)?;
        *self.quoting.lock().unwrap_or_else(PoisonError::into_inner) = Some(search);
        Ok(())
    }

    /// `None`: still looking.
    pub fn quote_answer(&self) -> Result<Option<QuoteAnswer>> {
        let quoting = self.quoting.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(done) = quoting.as_ref().and_then(|q| q.poll()) else {
            return Ok(None);
        };
        let found = done?;
        Ok(Some(match found {
            Some((id, f)) => QuoteAnswer {
                book: Some(hex(&id)),
                place: CharPlace {
                    chapter: f.place.chapter,
                    paragraph: f.place.paragraph,
                    into: f.at,
                },
                len: f.len,
            },
            None => QuoteAnswer {
                book: None,
                place: CharPlace {
                    chapter: 0,
                    paragraph: 0,
                    into: 0,
                },
                len: 0,
            },
        }))
    }

    pub fn stop_quote(&self) {
        *self.quoting.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// `dark`: the app's theme is.
    pub fn book_look(&self, dark: bool) -> BookLook {
        let e = self.lock();
        let colours = e.book_colours();
        let style = e.book_style();
        BookLook {
            line: style.line(),
            spacing: style.spacing.name().into(),
            margins: style.margins.pick([0, 1, 2]),
            margins_name: style.margins.name().into(),
            justified: style.justified,
            font: match style.font {
                BookFont::Sans => BookFace::Sans,
                BookFont::Serif => BookFace::Serif,
                BookFont::Mono => BookFace::Mono,
            },
            size: e.book_size(),
            colours: colours.name().into(),
            back: colours.pair().map(|(back, _)| back),
            text: colours.pair().map(|(_, text)| text),
            accent: colours.accent(),
            highlights: (0..)
                .zip(HIGHLIGHT_NAMES)
                .map(|(n, name)| HighlightColour {
                    name: name.into(),
                    back: colours.highlight(n, dark),
                })
                .collect(),
        }
    }

    /// A step up or down, within the limits.
    pub fn resize_book(&self, larger: bool) -> Result<()> {
        let mut e = self.lock();
        let size = e.book_size();
        let size = if larger { size + 2 } else { size - 2 };
        match BOOK_SIZES.contains(&size) {
            true => Ok(e.set_book_size(size)?),
            false => Ok(()),
        }
    }

    pub fn change_book_look(&self, what: BookLookStep) -> Result<()> {
        let mut e = self.lock();
        let mut style = e.book_style();
        match what {
            BookLookStep::Spacing => style.spacing = style.spacing.next(),
            BookLookStep::Margins => style.margins = style.margins.next(),
            BookLookStep::Justified => style.justified = !style.justified,
            BookLookStep::Font => style.font = style.font.next(),
        }
        Ok(e.set_book_style(style)?)
    }

    /// The order of the list: "recent", "title" or "author".
    pub fn book_order(&self) -> String {
        self.lock().book_order().name().into()
    }

    pub fn next_book_order(&self) -> Result<()> {
        let mut e = self.lock();
        let next = e.book_order().next();
        Ok(e.set_book_order(next)?)
    }

    pub fn next_book_colours(&self) -> Result<()> {
        let mut e = self.lock();
        let next: BookColours = e.book_colours().next();
        Ok(e.set_book_colours(next)?)
    }
}
