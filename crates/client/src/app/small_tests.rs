//! PLAN H9: every window works on the small screens of cyberdecks.

use super::tests::vim_main;
use super::*;
use ratatui::{Terminal, backend::TestBackend, layout::Rect};

const SIZES: [(u16, u16); 3] = [(40, 12), (32, 10), (53, 15)];

struct Shot {
    rows: Vec<Vec<String>>,
    hits: Hits,
}

impl Shot {
    fn text(&self, r: Rect) -> String {
        self.rows[usize::from(r.y)][usize::from(r.x)..usize::from(r.right())].concat()
    }
    fn all(&self) -> String {
        let rows: Vec<_> = self.rows.iter().map(|r| r.concat()).collect();
        rows.join("\n")
    }
    /// What the window's clickable spots do, and what is written there.
    fn spots(&self) -> Vec<(KeyEvent, String)> {
        let Some(w) = self.hits.window else {
            return Vec::new();
        };
        let keys = self.hits.keys.iter();
        keys.filter(|(r, _)| r.area() > 0 && w.contains(r.as_position()))
            .map(|(r, k)| {
                let first = Rect { height: 1, ..*r };
                (*k, self.text(first).trim().chars().take(8).collect())
            })
            .collect()
    }
}

fn draw(app: &App, (w, h): (u16, u16)) -> Shot {
    let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
    terminal.draw(|f| crate::ui::render(f, app)).unwrap();
    let buffer = terminal.backend().buffer();
    let rows = (0..h)
        .map(|y| {
            (0..w)
                .map(|x| buffer[(x, y)].symbol().to_string())
                .collect()
        })
        .collect();
    let hits = app.hits.borrow().clone();
    Shot { rows, hits }
}

fn press(app: &mut App, code: KeyCode) {
    app.on_key(KeyEvent::from(code));
}

fn deck(name: &str) -> (PathBuf, App) {
    let (dir, mut main) = vim_main(name);
    for (key, name) in [(7, "bob"), (8, "carol")] {
        let mut msg = data::Msg::default();
        msg.text = "meet me at the workshop at six, bring the soldering iron".into();
        msg.id = Some(5);
        main.engine.data.contacts.push(Contact {
            key: [key; 32],
            petname: Some(name.into()),
            messages: vec![msg],
            ..Contact::default()
        });
    }
    main.engine.create_group("deck builders").unwrap();
    let mut app = App::new(dir.join("none"));
    app.screen = Screen::Main(main);
    (dir, app)
}

fn main(app: &mut App) -> &mut Main {
    match &mut app.screen {
        Screen::Main(m) => m,
        _ => panic!("not main"),
    }
}

/// Scrolled from top to bottom, a small screen offers every button and row a
/// large one does, each where it is drawn.
#[tokio::test(flavor = "multi_thread")]
async fn every_window_works_on_a_small_screen() {
    let (dir, mut app) = deck("small");
    let long = "one two three four five six seven eight nine ten ".repeat(12);
    let me = main(&mut app).engine.me();
    let group = main(&mut app).engine.data.people();
    let bob = main(&mut app).engine.index(&[7; 32]).unwrap();
    let input = Input::default;
    let mut windows = vec![
        (bob, Popup::Notice(long.clone())),
        (bob, Popup::Commands),
        (bob, Popup::Menu(0)),
        (group, Popup::Menu(0)),
        (bob, Popup::Actions(0)),
        (bob, Popup::Add(input())),
        (
            bob,
            Popup::Invite {
                text: "termchat:".to_string() + &"a".repeat(400),
                kind: Share::Once,
            },
        ),
        (bob, Popup::Nearby),
        (bob, Popup::Lora(input(), "no such place".into())),
        (bob, Popup::Verify),
        (bob, Popup::VerifyCode),
        (bob, Popup::Delete),
        (bob, Popup::Report(long.clone())),
        (bob, Popup::Moved(long, vec!["/tmp/x".into()])),
        (group, Popup::Members(0)),
        (group, Popup::Channels(0)),
        (group, Popup::NewPoll(PollForm::default())),
        (group, Popup::NewEvent(EventForm::default())),
        (group, Popup::MuteMember(me)),
        (
            bob,
            Popup::Emoji {
                filter: input(),
                at: 0,
            },
        ),
        (bob, Popup::Search(Input::from("meet"))),
        (bob, Popup::Devices(0)),
        (
            bob,
            Popup::SetStatus {
                text: input(),
                dnd: false,
                end: 0,
            },
        ),
        (
            bob,
            Popup::Bridges {
                lines: vec![],
                input: input(),
                error: String::new(),
            },
        ),
        (bob, Popup::Form(Form::new(Kind::Wipe))),
        (bob, Popup::Form(Form::new(Kind::Backup))),
    ];
    windows.extend((0..TABS.len()).map(|tab| (bob, Popup::Settings { tab, at: 0 })));
    for (row, popup) in windows {
        main(&mut app).select(row);
        main(&mut app).popup = Some(popup);
        app.hits.take();
        let large = draw(&app, (120, 90));
        let name = large.hits.window_title.clone();
        assert!(!large.hits.window_overflow, "{name}");
        for size in SIZES {
            app.hits.take();
            let mut seen = Vec::new();
            // From the top down.
            draw(&app, size);
            app.hits.get_mut().window_scroll = -1000;
            loop {
                let shot = draw(&app, size);
                seen.extend(shot.spots());
                app.hits.get_mut().window_scroll += 1;
                if draw(&app, size).hits.window_scroll == shot.hits.window_scroll {
                    break;
                }
            }
            for spot in large.spots() {
                assert!(
                    seen.contains(&spot),
                    "{name} at {size:?}: {spot:?} not in {seen:?}"
                );
            }
        }
        for size in [(1, 1), (3, 2), (5, 5), (12, 4), (20, 7)] {
            draw(&app, size);
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// The chosen row and the field being typed in stay in view; PgUp and PgDn
/// look around without closing the window.
#[tokio::test(flavor = "multi_thread")]
async fn a_small_window_follows_the_cursor() {
    let (dir, mut app) = deck("cursor");
    let size = SIZES[0];
    main(&mut app).popup = Some(Popup::Menu(0));
    let items = main(&mut app).menu();
    for (_, label) in &items {
        let shot = draw(&app, size).all();
        assert!(shot.contains(label.trim()), "{label}: {shot}");
        press(&mut app, KeyCode::Down);
    }

    let why = (0..40).map(|n| format!("line {n}\n")).collect::<String>();
    main(&mut app).popup = Some(Popup::Moved(why, Vec::new()));
    assert!(draw(&app, size).all().contains("PgDn"));
    for _ in 0..40 {
        press(&mut app, KeyCode::Down);
        draw(&app, size);
    }
    let shot = draw(&app, size).all();
    assert!(
        shot.contains("line 39") && shot.contains("y wipe"),
        "{shot}"
    );
    assert!(main(&mut app).popup.is_some());

    let mut form = Form::new(Kind::Setup);
    form.error = "wrong".into();
    app.screen = Screen::Setup(form);
    for (label, _) in Kind::Setup.labels() {
        let shot = draw(&app, size).all();
        let word = label.split(' ').next().unwrap_or_default();
        assert!(shot.contains(word), "{label}: {shot}");
        assert!(shot.contains("wrong"), "{label}: {shot}");
        if label.contains("assword") {
            app.on_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL));
            let shot = draw(&app, size).all();
            assert!(
                shot.contains("Generated:") && shot.contains("down)"),
                "{shot}"
            );
        }
        press(&mut app, KeyCode::PageUp);
        assert!(app.hits.borrow().window_scroll < 0);
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.hits.borrow().window_scroll, 0);
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// ADR-094: nearby asks before it turns on, goes off at once, is kept for the
/// next start, and never takes the place of the wipe.
#[tokio::test(flavor = "multi_thread")]
async fn nearby_asks_before_it_turns_on() {
    let (dir, mut app) = deck("nearby");
    let label = |app: &mut App, at: usize| {
        let s = app.settings.clone();
        main(app).settings_rows(&s, 3)[at].0.clone()
    };
    assert!(label(&mut app, 8).starts_with("nearby"));
    assert!(label(&mut app, 9).starts_with("LoRa radio"));
    assert!(label(&mut app, 10).starts_with("wipe"));
    let choose = |app: &mut App, at| {
        main(app).popup = Some(Popup::Settings { tab: 3, at });
        press(app, KeyCode::Enter);
    };
    choose(&mut app, 8);
    assert!(matches!(main(&mut app).popup, Some(Popup::Nearby)));
    let shot = draw(&app, (80, 24)).all();
    assert!(
        shot.contains("will see that this") && !shot.contains("Tor"),
        "{shot}"
    );
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Esc);
    assert!(!app.settings.nearby && !main(&mut app).engine.nearby_running());

    choose(&mut app, 8);
    press(&mut app, KeyCode::Char('y'));
    assert!(app.settings.nearby && main(&mut app).engine.nearby_running());
    let path = settings::path(&main(&mut app).path);
    assert!(Settings::load(&path).nearby);
    choose(&mut app, 8);
    assert!(!app.settings.nearby && !main(&mut app).engine.nearby_running());
    assert!(!Settings::load(&path).nearby);
    choose(&mut app, 10);
    assert!(matches!(&main(&mut app).popup, Some(Popup::Form(f)) if f.kind == Kind::Wipe));
    // A linked device has no such row, and the wipe stays the last one.
    main(&mut app).engine.data.primary = Some(termchat_core::proto::Identity {
        ed25519: [1; 32],
        curve25519: [2; 32],
        signature: [3; 64],
    });
    assert!(label(&mut app, 8).starts_with("wipe"));
    choose(&mut app, 8);
    assert!(matches!(&main(&mut app).popup, Some(Popup::Form(f)) if f.kind == Kind::Wipe));
    let _ = std::fs::remove_dir_all(dir);
}

/// ADR-095: the radio asks for the board, refuses nonsense, and goes off at
/// once. A pasted address gets into the field.
#[tokio::test(flavor = "multi_thread")]
async fn the_radio_asks_for_a_board() {
    use termchat_engine::engine::RadioView;
    let (dir, mut app) = deck("lora");
    let choose = |app: &mut App| {
        main(app).popup = Some(Popup::Settings { tab: 3, at: 9 });
        press(app, KeyCode::Enter);
    };
    choose(&mut app);
    let Some(Popup::Lora(place, _)) = &mut main(&mut app).popup else {
        panic!("no window");
    };
    *place = Input::default();
    app.on_paste("плата.local");
    press(&mut app, KeyCode::Enter);
    assert!(matches!(&main(&mut app).popup, Some(Popup::Lora(_, e)) if e.contains("USB port")));
    assert!(app.settings.lora.is_none());
    let shot = draw(&app, (80, 24)).all();
    assert!(
        shot.contains("Experimental") && shot.contains("USB port like"),
        "{shot}"
    );
    for _ in 0..20 {
        press(&mut app, KeyCode::Backspace);
    }
    app.on_paste("127.0.0.1:9");
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.settings.lora.as_deref(), Some("127.0.0.1:9"));
    assert_ne!(*main(&mut app).engine.radio_view(), RadioView::Off);
    let path = settings::path(&main(&mut app).path);
    assert!(Settings::load(&path).lora.is_some());
    choose(&mut app);
    assert!(app.settings.lora.is_none());
    assert_eq!(*main(&mut app).engine.radio_view(), RadioView::Off);
    // A link code is pasted, not typed.
    main(&mut app).popup = Some(Popup::AddDevice(Input::default()));
    app.on_paste("termchat-link:abc");
    assert!(
        matches!(&main(&mut app).popup, Some(Popup::AddDevice(s)) if &**s == "termchat-link:abc")
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// Audit 2026-12-23, finding 14: vim keys walk the chats where the list is
/// not drawn. Notes is the first row, the group the last.
#[tokio::test(flavor = "multi_thread")]
async fn vim_keys_walk_chats_without_a_list() {
    let (dir, mut app) = deck("vim");
    app.settings.vim_keys = true;
    for size in [SIZES[0], SIZES[1]] {
        main(&mut app).engine.resort();
        let notes = main(&mut app).engine.notes().unwrap();
        let group = main(&mut app).engine.data.people();
        main(&mut app).select(notes);
        let mut at = Vec::new();
        for c in "hjjkGgg".chars() {
            draw(&app, size);
            press(&mut app, KeyCode::Char(c));
            at.push(main(&mut app).selected);
        }
        assert_eq!(at, [notes, 0, 1, 0, group, group, notes], "{size:?}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// Audit 2026-12-23, findings 3 and 4: a mark stays in its channel, and a
/// channel that goes takes nothing being written to `#general`.
#[tokio::test(flavor = "multi_thread")]
async fn a_channel_keeps_its_marks_and_takes_its_forms_along() {
    let (dir, mut app) = deck("gone");
    let m = main(&mut app);
    let g = m.engine.data.people();
    m.select(g);
    let dev = m.engine.create_group_channel(0, "dev").unwrap();
    for (text, channel) in [("in general", [0; 16]), ("in dev", dev)] {
        let mut msg = data::Msg::default();
        (msg.text, msg.channel) = (text.into(), channel);
        msg.id = Some(text.len() as u64);
        msg.status = data::Status::Received;
        m.engine.data.groups[0].messages.push(msg);
    }
    let left = |m: &Main| -> Vec<String> {
        let all = m.engine.data.groups[0].messages.iter();
        all.map(|m| m.text.clone()).collect()
    };
    let mut settings = Settings::default();
    let mut key = |m: &mut Main, code| m.on_key(KeyEvent::from(code), false, &mut settings);
    m.picked = Some(0);
    key(m, KeyCode::Char(' '));
    assert_eq!(m.marked.len(), 1);
    m.picked = None;
    m.switch_feed(engine::GroupFeed::Channel(dev));
    assert!(m.marked.is_empty(), "marked in another channel");
    m.picked = Some(1);
    key(m, KeyCode::Char(' '));
    key(m, KeyCode::Char('x'));
    key(m, KeyCode::Char('y'));
    assert_eq!(left(m), ["in general"]);

    // Typed, and a file about to go, when the channel is removed.
    let file = dir.join("plan.txt");
    std::fs::write(&file, "plan").unwrap();
    m.picked = None;
    m.input = Input::from("for dev only");
    let mut form = Form::new(Kind::SendFile);
    form.fields[0] = Input::from(file.to_str().unwrap());
    m.popup = Some(Popup::Form(form));
    m.engine.data.groups[0].add_channel_unread([0; 16]);
    m.engine.remove_group_channel(0, dev).unwrap();
    m.absorb();
    assert_eq!(m.feed, engine::GroupFeed::Former);
    assert_eq!(&*m.input, "for dev only");
    key(m, KeyCode::Enter);
    assert!(matches!(&m.popup, Some(Popup::Form(f)) if !f.error.is_empty()));
    m.popup = Some(Popup::NewPoll(PollForm::default()));
    key(m, KeyCode::Enter);
    assert!(matches!(&m.popup, Some(Popup::NewPoll(f)) if !f.error.is_empty()));
    m.popup = None;
    m.input.insert("!");
    key(m, KeyCode::Enter);
    assert_eq!(left(m), ["in general"], "it went to #general");
    assert_eq!(m.engine.data.groups[0].channel_unread(&[0; 16]), 1);
    // The text goes where the person says.
    m.switch_feed(engine::GroupFeed::default());
    assert_eq!(&*m.input, "for dev only!");
    let _ = std::fs::remove_dir_all(dir);
}
