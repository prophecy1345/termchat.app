//! ADR-104: a chapter of an open book, cut into pages that fit the window,
//! and one of them drawn.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use eframe::egui::text::{CharIndex, LayoutJob, TextFormat};
use eframe::egui::{
    self, Align, Color32, CursorIcon, Event, FontFamily, FontId, Galley, MouseWheelUnit, Pos2,
    Rect, Role, Sense, Vec2, WidgetInfo, vec2,
};
use termchat_engine::books::{Kind, Paragraph};
use termchat_engine::engine::{BookFont, BookStyle, Found, Highlight, part_of};
use termchat_engine::icons::{self, Icon};
use termchat_engine::pages::{self, Pages, Spot};
use termchat_engine::picture::{MAX_PIXELS, Picture, decode, sides};

use crate::{markdown, sprites};

/// Pictures decoded at once.
const DECODING: usize = 2;
/// Over the text: the ribbon hangs there.
const TOP: f32 = 30.0;
/// The corner that sets a bookmark.
const CORNER: f32 = 56.0;
/// What a wheel or two fingers have to move to turn a page.
const NOTCH: f32 = 50.0;

/// The page's own colours.
#[derive(Clone, Copy)]
pub struct Ink {
    pub text: Color32,
    pub accent: Color32,
}

/// How the text looks.
#[derive(Clone, Copy, PartialEq)]
pub struct Face {
    pub size: u8,
    pub style: BookStyle,
}

impl Face {
    pub fn points(self) -> f32 {
        f32::from(self.size)
    }

    /// The widest a line gets, and the least there is beside it.
    fn margins(self) -> (f32, f32) {
        self.style
            .margins
            .pick([(900.0, 10.0), (700.0, 20.0), (520.0, 60.0)])
    }
}

/// What a press on the page asks for.
pub enum Touch {
    Turn(i32),
    Note(u32),
    Mark,
    /// This text, dragged over.
    Select(Spot, Spot),
    Highlight(Highlight),
    Unselect,
}

/// What is drawn over the text of a chapter.
pub struct Marks<'a> {
    /// The page has a bookmark.
    pub ribbon: bool,
    /// In this chapter, with their colours.
    pub highlights: Vec<(&'a Highlight, Color32)>,
    pub chosen: Option<(Spot, Spot)>,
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

/// The page as this window draws it.
#[derive(Default)]
pub struct Page {
    /// The chapter, room and text size it was laid out for.
    of: Option<(u32, Vec2, Face)>,
    blocks: Vec<Block>,
    /// Width and height of the picture in each paragraph that has one.
    sides: HashMap<usize, Vec2>,
    /// By paragraph: those on this page and beside it.
    pictures: HashMap<usize, Shown>,
    wheel: Wheel,
    /// Where the drag over the text began.
    pub anchor: Option<Spot>,
    /// The end of the selected text is in the lower half.
    pub low: bool,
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
    fn pieces(&self, pages: &Pages, by: isize) -> Vec<Piece> {
        let mut y = 0.0;
        let lines = pages.lines(by).into_iter();
        lines
            .map(|(block, from, until)| {
                let b = &self.blocks[block];
                let (top, bottom) = (b.tops[from], b.tops[until]);
                let piece = Piece {
                    block,
                    top,
                    bottom,
                    y,
                };
                y += bottom - top + b.after;
                piece
            })
            .collect()
    }

    /// Another chapter: its pictures, by size only.
    fn measure_pictures(&mut self, pages: &mut Pages) {
        self.pictures.clear();
        self.sides.clear();
        for (n, p) in pages.text.paragraphs.iter().enumerate() {
            if let Paragraph::Picture(Some(number)) = p
                && let Ok(Some(bytes)) = pages.reader.picture(*number)
                && let Some((w, h)) = sides(&bytes)
            {
                self.sides.insert(n, vec2(w as f32, h as f32));
            }
        }
    }

    #[cfg(test)]
    pub fn has_picture(&self) -> bool {
        let shown = |p: &Shown| matches!(p, Shown::Texture(_));
        self.pictures.values().any(shown)
    }

    fn lay_out(&mut self, ui: &egui::Ui, pages: &mut Pages, room: Vec2, face: Face) {
        let of = Some((pages.chapter, room, face));
        if self.of == of && pages.is_laid() {
            return;
        }
        if self.of.is_none_or(|(chapter, ..)| chapter != pages.chapter) {
            self.measure_pictures(pages);
        }
        self.of = of;
        let points = face.points();
        let paragraphs = &pages.text.paragraphs;
        let blocks = (paragraphs.iter().enumerate()).map(|(n, p)| {
            if let Paragraph::Picture(_) = p {
                // A small one is not blown up; a tall one is made to fit.
                let own =
                    (self.sides.get(&n)).map_or(vec2(room.x, points * face.style.line()), |own| {
                        let by = (room.x / own.x.max(1.0)).min(room.y / own.y.max(1.0));
                        *own * by.min(1.0)
                    });
                let block = Block {
                    tops: vec![0.0, own.y],
                    width: own.x,
                    left: (room.x - own.x) / 2.0,
                    after: points * 0.7,
                };
                return (block, vec![0]);
            }
            let ink = Ink {
                text: Color32::WHITE,
                accent: Color32::WHITE,
            };
            let galley = galley(ui, p, room.x, face, ink);
            let mut at = 0;
            let chars = galley.rows.iter().map(|r| {
                let from = at;
                at += r.char_count_including_newline().0 as u32;
                from
            });
            let tops = galley.rows.iter().map(|r| r.pos.y);
            let chars = chars.collect();
            let block = Block {
                tops: tops.chain([galley.size().y]).collect(),
                width: galley.size().x,
                left: indent(p, points),
                after: gap(p, points),
            };
            (block, chars)
        });
        let (blocks, chars): (Vec<_>, Vec<_>) = blocks.unzip();
        let measured =
            (blocks.iter().zip(chars).zip(paragraphs)).map(|((b, chars), p)| pages::Block {
                lines: b.tops.windows(2).map(|t| t[1] - t[0]).collect(),
                chars,
                after: b.after,
                heading: matches!(p, Paragraph::Text { kind, .. } if *kind == Kind::Heading),
            });
        let measured = measured.collect();
        self.blocks = blocks;
        pages.lay_out(measured, room.y);
    }

    /// Takes in the pictures that are ready, and asks for those near.
    fn load_pictures(&mut self, ctx: &egui::Context, pages: &mut Pages) {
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
        // This page first, then the next and the one before.
        let near = [0, 1, -1].into_iter().flat_map(|by| pages.lines(by));
        let near: Vec<_> = near.map(|(block, ..)| block).collect();
        self.pictures.retain(|n, _| near.contains(n));
        for n in near {
            let coming = |s: &&Shown| matches!(s, Shown::Coming(_));
            if self.pictures.values().filter(coming).count() >= DECODING {
                break;
            }
            let Some(Paragraph::Picture(Some(number))) = pages.text.paragraphs.get(n) else {
                continue;
            };
            if self.pictures.contains_key(&n) {
                continue;
            }
            let shown = match pages.reader.picture(*number) {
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

    /// The character nearest to `at`, a position on the page.
    fn spot(&self, ui: &egui::Ui, pages: &Pages, at: Pos2, face: Face) -> Option<Spot> {
        let away = |p: &Piece| (p.y - at.y).max(at.y - (p.y + p.bottom - p.top)).max(0.0);
        let text = |p: &Piece| matches!(pages.text.paragraphs[p.block], Paragraph::Text { .. });
        let pieces = self.pieces(pages, 0).into_iter().filter(text);
        let piece = pieces.min_by(|a, b| away(a).total_cmp(&away(b)))?;
        let (block, p) = (
            &self.blocks[piece.block],
            &pages.text.paragraphs[piece.block],
        );
        let (width, _) = self.of.map(|(_, room, _)| (room.x, room.y))?;
        let ink = Ink {
            text: Color32::WHITE,
            accent: Color32::WHITE,
        };
        // Not into the lines of the pages beside.
        let y = (at.y - piece.y + piece.top).clamp(piece.top, (piece.bottom - 1.0).max(piece.top));
        let cursor = galley(ui, p, width, face, ink).cursor_from_pos(vec2(at.x - block.left, y));
        Some(Spot {
            paragraph: piece.block as u32,
            into: (cursor.index.0 as u32).min(p.chars() as u32),
        })
    }

    /// All the text of this page.
    fn all_text(pages: &Pages) -> Option<(Spot, Spot)> {
        let lines = pages.lines(0);
        let (&(first, from, _), &(last, _, until)) = (lines.first()?, lines.last()?);
        let spot = |block: usize, into: u32| Spot {
            paragraph: block as u32,
            into,
        };
        let end = (pages.chars(last, until - 1).1).min(pages.text.paragraphs[last].chars() as u32);
        Some((spot(first, pages.chars(first, from).0), spot(last, end)))
    }

    /// What a screen reader says for this page.
    fn read_out(pages: &Pages) -> String {
        let mut out = String::new();
        for (block, from, until) in pages.lines(0) {
            let ((from, _), (_, until)) = (pages.chars(block, from), pages.chars(block, until - 1));
            match &pages.text.paragraphs[block] {
                Paragraph::Picture(_) => out += "[picture]",
                p => out.extend(p.plain().chars().take(until as usize).skip(from as usize)),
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
        pages: &mut Pages,
        ink: Ink,
        face: Face,
        marks: &Marks,
        keys: bool,
    ) -> Option<Touch> {
        let all = ui.available_rect_before_wrap();
        let (widest, side) = face.margins();
        let width = (all.width() - 2.0 * side).clamp(1.0, widest);
        let room = vec2(width, (all.height() - TOP).max(1.0));
        self.lay_out(ui, pages, room, face);
        self.load_pictures(ui.ctx(), pages);
        let points = face.points();
        let mut touch = None;

        let page = ui.interact(all, ui.scope_id().with("page"), Sense::click_and_drag());
        page.widget_info(|| WidgetInfo::labeled(Role::Label, true, Self::read_out(pages)));
        let clicked = page.interact_pointer_pos().filter(|_| page.clicked());
        let mut pressed = None;

        let origin = Pos2::new(all.center().x - width / 2.0, all.top() + TOP);
        let spot = |this: &Self, ui: &egui::Ui, at: Pos2| {
            this.spot(ui, pages, at - origin.to_vec2(), face)
        };
        if page.drag_started_by(egui::PointerButton::Primary) {
            let from = ui.input(|i| i.pointer.press_origin());
            self.anchor = from.and_then(|at| spot(self, ui, at));
        } else if !page.dragged() {
            self.anchor = None;
        }
        if let (Some(anchor), Some(at)) = (self.anchor, page.interact_pointer_pos())
            && let Some(to) = spot(self, ui, at)
        {
            let chosen = (anchor.min(to), anchor.max(to));
            if anchor != to && marks.chosen != Some(chosen) {
                touch = Some(Touch::Select(chosen.0, chosen.1));
            }
        }
        for piece in self.pieces(pages, 0) {
            let block = &self.blocks[piece.block];
            let p = &pages.text.paragraphs[piece.block];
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
            let galley = galley(ui, p, width, face, ink);
            let at = min - vec2(0.0, piece.top);
            // Italics may lean out of the sides.
            let clip = Rect::from_x_y_ranges(all.x_range(), lines.y_range());
            let painter = ui.painter().with_clip_rect(clip.intersect(ui.clip_rect()));
            let len = p.chars() as u32;
            let behind = |from: Spot, to: Spot, colour: Color32| {
                let part = part_of(piece.block as u32, len, from, to);
                let rects = part.map_or(Vec::new(), |(a, b)| stretch(&galley, a, b - a));
                let rects = rects.into_iter().map(|(r, _)| r.translate(at.to_vec2()));
                let rects: Vec<_> = rects.filter(|r| r.intersects(clip)).collect();
                for rect in &rects {
                    painter.rect_filled(*rect, 0, colour);
                }
                rects
            };
            for (h, colour) in &marks.highlights {
                let rects = behind(h.from, h.to, *colour);
                if clicked.is_some_and(|at| rects.iter().any(|r| r.contains(at))) {
                    pressed = Some(*h);
                }
                // A note is told by a small square at the end of its text.
                if !h.note.is_empty()
                    && h.to.paragraph as usize == piece.block
                    && let Some(rect) = rects.last()
                {
                    let square =
                        Rect::from_min_size(rect.right_bottom() - vec2(0.0, 5.0), Vec2::splat(5.0));
                    painter.rect_filled(square, 0, ink.accent);
                }
            }
            if let Some((from, to)) = marks.chosen
                && let Some(last) = behind(from, to, ink.accent.gamma_multiply(0.3)).last()
            {
                self.low = last.bottom() > all.center().y;
            }
            if let Some((spot, len)) = pages.found()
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

        if let Some(at) = clicked {
            let part = (at.x - all.left()) / all.width();
            touch = match (marks.chosen, pressed) {
                (Some(_), _) => Some(Touch::Unselect),
                (None, Some(h)) => Some(Touch::Highlight(h.clone())),
                _ if part < 0.3 => Some(Touch::Turn(-1)),
                _ if part > 0.7 => Some(Touch::Turn(1)),
                _ => None,
            };
        }

        // Last, so it wins over the side and over a footnote.
        let corner = Rect::from_min_size(all.right_top() - vec2(CORNER, 0.0), Vec2::splat(CORNER));
        let ribbon = ui.interact(corner, ui.scope_id().with("ribbon"), Sense::click());
        let name = if marks.ribbon {
            "Remove bookmark"
        } else {
            "Add bookmark"
        };
        ribbon.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
        let icon = if marks.ribbon {
            Icon::Bookmark
        } else {
            Icon::BookmarkOpen
        };
        let side = f32::from(icons::SIDE) * 1.5;
        let faint = if marks.ribbon || ribbon.hovered() || ribbon.has_focus() {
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
            let (select, leave) = ui.input(|i| {
                let select = i.modifiers.command && i.key_pressed(egui::Key::A);
                (select, i.key_pressed(egui::Key::Escape))
            });
            if select && let Some((from, to)) = Self::all_text(pages) {
                touch = Some(Touch::Select(from, to));
            } else if leave && marks.chosen.is_some() {
                touch = Some(Touch::Unselect);
            }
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

pub fn galley(ui: &egui::Ui, p: &Paragraph, width: f32, face: Face, ink: Ink) -> Arc<Galley> {
    let size = face.points();
    let heading = matches!(p, Paragraph::Text { kind, .. } if *kind == Kind::Heading);
    let verse = matches!(p, Paragraph::Text { kind, .. } if *kind == Kind::Verse);
    // The letters of a heading are larger.
    let line = face.style.line() * if heading { 1.2 } else { 1.0 };
    let mut job = LayoutJob::default();
    job.wrap.max_width = (width - indent(p, size)).max(size);
    let mut add = |text: &str, font, italics, note: bool| {
        let format = TextFormat {
            font_id: font,
            color: if note { ink.accent } else { ink.text },
            italics,
            // The mark of a footnote stands at the top of a lower line.
            line_height: Some(size * if note { 1.0 } else { line }),
            valign: if note { Align::TOP } else { Align::BOTTOM },
            ..TextFormat::default()
        };
        job.append(text, 0.0, format);
    };
    let (family, bold, by) = match face.style.font {
        BookFont::Sans => (FontFamily::Proportional, markdown::bold_family(), 0.95),
        BookFont::Serif => (
            markdown::serif_family(false),
            markdown::serif_family(true),
            1.0,
        ),
        BookFont::Mono => (FontFamily::Monospace, markdown::bold_family(), 1.0),
    };
    let plain = FontId::new(size, family.clone());
    let bold = |by: f32| FontId::new(size * by, bold.clone());
    match p {
        Paragraph::Picture(_) => add("[picture]", plain, false, false),
        Paragraph::Text { spans, .. } if spans.is_empty() => add(" ", plain, false, false),
        Paragraph::Text { kind, spans } => {
            for s in spans {
                let font = match (s.note, kind, s.bold) {
                    (Some(_), ..) => bold(0.72),
                    (_, Kind::Heading, _) => FontId::new(size * 1.3, family.clone()),
                    (_, _, true) => bold(by),
                    _ => plain.clone(),
                };
                let italics = s.italic || *kind == Kind::Quote;
                add(&s.text, font, italics, s.note.is_some());
            }
        }
    }
    let ragged = ui.fonts_mut(|f| f.layout_job(job.clone()));
    if !face.style.justified || heading || verse {
        return ragged;
    }
    widen_spaces(&mut job, &ragged);
    let even = ui.fonts_mut(|f| f.layout_job(job));
    // A word that moved to another line would leave a hole.
    let same = even.rows.len() == ragged.rows.len();
    if same { even } else { ragged }
}

/// Justifies all lines but the last by their spaces: egui's own way spreads
/// the letters.
fn widen_spaces(job: &mut LayoutJob, ragged: &Galley) {
    let (mut wider, mut space) = (Vec::new(), 0.0f32);
    let mut chars = job.text.char_indices().map(|(at, _)| at);
    let rows = ragged.rows.split_last().map_or(&[][..], |(_, rows)| rows);
    for row in rows {
        let ats: Vec<_> = chars.by_ref().take(row.glyphs.len()).collect();
        let ink = row.glyphs.iter().rposition(|g| !g.chr.is_whitespace());
        let Some(last) = ink else { continue };
        let words =
            (1..=last).filter(|n| row.glyphs[n - 1].chr == ' ' && row.glyphs[*n].chr != ' ');
        let words: Vec<_> = words.collect();
        // A point is left for rounding.
        let room = job.wrap.max_width - row.glyphs[last].max_x() - 1.0;
        let by = room.max(0.0) / words.len().max(1) as f32;
        let after = row.glyphs[last..]
            .last()
            .map_or(0.0, egui::epaint::text::Glyph::max_x);
        space = space.max(after - row.glyphs[last].max_x());
        wider.extend(words.into_iter().map(|n| (ats[n], by)));
    }
    let mut wider = wider.into_iter().peekable();
    let mut sections = Vec::new();
    for mut section in std::mem::take(&mut job.sections) {
        while let Some((at, by)) = wider.next_if(|(at, _)| *at < section.byte_range.end.0) {
            let mut before = section.clone();
            before.byte_range.end.0 = at;
            section.byte_range.start.0 = at;
            if before.byte_range.start < before.byte_range.end {
                sections.push(before);
            }
            section.leading_space = by;
        }
        sections.push(section);
    }
    job.sections = sections;
    // The space that ends a line needs room, too, or egui breaks it earlier.
    job.wrap.max_width += space;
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
    fn justified_lines_end_together() {
        use termchat_engine::books::Span;
        let ctx = egui::Context::default();
        crate::chat::Pal::fonts(&ctx);
        let span = |text: &str, bold| Span {
            text: text.into(),
            bold,
            italic: false,
            note: None,
        };
        let spans = vec![
            span(
                &"\u{441}\u{43b}\u{43e}\u{432}\u{430} and words of any length ".repeat(9),
                false,
            ),
            span("bold in the middle ", true),
            span(&"then on ".repeat(20), false),
        ];
        let kind = Kind::Text;
        let p = Paragraph::Text { kind, spans };
        let ink = Ink {
            text: Color32::WHITE,
            accent: Color32::WHITE,
        };
        let mut style = BookStyle::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            for font in BookFont::ALL {
                style.font = font;
                style.justified = false;
                let ragged = galley(ui, &p, 400.0, Face { size: 18, style }, ink);
                style.justified = true;
                let even = galley(ui, &p, 400.0, Face { size: 18, style }, ink);
                assert_eq!(even.text(), ragged.text());
                let (last, rows) = even.rows.split_last().unwrap();
                let end = |r: &egui::epaint::text::PlacedRow| {
                    let ink = r.glyphs.iter().rfind(|g| g.chr != ' ').unwrap();
                    ink.max_x()
                };
                for (row, old) in rows.iter().zip(&ragged.rows) {
                    assert!((396.0..=400.0).contains(&end(row)), "{}", end(row));
                    assert_eq!(row.glyphs.len(), old.glyphs.len(), "the same lines");
                    // Letters of a word stay together.
                    let first = |r: &egui::epaint::text::PlacedRow| r.glyphs[1].pos.x;
                    assert!((first(row) - first(old)).abs() <= 1.0);
                }
                assert!(end(last) <= 400.0);
            }
        });
        out.textures_delta.clear();
    }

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
