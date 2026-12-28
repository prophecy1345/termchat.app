//! ADR-102: the Books section, from the setting to the last page.

use termchat_engine::engine::{BookColours, Place};

use super::small_tests::{SIZES, deck, draw, main, press};
use super::*;

const PASSWORD: &str = "other mellow canyon pebble drift";
const BIG: (u16, u16) = (80, 24);

fn fb2() -> String {
    let chapter = |n: usize| {
        let lines: String = (0..60)
            .map(|p| format!("<p>chapter {n} line {p} with some words to wrap on a small one</p>"))
            .collect();
        format!("<section><title><p>Part {n}</p></title>{lines}</section>")
    };
    format!(
        "<?xml version=\"1.0\"?><FictionBook><description><title-info><author>\
         <first-name>Ann</first-name></author><book-title>Long Way</book-title></title-info>\
         </description><body>{}{}<section><title><p>Last</p></title><p>the end</p></section></body></FictionBook>",
        chapter(1),
        chapter(2),
    )
}

fn char(app: &mut App, c: char) {
    press(app, KeyCode::Char(c));
}

fn switch(app: &mut App) {
    main(app).popup = Some(Popup::Settings { tab: 3, at: 7 });
    press(app, KeyCode::Enter);
}

fn added(app: &mut App) {
    for _ in 0..1000 {
        app.on_tick();
        if main(app).adding.is_none() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the book was never added");
}

/// Through the menu and the form, as a person does it.
fn add_from_disk(app: &mut App, path: &Path) {
    main(app).popup = Some(Popup::Menu(0));
    char(app, 'B');
    char(app, 'a');
    app.on_paste(&path.to_string_lossy());
    press(app, KeyCode::Enter);
    added(app);
}

fn reading(app: &mut App) -> &books::Reading {
    match &main(app).popup {
        Some(Popup::Book(r)) => r,
        _ => panic!("no open book"),
    }
}

/// The first line of the page with words.
fn top_line(shot: &str) -> String {
    let mut lines = shot.lines().filter(|l| l.contains(" line "));
    lines.next().unwrap_or_default().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn books_leave_no_trace_until_turned_on() {
    let (dir, mut app) = deck("books-off");
    let text = fb2().into_bytes();
    let m = main(&mut app);
    let bob = m.engine.index(&[7; 32]).unwrap();
    let mut file = data::FileMsg::new("a.fb2", text.len() as u32, Some(text), None).unwrap();
    file.done = file.parts() as u16;
    let mut msg = Msg::default();
    (msg.file, msg.id) = (Some(file), Some(9));
    m.engine.data.contacts[bob].messages.push(msg);
    m.select(bob);
    let show = |app: &mut App| {
        main(app).popup = None;
        main(app).picked = Some(1);
        let chat = draw(app, (120, 40)).all();
        main(app).popup = Some(Popup::Menu(0));
        let menu = draw(app, (120, 90)).all();
        main(app).popup = Some(pager(Doc::Keys));
        let keys = draw(app, (120, 120)).all();
        [chat, menu, keys].map(|s| s.contains("Books") || s.contains("books"))
    };
    assert_eq!(show(&mut app), [false; 3]);
    main(&mut app).popup = None;
    char(&mut app, 'B');
    assert!(main(&mut app).adding.is_none());

    switch(&mut app);
    let path = settings::path(&main(&mut app).path);
    assert!(app.settings.books && Settings::load(&path).books);
    assert_eq!(show(&mut app), [true; 3]);
    // The document goes to Books on a press, and stays in the chat.
    main(&mut app).popup = None;
    app.settings.vim_keys = true;
    char(&mut app, 'B');
    app.settings.vim_keys = false;
    added(&mut app);
    let m = main(&mut app);
    assert_eq!(m.engine.books_here()[0].title, "Long Way");
    assert!(m.status.contains("Long Way"), "{}", m.status);
    let bob = m.engine.index(&[7; 32]).unwrap();
    assert!(m.engine.has_book(bob, 1));

    // Off with a book here: a question first. Kept, it comes back.
    switch(&mut app);
    assert!(matches!(main(&mut app).popup, Some(Popup::BooksOff)));
    char(&mut app, 'k');
    assert!(!app.settings.books && !Settings::load(&path).books);
    assert_eq!(show(&mut app), [false; 3]);
    switch(&mut app);
    assert_eq!(main(&mut app).engine.books_here().len(), 1);
    // Asked too when the list cannot be read: files may be there.
    let state = main(&mut app).path.clone();
    std::fs::write(data::books_dir(&state).join("index"), b"broken").unwrap();
    let Ok(Unlocked::Open(engine)) = Engine::unlock(&state, b"correct horse battery staple violin")
    else {
        panic!("does not open")
    };
    app.screen = Screen::Main(Main::new(engine, &state));
    assert!(matches!(main(&mut app).books_window(), Popup::Notice(_)));
    switch(&mut app);
    char(&mut app, 'e');
    assert!(!app.settings.books);
    assert_eq!(main(&mut app).engine.books().unwrap().len(), 0);
    // With none, no question.
    switch(&mut app);
    assert!(app.settings.books);
    switch(&mut app);
    assert!(!app.settings.books);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_book_is_added_read_and_opens_where_it_was_left() {
    let (dir, mut app) = deck("books-read");
    let path = dir.join("long.fb2");
    std::fs::write(&path, fb2()).unwrap();
    switch(&mut app);
    add_from_disk(&mut app, &dir.join("none.fb2"));
    assert!(matches!(main(&mut app).popup, Some(Popup::Notice(_))));
    add_from_disk(&mut app, &path);
    assert!(path.exists(), "the original stays");
    let shot = draw(&app, BIG).all();
    assert!(
        shot.contains("Long Way — Ann") && shot.contains("Its file stays where it was"),
        "{shot}"
    );
    press(&mut app, KeyCode::Enter);
    let shot = draw(&app, BIG).all();
    assert!(
        shot.contains("Long Way · 1/3 · 0%") && shot.contains("chapter 1 line 0"),
        "{shot}"
    );

    // Every line is met on the way to the end, on each screen size.
    for size in SIZES.into_iter().chain([BIG]) {
        char(&mut app, 't');
        press(&mut app, KeyCode::PageUp);
        press(&mut app, KeyCode::Enter);
        let mut seen = String::new();
        for _ in 0..500 {
            seen += &draw(&app, size).all();
            press(&mut app, KeyCode::PageDown);
        }
        for n in [1, 2] {
            for p in 0..60 {
                let line = format!("chapter {n} line {p} ");
                assert!(seen.contains(&line), "{line} at {size:?}");
            }
        }
        assert!(seen.contains("the end"));
        assert!(draw(&app, BIG).all().contains("3/3 · 100%"));
        assert_eq!(reading(&mut app).at, 2);
    }
    // Back over the start of a chapter: the end of the one before.
    press(&mut app, KeyCode::Up);
    let shot = draw(&app, BIG).all();
    assert!(shot.contains("chapter 2 line 59"), "{shot}");

    // A bookmark, listed and found again.
    char(&mut app, 't');
    press(&mut app, KeyCode::PageUp);
    press(&mut app, KeyCode::Enter);
    draw(&app, BIG);
    for _ in 0..3 {
        press(&mut app, KeyCode::PageDown);
        draw(&app, BIG);
    }
    char(&mut app, 'b');
    let shot = draw(&app, BIG).all();
    assert!(shot.contains("b unmark"), "{shot}");
    let page = top_line(&shot);
    press(&mut app, KeyCode::Right);
    char(&mut app, 'm');
    let shot = draw(&app, BIG).all();
    assert!(shot.contains("1: chapter 1 line"), "{shot}");
    press(&mut app, KeyCode::Enter);
    let shot = draw(&app, BIG).all();
    assert_eq!(top_line(&shot), page);
    assert!(shot.contains("b unmark"), "{shot}");
    char(&mut app, 'c');
    assert_eq!(main(&mut app).engine.book_colours(), BookColours::Paper);
    draw(&app, BIG);

    // Another width keeps the paragraph; the lock closes the book.
    draw(&app, SIZES[1]);
    draw(&app, BIG);
    let shot = draw(&app, BIG).all();
    assert_eq!(top_line(&shot), page);
    let state = main(&mut app).path.clone();
    app.lock();
    assert!(matches!(app.screen, Screen::Unlock(_)));
    let Ok(Unlocked::Open(engine)) = Engine::unlock(&state, b"correct horse battery staple violin")
    else {
        panic!("does not open")
    };
    app.screen = Screen::Main(Main::new(engine, &state));
    main(&mut app).popup = Some(Popup::Menu(0));
    char(&mut app, 'B');
    press(&mut app, KeyCode::Enter);
    let shot = draw(&app, BIG).all();
    assert_eq!(top_line(&shot), page);

    // A notice over the book does not lose the place either.
    press(&mut app, KeyCode::PageDown);
    draw(&app, BIG);
    let place = main(&mut app).engine.books_here()[0].place;
    let note = Happened::Notice("hello".into());
    main(&mut app).engine.happened.push(note);
    app.on_tick();
    assert!(main(&mut app).engine.books_here()[0].place > place);

    // Gone from the list and the disk after a yes.
    main(&mut app).popup = Some(Popup::Books(0));
    char(&mut app, 'd');
    char(&mut app, 'y');
    assert!(main(&mut app).engine.books_here().is_empty());
    assert!(draw(&app, BIG).all().contains("No books yet"));
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_backup_tells_its_size_and_brings_the_section_back() {
    let (dir, mut app) = deck("books-backup");
    let path = dir.join("long.fb2");
    std::fs::write(&path, fb2()).unwrap();
    main(&mut app).popup = Some(main(&mut app).backup_form());
    assert!(!draw(&app, BIG).all().contains("books"));
    switch(&mut app);
    add_from_disk(&mut app, &path);
    main(&mut app).popup = Some(main(&mut app).backup_form());
    assert!(draw(&app, BIG).all().contains("With your books"));
    let copy = dir.join("copy");
    main(&mut app).engine.backup(&copy, PASSWORD, None).unwrap();

    let mut fresh = App::new(dir.join("fresh"));
    let mut form = Form::new(Kind::Restore);
    form.fields[0] = copy.to_string_lossy().as_ref().into();
    form.fields[1] = PASSWORD.into();
    form.field = 1;
    fresh.screen = Screen::Setup(form);
    press(&mut fresh, KeyCode::Enter);
    assert!(fresh.settings.books);
    assert!(main(&mut fresh).menu().iter().any(|(k, _)| *k == 'B'));
    let _ = std::fs::remove_dir_all(dir);
}

/// Audit 2026-12-27: the chat under an open book was marked as read, and the
/// contact was told so (ADR-041).
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_under_an_open_book_is_not_read() {
    let (dir, mut app) = deck("books-unread");
    let path = dir.join("long.fb2");
    std::fs::write(&path, fb2()).unwrap();
    switch(&mut app);
    add_from_disk(&mut app, &path);
    let m = main(&mut app);
    let bob = m.engine.index(&[7; 32]).unwrap();
    m.select(bob);
    m.popup = Some(Popup::Books(0));
    press(&mut app, KeyCode::Enter);
    draw(&app, BIG);
    reading(&mut app);
    main(&mut app).engine.data.contacts[bob].unread = 1;
    app.on_tick();
    let m = main(&mut app);
    assert_eq!(m.engine.open, None);
    assert_eq!(m.engine.data.contacts[bob].unread, 1);

    // Closed, the chat is on screen again.
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Esc);
    app.on_tick();
    let m = main(&mut app);
    assert_eq!(m.engine.open, Some([7; 32]));
    assert_eq!(m.engine.data.contacts[bob].unread, 0);

    // The same over a group.
    let g = m.engine.create_group("trip").unwrap();
    m.select(m.engine.data.people() + g);
    app.on_tick();
    assert!(main(&mut app).engine.open_group.is_some());
    main(&mut app).popup = Some(Popup::Books(0));
    press(&mut app, KeyCode::Enter);
    app.on_tick();
    assert!(main(&mut app).engine.open_group.is_none());
    let _ = std::fs::remove_dir_all(dir);
}

/// Audit 2026-12-27: "the last page" was saved as paragraph 4294967295.
#[tokio::test(flavor = "multi_thread")]
async fn the_place_saved_is_always_in_the_chapter() {
    let (dir, mut app) = deck("books-last-page");
    let path = dir.join("long.fb2");
    std::fs::write(&path, fb2()).unwrap();
    switch(&mut app);
    add_from_disk(&mut app, &path);
    press(&mut app, KeyCode::Enter);
    draw(&app, BIG);
    press(&mut app, KeyCode::Right);
    draw(&app, BIG);
    press(&mut app, KeyCode::Up);
    // Not drawn yet: a crash here keeps this.
    let paragraphs = reading(&mut app).chapter.paragraphs.len() as u32;
    let place = main(&mut app).engine.books_here()[0].place;
    assert_eq!((place.chapter, place.paragraph), (0, paragraphs - 1));
    assert!(draw(&app, BIG).all().contains("chapter 1 line 59"));
    let _ = std::fs::remove_dir_all(dir);
}

async fn relay() -> String {
    use termchat_relay::{Config, Limits, serve};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", listener.local_addr().unwrap());
    let config = Config {
        trust_proxy: false,
        trusted_proxies: Vec::new(),
        db: None,
        reports: None,
        limits: Limits::default(),
    };
    tokio::spawn(serve(listener, None, config));
    url
}

/// Runs the app and the engine of the other device until `done`.
async fn run_both(
    app: &mut App,
    other: &mut Engine,
    what: &str,
    mut done: impl FnMut(&mut App, &mut Engine) -> bool,
) {
    let end = Instant::now() + Duration::from_secs(40);
    while !done(app, other) {
        assert!(Instant::now() < end, "timed out: {what}");
        while let Ok(ev) = main(app).engine.events.try_recv() {
            main(app).on_relay(ev);
        }
        while let Ok(ev) = other.events.try_recv() {
            other.on_relay(ev);
        }
        app.on_tick();
        other.tick();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn add_to(e: &mut Engine) -> engine::BookId {
    let stop = std::sync::atomic::AtomicBool::new(false);
    let parsed = termchat_engine::books::read(fb2().as_bytes(), &stop).unwrap();
    let written = e.begin_book().unwrap().finish(&parsed.book).unwrap();
    e.add_book(written).unwrap()
}

/// ADR-103, the owner's story: read there, go on here, and back.
#[tokio::test(flavor = "multi_thread")]
async fn a_book_from_another_device_is_got_read_and_removed() {
    let (dir, mut app) = deck("books-sync");
    let url = relay().await;
    let homes = ["here", "there"].map(|n| dir.join(n));
    let [here, mut there] = homes.each_ref().map(|home| {
        std::fs::create_dir_all(home).unwrap();
        let setup = termchat_engine::Setup {
            relay_url: &url,
            onion_url: None,
            tor: false,
            nickname: "ann",
            password: "correct horse battery staple violin",
        };
        Engine::setup(&home.join("state"), &setup).unwrap()
    });
    app.screen = Screen::Main(Main::new(here, &homes[0].join("state")));
    switch(&mut app);
    main(&mut app).popup = Some(main(&mut app).books_window());
    assert!(!draw(&app, BIG).all().contains("ync"));
    char(&mut app, 's');
    assert!(!main(&mut app).engine.books_sync());

    main(&mut app).popup = None;
    let ready = |_: &mut App, e: &mut Engine| e.link_code().is_ok();
    run_both(&mut app, &mut there, "a code", ready).await;
    let code = there.link_code().unwrap();
    let at = main(&mut app).engine.add_device(&code).unwrap();
    let pending = |_: &mut App, e: &mut Engine| e.pending_link().is_some();
    run_both(&mut app, &mut there, "a link", pending).await;
    let back = there.pending_link().unwrap();
    there.confirm_link(back);
    main(&mut app).engine.confirm_link(at);
    let linked = |_: &mut App, e: &mut Engine| e.data.devices.is_some();
    run_both(&mut app, &mut there, "linked", linked).await;

    there.books_on = true;
    there.set_books_sync(true).unwrap();
    let id = add_to(&mut there);
    let far = Place {
        chapter: 1,
        paragraph: 20,
    };
    there.set_place(&id, far).unwrap();
    there.share_places();
    main(&mut app).popup = Some(Popup::Books(0));
    assert!(draw(&app, BIG).all().contains("Sync with my devices: off"));
    char(&mut app, 's');
    run_both(&mut app, &mut there, "the list", |app, _| {
        main(app).books_listed().count() == 1
    })
    .await;
    let shot = draw(&app, BIG).all();
    assert!(shot.contains("Long Way") && shot.contains("1 MiB, on another device"));
    assert!(shot.contains("get"), "{shot}");
    assert!(
        matches!(main(&mut app).backup_form(), Popup::Form(f) if f.note.contains("not in the backup: 1."))
    );

    // Stopped and got again.
    press(&mut app, KeyCode::Enter);
    assert!(draw(&app, BIG).all().contains("Getting a book"));
    char(&mut app, 'x');
    assert!(main(&mut app).engine.getting_book().is_none());
    press(&mut app, KeyCode::Enter);
    run_both(&mut app, &mut there, "the book", |app, _| {
        !main(app).engine.books_here().is_empty()
    })
    .await;

    // It opens where the other device stopped. Read there again, it stays
    // where it is here and says so; closed unmoved, it takes nothing back.
    press(&mut app, KeyCode::Enter);
    draw(&app, BIG);
    assert_eq!(reading(&mut app).at, 1);
    let further = Place {
        chapter: 1,
        paragraph: 40,
    };
    there.set_place(&id, further).unwrap();
    there.share_places();
    run_both(&mut app, &mut there, "a new place", |app, _| {
        reading(app).follow.away.is_some()
    })
    .await;
    let shot = draw(&app, BIG).all();
    assert!(shot.contains("You read on another device"), "{shot}");
    assert!(shot.contains("chapter 2 line 19"), "{shot}");
    press(&mut app, KeyCode::Esc);
    assert_eq!(main(&mut app).engine.books_here()[0].place, further);
    press(&mut app, KeyCode::Enter);
    draw(&app, BIG);
    there.set_place(&id, far).unwrap();
    there.share_places();
    run_both(&mut app, &mut there, "the place before", |app, _| {
        reading(app).follow.away.is_some()
    })
    .await;
    char(&mut app, 'g');
    let shot = draw(&app, BIG).all();
    assert!(shot.contains("chapter 2 line 19"), "{shot}");
    assert!(!shot.contains("another device"), "{shot}");

    // Moved here and left alone, the place goes there without closing.
    press(&mut app, KeyCode::Right);
    draw(&app, BIG);
    press(&mut app, KeyCode::Left);
    draw(&app, BIG);
    press(&mut app, KeyCode::PageDown);
    draw(&app, BIG);
    run_both(&mut app, &mut there, "our place", |_, e| {
        let place = e.books_here()[0].place;
        place.chapter == 1 && (1..20).contains(&place.paragraph)
    })
    .await;

    // Removed there while it is open here.
    there.remove_book_everywhere(&id).unwrap();
    run_both(&mut app, &mut there, "a removal", |app, _| {
        matches!(main(app).popup, Some(Popup::Books(_)))
    })
    .await;
    assert!(main(&mut app).status.contains("removed on your other"));

    // And from here: off this device first, then everywhere.
    let id = add_to(&mut there);
    let listed = |app: &mut App, _: &mut Engine| main(app).books_listed().count() == 1;
    run_both(&mut app, &mut there, "the second book", listed).await;
    press(&mut app, KeyCode::Enter);
    run_both(&mut app, &mut there, "it is here", |app, _| {
        !main(app).engine.books_here().is_empty()
    })
    .await;
    char(&mut app, 'd');
    assert!(draw(&app, BIG).all().contains("this device and stays on"));
    char(&mut app, 'y');
    assert_eq!(main(&mut app).engine.books_elsewhere().len(), 1);
    char(&mut app, 'd');
    assert!(draw(&app, BIG).all().contains("ALL your devices"));
    press(&mut app, KeyCode::Esc);
    assert_eq!(main(&mut app).books_listed().count(), 1);
    char(&mut app, 'd');
    char(&mut app, 'y');
    assert_eq!(main(&mut app).books_listed().count(), 0);
    run_both(&mut app, &mut there, "gone there", |_, e| {
        !e.books_here().iter().any(|b| b.id == id)
    })
    .await;

    // Books goes off with none here: the sync does, too.
    switch(&mut app);
    assert!(!app.settings.books && !main(&mut app).engine.books_sync());
    let _ = std::fs::remove_dir_all(dir);
}
