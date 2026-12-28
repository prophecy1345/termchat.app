//! ADR-102: the Books section: the list, and reading one book, by pages
//! since ADR-104 (`book_page`).

use eframe::egui::{self, Color32, RichText, vec2};
use termchat_engine::Engine;
use termchat_engine::books::Paragraph;
use termchat_engine::data;
use termchat_engine::engine::{
    AddingBook, BOOK_SIZES, BookColours, BookFont, BookId, BookInfo, BookOrder, BookStep,
    BookStyle, Follow, Found, HIGHLIGHT_NAMES, Highlight, MAX_HIGHLIGHT, Place,
};
use termchat_engine::icons::Icon;
use termchat_engine::pages::{Pages, Search, Spot};
use termchat_engine::picture::reencode;
use zeroize::Zeroizing;

use crate::book_page::{self, Face, Ink, Marks, Page, Touch};
use crate::chat::{Chat, Pal};
use crate::dialog::Dialog;
use crate::sprites;
use crate::synth::Raised;

/// The section is on screen: the list, or the open book.
#[derive(Default)]
pub struct Books {
    pub reading: Option<Reading>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum List {
    Contents,
    Bookmarks,
    Highlights,
    Search,
}

/// ADR-104: the text chosen on the page.
struct Chosen {
    mark: Highlight,
    /// It is this highlight, not a new one.
    old: Option<Highlight>,
    /// The note, while it is written.
    note: Option<String>,
}

pub struct Reading {
    id: BookId,
    title: String,
    pages: Pages,
    page: Page,
    list: Option<List>,
    /// The words typed, and what they found.
    words: String,
    search: Search,
    /// The footnote open over the page.
    note: Option<(Place, Vec<Paragraph>)>,
    /// The page of the book asked for, while that window is open.
    ask: Option<u32>,
    follow: Follow,
    chosen: Option<Chosen>,
    /// The highlights listed, and the first words of each.
    listed: (Vec<Highlight>, Vec<String>),
}

impl Reading {
    fn place(&self) -> Place {
        self.pages.place()
    }

    fn keep(&mut self, engine: &mut Engine) -> Result<(), String> {
        let place = self.place();
        self.follow.keep(engine, &self.id, place)
    }

    fn unselect(&mut self) {
        (self.chosen, self.page.anchor) = (None, None);
    }

    /// The text chosen, and the name of its chapter.
    fn text(&self) -> Option<String> {
        let mark = &self.chosen.as_ref()?.mark;
        Some(self.pages.text.text(mark.from, mark.to))
    }

    /// The page is in view again, whatever was over it.
    fn shut(&mut self) {
        (self.list, self.note, self.ask) = (None, None, None);
        self.unselect();
    }
}

/// What a press in the open book asks for.
enum Press {
    Close,
    Go(Place),
    Found(Place, Spot, u32),
    Page(u32),
    Back,
    Turn(i32),
    List(Option<List>),
    Note(u32),
    /// Sets or takes away the bookmark of this page.
    Ribbon,
    Unmark(Place),
    Search,
    Failed(String),
    Size(u8),
    Colours(BookColours),
    Style(BookStyle),
    Select(Spot, Spot),
    Choose(Highlight),
    Unselect,
    Copy,
    Quote,
    /// The chosen text, in this colour and with this note.
    Highlight(u8, String),
    Erase(Highlight),
}

impl Chat {
    fn book(&self, id: &BookId) -> Option<&BookInfo> {
        self.engine.books_here().iter().find(|b| b.id == *id)
    }

    /// The section takes the place of the open chat.
    pub(crate) fn open_books(&mut self) {
        self.leave_chat();
        match self.engine.books() {
            Ok(_) => self.books = Some(Books::default()),
            Err(e) => self.dialog = Some(Dialog::Notice(e)),
        }
    }

    pub(crate) fn close_books(&mut self) {
        self.save_place();
        self.books = None;
    }

    pub(crate) fn save_place(&mut self) {
        if let Some(r) = self.books.as_mut().and_then(|b| b.reading.as_mut()) {
            if let Err(e) = r.keep(&mut self.engine) {
                self.status = e;
            }
            self.engine.share_places();
        }
    }

    /// ADR-103, once a second: what our other devices did to the open book.
    pub(crate) fn follow_book(&mut self) {
        let Some(books) = &mut self.books else { return };
        if let Some(r) = &mut books.reading {
            let place = r.place();
            if !r.follow.tick(&mut self.engine, &r.id, place) {
                books.reading = None;
                self.status = "this book was removed on your other device".into();
            }
        }
    }

    /// One at a time: the pictures of a book can take a second or more.
    pub(crate) fn start_book(
        &mut self,
        read: impl FnOnce() -> Result<Zeroizing<Vec<u8>>, String> + Send + 'static,
    ) -> Result<(), String> {
        if self.adding.is_some() {
            return Err("another book is being added".into());
        }
        self.adding = Some(AddingBook::start(self.engine.begin_book()?, read, reencode));
        Ok(())
    }

    /// Takes in the book that was being added, once it is ready.
    pub(crate) fn finish_book(&mut self) {
        if let Some(done) = self.adding.as_ref().and_then(AddingBook::finished) {
            self.adding = None;
            match done.and_then(|book| self.engine.add_book(book)) {
                Ok(id) => {
                    let title = self.book(&id).map_or(String::new(), |b| b.title.clone());
                    self.status = format!("added to Books: {title}");
                    let twin = self.engine.book_twin(&id);
                    self.book_again = twin.map(|old| (title, old, id));
                }
                Err(e) if self.dialog.is_none() => self.dialog = Some(Dialog::Notice(e)),
                Err(e) => self.status = e,
            }
        }
        // It waits until the dialog that is open now closes.
        if self.dialog.is_none()
            && let Some((title, old, new)) = self.book_again.take()
        {
            self.dialog = Some(Dialog::ReplaceBook { title, old, new });
        }
    }

    /// ADR-104: the place of a quote, in one of our books.
    pub(crate) fn open_found(&mut self, id: BookId, f: &Found) -> Result<(), String> {
        self.open_books();
        let mut r = self.open_book(id)?;
        let spot = Spot {
            paragraph: f.place.paragraph,
            into: f.at,
        };
        // A jump: the way back is where the book was left.
        r.pages.jump(f.place.chapter, spot, f.len)?;
        self.books = Some(Books { reading: Some(r) });
        Ok(())
    }

    /// ADR-104: `new` takes the place and bookmarks of `old`, which goes.
    pub(crate) fn replace_book(&mut self, old: BookId, new: BookId) -> Result<(), String> {
        // The place read up to now moves along.
        self.save_place();
        if !self.engine.replace_book(&old, &new)? {
            return Err("The two copies differ, so both stay.".into());
        }
        let read = |r: &Reading| r.id == old;
        if (self.books.as_ref().and_then(|b| b.reading.as_ref())).is_some_and(read) {
            let reading = Some(self.open_book(new)?);
            self.books = Some(Books { reading });
        }
        Ok(())
    }

    /// The setting goes off: `erase` the books or keep them.
    pub(crate) fn books_off(&mut self, erase: bool) -> Result<(), String> {
        self.close_books();
        self.adding = None;
        self.engine.books_off(erase)
    }

    /// The section's row in the list, over the contacts. True: clicked.
    pub(crate) fn books_row(&self, ui: &mut egui::Ui, p: &Pal) -> bool {
        let fill = match self.books.is_some() {
            true => p.surface,
            false => Color32::TRANSPARENT,
        };
        let row = egui::Frame::new()
            .fill(fill)
            .corner_radius(p.round(4))
            .inner_margin(6)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.add_space(10.0);
                    sprites::icon(ui, Icon::Document, 1.0, p.accent);
                    ui.add_space(6.0);
                    ui.label(RichText::new("Books").monospace().color(p.text));
                });
            });
        row.response.interact(egui::Sense::click()).clicked()
    }

    pub(crate) fn books_pane(&mut self, ui: &mut egui::Ui, p: &Pal) {
        let Some(mut books) = self.books.take() else {
            return;
        };
        match &mut books.reading {
            None => {
                let open = egui::Frame::new()
                    .inner_margin(16)
                    .show(ui, |ui| self.book_list(ui, p))
                    .inner;
                if let Some(id) = open {
                    match self.open_book(id) {
                        Ok(r) => books.reading = Some(r),
                        Err(e) => self.dialog = Some(Dialog::Notice(e)),
                    }
                }
            }
            Some(r) => {
                if let Some(press) = self.read_book(ui, p, r)
                    && !self.on_book(r, press)
                {
                    books.reading = None;
                }
            }
        }
        self.books = Some(books);
    }

    fn open_book(&mut self, id: BookId) -> Result<Reading, String> {
        let reader = self.engine.open_book(&id)?;
        self.engine.book_opened(&id);
        let info = self.book(&id).ok_or("this book is gone")?;
        let (title, place) = (info.title.clone(), info.place);
        Ok(Reading {
            id,
            title,
            pages: Pages::open(reader, place)?,
            page: Page::default(),
            list: None,
            words: String::new(),
            search: Search::default(),
            note: None,
            ask: None,
            follow: Follow::new(place),
            chosen: None,
            listed: Default::default(),
        })
    }

    /// The list; the book to open.
    fn book_list(&mut self, ui: &mut egui::Ui, p: &Pal) -> Option<BookId> {
        ui.heading("Books");
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let percent = self.adding.as_ref().map(AddingBook::percent);
            if let Some(percent) = percent {
                ui.spinner();
                ui.label(format!("Adding a book… {percent}%"));
                if ui.button("Stop").raised().clicked() {
                    self.adding = None;
                    self.status = "the book was not added".into();
                }
            } else if ui.button("Add book").raised().clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter("FB2 and EPUB", &["fb2", "zip", "epub"])
                    .pick_file()
                && let Err(e) = self.start_book(move || Ok(data::read_document(&path)?.1.into()))
            {
                self.dialog = Some(Dialog::Notice(e));
            }
        });
        let small = |text: &str| RichText::new(text).small().color(p.dim);
        ui.label(small(
            "FB2, .fb2.zip or EPUB, up to 25 MiB. A book is copied here, encrypted. Its file \
             stays where it was: deleting it is up to you.",
        ));
        if !self.engine.is_primary() {
            ui.label(small(
                "Books on this device are not in the backup: the main device makes it.",
            ));
        }
        if self.engine.has_linked_device() {
            let mut sync = self.engine.books_sync();
            if ui.checkbox(&mut sync, "Sync with my devices").changed()
                && let Err(e) = self.engine.set_books_sync(sync)
            {
                self.dialog = Some(Dialog::Notice(e));
            }
            ui.label(small(
                "The list, places and bookmarks go by themselves, a book when you get it.",
            ));
        }
        let getting = self.engine.getting_book();
        if getting.is_some() {
            ui.label(small(
                "A book is on its way: keep termchat.app open on both devices.",
            ));
        }
        ui.add_space(8.0);
        let mut open = None;
        let mut remove = None;
        let mut get = None;
        let mut stop = false;
        let order = self.engine.book_order();
        let mut new = order;
        if self.engine.books_listed().len() > 1 {
            ui.horizontal(|ui| {
                ui.label(small("Order"));
                for o in BookOrder::ALL {
                    ui.selectable_value(&mut new, o, o.name());
                }
            });
        }
        if new != order
            && let Err(e) = self.engine.set_book_order(new)
        {
            self.status = e;
        }
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                let books = self.engine.books_listed();
                let (here, elsewhere) = books.split_at(self.engine.books_here().len());
                if books.is_empty() {
                    ui.label(RichText::new("No books yet.").color(p.dim));
                }
                for &b in here {
                    ui.horizontal(|ui| {
                        ui.set_height(30.0);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.link(RichText::new("Remove").color(p.dim)).clicked() {
                                remove = Some((b.id, b.title.clone(), false));
                            }
                            let row = egui::Button::new(RichText::new(name(b)).color(p.text))
                                .right_text("")
                                .truncate();
                            let size = [ui.available_width(), 30.0];
                            if ui.add_sized(size, row).raised().clicked() {
                                open = Some(b.id);
                            }
                        });
                    });
                }
                for &b in elsewhere {
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.link(RichText::new("Remove").color(p.dim)).clicked() {
                                remove = Some((b.id, b.title.clone(), true));
                            }
                            match getting.filter(|(id, _)| *id == b.id) {
                                Some((_, percent)) => {
                                    stop = ui.button("Stop").raised().clicked();
                                    ui.label(format!("{percent}%"));
                                }
                                None => {
                                    let button = egui::Button::new("Get");
                                    let button = ui.add_enabled(getting.is_none(), button);
                                    if button.raised().clicked() {
                                        get = Some(b.id);
                                    }
                                }
                            }
                            let mib = b.bytes().div_ceil(1 << 20);
                            ui.label(small(&format!("{mib} MiB, on another device")));
                            ui.with_layout(
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    let name = RichText::new(name(b)).color(p.dim);
                                    ui.add(egui::Label::new(name).truncate());
                                },
                            );
                        });
                    });
                }
            });
        if let Some((id, title, everywhere)) = remove {
            self.dialog = Some(Dialog::RemoveBook {
                id,
                title,
                everywhere,
            });
        }
        if let Some(id) = get
            && let Err(e) = self.engine.get_book(&id)
        {
            self.dialog = Some(Dialog::Notice(e));
        }
        if stop && let Err(e) = self.engine.stop_book() {
            self.status = e;
        }
        open
    }

    fn read_book(&self, ui: &mut egui::Ui, p: &Pal, r: &mut Reading) -> Option<Press> {
        let (size, colours) = (self.engine.book_size(), self.engine.book_colours());
        let style = self.engine.book_style();
        let face = Face { size, style };
        let marks = self.book(&r.id).map_or(&[][..], |b| &b.bookmarks);
        let mut press = None;
        egui::Frame::new()
            .fill(p.surface)
            .inner_margin(8)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    if ui.button("Close book").raised().clicked() {
                        press = Some(Press::Close);
                    }
                    ui.add(egui::Label::new(RichText::new(&r.title).strong()).truncate());
                });
                // ADR-103: the page does not jump by itself.
                if let Some(to) = r.follow.away {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("You read on another device").color(p.accent));
                        if ui.button("Go there").raised().clicked() {
                            r.follow.away = None;
                            press = Some(Press::Go(to));
                        }
                    });
                }
                ui.horizontal_wrapped(|ui| {
                    if let Some(name) = r.pages.back_name()
                        && ui.button(name).raised().clicked()
                    {
                        press = Some(Press::Back);
                    }
                    for (list, name) in [
                        (List::Contents, "Contents"),
                        (List::Bookmarks, "Bookmarks"),
                        (List::Highlights, "Highlights"),
                        (List::Search, "Search"),
                    ] {
                        let on = r.list == Some(list);
                        if ui.selectable_label(on, name).clicked() {
                            press = Some(Press::List((!on).then_some(list)));
                        }
                    }
                    if ui.button("Go to page").raised().clicked() {
                        r.ask = Some(r.pages.number().unwrap_or(1));
                    }
                    for (by, name, hint) in [(-2i8, "A−", "Smaller"), (2, "A+", "Larger")] {
                        let to = size.saturating_add_signed(by);
                        let button = egui::Button::new(name);
                        let on = BOOK_SIZES.contains(&to);
                        let button = ui.add_enabled(on, button).raised().on_hover_text(hint);
                        if button.clicked() {
                            press = Some(Press::Size(to));
                        }
                    }
                    let menu = egui::containers::menu::MenuConfig::new()
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
                    let mut new = (style, colours);
                    egui::containers::menu::MenuButton::new("Page look")
                        .config(menu)
                        .ui(ui, |ui| page_look(ui, &mut new));
                    if new.0 != style {
                        press = Some(Press::Style(new.0));
                    }
                    if new.1 != colours {
                        press = Some(Press::Colours(new.1));
                    }
                });
            });
        let rgb = |c: u32| {
            let [_, r, g, b] = c.to_be_bytes();
            Color32::from_rgb(r, g, b)
        };
        let (back, text) = (colours.pair()).map_or((p.bg, p.text), |(b, t)| (rgb(b), rgb(t)));
        let accent = colours.accent().map_or(p.accent, rgb);
        let ink = Ink { text, accent };
        ui.painter()
            .rect_filled(ui.available_rect_before_wrap(), 0, back);
        // Buttons and lists keep the theme's colours, but not on this page.
        ui.visuals_mut().override_text_color = Some(text);
        let info = self.book(&r.id);
        let highlights: Vec<_> = info.into_iter().flat_map(BookInfo::highlights).collect();
        let colour = |n: u8| rgb(colours.highlight(n, p.bg.intensity() < 0.5));
        if let Some(list) = r.list {
            if list == List::Highlights && !r.listed.0.iter().eq(highlights.iter().copied()) {
                let all: Vec<_> = highlights.iter().copied().cloned().collect();
                let words = r.pages.reader.excerpts(all.iter());
                r.listed = (all, words);
            }
            let asked = egui::Frame::new()
                .inner_margin(12)
                .show(ui, |ui| match list {
                    List::Search => search(ui, r, ink),
                    List::Highlights => highlight_list(ui, r, &colour),
                    _ => book_marks(ui, r, list, marks),
                });
            return asked.inner.or(press).or(over_page(ui.ctx(), p, r, face));
        }
        let keys = self.dialog.is_none() && r.note.is_none() && r.ask.is_none();
        let chapter = r.pages.chapter;
        let here = highlights.into_iter().filter(|h| h.chapter == chapter);
        let marks = Marks {
            ribbon: marks.iter().any(|m| r.pages.has(m.place)),
            highlights: here.map(|h| (h, colour(h.colour))).collect(),
            chosen: r.chosen.as_ref().map(|c| (c.mark.from, c.mark.to)),
        };
        let keys = keys && r.chosen.as_ref().is_none_or(|c| c.note.is_none());
        let foot = egui::Panel::bottom("book-foot")
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(20, 8)))
            .show_separator_line(false);
        foot.show(ui, |ui| page_numbers(ui, r, text));
        let touch = r.page.show(ui, &mut r.pages, ink, face, &marks, keys);
        let touch = touch.map(|t| match t {
            Touch::Turn(by) => Press::Turn(by),
            Touch::Note(n) => Press::Note(n),
            Touch::Mark => Press::Ribbon,
            Touch::Select(from, to) => Press::Select(from, to),
            Touch::Highlight(h) => Press::Choose(h),
            Touch::Unselect => Press::Unselect,
        });
        let press = press.or_else(|| selection_bar(ui, p, r, &colour, keys));
        press.or(touch).or(over_page(ui.ctx(), p, r, face))
    }

    /// False: the book closes.
    fn on_book(&mut self, r: &mut Reading, press: Press) -> bool {
        let done = match press {
            Press::Close => {
                if let Err(e) = r.keep(&mut self.engine) {
                    self.status = e;
                }
                self.engine.share_places();
                return false;
            }
            Press::List(list) => {
                r.list = list;
                Ok(())
            }
            Press::Go(to) => r.pages.jump(to.chapter, to.into(), 0).map(|()| r.shut()),
            Press::Found(to, spot, len) => (r.pages.jump(to.chapter, spot, len)).map(|()| r.shut()),
            Press::Page(n) => r.pages.jump_to_page(n).map(|()| r.shut()),
            Press::Back => r.pages.go_back().map(|()| r.shut()),
            Press::Turn(by) => {
                let chapter = r.pages.chapter;
                // Text is still being selected: the page turns under it.
                if r.page.anchor.is_none() {
                    r.unselect();
                }
                r.pages
                    .turn(by)
                    .and_then(|()| match r.pages.chapter == chapter {
                        true => Ok(()),
                        false => {
                            r.unselect();
                            r.keep(&mut self.engine)
                        }
                    })
            }
            Press::Note(n) => (r.pages.reader.note(n)).map(|note| r.note = Some(note)),
            Press::Ribbon => self.switch_ribbon(r),
            Press::Unmark(place) => (self.engine.switch_bookmark(&r.id, place, "")).map(drop),
            Press::Search => self.look_for(r),
            Press::Failed(e) => Err(e),
            Press::Size(size) => self.engine.set_book_size(size),
            Press::Colours(colours) => self.engine.set_book_colours(colours),
            Press::Style(style) => self.engine.set_book_style(style),
            Press::Select(from, to) => {
                let chapter = r.pages.chapter;
                let old = self.book(&r.id);
                let old = old.and_then(|b| b.highlight_at(chapter, from, to)).cloned();
                let new = || Highlight::new(chapter, from, to, 0, "");
                r.chosen = Some(Chosen {
                    mark: old.clone().unwrap_or_else(new),
                    old,
                    note: None,
                });
                Ok(())
            }
            Press::Choose(h) => {
                r.chosen = Some(Chosen {
                    mark: h.clone(),
                    old: Some(h),
                    note: None,
                });
                Ok(())
            }
            Press::Unselect => {
                r.unselect();
                Ok(())
            }
            // The window has the text already.
            Press::Copy => {
                r.unselect();
                Ok(())
            }
            Press::Quote => self.quote_book(r),
            Press::Highlight(colour, note) => match &r.chosen {
                Some(c) => {
                    let mark = &c.mark;
                    let mark = Highlight::new(mark.chapter, mark.from, mark.to, colour, &note);
                    (self.engine.set_highlight(&r.id, mark)).map(|()| r.unselect())
                }
                None => Ok(()),
            },
            Press::Erase(h) => (self.engine.remove_highlight(&r.id, &h)).map(|()| r.unselect()),
        };
        if let Err(e) = done {
            self.status = e;
        }
        true
    }

    /// The bookmarks of this page go, or it gets one.
    fn switch_ribbon(&mut self, r: &Reading) -> Result<(), String> {
        let marks = self.book(&r.id).map_or(&[][..], |b| &b.bookmarks);
        let here = marks.iter().map(|m| m.place).filter(|m| r.pages.has(*m));
        let here: Vec<_> = here.collect();
        if here.is_empty() {
            let place = r.place();
            let words = r.pages.text.words(place.paragraph as usize);
            return self.engine.switch_bookmark(&r.id, place, &words).map(drop);
        }
        for place in here {
            self.engine.switch_bookmark(&r.id, place, "")?;
        }
        Ok(())
    }

    /// The chosen text as a quote; a window asks for which chat.
    fn quote_book(&mut self, r: &mut Reading) -> Result<(), String> {
        let info = self.book(&r.id).ok_or("this book is gone")?;
        let text = info.quote(&r.pages.text.title, &r.text().unwrap_or_default())?;
        self.dialog = Some(Dialog::Quote(text));
        r.unselect();
        Ok(())
    }

    fn look_for(&mut self, r: &mut Reading) -> Result<(), String> {
        let reader = self.engine.open_book(&r.id)?;
        r.search = Search::start(reader, r.words.clone());
        Ok(())
    }
}

/// What to do with the chosen text, away from its end.
fn selection_bar(
    ui: &egui::Ui,
    p: &Pal,
    r: &mut Reading,
    colour: &dyn Fn(u8) -> Color32,
    keys: bool,
) -> Option<Press> {
    // Not under the hand that still selects.
    if r.page.anchor.is_some() {
        return None;
    }
    let text = r.text()?;
    let chosen = r.chosen.as_mut()?;
    let all = ui.max_rect();
    let (pivot, at) = match r.page.low {
        true => (egui::Align2::CENTER_TOP, all.center_top() + vec2(0.0, 12.0)),
        false => (
            egui::Align2::CENTER_BOTTOM,
            all.center_bottom() - vec2(0.0, 12.0),
        ),
    };
    let ctx = ui.ctx();
    let mut press = None;
    let area = egui::Area::new(egui::Id::unique("book-selection"))
        .pivot(pivot)
        .fixed_pos(at);
    area.show(ctx, |ui| {
        let frame = egui::Frame::popup(ui.style());
        frame.show(ui, |ui| {
            ui.set_max_width((all.width() - 40.0).min(520.0));
            if !chosen.mark.note.is_empty() {
                egui::ScrollArea::vertical()
                    .max_height(140.0)
                    .show(ui, |ui| ui.label(&chosen.mark.note));
            }
            ui.horizontal_wrapped(|ui| {
                for (n, name) in (0..).zip(HIGHLIGHT_NAMES) {
                    let on = chosen.old.as_ref().is_some_and(|h| h.colour == n);
                    let line = egui::Stroke::new(if on { 3.0 } else { 1.0 }, p.text);
                    let button = egui::Button::new("").fill(colour(n)).stroke(line);
                    let button = ui.add(button.min_size(vec2(26.0, 26.0)));
                    button.widget_info(|| {
                        let role = egui::Role::RadioButton;
                        egui::WidgetInfo::selected(role, true, on, format!("Highlight: {name}"))
                    });
                    if button.on_hover_text(name).clicked() {
                        press = Some(Press::Highlight(n, chosen.mark.note.clone()));
                    }
                }
                let copy = ui.button("Copy").raised().clicked();
                let asked = |i: &egui::InputState| i.events.contains(&egui::Event::Copy);
                if copy || keys && ui.input(asked) {
                    ui.ctx().copy_text(text);
                    press = Some(Press::Copy);
                }
                let note = match chosen.mark.note.is_empty() {
                    true => "Note",
                    false => "Edit note",
                };
                if ui.button(note).raised().clicked() {
                    chosen.note = Some(chosen.mark.note.clone());
                }
                if ui.button("Quote").raised().clicked() {
                    press = Some(Press::Quote);
                }
                if let Some(old) = &chosen.old {
                    let remove = RichText::new("Remove").color(p.danger);
                    if ui.button(remove).raised().clicked() {
                        press = Some(Press::Erase(old.clone()));
                    }
                }
                if ui.button("Close").raised().clicked() {
                    press = Some(Press::Unselect);
                }
            });
        });
    });
    if let Some(note) = &mut chosen.note {
        let modal = egui::Modal::new(egui::Id::unique("book-note")).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.heading("Note");
            let field = egui::TextEdit::multiline(note)
                .char_limit(MAX_HIGHLIGHT)
                .desired_rows(5)
                .desired_width(f32::INFINITY);
            egui::ScrollArea::vertical()
                .max_height(300.0)
                .show(ui, |ui| {
                    let field = ui.add(field);
                    if ui.ctx().memory(|m| m.focused().is_none()) {
                        field.request_focus();
                    }
                });
            ui.horizontal(|ui| {
                if ui.button("Save").raised().clicked() {
                    press = Some(Press::Highlight(chosen.mark.colour, note.trim().into()));
                }
                ui.button("Cancel").raised().clicked()
            })
            .inner
        });
        if modal.inner || modal.should_close() {
            chosen.note = None;
        }
    }
    press
}

fn highlight_list(ui: &mut egui::Ui, r: &Reading, colour: &dyn Fn(u8) -> Color32) -> Option<Press> {
    let mut press = None;
    let (all, words) = &r.listed;
    if all.is_empty() {
        ui.label("No highlights yet: drag over the text of a page to select it.");
    }
    let height = 26.0;
    egui::ScrollArea::vertical()
        .id_salt("book-highlights")
        .auto_shrink(false)
        .show_rows(ui, height, all.len(), |ui, rows| {
            for (h, words) in all[rows.clone()].iter().zip(&words[rows]) {
                ui.horizontal(|ui| {
                    ui.set_height(height);
                    if ui.link("Remove").clicked() {
                        press = Some(Press::Erase(h.clone()));
                    }
                    let (square, _) =
                        ui.allocate_exact_size(vec2(14.0, 14.0), egui::Sense::hover());
                    ui.painter().rect_filled(square, 0, colour(h.colour));
                    let words = format!("{}: {words}", h.chapter + 1);
                    let line = match h.note.lines().next() {
                        Some(note) => format!("{words} — {note}"),
                        None => words,
                    };
                    let label = egui::Label::new(RichText::new(line))
                        .truncate()
                        .sense(egui::Sense::click());
                    if ui.add(label).clicked() {
                        press = Some(Press::Found(
                            Place {
                                chapter: h.chapter,
                                paragraph: h.from.paragraph,
                            },
                            h.from,
                            0,
                        ));
                    }
                });
            }
        });
    press
}

fn page_look(ui: &mut egui::Ui, (style, colours): &mut (BookStyle, BookColours)) {
    egui::Grid::new("page-look").show(ui, |ui| {
        ui.label("Font");
        for font in BookFont::ALL {
            ui.selectable_value(&mut style.font, font, font.name());
        }
        ui.end_row();
        for (name, step) in [
            ("Line spacing", &mut style.spacing),
            ("Margins", &mut style.margins),
        ] {
            ui.label(name);
            for to in BookStep::ALL {
                ui.selectable_value(step, to, to.name());
            }
            ui.end_row();
        }
    });
    ui.checkbox(&mut style.justified, "Justified");
    ui.horizontal(|ui| {
        ui.label("Colours");
        for c in BookColours::ALL {
            ui.selectable_value(colours, c, c.name());
        }
    });
}

/// Where one is: in the chapter, and in the book as on every device.
fn page_numbers(ui: &mut egui::Ui, r: &Reading, colour: Color32) {
    let small = |text: String| RichText::new(text).small().color(colour);
    ui.horizontal(|ui| {
        // Nothing in the first frame, before the page is cut.
        ui.label(small(r.pages.chapter_says().unwrap_or(" ".into())));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(small(r.pages.book_says().unwrap_or_default()));
        });
    });
}

/// A footnote or the question for a page, over the page.
fn over_page(ctx: &egui::Context, p: &Pal, r: &mut Reading, face: Face) -> Option<Press> {
    let mut press = None;
    if let Some((place, text)) = &r.note {
        let modal = egui::Modal::new(egui::Id::unique("footnote")).show(ctx, |ui| {
            ui.set_width(480.0);
            ui.heading("Footnote");
            let ink = Ink {
                text: p.text,
                accent: p.text,
            };
            let points = face.points();
            egui::ScrollArea::vertical()
                .max_height(ctx.content_rect().height() * 0.6)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for p in text {
                        let galley = book_page::galley(ui, p, ui.available_width(), face, ink);
                        ui.horizontal(|ui| {
                            ui.add_space(book_page::indent(p, points));
                            ui.add(egui::Label::new(galley).selectable(false));
                        });
                        ui.add_space(book_page::gap(p, points));
                    }
                });
            ui.horizontal(|ui| {
                if ui.button("Go to note").raised().clicked() {
                    press = Some(Press::Go(*place));
                }
                ui.button("Close").raised().clicked()
            })
            .inner
        });
        if modal.inner || modal.should_close() {
            r.note = None;
        }
    }
    let last = r.pages.reader.pages();
    if let Some(n) = &mut r.ask {
        let modal = egui::Modal::new(egui::Id::unique("go-to-page")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.heading("Go to page");
            ui.spacing_mut().slider_width = 260.0;
            ui.add(egui::Slider::new(n, 1..=last));
            ui.label(format!(
                "The book has {last} pages, the same on all your devices."
            ));
            ui.horizontal(|ui| {
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.button("Go").raised().clicked() || enter {
                    press = Some(Press::Page(*n));
                }
                ui.button("Cancel").raised().clicked()
            })
            .inner
        });
        if modal.inner || modal.should_close() {
            r.ask = None;
        }
    }
    press
}

/// The search in the book: its words, then the places.
fn search(ui: &mut egui::Ui, r: &mut Reading, ink: Ink) -> Option<Press> {
    let mut press = None;
    if let Err(e) = r.search.poll() {
        press = Some(Press::Failed(e));
    }
    ui.horizontal(|ui| {
        let field = egui::TextEdit::singleline(&mut r.words)
            .hint_text("words in this book")
            .char_limit(200)
            .desired_width(320.0)
            .text_color(ui.visuals().widgets.inactive.text_color());
        let field = ui.add(field);
        if r.words.is_empty() && ui.ctx().memory(|m| m.focused().is_none()) {
            field.request_focus();
        }
        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let find = egui::Button::new("Find");
        let find = ui.add_enabled(!r.words.trim().is_empty(), find);
        if find.raised().clicked() || enter && !r.words.trim().is_empty() {
            press = Some(Press::Search);
        }
        ui.label(r.search.says());
    });
    ui.add_space(8.0);
    let Some(all) = &r.search.found else {
        return press;
    };
    let titles: Vec<&str> = r.pages.reader.chapter_titles().collect();
    let height = 44.0;
    egui::ScrollArea::vertical()
        .id_salt("book-found")
        .auto_shrink(false)
        .show_rows(ui, height, all.len(), |ui, rows| {
            for f in &all[rows] {
                ui.allocate_ui(vec2(ui.available_width(), height), |ui| {
                    ui.set_min_height(height);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let line = egui::Label::new(book_page::found_line(f, ink))
                        .truncate()
                        .sense(egui::Sense::click());
                    let spot = Spot {
                        paragraph: f.place.paragraph,
                        into: f.at,
                    };
                    if ui.add(line).clicked() {
                        press = Some(Press::Found(f.place, spot, f.len));
                    }
                    let chapter = f.place.chapter;
                    let title = titles.get(chapter as usize).copied().unwrap_or("");
                    let title = RichText::new(chapter_name(title, chapter)).small();
                    ui.add(egui::Label::new(title).truncate());
                });
            }
        });
    press
}

fn chapter_name(title: &str, chapter: u32) -> String {
    match title {
        "" => format!("Chapter {}", chapter + 1),
        title => title.into(),
    }
}

fn name(b: &BookInfo) -> String {
    match b.author.is_empty() {
        true => b.title.clone(),
        false => format!("{} — {}", b.title, b.author),
    }
}

/// The contents or the bookmarks, in place of the text.
fn book_marks(
    ui: &mut egui::Ui,
    r: &Reading,
    list: List,
    marks: &[termchat_engine::engine::Bookmark],
) -> Option<Press> {
    let mut press = None;
    let titles: Vec<&str> = match list {
        List::Contents | List::Search | List::Highlights => {
            r.pages.reader.chapter_titles().collect()
        }
        List::Bookmarks => marks.iter().map(|m| m.words.as_str()).collect(),
    };
    if titles.is_empty() {
        ui.label("No bookmarks yet: a press in the top right corner of a page sets one.");
    }
    let height = 26.0;
    egui::ScrollArea::vertical()
        .id_salt(("book-list", list == List::Contents))
        .auto_shrink(false)
        .show_rows(ui, height, titles.len(), |ui, rows| {
            for n in rows {
                let place = match list {
                    List::Contents | List::Search | List::Highlights => Place {
                        chapter: u32::try_from(n).unwrap_or(u32::MAX),
                        paragraph: 0,
                    },
                    List::Bookmarks => marks[n].place,
                };
                let number = place.chapter + 1;
                let name = match list {
                    List::Bookmarks => format!("{number}: {}", titles[n]),
                    _ => chapter_name(titles[n], place.chapter),
                };
                ui.horizontal(|ui| {
                    ui.set_height(height);
                    if list == List::Bookmarks && ui.link("Remove").clicked() {
                        press = Some(Press::Unmark(place));
                    }
                    let here = list == List::Contents && place.chapter == r.pages.chapter;
                    let name = match here {
                        true => RichText::new(name).strong().underline(),
                        false => RichText::new(name),
                    };
                    let label = egui::Label::new(name)
                        .truncate()
                        .sense(egui::Sense::click());
                    if ui.add(label).clicked() {
                        press = Some(Press::Go(place));
                    }
                });
            }
        });
    press
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // tests only
    use super::*;
    use crate::chat::tests::texts;
    use eframe::egui::{Key, Pos2, Rect};
    use termchat_engine::data::{Contact, FileMsg, Msg};
    use termchat_engine::settings::Settings;
    use termchat_engine::{Setup, Unlocked};

    const PASSWORD: &str = "correct horse battery staple violin";

    struct Window {
        ctx: egui::Context,
        pal: Pal,
        chat: Chat,
        settings: Settings,
    }

    impl Window {
        fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
            let input = egui::RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 700.0))),
                ..Default::default()
            };
            let (chat, pal, settings) = (&mut self.chat, &self.pal, &mut self.settings);
            let mut out = self.ctx.run_ui(input, |ui| {
                chat.ui(ui, pal, settings);
            });
            out.textures_delta.clear();
            out
        }

        /// Three times: sizes are known from the frames before.
        fn shown(&mut self) -> String {
            self.frame(vec![]);
            self.frame(vec![]);
            texts(&self.frame(vec![]))
        }

        fn click(&mut self, label: &str) {
            self.shown();
            let out = self.frame(vec![]);
            let at = out.shapes.iter().rev().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == label => Some(t.pos),
                _ => None,
            });
            let Some(at) = at else {
                panic!("no {label} in:\n{}", texts(&out));
            };
            self.press(at + vec2(3.0, 4.0));
        }

        fn press(&mut self, pos: Pos2) {
            for pressed in [true, false] {
                let button = egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                };
                self.frame(vec![egui::Event::PointerMoved(pos), button]);
            }
        }

        fn key(&mut self, key: Key) {
            let event = |pressed| egui::Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Default::default(),
            };
            self.frame(vec![event(true), event(false)]);
        }

        /// Where the paragraph with these words is drawn, or a character of it.
        fn find(&mut self, words: &str) -> Pos2 {
            self.shown();
            let out = self.frame(vec![]);
            let at = out.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) => {
                    let byte = t.galley.text().find(words)?;
                    let chars = t.galley.text()[..byte].chars().count();
                    let cursor = egui::text::CCursor::new(egui::text::CharIndex(chars));
                    Some(t.pos + t.galley.pos_from_cursor(cursor).center().to_vec2())
                }
                _ => None,
            });
            at.unwrap_or_else(|| panic!("no {words} in:\n{}", texts(&out)))
        }

        /// The ribbon in the corner of the page, which begins with `words`.
        fn ribbon(&mut self, words: &str) {
            let line = self.find(words).y;
            self.press(Pos2::new(975.0, line - 25.0));
        }

        fn wait(&mut self, done: impl Fn(&Self) -> bool) {
            for _ in 0..1000 {
                if done(self) {
                    return;
                }
                self.chat.step(true, false, false);
                self.frame(vec![]);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("too long");
        }

        fn reading_mut(&mut self) -> &mut Reading {
            (self.chat.books.as_mut().unwrap().reading.as_mut()).unwrap()
        }

        fn reading(&self) -> &Reading {
            (self.chat.books.as_ref().unwrap().reading.as_ref()).unwrap()
        }
    }

    fn fb2() -> Vec<u8> {
        // One black pixel.
        const DOT: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAAAAAA6fptVAAAACklEQVR4nGNgAAAAAgABSK+kcQAAAABJRU5ErkJggg==";
        let chapter = |n: usize| {
            let note = |p| match (n, p) {
                (1, 2) => "<a href=\"#n\" type=\"note\">[7]</a> and on",
                _ => "",
            };
            let lines: String = (0..80)
                .map(|p| format!("<p>chapter {n} line {p}{}</p>", note(p)))
                .collect();
            format!("<section><title><p>Part {n}</p></title><image href=\"#a\"/>{lines}</section>")
        };
        format!(
            "<?xml version=\"1.0\"?><FictionBook><description><title-info><author>\
             <first-name>Ann</first-name></author><book-title>Long Way</book-title></title-info>\
             </description><body>{}{}</body><body name=\"notes\"><section id=\"n\">\
             <p>What the note says.</p></section></body><binary id=\"a\">{DOT}</binary></FictionBook>",
            chapter(1),
            chapter(2),
        )
        .into_bytes()
    }

    fn window(name: &str) -> (std::path::PathBuf, Window) {
        let dir = std::env::temp_dir().join(format!("termchat-gui-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let setup = Setup {
            relay_url: "ws://127.0.0.1:9/",
            onion_url: None,
            tor: false,
            nickname: "me",
            password: PASSWORD,
        };
        let mut engine = Engine::setup(&dir.join("state"), &setup).unwrap();
        let book = fb2();
        let mut file = FileMsg::new("a.fb2", book.len() as u32, Some(book), None).unwrap();
        file.done = file.parts() as u16;
        let mut msg = Msg::default();
        (msg.file, msg.id) = (Some(file), Some(9));
        engine.data.push_person(Contact {
            key: [1; 32],
            petname: Some("Alice".into()),
            messages: vec![msg],
            ..Contact::default()
        });
        let (ctx, pal) = (egui::Context::default(), Pal::named("termchat"));
        Pal::fonts(&ctx);
        pal.apply(&ctx);
        let mut chat = Chat::new(engine);
        chat.select([1; 32]);
        let settings = Settings::default();
        let w = Window {
            ctx,
            pal,
            chat,
            settings,
        };
        (dir, w)
    }

    #[test]
    fn a_book_goes_from_a_chat_to_its_last_page() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _rt = rt.enter();
        let (dir, mut w) = window("books");
        // Off: no trace, in the list or on a document.
        assert!(!w.shown().contains("Books"));
        w.chat.dialog = Some(Dialog::Settings(3));
        w.click("Books");
        assert!(w.settings.books && w.chat.engine.books_on);
        w.chat.dialog = None;
        w.click("Add to Books");
        w.wait(|w| w.chat.adding.is_none());
        assert_eq!(w.chat.engine.books_here().len(), 1);

        // The open chat closes: what comes in is not taken as read.
        w.click("Books");
        assert!(w.chat.open.is_none());
        let shown = w.shown();
        assert!(shown.contains("Its file stays where it was"), "{shown}");
        w.click("Long Way — Ann");
        let shown = w.shown();
        assert!(
            shown.contains("1 of ") && shown.contains("chapter 1 line 0"),
            "{shown}"
        );
        assert!(shown.contains("p. 1 of 2 · 0%"), "{shown}");
        assert!(!shown.contains("chapter 1 line 79"), "only this page");
        w.wait(|w| w.reading().page.has_picture());

        // Through the first chapter: every line once, then the next one.
        let mut seen = String::new();
        let mut pages = 0;
        while w.reading().pages.chapter == 0 {
            seen += &w.shown();
            pages += 1;
            assert_eq!(w.reading().pages.count().unwrap().0, pages);
            match pages % 3 {
                0 => w.key(Key::PageDown),
                1 => w.key(Key::Space),
                _ => w.press(Pos2::new(950.0, 400.0)),
            }
        }
        for n in 0..80 {
            let line = format!(
                "chapter 1 line {n}{}\n",
                if n == 2 { "[7] and on" } else { "" }
            );
            assert_eq!(seen.matches(&line).count(), 1, "{n}");
        }
        assert!(pages > 2 && seen.contains("last page of the chapter"));
        // Back over the border is the last page, not the first.
        w.key(Key::ArrowLeft);
        assert!(w.shown().contains("chapter 1 line 79"));
        w.press(Pos2::new(400.0, 400.0));
        assert_eq!(w.reading().pages.count().unwrap().0, pages - 1);
        // The middle does nothing.
        w.press(Pos2::new(650.0, 400.0));
        assert_eq!(w.reading().pages.count().unwrap().0, pages - 1);
        w.key(Key::ArrowRight);
        w.key(Key::ArrowRight);

        // A bookmark in the corner, and back to it from another chapter.
        w.key(Key::PageDown);
        w.shown();
        let place = w.reading().place();
        assert!(place.chapter == 1 && place.paragraph > 5);
        let words = w.reading().pages.text.words(place.paragraph as usize);
        w.ribbon(&words);
        let bookmarks = |w: &Window| w.chat.engine.books_here()[0].bookmarks.clone();
        assert_eq!(bookmarks(&w)[0].place, place);
        assert_eq!(w.reading().place(), place, "it does not turn the page");
        w.click("Contents");
        w.click("Part 1");
        assert_eq!(w.reading().place(), Place::default());
        w.click("Bookmarks");
        w.click(&format!("2: {words}"));
        w.shown();
        assert_eq!(w.reading().place(), place);

        // Another size keeps the place, and the bookmark is still on the page.
        w.click("A+");
        w.shown();
        assert_eq!(w.chat.engine.book_size(), 20);
        assert!(w.reading().pages.has(place));
        // ADR-104: so do another font and spacing; the menu stays for more.
        w.click("Page look");
        w.click("serif");
        w.click("Justified");
        w.shown();
        let style = w.chat.engine.book_style();
        assert!(style.justified && style.font == BookFont::Serif);
        assert!(w.reading().pages.has(place));
        w.click("Page look");
        w.shown();
        w.ribbon("chapter 2 line");
        assert!(bookmarks(&w).is_empty());
        let place = w.reading().place();
        // The lock saves it, and the book opens there again.
        w.chat.persist();
        let Ok(Unlocked::Open(engine)) = Engine::unlock(&dir.join("state"), PASSWORD.as_bytes())
        else {
            panic!("does not open")
        };
        w.chat = Chat::new(engine);
        w.chat.engine.books_on = true;
        w.click("Books");
        w.click("Long Way — Ann");
        w.shown();
        assert_eq!(w.reading().place(), place);
        w.click("Contents");
        w.click("Part 1");
        assert_eq!(w.reading().place(), Place::default());

        // Off with a book here: a question; the section goes at once.
        for (answer, left) in [("Keep", 1), ("Erase books", 0)] {
            (w.settings.books, w.chat.engine.books_on) = (true, true);
            w.chat.dialog = Some(Dialog::BooksOff);
            w.click(answer);
            assert!(!w.settings.books && w.chat.books.is_none());
            assert!(!w.shown().contains("Books"));
            assert_eq!(w.chat.engine.books().unwrap().len(), left);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// ADR-104: a footnote, words, a page, each with a way back; Replace.
    #[test]
    fn jumps_in_a_book_have_a_way_back() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _rt = rt.enter();
        let (dir, mut w) = window("books-jumps");
        w.chat.engine.books_on = true;
        let add = |w: &mut Window| {
            w.chat.start_book(|| Ok(fb2().into())).unwrap();
            w.wait(|w| w.chat.adding.is_none());
        };
        add(&mut w);
        w.click("Books");
        w.click("Long Way — Ann");
        assert!(!w.shown().contains("Back"));

        // Under an open footnote keys do not turn the page.
        let mark = w.find("[7]") + vec2(4.0, 0.0);
        w.press(mark);
        let shown = w.shown();
        assert!(shown.contains("What the note says."), "{shown}");
        w.key(Key::Space);
        w.click("Close");
        assert!(!w.shown().contains("What the note says."));
        assert_eq!(w.reading().pages.count().unwrap().0, 1);
        w.press(mark);
        w.click("Go to note");
        assert_eq!(w.reading().pages.chapter, 2);
        w.click("Back to p. 1");
        assert_eq!(w.reading().place(), Place::default());
        assert!(!w.shown().contains("Back"));

        // Words, in any case, from the list to the place.
        w.click("Search");
        w.shown();
        w.frame(vec![egui::Event::Text("CHAPTER 2 line 70".into())]);
        w.key(Key::Enter);
        w.wait(|w| w.reading().search.found.is_some());
        assert!(w.shown().contains("Found: 1"));
        w.click("chapter 2 line 70");
        assert!(w.shown().contains("chapter 2 line 70"));
        assert_eq!(w.reading().pages.chapter, 1);
        w.key(Key::ArrowLeft);
        w.click("Search");
        assert!(w.shown().contains("Found: 1"), "the list stays");

        // A page of the book, by its number.
        w.click("Go to page");
        w.reading_mut().ask = Some(2);
        w.click("Go");
        assert!(w.shown().contains("p. 2 of 2"));
        let place = w.reading().place();
        w.click("Close book");

        // Added again: the place moves to the new copy. Another book stays.
        let old = w.chat.engine.books_here()[0].id;
        w.click("Long Way — Ann");
        add(&mut w);
        assert!(w.shown().contains("This book is here already"));
        w.click("Replace");
        let books = w.chat.engine.books_here();
        assert!(books.len() == 1 && books[0].id != old && books[0].place == place);
        let id = books[0].id;
        assert!(w.reading().id == id && w.reading().place() == place);
        add(&mut w);
        w.click("Cancel");
        assert_eq!(w.chat.engine.books_here().len(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// ADR-104: text dragged over is marked, noted, copied, quoted, found.
    #[test]
    fn dragged_text_is_highlighted_and_quoted() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _rt = rt.enter();
        let (dir, mut w) = window("books-marks");
        w.chat.engine.books_on = true;
        w.chat.start_book(|| Ok(fb2().into())).unwrap();
        w.wait(|w| w.chat.adding.is_none());
        w.click("Books");
        w.click("Long Way — Ann");
        let marks = |w: &Window| -> Vec<Highlight> {
            let books = w.chat.engine.books_here();
            books[0].highlights().cloned().collect()
        };
        let chosen = |w: &Window| w.reading().chosen.as_ref().and_then(|_| w.reading().text());
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        // Backwards as well: from the end of the text to its start.
        for (from, to) in [("line 4", "line 6"), ("line 6", "line 4")] {
            let (from, to) = (w.find(from), w.find(to));
            w.frame(vec![egui::Event::PointerMoved(from), button(from, true)]);
            w.frame(vec![egui::Event::PointerMoved(from + (to - from) * 0.5)]);
            w.frame(vec![egui::Event::PointerMoved(to)]);
            assert!(!w.shown().contains("Quote"), "not under the hand");
            w.frame(vec![button(to, false)]);
            let text = "line 4\nchapter 1 line 5\nchapter 1 ";
            assert_eq!(chosen(&w).as_deref(), Some(text));
            assert_eq!(w.reading().pages.count().unwrap().0, 1, "no page is turned");
            let shown = w.shown();
            assert!(
                shown.contains("Quote") && !shown.contains("Remove"),
                "{shown}"
            );
            // A press beside it lets it go, and does not turn the page.
            w.press(Pos2::new(950.0, 400.0));
            assert!(chosen(&w).is_none() && w.reading().pages.count().unwrap().0 == 1);
            w.frame(vec![egui::Event::PointerMoved(from), button(from, true)]);
            w.frame(vec![egui::Event::PointerMoved(to)]);
            w.frame(vec![button(to, false)]);
        }
        w.click("Note");
        w.shown();
        w.frame(vec![egui::Event::Text("why this".into())]);
        w.click("Save");
        assert!(chosen(&w).is_none());
        let all = marks(&w);
        assert!(all.len() == 1 && all[0].note == "why this" && all[0].colour == 0);

        // The same text dragged over again is that highlight, note and all.
        let (from, to) = (w.find("line 4"), w.find("line 6"));
        w.frame(vec![egui::Event::PointerMoved(from), button(from, true)]);
        w.frame(vec![egui::Event::PointerMoved(to)]);
        w.frame(vec![button(to, false)]);
        let shown = w.shown();
        assert!(
            shown.contains("why this") && shown.contains("Remove"),
            "{shown}"
        );
        w.key(Key::Escape);
        assert!(chosen(&w).is_none());

        // A press on the highlight takes it whole, with its note.
        let on = w.find("line 5");
        w.press(on);
        let shown = w.shown();
        assert!(
            shown.contains("why this") && shown.contains("Edit note"),
            "{shown}"
        );
        let copied = w.frame(vec![egui::Event::Copy]);
        let copied = format!("{:?}", copied.platform_output.commands);
        assert!(copied.contains("chapter 1 line 5"), "{copied}");
        assert!(chosen(&w).is_none());

        // The list: there, and off.
        w.key(Key::PageDown);
        w.click("Highlights");
        let shown = w.shown();
        assert!(
            shown.contains("1: line 4") && shown.contains("why this"),
            "{shown}"
        );
        let line = w.find("1: line 4");
        w.press(line);
        assert!(w.shown().contains("chapter 1 line 5"));

        // The quote is not sent: it goes after what is being written there.
        w.press(on);
        w.click("Quote");
        assert!(w.shown().contains("you send it"));
        w.chat.engine.data.contacts[0].draft = "look:".into();
        let name = w.chat.engine.name(&w.chat.engine.data.contacts[0]);
        w.click(&name);
        assert!(w.chat.books.is_none() && w.chat.open == Some([1; 32]));
        let text = w.chat.input.clone();
        assert!(
            text.starts_with("look:\n> line 4\n> chapter 1 line 5\n"),
            "{text}"
        );
        assert_eq!(w.chat.engine.data.contacts[0].messages.len(), 1);

        // From a message back to the words.
        w.chat.dialog = Some(Dialog::FindQuote(w.chat.engine.find_quote(&text).unwrap()));
        w.wait(|w| w.chat.dialog.is_none());
        assert!(w.shown().contains("chapter 1 line 5"));
        assert!(w.reading().pages.found().is_some());
        w.press(on);
        w.click("Remove");
        assert!(marks(&w).is_empty());
        let none = "> words of no book\n";
        w.chat.dialog = Some(Dialog::FindQuote(w.chat.engine.find_quote(none).unwrap()));
        w.wait(|w| matches!(w.chat.dialog, Some(Dialog::Notice(_))));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// ADR-103: got from a linked device, read on both, removed there.
    #[test]
    fn a_book_comes_from_a_linked_device() {
        use std::time::{Duration, Instant};
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _rt = rt.enter();
        let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0"));
        let listener = listener.unwrap();
        let url = format!("ws://{}/", listener.local_addr().unwrap());
        let config = termchat_relay::Config {
            trust_proxy: false,
            trusted_proxies: Vec::new(),
            db: None,
            reports: None,
            limits: termchat_relay::Limits::default(),
        };
        rt.spawn(termchat_relay::serve(listener, None, config));
        let (dir, mut w) = window("books-sync");
        let mut e = ["here", "there"].map(|name| {
            let setup = Setup {
                relay_url: &url,
                onion_url: None,
                tor: false,
                nickname: "ann",
                password: PASSWORD,
            };
            Engine::setup(&dir.join(name).join("state"), &setup).unwrap()
        });
        for e in &mut e {
            e.books_on = true;
        }
        let [here, mut there] = e;
        w.chat = Chat::new(here);
        fn until(
            w: &mut Window,
            there: &mut Engine,
            what: &str,
            done: impl Fn(&Window, &mut Engine) -> bool,
        ) {
            let start = Instant::now();
            while !done(w, there) {
                assert!(
                    start.elapsed() < Duration::from_secs(60),
                    "too long: {what}"
                );
                while let Ok(ev) = there.events.try_recv() {
                    there.on_relay(ev);
                }
                there.tick();
                w.chat.step(true, false, false);
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        w.click("Books");
        assert!(!w.shown().contains("Sync with my devices"));
        until(&mut w, &mut there, "a code", |_, e| e.link_code().is_ok());
        let code = there.link_code().unwrap();
        let at = w.chat.engine.add_device(&code).unwrap();
        until(&mut w, &mut there, "a link", |_, e| {
            e.pending_link().is_some()
        });
        let back = there.pending_link().unwrap();
        there.confirm_link(back);
        w.chat.engine.confirm_link(at);
        until(&mut w, &mut there, "linked", |_, e| {
            e.data.devices.is_some()
        });

        there.set_books_sync(true).unwrap();
        let stop = std::sync::atomic::AtomicBool::new(false);
        let parsed = termchat_engine::books::read(&fb2(), &stop).unwrap();
        let written = there.begin_book().unwrap().finish(&parsed.book).unwrap();
        let id = there.add_book(written).unwrap();
        let far = |paragraph| Place {
            chapter: 1,
            paragraph,
        };
        there.set_place(&id, far(20)).unwrap();
        there.share_places();
        w.chat.dialog = None;
        w.click("Sync with my devices");
        assert!(w.chat.engine.books_sync());
        until(&mut w, &mut there, "the list", |w, _| {
            !w.chat.engine.books_elsewhere().is_empty()
        });
        let shown = w.shown();
        assert!(shown.contains("1 MiB, on another device"), "{shown}");
        w.click("Get");
        let shown = w.shown();
        assert!(shown.contains("0%") && shown.contains("Stop"), "{shown}");
        w.click("Stop");
        assert!(w.chat.engine.getting_book().is_none());
        w.click("Get");
        until(&mut w, &mut there, "the book", |w, _| {
            !w.chat.engine.books_here().is_empty()
        });

        // It opens where the other stopped, and does not jump when that moves.
        w.click("Long Way — Ann");
        w.shown();
        assert_eq!(w.reading().place(), far(20));
        there.set_place(&id, far(40)).unwrap();
        there.share_places();
        until(&mut w, &mut there, "a new place", |w, _| {
            w.reading().follow.away.is_some()
        });
        assert!(w.shown().contains("You read on another device"));
        assert_eq!(w.reading().place(), far(20));
        w.click("Go there");
        assert!(!w.shown().contains("You read on another device"));
        assert_eq!(w.reading().place(), far(40));
        w.key(Key::PageDown);
        w.shown();
        let place = w.reading().place();
        assert!(place > far(40));
        w.click("Close book");
        until(&mut w, &mut there, "our place", |_, e| {
            e.books_here()[0].place == place
        });

        // Off this device, then off all of them.
        w.click("Remove");
        assert!(w.shown().contains("stays on your other one"));
        w.chat.dialog = Some(Dialog::RemoveBook {
            id,
            title: "Long Way".into(),
            everywhere: false,
        });
        w.click("Remove everywhere");
        assert!(w.shown().contains("ALL your devices"));
        assert_eq!(w.chat.engine.books_here().len(), 1);
        w.chat.dialog = None;
        w.click("Long Way — Ann");
        w.shown();
        there.remove_book_everywhere(&id).unwrap();
        until(&mut w, &mut there, "a removal", |w, _| {
            w.chat.books.as_ref().is_some_and(|b| b.reading.is_none())
        });
        assert!(w.shown().contains("No books yet."));
        let _ = std::fs::remove_dir_all(dir);
    }
}
