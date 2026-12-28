//! ADR-102: the Books section: the list, and reading one book. The pictures
//! in a book are our own copies, decoded off the interface thread.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{self, Color32, FontId, Key, Pos2, Rect, RichText, Vec2, vec2};
use termchat_engine::Engine;
use termchat_engine::books::{Chapter, Kind, Paragraph};
use termchat_engine::data;
use termchat_engine::engine::{
    AddingBook, BOOK_SIZES, BookColours, BookId, BookInfo, BookReader, Follow, Place,
};
use termchat_engine::icons::Icon;
use termchat_engine::picture::{MAX_PIXELS, Picture, decode, reencode};
use zeroize::Zeroizing;

use crate::chat::{Chat, Pal};
use crate::dialog::Dialog;
use crate::sprites;
use crate::synth::Raised;

/// The widest a line of a book gets.
const COLUMN: f32 = 700.0;
/// Pictures decoded at once.
const DECODING: usize = 2;

/// The section is on screen: the list, or the open book.
#[derive(Default)]
pub struct Books {
    pub reading: Option<Reading>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum List {
    Contents,
    Bookmarks,
}

enum Shown {
    Coming(Receiver<Result<Picture, String>>),
    Texture(egui::TextureHandle),
    Bad,
}

pub struct Reading {
    id: BookId,
    title: String,
    reader: BookReader,
    at: u32,
    chapter: Chapter,
    list: Option<List>,
    page: Page,
    follow: Follow,
}

/// The chapter as it stands on the screen.
#[derive(Default)]
struct Page {
    /// Column width and text size it was laid out for.
    laid: Option<(f32, u8)>,
    /// The height of each paragraph, the space after it included: a guess
    /// until it comes near the screen, a whole chapter takes too long.
    heights: Vec<f32>,
    measured: Vec<bool>,
    /// Where each starts, then where the chapter ends.
    starts: Vec<f32>,
    /// Scrolled to, and how much of the chapter is in view.
    y: f32,
    view: f32,
    /// A paragraph to go to once it is laid out.
    want: Option<usize>,
    /// By paragraph: those in view or near it.
    pictures: HashMap<usize, Shown>,
}

impl Page {
    fn at(paragraph: u32) -> Self {
        Self {
            want: Some(paragraph as usize),
            ..Self::default()
        }
    }

    fn add_up(&mut self) {
        let mut end = 0.0;
        self.starts = vec![0.0];
        self.starts.extend(self.heights.iter().map(|h| {
            end += h;
            end
        }));
    }

    fn end(&self) -> f32 {
        self.starts.last().copied().unwrap_or(0.0)
    }

    /// The first paragraph below `y`, `gap(n)` being the space after one.
    fn first(&self, gap: impl Fn(usize) -> f32) -> usize {
        // Scrolled to a paragraph, rounding may leave a hair of the one before.
        let y = self.y + 1.0;
        let n = self.starts.partition_point(|s| *s <= y).saturating_sub(1);
        let last = self.heights.len().saturating_sub(1);
        match self.starts.get(n + 1) {
            Some(next) if y >= next - gap(n) => (n + 1).min(last),
            _ => n.min(last),
        }
    }

    /// A paragraph got another height: what is read stays where it was.
    fn resize(&mut self, n: usize, height: f32) {
        let by = height - std::mem::replace(&mut self.heights[n], height);
        if self.starts[n + 1] <= self.y {
            self.y += by;
        }
        self.add_up();
    }
}

fn gap(p: &Paragraph, size: f32) -> f32 {
    if p.spaced() { size * 0.7 } else { 0.0 }
}

fn indent(p: &Paragraph, size: f32) -> f32 {
    match p {
        Paragraph::Text {
            kind: Kind::Quote | Kind::Verse,
            ..
        } => size * 2.0,
        _ => 0.0,
    }
}

fn guess(p: &Paragraph, width: f32, size: f32) -> f32 {
    let letters: usize = match p {
        Paragraph::Text { spans, .. } => spans.iter().map(|s| s.text.chars().count()).sum(),
        Paragraph::Picture(_) => 0,
    };
    let lines = (letters as f32 * size * 0.5 / width.max(size))
        .ceil()
        .max(1.0);
    lines * size * 1.45 + gap(p, size)
}

fn text(p: &Paragraph, width: f32, size: f32, colour: Color32) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = (width - indent(p, size)).max(size);
    let mut add = |text: &str, font, italics| {
        job.append(
            text,
            0.0,
            TextFormat {
                font_id: font,
                color: colour,
                italics,
                line_height: Some(size * 1.45),
                ..TextFormat::default()
            },
        );
    };
    match p {
        // Room for one that is not here yet.
        Paragraph::Picture(_) => add("[picture]", FontId::proportional(size), false),
        Paragraph::Text { kind, spans } => {
            for s in spans {
                let font = match (kind, s.bold) {
                    (Kind::Heading, _) => FontId::proportional(size * 1.3),
                    (_, true) => FontId::new(size * 0.95, crate::markdown::bold_family()),
                    _ => FontId::proportional(size),
                };
                add(&s.text, font, s.italic || *kind == Kind::Quote);
            }
            if spans.is_empty() {
                add(" ", FontId::proportional(size), false);
            }
        }
    }
    job
}

impl Reading {
    fn place(&self) -> Place {
        // Not drawn yet: where it was to open.
        let n = match (self.page.want, self.page.laid) {
            (Some(n), _) => n,
            (None, None) => 0,
            (None, Some((_, size))) => self.page.first(|n| {
                (self.chapter.paragraphs.get(n)).map_or(0.0, |p| gap(p, f32::from(size)))
            }),
        };
        Place {
            chapter: self.at,
            paragraph: u32::try_from(n).unwrap_or(u32::MAX),
        }
    }

    /// How much of the book is read.
    fn percent(&self) -> u8 {
        let page = &self.page;
        let end =
            page.laid.is_some() && page.want.is_none() && page.y + page.view + 1.0 >= page.end();
        let paragraphs = self.chapter.paragraphs.len();
        self.reader.percent(self.place(), paragraphs, end)
    }

    fn keep(&mut self, engine: &mut Engine) -> Result<(), String> {
        let place = self.place();
        self.follow.keep(engine, &self.id, place)
    }

    fn go(&mut self, to: Place) -> Result<(), String> {
        if to.chapter != self.at {
            self.chapter = self.reader.chapter(to.chapter)?;
            self.at = to.chapter;
        }
        self.page = Page::at(to.paragraph);
        Ok(())
    }

    /// Takes in the pictures that are ready.
    fn take_pictures(&mut self, ctx: &egui::Context, width: f32, size: f32) {
        let mut changed = Vec::new();
        for (n, shown) in &mut self.page.pictures {
            let Shown::Coming(coming) = shown else {
                continue;
            };
            let got = match coming.try_recv() {
                Ok(got) => got,
                Err(TryRecvError::Empty) => continue,
                Err(TryRecvError::Disconnected) => Err(String::new()),
            };
            *shown = match got {
                Ok(p) => {
                    let pixels = [p.width as usize, p.height as usize];
                    let image = egui::ColorImage::from_rgba_unmultiplied(pixels, &p.rgba);
                    let options = egui::TextureOptions::LINEAR;
                    let texture = ctx.load_texture("book", image, options);
                    changed.push((*n, fitted(&texture, width).y + size * 0.7));
                    Shown::Texture(texture)
                }
                Err(_) => Shown::Bad,
            };
        }
        for (n, height) in changed {
            self.page.resize(n, height);
        }
    }

    /// Asks for the picture of paragraph `n`, unless it is here or two are
    /// on their way already.
    fn ask_picture(&mut self, n: usize) {
        let coming = |s: &&Shown| matches!(s, Shown::Coming(_));
        if self.page.pictures.contains_key(&n)
            || self.page.pictures.values().filter(coming).count() >= DECODING
        {
            return;
        }
        let Some(Paragraph::Picture(Some(number))) = self.chapter.paragraphs.get(n) else {
            return;
        };
        let shown = match self.reader.picture(*number) {
            Ok(Some(bytes)) => {
                let (send, coming) = channel();
                std::thread::spawn(move || {
                    let _ = send.send(decode(&bytes, MAX_PIXELS));
                });
                Shown::Coming(coming)
            }
            _ => Shown::Bad,
        };
        self.page.pictures.insert(n, shown);
    }

    /// Lays out what is within a screen of the view.
    fn measure(&mut self, ui: &egui::Ui, width: f32, size: f32) {
        let screen = ui.available_height();
        let top = self.page.y - screen;
        let mut n = (self.page.starts.partition_point(|s| *s <= top)).saturating_sub(1);
        while n < self.page.heights.len() && self.page.starts[n] < self.page.y + 2.0 * screen {
            if !std::mem::replace(&mut self.page.measured[n], true) {
                let p = &self.chapter.paragraphs[n];
                let job = text(p, width, size, Color32::WHITE);
                let height = ui.fonts_mut(|f| f.layout_job(job)).size().y;
                self.page.resize(n, height + gap(p, size));
            }
            n += 1;
        }
    }

    /// The text, scrolled. True: on to the next chapter.
    fn text(&mut self, ui: &mut egui::Ui, p: &Pal, size: u8, colour: Color32, last: bool) -> bool {
        let laid = Some((ui.available_width().min(COLUMN), size));
        let (width, points) = (ui.available_width().min(COLUMN), f32::from(size));
        if self.page.laid != laid {
            let to = self.place().paragraph;
            self.page = Page::at(to);
            self.page.laid = laid;
            let paragraphs = &self.chapter.paragraphs;
            self.page.heights = paragraphs.iter().map(|p| guess(p, width, points)).collect();
            self.page.measured = vec![false; paragraphs.len()];
            self.page.add_up();
        }
        self.take_pictures(ui.ctx(), width, points);
        if let Some(to) = self.page.want.take() {
            let last = self.page.heights.len().saturating_sub(1);
            self.page.y = self.page.starts[to.min(last)];
        }
        self.measure(ui, width, points);
        let mut next = false;
        let mut near = 0..0;
        let page = &self.page;
        let out = egui::ScrollArea::vertical()
            .id_salt(("book", self.id, self.at))
            .auto_shrink(false)
            .vertical_scroll_offset(page.y)
            .show_viewport(ui, |ui, view| {
                let origin = ui.max_rect().min;
                let left = ((ui.available_width() - width) / 2.0).max(0.0);
                // Room below, so the last paragraph too can stand at the top.
                let last_start = page.starts.iter().rev().nth(1).copied().unwrap_or(0.0);
                let height = (last_start + view.height()).max(page.end() + 60.0);
                ui.set_height(height);
                ui.set_width(ui.available_width());
                let at = |y: f32| (page.starts.partition_point(|s| *s <= y)).saturating_sub(1);
                let count = page.heights.len();
                near = at(view.min.y - view.height()).min(count)
                    ..(at(view.max.y + view.height()) + 1).min(count);
                let seen = at(view.min.y).min(count)..(at(view.max.y) + 1).min(count);
                // Scrolled far at once: right in the next frame.
                if page.measured[seen.clone()].contains(&false) {
                    ui.ctx().request_repaint();
                }
                for n in seen {
                    let p = &self.chapter.paragraphs[n];
                    let x = left + indent(p, points);
                    let min = origin + vec2(x, page.starts[n]);
                    if let Some(Shown::Texture(texture)) = page.pictures.get(&n) {
                        let size = fitted(texture, width);
                        let min = min + vec2((width - size.x) / 2.0, 0.0);
                        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
                        let rect = Rect::from_min_size(min, size);
                        ui.painter().image(texture.id(), rect, uv, Color32::WHITE);
                        continue;
                    }
                    let galley = ui.fonts_mut(|f| f.layout_job(text(p, width, points, colour)));
                    let rect = Rect::from_min_size(min, galley.size());
                    // A label, so a screen reader reads it.
                    ui.put(rect, egui::Label::new(galley).selectable(false));
                }
                if !last {
                    let min = origin + vec2(left, page.end() + 10.0);
                    let rect = Rect::from_min_size(min, vec2(140.0, 32.0));
                    // A button is in the theme's colours on any page.
                    let name = RichText::new("Next chapter").color(p.text);
                    next = ui.put(rect, egui::Button::new(name)).clicked();
                }
            });
        self.page.y = out.state.clamped_offset().y;
        self.page.view = out.inner_rect.height();
        (self.page.pictures).retain(|n, _| near.contains(n));
        for n in near {
            self.ask_picture(n);
        }
        next
    }
}

fn fitted(texture: &egui::TextureHandle, width: f32) -> Vec2 {
    let size = texture.size_vec2();
    size * (width / size.x.max(1.0)).min(1.0)
}

/// What a press in the open book asks for.
enum Press {
    Close,
    Go(Place),
    Step(i32),
    List(Option<List>),
    Mark(Place),
    Size(u8),
    Colours(BookColours),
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
        let Some(done) = self.adding.as_ref().and_then(AddingBook::finished) else {
            return;
        };
        self.adding = None;
        match done.and_then(|book| self.engine.add_book(book)) {
            Ok(id) => {
                let title = self.book(&id).map_or("", |b| &b.title);
                self.status = format!("added to Books: {title}");
            }
            Err(e) if self.dialog.is_none() => self.dialog = Some(Dialog::Notice(e)),
            Err(e) => self.status = e,
        }
    }

    /// The setting goes off: `erase` the books or keep them.
    pub(crate) fn books_off(&mut self, erase: bool) -> Result<(), String> {
        self.close_books();
        self.adding = None;
        // Kept books work without it; our other devices stop writing.
        let _ = self.engine.set_books_sync(false);
        if erase {
            self.engine.erase_books()?;
        }
        self.engine.books_on = false;
        Ok(())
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
        let mut reader = self.engine.open_book(&id)?;
        let info = self.book(&id).ok_or("this book is gone")?;
        let (title, place) = (info.title.clone(), info.place);
        Ok(Reading {
            id,
            title,
            at: place.chapter,
            chapter: reader.chapter(place.chapter)?,
            reader,
            list: None,
            page: Page::at(place.paragraph),
            follow: Follow::new(place),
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
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                let elsewhere = self.engine.books_elsewhere();
                if self.engine.books_here().is_empty() && elsewhere.is_empty() {
                    ui.label(RichText::new("No books yet.").color(p.dim));
                }
                for b in self.engine.books_here() {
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
                for b in elsewhere {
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
        let chapters = r.reader.chapter_titles().len();
        let last = r.at as usize + 1 >= chapters;
        let marks = self.book(&r.id).map_or(&[][..], |b| &b.bookmarks);
        let place = r.place();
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
                    let title = format!("{} · {}/{chapters} · {}%", r.title, r.at + 1, r.percent());
                    ui.add(egui::Label::new(RichText::new(title).strong()).truncate());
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
                    for (list, name) in
                        [(List::Contents, "Contents"), (List::Bookmarks, "Bookmarks")]
                    {
                        let on = r.list == Some(list);
                        if ui.selectable_label(on, name).clicked() {
                            press = Some(Press::List((!on).then_some(list)));
                        }
                    }
                    if r.list.is_none() {
                        let here = marks.iter().any(|m| m.place == place);
                        let name = if here {
                            "Remove bookmark"
                        } else {
                            "Add bookmark"
                        };
                        if ui.button(name).raised().clicked() {
                            press = Some(Press::Mark(place));
                        }
                    }
                    for (on, by, name) in [(r.at > 0, -1, "Previous"), (!last, 1, "Next")] {
                        let button = egui::Button::new(name);
                        if ui.add_enabled(on, button).raised().clicked() {
                            press = Some(Press::Step(by));
                        }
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
                    egui::ComboBox::from_id_salt("book-colours")
                        .selected_text(colours.name())
                        .show_ui(ui, |ui| {
                            for c in BookColours::ALL {
                                if ui.selectable_label(c == colours, c.name()).clicked() {
                                    press = Some(Press::Colours(c));
                                }
                            }
                        });
                });
            });
        let rgb = |c: u32| {
            let [_, r, g, b] = c.to_be_bytes();
            Color32::from_rgb(r, g, b)
        };
        let (back, text) = (colours.pair()).map_or((p.bg, p.text), |(b, t)| (rgb(b), rgb(t)));
        ui.painter()
            .rect_filled(ui.available_rect_before_wrap(), 0, back);
        egui::Frame::new().inner_margin(12).show(ui, |ui| {
            // Buttons and lists keep the theme's colours, but not on this page.
            ui.visuals_mut().override_text_color = Some(text);
            if let Some(list) = r.list {
                press = book_marks(ui, r, list, marks).or(press.take());
            } else if r.text(ui, p, size, text, last) {
                press = Some(Press::Step(1));
            }
        });
        if self.dialog.is_none() && press.is_none() && r.list.is_none() {
            press = book_keys(ui, &mut r.page);
        }
        press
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
                // The text is drawn anew after it, from where it was.
                let to = r.place();
                r.list = list;
                r.go(to)
            }
            Press::Go(to) => {
                r.list = None;
                self.go_in_book(r, to)
            }
            Press::Step(by) => {
                let chapters = r.reader.chapter_titles().len();
                match r.at.checked_add_signed(by) {
                    Some(chapter) if (chapter as usize) < chapters => {
                        r.list = None;
                        let paragraph = 0;
                        self.go_in_book(r, Place { chapter, paragraph })
                    }
                    _ => Ok(()),
                }
            }
            Press::Mark(place) => {
                let words = match place.chapter == r.at {
                    true => r.chapter.words(place.paragraph as usize),
                    false => String::new(),
                };
                let done = self.engine.switch_bookmark(&r.id, place, &words);
                done.map(|_| ())
            }
            Press::Size(size) => self.engine.set_book_size(size),
            Press::Colours(colours) => self.engine.set_book_colours(colours),
        };
        if let Err(e) = done {
            self.status = e;
        }
        true
    }

    fn go_in_book(&mut self, r: &mut Reading, to: Place) -> Result<(), String> {
        let moved = to.chapter != r.at;
        r.go(to)?;
        match moved {
            true => r.keep(&mut self.engine),
            false => Ok(()),
        }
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
        List::Contents => r.reader.chapter_titles().collect(),
        List::Bookmarks => marks.iter().map(|m| m.words.as_str()).collect(),
    };
    if titles.is_empty() {
        ui.label("No bookmarks yet: Add bookmark, over the text, keeps your place.");
    }
    let height = 26.0;
    egui::ScrollArea::vertical()
        .id_salt(("book-list", list == List::Contents))
        .auto_shrink(false)
        .show_rows(ui, height, titles.len(), |ui, rows| {
            for n in rows {
                let place = match list {
                    List::Contents => Place {
                        chapter: u32::try_from(n).unwrap_or(u32::MAX),
                        paragraph: 0,
                    },
                    List::Bookmarks => marks[n].place,
                };
                let number = place.chapter + 1;
                let name = match (list, titles[n]) {
                    (List::Contents, "") => format!("Chapter {number}"),
                    (List::Contents, title) => title.to_string(),
                    (List::Bookmarks, words) => format!("{number}: {words}"),
                };
                ui.horizontal(|ui| {
                    ui.set_height(height);
                    if list == List::Bookmarks && ui.link("Remove").clicked() {
                        press = Some(Press::Mark(place));
                    }
                    let here = list == List::Contents && place.chapter == r.at;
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

/// Pages by the keyboard; past the end of a chapter, on to the next.
fn book_keys(ui: &mut egui::Ui, page: &mut Page) -> Option<Press> {
    if ui.ctx().memory(|m| m.focused().is_some()) {
        return None;
    }
    let pressed = |key| ui.input(|i| i.key_pressed(key));
    let screen = (page.view - 40.0).max(40.0);
    if pressed(Key::ArrowLeft) {
        return Some(Press::Step(-1));
    }
    if pressed(Key::ArrowRight) {
        return Some(Press::Step(1));
    }
    if pressed(Key::PageDown) || pressed(Key::Space) {
        if page.y + page.view >= page.end() {
            return Some(Press::Step(1));
        }
        page.y += screen;
    } else if pressed(Key::PageUp) {
        page.y = (page.y - screen).max(0.0);
    } else if pressed(Key::ArrowDown) {
        page.y += 40.0;
    } else if pressed(Key::ArrowUp) {
        page.y = (page.y - 40.0).max(0.0);
    }
    None
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // tests only
    use super::*;
    use crate::chat::tests::texts;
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
            let pos = at + vec2(3.0, 4.0);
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

        fn reading(&self) -> &Reading {
            (self.chat.books.as_ref().unwrap().reading.as_ref()).unwrap()
        }
    }

    fn fb2() -> Vec<u8> {
        // One black pixel.
        const DOT: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAAAAAA6fptVAAAACklEQVR4nGNgAAAAAgABSK+kcQAAAABJRU5ErkJggg==";
        let chapter = |n: usize| {
            let lines: String = (0..80)
                .map(|p| format!("<p>chapter {n} line {p}</p>"))
                .collect();
            format!("<section><title><p>Part {n}</p></title><image href=\"#a\"/>{lines}</section>")
        };
        format!(
            "<?xml version=\"1.0\"?><FictionBook><description><title-info><author>\
             <first-name>Ann</first-name></author><book-title>Long Way</book-title></title-info>\
             </description><body>{}{}</body><binary id=\"a\">{DOT}</binary></FictionBook>",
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
            shown.contains("Long Way · 1/2 · 0%") && shown.contains("chapter 1 line 0"),
            "{shown}"
        );
        assert!(!shown.contains("chapter 1 line 79"), "only what is in view");
        assert!(w.reading().page.measured.contains(&false), "nor laid out");
        w.wait(|w| {
            let pictures = &w.reading().page.pictures;
            pictures.values().any(|p| matches!(p, Shown::Texture(_)))
        });

        // Through the first chapter by the keyboard: every line, then the next.
        let mut seen = String::new();
        for _ in 0..60 {
            seen += &w.shown();
            if w.reading().at == 1 {
                break;
            }
            w.key(Key::PageDown);
        }
        assert_eq!(w.reading().at, 1);
        for n in 0..80 {
            assert!(seen.contains(&format!("chapter 1 line {n}\n")), "{n}");
        }

        // A bookmark, and back to it from another chapter.
        w.key(Key::PageDown);
        w.key(Key::PageDown);
        w.click("Add bookmark");
        let place = w.reading().place();
        assert!(place.paragraph > 5);
        assert!(w.shown().contains("Remove bookmark"));
        w.click("Previous");
        assert_eq!(w.reading().at, 0);
        w.click("Bookmarks");
        let words = w.chat.engine.books_here()[0].bookmarks[0].words.clone();
        w.click(&format!("2: {words}"));
        assert!(w.shown().contains("Remove bookmark"));
        assert_eq!(w.reading().place(), place);

        // Another size keeps the place; the contents lead to a chapter.
        w.click("A+");
        w.shown();
        assert_eq!(w.chat.engine.book_size(), 20);
        assert_eq!(w.reading().place(), place);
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

    #[test]
    fn a_picture_above_does_not_move_the_text() {
        let mut page = Page {
            heights: vec![10.0; 4],
            y: 25.0,
            ..Page::default()
        };
        page.add_up();
        page.resize(0, 110.0);
        assert_eq!((page.y, page.end()), (125.0, 140.0));
        // One in view grows downwards.
        page.resize(2, 50.0);
        assert_eq!((page.y, page.end()), (125.0, 180.0));
        // Only the space after a paragraph is left of it: the next one counts.
        page.y = 105.0;
        assert_eq!((page.first(|_| 0.0), page.first(|_| 6.0)), (0, 1));
    }
}
