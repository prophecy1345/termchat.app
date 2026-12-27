//! ADR-102: the Books section: the list, adding a book, and reading one.

use termchat_engine::books::{Chapter, Kind as Line, Paragraph};
use termchat_engine::engine::{AddingBook, BookId, BookInfo, BookReader, Place};

use super::*;

/// The open book.
pub struct Reading {
    pub id: BookId,
    pub title: String,
    pub reader: BookReader,
    pub at: u32,
    pub chapter: Chapter,
    pub list: Option<(List, usize)>,
    pub page: RefCell<Page>,
}

/// What stands over the text, with the chosen row beside it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum List {
    Contents,
    Bookmarks,
}

/// Where the chapter stands on the screen, known once it is drawn.
#[derive(Default)]
pub struct Page {
    width: u16,
    height: usize,
    /// The row each paragraph starts on, then the end of the chapter.
    starts: Vec<usize>,
    top: usize,
    /// Where to stand when it is laid out; past the end: the last page.
    paragraph: usize,
}

impl Page {
    fn at(paragraph: u32) -> RefCell<Self> {
        RefCell::new(Self {
            paragraph: paragraph as usize,
            ..Self::default()
        })
    }

    /// Lays the chapter out again if the size changed. The paragraph to draw
    /// from, and how many of its rows are above the page.
    pub fn lay_out(
        &mut self,
        width: u16,
        height: usize,
        rows: impl Iterator<Item = usize>,
    ) -> (usize, usize) {
        if self.width != width {
            self.paragraph = self.paragraph();
            self.width = width;
            let mut end = 0;
            self.starts = vec![0];
            self.starts.extend(rows.map(|n| {
                end += n;
                end
            }));
            let paragraphs = self.starts.len() - 1;
            self.top = match self.starts.get(self.paragraph) {
                Some(row) if self.paragraph < paragraphs => *row,
                _ => end.saturating_sub(height),
            };
        }
        self.height = height;
        let first = self.paragraph();
        (
            first,
            self.top - self.starts.get(first).unwrap_or(&self.top),
        )
    }

    /// The paragraph at the top.
    fn paragraph(&self) -> usize {
        match self.starts.len() {
            0 => self.paragraph,
            n => self.starts[..n - 1]
                .partition_point(|row| *row <= self.top)
                .saturating_sub(1),
        }
    }

    /// Moves by rows. `Some`: past this end of the chapter.
    fn scroll(&mut self, by: isize) -> Option<isize> {
        let end = *self.starts.last()?;
        if by > 0 && self.top + self.height >= end {
            return Some(1);
        }
        if by < 0 && self.top == 0 {
            return Some(-1);
        }
        let last = end.saturating_sub(self.height).max(self.top);
        self.top = self.top.saturating_add_signed(by).min(last);
        None
    }
}

impl Reading {
    /// The first paragraph with words on the page: the empty row after the
    /// one before may stand above it.
    fn first(&self) -> usize {
        let page = self.page.borrow();
        let n = page.paragraph();
        let only_its_gap = page.starts.get(n + 1) == Some(&(page.top + 1))
            && n + 1 < self.chapter.paragraphs.len()
            && self.chapter.paragraphs.get(n).is_some_and(spaced);
        n + usize::from(only_its_gap)
    }

    fn place(&self) -> Place {
        Place {
            chapter: self.at,
            paragraph: u32::try_from(self.first()).unwrap_or(u32::MAX),
        }
    }

    fn go(&mut self, to: Place) -> Result<(), String> {
        if to.chapter != self.at {
            self.chapter = self.reader.chapter(to.chapter)?;
            self.at = to.chapter;
        }
        self.page = Page::at(to.paragraph);
        Ok(())
    }

    /// The first words of the page, or the chapter's name.
    fn words(&self) -> String {
        let texts = self.chapter.paragraphs.iter().skip(self.first());
        texts
            .map(|p| match p {
                Paragraph::Text { spans, .. } => spans.iter().map(|s| s.text.as_str()).collect(),
                Paragraph::Picture(_) => String::new(),
            })
            .find(|t: &String| !t.trim().is_empty())
            .unwrap_or_else(|| self.chapter.title.clone())
    }
}

/// Whether an empty row follows this paragraph.
pub fn spaced(p: &Paragraph) -> bool {
    match p {
        Paragraph::Text { kind, spans } => *kind != Line::Verse && !spans.is_empty(),
        Paragraph::Picture(_) => true,
    }
}

impl Main {
    pub fn book(&self, id: &BookId) -> Option<&BookInfo> {
        self.engine.books_here().iter().find(|b| b.id == *id)
    }

    /// Whether the page that is open has a bookmark.
    pub fn marked_here(&self, r: &Reading) -> bool {
        let place = r.place();
        self.book(&r.id)
            .is_some_and(|b| b.bookmarks.iter().any(|m| m.place == place))
    }

    /// Whether message `m` of the open chat is a document for Books.
    pub fn book_here(&self, m: usize) -> bool {
        self.engine.books_on
            && self.group_index().is_none()
            && self.engine.has_book(self.selected, m)
    }

    pub fn books_window(&mut self) -> Popup {
        match self.engine.books() {
            Ok(_) => Popup::Books(0),
            Err(e) => Popup::Notice(e),
        }
    }

    /// One book at a time: the pictures of one can take a second or more.
    pub fn start_book(
        &mut self,
        read: impl FnOnce() -> Result<zeroize::Zeroizing<Vec<u8>>, String> + Send + 'static,
    ) -> Result<(), String> {
        if self.adding.is_some() {
            return Err("another book is being added".into());
        }
        self.adding = Some(AddingBook::start(self.engine.begin_book()?, read));
        Ok(())
    }

    /// Takes in the book that was being added, once it is ready.
    pub fn finish_book(&mut self) {
        let Some(done) = self.adding.as_ref().and_then(AddingBook::finished) else {
            return;
        };
        self.adding = None;
        match done.and_then(|book| self.engine.add_book(book)) {
            Ok(id) => {
                let title = self.book(&id).map_or("", |b| &b.title);
                self.status = format!("added to Books: {title}");
            }
            Err(e) if matches!(self.popup, None | Some(Popup::Books(_))) => {
                self.popup = Some(Popup::Notice(e));
            }
            Err(e) => self.status = e,
        }
    }

    /// The place in the open book, before it closes.
    pub fn save_place(&mut self) {
        if let Some(Popup::Book(r)) = &self.popup
            && let Err(e) = self.engine.set_place(&r.id, r.place())
        {
            self.status = e;
        }
    }

    fn open_book(&mut self, id: BookId) -> Result<Popup, String> {
        let info = self.book(&id).ok_or("this book is gone")?;
        let (title, place) = (info.title.clone(), info.place);
        let mut reader = self.engine.open_book(&id)?;
        Ok(Popup::Book(Box::new(Reading {
            id,
            title,
            at: place.chapter,
            chapter: reader.chapter(place.chapter)?,
            reader,
            list: None,
            page: Page::at(place.paragraph),
        })))
    }

    pub fn on_books_key(&mut self, at: usize, k: KeyEvent) -> Option<Popup> {
        let books = self.engine.books_here();
        let last = books.len().saturating_sub(1);
        let chosen = books.get(at).map(|b| (b.id, b.title.clone()));
        match (k.code, chosen) {
            (KeyCode::Esc, _) => None,
            (KeyCode::Up, _) => Some(Popup::Books(at.saturating_sub(1))),
            (KeyCode::Down, _) => Some(Popup::Books((at + 1).min(last))),
            (KeyCode::Char('a'), _) => Some(Popup::Form(Form::new(Kind::AddBook))),
            (KeyCode::Char('x'), _) if self.adding.take().is_some() => {
                self.status = "the book was not added".into();
                Some(Popup::Books(at))
            }
            (KeyCode::Char('d'), Some((id, title))) => Some(Popup::RemoveBook(id, title)),
            (KeyCode::Enter, Some((id, _))) => {
                Some(self.open_book(id).unwrap_or_else(Popup::Notice))
            }
            _ => Some(Popup::Books(at)),
        }
    }

    pub fn on_book_key(&mut self, mut r: Box<Reading>, k: KeyEvent) -> Option<Popup> {
        if let Some((list, at)) = r.list {
            self.on_book_list_key(&mut r, list, at, k.code);
            return Some(Popup::Book(r));
        }
        let page = isize::try_from(r.page.borrow().height.max(2) - 1).unwrap_or(1);
        match k.code {
            KeyCode::Up => self.move_book(&mut r, -1),
            KeyCode::Down => self.move_book(&mut r, 1),
            KeyCode::PageUp => self.move_book(&mut r, -page),
            KeyCode::PageDown | KeyCode::Char(' ') => self.move_book(&mut r, page),
            KeyCode::Left => self.go_to_chapter(&mut r, -1, 0),
            KeyCode::Right => self.go_to_chapter(&mut r, 1, 0),
            KeyCode::Char('t') => r.list = Some((List::Contents, r.at as usize)),
            KeyCode::Char('m') => r.list = Some((List::Bookmarks, 0)),
            KeyCode::Char('b') => {
                match (self.engine).switch_bookmark(&r.id, r.place(), &r.words()) {
                    Ok(true) => self.status = "bookmark added".into(),
                    Ok(false) => self.status = "bookmark removed".into(),
                    Err(e) => self.status = e,
                }
            }
            KeyCode::Char('c') => {
                let next = self.engine.book_colours().next();
                self.status = match self.engine.set_book_colours(next) {
                    Ok(()) => format!("colours: {}", next.name()),
                    Err(e) => e,
                };
            }
            KeyCode::Esc => {
                let books = self.engine.books_here();
                let at = books.iter().position(|b| b.id == r.id).unwrap_or(0);
                self.popup = Some(Popup::Book(r));
                self.save_place();
                return Some(Popup::Books(at));
            }
            _ => {}
        }
        Some(Popup::Book(r))
    }

    fn on_book_list_key(&mut self, r: &mut Reading, list: List, at: usize, code: KeyCode) {
        let marks = self.book(&r.id).map_or(&[][..], |b| &b.bookmarks);
        let rows = match list {
            List::Contents => r.reader.chapter_titles().len(),
            List::Bookmarks => marks.len(),
        };
        let page = r.page.borrow().height.max(1);
        let to = match list {
            List::Contents => u32::try_from(at).ok().map(|chapter| Place {
                chapter,
                paragraph: 0,
            }),
            List::Bookmarks => marks.get(at).map(|m| m.place),
        };
        let mut at = match code {
            KeyCode::Up => at.saturating_sub(1),
            KeyCode::Down => at + 1,
            KeyCode::PageUp => at.saturating_sub(page),
            KeyCode::PageDown => at + page,
            _ => at,
        };
        match code {
            KeyCode::Esc => return r.list = None,
            KeyCode::Enter => {
                r.list = None;
                if let Some(to) = to {
                    self.go_in_book(r, to);
                }
                return;
            }
            KeyCode::Char('d') if list == List::Bookmarks => {
                if let Some(place) = to
                    && let Err(e) = self.engine.switch_bookmark(&r.id, place, "")
                {
                    self.status = e;
                }
                let left = self.book(&r.id).map_or(0, |b| b.bookmarks.len());
                at = at.min(left.saturating_sub(1));
            }
            _ => at = at.min(rows.saturating_sub(1)),
        }
        r.list = Some((list, at));
    }

    /// By rows; past the end of a chapter, into the next one.
    pub fn move_book(&mut self, r: &mut Reading, by: isize) {
        let past = r.page.borrow_mut().scroll(by);
        match past {
            Some(1) => self.go_to_chapter(r, 1, 0),
            Some(_) => self.go_to_chapter(r, -1, u32::MAX),
            None => {}
        }
    }

    fn go_to_chapter(&mut self, r: &mut Reading, by: i32, paragraph: u32) {
        let chapters = r.reader.chapter_titles().len();
        let to = r.at.checked_add_signed(by);
        if let Some(chapter) = to.filter(|n| (*n as usize) < chapters) {
            self.go_in_book(r, Place { chapter, paragraph });
        }
    }

    fn go_in_book(&mut self, r: &mut Reading, to: Place) {
        let moved = to.chapter != r.at;
        let done = r.go(to).and_then(|()| match moved {
            true => self.engine.set_place(&r.id, r.place()),
            false => Ok(()),
        });
        if let Err(e) = done {
            self.status = e;
        }
    }

    /// The Books setting was switched off: `erase` or keep them.
    pub fn books_off(&mut self, erase: bool, s: &mut Settings) {
        self.adding = None;
        if erase && let Err(e) = self.engine.erase_books() {
            self.status = e;
            return;
        }
        s.books = false;
        self.engine.books_on = false;
        if let Err(e) = s.save(&settings::path(&self.path)) {
            self.status = format!("cannot save settings: {e}");
        }
    }
}
