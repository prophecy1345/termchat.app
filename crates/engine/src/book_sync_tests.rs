use super::*;
use crate::books::{Book, Paragraph};

const ME: Ed25519Key = [1; 32];

fn offline(name: &str) -> (Box<Engine>, PathBuf) {
    let (mut e, dir) = crate::engine::tests::offline(name);
    e.books_on = true;
    (e, dir)
}

fn at(paragraph: u32) -> Place {
    Place {
        chapter: 0,
        paragraph,
    }
}

fn version(at: u64, device: u8) -> BookVersion {
    BookVersion {
        at,
        device: [device; 32],
    }
}

fn info(id: u8) -> BookInfo {
    BookInfo::new([id; 16], "T".into(), "A".into(), 1, Piece(0, 0))
}

fn here(id: u8, at: u64, place: BookPlace) -> BookEntry {
    BookEntry {
        id: [id; 16],
        at,
        state: BookState::Here {
            title: "T".into(),
            author: "A".into(),
            size: 5 * PART as u64 - 1,
            place,
        },
    }
}

fn said(id: u8, at: u64, state: BookState) -> BookEntry {
    BookEntry {
        id: [id; 16],
        at,
        state,
    }
}

fn mark(id: u8, paragraph: u32, words: Option<&str>, version: BookVersion) -> BookMark {
    BookMark {
        id: [id; 16],
        place: wire(at(paragraph), version),
        words: words.map(String::from),
    }
}

fn add(e: &mut Engine) -> BookId {
    let text = Paragraph::Picture(None);
    let chapter = Chapter {
        title: "One".into(),
        paragraphs: vec![text; 50],
    };
    let book = Book {
        title: "Secret title".into(),
        author: "Someone".into(),
        chapters: vec![chapter],
        ..Book::default()
    };
    let written = e.begin_book().unwrap().finish(&book).unwrap();
    e.add_book(written).unwrap()
}

fn says(on: bool) -> Body {
    Body::BookSync { on, again: false }
}

/// What must be the same on every device.
fn state(b: &BookInfo) -> (Place, BookVersion, Vec<Bookmark>, Vec<(Place, BookVersion)>) {
    let mut gone = b.unmarked.clone();
    gone.sort();
    (b.place, b.version, b.bookmarks.clone(), gone)
}

/// Changes made apart on three devices, one with its clock far ahead, reach
/// each in an order of its own, some twice: all end the same.
#[test]
fn every_order_ends_the_same() {
    let mut seed = 7_u64;
    let mut dice = move |n: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) % n
    };
    for _ in 0..200 {
        let mut places = Vec::new();
        let mut marks = Vec::new();
        for n in 0..12 {
            let device = dice(3) as u8 + 1;
            let ahead = if device == 3 { 1 << 40 } else { 0 };
            let v = version(ahead + dice(6), device);
            places.push((at(dice(9) as u32), v));
            let words = (dice(2) == 0).then(|| format!("words {n}"));
            // One device never gives two changes of a mark one version.
            let v = version(ahead + n, device);
            marks.push((at(dice(4) as u32), words, v));
        }
        let mut ends = Vec::new();
        for _ in 0..3 {
            let mut b = info(1);
            for _ in 0..60 {
                let (place, v) = places[dice(12) as usize];
                b.take_place(place, v);
                let (place, words, v) = marks[dice(12) as usize].clone();
                b.take_mark(place, words, v);
            }
            for (place, v) in &places {
                b.take_place(*place, *v);
            }
            for (place, words, v) in &marks {
                b.take_mark(*place, words.clone(), *v);
            }
            ends.push(state(&b));
        }
        assert_eq!(ends[0], ends[1]);
        assert_eq!(ends[0], ends[2]);
    }
}

#[test]
fn a_change_here_wins_over_all_seen_even_from_a_clock_ahead() {
    let mut b = info(1);
    let ahead = version(1 << 60, 9);
    assert!(b.take_place(at(40), ahead));
    b.place_it(at(3), ME);
    assert_eq!((b.place, b.version.at), (at(3), (1 << 60) + 1));
    assert!(!b.take_place(at(40), ahead));
    // Back to the start is a move, too; nothing overflows at the end.
    b.take_place(at(5), version(u64::MAX, 0));
    b.place_it(at(0), ME);
    assert_eq!(b.place, at(0));
}

/// Books of 0.99.0 have no versions.
#[test]
fn without_versions_the_further_place_and_all_marks_stay() {
    let mut b = info(1);
    let none = BookVersion::default();
    assert!(b.take_place(at(4), none) && !b.take_place(at(2), none));
    assert!(b.take_mark(at(1), Some("a".into()), none));
    assert!(!b.take_mark(at(1), Some("a".into()), none));
    b.mark(at(1), None, ME);
    assert!(!b.take_mark(at(1), Some("a".into()), none), "it is gone");
    assert!(b.bookmarks.is_empty());
}

#[test]
fn a_removed_book_stays_away_and_a_missing_one_leaves_the_list() {
    let (a, b) = ([2; 32], [3; 32]);
    let mut index = Index::default();
    let mut erase = Vec::new();
    let place = wire(at(7), version(5, 2));
    assert!(index.take_entry(a, here(1, 10, place), &mut erase));
    assert!(index.take_entry(b, here(1, 11, BookPlace::default()), &mut erase));
    assert_eq!((index.elsewhere.len(), index.elsewhere[0].records), (1, 5));
    assert_eq!(index.elsewhere[0].place, at(7));
    // One of two has it still; what it said before is old news.
    index.take_entry(a, said(1, 12, BookState::NotHere), &mut erase);
    assert!(!index.take_entry(a, here(1, 10, place), &mut erase));
    assert_eq!(index.elsewhere.len(), 1);
    index.take_entry(b, said(1, 12, BookState::NotHere), &mut erase);
    assert!(index.elsewhere.is_empty() && erase.is_empty());

    index.books.push(info(4));
    assert!(index.take_entry(a, said(4, 20, BookState::Gone), &mut erase));
    assert_eq!(erase, [[4; 16]]);
    assert!(!index.take_entry(b, here(4, 99, place), &mut erase));
    assert!(!index.take_entry(b, said(4, 99, BookState::Gone), &mut erase));
    assert!(index.books.is_empty() && index.elsewhere.is_empty());
    // A mark of a book nobody told of.
    assert!(!index.take_marks(vec![mark(8, 1, Some("x"), version(1, 2))]));
}

#[test]
fn lists_from_another_device_have_limits() {
    let from = [2; 32];
    let mut index = Index::default();
    let mut b = info(1);
    for n in 0..MAX_MARKS as u32 {
        assert!(b.take_mark(at(n), Some("w".into()), version(1, 2)));
    }
    assert!(!b.take_mark(at(u32::MAX), Some("w".into()), version(9, 2)));
    // One there may change, and one may go.
    assert!(b.take_mark(at(3), Some("new".into()), version(2, 2)));
    for n in 0..=MAX_UNMARKED as u32 {
        assert!(b.take_mark(at(n), None, version(10 + u64::from(n), 2)));
    }
    assert_eq!(b.unmarked.len(), MAX_UNMARKED);
    assert!(!b.unmarked.iter().any(|(p, _)| *p == at(0)), "the oldest");

    let id = |n: usize| {
        let mut id = [0; 16];
        id[..8].copy_from_slice(&(n as u64).to_le_bytes());
        id
    };
    let mut erase = Vec::new();
    for n in 0..=MAX_ELSEWHERE {
        let mut e = here(0, 1, BookPlace::default());
        e.id = id(n);
        assert_eq!(index.take_entry(from, e, &mut erase), n < MAX_ELSEWHERE);
    }
    for n in 0..=MAX_GONE {
        index.remove_everywhere(id(n), n as u64);
    }
    assert_eq!(index.gone.len(), MAX_GONE);
    assert!(!index.is_gone(&id(0)) && index.is_gone(&id(1)));

    // In all books together.
    let mut index = Index::default();
    for n in 0..60 {
        let mut b = info(n);
        let full = Bookmark {
            place: at(0),
            words: String::new(),
            version: BookVersion::default(),
        };
        b.bookmarks = vec![full; if n < 49 { MAX_MARKS } else { 0 }];
        index.books.push(b);
    }
    let all: Vec<_> = (0..MAX_MARKS as u32 + 1)
        .map(|p| mark(55 + (p % 2) as u8, p, Some("w"), version(1, 2)))
        .collect();
    assert!(index.take_marks(all));
    let count: usize = index.books.iter().map(|b| b.bookmarks.len()).sum();
    assert_eq!(count, MAX_ALL_MARKS);
}

#[test]
fn what_goes_out_fits_a_message() {
    let long = "ж".repeat(300);
    let mut b = info(1);
    (b.title, b.author) = (long.clone(), "🦀".repeat(300));
    let bodies: Vec<_> = lists(vec![b.entry(); 100]).collect();
    let marks: Vec<_> = (0..500)
        .map(|n| mark(1, n, Some(&short(&"🦀".repeat(300))), version(1, 2)))
        .collect();
    let size = |m: &BookMark| m.words.as_ref().map_or(0, String::len) + 80;
    let marks = packed(marks, MAX_MARKS_SENT, size);
    assert_eq!(marks.iter().map(Vec::len).sum::<usize>(), 500);
    let marks = marks.into_iter().map(|marks| Body::BookMarks { marks });
    let small = vec![said(1, 1, BookState::Gone); MAX_BOOKS_SENT + 1];
    assert_eq!(lists(small.clone()).count(), 2);
    for body in bodies.into_iter().chain(marks).chain(lists(small)) {
        let inner = termchat_core::proto::Inner {
            sender: ME,
            recipient: ME,
            seq: u64::MAX,
            body,
        };
        assert!(inner.to_padded().is_ok());
    }
}

/// Off, nothing is taken and nothing stays; a list that cannot be saved is
/// as it was.
#[tokio::test]
async fn a_switch_that_is_off_takes_nothing() {
    let (mut e, dir) = offline("book-sync-off");
    let id = add(&mut e);
    let from = [2; 32];
    let gone = || Body::BookList {
        books: vec![BookEntry {
            id,
            at: 5,
            state: BookState::Gone,
        }],
    };
    let other = || Body::BookList {
        books: vec![here(9, 1, BookPlace::default())],
    };
    e.book_in(from, gone());
    e.book_in(from, other());
    assert!(!e.books_sync());
    assert_eq!((e.books_here().len(), e.books_elsewhere().len()), (1, 0));

    e.set_books_sync(true).unwrap();
    e.books_on = false;
    e.book_in(from, gone());
    e.books_on = true;
    // Nor from a device that has not said that it syncs, or not any more.
    e.book_in(from, gone());
    e.book_in(from, says(true));
    e.book_in(from, says(false));
    e.book_in(from, other());
    assert_eq!((e.books_here().len(), e.books_elsewhere().len()), (1, 0));
    e.book_in(from, says(true));
    e.book_in(from, other());
    assert_eq!(e.books_elsewhere().len(), 1);
    // The place changed while nobody was there to hear: it is still owed.
    e.set_place(&id, at(9)).unwrap();
    assert!(e.books_here()[0].owed);

    // A folder in the way of the list.
    let index = data::books_dir(&e.path).join("index");
    std::fs::remove_file(&index).unwrap();
    std::fs::create_dir(&index).unwrap();
    std::fs::write(index.join("x"), "").unwrap();
    e.book_in(from, gone());
    assert!(e.set_books_sync(false).is_err());
    assert!(e.books_off(false).is_err() && e.books_on, "it still syncs");
    assert_eq!((e.books_here().len(), e.books_elsewhere().len()), (1, 1));
    assert!(book_file_exists(&e, &id));
    std::fs::remove_dir_all(&index).unwrap();

    e.book_in(from, gone());
    assert!(e.books_here().is_empty() && !book_file_exists(&e, &id));
    e.set_books_sync(false).unwrap();
    assert!(e.books_elsewhere().is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

fn book_file_exists(e: &Engine, id: &BookId) -> bool {
    data::books_dir(&e.path).join(file_name(id)).exists()
}

/// A place past the end, from a broken device, does not lock the book.
#[tokio::test]
async fn a_place_outside_the_book_opens_at_the_start() {
    let (mut e, dir) = offline("book-sync-place");
    let id = add(&mut e);
    e.set_books_sync(true).unwrap();
    e.book_in([2; 32], says(true));
    let far = Place {
        chapter: u32::MAX,
        paragraph: u32::MAX,
    };
    let place = wire(far, version(latest(), 2));
    e.book_in([2; 32], Body::BookPlace { id, place });
    assert_eq!(e.books_here()[0].place, far);
    let mut reader = e.open_book(&id).unwrap();
    let place = e.books_here()[0].place;
    assert!(reader.chapter(place.chapter).is_ok());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Only our own devices: a contact's word about books is dropped.
#[tokio::test]
async fn a_contact_has_no_say_in_our_books() {
    let mut e = crate::engine::carry::tests::two("book-sync-contact");
    e[1].books_on = true;
    let id = add(&mut e[1]);
    e[1].set_books_sync(true).unwrap();
    let (a, b) = (e[0].me(), e[1].me());
    let gone = Body::BookList {
        books: vec![
            BookEntry {
                id,
                at: 1,
                state: BookState::Gone,
            },
            here(9, 1, BookPlace::default()),
        ],
    };
    let on = Body::BookSync {
        on: true,
        again: true,
    };
    for body in [on, gone] {
        let envelope = e[0].core().encrypt(&b, body).unwrap();
        e[1].receive(a, &envelope, &mut |_, _| {});
    }
    assert_eq!(
        (e[1].books_here().len(), e[1].books_elsewhere().len()),
        (1, 0)
    );
    assert!(e[1].shelf.as_ref().unwrap().peers.is_empty());
}

/// Audit 2026-12-28: a broken device of ours must not end the sync for good.
#[tokio::test]
async fn a_version_from_the_far_future_is_refused() {
    let (mut e, dir) = offline("book-sync-future");
    let id = add(&mut e);
    e.set_books_sync(true).unwrap();
    let from = [2; 32];
    e.book_in(from, says(true));
    let far = version(latest() + 60_000, 2);
    let place = wire(at(9), far);
    e.book_in(from, Body::BookPlace { id, place });
    let mut there = mark(0, 3, Some("x"), far);
    there.id = id;
    e.book_in(from, Body::BookMarks { marks: vec![there] });
    let books = vec![here(9, 1, place), here(8, far.at, BookPlace::default())];
    e.book_in(from, Body::BookList { books });
    let b = &e.books_here()[0];
    assert!(b.place == at(0) && b.bookmarks.is_empty() && e.books_elsewhere().is_empty());

    // Removals dated ahead do not push out a later one of ours.
    for n in 0..MAX_GONE as u64 {
        let mut gone = said(0, latest(), BookState::Gone);
        gone.id[..8].copy_from_slice(&n.to_le_bytes());
        e.book_in(from, Body::BookList { books: vec![gone] });
    }
    std::thread::sleep(Duration::from_millis(5));
    e.remove_book_everywhere(&id).unwrap();
    let mut last = said(0, latest(), BookState::Gone);
    last.id = [255; 16];
    e.book_in(from, Body::BookList { books: vec![last] });
    assert!(e.shelf.as_ref().unwrap().is_gone(&id));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Audit 2026-12-28: a book had again is not stopped by the word of the time
/// before, which goes out with every full list.
#[tokio::test]
async fn an_old_not_here_does_not_stop_a_book_on_its_way() {
    let (mut e, dir) = offline("book-sync-again");
    let from = [2; 32];
    e.set_books_sync(true).unwrap();
    e.book_in(from, says(true));
    let list = |books| Body::BookList { books };
    e.book_in(from, list(vec![here(1, 10, BookPlace::default())]));
    e.get_book(&[1; 16]).unwrap();
    e.book_in(from, list(vec![said(1, 5, BookState::NotHere)]));
    assert!(e.getting_book().is_some());
    e.book_in(from, list(vec![said(1, 11, BookState::NotHere)]));
    assert!(e.getting_book().is_none());

    let id = add(&mut e);
    let index = e.shelf.as_mut().unwrap();
    index.left.push((id, 1));
    let mut book = index.books.remove(0);
    book.held(from, 1, true);
    index.elsewhere.push(book.clone());
    let path = data::books_dir(&e.path).join(file_name(&id));
    std::fs::copy(&path, path.with_extension("new")).unwrap();
    let made = NewFile(Some(path.with_extension("new")));
    e.add_book(WrittenBook { info: book, made }).unwrap();
    assert!(e.shelf.as_ref().unwrap().left.is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// ADR-104, amendment 1: another copy takes over, and nothing set on this
/// device or said late is lost.
#[tokio::test]
async fn a_replaced_book_hands_over_what_only_this_device_has() {
    let (mut e, dir) = offline("book-sync-replaced");
    let from = [2; 32];
    let (old, new) = (add(&mut e), [9; 16]);
    e.set_books_sync(true).unwrap();
    e.book_in(from, says(true));
    e.set_place(&old, at(7)).unwrap();
    assert!(e.switch_bookmark(&old, at(3), "three").unwrap());
    assert!(e.switch_bookmark(&old, at(4), "four").unwrap());
    assert!(!e.switch_bookmark(&old, at(4), "").unwrap());
    let replaced = |old, new| Body::BookReplaced { old, new };

    // Not from a stranger, not by itself, not by a copy we never heard of.
    e.book_in([3; 32], replaced(old, new));
    e.book_in(from, replaced(old, old));
    e.book_in(from, replaced(old, new));
    assert_eq!(e.books_here().len(), 1);

    let books = vec![here(9, 1, BookPlace::default())];
    e.book_in(from, Body::BookList { books });
    let mut four = mark(9, 4, Some("four"), version(1, 2));
    e.book_in(
        from,
        Body::BookMarks {
            marks: vec![four.clone()],
        },
    );
    e.book_in(from, replaced(old, new));
    assert!(e.books_here().is_empty());
    assert!(!data::books_dir(&e.path).join(file_name(&old)).exists());
    let marks = |e: &Engine| {
        let b = &e.books_elsewhere()[0];
        let marks = b.bookmarks.iter().map(|m| m.words.clone());
        (b.id, b.place, marks.collect::<Vec<_>>())
    };
    // The one taken away here stays away.
    assert_eq!(marks(&e), (new, at(7), vec!["three".to_string()]));

    // Late words about the old copy, and no way back.
    four.id = old;
    four.place = wire(at(5), version(5, 2));
    e.book_in(from, Body::BookMarks { marks: vec![four] });
    let place = wire(at(20), version(latest(), 2));
    e.book_in(from, Body::BookPlace { id: old, place });
    e.book_in(from, replaced(new, old));
    e.book_in(from, replaced(old, [8; 16]));
    let both = vec!["three".to_string(), "four".to_string()];
    assert_eq!(marks(&e), (new, at(20), both));
    let index = e.shelf.as_ref().unwrap();
    assert_eq!(index.replaced, [(old, new)]);

    // A copy of the copy: the words go to the last one.
    let books = vec![here(7, 1, BookPlace::default())];
    e.book_in(from, Body::BookList { books });
    e.book_in(from, replaced(new, [7; 16]));
    let place = wire(at(30), version(latest(), 3));
    e.book_in(from, Body::BookPlace { id: old, place });
    let all = marks(&e);
    assert_eq!((all.0, all.1, all.2.len()), ([7; 16], at(30), 2));

    // Amendment 2: an older version is not told that a replaced copy is gone,
    // until the person removes the last one, too.
    let gone = |e: &Engine, takes_pages| -> Vec<BookId> {
        let index = e.shelf.as_ref().unwrap();
        index.gone_for(takes_pages).map(|e| e.id).collect()
    };
    assert!(gone(&e, false).is_empty() && gone(&e, true).is_empty());
    let books = vec![said(7, latest(), BookState::Gone)];
    e.book_in(from, Body::BookList { books });
    assert_eq!(gone(&e, true), [[7; 16]]);
    assert_eq!(gone(&e, false), [old, new, [7; 16]]);
    std::fs::remove_dir_all(&dir).unwrap();
}
