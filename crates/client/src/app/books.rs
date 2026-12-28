//! ADR-102: the Books section: the list, adding a book, and reading one, by
//! pages since ADR-104.

use std::cell::Cell;

use termchat_engine::books::Paragraph;
use termchat_engine::engine::{AddingBook, BookId, BookInfo, Follow, Place};
use termchat_engine::pages::{Pages, Search, Spot};
use termchat_engine::picture::reencode;

use super::*;

/// A wheel or a touchpad sends many events for one move: it is one page, and
/// the next move comes after this pause.
const WHEEL_PAUSE: Duration = Duration::from_millis(150);

/// The open book.
pub struct Reading {
    pub id: BookId,
    pub title: String,
    pub pages: RefCell<Pages>,
    /// The width and height the page was laid out for.
    pub size: Cell<(u16, usize)>,
    pub over: Option<Over>,
    /// What went wrong, until the next key: the window covers the status.
    pub says: String,
    /// The words typed, those looked for last, and what they found.
    pub words: Input,
    looked: Input,
    pub search: Search,
    /// ADR-103.
    pub follow: Follow,
    wheel: Option<Instant>,
}

/// What stands over the page.
pub enum Over {
    /// With the chosen row beside it.
    List(List, usize),
    /// The number of a page to go to.
    Page(Input),
    Note(Note),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum List {
    Contents,
    Bookmarks,
    Search,
}

/// A footnote: which one of the page, where it stands in the book, its text.
pub struct Note {
    pub at: usize,
    place: Place,
    pub text: Vec<Paragraph>,
}

impl Reading {
    fn place(&self) -> Place {
        self.pages.borrow().place()
    }

    fn keep(&mut self, engine: &mut Engine) -> Result<(), String> {
        let place = self.place();
        self.follow.keep(engine, &self.id, place)
    }

    /// Enter looks for the words typed, or goes to the place chosen.
    pub fn to_look_for(&self) -> bool {
        self.words != self.looked
    }

    pub fn paste(&mut self, text: &str) {
        match &mut self.over {
            Some(Over::List(List::Search, _)) => self.words.insert(text),
            Some(Over::Page(number)) => number.insert(text),
            _ => {}
        }
    }

    /// The footnote number `at` of this page.
    fn open_note(&mut self, at: usize) -> Result<(), String> {
        let pages = self.pages.get_mut();
        let n = pages.notes().get(at).copied();
        let (place, text) = pages.reader.note(n.ok_or("no footnotes on this page")?)?;
        self.over = Some(Over::Note(Note { at, place, text }));
        Ok(())
    }
}

impl Main {
    pub fn book(&self, id: &BookId) -> Option<&BookInfo> {
        self.engine.books_here().iter().find(|b| b.id == *id)
    }

    /// The list: books that are here, then those only on our other devices.
    pub fn books_listed(&self) -> impl Iterator<Item = &BookInfo> {
        let here = self.engine.books_here().iter();
        here.chain(self.engine.books_elsewhere())
    }

    /// The bookmarks of the page that is open.
    pub fn marks_here(&self, r: &Reading) -> Vec<Place> {
        let pages = r.pages.borrow();
        let marks = self.book(&r.id).map_or(&[][..], |b| &b.bookmarks);
        let places = marks.iter().map(|m| m.place);
        places.filter(|place| pages.has(*place)).collect()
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
        self.adding = Some(AddingBook::start(self.engine.begin_book()?, read, reencode));
        Ok(())
    }

    /// Takes in the book that was being added, once it is ready.
    pub fn finish_book(&mut self) {
        // Only over the list: elsewhere a letter being typed would answer it.
        if matches!(self.popup, Some(Popup::Books(_)))
            && let Some((title, old, new)) = self.book_again.take()
        {
            self.popup = Some(Popup::ReplaceBook(title, old, new));
        }
        let Some(done) = self.adding.as_ref().and_then(AddingBook::finished) else {
            return;
        };
        self.adding = None;
        match done.and_then(|book| self.engine.add_book(book)) {
            Ok(id) => {
                let title = self.book(&id).map_or("", |b| &b.title).to_string();
                self.status = format!("added to Books: {title}");
                if let Some(old) = self.engine.book_twin(&id) {
                    self.status = format!("this book is here already, look in Books: {title}");
                    self.book_again = Some((title, old, id));
                }
            }
            Err(e) if matches!(self.popup, None | Some(Popup::Books(_))) => {
                self.popup = Some(Popup::Notice(e));
            }
            Err(e) => self.status = e,
        }
    }

    /// The place in the open book, before it closes.
    pub fn save_place(&mut self) {
        if let Some(Popup::Book(r)) = &mut self.popup {
            if let Err(e) = r.keep(&mut self.engine) {
                self.status = e;
            }
            self.engine.share_places();
        }
    }

    /// ADR-103: what our other devices did to the open book, and our place
    /// in it once the reader stops moving.
    pub fn follow_book(&mut self) {
        if let Some(Popup::Book(r)) = &mut self.popup {
            if let Err(e) = r.search.poll() {
                // Enter tries again.
                r.looked = Input::default();
                r.says = e;
            }
            let place = r.place();
            if !r.follow.tick(&mut self.engine, &r.id, place) {
                self.popup = Some(Popup::Books(0));
                self.status = "this book was removed on your other device".into();
            }
        }
    }

    fn open_book(&mut self, id: BookId) -> Result<Popup, String> {
        let reader = self.engine.open_book(&id)?;
        let info = self.book(&id).ok_or("this book is gone")?;
        let (title, place) = (info.title.clone(), info.place);
        Ok(Popup::Book(Box::new(Reading {
            id,
            title,
            pages: RefCell::new(Pages::open(reader, place)?),
            size: Cell::default(),
            over: None,
            says: String::new(),
            words: Input::default(),
            looked: Input::default(),
            search: Search::default(),
            follow: Follow::new(place),
            wheel: None,
        })))
    }

    pub fn on_books_key(&mut self, at: usize, k: KeyEvent) -> Option<Popup> {
        let here = self.engine.books_here().len();
        let last = self.books_listed().count().saturating_sub(1);
        // The list may have got shorter on another device.
        let at = at.min(last);
        let chosen = self.books_listed().nth(at);
        let chosen = chosen.map(|b| (b.id, b.title.clone()));
        match (k.code, chosen) {
            (KeyCode::Esc, _) => None,
            (KeyCode::Up, _) => Some(Popup::Books(at.saturating_sub(1))),
            (KeyCode::Down, _) => Some(Popup::Books((at + 1).min(last))),
            (KeyCode::Char('a'), _) => Some(Popup::Form(Form::new(Kind::AddBook))),
            (KeyCode::Char('x'), _) if self.adding.take().is_some() => {
                self.status = "the book was not added".into();
                Some(Popup::Books(at))
            }
            (KeyCode::Char('x'), _) if self.engine.getting_book().is_some() => {
                self.status = match self.engine.stop_book() {
                    Ok(()) => "stopped: the book stays on your other device".into(),
                    Err(e) => e,
                };
                Some(Popup::Books(at))
            }
            (KeyCode::Char('s'), _) if self.engine.has_linked_device() => {
                let on = !self.engine.books_sync();
                Some(match self.engine.set_books_sync(on) {
                    Ok(()) => Popup::Books(at),
                    Err(e) => Popup::Notice(e),
                })
            }
            (KeyCode::Char('d'), Some((id, title))) => {
                Some(Popup::RemoveBook(id, title, at >= here))
            }
            (KeyCode::Enter, Some((id, _))) if at >= here => {
                Some(match self.engine.get_book(&id) {
                    Ok(()) => Popup::Books(at),
                    Err(e) => Popup::Notice(e),
                })
            }
            (KeyCode::Enter, Some((id, _))) => {
                Some(self.open_book(id).unwrap_or_else(Popup::Notice))
            }
            _ => Some(Popup::Books(at)),
        }
    }

    pub fn on_remove_book_key(
        &mut self,
        id: BookId,
        title: String,
        everywhere: bool,
        code: KeyCode,
    ) -> Popup {
        match code {
            KeyCode::Char('y') => {
                let (done, said) = match everywhere {
                    true => (
                        self.engine.remove_book_everywhere(&id),
                        "the book is removed from all your devices",
                    ),
                    false => (self.engine.remove_book(&id), "the book is removed"),
                };
                self.status = done.map_or_else(|e| e, |()| said.into());
                Popup::Books(0)
            }
            KeyCode::Char('e') if self.engine.books_sync() => Popup::RemoveBook(id, title, true),
            KeyCode::Esc => Popup::Books(0),
            _ => Popup::RemoveBook(id, title, everywhere),
        }
    }

    /// ADR-104: `new` takes the place and bookmarks of `old`, which goes.
    pub fn on_replace_book_key(
        &mut self,
        (title, old, new): (String, BookId, BookId),
        code: KeyCode,
    ) -> Popup {
        self.status = match code {
            KeyCode::Char('y') => match self.engine.replace_book(&old, &new) {
                Ok(true) => format!("replaced: {title}"),
                Ok(false) => "the two copies differ, so both stay".into(),
                Err(e) => e,
            },
            KeyCode::Esc => "both copies stay".into(),
            _ => return Popup::ReplaceBook(title, old, new),
        };
        Popup::Books(0)
    }

    pub fn on_book_key(&mut self, mut r: Box<Reading>, k: KeyEvent) -> Option<Popup> {
        r.says.clear();
        let done = match r.over.take() {
            Some(Over::List(list, at)) => self.on_book_list_key(&mut r, list, at, k),
            Some(Over::Page(number)) => self.on_page_number_key(&mut r, number, k),
            Some(Over::Note(note)) => match k.code {
                KeyCode::Esc => Ok(()),
                KeyCode::Enter => {
                    let to = note.place;
                    self.move_book(&mut r, |p| p.jump(to.chapter, to.into(), 0))
                }
                KeyCode::Char('f') => {
                    let next = note.at + 1;
                    let all = r.pages.get_mut().notes().len();
                    r.open_note(if next < all { next } else { 0 })
                }
                _ => {
                    r.over = Some(Over::Note(note));
                    Ok(())
                }
            },
            None if k.code == KeyCode::Esc => {
                let books = self.engine.books_here();
                let at = books.iter().position(|b| b.id == r.id).unwrap_or(0);
                self.popup = Some(Popup::Book(r));
                self.save_place();
                return Some(Popup::Books(at));
            }
            None => self.on_page_key(&mut r, k.code),
        };
        if let Err(e) = done {
            r.says = e;
        }
        Some(Popup::Book(r))
    }

    fn on_page_key(&mut self, r: &mut Reading, code: KeyCode) -> Result<(), String> {
        let list = |list, at| Some(Over::List(list, at));
        match code {
            KeyCode::Right | KeyCode::Down | KeyCode::PageDown | KeyCode::Char(' ') => {
                return self.move_book(r, |p| p.turn(1));
            }
            KeyCode::Left | KeyCode::Up | KeyCode::PageUp => {
                return self.move_book(r, |p| p.turn(-1));
            }
            KeyCode::Char(c @ ('[' | ']')) => {
                let by = if c == '[' { -1 } else { 1 };
                return self.move_book(r, |p| match p.chapter_beside(by) {
                    Some(chapter) => p.jump(chapter, Spot::default(), 0),
                    None => Ok(()),
                });
            }
            KeyCode::Char('t') => r.over = list(List::Contents, r.place().chapter as usize),
            KeyCode::Char('m') => r.over = list(List::Bookmarks, 0),
            KeyCode::Char('/') => r.over = list(List::Search, 0),
            KeyCode::Char('p') => r.over = Some(Over::Page(Input::default())),
            KeyCode::Char('u') => return self.move_book(r, Pages::go_back),
            KeyCode::Char('b') => return self.mark_page(r),
            KeyCode::Char('f') => return r.open_note(0),
            // A press on a footnote's mark.
            KeyCode::Char(c @ '1'..='9') => return r.open_note(c as usize - '1' as usize),
            KeyCode::Char('g') => {
                if let Some(to) = r.follow.away.take() {
                    return self.move_book(r, |p| p.jump(to.chapter, to.into(), 0));
                }
            }
            KeyCode::Char('c') => {
                let next = self.engine.book_colours().next();
                self.engine.set_book_colours(next)?;
                self.status = format!("colours: {}", next.name());
            }
            _ => {}
        }
        Ok(())
    }

    fn mark_page(&mut self, r: &Reading) -> Result<(), String> {
        let here = self.marks_here(r);
        if here.is_empty() {
            let place = r.place();
            let words = r.pages.borrow().text.words(place.paragraph as usize);
            self.engine.switch_bookmark(&r.id, place, &words)?;
            self.status = "bookmark added".into();
        }
        for place in here {
            self.engine.switch_bookmark(&r.id, place, "")?;
            self.status = "bookmark removed".into();
        }
        Ok(())
    }

    fn on_page_number_key(
        &mut self,
        r: &mut Reading,
        mut number: Input,
        k: KeyEvent,
    ) -> Result<(), String> {
        if k.code == KeyCode::Esc {
            return Ok(());
        }
        if !number.on_key(k) {
            r.over = Some(Over::Page(number));
            return Ok(());
        }
        let last = r.pages.get_mut().reader.pages();
        match number.trim().parse() {
            Ok(n) if (1..=last).contains(&n) => self.move_book(r, |p| p.jump_to_page(n)),
            _ => {
                r.over = Some(Over::Page(number));
                Err(format!("a number from 1 to {last}"))
            }
        }
    }

    fn on_book_list_key(
        &mut self,
        r: &mut Reading,
        list: List,
        at: usize,
        k: KeyEvent,
    ) -> Result<(), String> {
        let marks = self.book(&r.id).map_or(&[][..], |b| &b.bookmarks);
        let found = r.search.found.as_deref().unwrap_or_default();
        let rows = match list {
            List::Contents => r.pages.borrow().reader.chapter_titles().len(),
            List::Bookmarks => marks.len(),
            List::Search => found.len(),
        };
        let page = r.size.get().1.max(1);
        let mut to = match k.code {
            KeyCode::Up => at.saturating_sub(1),
            KeyCode::Down => at + 1,
            KeyCode::PageUp => at.saturating_sub(page),
            KeyCode::PageDown => at + page,
            _ => at,
        };
        match k.code {
            KeyCode::Esc => return Ok(()),
            KeyCode::Enter if list == List::Search && r.to_look_for() => {
                r.looked = r.words.clone();
                let reader = self.engine.open_book(&r.id)?;
                r.search = Search::start(reader, r.words.to_string());
                to = 0;
            }
            KeyCode::Enter => {
                let place = match list {
                    List::Contents => u32::try_from(at).ok().map(|n| (n, Spot::default(), 0)),
                    List::Bookmarks => {
                        (marks.get(at)).map(|m| (m.place.chapter, m.place.into(), 0))
                    }
                    List::Search => found.get(at).map(|f| {
                        let paragraph = f.place.paragraph;
                        (
                            f.place.chapter,
                            Spot {
                                paragraph,
                                into: f.at,
                            },
                            f.len,
                        )
                    }),
                };
                if let Some((chapter, spot, len)) = place {
                    return self.move_book(r, |p| p.jump(chapter, spot, len));
                }
            }
            KeyCode::Char('d') if list == List::Bookmarks => {
                if let Some(place) = marks.get(at).map(|m| m.place) {
                    self.engine.switch_bookmark(&r.id, place, "")?;
                    to = to.min(rows.saturating_sub(2));
                }
            }
            _ if list == List::Search && to == at => {
                r.words.on_key(k);
            }
            _ => to = to.min(rows.saturating_sub(1)),
        }
        r.over = Some(Over::List(list, to));
        Ok(())
    }

    /// Another chapter: the place is kept.
    fn move_book(
        &mut self,
        r: &mut Reading,
        go: impl FnOnce(&mut Pages) -> Result<(), String>,
    ) -> Result<(), String> {
        let from = r.place().chapter;
        go(r.pages.get_mut())?;
        match r.place().chapter == from {
            true => Ok(()),
            false => r.keep(&mut self.engine),
        }
    }

    pub fn wheel_in_book(&mut self, r: &mut Reading, by: i32) {
        let moving = r.wheel.is_some_and(|at| at.elapsed() < WHEEL_PAUSE);
        r.wheel = Some(Instant::now());
        if !moving
            && r.over.is_none()
            && let Err(e) = self.move_book(r, |p| p.turn(by))
        {
            r.says = e;
        }
    }

    /// The Books setting was switched off: `erase` or keep them.
    pub fn books_off(&mut self, erase: bool, s: &mut Settings) {
        (self.adding, self.book_again) = (None, None);
        if let Err(e) = self.engine.books_off(erase) {
            self.status = e;
            return;
        }
        s.books = false;
        if let Err(e) = s.save(&settings::path(&self.path)) {
            self.status = format!("cannot save settings: {e}");
        }
    }
}
