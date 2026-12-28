//! ADR-102: Books for the app. A foreign picture is decoded by the app's
//! isolated process; the engine only shrinks and writes anew its pixels.

use std::sync::{Arc, Mutex, PoisonError};

use termchat_engine::books::{Chapter, Kind, Paragraph};
use termchat_engine::engine::{
    AddingBook, BOOK_SIZES, BookColours, BookId, BookInfo, BookReader, Follow, Place,
};
use termchat_engine::{Engine, picture};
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
}

#[derive(uniffi::Record)]
pub struct BookSpan {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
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

/// A book open for reading. It holds the file key: free it on a lock.
#[derive(uniffi::Object)]
pub struct OpenBook {
    id: BookId,
    reader: Mutex<BookReader>,
    follow: Mutex<Follow>,
}

impl OpenBook {
    fn read<T>(&self, f: impl FnOnce(&mut BookReader) -> T) -> T {
        f(&mut self.reader.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn follow<T>(&self, f: impl FnOnce(&mut Follow) -> T) -> T {
        f(&mut self.follow.lock().unwrap_or_else(PoisonError::into_inner))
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
        let paragraphs = self.at(n)?.paragraphs.into_iter().map(|p| {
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
                        })
                        .collect(),
                    heading: kind == Kind::Heading,
                    quote: kind == Kind::Quote,
                    verse: kind == Kind::Verse,
                    spaced,
                },
            }
        });
        Ok(paragraphs.collect())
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
            Event::Note {
                text: format!("added to Books: {title}"),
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
        let mut e = self.lock();
        if !on {
            self.stop_book();
            // Kept books work without it; our other devices stop writing.
            let _ = e.set_books_sync(false);
        }
        if erase {
            e.erase_books()?;
        }
        Ok(e.set_books(on)?)
    }

    pub fn books(&self) -> Result<Vec<BookView>> {
        Ok(self.lock().books()?.iter().map(view).collect())
    }

    /// ADR-103: those only on our other devices, once `books` was read.
    pub fn books_elsewhere(&self) -> Vec<BookView> {
        self.lock().books_elsewhere().iter().map(view).collect()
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
        // After opening: that mends a place outside the book.
        let info = e.books_here().iter().find(|b| b.id == id);
        let place = info.map(|b| b.place).unwrap_or_default();
        let follow = Mutex::new(Follow::new(place));
        Ok(Arc::new(OpenBook { id, reader, follow }))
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

    pub fn book_look(&self) -> BookLook {
        let e = self.lock();
        let colours = e.book_colours();
        BookLook {
            size: e.book_size(),
            colours: colours.name().into(),
            back: colours.pair().map(|(back, _)| back),
            text: colours.pair().map(|(_, text)| text),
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

    pub fn next_book_colours(&self) -> Result<()> {
        let mut e = self.lock();
        let next: BookColours = e.book_colours().next();
        Ok(e.set_book_colours(next)?)
    }
}
