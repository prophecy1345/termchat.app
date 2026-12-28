use super::*;
use crate::books::{Book, Kind, Span as BookSpan};

fn spot(paragraph: u32, into: u32) -> Spot {
    Spot { paragraph, into }
}

fn text(text: &str) -> Paragraph {
    Paragraph::Text {
        kind: Kind::Text,
        spans: vec![BookSpan {
            text: text.into(),
            bold: false,
            italic: false,
            note: None,
        }],
    }
}

const PASSAGE: &str = "All *happy* families are [alike], each unhappy one_in its own way.";

fn add(e: &mut Engine, title: &str) -> BookId {
    let chapter = |title: &str, paragraphs| Chapter {
        title: title.into(),
        paragraphs,
    };
    let book = Book {
        title: title.into(),
        author: "Leo".into(),
        chapters: vec![
            chapter("One", vec![text("first")]),
            chapter(
                "Two",
                vec![text("before"), Paragraph::Picture(None), text(PASSAGE)],
            ),
        ],
        ..Book::default()
    };
    let written = e.begin_book().unwrap().finish(&book).unwrap();
    e.add_book(written).unwrap()
}

fn shelf(name: &str) -> (Box<Engine>, PathBuf, BookId) {
    let (mut e, dir) = crate::engine::tests::offline(name);
    e.books_on = true;
    let id = add(&mut e, "Anna");
    (e, dir, id)
}

fn all(e: &Engine, id: &BookId) -> Vec<(Spot, u8, String)> {
    let book = e.books_here().iter().find(|b| b.id == *id).unwrap();
    let all = book.highlights();
    all.map(|h| (h.from, h.colour, h.note.clone())).collect()
}

/// As another device says it.
fn theirs(id: BookId, at: u64, from: u32, look: Option<(u8, &str)>) -> BookHighlight {
    BookHighlight {
        id,
        chapter: 1,
        from: (from, 0),
        to: (from, 5),
        version: BookVersion {
            at,
            device: [9; 32],
        },
        look: look.map(|(colour, note)| BookHighlightLook {
            colour,
            note: note.into(),
        }),
    }
}

#[tokio::test]
async fn a_highlight_is_kept_changed_and_taken_away() {
    let (mut e, dir, id) = shelf("notes-kept");
    let new = |from, colour, note: &str| Highlight::new(1, spot(from, 0), spot(2, 9), colour, note);
    e.set_highlight(&id, new(2, 0, "")).unwrap();
    e.set_highlight(&id, new(0, 3, "a\nnote\u{202e}\u{7}"))
        .unwrap();
    // The same characters again: the same mark in another colour.
    e.set_highlight(&id, new(2, 1, "why")).unwrap();
    let now = vec![
        (spot(0, 0), 3, "a\nnote".to_string()),
        (spot(2, 0), 1, "why".into()),
    ];
    assert_eq!(all(&e, &id), now);
    e.shelf = None;
    e.books().unwrap();
    assert_eq!(all(&e, &id), now);
    let mut reader = e.open_book(&id).unwrap();
    let marks: Vec<_> = e.books_here()[0].highlights().cloned().collect();
    assert_eq!(
        reader.excerpts(marks.iter()),
        ["before All *happ", "All *happ"]
    );

    e.remove_highlight(&id, &marks[0]).unwrap();
    e.remove_highlight(&id, &marks[0]).unwrap();
    assert_eq!(all(&e, &id), now[1..]);
    // Older news of another device does not bring it back; later news does.
    let index = e.shelf.as_mut().unwrap();
    let mut old = theirs(id, 5, 0, Some((2, "")));
    old.to = (2, 9);
    assert!(!index.take_highlights(vec![old.clone()]));
    old.version.at = u64::MAX;
    assert!(index.take_highlights(vec![old]));
    assert_eq!(all(&e, &id).len(), 2);

    // Nothing selected, no such colour, a note too long, no such book.
    assert!(
        e.set_highlight(&id, Highlight::new(1, spot(2, 9), spot(2, 9), 0, ""))
            .is_err()
    );
    assert!(e.set_highlight(&id, new(2, 4, "")).is_err());
    assert!(
        e.set_highlight(&id, new(2, 0, &"я".repeat(MAX_HIGHLIGHT)))
            .is_ok()
    );
    assert!(
        e.set_highlight(&id, new(2, 0, &"я".repeat(MAX_HIGHLIGHT + 1)))
            .is_err()
    );
    assert!(e.set_highlight(&[0; 16], new(2, 0, "")).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn two_devices_end_with_the_same_whatever_the_order() {
    let id = [1; 16];
    let said = [
        theirs(id, 7, 0, Some((0, "one"))),
        BookHighlight {
            version: BookVersion {
                at: 7,
                device: [8; 32],
            },
            ..theirs(id, 7, 0, Some((1, "two")))
        },
        theirs(id, 8, 0, None),
        theirs(id, 3, 4, Some((2, ""))),
        theirs(id, 9, 4, Some((3, "last"))),
    ];
    let book = |order: &[usize]| {
        let mut index = Index::default();
        let book = BookInfo::new(id, "T".into(), "A".into(), 1, Piece(0, 0));
        index.books.push(book);
        for n in order {
            index.take_highlights(vec![said[*n].clone()]);
        }
        index.books.remove(0).highlights
    };
    let one = book(&[0, 1, 2, 3, 4]);
    assert_eq!(one, book(&[4, 3, 2, 1, 0]));
    assert_eq!(one, book(&[2, 0, 4, 4, 1, 0, 3]));
    let live: Vec<_> = one.iter().filter(|h| !h.gone).collect();
    assert!(live.len() == 1 && live[0].note == "last");
}

#[tokio::test]
async fn highlights_stay_within_their_limits() {
    let (mut e, dir, id) = shelf("notes-limits");
    let new = |n: u32, note: &str| Highlight::new(0, spot(n, 0), spot(n, 1), 0, note);
    let index = e.shelf.as_mut().unwrap();
    let many = |ns: std::ops::Range<u32>, look: Option<(u8, &str)>| -> Vec<_> {
        ns.map(|n| BookHighlight {
            chapter: 0,
            ..theirs(id, 1, n, look)
        })
        .map(|h| BookHighlight {
            to: (h.from.0, 1),
            ..h
        })
        .collect()
    };
    index.take_highlights(many(0..499, Some((0, ""))));
    e.set_highlight(&id, new(499, "")).unwrap();
    assert!(e.set_highlight(&id, new(500, "")).is_err());
    // One that is there may still change, or go and make room.
    e.set_highlight(&id, new(7, "note")).unwrap();
    e.remove_highlight(&id, &new(8, "")).unwrap();
    e.set_highlight(&id, new(500, "")).unwrap();
    assert_eq!(all(&e, &id).len(), MAX_HIGHLIGHTS);

    // Other devices add theirs, up to the bytes for all books together.
    let note = "n".repeat(MAX_HIGHLIGHT);
    let index = e.shelf.as_mut().unwrap();
    for k in 0..10 {
        index.take_highlights(many(k * 300 + 1000..k * 300 + 1300, Some((0, &note))));
    }
    let used: usize = index.books.iter().map(BookInfo::highlight_bytes).sum();
    let one = 100 + note.len();
    assert!(used <= MAX_BYTES && used + one > MAX_BYTES, "{used}");
    assert!(e.set_highlight(&id, new(7, &note)).is_err());
    let index = e.shelf.as_mut().unwrap();
    // What goes makes room even then.
    assert!(
        index.take_highlights(vec![theirs(id, u64::MAX, 1, None)]) || index.highlight_room() < 100
    );
    // More marks than any device may set: neither new nor brought back.
    let mut index = Index::default();
    let book = BookInfo::new(id, "T".into(), "A".into(), 1, Piece(0, 0));
    index.books.push(book);
    index.take_highlights(vec![theirs(id, 1, 0, None)]);
    let max = MAX_ALL_IN_BOOK as u32;
    index.take_highlights(many(1..max + 1, Some((0, ""))));
    assert!(!index.take_highlights(vec![theirs(id, 9, 0, Some((0, "")))]));
    assert!(!index.take_highlights(vec![theirs(id, 9, max + 1, Some((0, "")))]));
    assert_eq!(index.books[0].highlights().count(), MAX_ALL_IN_BOOK);
    // Taken away without end: the latest are kept.
    let mut index = Index::default();
    let book = BookInfo::new(id, "T".into(), "A".into(), 1, Piece(0, 0));
    index.books.push(book);
    for n in 0..MAX_TAKEN as u32 + 5 {
        let h = theirs(id, u64::from(n) + 1, n, None);
        assert!(index.take_highlights(vec![h]));
    }
    let left = &index.books[0].highlights;
    assert!(left.len() == MAX_TAKEN && left[0].from.paragraph == 5);
    // Backwards: not even stored.
    let mut wrong = theirs(id, 1, 9, Some((0, "")));
    wrong.to = (9, 0);
    assert!(!index.take_highlights(vec![wrong]));
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn replace_takes_the_highlights_along() {
    let (mut e, dir, old) = shelf("notes-replace");
    let mark = Highlight::new(1, spot(2, 0), spot(2, 3), 2, "mine");
    let gone = Highlight::new(1, spot(0, 0), spot(0, 3), 2, "");
    e.set_highlight(&old, mark).unwrap();
    e.set_highlight(&old, gone.clone()).unwrap();
    e.remove_highlight(&old, &gone).unwrap();
    let new = add(&mut e, "Anna");
    assert!(e.replace_book(&old, &new).unwrap());
    assert_eq!(all(&e, &new), [(spot(2, 0), 2, "mine".to_string())]);
    assert_eq!(e.books_here()[0].highlights.len(), 2);
    let _ = std::fs::remove_dir_all(dir);
}

fn wait(search: &QuoteSearch) -> Option<(BookId, Found)> {
    for _ in 0..500 {
        if let Some(got) = search.poll() {
            return got.unwrap();
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("the search never ended")
}

#[tokio::test]
async fn a_quote_is_plain_words_and_leads_back_to_its_place() {
    let (mut e, dir, anna) = shelf("notes-quote");
    let other = add(&mut e, "Other_one");
    let mut reader = e.open_book(&other).unwrap();
    let chapter = reader.chapter(1).unwrap();
    let passage = chapter.text(spot(0, 2), spot(2, PASSAGE.len() as u32));
    assert_eq!(passage, format!("fore\n{PASSAGE}"));
    let book = |e: &Engine, id| e.books_here().iter().find(|b| b.id == id).unwrap().clone();
    let quote = book(&e, other).quote("Two", &passage).unwrap();
    assert!(quote.ends_with("\n— Other\\_one, Leo, Two"), "{quote}");
    // It is shown as it stands in the book, with no Markdown of its own.
    let blocks = crate::markdown::parse(&quote).unwrap();
    let plain = |b: &Block| match b {
        Block::Quote { spans } => match &spans[..] {
            [Span::Plain { text }] => text.clone(),
            _ => panic!("{spans:?}"),
        },
        _ => String::new(),
    };
    assert_eq!(plain(&blocks[1]), PASSAGE);

    // Both books have the words: the one named goes first.
    let (id, found) = wait(&e.find_quote(&quote).unwrap()).unwrap();
    assert_eq!(
        (id, found.place.chapter, found.place.paragraph),
        (other, 1, 2)
    );
    let quote = book(&e, anna).quote("Two", PASSAGE).unwrap();
    assert_eq!(wait(&e.find_quote(&quote).unwrap()).unwrap().0, anna);
    // A damaged book does not hide the rest; words of none are not found.
    let path = data::books_dir(&e.path).join(file_name(&anna));
    std::fs::write(path, b"broken").unwrap();
    assert_eq!(wait(&e.find_quote(&quote).unwrap()).unwrap().0, other);
    let none = "> words that stand in no book of ours, not at all";
    assert_eq!(wait(&e.find_quote(none).unwrap()), None);
    assert!(e.find_quote("no quote here").is_err());
    assert_eq!(
        quoted("> \n> short\n> longer one"),
        Some("longer one".into())
    );

    let long = "a".repeat(MAX_QUOTE);
    assert!(book(&e, anna).quote("", &long).is_ok());
    assert!(book(&e, anna).quote("", &(long + "a")).is_err());
    assert!(book(&e, anna).quote("", " \n").is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_part_of_a_paragraph_is_cut_to_it() {
    let part = |n, len| part_of(n, len, spot(2, 5), spot(4, 3));
    assert_eq!(part(1, 9), None);
    assert_eq!(part(2, 9), Some((5, 9)));
    assert_eq!(part(2, 5), None);
    assert_eq!(part(3, 9), Some((0, 9)));
    assert_eq!(part(4, 9), Some((0, 3)));
    assert_eq!(part(5, 9), None);
}

#[test]
fn a_quote_does_not_wipe_what_is_being_written() {
    let mut draft = String::new();
    add_to_draft(&mut draft, "> one\n");
    add_to_draft(&mut draft, "> two\n");
    assert_eq!(draft, "> one\n> two\n");
    let mut draft = String::from("look:");
    add_to_draft(&mut draft, "> one\n");
    assert_eq!(draft, "look:\n> one\n");
}

#[tokio::test]
async fn a_quote_leads_to_the_book_it_names() {
    let (mut e, dir, first) = shelf("notes-names");
    let other = add(&mut e, "Anna Karenina");
    for (id, n) in [(first, 0), (other, 1)] {
        let quote = e.books_here()[n].quote("Two", PASSAGE).unwrap();
        let hit = wait(&e.find_quote(&quote).unwrap()).unwrap().0;
        assert!(hit == id, "{quote}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_quote_makes_no_emoji_and_no_address() {
    let text = "He said: at 5 <b> :smile: and http://a.example";
    let safe = escape(text);
    assert_eq!(safe, r"He said: at 5 \<b> \:smile: and http\://a.example");
    assert_eq!(quoted(&format!("> {safe}\n")).unwrap(), text);
}

/// From a device of ours that lies: Android would crash on such a place.
#[test]
fn a_highlight_that_is_nowhere_is_not_taken() {
    let spot = |paragraph, into| Spot { paragraph, into };
    let mut book = BookInfo::new([1; 16], "T".into(), "A".into(), 1, Piece(0, 0));
    let far = 1 << 31;
    for (from, to) in [
        (spot(3, far), spot(4, 0)),
        (spot(3, 0), spot(3, far)),
        (spot(3, 0), spot(far, 0)),
        (spot(3, 5), spot(3, 5)),
    ] {
        assert!(!book.take_highlight(Highlight::new(0, from, to, 0, "")));
    }
    let edge = Highlight::new(0, spot(3, 0), spot(3, MAX_PARAGRAPH as u32), 0, "");
    assert!(book.take_highlight(edge));
}
