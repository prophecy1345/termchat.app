use super::*;
use crate::books::{Kind, Paragraph, Span};
use crate::picture::reencode;

fn offline(name: &str) -> (Box<Engine>, PathBuf) {
    let (mut e, dir) = crate::engine::tests::offline(name);
    e.books_on = true;
    (e, dir)
}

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
                    note: None,
                }],
            },
            Paragraph::Picture(Some(0)),
        ],
    };
    Book {
        title: "Secret title".into(),
        author: "Someone".into(),
        chapters: (0..chapters).map(chapter).collect(),
        ..Book::default()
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

#[tokio::test]
async fn the_percent_follows_the_text_not_the_chapters() {
    let (mut e, dir) = offline("shelf-percent");
    let mut b = book(2);
    let line = b.chapters[0].paragraphs[1].clone();
    // A short chapter, then one that is nearly the whole book.
    b.chapters[0].paragraphs = vec![line.clone()];
    b.chapters[1].paragraphs = vec![b.chapters[1].paragraphs[0].clone(); 10];
    let id = add(&mut e, &b, &[]);
    let r = e.open_book(&id).unwrap();
    let at = |chapter, paragraph, of, end| r.percent(Place { chapter, paragraph }, of, end);
    assert_eq!(at(0, 0, 1, false), 0);
    // The end of a chapter is not the end of the book.
    assert_eq!(at(0, 0, 1, true), 0);
    assert_eq!(at(1, 0, 10, false), 0);
    assert_eq!(at(1, 5, 10, false), 50);
    assert_eq!(at(1, 10, 10, false), 99);
    assert_eq!(at(1, 9, 10, true), 100);
    // Past the end, and a chapter with nothing in it.
    assert_eq!(at(1, u32::MAX, 0, false), 99);
    assert_eq!(at(9, 0, 1, false), 99);
    let _ = std::fs::remove_dir_all(&dir);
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
    e.books_on = true;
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

const COPY: &str = "other mellow canyon pebble drift";

fn restored(state: &Path, copy: &Path) -> Box<Engine> {
    match restore(state, copy, COPY.as_bytes()) {
        Ok(Unlocked::Open(e)) => e,
        Ok(Unlocked::Wiped) => panic!("wiped"),
        Err(e) => panic!("{e}"),
    }
}

fn notes(e: &Engine) -> String {
    let all = e.happened.iter().filter_map(|h| match h {
        Happened::Notice(n) => Some(n.as_str()),
        _ => None,
    });
    all.collect::<Vec<_>>().join("\n")
}

/// Where the books of a backup begin.
fn main_end(copy: &[u8]) -> usize {
    backup_main(copy).unwrap().unwrap()
}

#[tokio::test]
async fn a_backup_brings_the_books_back() {
    let (mut e, dir) = offline("shelf-backup");
    let copy = dir.join("copy");
    e.backup(&copy, COPY, None).unwrap();
    let without = std::fs::read(&copy).unwrap();
    assert_eq!(without[..2], [1, 0], "older apps open it");

    let picture = vec![7; PART + 5];
    let a = add(&mut e, &book(9), &[Some(&picture), None]);
    let b = add(&mut e, &book(1), &[]);
    let place = Place {
        chapter: 3,
        paragraph: 1,
    };
    e.set_place(&a, place).unwrap();
    e.switch_bookmark(&a, place, "here").unwrap();
    e.backup(&copy, COPY, None).unwrap();
    assert_eq!(notes(&e), "");
    let with = std::fs::read(&copy).unwrap();
    assert_eq!(with[..2], [4, 0]);
    let records: u32 = e.books().unwrap().iter().map(|b| b.records).sum();
    assert_eq!(with.len(), main_end(&with) + records as usize * RECORD);
    // It is a backup, not a state, and an app from before says so.
    assert!(Client::load(COPY.as_bytes(), &with).is_err());
    assert!(termchat_core::store::state_version(&with).is_err());

    // Over a state with a book of its own, which goes.
    let state = dir.join("other").join("state");
    drop(restored(&state, &copy));
    let settings = crate::settings::path(&state);
    std::fs::remove_file(&settings).unwrap();
    let mut x = restored(&state, &copy);
    assert_eq!(notes(&x), "");
    // Without a word the section is there again.
    assert!(x.books_on && crate::settings::Settings::load(&settings).books);
    let own = add(&mut x, &book(1), &[]);
    drop(x);
    let mut x = restored(&state, &copy);
    assert!(x.open_book(&own).is_err());
    assert_eq!(files(&x).len(), 3);
    assert!(!data::new_books_dir(&state).exists());
    assert!(x.data.books.is_empty(), "the list is in one place only");
    let info = x.books().unwrap()[0].clone();
    assert_eq!((info.id, info.place, info.bookmarks.len()), (a, place, 1));
    assert!(e.books().unwrap()[0].opened > 0 && info.opened == 0);
    let mut r = x.open_book(&a).unwrap();
    assert_eq!(r.chapter(8).unwrap(), book(9).chapters[8]);
    assert_eq!(**r.picture(0).unwrap().as_ref().unwrap(), picture);
    x.open_book(&b).unwrap().chapter(0).unwrap();
    // Sealed anew: the backup's key opens none of it.
    let (_, copy_key, _) = Client::load_backup(COPY.as_bytes(), &with).unwrap();
    let sealed = std::fs::read(book_file(&x, &a)).unwrap();
    assert!(open_record(&copy_key, &aad(&a, 0), &sealed[..RECORD]).is_err());

    // A backup without books over it: they go, as they always did.
    std::fs::write(&copy, &without).unwrap();
    drop((r, x));
    assert!(restored(&state, &copy).books().unwrap().is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn a_damaged_backup_loses_books_and_not_the_identity() {
    let (mut e, dir) = offline("shelf-backup-damaged");
    let (copy, state) = (dir.join("copy"), dir.join("other").join("state"));
    let me = e.me();
    let a = add(&mut e, &book(9), &[]);
    let b = add(&mut e, &book(1), &[]);
    e.backup(&copy, COPY, None).unwrap();
    let whole = std::fs::read(&copy).unwrap();
    let end = main_end(&whole);

    let try_with = |bytes: &[u8], left: &[BookId]| {
        std::fs::write(&copy, bytes).unwrap();
        let mut x = restored(&state, &copy);
        assert_eq!(x.me(), me);
        let ids: Vec<_> = x.books().unwrap().iter().map(|b| b.id).collect();
        assert_eq!(ids, left);
        for id in left {
            x.open_book(id).unwrap().chapter(0).unwrap();
        }
        let lost = 2 - left.len();
        assert_eq!(
            notes(&x),
            format!("{lost} of 2 books could not be restored. Everything else was.")
        );
        assert!(!data::new_books_dir(&state).exists());
        assert_eq!(data::books_dir(&state).exists(), !left.is_empty());
    };
    let mut flipped = whole.clone();
    flipped[end + 100] ^= 1;
    try_with(&flipped, &[b]);
    let mut swapped = whole.clone();
    swapped[end..end + RECORD].copy_from_slice(&whole[end + RECORD..end + 2 * RECORD]);
    try_with(&swapped, &[b]);
    try_with(&whole[..whole.len() - 1], &[a]);
    try_with(&whole[..end + 1], &[]);
    try_with(&whole[..end], &[]);

    // The identity itself is damaged: an error, and the state here stays.
    let before = std::fs::read(&state).unwrap();
    let mut longer = whole.clone();
    longer[BACKUP_HEAD - 1] = 0xff;
    let mut shorter = whole.clone();
    shorter[BACKUP_HEAD - 4] ^= 1;
    let mut old = whole.clone();
    old[0] = 1;
    let mut device = whole.clone();
    device[0] = 2;
    for bad in [
        &whole[..end - 1],
        &whole[..50],
        &[],
        &longer,
        &shorter,
        &old,
        &device,
    ] {
        std::fs::write(&copy, bad).unwrap();
        assert!(restore(&state, &copy, COPY.as_bytes()).is_err());
        assert_eq!(std::fs::read(&state).unwrap(), before);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn a_restore_that_broke_off_leaves_no_half() {
    let (mut e, dir) = offline("shelf-backup-crash");
    let (copy, state) = (dir.join("copy"), dir.join("other").join("state"));
    let id = add(&mut e, &book(1), &[]);
    e.backup(&copy, COPY, None).unwrap();
    let mut x = restored(&state, &copy);
    let (books, new) = (data::books_dir(&state), data::new_books_dir(&state));

    // After the state, before the folder took its place.
    std::fs::rename(&books, &new).unwrap();
    std::fs::create_dir(&books).unwrap();
    std::fs::write(books.join("index"), b"under another key").unwrap();
    again(&mut x);
    x.open_book(&id).unwrap().chapter(0).unwrap();
    assert!(!new.exists());

    // Before the state: the books here stay, the others go.
    for index in [Some(b"under another key"), None] {
        std::fs::create_dir(&new).unwrap();
        std::fs::write(new.join("left"), b"x").unwrap();
        if let Some(bytes) = index {
            std::fs::write(new.join("index"), bytes).unwrap();
        }
        again(&mut x);
        x.open_book(&id).unwrap().chapter(0).unwrap();
        assert!(!new.exists());
    }
    // A backup saved there would go; so would these with a wipe.
    std::fs::create_dir(&new).unwrap();
    assert!(data::reserved(&state, &new) && data::reserved(&state, &new.join("copy")));
    x.finish_wipe("");
    assert!(!new.exists() && !books.exists());

    // The state cannot be written: nothing is left of the books.
    let state = dir.join("third").join("state");
    std::fs::create_dir_all(state.join("in the way")).unwrap();
    assert!(restore(&state, &copy, COPY.as_bytes()).is_err());
    assert!(!data::new_books_dir(&state).exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Audit 2026-12-27: the state is in place, only its folder did not sync.
#[tokio::test]
async fn a_restore_that_landed_keeps_its_books() {
    let (mut e, dir) = offline("shelf-landed");
    let (copy, state) = (dir.join("copy"), dir.join("other").join("state"));
    let id = add(&mut e, &book(1), &[]);
    e.backup(&copy, COPY, None).unwrap();
    // Listed already, as after a first try: that write comes before.
    let bytes = std::fs::read(&copy).unwrap();
    data::remember_backup(&state, &copy, &bytes[..main_end(&bytes)]).unwrap();
    data::DIR_SYNC_FAILS.set(true);
    let x = restore(&state, &copy, COPY.as_bytes());
    data::DIR_SYNC_FAILS.set(false);
    let Ok(Unlocked::Open(mut x)) = x else {
        panic!("{:?}", x.err())
    };
    assert!(notes(&x).contains("did not confirm"), "{}", notes(&x));
    x.open_book(&id).unwrap().chapter(0).unwrap();
    drop(x);
    let Ok(Unlocked::Open(mut x)) = Engine::unlock(&state, COPY.as_bytes()) else {
        panic!("does not open")
    };
    assert!(x.books_on);
    x.open_book(&id).unwrap().chapter(0).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Audit 2026-12-27: a stray large file is not read into memory.
#[tokio::test]
async fn a_backup_is_read_up_to_a_limit() {
    let (mut e, dir) = offline("shelf-main-limit");
    let copy = dir.join("copy");
    let refused = |copy: &Path| {
        let e = read_main(copy).expect_err("read");
        assert!(e.contains("too large"), "{e}");
    };
    e.backup(&copy, COPY, None).unwrap();
    let file = std::fs::OpenOptions::new().write(true).open(&copy).unwrap();
    file.set_len(MAX_MAIN as u64).unwrap();
    assert_eq!(read_main(&copy).unwrap().0.len(), MAX_MAIN);
    file.set_len(MAX_MAIN as u64 + 1).unwrap();
    refused(&copy);

    // With books, by the length it names.
    add(&mut e, &book(1), &[]);
    e.backup(&copy, COPY, None).unwrap();
    let mut bytes = std::fs::read(&copy).unwrap();
    assert!(read_main(&copy).is_ok());
    let at = BACKUP_HEAD - 4;
    bytes[at..BACKUP_HEAD].copy_from_slice(&(MAX_MAIN as u32).to_le_bytes());
    std::fs::write(&copy, &bytes).unwrap();
    refused(&copy);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Rule 18: off is off in the engine too, not only a hidden button.
#[tokio::test]
async fn nothing_is_added_while_books_is_off() {
    let (mut e, dir) = crate::engine::tests::offline("shelf-off");
    assert!(e.begin_book().is_err());
    assert!(!data::books_dir(&e.path).exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn damaged_books_do_not_stop_a_backup() {
    let (mut e, dir) = offline("shelf-backup-local");
    let (copy, state) = (dir.join("copy"), dir.join("other").join("state"));
    let a = add(&mut e, &book(9), &[]);
    let b = add(&mut e, &book(1), &[]);
    std::fs::remove_file(book_file(&e, &a)).unwrap();
    e.backup(&copy, COPY, None).unwrap();
    assert_eq!(
        notes(&e),
        "Damaged, so not in this backup: 1 of 2 books. Your identity and contacts are in it."
    );
    let mut x = restored(&state, &copy);
    x.open_book(&b).unwrap().chapter(0).unwrap();
    assert_eq!(x.books().unwrap().len(), 1);

    std::fs::write(data::books_dir(&e.path).join("index"), b"noise").unwrap();
    again(&mut e);
    e.happened.clear();
    e.backup(&copy, COPY, None).unwrap();
    assert!(notes(&e).starts_with("Your books are not in this backup"));
    assert_eq!(restored(&state, &copy).me(), e.me());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn a_wipe_finds_a_backup_with_books() {
    let (mut e, dir) = offline("shelf-backup-wipe");
    let (copy, state) = (dir.join("copy"), dir.join("other").join("state"));
    let duress = "seven purple lanterns under water";
    add(&mut e, &book(1), &[]);
    e.backup(&copy, COPY, Some(duress)).unwrap();
    let whole = std::fs::read(&copy).unwrap();
    // Also when the identity in it is cut off.
    for bytes in [&whole[..], &whole[..main_end(&whole) - 1]] {
        std::fs::write(&copy, bytes).unwrap();
        assert!(matches!(
            restore(&state, &copy, duress.as_bytes()),
            Ok(Unlocked::Wiped)
        ));
        assert!(!copy.exists());
    }

    e.backup(&copy, COPY, None).unwrap();
    let late = dir.join("late");
    let writing = e.begin_backup(&late, COPY, None).unwrap();
    assert!(e.leave(true));
    assert!(!copy.exists());
    // Written all the while, it is not left behind.
    if let Ok(written) = writing.write() {
        assert!(e.finish_backup(written).is_err());
    }
    assert!(!late.exists());
    assert!(e.begin_backup(&late, COPY, None).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

fn wait(adding: &AddingBook) -> Result<WrittenBook, String> {
    for _ in 0..1000 {
        if let Some(done) = adding.finished() {
            return done;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("never finished")
}

#[tokio::test]
async fn a_book_is_added_on_a_thread_and_leaves_nothing_when_it_fails() {
    let (mut e, dir) = offline("shelf-adding");
    let text = crate::books::tests::fb2("<body><p>hello</p></body>");
    let read = {
        let text = text.clone();
        move || Ok(text.into_bytes().into())
    };
    let adding = AddingBook::start(e.begin_book().unwrap(), read, reencode);
    let written = wait(&adding).unwrap();
    e.add_book(written).unwrap();
    assert_eq!(e.books_here().len(), 1);
    // The list and one book.
    let whole = files(&e).len();
    type Read = fn() -> Result<Zeroizing<Vec<u8>>, String>;
    let bad: [Read; 3] = [
        || Err("no such file".into()),
        || Ok(b"plain".to_vec().into()),
        || panic!("a bug"),
    ];
    for (read, why) in bad.into_iter().zip(["no such file", CANNOT, CANNOT]) {
        let adding = AddingBook::start(e.begin_book().unwrap(), read, reencode);
        assert_eq!(wait(&adding).err().as_deref(), Some(why));
        assert_eq!(files(&e).len(), whole, "{why}");
    }
    // Dropped before it could read: the parser sees the stop.
    let (go, held) = mpsc::channel::<()>();
    let adding = AddingBook::start(
        e.begin_book().unwrap(),
        move || {
            let _ = held.recv();
            Ok(text.into_bytes().into())
        },
        reencode,
    );
    assert_eq!(files(&e).len(), whole + 1);
    drop(adding);
    drop(go);
    for _ in 0..1000 {
        if files(&e).len() == whole {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(files(&e).len(), whole);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// WCAG: 7 to 1 is its strictest level for text.
#[test]
fn the_reading_colours_have_contrast() {
    let light = |c: u32| {
        let part = |shift: u32| {
            let v = f64::from((c >> shift) & 0xff) / 255.0;
            match v <= 0.04045 {
                true => v / 12.92,
                false => ((v + 0.055) / 1.055).powf(2.4),
            }
        };
        0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0) + 0.05
    };
    let apart = |a: u32, b: u32| light(a).max(light(b)) / light(a).min(light(b));
    // The theme's own text is near white or near black.
    for (dark, text) in [(true, 0xe0e0e0), (false, 0x303030)] {
        assert!((0..4).all(|n| apart(BookColours::Theme.highlight(n, dark), text) >= 4.5));
    }
    let mut own = 0;
    for colours in BookColours::ALL {
        let Some((back, text)) = colours.pair() else {
            continue;
        };
        assert!(apart(back, text) >= 7.0, "{back:06x} {text:06x}");
        // 4.5: the ordinary level.
        let accent = colours.accent().unwrap();
        assert!(apart(back, accent) >= 4.5, "{back:06x} {accent:06x}");
        for n in 0..4 {
            let mark = colours.highlight(n, false);
            assert!(apart(mark, text) >= 4.5, "{mark:06x} {text:06x}");
            // Underlined, too.
            assert!(apart(mark, accent) >= 3.0, "{mark:06x} {accent:06x}");
        }
        own += 1;
    }
    assert_eq!(own, 3);
}

#[tokio::test]
async fn colours_are_kept_and_the_size_is_told() {
    let (mut e, dir) = offline("shelf-colours");
    assert_eq!(e.books_size(), Ok(0));
    let id = add(&mut e, &book(9), &[]);
    e.set_book_colours(BookColours::Sepia).unwrap();
    assert_eq!(e.book_size(), 18);
    e.set_book_size(24).unwrap();
    again(&mut e);
    assert_eq!(e.books().unwrap().len(), 1);
    assert_eq!(e.book_colours(), BookColours::Sepia);
    assert_eq!(e.book_size(), 24);
    let on_disk = std::fs::metadata(book_file(&e, &id)).unwrap().len();
    assert_eq!(e.books_size(), Ok(on_disk));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// ADR-102: from accepted contacts only, whole, and only a book.
#[tokio::test]
async fn a_received_book_is_told_from_other_documents() {
    let (mut e, dir) = offline("shelf-received");
    let text = crate::books::tests::fb2("<body><p>hello</p></body>");
    let file = |name: &str, bytes: &[u8]| {
        let size = bytes.len() as u32;
        let mut f = FileMsg::new(name, size, Some(bytes.to_vec()), None).unwrap();
        f.done = f.parts() as u16;
        let mut msg = Msg::default();
        msg.file = Some(f);
        msg
    };
    e.data.contacts.push(Contact {
        key: [7; 32],
        messages: vec![file("a.fb2", text.as_bytes()), file("a.fb2", b"no book")],
        ..Contact::default()
    });
    let i = e.index(&[7; 32]).unwrap();
    assert!(e.has_book(i, 0) && !e.has_book(i, 1) && !e.has_book(i, 2));
    e.data.contacts[i].messages[0].mine = true;
    assert!(!e.has_book(i, 0));
    e.data.contacts[i].messages[0].mine = false;
    e.data.contacts[i].blocked = true;
    assert!(!e.has_book(i, 0));
    e.data.contacts[i].blocked = false;
    e.data.contacts[i].messages[0].file.as_mut().unwrap().done = 0;
    assert!(!e.has_book(i, 0));
    std::fs::remove_dir_all(&dir).unwrap();
}

fn words(text: &str) -> Paragraph {
    Paragraph::Text {
        kind: Kind::Text,
        spans: vec![Span {
            text: text.into(),
            bold: false,
            italic: false,
            note: None,
        }],
    }
}

fn told(chapters: Vec<Vec<Paragraph>>) -> Book {
    let chapters = chapters.into_iter().map(|paragraphs| Chapter {
        title: String::new(),
        paragraphs,
    });
    Book {
        title: "Same".into(),
        author: "Ann".into(),
        chapters: chapters.collect(),
        ..Book::default()
    }
}

/// ADR-104: a page of the book is 1,800 characters, not bytes.
#[tokio::test]
async fn pages_of_the_book_follow_its_characters() {
    let (mut e, dir) = offline("shelf-pages");
    let b = told(vec![
        vec![words(&"ж".repeat(900)); 3],
        vec![Paragraph::Picture(None), words(&"b".repeat(5_000))],
    ]);
    let id = add(&mut e, &b, &[]);
    let mut r = e.open_book(&id).unwrap();
    assert_eq!(r.contents.chars, [2_700, 5_000]);
    assert_eq!(r.pages(), 5);
    let starts: Vec<_> = (0..=6).map(|n| r.page_start(n).unwrap()).collect();
    let at = |chapter, paragraph| Place { chapter, paragraph };
    let page = |place: Place, into| {
        let chapter = &b.chapters[place.chapter as usize];
        r.page_numbers(place.chapter, chapter, [(place.paragraph, into)])[0]
    };
    assert_eq!((page(at(0, 0), 0), page(at(0, 1), 900)), (1, 1));
    assert_eq!((page(at(0, 1), 901), page(at(0, 2), 0)), (2, 1));
    assert_eq!((page(at(1, 1), 900), page(at(1, 1), 901)), (2, 3));
    // The end of the book, and past it.
    assert_eq!((page(at(1, 1), 5_000), page(at(1, 9), 9_999)), (5, 5));
    let long = |into| (at(1, 1), into);
    let ends = [long(900), long(2_700), long(4_500), long(4_500)];
    assert_eq!(starts[..3], [(at(0, 0), 0), (at(0, 0), 0), (at(0, 2), 0)]);
    assert_eq!(starts[3..], ends);
    // A screen that begins there shows that page.
    for (n, (place, into)) in (1..=5).zip(&starts[1..]) {
        assert_eq!(page(*place, *into + 1), n);
    }
    // One that was added before has no count: it is made at each opening.
    r.contents.chars.clear();
    let json = serde_json::to_vec(&r.contents).unwrap();
    let old: Contents = serde_json::from_slice(&json).unwrap();
    assert!(old.chars.is_empty());
    let empty = add(&mut e, &told(vec![vec![Paragraph::Picture(None)]]), &[]);
    let mut r = e.open_book(&empty).unwrap();
    assert_eq!((r.pages(), r.page_start(1).unwrap()), (1, (at(0, 0), 0)));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_search_finds_words_in_any_case() {
    let (mut e, dir) = offline("shelf-search");
    let long = format!(
        "{}Ёлка\u{a0}НА холме, ёлка на {}",
        "ж ".repeat(50),
        "я".repeat(200)
    );
    let b = told(vec![
        vec![words("ёлка")],
        vec![Paragraph::EMPTY, words(&long)],
    ]);
    let id = add(&mut e, &b, &[]);
    let mut r = e.open_book(&id).unwrap();
    let go = AtomicBool::new(false);
    let found = r.search("  елКА   на ", &go).unwrap();
    let at: Vec<_> = found.iter().map(|f| (f.place, f.at, f.len)).collect();
    let place = Place {
        chapter: 1,
        paragraph: 1,
    };
    assert_eq!(at, [(place, 100, 7), (place, 115, 7)]);
    for f in &found {
        let around: Vec<char> = f.around.chars().collect();
        assert!(around.len() <= 127);
        let hit: String = around[f.begins as usize..][..7]
            .iter()
            .copied()
            .map(fold)
            .collect();
        assert_eq!(hit, "елка на");
    }
    assert_eq!(r.search("ёлка", &go).unwrap().len(), 3);
    for none in ["", " \n ", "нет такого", &"ж ".repeat(500)] {
        assert!(r.search(none, &go).unwrap().is_empty(), "{none}");
    }
    assert!(r.search("ёлка", &AtomicBool::new(true)).is_err());
    let many = add(&mut e, &told(vec![vec![words(&"ab ".repeat(2_000))]]), &[]);
    let mut r = e.open_book(&many).unwrap();
    assert_eq!(r.search("ab", &go).unwrap().len(), MAX_FOUND);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_note_opens_with_its_place_and_not_too_long() {
    let (mut e, dir) = offline("shelf-note");
    let mut b = told(vec![
        vec![words("a")],
        vec![words("1"), words("note"), Paragraph::EMPTY],
        vec![words(&"x".repeat(40 << 10)); 9],
    ]);
    b.notes = vec![Note(1, 0, 3), Note(2, 0, 9)];
    b.lang = "ru".into();
    let id = add(&mut e, &b, &[]);
    let mut r = e.open_book(&id).unwrap();
    let place = Place {
        chapter: 1,
        paragraph: 0,
    };
    assert_eq!(r.note(0).unwrap(), (place, vec![words("1"), words("note")]));
    assert_eq!(r.note(1).unwrap().1.len(), 1, "64 KiB, and no more");
    assert!(r.note(2).is_err());
    assert_eq!(r.lang(), "ru");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Pictures have no words: other ones must not pass for the same book.
#[tokio::test]
async fn a_copy_with_other_pictures_replaces_nothing() {
    let (mut e, dir) = offline("shelf-replace-pictures");
    let with = |first| {
        let (a, b) = (Paragraph::Picture(Some(1)), Paragraph::Picture(Some(0)));
        told(vec![vec![words("one"), first, a, b]])
    };
    let b = with(Paragraph::Picture(Some(0)));
    let old = add(&mut e, &b, &[Some(b"cat"), None]);
    let pictures: [&[Option<&[u8]>]; 3] = [
        &[Some(b"dog"), None],
        &[None, None],
        &[Some(b"cat"), Some(b"cat")],
    ];
    for other in pictures {
        let other = add(&mut e, &b, other);
        assert!(!e.replace_book(&old, &other).unwrap());
        assert_eq!(e.books_here().len(), 2);
        e.remove_book(&other).unwrap();
    }
    // An empty line where the other has a picture.
    let line = add(&mut e, &with(Paragraph::EMPTY), &[Some(b"cat"), None]);
    assert!(!e.replace_book(&old, &line).unwrap());
    let new = add(&mut e, &b, &[Some(b"cat"), None]);
    assert!(e.replace_book(&old, &new).unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

/// ADR-104: added again for its footnotes, a book keeps the reader's place.
#[tokio::test]
async fn a_book_added_again_replaces_the_old_copy() {
    let (mut e, dir) = offline("shelf-replace");
    let text = || told(vec![vec![words("one"), words("two")], vec![words("three")]]);
    let at = |chapter, paragraph| Place { chapter, paragraph };
    let old = add(&mut e, &text(), &[]);
    assert_eq!(e.book_twin(&old), None);
    e.set_place(&old, at(1, 0)).unwrap();
    e.switch_bookmark(&old, at(0, 1), "two").unwrap();

    // Another text under the same name: both stay as they are.
    let mut other = text();
    other.chapters[1].paragraphs[0] = words("throe");
    let other = add(&mut e, &other, &[]);
    assert_eq!(e.book_twin(&other), Some(old));
    assert!(!e.replace_book(&old, &other).unwrap());
    assert!(!e.replace_book(&old, &old).unwrap());
    assert_eq!(e.books_here().len(), 2);
    e.remove_book(&other).unwrap();

    let mut noted = text();
    noted.notes = vec![Note(1, 0, 1)];
    let Paragraph::Text { spans, .. } = &mut noted.chapters[0].paragraphs[0] else {
        unreachable!()
    };
    spans[0].note = Some(0);
    let new = add(&mut e, &noted, &[]);
    assert!(e.replace_book(&old, &new).unwrap());
    let [b] = e.books_here() else {
        panic!("one book")
    };
    assert_eq!((b.id, b.place), (new, at(1, 0)));
    assert_eq!(
        (b.bookmarks[0].place, &*b.bookmarks[0].words),
        (at(0, 1), "two")
    );
    assert_eq!(files(&e).len(), 2, "the list and one book");
    assert!(e.open_book(&new).unwrap().note(0).is_ok());
    let _ = std::fs::remove_dir_all(&dir);
}

/// ADR-104: the look of a page and the order of the list are kept.
#[tokio::test]
async fn the_list_has_the_order_asked_for() {
    let (mut e, state) = offline("shelf-order");
    let mut named = |title: &str, author: &str| {
        let mut b = book(1);
        (b.title, b.author) = (title.into(), author.into());
        add(&mut e, &b, &[])
    };
    let beta = named("beta", "");
    let alpha = named("Alpha", "Zoe");
    let gamma = named("\u{413}амма", "Ann");
    let order = |e: &Engine| -> Vec<_> { e.books_listed().iter().map(|b| b.id).collect() };
    assert_eq!(order(&e), [gamma, alpha, beta], "added last, first");
    // A clock set back does not matter.
    let ahead = sync::millis() + 1_000_000;
    e.shelf.as_mut().unwrap().books[1].opened = ahead;
    e.book_opened(&beta);
    assert_eq!(order(&e), [beta, alpha, gamma]);
    e.set_book_order(BookOrder::Title).unwrap();
    assert_eq!(order(&e), [alpha, beta, gamma]);
    e.set_book_order(BookOrder::Author).unwrap();
    assert_eq!(order(&e), [gamma, alpha, beta], "without an author, last");
    let style = BookStyle {
        spacing: BookStep::Large,
        justified: true,
        font: BookFont::Serif,
        ..BookStyle::default()
    };
    e.set_book_style(style).unwrap();
    again(&mut e);
    assert_eq!(e.books().unwrap().len(), 3);
    assert_eq!((e.book_style(), e.book_order()), (style, BookOrder::Author));
    assert_eq!(order(&e), [gamma, alpha, beta]);
    e.set_book_order(BookOrder::Recent).unwrap();
    assert_eq!(order(&e), [beta, alpha, gamma]);
    let _ = std::fs::remove_dir_all(state.parent().unwrap());
}
