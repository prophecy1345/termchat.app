//! ADR-106: the windows, and what counts as a sign of life.

use super::silence::Silence;
use super::small_tests::{SIZES, draw, main, press};
use super::*;
use termchat_engine::engine::silence::SILENCE_NOTICE;

/// Contacts that can be written to.
fn deck(name: &str) -> (PathBuf, App) {
    let (dir, mut app) = super::small_tests::deck(name);
    for c in &mut main(&mut app).engine.data.contacts {
        c.theirs = Some(data::Addr {
            relay_url: "ws://127.0.0.1:9/".into(),
            onion_url: None,
            send_id: [1; 16],
        });
    }
    (dir, app)
}

fn silence(app: &mut App) -> Option<&Silence> {
    match &main(app).popup {
        Some(Popup::Silence(s)) => Some(s),
        _ => None,
    }
}

fn open(app: &mut App) {
    let settings = app.settings.clone();
    let m = main(app);
    let at = m.settings_rows(&settings, 3).len() - 1;
    m.popup = Some(Popup::Settings { tab: 3, at });
    press(app, KeyCode::Enter);
}

/// From the settings row to "on", by keys, and off again.
#[tokio::test(flavor = "multi_thread")]
async fn it_is_set_up_by_keys_where_the_app_does_not_lock() {
    let (dir, mut app) = deck("silence");
    open(&mut app);
    let shot = draw(&app, (100, 30)).all();
    assert!(shot.contains("A locked app sends nothing"), "{shot}");
    press(&mut app, KeyCode::Enter);
    app.settings.lock_minutes = 0;
    open(&mut app);
    // Nobody chosen: not further.
    press(&mut app, KeyCode::Enter);
    assert!(matches!(silence(&mut app), Some(Silence::To(p, _)) if !p.error.is_empty()));
    if let Some(Popup::Silence(Silence::To(plan, _))) = &mut main(&mut app).popup {
        plan.to = vec![[9; 32]; 5];
    }
    press(&mut app, KeyCode::Char(' '));
    assert!(matches!(silence(&mut app), Some(Silence::To(p, _)) if p.to.len() == 5));
    if let Some(Popup::Silence(Silence::To(plan, _))) = &mut main(&mut app).popup {
        plan.to.clear();
    }
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Char(' '));
    let i = main(&mut app).silence_people()[1];
    let key = main(&mut app).engine.data.contacts[i].key;
    press(&mut app, KeyCode::Enter);
    app.on_paste("Call my sister.");
    press(&mut app, KeyCode::Tab);
    press(&mut app, KeyCode::Enter);
    assert!(main(&mut app).engine.silence().is_none(), "asked first");
    for size in SIZES {
        app.hits.take();
        let shot = draw(&app, size).all();
        assert!(
            shot.contains("not an emergency") && shot.contains("y turn on"),
            "{shot}"
        );
    }
    let shot = draw(&app, (100, 40)).all();
    assert!(
        shot.contains("After 14 days") && shot.contains("│ Call my sister. "),
        "{shot}"
    );
    press(&mut app, KeyCode::Char('y'));
    let plan = main(&mut app).engine.silence_plan().unwrap();
    assert_eq!((&plan.to[..], plan.days), (&[key][..], 14));
    assert_eq!(plan.text, "Call my sister.");
    let shot = draw(&app, (100, 40)).all();
    assert!(
        shot.contains("Last sign of you") && shot.contains("o turn off"),
        "{shot}"
    );
    assert!(SILENCE_NOTICE.contains("online"));

    // The lock asks before it takes the message with it.
    main(&mut app).popup = Some(Popup::Settings { tab: 4, at: 7 });
    press(&mut app, KeyCode::Enter);
    assert!(matches!(silence(&mut app), Some(Silence::Lock)));
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.settings.lock_minutes, 0);

    open(&mut app);
    press(&mut app, KeyCode::Char('o'));
    assert!(main(&mut app).engine.silence().is_none());
    let _ = std::fs::remove_dir_all(dir);
}

/// A key and a click are signs of life, a mouse that only moves is none. The
/// warning shows in the open app and rings in a locked one.
#[tokio::test(flavor = "multi_thread")]
async fn the_warning_stands_until_a_person_comes() {
    let (dir, mut app) = deck("silence-warn");
    app.settings.lock_minutes = 0;
    let i = main(&mut app).silence_people()[0];
    main(&mut app).engine.keep_silence(&[i], "", 7).unwrap();
    app.on_tick();
    assert!(app.silence_rang.is_none());

    let late = |app: &mut App| {
        main(app).engine.data.silence.used = engine::now() - 8 * 86_400;
        app.on_tick();
        app.on_tick();
    };
    let mouse = |kind| MouseEvent {
        kind,
        column: 0,
        row: 0,
        modifiers: KeyModifiers::NONE,
    };
    late(&mut app);
    assert!(app.silence_rang.is_some() && draw(&app, (80, 24)).all().contains("Press any key"));
    app.on_mouse(mouse(MouseEventKind::Moved));
    app.on_tick();
    assert!(main(&mut app).engine.silence().unwrap().warning);
    app.on_mouse(mouse(MouseEventKind::ScrollDown));
    app.on_tick();
    app.on_tick();
    assert!(app.silence_rang.is_none() && main(&mut app).status.is_empty());

    late(&mut app);
    press(&mut app, KeyCode::Down);
    app.on_tick();
    assert!(!main(&mut app).engine.silence().unwrap().warning);
    // A key that is held down goes on by itself.
    late(&mut app);
    press(&mut app, KeyCode::Down);
    app.on_tick();
    assert!(main(&mut app).engine.silence().unwrap().warning);
    press(&mut app, KeyCode::Up);
    app.on_tick();
    assert!(!main(&mut app).engine.silence().unwrap().warning);

    app.lock();
    app.on_tick();
    assert!(app.silence_rang.is_none() && app.silence_due.is_some());
    app.silence_due = Some(engine::now() - 1);
    app.on_tick();
    assert!(app.silence_rang.is_some());
    let _ = std::fs::remove_dir_all(dir);
}

/// What went out shows once by itself; "I am back" goes only by hand.
#[tokio::test(flavor = "multi_thread")]
async fn who_got_it_shows_once() {
    let (dir, mut app) = deck("silence-sent");
    let i = main(&mut app).silence_people()[0];
    let m = main(&mut app);
    let key = m.engine.data.contacts[i].key;
    let before = m.engine.data.contacts[i].messages.len();
    m.engine.data.silence.sent = vec![(key, engine::now() - 60)];
    app.on_tick();
    assert!(matches!(silence(&mut app), Some(Silence::Show)));
    let shot = draw(&app, (100, 30)).all();
    assert!(
        shot.contains("you were silent") && shot.contains("b I am back"),
        "{shot}"
    );
    press(&mut app, KeyCode::Esc);
    app.on_tick();
    assert!(main(&mut app).popup.is_none());
    open(&mut app);
    press(&mut app, KeyCode::Char('b'));
    let m = main(&mut app);
    let i = m.engine.index(&key).unwrap();
    assert_eq!(m.engine.data.contacts[i].messages.len(), before + 1);
    assert!(m.engine.silence_sent().is_empty());
    // Off on another device while the window is open.
    m.popup = Some(Popup::Silence(Silence::Show));
    app.on_tick();
    assert!(main(&mut app).popup.is_none());
    let _ = std::fs::remove_dir_all(dir);
}
