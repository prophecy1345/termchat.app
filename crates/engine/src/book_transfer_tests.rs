use super::*;
use crate::books::{Kind, MAX_CHAPTERS, MAX_PARAGRAPH, MAX_PICTURES, Paragraph, Span};
use termchat_core::proto::{BookEntry, BookPlace, BookState};

const FROM: Ed25519Key = [2; 32];
const ID: BookId = [9; 16];

/// The bytes of a book as a device sends them, and how long the contents are.
fn bytes(pictures: &[&[u8]], chapters: &[Chapter]) -> (Vec<u8>, u32) {
    let mut out = Vec::new();
    let mut put = |bytes: &[u8]| {
        let piece = Piece(out.len() as u64, bytes.len() as u32);
        out.extend_from_slice(bytes);
        piece
    };
    let contents = Contents {
        pictures: pictures.iter().map(|p| Some(put(p))).collect(),
        chapters: chapters
            .iter()
            .map(|c| (c.title.clone(), put(&serde_json::to_vec(c).unwrap())))
            .collect(),
        ..Contents::default()
    };
    let json = serde_json::to_vec(&contents).unwrap();
    out.extend_from_slice(&json);
    (out, json.len() as u32)
}

fn text(text: &str) -> Paragraph {
    let span = Span {
        text: text.into(),
        bold: false,
        italic: false,
        note: None,
    };
    Paragraph::Text {
        kind: Kind::Text,
        spans: vec![span],
    }
}

fn chapter(paragraphs: Vec<Paragraph>) -> Chapter {
    Chapter {
        title: "One".into(),
        paragraphs,
    }
}

fn check(pictures: &[&[u8]], chapters: &[Chapter]) -> Result<Vec<Chapter>, String> {
    let (bytes, list) = bytes(pictures, chapters);
    check_received(&bytes, list).map(|b| b.chapters)
}

#[test]
fn what_comes_is_cleaned_and_keeps_the_limits() {
    let mut c = chapter(vec![
        text("a\u{202e}b\nc\u{1b}[31m"),
        text("\u{7}"),
        Paragraph::Picture(Some(0)),
        Paragraph::Picture(Some(1)),
    ]);
    c.title = "\u{1b}T".repeat(300);
    let got = check(&[b"x"], &[c]).unwrap();
    assert_eq!(got[0].title, "T".repeat(200));
    let empty = Paragraph::Text {
        kind: Kind::Text,
        spans: Vec::new(),
    };
    let pictures = [Paragraph::Picture(Some(0)), Paragraph::Picture(None)];
    assert_eq!(got[0].paragraphs[..2], [text("abc[31m"), empty]);
    assert_eq!(got[0].paragraphs[2..], pictures);

    let long = |n| chapter(vec![text(&"a".repeat(n))]);
    assert!(check(&[], &[long(MAX_PARAGRAPH)]).is_ok());
    assert!(check(&[], &[long(MAX_PARAGRAPH + 1)]).is_err());
    // 320 KiB in a chapter, 16 MiB in a book.
    let full = |n| chapter(vec![text(&"a".repeat(MAX_PARAGRAPH)); n]);
    assert!(check(&[], &[full(5)]).is_ok());
    assert!(check(&[], &[full(6)]).is_err());
    assert!(check(&[], &vec![full(4); 64]).is_ok());
    assert!(check(&[], &vec![full(4); 65]).is_err());
    let short = chapter(vec![text("a")]);
    assert!(check(&[], &vec![short.clone(); MAX_CHAPTERS]).is_ok());
    assert!(check(&[], &vec![short.clone(); MAX_CHAPTERS + 1]).is_err());
    let one: &[u8] = b"x";
    let short = &[short];
    assert!(check(&vec![one; MAX_PICTURES], short).is_ok());
    assert!(check(&vec![one; MAX_PICTURES + 1], short).is_err());
    assert!(check(&[], &[]).is_err());
}

#[test]
fn a_book_that_lies_about_itself_is_refused() {
    let (whole, list) = bytes(&[], &[chapter(vec![text("a")])]);
    assert!(check_received(&whole, list).is_ok());
    assert!(check_received(&whole, list - 1).is_err());
    assert!(check_received(&whole, whole.len() as u32 + 1).is_err());
    assert!(check_received(&whole[1..], list).is_err());
    for piece in [
        Piece(0, u32::MAX),
        Piece(u64::MAX, 9),
        Piece(3, MAX_CHAPTER_JSON + 1),
    ] {
        let contents = Contents {
            chapters: vec![(String::new(), piece)],
            pictures: Vec::new(),
            ..Contents::default()
        };
        let json = serde_json::to_vec(&contents).unwrap();
        assert!(check_received(&json, json.len() as u32).is_err());
        // As a picture it is only not shown, or refused.
        let contents = Contents {
            chapters: Vec::new(),
            pictures: vec![Some(piece)],
            ..Contents::default()
        };
        let json = serde_json::to_vec(&contents).unwrap();
        assert!(check_received(&json, json.len() as u32).is_err());
    }
    // One picture named so often that it would fill the disk.
    let png = picture(2, 2);
    let mut big = png.clone();
    big.resize(crate::picture::AI_OUTPUT, 0);
    let mut out = big;
    let c = serde_json::to_vec(&chapter(vec![text("a")])).unwrap();
    let at = out.len() as u64;
    out.extend_from_slice(&c);
    let named = |n| Contents {
        chapters: vec![(String::new(), Piece(at, c.len() as u32))],
        pictures: vec![Some(Piece(0, at as u32)); n],
        ..Contents::default()
    };
    for (n, ok) in [(32, true), (33, false)] {
        let json = serde_json::to_vec(&named(n)).unwrap();
        let bytes = [&out[..], &json].concat();
        assert_eq!(check_received(&bytes, json.len() as u32).is_ok(), ok, "{n}");
    }
}

fn picture(w: u32, h: u32) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    let img = image::DynamicImage::new_rgb8(w, h);
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

#[test]
fn only_pictures_as_we_make_them_are_kept() {
    use crate::picture::{is_kept, reencode};
    // Transparent ones stay PNG, others become JPEG.
    let mut clear = std::io::Cursor::new(Vec::new());
    let img = image::DynamicImage::new_rgba8(30, 20);
    img.write_to(&mut clear, image::ImageFormat::Png).unwrap();
    for from in [picture(3000, 20), clear.into_inner()] {
        let ours = reencode(&from).unwrap().bytes;
        assert!(is_kept(&ours));
        for cut in 0..ours.len().min(40) {
            assert!(!is_kept(&ours[..cut]) || cut >= 24);
        }
    }
    assert!(is_kept(&picture(2048, 1)));
    assert!(!is_kept(&picture(2049, 1)));
    let mut none = picture(1, 1);
    none[16..20].copy_from_slice(&[0; 4]);
    assert!(!is_kept(&none));
    let mut long = picture(1, 1);
    long.resize(crate::picture::AI_OUTPUT + 1, 0);
    assert!(!is_kept(&long));
    for bad in [
        &b"GIF89a\x01\0\x01\0"[..],
        b"\xff\xd8",
        b"\xff\xd8\xff\xe0\0\0\xff\xe0\0\0",
        b"\xff\xd8\xff\xe0\xff\xff",
        b"",
    ] {
        assert!(!is_kept(bad), "{bad:?}");
    }
}

fn on() -> Body {
    Body::BookSync {
        on: true,
        again: false,
    }
}

fn offline(name: &str) -> (Box<Engine>, PathBuf) {
    let (mut e, dir) = crate::engine::tests::offline(name);
    e.books_on = true;
    e.set_books_sync(true).unwrap();
    let books = vec![BookEntry {
        id: ID,
        at: 5,
        state: BookState::Here {
            title: "Far".into(),
            author: String::new(),
            size: 1,
            place: BookPlace::default(),
        },
    }];
    e.book_in(FROM, on());
    e.book_in(FROM, Body::BookList { books });
    assert_eq!(e.books_elsewhere().len(), 1);
    (e, dir)
}

fn getting(e: &Engine) -> Option<Getting> {
    e.shelf.as_ref().unwrap().getting.clone()
}

fn files(e: &Engine) -> usize {
    std::fs::read_dir(data::books_dir(&e.path)).unwrap().count()
}

fn until(e: &mut Engine, done: impl Fn(&Engine) -> bool) {
    for _ in 0..1000 {
        if done(e) {
            return;
        }
        e.get_tick();
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("it never came");
}

fn parts(bytes: &[u8]) -> Vec<Vec<u8>> {
    bytes.chunks(LARGE_CHUNK).map(<[u8]>::to_vec).collect()
}

fn part(transfer: BookTransfer, index: u16, data: &[u8]) -> Body {
    Body::BookPart {
        transfer,
        index,
        data: data.to_vec(),
    }
}

/// Out of order, twice, from a stranger, of another transfer, of a wrong
/// size: only the next part counts, and a restart goes on from there.
#[tokio::test]
async fn only_the_parts_asked_for_are_taken() {
    let (mut e, dir) = offline("book-parts");
    let long: String = (0..60_000).map(|n| format!("{n} ")).collect();
    let paragraphs = long.as_bytes().chunks(60_000);
    let paragraphs = paragraphs.map(|p| text(std::str::from_utf8(p).unwrap()));
    let c = chapter(paragraphs.take(5).collect());
    let (bytes, list) = bytes(&[&picture(4, 4)], std::slice::from_ref(&c));
    let all = parts(&bytes);
    assert!(all.len() > 3);
    let size = bytes.len() as u32;

    // Nobody asked.
    e.book_in(FROM, part([0; 16], 0, &all[0]));
    e.get_book(&ID).unwrap();
    assert!(e.get_book(&ID).is_err(), "one at a time");
    let t = getting(&e).unwrap().transfer;
    let start = Body::BookStart {
        transfer: t,
        size,
        list,
    };
    // Before its size is known, and from another device.
    e.book_in(FROM, part(t, 0, &all[0]));
    e.book_in([3; 32], start.clone());
    assert_eq!(getting(&e).unwrap().size, 0);
    e.book_in(FROM, start.clone());
    e.book_in(FROM, part(t, 1, &all[1]));
    e.book_in([3; 32], part(t, 0, &all[0]));
    e.book_in(FROM, part([7; 16], 0, &all[0]));
    e.book_in(FROM, part(t, 0, &all[0][1..]));
    assert_eq!(files(&e), 1, "only the list");
    e.book_in(FROM, part(t, 0, &all[0]));
    e.book_in(FROM, part(t, 0, &all[1]));
    e.book_in(FROM, part(t, 1, &all[1]));
    assert_eq!(files(&e), 2);
    let percent = e.getting_book().unwrap().1;
    assert!((1..99).contains(&percent));

    // Nothing comes: it asks again, each time after a longer wait.
    let get = e.books_moving.get.as_mut().unwrap();
    let Some(long_ago) = Instant::now().checked_sub(STALL) else {
        panic!("this computer has just started");
    };
    get.heard = long_ago;
    e.get_tick();
    let get = e.books_moving.get.as_ref().unwrap();
    assert!(get.tries == 1 && get.heard > long_ago && !get.stalled(1));

    // A restart in the middle; the parts are on the disk.
    e.books_moving = Moving::default();
    e.shelf = None;
    e.books().unwrap();
    e.get_tick();
    assert_eq!(e.books_moving.get.as_ref().unwrap().next, 2);
    for (n, p) in all.iter().enumerate().skip(1) {
        e.book_in(FROM, part(t, n as u16, p));
    }
    // Its place moves while it is checked, and stays.
    e.change_shelf(|index| {
        index.elsewhere[0].place.paragraph = 3;
        Ok(())
    })
    .unwrap();
    until(&mut e, |e| getting(e).is_none());
    assert_eq!((e.books_here().len(), e.books_elsewhere().len()), (1, 0));
    assert_eq!(e.books_here()[0].place.paragraph, 3);
    assert_eq!(e.books_here()[0].title, "Far");
    let mut reader = e.open_book(&ID).unwrap();
    assert_eq!(reader.chapter(0).unwrap(), c);
    assert!(reader.picture(0).unwrap().is_some());
    assert_eq!(files(&e), 2, "the list and the book");
    // It opens after a restart, too.
    e.shelf = None;
    e.books().unwrap();
    assert!(e.open_book(&ID).is_ok());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Two devices have the book: the other one is asked when nothing comes, when
/// one cannot send it, and when one has it no more. What is here stays.
#[tokio::test]
async fn another_device_goes_on_with_the_book() {
    const OTHER: Ed25519Key = [3; 32];
    let (mut e, dir) = offline("book-two");
    let say = |e: &mut Engine, from, at, here| {
        let state = match here {
            false => BookState::NotHere,
            true => BookState::Here {
                title: "Far".into(),
                author: String::new(),
                size: 1,
                place: BookPlace::default(),
            },
        };
        let books = vec![BookEntry { id: ID, at, state }];
        e.book_in(from, Body::BookList { books });
    };
    e.book_in(OTHER, on());
    say(&mut e, OTHER, 6, true);
    e.get_book(&ID).unwrap();
    let from = |e: &Engine| getting(e).map(|g| g.from);
    assert_eq!(from(&e), Some(OTHER), "heard last");
    let transfer = getting(&e).unwrap().transfer;
    let start = Body::BookStart {
        transfer,
        size: 200_000,
        list: 9,
    };
    e.book_in(OTHER, start.clone());
    e.book_in(OTHER, part(transfer, 0, &[1; LARGE_CHUNK]));

    // Nothing comes. Each device gets 30 seconds, then each a minute.
    for (secs, next) in [(30, FROM), (30, OTHER), (60, FROM), (60, OTHER)] {
        for (ago, asked) in [(secs - 1, from(&e)), (secs, Some(next))] {
            let get = e.books_moving.get.as_mut().unwrap();
            let Some(heard) = Instant::now().checked_sub(Duration::from_secs(ago)) else {
                panic!("this computer has just started");
            };
            get.heard = heard;
            e.get_tick();
            assert_eq!(from(&e), asked, "after {ago} s");
        }
    }
    // One of them has it no more: the other goes on from the same part.
    say(&mut e, OTHER, 7, false);
    e.get_tick();
    let get = e.books_moving.get.as_ref().unwrap();
    assert_eq!((from(&e), get.asked, get.next), (Some(FROM), Some(FROM), 1));
    e.book_in(FROM, start);
    e.book_in(FROM, part(transfer, 1, &[1; LARGE_CHUNK]));
    assert_eq!(e.books_moving.get.as_ref().unwrap().next, 2);

    // Each says that it cannot: each is asked once, then it ends.
    say(&mut e, OTHER, 8, true);
    e.book_in(FROM, Body::BookStop { transfer });
    assert_eq!(from(&e), Some(OTHER));
    e.book_in(FROM, Body::BookStop { transfer });
    assert_eq!(from(&e), Some(OTHER), "a late word of the first");
    e.book_in(OTHER, Body::BookStop { transfer });
    assert_eq!((from(&e), files(&e)), (None, 1));

    // It stops syncing: as with a book that is gone.
    e.get_book(&ID).unwrap();
    let off = Body::BookSync {
        on: false,
        again: false,
    };
    e.book_in(OTHER, off);
    assert_eq!(from(&e), Some(FROM));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Whatever ends it, no part stays and the book can be asked for again.
#[tokio::test]
async fn a_transfer_that_ends_leaves_nothing() {
    let (mut e, dir) = offline("book-ends");
    let (whole, list) = bytes(&[], &[chapter(vec![text("a")])]);
    let begin = |e: &mut Engine, size: u32, list: u32| {
        e.get_book(&ID).unwrap();
        let transfer = getting(e).unwrap().transfer;
        e.book_in(
            FROM,
            Body::BookStart {
                transfer,
                size,
                list,
            },
        );
        transfer
    };
    let clean = |e: &Engine| {
        assert!(getting(e).is_none() && e.getting_book().is_none());
        assert_eq!(files(e), 1);
        assert_eq!(e.books_elsewhere().len(), 1);
    };
    // Stopped here.
    let t = begin(&mut e, 200_000, 9);
    e.book_in(FROM, part(t, 0, &[1; LARGE_CHUNK]));
    assert_eq!(files(&e), 2);
    e.stop_book().unwrap();
    clean(&e);
    // It comes late.
    e.book_in(FROM, part(t, 1, &[1; LARGE_CHUNK]));
    clean(&e);
    // Stopped there.
    let transfer = begin(&mut e, 200_000, 9);
    e.book_in([3; 32], Body::BookStop { transfer });
    assert!(getting(&e).is_some());
    e.book_in(FROM, Body::BookStop { transfer });
    clean(&e);
    // More than there is room for.
    e.change_shelf(|index| {
        let id = [1; 16];
        let full = BookInfo::new(id, "F".into(), String::new(), 4095, Piece(0, 0));
        index.books.push(full);
        Ok(())
    })
    .unwrap();
    begin(&mut e, 2 * PART as u32, 9);
    clean(&e);
    begin(&mut e, PART as u32, 9);
    assert!(getting(&e).is_some());
    e.stop_book().unwrap();
    // Not a book of ours.
    let t = begin(&mut e, whole.len() as u32, list - 1);
    e.book_in(FROM, part(t, 0, &whole));
    until(&mut e, |e| getting(e).is_none());
    clean(&e);
    e.change_shelf(|index| {
        index.books.clear();
        Ok(())
    })
    .unwrap();
    // Another copy than the one that began.
    let t = begin(&mut e, 200_000, 9);
    e.book_in(FROM, part(t, 0, &[1; LARGE_CHUNK]));
    e.book_in(
        FROM,
        Body::BookStart {
            transfer: t,
            size: whole.len() as u32,
            list,
        },
    );
    e.book_in(FROM, part(t, 0, &whole));
    until(&mut e, |e| getting(e).is_none());
    assert_eq!(e.books_here().len(), 1);

    std::fs::remove_dir_all(&dir).unwrap();
}

/// The other device says that the book is gone, or this one stops syncing.
#[tokio::test]
async fn a_transfer_ends_with_the_book_or_the_sync() {
    let (mut e, dir) = offline("book-gone");
    let begin = |e: &mut Engine| {
        e.get_book(&ID).unwrap();
        let transfer = getting(e).unwrap().transfer;
        let start = Body::BookStart {
            transfer,
            size: 200_000,
            list: 9,
        };
        e.book_in(FROM, start);
        e.book_in(FROM, part(transfer, 0, &[1; LARGE_CHUNK]));
        assert_eq!(files(e), 2);
    };
    let say = |e: &mut Engine, id, at, state| {
        let books = vec![BookEntry { id, at, state }];
        e.book_in(FROM, Body::BookList { books });
    };
    let here = || BookState::Here {
        title: "Far".into(),
        author: String::new(),
        size: 1,
        place: BookPlace::default(),
    };
    let ended = |e: &Engine| {
        assert!(getting(e).is_none() && e.books_moving.get.is_none());
        assert_eq!(files(e), 1);
    };
    begin(&mut e);
    say(&mut e, ID, 6, BookState::NotHere);
    ended(&e);
    say(&mut e, ID, 7, here());
    begin(&mut e);
    e.book_in(
        FROM,
        Body::BookSync {
            on: false,
            again: false,
        },
    );
    ended(&e);
    e.book_in(FROM, on());
    say(&mut e, ID, 8, here());
    begin(&mut e);
    e.set_books_sync(false).unwrap();
    ended(&e);
    e.set_books_sync(true).unwrap();
    e.book_in(FROM, on());
    say(&mut e, ID, 9, here());
    begin(&mut e);
    say(&mut e, ID, 10, BookState::Gone);
    ended(&e);
    let other = [8; 16];
    say(&mut e, other, 11, here());
    e.get_book(&other).unwrap();
    e.erase_books().unwrap();
    assert!(e.books_moving.get.is_none());
    assert!(!data::books_dir(&e.path).exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A book that is not here, or a part past its end, cannot be asked for.
#[tokio::test]
async fn only_a_book_that_is_here_is_sent() {
    let (mut e, dir) = offline("book-give");
    assert!(e.give_book(FROM, ID, [1; 16], 0).is_none());
    let mut w = e.begin_book().unwrap();
    w.picture(Some(&picture(9, 9))).unwrap();
    let chapters = vec![chapter(vec![text("a")])];
    let made = Book {
        title: "T".into(),
        author: String::new(),
        chapters: chapters.clone(),
        ..Book::default()
    };
    let id = e.add_book(w.finish(&made).unwrap()).unwrap();
    let (size, list) = e.give_book(FROM, id, [1; 16], 1).unwrap();
    let mut give = e.books_moving.give.pop().unwrap();
    let sent = give.book.get(Piece(0, size)).unwrap();
    assert_eq!(check_received(&sent, list).unwrap().chapters, chapters);
    assert!(e.give_book(FROM, id, [1; 16], 2).is_none());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A full disk: neither the book nor the list can be saved. It is said once,
/// and not tried again on every tick.
#[tokio::test]
async fn a_failure_that_cannot_be_saved_is_said_once() {
    let (mut e, dir) = offline("book-stuck");
    let (whole, list) = bytes(&[], &[chapter(vec![text("a")])]);
    e.get_book(&ID).unwrap();
    let transfer = getting(&e).unwrap().transfer;
    let start = Body::BookStart {
        transfer,
        size: whole.len() as u32,
        list: list - 1,
    };
    e.book_in(FROM, start);
    e.book_in(FROM, part(transfer, 0, &whole));
    // A folder in the way of the list.
    let index = data::books_dir(&e.path).join("index");
    std::fs::remove_file(&index).unwrap();
    std::fs::create_dir(&index).unwrap();
    std::fs::write(index.join("x"), "").unwrap();
    until(&mut e, |e| {
        e.books_moving.get.as_ref().is_some_and(|g| g.stuck)
    });
    assert_eq!(e.take_note(), BROKEN);
    e.get_tick();
    e.book_in(FROM, part(transfer, 0, &whole));
    assert_eq!(e.take_note(), "");
    std::fs::remove_dir_all(&index).unwrap();
    e.stop_book().unwrap();
    assert!(getting(&e).is_none() && e.books_moving.get.is_none());

    // One cannot send it, and the next one cannot be saved: the first is not
    // asked again and again.
    e.book_in([3; 32], on());
    e.change_shelf(|index| {
        index.elsewhere[0].on.push(([3; 32], 1, true));
        Ok(())
    })
    .unwrap();
    e.get_book(&ID).unwrap();
    let transfer = getting(&e).unwrap().transfer;
    std::fs::remove_file(&index).unwrap();
    std::fs::create_dir(&index).unwrap();
    std::fs::write(index.join("x"), "").unwrap();
    e.book_in(FROM, Body::BookStop { transfer });
    assert!(e.books_moving.get.as_ref().unwrap().stuck);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// ADR-104: a note from another device leads to paragraphs that are there.
#[test]
fn notes_that_lead_nowhere_are_refused() {
    let mut marked = text("a");
    let Paragraph::Text { spans, .. } = &mut marked else {
        unreachable!()
    };
    spans[0].note = Some(1);
    let json = serde_json::to_vec(&chapter(vec![marked, text("b")])).unwrap();
    let sent = |notes: Vec<Note>| {
        let contents = Contents {
            chapters: vec![(String::new(), Piece(0, json.len() as u32))],
            notes,
            lang: "ru\u{202e} <b>".into(),
            ..Contents::default()
        };
        let list = serde_json::to_vec(&contents).unwrap();
        check_received(&[&json[..], &list].concat(), list.len() as u32)
    };
    let mark = |b: &Book| match &b.chapters[0].paragraphs[0] {
        Paragraph::Text { spans, .. } => spans[0].note,
        Paragraph::Picture(_) => None,
    };
    let two = sent(vec![Note(0, 1, 1); 2]).unwrap();
    assert_eq!((mark(&two), &*two.lang), (Some(1), "rub"));
    // A mark with no note behind it is plain text.
    assert_eq!(mark(&sent(vec![Note(0, 1, 1)]).unwrap()), None);
    for bad in [Note(0, 1, 2), Note(1, 0, 1), Note(0, 0, 0)] {
        assert!(sent(vec![bad]).is_err());
    }
    let max = crate::books::MAX_NOTES;
    assert!(sent(vec![Note(0, 0, 1); max]).is_ok());
    assert!(sent(vec![Note(0, 0, 1); max + 1]).is_err());
}
