//! ADR-104: a chapter of an open book, cut into pages that fit the window,
//! and one of them drawn.

use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use eframe::egui::text::{CharIndex, LayoutJob, TextFormat};
use eframe::egui::{
    self, Align, Color32, CursorIcon, Event, FontId, Galley, MouseWheelUnit, Pos2, Rect, Role,
    Sense, Vec2, WidgetInfo, vec2,
};
use termchat_engine::books::{Chapter, Kind, Paragraph};
use termchat_engine::engine::{BookReader, Found, Place};
use termchat_engine::icons::{self, Icon};
use termchat_engine::pages;
use termchat_engine::picture::{MAX_PIXELS, Picture, decode, sides};

use crate::sprites;

/// The widest a line of a book gets.
const COLUMN: f32 = 700.0;
/// Pictures decoded at once.
const DECODING: usize = 2;
/// Beside the text, and over it: the ribbon hangs there.
const SIDE: f32 = 20.0;
const TOP: f32 = 30.0;
/// The corner that sets a bookmark.
const CORNER: f32 = 56.0;
/// What a wheel or two fingers have to move to turn a page.
const NOTCH: f32 = 50.0;

/// A place in a chapter: characters `into` a paragraph, as the engine counts.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Spot {
    pub paragraph: u32,
    pub into: u32,
}

impl Spot {
    /// The last page, whatever it begins with.
    pub const END: Self = Self {
        paragraph: u32::MAX,
        into: 0,
    };
}

/// The page's own colours.
#[derive(Clone, Copy)]
pub struct Ink {
    pub text: Color32,
    pub accent: Color32,
}

/// What a press on the page asks for.
pub enum Touch {
    Turn(i32),
    Note(u32),
    Mark,
}

enum Shown {
    Coming(Receiver<Result<Picture, String>>),
    Texture(egui::TextureHandle),
    Bad,
}

/// A paragraph or a picture, laid out. The letters themselves are not kept:
/// a chapter of them takes megabytes, and egui lays a page out in no time.
struct Block {
    /// The top of each line, then the bottom of the last.
    tops: Vec<f32>,
    /// The character each line begins with.
    chars: Vec<u32>,
    width: f32,
    left: f32,
    after: f32,
}

/// The lines of a block on a page, from `top` to `bottom` of its own.
struct Piece {
    block: usize,
    top: f32,
    bottom: f32,
    y: f32,
}

struct Laid {
    /// The room and the text size it was laid out for.
    of: (Vec2, u8),
    blocks: Vec<Block>,
    starts: Vec<(u32, u32)>,
    /// The page of the book each one shows, up to its end.
    numbers: Vec<u32>,
}

impl Laid {
    fn start(&self, page: usize) -> Spot {
        let (paragraph, line) = self.starts[page];
        let chars = self.blocks.get(paragraph as usize).map(|b| &b.chars);
        let into = chars.and_then(|c| c.get(line as usize));
        Spot {
            paragraph,
            into: into.copied().unwrap_or(0),
        }
    }

    fn with(&self, spot: Spot) -> usize {
        let after = (0..self.starts.len()).rev();
        after
            .into_iter()
            .find(|n| self.start(*n) <= spot)
            .unwrap_or(0)
    }

    /// The paragraphs that begin on `page`; none: the one that fills it.
    fn own(&self, page: usize) -> RangeInclusive<u32> {
        let (from, line) = self.starts[page];
        let first = from + u32::from(line > 0);
        let last = match self.starts.get(page + 1) {
            Some(&(next, line)) => (next + u32::from(line > 0)).saturating_sub(1),
            None => (self.blocks.len() as u32).saturating_sub(1),
        };
        match first <= last {
            true => first..=last,
            false => from..=from,
        }
    }

    fn pieces(&self, page: usize) -> Vec<Piece> {
        let (from, line) = self.starts[page];
        let end = self.starts.get(page + 1).copied();
        let (last, last_line) = end.unwrap_or((self.blocks.len() as u32, 0));
        let mut y = 0.0;
        let mut pieces = Vec::new();
        for (n, b) in self.blocks.iter().enumerate().skip(from as usize) {
            let first = if n == from as usize { line } else { 0 };
            let until = match n.cmp(&(last as usize)) {
                std::cmp::Ordering::Less => b.tops.len() - 1,
                std::cmp::Ordering::Equal if last_line > 0 => last_line as usize,
                _ => break,
            };
            let (top, bottom) = (b.tops[first as usize], b.tops[until]);
            pieces.push(Piece {
                block: n,
                top,
                bottom,
                y,
            });
            y += bottom - top + b.after;
        }
        pieces
    }
}

/// A chapter, open on one of its pages.
pub struct Page {
    pub chapter: u32,
    text: Chapter,
    /// Width and height of the picture in each paragraph that has one.
    sides: HashMap<usize, Vec2>,
    /// The first words in view: they stay there when the window changes.
    first: Spot,
    /// Characters to point out, until the page is turned.
    found: Option<(Spot, u32)>,
    /// What the engine keeps: the paragraph gone to, then the page's first.
    paragraph: u32,
    laid: Option<Laid>,
    now: usize,
    /// By paragraph: those on this page and beside it.
    pictures: HashMap<usize, Shown>,
    wheel: Wheel,
}

/// One notch of a wheel is a page; so is one move of two fingers, however
/// long the page glides after it.
#[derive(Default)]
struct Wheel {
    moved: f32,
    last: f64,
    done: bool,
}

impl Wheel {
    fn turn(&mut self, now: f64, unit: MouseWheelUnit, delta: Vec2) -> Option<i32> {
        if now - std::mem::replace(&mut self.last, now) > 0.2 {
            (self.moved, self.done) = (0.0, false);
        }
        let by = if delta.x.abs() > delta.y.abs() {
            delta.x
        } else {
            delta.y
        };
        let smooth = unit == MouseWheelUnit::Point;
        self.moved += if smooth { by } else { by * NOTCH };
        if self.done || self.moved.abs() < NOTCH {
            return None;
        }
        let by = if self.moved < 0.0 { 1 } else { -1 };
        (self.moved, self.done) = (0.0, smooth);
        Some(by)
    }
}

impl Page {
    pub fn open(reader: &mut BookReader, chapter: u32, spot: Spot) -> Result<Self, String> {
        let text = reader.chapter(chapter)?;
        let mut found = HashMap::new();
        for (n, p) in text.paragraphs.iter().enumerate() {
            if let Paragraph::Picture(Some(number)) = p
                && let Some((w, h)) = reader.picture(*number)?.and_then(|bytes| sides(&bytes))
            {
                found.insert(n, vec2(w as f32, h as f32));
            }
        }
        let mut page = Self {
            chapter,
            text,
            sides: found,
            first: spot,
            found: None,
            paragraph: 0,
            laid: None,
            now: 0,
            pictures: HashMap::new(),
            wheel: Wheel::default(),
        };
        page.go(spot, 0);
        Ok(page)
    }

    /// `found`: how many characters there to point out.
    pub fn go(&mut self, spot: Spot, found: u32) {
        self.first = spot;
        self.found = (found > 0).then_some((spot, found));
        let last = (self.text.paragraphs.len() as u32).saturating_sub(1);
        self.paragraph = spot.paragraph.min(last);
        self.settle();
    }

    /// On the page with the first words in view.
    fn settle(&mut self) {
        if let Some(l) = &self.laid {
            self.now = l.with(self.first);
            let own = l.own(self.now);
            if !own.contains(&self.paragraph) {
                self.paragraph = *own.start();
            }
        }
    }

    /// `false`: there is no such page in this chapter.
    pub fn turn(&mut self, by: i32) -> bool {
        let Some(l) = &self.laid else { return false };
        let to = self.now.checked_add_signed(by as isize);
        let Some(to) = to.filter(|n| *n < l.starts.len()) else {
            return false;
        };
        self.now = to;
        self.first = l.start(to);
        self.paragraph = *l.own(to).start();
        self.found = None;
        true
    }

    pub fn place(&self) -> Place {
        Place {
            chapter: self.chapter,
            paragraph: self.paragraph,
        }
    }

    /// The first words in view.
    pub fn spot(&self) -> Spot {
        self.first
    }

    #[cfg(test)]
    pub fn has_picture(&self) -> bool {
        let shown = |p: &Shown| matches!(p, Shown::Texture(_));
        self.pictures.values().any(shown)
    }

    pub fn words(&self, paragraph: u32) -> String {
        self.text.words(paragraph as usize)
    }

    /// Whether `place` belongs to this page.
    pub fn has(&self, place: Place) -> bool {
        let own = |l: &Laid| l.own(self.now).contains(&place.paragraph);
        place.chapter == self.chapter && self.laid.as_ref().is_some_and(own)
    }

    /// This page and how many there are in the chapter, from 1.
    pub fn count(&self) -> Option<(usize, usize)> {
        self.laid.as_ref().map(|l| (self.now + 1, l.starts.len()))
    }

    /// The page of the book.
    pub fn number(&self) -> Option<u32> {
        self.laid.as_ref().map(|l| l.numbers[self.now])
    }

    pub fn percent(&self, reader: &BookReader) -> u8 {
        let end = self.count().is_some_and(|(n, of)| n == of);
        reader.percent(self.place(), self.text.paragraphs.len(), end)
    }

    fn lay_out(&mut self, ui: &egui::Ui, reader: &BookReader, room: Vec2, size: u8) {
        if self.laid.as_ref().is_some_and(|l| l.of == (room, size)) {
            return;
        }
        let points = f32::from(size);
        let paragraphs = &self.text.paragraphs;
        let blocks: Vec<_> = (paragraphs.iter().enumerate())
            .map(|(n, p)| {
                if let Paragraph::Picture(_) = p {
                    // A small one is not blown up; a tall one is made to fit.
                    let own = (self.sides.get(&n)).map_or(vec2(room.x, points * 1.45), |own| {
                        let by = (room.x / own.x.max(1.0)).min(room.y / own.y.max(1.0));
                        *own * by.min(1.0)
                    });
                    return Block {
                        tops: vec![0.0, own.y],
                        chars: vec![0],
                        width: own.x,
                        left: (room.x - own.x) / 2.0,
                        after: points * 0.7,
                    };
                }
                let ink = Ink {
                    text: Color32::WHITE,
                    accent: Color32::WHITE,
                };
                let galley = galley(ui, p, room.x, points, ink);
                let mut at = 0;
                let chars = galley.rows.iter().map(|r| {
                    let from = at;
                    at += r.char_count_including_newline().0 as u32;
                    from
                });
                let tops = galley.rows.iter().map(|r| r.pos.y);
                Block {
                    chars: chars.collect(),
                    tops: tops.chain([galley.size().y]).collect(),
                    width: galley.size().x,
                    left: indent(p, points),
                    after: gap(p, points),
                }
            })
            .collect();
        let measured: Vec<_> = (blocks.iter().zip(paragraphs))
            .map(|(b, p)| pages::Block {
                lines: b.tops.windows(2).map(|t| t[1] - t[0]).collect(),
                after: b.after,
                heading: matches!(p, Paragraph::Text { kind, .. } if *kind == Kind::Heading),
            })
            .collect();
        let mut laid = Laid {
            of: (room, size),
            starts: pages::cut(&measured, room.y),
            blocks,
            numbers: Vec::new(),
        };
        // A page ends where the next one begins.
        let end = Spot {
            paragraph: paragraphs.len() as u32,
            into: 0,
        };
        let ends = (1..laid.starts.len()).map(|n| laid.start(n)).chain([end]);
        laid.numbers = ends
            .map(|s| {
                let place = Place {
                    chapter: self.chapter,
                    paragraph: s.paragraph,
                };
                reader.page(place, s.into as usize, &self.text)
            })
            .collect();
        self.laid = Some(laid);
        self.settle();
    }

    /// Takes in the pictures that are ready, and asks for those near.
    fn load_pictures(&mut self, ctx: &egui::Context, reader: &mut BookReader) {
        for shown in self.pictures.values_mut() {
            let Shown::Coming(coming) = shown else {
                continue;
            };
            let got = match coming.try_recv() {
                Ok(got) => got,
                Err(TryRecvError::Empty) => continue,
                Err(TryRecvError::Disconnected) => Err(String::new()),
            };
            *shown = got.map_or(Shown::Bad, |p| {
                let pixels = [p.width as usize, p.height as usize];
                let image = egui::ColorImage::from_rgba_unmultiplied(pixels, &p.rgba);
                Shown::Texture(ctx.load_texture("book", image, egui::TextureOptions::LINEAR))
            });
        }
        let Some(l) = &self.laid else { return };
        // This page first, then the next and the one before.
        let sides = [Some(self.now), Some(self.now + 1), self.now.checked_sub(1)];
        let pages = sides.into_iter().flatten().filter(|n| *n < l.starts.len());
        let near: Vec<_> = pages.flat_map(|n| l.pieces(n)).map(|p| p.block).collect();
        self.pictures.retain(|n, _| near.contains(n));
        for n in near {
            let coming = |s: &&Shown| matches!(s, Shown::Coming(_));
            if self.pictures.values().filter(coming).count() >= DECODING {
                break;
            }
            let Some(Paragraph::Picture(Some(number))) = self.text.paragraphs.get(n) else {
                continue;
            };
            if self.pictures.contains_key(&n) {
                continue;
            }
            let shown = match reader.picture(*number) {
                Ok(Some(bytes)) => {
                    let (send, coming) = channel();
                    std::thread::spawn(move || {
                        let _ = send.send(decode(&bytes, MAX_PIXELS));
                    });
                    Shown::Coming(coming)
                }
                _ => Shown::Bad,
            };
            self.pictures.insert(n, shown);
        }
    }

    /// What a screen reader says for this page.
    fn read_out(&self, laid: &Laid) -> String {
        let from = laid.start(self.now);
        let end = (self.now + 1 < laid.starts.len()).then(|| laid.start(self.now + 1));
        let mut out = String::new();
        for (n, p) in self.text.paragraphs.iter().enumerate() {
            let n = n as u32;
            if n < from.paragraph || end.is_some_and(|e| (n, 0) >= (e.paragraph, e.into)) {
                continue;
            }
            let skip = if n == from.paragraph { from.into } else { 0 };
            let until = end
                .filter(|e| e.paragraph == n)
                .map_or(u32::MAX, |e| e.into);
            match p {
                Paragraph::Picture(_) => out += "[picture]",
                _ => out.extend((p.plain().chars().take(until as usize)).skip(skip as usize)),
            }
            out.push('\n');
        }
        out
    }

    /// Draws the page over all the room there is. `keys`: nothing is open
    /// over it, so keys and the wheel turn it.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        reader: &mut BookReader,
        ink: Ink,
        size: u8,
        marked: bool,
        keys: bool,
    ) -> Option<Touch> {
        let all = ui.available_rect_before_wrap();
        let width = (all.width() - 2.0 * SIDE).clamp(1.0, COLUMN);
        let room = vec2(width, (all.height() - TOP).max(1.0));
        self.lay_out(ui, reader, room, size);
        self.load_pictures(ui.ctx(), reader);
        let points = f32::from(size);
        let laid = self.laid.as_ref()?;
        let mut touch = None;

        let page = ui.interact(all, ui.scope_id().with("page"), Sense::click());
        page.widget_info(|| WidgetInfo::labeled(Role::Label, true, self.read_out(laid)));
        if page.clicked()
            && let Some(at) = page.interact_pointer_pos()
        {
            let part = (at.x - all.left()) / all.width();
            match part {
                ..0.3 => touch = Some(Touch::Turn(-1)),
                0.7.. => touch = Some(Touch::Turn(1)),
                _ => {}
            }
        }

        let origin = Pos2::new(all.center().x - width / 2.0, all.top() + TOP);
        for piece in laid.pieces(self.now) {
            let block = &laid.blocks[piece.block];
            let p = &self.text.paragraphs[piece.block];
            let min = origin + vec2(block.left, piece.y);
            let lines = Rect::from_min_size(min, vec2(block.width, piece.bottom - piece.top));
            if let Paragraph::Picture(_) = p {
                match self.pictures.get(&piece.block) {
                    Some(Shown::Texture(texture)) => {
                        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
                        ui.painter().image(texture.id(), lines, uv, Color32::WHITE);
                    }
                    // Its room, until it is here.
                    _ => {
                        let font = FontId::proportional(points);
                        let middle = egui::Align2::CENTER_CENTER;
                        (ui.painter()).text(lines.center(), middle, "[picture]", font, ink.text);
                    }
                }
                continue;
            }
            let galley = galley(ui, p, width, points, ink);
            let at = min - vec2(0.0, piece.top);
            // Italics may lean out of the sides.
            let clip = Rect::from_x_y_ranges(all.x_range(), lines.y_range());
            let painter = ui.painter().with_clip_rect(clip.intersect(ui.clip_rect()));
            if let Some((spot, len)) = self.found
                && spot.paragraph as usize == piece.block
            {
                for (rect, _) in stretch(&galley, spot.into, len) {
                    let colour = ink.accent.gamma_multiply(0.3);
                    painter.rect_filled(rect.translate(at.to_vec2()), 0, colour);
                }
            }
            painter.galley(at, galley.clone(), ink.text);
            for (from, len, note) in notes(p) {
                let mark = stretch(&galley, from, len).into_iter().next();
                let Some((rect, row)) = mark else { continue };
                let top = block.tops[row];
                if top < piece.top || top >= piece.bottom {
                    continue;
                }
                let rect = rect.translate(at.to_vec2());
                let id = ui.scope_id().with(("note", piece.block, from));
                let mark = ui.interact(rect.expand(6.0), id, Sense::click());
                let name = format!("Footnote {}", note + 1);
                mark.widget_info(|| WidgetInfo::labeled(Role::Link, true, &name));
                if mark.has_focus() || mark.hovered() {
                    let line = egui::Stroke::new(1.0, ink.accent);
                    ui.painter().hline(rect.x_range(), rect.bottom(), line);
                }
                if mark.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    touch = Some(Touch::Note(note));
                }
            }
        }

        // Last, so it wins over the side and over a footnote.
        let corner = Rect::from_min_size(all.right_top() - vec2(CORNER, 0.0), Vec2::splat(CORNER));
        let ribbon = ui.interact(corner, ui.scope_id().with("ribbon"), Sense::click());
        let name = if marked {
            "Remove bookmark"
        } else {
            "Add bookmark"
        };
        ribbon.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
        let icon = if marked {
            Icon::Bookmark
        } else {
            Icon::BookmarkOpen
        };
        let side = f32::from(icons::SIDE) * 1.5;
        let faint = if marked || ribbon.hovered() || ribbon.has_focus() {
            ink.accent
        } else {
            ink.text.gamma_multiply(0.5)
        };
        let at = Pos2::new(corner.center().x - side / 2.0, corner.top() + 4.0);
        sprites::paint(ui.painter(), at, 1.5, icons::pixels(icon), faint, false);
        let ribbon = ribbon.on_hover_cursor(CursorIcon::PointingHand);
        if ribbon.on_hover_text(name).clicked() {
            touch = Some(Touch::Mark);
        }

        if keys && touch.is_none() {
            touch = self.keys(ui, page.id, all).map(Touch::Turn);
        }
        touch
    }

    fn keys(&mut self, ui: &egui::Ui, page: egui::Id, all: Rect) -> Option<i32> {
        use egui::Key;
        let focused = ui.ctx().memory(|m| m.focused());
        let over = ui.rect_contains_pointer(all);
        ui.input(|i| {
            if focused.is_none_or(|id| id == page) {
                let on = [Key::ArrowRight, Key::PageDown, Key::Space];
                let back = [Key::ArrowLeft, Key::PageUp];
                for (keys, by) in [(&on[..], 1), (&back[..], -1)] {
                    if keys.iter().any(|k| i.key_pressed(*k)) {
                        return Some(by);
                    }
                }
            }
            let mut by = None;
            for event in i.events.iter().filter(|_| over) {
                if let Event::MouseWheel {
                    unit,
                    delta,
                    modifiers,
                    ..
                } = event
                    && !modifiers.command
                {
                    by = self.wheel.turn(i.time, *unit, *delta).or(by);
                }
            }
            by
        })
    }
}

pub fn gap(p: &Paragraph, size: f32) -> f32 {
    if p.spaced() { size * 0.7 } else { 0.0 }
}

pub fn indent(p: &Paragraph, size: f32) -> f32 {
    match p {
        Paragraph::Text {
            kind: Kind::Quote | Kind::Verse,
            ..
        } => size * 2.0,
        _ => 0.0,
    }
}

pub fn galley(ui: &egui::Ui, p: &Paragraph, width: f32, size: f32, ink: Ink) -> Arc<Galley> {
    let mut job = LayoutJob::default();
    job.wrap.max_width = (width - indent(p, size)).max(size);
    let mut add = |text: &str, font, italics, note: bool| {
        let format = TextFormat {
            font_id: font,
            color: if note { ink.accent } else { ink.text },
            italics,
            // The mark of a footnote stands at the top of a lower line.
            line_height: Some(size * if note { 1.0 } else { 1.45 }),
            valign: if note { Align::TOP } else { Align::BOTTOM },
            ..TextFormat::default()
        };
        job.append(text, 0.0, format);
    };
    let plain = FontId::proportional(size);
    let bold = |by: f32| FontId::new(size * by, crate::markdown::bold_family());
    match p {
        Paragraph::Picture(_) => add("[picture]", plain, false, false),
        Paragraph::Text { spans, .. } if spans.is_empty() => add(" ", plain, false, false),
        Paragraph::Text { kind, spans } => {
            for s in spans {
                let font = match (s.note, kind, s.bold) {
                    (Some(_), ..) => bold(0.72),
                    (_, Kind::Heading, _) => FontId::proportional(size * 1.3),
                    (_, _, true) => bold(0.95),
                    _ => plain.clone(),
                };
                let italics = s.italic || *kind == Kind::Quote;
                add(&s.text, font, italics, s.note.is_some());
            }
        }
    }
    ui.fonts_mut(|f| f.layout_job(job))
}

/// The footnotes marked in a paragraph: from which character, how many, which.
fn notes(p: &Paragraph) -> Vec<(u32, u32, u32)> {
    let Paragraph::Text { spans, .. } = p else {
        return Vec::new();
    };
    let mut at = 0;
    let marks = spans.iter().filter_map(|s| {
        let (from, len) = (at, s.text.chars().count() as u32);
        at += len;
        s.note.map(|n| (from, len, n))
    });
    marks.collect()
}

/// Where `len` characters from `from` on are: a rect in each line, with its
/// number.
fn stretch(galley: &Galley, from: u32, len: u32) -> Vec<(Rect, usize)> {
    let (from, to) = (from as usize, (from + len) as usize);
    let mut at = 0;
    let mut out = Vec::new();
    for (n, row) in galley.rows.iter().enumerate() {
        let count = row.char_count_including_newline().0;
        if from < at + count && to > at {
            let x = |c: usize| row.pos.x + row.x_offset(CharIndex(c.saturating_sub(at)));
            let x = x(from)..=x(to.min(at + count));
            out.push((Rect::from_x_y_ranges(x, row.rect().y_range()), n));
        }
        at += count;
    }
    out
}

/// The words found and a few around them, in one line.
pub fn found_line(f: &Found, ink: Ink) -> LayoutJob {
    let mut job = LayoutJob::default();
    let cut = |n: u32| (f.around.char_indices().nth(n as usize)).map_or(f.around.len(), |c| c.0);
    let (from, to) = (cut(f.begins), cut(f.begins + f.len));
    let parts = [
        (&f.around[..from], ink.text),
        (&f.around[from..to], ink.accent),
        (&f.around[to..], ink.text),
    ];
    for (text, colour) in parts {
        job.append(
            text,
            0.0,
            TextFormat::simple(FontId::proportional(14.0), colour),
        );
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wheel_turns_by_notches_and_a_touchpad_by_moves() {
        let mut w = Wheel::default();
        let (line, point) = (MouseWheelUnit::Line, MouseWheelUnit::Point);
        let down = |by: f32| vec2(0.0, -by);
        assert_eq!(w.turn(1.0, line, down(1.0)), Some(1));
        assert_eq!(w.turn(1.05, line, down(1.0)), Some(1));
        assert_eq!(w.turn(1.1, line, down(-1.0)), Some(-1));
        // Two fingers: one page, and nothing while it glides on.
        let turns = |w: &mut Wheel, from: f64, by: Vec2| {
            let steps = (0..40).filter_map(|n| w.turn(from + f64::from(n) * 0.016, point, by));
            steps.collect::<Vec<_>>()
        };
        assert_eq!(turns(&mut w, 5.0, down(20.0)), [1]);
        assert_eq!(turns(&mut w, 9.0, vec2(-20.0, 3.0)), [1]);
        assert_eq!(turns(&mut w, 13.0, vec2(20.0, 3.0)), [-1]);
        // A touch by chance.
        assert!(turns(&mut w, 17.0, down(1.0)).is_empty());
    }
}
