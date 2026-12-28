//! ADR-102: the windows of the Books section.

use termchat_engine::books::{Kind, Paragraph};
use termchat_engine::engine::{BookColours, BookId, BookInfo, Found, Highlight, part_of};
use termchat_engine::pages::{Block, Pages};

use ratatui::widgets;

use super::*;
use crate::app::books::{List, Over, Reading};

pub(super) fn list(f: &mut Frame, t: &Palette, h: &mut Hits, m: &Main, at: usize) {
    let here = m.engine.books_here().len();
    let books = m.engine.books_listed();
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
    let order = format!("o order: {}", m.engine.book_order().name());
    if books.len() > 1 {
        buttons.push((&order, false, key(KeyCode::Char('o'))));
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

pub(super) fn replace(f: &mut Frame, t: &Palette, h: &mut Hits, m: &Main, title: &str) {
    let what = match m.engine.books_sync() {
        true => {
            "Replace the copy that was here? Its place and bookmarks move to the new one, on all your devices."
        }
        false => "Replace the copy that was here? Its place and bookmarks move to the new one.",
    };
    let buttons = [
        ("y replace", true, key(KeyCode::Char('y'))),
        ("esc keep both", false, key(KeyCode::Esc)),
    ];
    let lines = vec![Line::from(title), Line::default(), Line::from(what)];
    window(
        f,
        t,
        h,
        "this book is here already",
        lines,
        &buttons,
        60,
        false,
    );
}

fn rgb(c: u32) -> Color {
    Color::Rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// The theme with everything in a book's own two colours.
fn palette(t: &Palette, colours: BookColours) -> Palette {
    let Some((back, text)) = colours.pair() else {
        return *t;
    };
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

fn indent(p: &Paragraph) -> usize {
    match p {
        Paragraph::Text { kind, .. } if *kind == Kind::Verse => 4,
        _ => 0,
    }
}

/// The character each row of `text` begins with. Words stay whole where they
/// can; the spaces after one may stick out of the row.
fn wrap(text: &str, width: usize) -> Vec<u32> {
    let mut starts = vec![0];
    let (mut at, mut x) = (0, 0);
    // The character and the column where the last word begins.
    let mut word = (0, 0);
    for g in Span::raw(text).styled_graphemes(Style::new()) {
        let w = Span::raw(g.symbol).width();
        let space = matches!(g.symbol, " " | "\u{200b}");
        if !space && x + w > width {
            let start = starts.last().copied().unwrap_or(0);
            // A word longer than a row is cut.
            let (from, column) = if word.0 > start { word } else { (at, x) };
            if from > start {
                starts.push(from);
                x -= column;
                word = (from, 0);
            }
        }
        at += g.symbol.chars().count() as u32;
        x += w;
        if space {
            word = (at, x);
        }
    }
    starts
}

/// Characters of a paragraph drawn in a style of their own.
type Lit = ((u32, u32), Style);

/// Characters `from..until` of a paragraph, with those of `lit` on top.
fn row(p: &Paragraph, (from, until): (u32, u32), lit: &[Lit], accent: Color) -> Line<'static> {
    let Paragraph::Text { kind, spans } = p else {
        return Line::from("[picture]");
    };
    let base = match kind {
        Kind::Heading => Style::new().add_modifier(Modifier::BOLD),
        Kind::Quote => Style::new().add_modifier(Modifier::ITALIC),
        Kind::Text | Kind::Verse => Style::new(),
    };
    let mut line = vec![Span::raw(" ".repeat(indent(p)))];
    let ends = lit.iter().flat_map(|((a, b), _)| [*a, *b]);
    let mut cuts: Vec<_> = ends.map(|n| n.clamp(from, until)).collect();
    cuts.extend([from, until]);
    cuts.sort_unstable();
    for (from, until) in cuts.windows(2).map(|c| (c[0], c[1])) {
        let on = lit.iter().filter(|((a, b), _)| *a <= from && until <= *b);
        let on = on.fold(Style::new(), |all, (_, style)| all.patch(*style));
        let mut at = 0;
        for s in spans {
            let first = at;
            at += s.text.chars().count() as u32;
            let (a, b) = (from.max(first), until.min(at));
            if a >= b {
                continue;
            }
            let mut style = base;
            if s.bold {
                style = style.add_modifier(Modifier::BOLD);
            }
            if s.italic {
                style = style.add_modifier(Modifier::ITALIC);
            }
            if s.note.is_some() {
                style = style.fg(accent).add_modifier(Modifier::UNDERLINED);
            }
            style = style.patch(on);
            let text = s.text.chars().skip((a - first) as usize);
            let text: String = text.take((b - a) as usize).collect();
            line.push(Span::styled(text, style));
        }
    }
    Line::from(line)
}

fn lay_out(r: &Reading, width: u16, height: usize) {
    let pages = &mut *r.pages.borrow_mut();
    if pages.is_laid() && r.size.get() == (width, height) {
        return;
    }
    r.size.set((width, height));
    let blocks = pages.text.paragraphs.iter().map(|p| {
        let chars = wrap(&p.plain(), usize::from(width).saturating_sub(indent(p)));
        Block {
            lines: vec![1.0; chars.len()],
            chars,
            after: f32::from(u8::from(p.spaced())),
            heading: matches!(p, Paragraph::Text { kind, .. } if *kind == Kind::Heading),
        }
    });
    pages.lay_out(blocks.collect(), height as f32);
}

/// What went wrong, on the lower border.
fn says(f: &mut Frame, area: Rect, text: &str, style: Style) {
    let room = area.width.saturating_sub(4);
    let row = Rect::new(area.x + 2, area.bottom() - 1, room, 1);
    let text = fit(text, usize::from(room).saturating_sub(2));
    f.render_widget(Line::styled(format!(" {text} "), style), row);
}

/// Where one is: on the lower border, as much of it as fits.
fn numbers(f: &mut Frame, area: Rect, pages: &Pages, style: Style) {
    let (Some(chapter), Some(book)) = (pages.chapter_says(), pages.book_says()) else {
        return;
    };
    let short = chapter.split(" · ").next().unwrap_or_default();
    let number = pages.number().unwrap_or_default();
    let least = format!("p. {number} · {}%", pages.percent());
    let room = usize::from(area.width.saturating_sub(4));
    let wide = |(a, b): &(&str, &str)| Span::raw(*a).width() + Span::raw(*b).width() + 5 <= room;
    let all = [(&*chapter, &*book), (short, &*book), (short, &*least)];
    let Some((left, right)) = all.into_iter().find(wide) else {
        return;
    };
    let row = Rect::new(area.x + 2, area.bottom() - 1, area.width - 4, 1);
    f.render_widget(Line::styled(format!(" {left} "), style), row);
    f.render_widget(
        Line::styled(format!(" {right} "), style).right_aligned(),
        row,
    );
}

/// A place found, moved so that the words themselves are in view.
fn found_row(found: &Found, room: usize, accent: Color) -> Vec<Span<'static>> {
    let head = format!("{}: ", found.place.chapter + 1);
    let room = room.saturating_sub(head.len());
    let (begins, len) = (found.begins as usize, found.len as usize);
    let skip = match begins + len > room {
        true => begins.saturating_sub(room / 3),
        false => 0,
    };
    let part = |from: usize, n: usize| found.around.chars().skip(from).take(n).collect::<String>();
    let words = Style::new().fg(accent).add_modifier(Modifier::UNDERLINED);
    vec![
        Span::raw(head),
        Span::raw(part(skip, begins - skip)),
        Span::styled(part(begins, len), words),
        Span::raw(part(begins + len, room)),
    ]
}

pub(super) fn read(f: &mut Frame, t: &Palette, h: &mut Hits, m: &Main, r: &Reading) {
    let colours = m.engine.book_colours();
    let accent = colours.accent().map_or(t.accent, rgb);
    let t = &palette(t, colours);
    let esc = |label| (label, false, key(KeyCode::Esc));
    let go = |label| (label, true, key(KeyCode::Enter));
    match &r.over {
        None => page(f, t, h, (m, r), accent),
        Some(Over::List(kind, at)) => list_over(f, t, h, (m, r), (*kind, *at), accent),
        Some(Over::Page(number)) => {
            // The page under a window takes no presses.
            page(f, t, &mut Hits::default(), (m, r), accent);
            let pages = r.pages.borrow().reader.pages();
            let w = usize::from(f.area().width.min(50).saturating_sub(4));
            let lines = vec![
                field(t, number, Some(number.cursor_chars()), w),
                Line::from(format!("1 to {pages}: the same pages on all your devices.")),
            ];
            let buttons = [go("↵ go"), esc("esc cancel")];
            window(f, t, h, "go to page", lines, &buttons, 50, false);
        }
        Some(Over::Select(..)) => page(f, t, h, (m, r), accent),
        Some(Over::Write(note, ..)) => {
            page(f, t, &mut Hits::default(), (m, r), accent);
            let w = usize::from(f.area().width.min(60).saturating_sub(4));
            let lines = vec![field(t, note, Some(note.cursor_chars()), w)];
            let buttons = [go("↵ save"), esc("esc cancel")];
            window(f, t, h, "note", lines, &buttons, 60, false);
        }
        Some(Over::Quote(_, to)) => {
            page(f, t, &mut Hits::default(), (m, r), accent);
            let at = at_row(&m.forward_rows(), to);
            let mut lines = menu_rows(t, &chat_labels(m), at, 52);
            lines.push(Line::default());
            lines.push(Line::from("It goes into the message field; you send it."));
            let buttons = [go("↵ quote"), esc("esc cancel")];
            window(f, t, h, "quote to", lines, &buttons, 56, false);
        }
        Some(Over::Note(note)) => {
            page(f, t, &mut Hits::default(), (m, r), accent);
            let mut lines = Vec::new();
            for p in &note.text {
                // Marks inside a note open nothing.
                lines.push(row(p, (0, u32::MAX), &[], t.text));
                lines.extend(p.spaced().then(Line::default));
            }
            if lines.last().is_some_and(|l| l.width() == 0) {
                lines.pop();
            }
            let all = r.pages.borrow().notes().len();
            let mut buttons = vec![
                esc("esc close"),
                ("↵ go to note", false, key(KeyCode::Enter)),
            ];
            if all > 1 {
                buttons.push(("f next", false, key(KeyCode::Char('f'))));
            }
            let title = format!("footnote {} of {all}", note.at + 1);
            window(f, t, h, &title, lines, &buttons, 60, false);
        }
    }
}

/// The window of the reader: rows for text, over as many buttons as leave the
/// room to it. Their keys work without them. The margins are what the terminal
/// has beside the window.
fn frame(
    f: &mut Frame,
    t: &Palette,
    h: &mut Hits,
    (m, title): (&Main, &str),
    away: &[Button],
    mut buttons: Vec<Button>,
) -> Rect {
    let widest = m.engine.book_style().margins.pick([100, 80, 60]);
    let w = f.area().width.min(widest);
    let high = usize::from(f.area().height);
    let rows = |buttons: &[Button]| {
        let groups: [(&str, &[Button]); 2] = [("", away), ("", buttons)];
        foot_rows(t, t.accent, &groups, w.saturating_sub(4)).0.len()
    };
    while buttons.len() > 1 && rows(&buttons) > (high / 6).max(1) {
        buttons.pop();
    }
    // The page is what the borders, the buttons and the gap above them leave.
    let height = high.saturating_sub(3 + rows(&buttons));
    let blank = vec![Line::default(); height];
    let title = fit(title, usize::from(w).saturating_sub(8));
    let body = window_rows(
        f,
        t,
        h,
        &title,
        blank,
        &[("", away), ("", &buttons)],
        w,
        false,
    );
    // Without the gap above the buttons.
    Rect {
        height: body.height.min(u16::try_from(height).unwrap_or(u16::MAX)),
        ..body
    }
}

/// Whether text of `t` stands on a dark ground.
fn dark(t: &Palette) -> bool {
    match t.panel_bg {
        Color::Rgb(r, g, b) => u32::from(r) + u32::from(g) + u32::from(b) < 3 * 128,
        _ => true,
    }
}

/// What to do with the chosen paragraphs, the most needed first.
fn select_buttons() -> Vec<Button<'static>> {
    let press = |label, c| (label, false, key(KeyCode::Char(c)));
    let mut buttons = vec![
        ("esc cancel", false, key(KeyCode::Esc)),
        ("↓ next", false, key(KeyCode::Down)),
        ("→ more", false, key(KeyCode::Right)),
        press("1 highlight", '1'),
        press("n note", 'n'),
        press("c copy", 'c'),
        press("q quote", 'q'),
    ];
    let more = ["2 green", "3 blue", "4 pink"];
    buttons.extend(more.into_iter().zip('2'..).map(|(l, c)| press(l, c)));
    buttons
}

fn page(f: &mut Frame, t: &Palette, h: &mut Hits, (m, r): (&Main, &Reading), accent: Color) {
    let chosen = match r.over {
        Some(Over::Select(from, to)) => Some((from, to)),
        _ => None,
    };
    let button = |label, c| (label, false, key(KeyCode::Char(c)));
    let mut buttons = vec![("esc close", false, key(KeyCode::Esc))];
    let back = r.pages.borrow().back_name();
    let back = back.map(|name| format!("u {}", name.to_lowercase()));
    // By the chapter, not the page: the rows of text stay where they are.
    let noted = |p: &Paragraph| matches!(p, Paragraph::Text { spans, .. } if spans.iter().any(|s| s.note.is_some()));
    let notes = r.pages.borrow().text.paragraphs.iter().any(noted);
    buttons.extend(back.as_deref().map(|name| button(name, 'u')));
    buttons.push(button("b mark", 'b'));
    buttons.extend(notes.then(|| button("f footnotes", 'f')));
    buttons.extend([
        button("t contents", 't'),
        button("m bookmarks", 'm'),
        button("v select", 'v'),
        button("h highlights", 'h'),
        button("/ search", '/'),
        button("p page", 'p'),
        button("c colours", 'c'),
        button("w margins", 'w'),
    ]);
    let away = r.follow.away.map(|_| {
        (
            "You read on another device: g go there",
            true,
            key(KeyCode::Char('g')),
        )
    });
    let buttons = chosen.map_or(buttons, |_| select_buttons());
    let body = frame(f, t, h, (m, &r.title), away.as_slice(), buttons);
    let area = h.window.unwrap_or(body);
    if body.is_empty() {
        return;
    }
    lay_out(r, body.width, body.height.into());

    let pages = r.pages.borrow();
    let notes = pages.notes();
    let colours = m.engine.book_colours();
    let all = m.book(&r.id).into_iter().flat_map(BookInfo::highlights);
    let highlights: Vec<&Highlight> = all.filter(|h| h.chapter == pages.chapter).collect();
    let mut lines = Vec::new();
    for (block, from, until) in pages.lines(0) {
        let Some(p) = pages.text.paragraphs.get(block) else {
            continue;
        };
        let reversed = Style::new().add_modifier(Modifier::REVERSED);
        let len = p.chars() as u32;
        let mut lit: Vec<Lit> = (highlights.iter())
            .filter_map(|h| {
                let part = part_of(block as u32, len, h.from, h.to)?;
                let colour = colours.highlight(h.colour, dark(t));
                let style = Style::new().bg(rgb(colour));
                // A note is told by a line under its text.
                Some(match h.note.is_empty() {
                    true => (part, style),
                    false => (part, style.add_modifier(Modifier::UNDERLINED)),
                })
            })
            .collect();
        if let Some((spot, len)) = pages.found()
            && spot.paragraph as usize == block
        {
            lit.push(((spot.into, spot.into + len), reversed));
        }
        if chosen.is_some_and(|(from, to)| (from..=to).contains(&block)) {
            lit.push(((0, len), reversed));
        }
        for n in from..until {
            let chars = pages.chars(block, n);
            let y = body.y.saturating_add(lines.len() as u16);
            let marks = chosen.map_or_else(|| marks(p, chars, &notes), |_| Vec::new());
            for (at, x, w) in marks {
                let digit = char::from(b'1' + at);
                let spot = Rect::new(body.x + x, y, w, 1).intersection(body);
                h.keys.push((spot, key(KeyCode::Char(digit))));
            }
            lines.push(row(p, chars, &lit, accent));
        }
        lines.extend(p.spaced().then(Line::default));
    }
    let style = Style::new().fg(t.text).bg(t.panel_bg);
    f.render_widget(widgets::Paragraph::new(lines).style(style), body);
    match r.says.is_empty() {
        true => numbers(f, area, &pages, style.fg(t.subtext0)),
        false => says(f, area, &r.says, style),
    }
    drop(pages);

    let corner = Rect::new(area.right().saturating_sub(8), area.y, 8, 3);
    if !m.marks_here(r).is_empty() && area.width > 2 && area.height > 2 {
        // On the border and the empty column beside it: no word is covered.
        for (y, part) in ["██", "▛▜"].into_iter().enumerate() {
            let at = Rect::new(area.right() - 2, area.y + y as u16, 2, 1);
            f.render_widget(Line::styled(part, style.fg(accent)), at);
        }
    }
    if chosen.is_some() {
        return;
    }
    h.keys
        .push((corner.intersection(area), key(KeyCode::Char('b'))));
    let side = body.width * 3 / 10;
    for (x, code) in [
        (body.x, KeyCode::Left),
        (body.right() - side, KeyCode::Right),
    ] {
        h.keys.push((
            Rect {
                x,
                width: side,
                ..body
            },
            key(code),
        ));
    }
}

/// The footnote marks in a row: which of the page's first nine it is, its
/// column and width.
fn marks(p: &Paragraph, (from, until): (u32, u32), notes: &[u32]) -> Vec<(u8, u16, u16)> {
    let Paragraph::Text { spans, .. } = p else {
        return Vec::new();
    };
    let (mut at, mut marks) = (0, Vec::new());
    for s in spans {
        let first = at;
        at += s.text.chars().count() as u32;
        let known = s.note.and_then(|n| notes.iter().position(|m| *m == n));
        if let Some(n) = known.filter(|n| *n < 9 && (from..until).contains(&first)) {
            let before = row(p, (from, first), &[], Color::Reset).width();
            marks.push((n as u8, before as u16, Span::raw(&s.text).width() as u16));
        }
    }
    marks
}

fn list_over(
    f: &mut Frame,
    t: &Palette,
    h: &mut Hits,
    (m, r): (&Main, &Reading),
    (list, at): (List, usize),
    accent: Color,
) {
    let looks = list == List::Search && r.to_look_for();
    let enter = if looks { "↵ search" } else { "↵ go" };
    let mut buttons = vec![
        (enter, true, key(KeyCode::Enter)),
        ("esc back", false, key(KeyCode::Esc)),
    ];
    if list == List::Bookmarks {
        buttons.push(("d remove", false, key(KeyCode::Char('d'))));
    }
    if list == List::Highlights {
        buttons.push(("d remove", false, key(KeyCode::Char('d'))));
        buttons.push(("n note", false, key(KeyCode::Char('n'))));
        buttons.push(("1-4 colour", false, key(KeyCode::Null)));
    }
    let body = frame(f, t, h, (m, &r.title), &[], buttons);
    if body.is_empty() {
        return;
    }
    let width = usize::from(body.width);
    let mut lines = Vec::new();
    if list == List::Search {
        lines.push(field(t, &r.words, Some(r.words.cursor_chars()), width));
        lines.push(Line::styled(r.search.says(), Style::new().fg(t.subtext0)));
    }
    let room = usize::from(body.height).saturating_sub(lines.len());
    let from = (at + 1).saturating_sub(room);
    let marks = m.book(&r.id).map_or(&[][..], |b| &b.bookmarks);
    let found = r.search.found.as_deref().unwrap_or_default();
    let pages = r.pages.borrow();
    let text = |text: String| vec![Span::raw(fit(&text, width))];
    let rows: Vec<Vec<Span>> = match list {
        List::Contents => (pages.reader.chapter_titles().enumerate().skip(from))
            .take(room)
            .map(|(n, title)| match title.is_empty() {
                true => text(format!("Chapter {}", n + 1)),
                false => text(title.to_string()),
            })
            .collect(),
        List::Bookmarks => (marks.iter().skip(from).take(room))
            .map(|b| text(format!("{}: {}", b.place.chapter + 1, b.words)))
            .collect(),
        List::Highlights => (r.listed.iter().skip(from).take(room))
            .map(|(h, words)| {
                let colour = m.engine.book_colours().highlight(h.colour, dark(t));
                let mut line = format!("{}: {words}", h.chapter + 1);
                let room = width.saturating_sub(3);
                // Long words leave the note half of the row.
                if let Some(note) = h.note.lines().next() {
                    let note = fit(&format!(" — {note}"), room / 2);
                    let left = room.saturating_sub(Span::raw(&note).width());
                    line = fit(&line, left) + &note;
                }
                let square = Span::styled("  ", Style::new().bg(rgb(colour)));
                let line = fit(&line, room);
                vec![square, Span::raw(" "), Span::raw(line)]
            })
            .collect(),
        List::Search => (found.iter().skip(from).take(room))
            .map(|found| found_row(found, width, accent))
            .collect(),
    };
    if rows.is_empty() && list == List::Bookmarks {
        lines.push(Line::from("No bookmarks yet: b in the text adds one."));
    }
    if rows.is_empty() && list == List::Highlights {
        lines.push(Line::from("No highlights yet: v in the text selects it."));
    }
    lines.extend(rows.into_iter().enumerate().map(|(i, spans)| {
        let row = if from + i == at {
            chosen(t)
        } else {
            Style::new()
        };
        Line::from(spans).style(row)
    }));
    let style = Style::new().fg(t.text).bg(t.panel_bg);
    f.render_widget(widgets::Paragraph::new(lines).style(style), body);
    if let Some(area) = h.window.filter(|_| !r.says.is_empty()) {
        says(f, area, &r.says, style);
    }
}

#[cfg(test)]
mod tests {
    use super::wrap;

    #[test]
    fn rows_break_between_words() {
        assert_eq!(wrap("", 5), [0]);
        assert_eq!(wrap("one two three", 7), [0, 8]);
        assert_eq!(wrap("one two three", 6), [0, 4, 8]);
        // The space after a full row stays on it.
        assert_eq!(wrap("four five", 4), [0, 5]);
        assert_eq!(wrap("a abcdefgh", 4), [0, 2, 6]);
        assert_eq!(wrap("abcdefgh i", 4), [0, 4, 9]);
        // Two columns each, and a letter with a mark of its own is whole.
        assert_eq!(wrap("日本語", 4), [0, 2]);
        assert_eq!(wrap("ae\u{301}b", 2), [0, 3]);
        // Narrower than a letter: it ends all the same.
        assert_eq!(wrap("日本", 1), [0, 1]);
        assert_eq!(wrap("ab", 0), [0, 1]);
    }
}
