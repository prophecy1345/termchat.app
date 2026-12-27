use super::*;
use crate::books::{Kind, Paragraph, Span};
use crate::engine::tests::offline;

fn book(chapters: u32) -> Book {
    let chapter = |n| Chapter {
        title: format!("Chapter {n}"),
        paragraphs: vec![
            Paragraph::Text {
                kind: Kind::Text,
                spans: vec![Span {
                    text: format!("{n} secretword ").repeat(3000),
                    bold: n % 2 == 0,
                    italic: false,
                }],
            },
            Paragraph::Picture(Some(0)),
        ],
    };
    Book {
        title: "Secret title".into(),
        author: "Someone".into(),
        chapters: (0..chapters).map(chapter).collect(),
    }
}

fn add(e: &mut Engine, b: &Book, pictures: &[Option<&[u8]>]) -> BookId {
    let mut w = e.begin_book().unwrap();
    for p in pictures {
        w.picture(*p).unwrap();
    }
    let written = w.finish(b).unwrap();
    e.add_book(written).unwrap()
}

fn files(e: &Engine) -> Vec<PathBuf> {
    let all = std::fs::read_dir(data::books_dir(&e.path)).unwrap();
    let mut all: Vec<_> = all.map(|f| f.unwrap().path()).collect();
    all.sort();
    all
}

fn book_file(e: &Engine, id: &BookId) -> PathBuf {
    data::books_dir(&e.path).join(file_name(id))
}

/// Forgets the list, as a restart does.
fn again(e: &mut Engine) {
    e.shelf = None;
}

#[tokio::test]
async fn a_book_comes_back_as_it_was() {
    let (mut e, dir) = offline("shelf-back");
    let b = book(9);
    let picture = vec![7; PART * 2 + 5];
    let id = add(&mut e, &b, &[Some(&picture), None]);
    again(&mut e);
    let info = e.books().unwrap()[0].clone();
    assert_eq!((&*info.title, &*info.author), ("Secret title", "Someone"));
    let mut r = e.open_book(&id).unwrap();
    assert_eq!(r.chapter_titles().len(), 9);
    for n in [8, 0, 4] {
        assert_eq!(r.chapter(n).unwrap(), b.chapters[n as usize]);
    }
    assert_eq!(**r.picture(0).unwrap().as_ref().unwrap(), picture);
    assert!(r.picture(1).unwrap().is_none());
    assert!(r.chapter(9).is_err() && r.picture(2).is_err());
    // On disk: whole records, and nothing to read.
    for f in files(&e) {
        let bytes = std::fs::read(&f).unwrap();
        for word in [b"secretword".as_slice(), b"Secret title", b"Chapter"] {
            assert!(!bytes.windows(word.len()).any(|w| w == word));
        }
        assert!(f.ends_with("index") || bytes.len() % RECORD == 0);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn places_and_bookmarks_are_kept() {
    let (mut e, dir) = offline("shelf-places");
    let id = add(&mut e, &book(2), &[]);
    let place = |chapter, paragraph| Place { chapter, paragraph };
    e.set_place(&id, place(1, 1)).unwrap();
    assert!(e.switch_bookmark(&id, place(1, 0), "later").unwrap());
    assert!(e.switch_bookmark(&id, place(0, 1), "a\u{202e}b").unwrap());
    again(&mut e);
    let info = &e.books().unwrap()[0];
    assert_eq!(info.place, place(1, 1));
    let words: Vec<_> = info.bookmarks.iter().map(|m| &*m.words).collect();
    assert_eq!(words, ["ab", "later"]);
    assert!(!e.switch_bookmark(&id, place(1, 0), "").unwrap());
    for n in 0..MAX_BOOKMARKS as u32 - 1 {
        assert!(e.switch_bookmark(&id, place(5, n), "x").unwrap());
    }
    assert!(e.switch_bookmark(&id, place(6, 0), "x").is_err());
    assert!(e.set_place(&[0; 16], place(0, 0)).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn swapped_cut_and_foreign_records_are_refused() {
    let (mut e, dir) = offline("shelf-swap");
    let (a, b) = (add(&mut e, &book(9), &[]), add(&mut e, &book(9), &[]));
    let whole = std::fs::read(book_file(&e, &a)).unwrap();
    let all = |e: &mut Engine| -> Result<(), String> {
        let mut r = e.open_book(&a)?;
        (0..9).try_for_each(|n| r.chapter(n).map(drop))
    };
    all(&mut e).unwrap();
    let mut swapped = whole.clone();
    swapped[..RECORD].copy_from_slice(&whole[RECORD..2 * RECORD]);
    let mut flipped = whole.clone();
    flipped[100] ^= 1;
    let other = std::fs::read(book_file(&e, &b)).unwrap();
    for bad in [
        &swapped,
        &flipped,
        &other,
        &whole[..whole.len() - 1].to_vec(),
        &vec![],
    ] {
        std::fs::write(book_file(&e, &a), bad).unwrap();
        assert_eq!(all(&mut e).unwrap_err(), DAMAGED);
    }
    std::fs::write(book_file(&e, &a), &whole).unwrap();
    all(&mut e).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn a_damaged_list_erases_no_book() {
    let (mut e, dir) = offline("shelf-list");
    add(&mut e, &book(1), &[]);
    let index = data::books_dir(&e.path).join("index");
    let good = std::fs::read(&index).unwrap();
    std::fs::write(&index, b"noise").unwrap();
    again(&mut e);
    assert!(e.books().is_err() && e.begin_book().is_err());
    assert_eq!(files(&e).len(), 2);
    std::fs::write(&index, good).unwrap();
    assert_eq!(e.books().unwrap().len(), 1);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn what_was_not_added_leaves_no_file() {
    let (mut e, dir) = offline("shelf-dropped");
    let id = add(&mut e, &book(1), &[]);
    drop(e.begin_book().unwrap());
    drop(e.begin_book().unwrap().finish(&book(1)).unwrap());
    assert_eq!(files(&e).len(), 2);
    // A crash left one; the next start takes it away and keeps the rest.
    std::fs::write(data::books_dir(&e.path).join("left"), b"x").unwrap();
    again(&mut e);
    e.open_book(&id).unwrap();
    assert_eq!(files(&e).len(), 2);

    // The list cannot be saved: the book is not added, the old ones stay.
    let index = data::books_dir(&e.path).join("index");
    let w = e.begin_book().unwrap().finish(&book(1)).unwrap();
    std::fs::remove_file(&index).unwrap();
    std::fs::create_dir_all(index.join("x")).unwrap();
    assert!(e.add_book(w).is_err());
    assert!(e.remove_book(&id).is_err());
    assert_eq!(e.books().unwrap().len(), 1);
    assert!(book_file(&e, &id).exists());
    assert_eq!(files(&e).len(), 2);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn the_shelf_has_room_for_so_much() {
    let (mut e, dir) = offline("shelf-room");
    let id = add(&mut e, &book(1), &[]);
    let shelf = e.shelf.as_mut().unwrap();
    shelf.books[0].records = (MAX_SHELF / PART as u64) as u32;
    let w = e.begin_book().unwrap().finish(&book(1)).unwrap();
    assert!(e.add_book(w).is_err());
    let shelf = e.shelf.as_mut().unwrap();
    shelf.books[0].records = 1;
    shelf.books = vec![shelf.books[0].clone(); MAX_BOOKS];
    assert!(e.begin_book().is_err());
    again(&mut e);
    let mut w = e.begin_book().unwrap();
    w.picture_bytes = MAX_PICTURE_BYTES;
    assert_eq!(w.picture(Some(&[1])).unwrap_err(), TOO_LARGE);
    drop(w);
    e.remove_book(&id).unwrap();
    assert!(e.books().unwrap().is_empty() && !book_file(&e, &id).exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn books_outlive_a_new_password() {
    let (mut e, dir) = offline("shelf-password");
    let id = add(&mut e, &book(1), &[]);
    let (old, new) = (
        "correct horse battery staple violin",
        "other mellow canyon pebble drift",
    );
    e.change_password(old, new).unwrap();
    again(&mut e);
    e.open_book(&id).unwrap().chapter(0).unwrap();
    e.set_place(
        &id,
        Place {
            chapter: 0,
            paragraph: 1,
        },
    )
    .unwrap();
    drop(e);
    let state = dir.join("state");
    let Ok(Unlocked::Open(mut e)) = Engine::unlock(&state, new.as_bytes()) else {
        panic!("locked");
    };
    e.open_book(&id).unwrap().chapter(0).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn every_way_to_erase_takes_the_books() {
    let (mut e, dir) = offline("shelf-erase");
    let state = dir.join("state");
    let books = data::books_dir(&state);

    // The setting turned off, with Erase.
    add(&mut e, &book(1), &[]);
    // A backup saved there would go with it.
    assert!(data::reserved(&state, &books) && data::reserved(&state, &books.join("copy")));
    let w = e.begin_book().unwrap().finish(&book(1)).unwrap();
    e.erase_books().unwrap();
    assert!(e.add_book(w).is_err());
    assert!(!books.exists() && e.books().unwrap().is_empty());

    // WIPE, while one more book is on its way.
    add(&mut e, &book(1), &[]);
    let w = e.begin_book().unwrap();
    e.finish_wipe("");
    assert!(!books.exists());
    if let Ok(w) = w.finish(&book(1)) {
        assert!(e.add_book(w).is_err());
    }
    assert!(e.books().is_err() && e.begin_book().is_err());
    assert!(!books.exists());

    // At the lock screen: only the path is known.
    std::fs::create_dir_all(&books).unwrap();
    std::fs::write(books.join("index"), b"x").unwrap();
    std::fs::write(&state, b"x").unwrap();
    data::wipe(&state).unwrap();
    assert!(!books.exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// They are sealed under the key of the state that is replaced.
#[tokio::test]
async fn a_restore_over_a_state_drops_its_books() {
    let (mut e, dir) = offline("shelf-restore");
    let (copy, pw) = (dir.join("copy"), "other mellow canyon pebble drift");
    e.backup(&copy, pw, None).unwrap();
    add(&mut e, &book(1), &[]);
    drop(e);
    let Ok(Unlocked::Open(mut e)) = restore(&dir.join("state"), &copy, pw.as_bytes()) else {
        panic!("not restored");
    };
    assert!(e.books().unwrap().is_empty());
    add(&mut e, &book(1), &[]);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// From a file to the shelf: a picture is kept only as we wrote it.
#[tokio::test]
async fn a_picture_loses_everything_but_its_pixels() {
    use base64::Engine as _;
    let (mut e, dir) = offline("shelf-picture");
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::new(3000, 10)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    // Bytes after the end stand for any metadata.
    let raw = [png.into_inner(), b"home address".to_vec()].concat();
    let text = crate::books::tests::fb2(&format!(
        "<body><image href=\"#a\"/><image href=\"#b\"/><p>x</p></body>\
         <binary id=\"a\">{}</binary><binary id=\"b\">{}</binary>",
        base64::engine::general_purpose::STANDARD.encode(&raw),
        base64::engine::general_purpose::STANDARD.encode(&raw[..40]),
    ));
    let parsed = crate::books::read(text.as_bytes(), &AtomicBool::new(false)).unwrap();
    let mut w = e.begin_book().unwrap();
    for p in &parsed.pictures {
        let made = p.as_deref().and_then(|p| crate::picture::reencode(p).ok());
        w.picture(made.as_ref().map(|p| p.bytes.as_slice()))
            .unwrap();
    }
    let id = e.add_book(w.finish(&parsed.book).unwrap()).unwrap();
    let mut r = e.open_book(&id).unwrap();
    let kept = r.picture(0).unwrap().unwrap();
    assert!(!kept.windows(12).any(|w| w == b"home address"));
    let shown = crate::picture::decode(&kept, crate::picture::MAX_PIXELS).unwrap();
    assert_eq!(shown.width, crate::picture::AI_SIDE);
    assert!(r.picture(1).unwrap().is_none(), "a broken one is left out");
    std::fs::remove_dir_all(&dir).unwrap();
}
