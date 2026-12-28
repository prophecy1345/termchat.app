//! The apps' icons: fine pixel line art beside the reaction sprites (ADR-025),
//! drawn by the desktop and Android apps in a colour of the theme, so no
//! stock emoji or system glyph stands in for one. The terminal keeps text.

/// Every icon the apps draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Pin,
    Document,
    Warning,
    Check,
    /// Two checks: delivered, or read in the accent colour (ADR-041).
    Checks,
    Edit,
    Reply,
    Close,
    Menu,
    Back,
    Plus,
    Dot,
    Timer,
    /// A folded list section.
    Folded,
    /// An open list section.
    Unfolded,
    /// A muted chat or group: a bell, struck through.
    Muted,
    /// ADR-068: do not disturb — a crescent moon.
    Moon,
    Bold,
    Italic,
    Strike,
    Code,
    CodeBlock,
    Link,
    Quote,
    List,
    /// ADR-101: a ticked box, also the button that makes a task; an empty one.
    Task,
    TaskOpen,
    /// Two phones and a link: a message that needed no relay (ADR-091).
    Nearby,
    /// ADR-099: record a voice message.
    Mic,
    /// ADR-104: the ribbon of a bookmark, and a page without one.
    Bookmark,
    BookmarkOpen,
}

/// All of them, in the order `ICONS` lists their names.
pub const ALL: [Icon; 31] = [
    Icon::Pin,
    Icon::Document,
    Icon::Warning,
    Icon::Check,
    Icon::Checks,
    Icon::Edit,
    Icon::Reply,
    Icon::Close,
    Icon::Menu,
    Icon::Back,
    Icon::Plus,
    Icon::Dot,
    Icon::Timer,
    Icon::Folded,
    Icon::Unfolded,
    Icon::Muted,
    Icon::Moon,
    Icon::Bold,
    Icon::Italic,
    Icon::Strike,
    Icon::Code,
    Icon::CodeBlock,
    Icon::Link,
    Icon::Quote,
    Icon::List,
    Icon::Task,
    Icon::TaskOpen,
    Icon::Nearby,
    Icon::Mic,
    Icon::Bookmark,
    Icon::BookmarkOpen,
];

/// The side of the square every icon is centred in.
pub const SIDE: u8 = 11;

impl Icon {
    pub fn name(self) -> &'static str {
        match self {
            Icon::Pin => "pin",
            Icon::Document => "document",
            Icon::Warning => "warning",
            Icon::Check => "check",
            Icon::Checks => "checks",
            Icon::Edit => "edit",
            Icon::Reply => "reply",
            Icon::Close => "close",
            Icon::Menu => "menu",
            Icon::Back => "back",
            Icon::Plus => "plus",
            Icon::Dot => "dot",
            Icon::Timer => "timer",
            Icon::Folded => "folded",
            Icon::Unfolded => "unfolded",
            Icon::Muted => "muted",
            Icon::Moon => "moon",
            Icon::Bold => "bold",
            Icon::Italic => "italic",
            Icon::Strike => "strike",
            Icon::Code => "code",
            Icon::CodeBlock => "code_block",
            Icon::Link => "link",
            Icon::Quote => "quote",
            Icon::List => "list",
            Icon::Task => "task",
            Icon::TaskOpen => "task_open",
            Icon::Nearby => "nearby",
            Icon::Mic => "mic",
            Icon::Bookmark => "bookmark",
            Icon::BookmarkOpen => "bookmark_open",
        }
    }

    /// `1` is a lit pixel: one-pixel lines, at most `SIDE`×`SIDE`.
    fn rows(self) -> &'static [&'static str] {
        match self {
            Icon::Bookmark => &[
                "1111111", //
                "1111111", //
                "1111111", //
                "1111111", //
                "1111111", //
                "1111111", //
                "1111111", //
                "111.111", //
                "11...11", //
                "1.....1", //
            ],
            Icon::BookmarkOpen => &[
                "1111111", //
                "1.....1", //
                "1.....1", //
                "1.....1", //
                "1.....1", //
                "1.....1", //
                "1..1..1", //
                "1.1.1.1", //
                "11...11", //
                "1.....1", //
            ],
            Icon::Bold => &[
                "11111.", //
                "11...1", //
                "11...1", //
                "11111.", //
                "11...1", //
                "11...1", //
                "11111.", //
            ],
            Icon::Italic => &[
                "..11111", //
                "....1..", //
                "...1...", //
                "...1...", //
                "..1....", //
                ".1.....", //
                "11111..", //
            ],
            Icon::Strike => &[
                "..1111...", //
                ".1....1..", //
                ".1.......", //
                "111111111", //
                "......1..", //
                ".1....1..", //
                "..1111...", //
            ],
            Icon::Code => &[
                "..1...1..", //
                ".1.....1.", //
                "1.......1", //
                ".1.....1.", //
                "..1...1..", //
            ],
            Icon::CodeBlock => &[
                "11111111111", //
                "1.........1", //
                "1..1...1..1", //
                "1.1.....1.1", //
                "1..1...1..1", //
                "1.........1", //
                "11111111111", //
            ],
            Icon::Link => &[
                ".....111.", //
                "....1...1", //
                "...1....1", //
                "..1..1.1.", //
                ".1.1..1..", //
                "1....1...", //
                "1...1....", //
                ".111.....", //
            ],
            Icon::Quote => &[
                "..1....1.", //
                ".1....1..", //
                "111..111.", //
                "111..111.", //
                ".1....1..", //
            ],
            Icon::List => &[
                "1..111111", //
                ".........", //
                "1..111111", //
                ".........", //
                "1..111111", //
            ],
            Icon::Task => &[
                "111111111", //
                "1.......1", //
                "1.....1.1", //
                "1.....1.1", //
                "1.1..1..1", //
                "1..1.1..1", //
                "1...1...1", //
                "1.......1", //
                "111111111", //
            ],
            Icon::TaskOpen => &[
                "111111111", //
                "1.......1", //
                "1.......1", //
                "1.......1", //
                "1.......1", //
                "1.......1", //
                "1.......1", //
                "1.......1", //
                "111111111", //
            ],
            Icon::Pin => &[
                "...11111...", //
                "....1.1....", //
                "....1.1....", //
                "....1.1....", //
                "...1...1...", //
                "..1111111..", //
                ".....1.....", //
                ".....1.....", //
                ".....1.....", //
            ],
            Icon::Document => &[
                "1111111....", //
                "1.....11...", //
                "1.....1.1..", //
                "1.....1111.", //
                "1........1.", //
                "1.11111..1.", //
                "1........1.", //
                "1.11111..1.", //
                "1........1.", //
                "1111111111.", //
            ],
            Icon::Warning => &[
                ".....1.....", //
                "....1.1....", //
                "....1.1....", //
                "...1...1...", //
                "...1.1.1...", //
                "..1..1..1..", //
                "..1..1..1..", //
                ".1.......1.", //
                ".1...1...1.", //
                "11111111111", //
            ],
            Icon::Check => &[
                "..........1", //
                ".........1.", //
                "........1..", //
                "1......1...", //
                ".1....1....", //
                "..1..1.....", //
                "...11......", //
            ],
            Icon::Checks => &[
                "......1...1", //
                ".....1...1.", //
                "1...1...1..", //
                ".1.1.1.1...", //
                "..1...1....", //
            ],
            Icon::Edit => &[
                "........11.", //
                ".......1..1", //
                "......1..1.", //
                ".....1..1..", //
                "....1..1...", //
                "...1..1....", //
                "..1..1.....", //
                ".1..1......", //
                ".111.......", //
                "1..........", //
            ],
            Icon::Reply => &[
                "1..........", //
                "1..........", //
                "1..........", //
                "1.......1..", //
                "1........1.", //
                "11111111111", //
                ".........1.", //
                "........1..", //
            ],
            Icon::Close => &[
                "1.......1", //
                ".1.....1.", //
                "..1...1..", //
                "...1.1...", //
                "....1....", //
                "...1.1...", //
                "..1...1..", //
                ".1.....1.", //
                "1.......1", //
            ],
            Icon::Menu => &[
                "11", //
                "11", //
                "..", //
                "..", //
                "11", //
                "11", //
                "..", //
                "..", //
                "11", //
                "11", //
            ],
            Icon::Back => &[
                "....1", //
                "...1.", //
                "..1..", //
                ".1...", //
                "1....", //
                ".1...", //
                "..1..", //
                "...1.", //
                "....1", //
            ],
            Icon::Plus => &[
                "....1....", //
                "....1....", //
                "....1....", //
                "....1....", //
                "111111111", //
                "....1....", //
                "....1....", //
                "....1....", //
                "....1....", //
            ],
            Icon::Nearby => &[
                "111.....111", //
                "1.1.....1.1", //
                "1.1.....1.1", //
                "1.1.111.1.1", //
                "1.1.....1.1", //
                "1.1.....1.1", //
                "111.....111", //
            ],
            Icon::Mic => &[
                "...111...", //
                "...1.1...", //
                "...1.1...", //
                "...1.1...", //
                ".1.1.1.1.", //
                ".1.111.1.", //
                ".1.....1.", //
                "..11111..", //
                "....1....", //
                "..11111..", //
            ],
            Icon::Dot => &[
                ".111.", //
                "11111", //
                "11111", //
                "11111", //
                ".111.", //
            ],
            Icon::Timer => &[
                "...111...", //
                "....1....", //
                "..11111..", //
                ".1.....1.", //
                "1...1...1", //
                "1...1...1", //
                "1...11..1", //
                "1.......1", //
                ".1.....1.", //
                "..11111..", //
            ],
            Icon::Folded => &[
                "1...", //
                ".1..", //
                "..1.", //
                "...1", //
                "..1.", //
                ".1..", //
                "1...", //
            ],
            Icon::Unfolded => &[
                "1.....1", //
                ".1...1.", //
                "..1.1..", //
                "...1...", //
            ],
            Icon::Muted => &[
                "1....1.....", //
                ".1..111....", //
                "..11...1...", //
                "...1...1...", //
                "..1.1...1..", //
                "..1..1..1..", //
                ".1....1..1.", //
                "11111111111", //
                "....111.1..", //
                ".........1.", //
                "..........1", //
            ],
            Icon::Moon => &[
                "...1111....", //
                "..1...1....", //
                ".1...1.....", //
                ".1..1......", //
                "1...1......", //
                ".1..1......", //
                ".1...1.....", //
                "..1...1....", //
                "...1111....", //
            ],
        }
    }
}

/// Lit pixels of `icon` as (column, row), centred in a `SIDE`×`SIDE` square.
pub fn pixels(icon: Icon) -> impl Iterator<Item = (u8, u8)> + Clone {
    lit(icon.rows(), SIDE)
}

/// Lit pixels of a sprite as (column, row), centred in a `side`×`side` square.
pub(crate) fn lit(
    rows: &'static [&'static str],
    side: u8,
) -> impl Iterator<Item = (u8, u8)> + Clone {
    let side = usize::from(side);
    let top = side.saturating_sub(rows.len()) / 2;
    rows.iter().enumerate().flat_map(move |(y, row)| {
        let left = side.saturating_sub(row.len()) / 2;
        row.bytes()
            .enumerate()
            .filter(|&(_, b)| b == b'1')
            .map(move |(x, _)| ((left + x) as u8, (top + y) as u8))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_fits_has_pixels_and_a_unique_name() {
        let mut names = std::collections::HashSet::new();
        for icon in ALL {
            let rows = icon.rows();
            assert!(rows.len() <= usize::from(SIDE), "{}", icon.name());
            assert!(
                rows.iter().all(|r| r.len() <= usize::from(SIDE)),
                "{}",
                icon.name()
            );
            assert!(
                rows.iter()
                    .all(|r| r.bytes().all(|b| b == b'1' || b == b'.'))
            );
            assert!(pixels(icon).count() > 0, "{}", icon.name());
            assert!(pixels(icon).all(|(x, y)| x < SIDE && y < SIDE));
            assert!(names.insert(icon.name()), "{}", icon.name());
        }
    }
}
