//! ADR-102: the windows of the Books section.

use termchat_engine::books::{Kind, Paragraph};
use termchat_engine::engine::{BookColours, BookId};

use ratatui::text::Text;
use ratatui::widgets;

use super::*;
use crate::app::books::{List, Reading};

pub(super) fn list(f: &mut Frame, t: &Palette, h: &mut Hits, m: &Main, at: usize) {
    let here = m.engine.books_here().len();
    let books: Vec<_> = m.books_listed().collect();
    // The list may have got shorter on another device.
    let at = at.min(books.len().saturating_sub(1));
    let getting = m.engine.getting_book();
    let muted = Style::new().fg(t.subtext0);
    let width = usize::from(f.area().width.min(72).saturating_sub(4));
    let mut lines = Vec::new();
    if let Some(adding) = &m.adding {
        lines.push(Line::styled(
            format!("Adding a book… {}%", adding.percent()),
            Style::new().fg(t.green),
        ));
    }
    if let Some((_, percent)) = getting {
        lines.push(Line::styled(
            format!("Getting a book… {percent}%. Keep termchat.app open on both devices."),
            Style::new().fg(t.green),
        ));
    }
    if books.is_empty() {
        lines.push(Line::from("No books yet."));
    }
    for (i, b) in books.iter().enumerate() {
        let row = if i == at { chosen(t) } else { Style::new() };
        let text = match b.author.is_empty() {
            true => b.title.clone(),
            false => format!("{} — {}", b.title, b.author),
        };
        let (tail, colour) = match i >= here {
            true => {
                let mib = b.bytes().div_ceil(1 << 20);
                (format!(" · {mib} MiB, on another device"), t.subtext0)
            }
            false => (String::new(), t.text),
        };
        let text = fit(&text, width.saturating_sub(tail.chars().count())) + &tail;
        let pad = " ".repeat(width.saturating_sub(Span::raw(&text).width()));
        lines.push(Line::styled(text + &pad, row.fg(colour)));
    }
    lines.push(Line::from(""));
    lines.push(Line::styled(
        "A book is copied here. Its file stays where it was: deleting it is up to you.",
        muted,
    ));
    let linked = m.engine.has_linked_device();
    let sync = m.engine.books_sync();
    if linked {
        lines.push(Line::styled(
            match sync {
                true => "Sync with my devices: on. The list, places and bookmarks go by themselves, a book when you get it.",
                false => "Sync with my devices: off.",
            },
            muted,
        ));
    }
    if !m.engine.is_primary() {
        lines.push(Line::styled(
            "Books on this device are not in the backup: the main device makes it.",
            muted,
        ));
    }
    let mut buttons = vec![("a add book", books.is_empty(), key(KeyCode::Char('a')))];
    if !books.is_empty() {
        let enter = if at >= here { "↵ get" } else { "↵ read" };
        buttons.insert(0, (enter, true, key(KeyCode::Enter)));
        buttons.push(("d remove", false, key(KeyCode::Char('d'))));
    }
    if m.adding.is_some() {
        buttons.push(("x stop adding", false, key(KeyCode::Char('x'))));
    } else if getting.is_some() {
        buttons.push(("x stop getting", false, key(KeyCode::Char('x'))));
    }
    if linked {
        let label = if sync { "s stop syncing" } else { "s sync" };
        buttons.push((label, false, key(KeyCode::Char('s'))));
    }
    buttons.push(("esc close", false, key(KeyCode::Esc)));
    window(f, t, h, "books", lines, &buttons, 72, false);
}

pub(super) fn remove(
    f: &mut Frame,
    t: &Palette,
    h: &mut Hits,
    m: &Main,
    (id, title, everywhere): (&BookId, &str, bool),
) {
    let mut buttons = vec![("y remove", true, key(KeyCode::Char('y')))];
    let elsewhere = m.book(id).is_some_and(|b| b.is_elsewhere());
    let what = match (everywhere, elsewhere) {
        (true, _) => "Erased from ALL your devices that sync books, with its place and bookmarks.",
        (false, true) => "It is erased from this device and stays on your other one.",
        (false, false) => "Its text, place and bookmarks are erased from this device.",
    };
    if !everywhere && m.engine.books_sync() {
        buttons.push(("e everywhere", false, key(KeyCode::Char('e'))));
    }
    buttons.push(("esc cancel", false, key(KeyCode::Esc)));
    let head = match everywhere {
        true => "remove everywhere?",
        false => "remove this book?",
    };
    let lines = vec![Line::from(title), Line::default(), Line::from(what)];
    window(f, t, h, head, lines, &buttons, 60, true);
}

/// The theme with everything in a book's own two colours.
fn palette(t: &Palette, colours: BookColours) -> Palette {
    let Some((back, text)) = colours.pair() else {
        return *t;
    };
    let rgb = |c: u32| Color::Rgb((c >> 16) as u8, (c >> 8) as u8, c as u8);
    let (back, text) = (rgb(back), rgb(text));
    Palette {
        accent: text,
        panel_bg: back,
        selection_bg: Color::Reset,
        surface0: back,
        text,
        subtext0: text,
        ..*t
    }
}

fn paragraph(p: &Paragraph) -> Text<'_> {
    let line = match p {
        Paragraph::Picture(_) => Line::from("[picture]"),
        Paragraph::Text { kind, spans } => {
            let base = match kind {
                Kind::Heading => Style::new().add_modifier(Modifier::BOLD),
                Kind::Quote => Style::new().add_modifier(Modifier::ITALIC),
                Kind::Text | Kind::Verse => Style::new(),
            };
            let indent = (*kind == Kind::Verse).then(|| Span::raw("    "));
            let spans = spans.iter().map(|s| {
                let mut style = base;
                if s.bold {
                    style = style.add_modifier(Modifier::BOLD);
                }
                if s.italic {
                    style = style.add_modifier(Modifier::ITALIC);
                }
                Span::styled(s.text.as_str(), style)
            });
            indent.into_iter().chain(spans).collect()
        }
    };
    let mut lines = vec![line];
    lines.extend(p.spaced().then(Line::default));
    Text::from(lines)
}

pub(super) fn read(f: &mut Frame, t: &Palette, h: &mut Hits, m: &Main, r: &Reading) {
    let t = &palette(t, m.engine.book_colours());
    let w = f.area().width.min(80);
    let chapters = r.reader.chapter_titles().len();
    let place = format!(" · {}/{chapters} · {}%", r.at + 1, r.percent());
    let room = usize::from(w).saturating_sub(4 + place.len());
    let title = fit(&r.title, room) + &place;
    let button = |c| key(KeyCode::Char(c));
    let esc = |label| (label, false, key(KeyCode::Esc));
    let buttons = match r.list {
        None => vec![
            esc("esc close"),
            ("t contents", false, button('t')),
            match m.marked_here(r) {
                true => ("b unmark", false, button('b')),
                false => ("b mark", false, button('b')),
            },
            ("m bookmarks", false, button('m')),
            ("c colours", false, button('c')),
            ("← →", false, key(KeyCode::Right)),
        ],
        Some((List::Contents, _)) => vec![("↵ go", true, key(KeyCode::Enter)), esc("esc back")],
        Some((List::Bookmarks, _)) => vec![
            ("↵ go", true, key(KeyCode::Enter)),
            ("d remove", false, button('d')),
            esc("esc back"),
        ],
    };
    let away = match r.follow.away.filter(|_| r.list.is_none()) {
        Some(_) => vec![("You read on another device: g go there", true, button('g'))],
        None => Vec::new(),
    };
    let groups: [(&str, &[Button]); 2] = [("", &away), ("", &buttons)];
    // The page is what the borders, the buttons and the gap above them leave.
    let (foot, _) = foot_rows(t, t.accent, &groups, w.saturating_sub(4));
    let height = usize::from(f.area().height).saturating_sub(3 + foot.len());
    let blank = vec![Line::default(); height];
    let body = window_rows(f, t, h, &title, blank, &groups, w, false);
    if body.is_empty() || height == 0 {
        return;
    }
    // Without the gap above the buttons.
    let rows = u16::try_from(height).unwrap_or(u16::MAX);
    let body = Rect {
        height: body.height.min(rows),
        ..body
    };
    let style = Style::new().fg(t.text).bg(t.panel_bg);
    if let Some((list, at)) = r.list {
        let from = (at + 1).saturating_sub(height);
        let marks = m.book(&r.id).map_or(&[][..], |b| &b.bookmarks);
        let rows: Vec<String> = match list {
            List::Contents => (r.reader.chapter_titles().enumerate().skip(from))
                .take(height)
                .map(|(n, title)| match title.is_empty() {
                    true => format!("Chapter {}", n + 1),
                    false => title.to_string(),
                })
                .collect(),
            List::Bookmarks => (marks.iter().skip(from).take(height))
                .map(|b| format!("{}: {}", b.place.chapter + 1, b.words))
                .collect(),
        };
        let mut lines: Vec<Line> = (rows.iter().enumerate())
            .map(|(i, text)| {
                let row = if from + i == at {
                    chosen(t)
                } else {
                    Style::new()
                };
                Line::styled(fit(text, body.width.into()), row)
            })
            .collect();
        if lines.is_empty() {
            lines.push(Line::from("No bookmarks yet: b in the text adds one."));
        }
        f.render_widget(widgets::Paragraph::new(lines).style(style), body);
        return;
    }
    let all = &r.chapter.paragraphs;
    let wrapped = |text| widgets::Paragraph::new(text).wrap(Wrap { trim: false });
    let rows = (all.iter()).map(|p| wrapped(paragraph(p)).line_count(body.width));
    let (first, above) = r.page.borrow_mut().lay_out(body.width, height, rows);
    let mut lines = Vec::new();
    // Each paragraph takes a row at least.
    for p in all.iter().skip(first).take(above + height) {
        lines.extend(paragraph(p));
    }
    let above = u16::try_from(above).unwrap_or(u16::MAX);
    f.render_widget(
        wrapped(Text::from(lines)).scroll((above, 0)).style(style),
        body,
    );
}
