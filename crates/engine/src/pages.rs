//! ADR-104: a chapter cut into pages that fit a screen, and the way through a
//! book by them. The apps measure the lines, each with its own fonts; where a
//! page ends is decided here for all.

use std::ops::RangeInclusive;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::books::{Chapter, Note, Paragraph};
use crate::engine::{BookReader, Found, Place};

/// Places to go back to after a jump.
const BACK: usize = 20;

/// A paragraph or a picture as an app laid it out.
pub struct Block {
    /// The height of each line; of a picture, one.
    pub lines: Vec<f32>,
    /// The character each line begins with; `cut` does without.
    pub chars: Vec<u32>,
    /// The space below it.
    pub after: f32,
    /// It does not stay alone at the bottom of a page.
    pub heading: bool,
}

/// Where each page begins: a block and a line in it. There is always a page.
/// A line taller than a page has one of its own.
pub fn cut(blocks: &[Block], height: f32) -> Vec<(u32, u32)> {
    let mut pages = vec![(0, 0)];
    let mut used = 0.0;
    for (b, block) in blocks.iter().enumerate() {
        // Headings in a row, and the first line after them, go together.
        if block.heading && !b.checked_sub(1).is_some_and(|p| blocks[p].heading) {
            let run = blocks[b..].iter().take_while(|b| b.heading);
            let (count, tall) = run.fold((0, 0.0), |(n, sum), b| {
                (n + 1, sum + b.lines.iter().sum::<f32>() + b.after)
            });
            let next = blocks.get(b + count).and_then(|b| b.lines.first());
            if used > 0.0 && used + tall + next.unwrap_or(&0.0) > height {
                pages.push((b as u32, 0));
                used = 0.0;
            }
        }
        for (l, line) in block.lines.iter().enumerate() {
            if used > 0.0 && used + line > height {
                pages.push((b as u32, l as u32));
                used = 0.0;
            }
            used += line;
        }
        used += block.after;
    }
    pages
}

/// A place in a chapter: characters `into` a paragraph.
#[derive(
    Clone,
    Copy,
    Default,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct Spot {
    pub paragraph: u32,
    pub into: u32,
}

impl Spot {
    /// The last page, whatever it begins with.
    const END: Self = Self {
        paragraph: u32::MAX,
        into: 0,
    };
}

impl From<Place> for Spot {
    fn from(place: Place) -> Self {
        Self {
            paragraph: place.paragraph,
            into: 0,
        }
    }
}

struct Laid {
    /// By block and line, then by characters.
    starts: Vec<(u32, u32)>,
    spots: Vec<Spot>,
    /// The page of the book each one shows, up to its end.
    numbers: Vec<u32>,
    chars: Vec<Vec<u32>>,
}

impl Laid {
    /// The page with `spot` on it.
    fn with(&self, spot: Spot) -> usize {
        (self.spots.partition_point(|s| *s <= spot)).saturating_sub(1)
    }
}

/// Where a jump left from.
struct Left {
    chapter: u32,
    spot: Spot,
    number: Option<u32>,
    /// What was kept then.
    kept: Place,
    /// Its note is being read: the paragraph after that note.
    note: Option<u32>,
}

/// An open book, on one of the pages of a chapter. An app lays the chapter
/// out whenever `is_laid` says no, and when its window changes.
pub struct Pages {
    pub reader: BookReader,
    pub chapter: u32,
    pub text: Chapter,
    /// The first words in view: they stay there when the window changes.
    first: Spot,
    /// Characters to point out, until the page is turned.
    found: Option<(Spot, u32)>,
    /// What the engine keeps: the paragraph gone to, then the page's first.
    paragraph: u32,
    laid: Option<Laid>,
    now: usize,
    back: Vec<Left>,
}

impl Pages {
    pub fn open(mut reader: BookReader, place: Place) -> Result<Self, String> {
        let mut pages = Self {
            text: reader.chapter(place.chapter)?,
            reader,
            chapter: place.chapter,
            first: Spot::default(),
            found: None,
            paragraph: 0,
            laid: None,
            now: 0,
            back: Vec::new(),
        };
        pages.go(place.chapter, place.into(), 0)?;
        Ok(pages)
    }

    fn go(&mut self, chapter: u32, spot: Spot, found: u32) -> Result<(), String> {
        if chapter != self.chapter {
            self.text = self.reader.chapter(chapter)?;
            (self.chapter, self.laid) = (chapter, None);
        }
        self.first = spot;
        self.found = (found > 0).then_some((spot, found));
        // Kept before it is laid out, a place is in the chapter all the same.
        let last = (self.text.paragraphs.len() as u32).saturating_sub(1);
        self.paragraph = spot.paragraph.min(last);
        self.settle();
        Ok(())
    }

    /// To another part of the book, with a way back; `found`: how many
    /// characters there to point out.
    pub fn jump(&mut self, chapter: u32, spot: Spot, found: u32) -> Result<(), String> {
        let left = Left {
            chapter: self.chapter,
            spot: self.first,
            number: self.number(),
            kept: self.kept(),
            note: None,
        };
        self.go(chapter, spot, found)?;
        if self.back.len() >= BACK {
            self.back.remove(0);
        }
        self.back.push(left);
        Ok(())
    }

    /// To the text of footnote `n`, its first paragraph pointed out. One on
    /// this page is only pointed out.
    pub fn jump_to_note(&mut self, n: u32) -> Result<(), String> {
        let Note(chapter, paragraph, count) = self.reader.note_at(n)?;
        let spot = Spot { paragraph, into: 0 };
        let in_view = |l: &Laid| l.with(spot) == self.now;
        let here = chapter == self.chapter && self.laid.as_ref().is_some_and(in_view);
        if !here {
            self.jump(chapter, spot, 0)?;
        }
        let len = (self.text.paragraphs.get(paragraph as usize)).map_or(0, Paragraph::chars);
        self.found = (len > 0).then_some((spot, len as u32));
        if here {
            return Ok(());
        }
        if let Some(left) = self.back.last_mut() {
            left.note = Some(paragraph.saturating_add(count));
        }
        Ok(())
    }

    /// Where a footnote was pressed, while its note is being read.
    fn noted(&self) -> Option<&Left> {
        (self.back.last()).filter(|left| left.note.is_some())
    }

    /// The place to keep: a look at a note does not move it.
    pub fn kept(&self) -> Place {
        self.noted().map_or(self.place(), |left| left.kept)
    }

    pub fn jump_to_page(&mut self, number: u32) -> Result<(), String> {
        let (place, into) = self.reader.page_start(number)?;
        let paragraph = place.paragraph;
        self.jump(place.chapter, Spot { paragraph, into }, 0)
    }

    /// What the way back is called, if there is one.
    pub fn back_name(&self) -> Option<String> {
        self.back.last().map(|left| match left.number {
            Some(n) => format!("Back to p. {n}"),
            None => "Back".into(),
        })
    }

    pub fn go_back(&mut self) -> Result<(), String> {
        if let Some(&Left { chapter, spot, .. }) = self.back.last() {
            self.go(chapter, spot, 0)?;
            // Only now: a chapter that cannot be read must not lose the place kept.
            self.back.pop();
        }
        Ok(())
    }

    /// Past the last page of a chapter comes the next one, past the first the
    /// end of the one before.
    pub fn turn(&mut self, by: i32) -> Result<(), String> {
        // How many pages there are is not known yet.
        let Some(l) = &self.laid else { return Ok(()) };
        let to = self.now.checked_add_signed(by as isize);
        if let Some(to) = to.filter(|n| *n < l.starts.len()) {
            self.now = to;
            self.first = l.spots[to];
            self.paragraph = *self.own(l).start();
            self.found = None;
            if let Some(left) = self.back.last_mut()
                && let Some(end) = left.note
            {
                if left.chapter == self.chapter && l.with(left.spot) == to {
                    // Leafed back to the footnote: the way back is over.
                    self.back.pop();
                } else if left.kept.chapter == self.chapter && self.first.paragraph >= end {
                    // Reads on past the note. By the place kept: a footnote
                    // in the notes is in their chapter, the reader is not.
                    left.note = None;
                }
            }
            return Ok(());
        }
        let spot = if by < 0 { Spot::END } else { Spot::default() };
        match self.chapter_beside(by) {
            Some(chapter) => {
                self.go(chapter, spot, 0)?;
                if let Some(left) = self.back.last_mut() {
                    left.note = None;
                }
                Ok(())
            }
            None => Ok(()),
        }
    }

    /// The chapter before or after this one.
    pub fn chapter_beside(&self, by: i32) -> Option<u32> {
        let to = self.chapter.checked_add_signed(by)?;
        ((to as usize) < self.reader.chapter_titles().len()).then_some(to)
    }

    pub fn is_laid(&self) -> bool {
        self.laid.is_some()
    }

    /// The chapter as the app laid it out, a block for each paragraph.
    pub fn lay_out(&mut self, blocks: Vec<Block>, height: f32) {
        let starts = cut(&blocks, height);
        let chars: Vec<_> = blocks.into_iter().map(|b| b.chars).collect();
        let spots: Vec<_> = (starts.iter())
            .map(|&(paragraph, line)| {
                let block = chars.get(paragraph as usize);
                let into = block.and_then(|c| c.get(line as usize));
                Spot {
                    paragraph,
                    into: into.copied().unwrap_or(0),
                }
            })
            .collect();
        // A page ends where the next one begins.
        let end = Spot {
            paragraph: chars.len() as u32,
            into: 0,
        };
        let ends = spots.iter().skip(1).chain([&end]);
        let ends = ends.map(|s| (s.paragraph, s.into));
        self.laid = Some(Laid {
            numbers: (self.reader).page_numbers(self.chapter, &self.text, ends),
            starts,
            spots,
            chars,
        });
        self.settle();
    }

    /// On the page with the first words in view.
    fn settle(&mut self) {
        let Some(l) = &self.laid else { return };
        self.now = l.with(self.first);
        let own = self.own(l);
        if !own.contains(&self.paragraph) {
            self.paragraph = *own.start();
        }
    }

    /// The paragraphs that begin on this page; none: the one that fills it.
    fn own(&self, l: &Laid) -> RangeInclusive<u32> {
        let (from, line) = l.starts[self.now];
        let first = from + u32::from(line > 0);
        let last = match l.starts.get(self.now + 1) {
            Some(&(next, line)) => (next + u32::from(line > 0)).saturating_sub(1),
            None => (l.chars.len() as u32).saturating_sub(1),
        };
        match first <= last {
            true => first..=last,
            false => from..=from,
        }
    }

    /// The lines on the page `by` from this one: of each block its number,
    /// the first line and the one after the last.
    pub fn lines(&self, by: isize) -> Vec<(usize, usize, usize)> {
        let page = self.now.checked_add_signed(by);
        let Some((l, page)) = self.laid.as_ref().zip(page) else {
            return Vec::new();
        };
        let Some(&(from, first)) = l.starts.get(page) else {
            return Vec::new();
        };
        let end = (l.chars.len() as u32, 0);
        let (last, until) = l.starts.get(page + 1).copied().unwrap_or(end);
        (from..=last)
            .filter_map(|n| {
                let first = if n == from { first as usize } else { 0 };
                let all = l.chars.get(n as usize)?.len();
                let until = if n == last { until as usize } else { all };
                (first < until).then_some((n as usize, first, until))
            })
            .collect()
    }

    /// The characters of a line, as `lines` counts them: from, and up to.
    pub fn chars(&self, block: usize, line: usize) -> (u32, u32) {
        let chars = self.laid.as_ref().and_then(|l| l.chars.get(block));
        let at = |n: usize| chars.and_then(|c| c.get(n)).copied();
        (at(line).unwrap_or(0), at(line + 1).unwrap_or(u32::MAX))
    }

    /// Characters to point out: where, and how many.
    pub fn found(&self) -> Option<(Spot, u32)> {
        self.found
    }

    pub fn place(&self) -> Place {
        Place {
            chapter: self.chapter,
            paragraph: self.paragraph,
        }
    }

    /// Whether `place` belongs to this page.
    pub fn has(&self, place: Place) -> bool {
        let own = |l: &Laid| self.own(l).contains(&place.paragraph);
        place.chapter == self.chapter && self.laid.as_ref().is_some_and(own)
    }

    /// This page, from 1, and how many there are in the chapter.
    pub fn count(&self) -> Option<(usize, usize)> {
        self.laid.as_ref().map(|l| (self.now + 1, l.starts.len()))
    }

    /// The page of the book.
    pub fn number(&self) -> Option<u32> {
        self.laid.as_ref().map(|l| l.numbers[self.now])
    }

    /// Where one is in the chapter, in words.
    pub fn chapter_says(&self) -> Option<String> {
        self.count().map(|(n, of)| match of - n {
            0 => format!("{n} of {of} · last page of the chapter"),
            1 => format!("{n} of {of} · 1 page left in chapter"),
            left => format!("{n} of {of} · {left} pages left in chapter"),
        })
    }

    /// Where one is in the book, as on every device.
    pub fn book_says(&self) -> Option<String> {
        let (all, percent) = (self.reader.pages(), self.percent());
        (self.number()).map(|n| format!("p. {n} of {all} · {percent}%"))
    }

    /// The footnotes whose marks begin on this page, in order.
    pub fn notes(&self) -> Vec<u32> {
        let mut notes = Vec::new();
        for (block, from, until) in self.lines(0) {
            let ((from, _), (_, until)) = (self.chars(block, from), self.chars(block, until - 1));
            let Some(Paragraph::Text { spans, .. }) = self.text.paragraphs.get(block) else {
                continue;
            };
            let mut at = 0;
            for s in spans {
                if let Some(n) = s.note
                    && (from..until).contains(&at)
                    && notes.last() != Some(&n)
                {
                    notes.push(n);
                }
                at += s.text.chars().count() as u32;
            }
        }
        notes
    }

    pub fn percent(&self) -> u8 {
        let end = self.count().is_some_and(|(n, of)| n == of);
        let paragraphs = self.text.paragraphs.len();
        self.reader.percent(self.place(), paragraphs, end)
    }
}

/// Work on a thread of its own; dropped, it is told to stop.
pub(crate) struct Looking<T> {
    stop: Arc<AtomicBool>,
    got: Receiver<Result<T, String>>,
}

impl<T> Drop for Looking<T> {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl<T: Send + 'static> Looking<T> {
    pub(crate) fn start(
        work: impl FnOnce(&AtomicBool) -> Result<T, String> + Send + 'static,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let (send, got) = channel();
        let told = stop.clone();
        std::thread::spawn(move || {
            let _ = send.send(work(&told));
        });
        Self { stop, got }
    }

    /// What came of it; `None`: not ready.
    pub(crate) fn poll(&self) -> Option<Result<T, String>> {
        match self.got.try_recv() {
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("the search stopped".into())),
            Ok(got) => Some(got),
        }
    }
}

/// A search in a book. The words are in no settings and no log.
#[derive(Default)]
pub struct Search {
    running: Option<Looking<Vec<Found>>>,
    pub found: Option<Vec<Found>>,
}

impl Search {
    /// `reader`: of its own, the pages are turned meanwhile.
    pub fn start(mut reader: BookReader, words: String) -> Self {
        Self {
            running: Some(Looking::start(move |stop| reader.search(&words, stop))),
            found: None,
        }
    }

    /// Takes in what was found, once it is ready.
    pub fn poll(&mut self) -> Result<(), String> {
        if let Some(got) = self.running.as_ref().and_then(Looking::poll) {
            self.running = None;
            self.found = Some(got?);
        }
        Ok(())
    }

    /// How it goes, in words; empty: nothing was looked for.
    pub fn says(&self) -> String {
        match &self.found {
            _ if self.running.is_some() => "looking…".into(),
            None => String::new(),
            Some(all) if all.is_empty() => "Nothing found.".into(),
            Some(all) if all.len() >= crate::engine::MAX_FOUND => {
                format!("The first {} places", all.len())
            }
            Some(all) => format!("Found: {}", all.len()),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // tests only
    use super::*;
    use crate::books::{Book, Kind, Span};

    fn text(lines: usize, heading: bool) -> Block {
        Block {
            lines: vec![10.0; lines],
            chars: (0..lines as u32).map(|n| n * 100).collect(),
            after: 5.0,
            heading,
        }
    }

    #[test]
    fn every_line_is_on_one_page_and_fits() {
        let mut blocks: Vec<_> = (0..60).map(|n| text(n * 7 % 23 + 1, n % 9 == 0)).collect();
        blocks[30].lines = vec![500.0];
        for height in [1.0, 10.0, 37.0, 100.0, 480.0, 1e9] {
            let pages = cut(&blocks, height);
            // Each begins after the one before: no line is lost or shown twice.
            assert!(pages[0] == (0, 0) && pages.is_sorted_by(|a, b| a < b));
            for (n, from) in pages.iter().enumerate() {
                let to = pages.get(n + 1).copied().unwrap_or((60, 0));
                let (mut tall, mut lines) = (0.0, 0);
                for (b, block) in blocks.iter().enumerate() {
                    for (l, line) in block.lines.iter().enumerate() {
                        if (*from..to).contains(&(b as u32, l as u32)) {
                            // The space above it counts, below the last not.
                            tall += line + if l == 0 && lines > 0 { 5.0 } else { 0.0 };
                            lines += 1;
                        }
                    }
                }
                assert!(lines == 1 || lines > 1 && tall <= height, "{height} {n}");
            }
        }
    }

    #[test]
    fn a_heading_goes_with_what_follows() {
        // 45 of 80 are used: both headings fit, the text after them does not.
        let blocks = [text(4, false), text(1, true), text(1, true), text(9, false)];
        assert_eq!(cut(&blocks, 80.0), [(0, 0), (1, 0), (3, 5)]);
        // A heading taller than a page, and one with nothing after it.
        assert_eq!(cut(&[text(3, true)], 20.0), [(0, 0), (0, 2)]);
        assert_eq!(cut(&[], 20.0), [(0, 0)]);
    }

    /// Three chapters: 8 paragraphs of 1,000 characters, one of 6,000, one
    /// short.
    fn book(name: &str) -> (Pages, std::path::PathBuf) {
        let (mut e, dir) = crate::engine::tests::offline(name);
        e.books_on = true;
        let chapter = |all: &[usize]| Chapter {
            title: String::new(),
            paragraphs: (all.iter())
                .map(|n| Paragraph::Text {
                    kind: Kind::Text,
                    spans: vec![Span {
                        text: "a".repeat(*n),
                        bold: false,
                        italic: false,
                        note: None,
                    }],
                })
                .collect(),
        };
        let book = Book {
            chapters: vec![chapter(&[1000; 8]), chapter(&[6000]), chapter(&[5])],
            notes: vec![Note(1, 0, 1), Note(0, 4, 1), Note(0, 1, 1)],
            ..Book::default()
        };
        let written = e.begin_book().unwrap().finish(&book).unwrap();
        let id = e.add_book(written).unwrap();
        let reader = e.open_book(&id).unwrap();
        (Pages::open(reader, Place::default()).unwrap(), dir)
    }

    /// Lines of `wide` characters, `high` of them on a page.
    fn lay(p: &mut Pages, wide: usize, high: usize) {
        let blocks = p.text.paragraphs.iter().map(|p| {
            let lines = p.chars().div_ceil(wide).max(1);
            Block {
                lines: vec![1.0; lines],
                chars: (0..lines).map(|n| (n * wide) as u32).collect(),
                after: 0.0,
                heading: false,
            }
        });
        p.lay_out(blocks.collect(), high as f32);
    }

    #[tokio::test]
    async fn a_page_keeps_its_first_words_and_turns_over_chapters() {
        let (mut p, dir) = book("pages-way");
        p.turn(1).unwrap();
        assert_eq!(p.chapter, 0, "not laid out yet");
        lay(&mut p, 100, 25);
        assert_eq!(p.count(), Some((1, 4)));
        assert_eq!((p.number(), p.percent()), (Some(2), 0));
        p.turn(1).unwrap();
        assert_eq!(p.lines(0), [(2, 5, 10), (3, 0, 10), (4, 0, 10)]);
        assert_eq!((p.lines(-1).len(), p.lines(3).len()), (3, 0));
        assert_eq!(
            (p.chars(2, 5), p.chars(2, 9)),
            ((500, 600), (900, u32::MAX))
        );
        // The page's own first paragraph is the one that begins on it.
        assert_eq!(p.place().paragraph, 3);
        let at = |paragraph| Place {
            chapter: 0,
            paragraph,
        };
        assert!(!p.has(at(2)) && p.has(at(3)) && p.has(at(4)) && !p.has(at(5)));
        // Another window, there and back: the same words are in view.
        lay(&mut p, 50, 7);
        // Line 10 has them now.
        assert_eq!(p.lines(0)[0], (2, 9, 16));
        lay(&mut p, 100, 25);
        assert_eq!(p.count(), Some((2, 4)));

        for _ in 0..3 {
            p.turn(1).unwrap();
        }
        assert!((p.chapter, p.is_laid()) == (1, false));
        lay(&mut p, 100, 25);
        p.turn(-1).unwrap();
        // Not drawn yet, the place is in the chapter all the same.
        assert_eq!(p.place(), at(7));
        lay(&mut p, 100, 25);
        assert_eq!(p.count(), Some((4, 4)));
        // One paragraph over pages belongs to each of them.
        p.turn(1).unwrap();
        lay(&mut p, 100, 25);
        p.turn(1).unwrap();
        assert!(p.place().paragraph == 0 && p.has(p.place()));
        // The ends of the book.
        p.jump(2, Spot::default(), 0).unwrap();
        lay(&mut p, 100, 25);
        p.turn(1).unwrap();
        assert_eq!((p.chapter, p.percent()), (2, 100));
        assert_eq!((p.chapter_beside(1), p.chapter_beside(-1)), (None, Some(1)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_jump_can_be_taken_back() {
        let (mut p, dir) = book("pages-back");
        lay(&mut p, 100, 25);
        p.turn(1).unwrap();
        assert_eq!(p.back_name(), None);
        // Page 6 of the book is 9,000 characters in, amid a paragraph.
        p.jump_to_page(6).unwrap();
        lay(&mut p, 100, 25);
        assert_eq!((p.chapter, p.lines(0)[0].1), (1, 0));
        lay(&mut p, 100, 5);
        assert_eq!(p.lines(0), [(0, 10, 15)]);
        assert_eq!(p.back_name().unwrap(), "Back to p. 3");
        p.jump(
            1,
            Spot {
                paragraph: 0,
                into: 5950,
            },
            5,
        )
        .unwrap();
        assert!(p.found().is_some() && p.lines(0) == [(0, 55, 60)]);
        p.turn(-1).unwrap();
        assert!(p.found().is_none());
        p.go_back().unwrap();
        assert_eq!(p.lines(0), [(0, 10, 15)]);
        p.go_back().unwrap();
        lay(&mut p, 100, 25);
        assert_eq!((p.chapter, p.count()), (0, Some((2, 4))));
        for _ in 0..BACK + 5 {
            p.jump(0, Spot::default(), 0).unwrap();
        }
        assert_eq!(p.back.len(), BACK);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_look_at_a_note_keeps_the_place() {
        let (mut p, dir) = book("pages-notes");
        let start = Place::default();
        lay(&mut p, 100, 25);
        p.jump_to_note(0).unwrap();
        lay(&mut p, 100, 25);
        assert_eq!((p.chapter, p.found().unwrap().1), (1, 6000));
        assert_eq!(p.kept(), start);
        // A footnote in the note, to itself: in view, then a page on.
        let ways = p.back.len();
        p.jump_to_note(0).unwrap();
        assert_eq!((p.back.len(), p.kept()), (ways, start));
        p.turn(1).unwrap();
        p.jump_to_note(0).unwrap();
        assert_eq!(p.back.len(), ways + 1);
        assert_eq!(p.kept(), start);
        p.go_back().unwrap();
        assert_eq!((p.chapter, p.kept()), (1, start));
        // Pages of the notes; then out of them and in again.
        p.turn(1).unwrap();
        assert_eq!(p.kept(), start);
        p.turn(1).unwrap();
        assert_eq!((p.chapter, p.kept()), (2, p.place()));
        lay(&mut p, 100, 25);
        p.turn(-1).unwrap();
        assert_eq!((p.chapter, p.kept()), (1, p.place()));
        p.go_back().unwrap();
        assert_eq!((p.kept(), p.back_name()), (start, None));

        // The note is in the same chapter: whoever reads on past it moves.
        lay(&mut p, 100, 25);
        p.jump_to_note(1).unwrap();
        assert_eq!((p.count(), p.kept()), (Some((2, 4)), start));
        p.turn(1).unwrap();
        assert_eq!(p.kept(), p.place());
        assert!(p.back_name().is_some());
        p.go_back().unwrap();

        // One paragraph over three pages: only the footnote's own page counts.
        p.jump(1, Spot::default(), 0).unwrap();
        lay(&mut p, 100, 25);
        p.turn(1).unwrap();
        p.turn(1).unwrap();
        p.jump_to_note(0).unwrap();
        let ways = p.back.len();
        p.turn(1).unwrap();
        assert_eq!(p.back.len(), ways);
        p.turn(1).unwrap();
        assert_eq!(p.back.len(), ways - 1);
        assert!(p.jump_to_note(3).is_err());
        assert_eq!((p.back.len(), p.kept()), (ways - 1, p.place()));

        // Notes in another chapter, one with a footnote to the next: leafing
        // on from there is still a look at the notes.
        let place = p.place();
        p.jump_to_note(2).unwrap();
        lay(&mut p, 100, 25);
        p.jump_to_note(1).unwrap();
        assert_eq!((p.count(), p.kept()), (Some((2, 4)), place));
        p.turn(1).unwrap();
        assert_eq!((p.count(), p.kept()), (Some((3, 4)), place));

        // A note in view: nothing to go back from.
        p.go_back().unwrap();
        p.go_back().unwrap();
        p.jump(0, Spot::default(), 0).unwrap();
        lay(&mut p, 100, 25);
        let ways = p.back.len();
        p.jump_to_note(2).unwrap();
        assert_eq!((p.back.len(), p.found().unwrap().1), (ways, 1000));
        p.turn(1).unwrap();
        assert_eq!(p.kept(), p.place());

        // The chapter to go back to cannot be read: the place kept stays.
        let place = p.place();
        p.jump_to_note(0).unwrap();
        let ways = p.back.len();
        let books = std::fs::read_dir(crate::data::books_dir(&dir.join("state"))).unwrap();
        for file in books {
            std::fs::write(file.unwrap().path(), "").unwrap();
        }
        assert!(p.go_back().is_err());
        assert_eq!((p.chapter, p.back.len(), p.kept()), (1, ways, place));
        let _ = std::fs::remove_dir_all(dir);
    }
}
