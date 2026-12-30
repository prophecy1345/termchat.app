//! PLAN H9: every window works on the small screens of cyberdecks.

use super::silence::{Plan, Silence};
use super::tests::vim_main;
use super::*;
use ratatui::{Terminal, backend::TestBackend, layout::Rect};

pub(super) const SIZES: [(u16, u16); 3] = [(40, 12), (32, 10), (53, 15)];

pub(super) struct Shot {
    rows: Vec<Vec<String>>,
    pub(super) hits: Hits,
}

impl Shot {
    fn text(&self, r: Rect) -> String {
        self.rows[usize::from(r.y)][usize::from(r.x)..usize::from(r.right())].concat()
    }
    pub(super) fn all(&self) -> String {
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

pub(super) fn draw(app: &App, (w, h): (u16, u16)) -> Shot {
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

pub(super) fn press(app: &mut App, code: KeyCode) {
    app.on_key(KeyEvent::from(code));
}

pub(super) fn deck(name: &str) -> (PathBuf, App) {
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

pub(super) fn main(app: &mut App) -> &mut Main {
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
    let person = main(&mut app).engine.data.contacts[bob].key;
    main(&mut app).engine.data.silence.sent = vec![(person, 1_798_000_000)];
    let plan = || Plan {
        to: vec![person],
        text: Input::from("Call my sister."),
        days: 7,
        error: String::new(),
    };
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
        (bob, Popup::Carry),
        (bob, Popup::Calls),
        (bob, Popup::Video),
        (bob, Popup::CarryGap(long.clone(), "/tmp/x".into())),
        (bob, Popup::Form(Form::new(Kind::CarrySave))),
        (bob, Popup::Form(Form::new(Kind::CarryOpen))),
        (bob, Popup::Form(Form::new(Kind::AddBook))),
        (bob, Popup::Books(0)),
        (bob, Popup::RemoveBook([0; 16], "a book".into(), false)),
        (bob, Popup::RemoveBook([0; 16], "a book".into(), true)),
        (bob, Popup::BooksOff),
        (bob, Popup::Silence(Silence::Show)),
        (bob, Popup::Silence(Silence::To(plan(), 0))),
        (bob, Popup::Silence(Silence::Write(plan()))),
        (bob, Popup::Silence(Silence::Ask(plan()))),
        (bob, Popup::Silence(Silence::Lock)),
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
/// next start.
#[tokio::test(flavor = "multi_thread")]
async fn nearby_asks_before_it_turns_on() {
    let (dir, mut app) = deck("nearby");
    let label = |app: &mut App, at: usize| {
        let s = app.settings.clone();
        main(app).settings_rows(&s, 3)[at].0.clone()
    };
    for (at, name) in [
        "AI contacts",
        "status",
        "voice calls",
        "no voice messages",
        "nearby",
        "carry messages",
        "LoRa radio",
        "books",
    ]
    .into_iter()
    .enumerate()
    {
        assert!(label(&mut app, at).starts_with(name), "{name}");
    }
    let choose = |app: &mut App, at| {
        main(app).popup = Some(Popup::Settings { tab: 3, at });
        press(app, KeyCode::Enter);
    };
    choose(&mut app, 4);
    assert!(matches!(main(&mut app).popup, Some(Popup::Nearby)));
    let shot = draw(&app, (80, 24)).all();
    assert!(
        shot.contains("will see that this") && !shot.contains("Tor"),
        "{shot}"
    );
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Esc);
    assert!(!app.settings.nearby && !main(&mut app).engine.nearby_running());

    choose(&mut app, 4);
    press(&mut app, KeyCode::Char('y'));
    assert!(app.settings.nearby && main(&mut app).engine.nearby_running());
    let path = settings::path(&main(&mut app).path);
    assert!(Settings::load(&path).nearby);
    choose(&mut app, 4);
    assert!(!app.settings.nearby && !main(&mut app).engine.nearby_running());
    assert!(!Settings::load(&path).nearby);
    // A linked device has only what is not between main devices.
    main(&mut app).engine.data.primary = Some(termchat_core::proto::Identity {
        ed25519: [1; 32],
        curve25519: [2; 32],
        signature: [3; 64],
    });
    let s = app.settings.clone();
    assert_eq!(main(&mut app).settings_rows(&s, 3).len(), 5);
    assert!(label(&mut app, 4).starts_with("if I go silent"));
    choose(&mut app, 4);
    let said = &main(&mut app).popup;
    assert!(matches!(said, Some(Popup::Notice(n)) if n.contains("locked app")));
    choose(&mut app, 2);
    press(&mut app, KeyCode::Esc);
    let back = &main(&mut app).popup;
    assert!(matches!(back, Some(Popup::Settings { tab: 3, at: 2 })));
    // The wipe stays the last one of its own tab.
    let rows = main(&mut app).settings_rows(&s, 4);
    let last = rows.len() - 1;
    assert!(rows[last].0.starts_with("wipe"));
    main(&mut app).popup = Some(Popup::Settings { tab: 4, at: last });
    press(&mut app, KeyCode::Enter);
    assert!(matches!(&main(&mut app).popup, Some(Popup::Form(f)) if f.kind == Kind::Wipe));
    let _ = std::fs::remove_dir_all(dir);
}

/// ADR-097: off, no trace; on, a chat saves what waits and opens what a
/// contact brought, asking first when earlier messages have not come.
#[tokio::test(flavor = "multi_thread")]
async fn messages_go_and_come_in_files() {
    use termchat_core::proto::{Body, UNDERSTANDS, read_carried, write_carried};
    let (dir, mut app) = deck("carry");
    let text = |text: &str| Body::Text {
        sent_at: 1,
        expires_in: None,
        text: text.into(),
    };
    // Dave, past the first messages of the session.
    let mut dave = termchat_core::Client::default();
    let key = dave.identity().ed25519;
    let m = main(&mut app);
    let me = m.engine.me();
    dave.add_contact(&m.engine.core().identity()).unwrap();
    m.engine.core().add_contact(&dave.identity()).unwrap();
    let prekey = m.engine.core().prekeys(0, true).fallback.unwrap();
    dave.start_session(&me, &prekey).unwrap();
    let first = dave.encrypt(&me, text("hi")).unwrap();
    m.engine.core().decrypt(Some(&key), &first).unwrap();
    let answer = m.engine.core().encrypt(&key, text("hi dave")).unwrap();
    dave.decrypt(Some(&me), &answer).unwrap();
    let queue = data::Queue {
        relay_url: "ws://127.0.0.1:9/".into(),
        onion_url: None,
        recv_id: [5; 16],
        send_id: [6; 16],
        token: [7; 32],
    };
    m.engine.data.push_person(Contact {
        key,
        petname: Some("dave".into()),
        theirs: Some(queue.addr()),
        mine: Some(queue),
        understands: UNDERSTANDS,
        told: UNDERSTANDS,
        ..Contact::default()
    });
    let at = m.engine.index(&key).unwrap();
    m.selected = at;
    let rows = |app: &mut App| {
        let rows = main(app).menu();
        rows.iter().filter(|(_, l)| l.contains("messages")).count()
    };
    assert_eq!(rows(&mut app), 0);
    main(&mut app).popup = Some(Popup::Settings { tab: 3, at: 5 });
    press(&mut app, KeyCode::Enter);
    assert!(matches!(main(&mut app).popup, Some(Popup::Carry)));
    press(&mut app, KeyCode::Enter);
    assert!(!app.settings.carry);
    press(&mut app, KeyCode::Char('y'));
    let path = settings::path(&main(&mut app).path);
    assert!(app.settings.carry && Settings::load(&path).carry);
    assert_eq!(rows(&mut app), 2);

    let folder = dir.join("stick");
    std::fs::create_dir_all(&folder).unwrap();
    let form = |app: &mut App, hotkey, path: &std::path::Path| {
        main(app).popup = Some(Popup::Menu(0));
        press(app, KeyCode::Char(hotkey));
        let Some(Popup::Form(f)) = &mut main(app).popup else {
            panic!("no form");
        };
        f.fields[0] = path.to_str().unwrap().into();
        press(app, KeyCode::Enter);
    };
    // The file has a thread of its own; a tick tells how it went.
    let done = |app: &mut App| {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while main(app).popup.is_none() {
            assert!(std::time::Instant::now() < until, "timed out");
            std::thread::sleep(std::time::Duration::from_millis(5));
            app.on_tick();
        }
    };
    main(&mut app).engine.send(at, "over").unwrap();
    form(&mut app, 'r', &folder);
    done(&mut app);
    assert!(
        matches!(&main(&mut app).popup, Some(Popup::Notice(s)) if s.starts_with("Saved to")),
        "{}",
        draw(&app, (80, 24)).all()
    );
    let saved = std::fs::read_dir(&folder).unwrap().next().unwrap().unwrap();
    let envelopes = read_carried(&std::fs::read(saved.path()).unwrap()).unwrap();
    let read = envelopes
        .iter()
        .map(|e| dave.decrypt(Some(&me), e).unwrap().body);
    assert_eq!(
        read.filter(|b| matches!(b, Body::Message { text, .. } if text == "over"))
            .count(),
        1
    );

    let early = dave.encrypt(&me, text("early")).unwrap();
    let late = dave.encrypt(&me, text("late")).unwrap();
    let brought = folder.join("brought.pack");
    std::fs::write(&brought, write_carried(&[late]).unwrap()).unwrap();
    let last = |app: &mut App| {
        let rows = &main(app).engine.data.contacts[at].messages;
        rows.last().unwrap().text.clone()
    };
    for wait in [KeyCode::Enter, KeyCode::Esc] {
        form(&mut app, 'j', &brought);
        assert!(matches!(main(&mut app).popup, Some(Popup::CarryGap(_, _))));
        let shot = draw(&app, (80, 24)).all();
        assert!(
            shot.contains("1 earlier message") && shot.contains("wait"),
            "{shot}"
        );
        press(&mut app, wait);
        assert!(main(&mut app).popup.is_none());
        assert_eq!(last(&mut app), "over");
    }
    form(&mut app, 'j', &brought);
    press(&mut app, KeyCode::Char('y'));
    done(&mut app);
    let Some(Popup::Notice(says)) = &main(&mut app).popup else {
        panic!("no word of it");
    };
    assert!(says.starts_with("1 new message from dave"), "{says}");
    assert_eq!(last(&mut app), "late");
    std::fs::write(&brought, write_carried(&[early]).unwrap()).unwrap();
    form(&mut app, 'j', &brought);
    done(&mut app);
    assert_eq!(last(&mut app), "early");
    // Not such a file: said in the form, which stays.
    std::fs::write(&brought, "a letter").unwrap();
    form(&mut app, 'j', &brought);
    assert!(
        matches!(&main(&mut app).popup, Some(Popup::Form(f)) if f.error.contains("not a file with"))
    );
    main(&mut app).popup = Some(Popup::Settings { tab: 3, at: 5 });
    press(&mut app, KeyCode::Enter);
    assert!(!app.settings.carry && !Settings::load(&path).carry);
    assert_eq!(rows(&mut app), 0);
    let _ = std::fs::remove_dir_all(dir);
}

/// ADR-095: the radio asks for the board, refuses nonsense, and goes off at
/// once. A pasted address gets into the field.
#[tokio::test(flavor = "multi_thread")]
async fn the_radio_asks_for_a_board() {
    use termchat_engine::engine::RadioView;
    let (dir, mut app) = deck("lora");
    let choose = |app: &mut App| {
        main(app).popup = Some(Popup::Settings { tab: 3, at: 6 });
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

/// ADR-101: Enter on a note lists its tasks, Space switches the chosen one;
/// a note that changed meanwhile is shown anew and not switched.
#[tokio::test(flavor = "multi_thread")]
async fn space_switches_a_task_of_a_note() {
    let (dir, mut app) = deck("tasks");
    let m = main(&mut app);
    let list = "- [ ] milk\n- [x] tea";
    let notes = m.engine.notes().unwrap();
    m.engine.send(notes, list).unwrap();
    // The list moves Notes and its rows around.
    m.engine.resort();
    let notes = m.engine.notes().unwrap();
    m.select(notes);
    let all = &m.engine.data.contacts[notes].messages;
    let row = all.iter().position(|m| m.text == list).unwrap();
    m.picked = Some(row);
    let text = |app: &mut App| {
        let c = &main(app).engine.data.contacts[notes];
        c.messages[row].text.clone()
    };
    for code in [KeyCode::Enter, KeyCode::Down, KeyCode::Char(' ')] {
        press(&mut app, code);
        for size in SIZES {
            draw(&app, size);
        }
    }
    assert_eq!(text(&mut app), "- [ ] milk\n- [ ] tea");
    let m = main(&mut app);
    m.engine.edit_message(notes, row, "- [ ] bread").unwrap();
    press(&mut app, KeyCode::Char(' '));
    assert_eq!(text(&mut app), "- [ ] bread");
    press(&mut app, KeyCode::Char(' '));
    assert_eq!(text(&mut app), "- [x] bread");
    // Audit 2026-12-26: a note that goes takes its open list along.
    let m = main(&mut app);
    m.absorb();
    assert!(matches!(m.popup, Some(Popup::Tasks { .. })));
    m.engine.data.contacts[notes].messages[row].wipe();
    m.absorb();
    assert!(m.popup.is_none());
    m.engine.data.contacts[notes].messages[row].deleted = false;
    m.engine.data.contacts[notes].messages[row].text = list.into();
    m.picked = Some(row);
    press(&mut app, KeyCode::Enter);
    assert!(matches!(main(&mut app).popup, Some(Popup::Tasks { .. })));
    press(&mut app, KeyCode::Esc);
    assert!(main(&mut app).popup.is_none());
    // Formatting off: only the text, no list.
    app.settings.show_formatting = false;
    press(&mut app, KeyCode::Enter);
    assert!(main(&mut app).popup.is_none());
    let _ = std::fs::remove_dir_all(dir);
}

/// ADR-101: Ctrl+P, x in Notes writes a new folder; in another chat no such row.
#[tokio::test(flavor = "multi_thread")]
async fn notes_go_into_a_folder_of_markdown() {
    let (dir, mut app) = deck("notes-export");
    let m = main(&mut app);
    let notes = m.engine.notes().unwrap();
    m.engine.send(notes, "Shopping\n- [ ] milk").unwrap();
    m.engine.resort();
    let notes = m.engine.notes().unwrap();
    m.select(if notes == 0 { 1 } else { 0 });
    assert!(!m.menu().iter().any(|r| r.0 == 'x'));
    m.select(notes);
    m.popup = Some(Popup::Menu(0));
    press(&mut app, KeyCode::Char('x'));
    for size in SIZES {
        // Audit 2026-12-26: Enter exports, so the warning is in view with it.
        let all = draw(&app, size).all();
        assert!(all.contains("NOT ENCRYPTED"), "{size:?}\n{all}");
    }
    let Some(Popup::Form(form)) = &mut main(&mut app).popup else {
        panic!("no form");
    };
    let into = dir.join("out");
    std::fs::create_dir_all(&into).unwrap();
    form.fields[0] = Input::from(into.to_str().unwrap());
    press(&mut app, KeyCode::Enter);
    assert!(matches!(&main(&mut app).popup, Some(Popup::Notice(s)) if s.contains("Not encrypted")));
    let folder = std::fs::read_dir(&into).unwrap().next().unwrap().unwrap();
    let files = std::fs::read_dir(folder.path()).unwrap();
    assert!(files.into_iter().any(|f| {
        let name = f.unwrap().file_name();
        name.to_str().unwrap().ends_with(" Shopping.md")
    }));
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

/// ADR-098: calls ask before they turn on; a call that rings shows who it is
/// and is declined with F12 over any window, or with a command that exists
/// only then. Never a microphone.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_shows_who_and_is_declined() {
    use termchat_core::proto::CALLS_LEVEL;
    use termchat_relay::{Config, Limits, serve};
    let dir = std::env::temp_dir().join(format!("termchat-tui-call-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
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
    let [ours, mut alice] = ["bob", "alice"].map(|nickname| {
        let setup = Setup {
            relay_url: &url,
            onion_url: None,
            tor: false,
            nickname,
            password: "correct horse battery staple violin",
        };
        Engine::setup(&dir.join(nickname).join("state"), &setup).unwrap()
    });
    let mut app = App::new(dir.join("none"));
    app.settings.sound = false;
    app.screen = Screen::Main(Main::new(ours, &dir.join("bob").join("state")));
    async fn until(app: &mut App, alice: &mut Engine, done: impl Fn(&mut App, &Engine) -> bool) {
        let start = Instant::now();
        while !done(app, alice) {
            assert!(start.elapsed() < Duration::from_secs(60), "too long");
            while let Ok(ev) = main(app).engine.events.try_recv() {
                app.on_relay(ev);
            }
            while let Ok(ev) = alice.events.try_recv() {
                alice.on_relay(ev);
            }
            app.on_tick();
            alice.tick();
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    fn person(e: &Engine) -> Option<&Contact> {
        e.data.contacts.iter().find(|c| !c.notes)
    }
    until(&mut app, &mut alice, |app, _| {
        main(app).engine.data.invite_queue.is_some()
    })
    .await;
    let invite = main(&mut app).engine.invite().unwrap();
    alice.add(&invite, false).unwrap();
    until(&mut app, &mut alice, |app, _| {
        person(&main(app).engine).is_some()
    })
    .await;
    let m = main(&mut app);
    let key = person(&m.engine).unwrap().key;
    m.engine.accept(m.engine.index(&key).unwrap());
    until(&mut app, &mut alice, |app, alice| {
        let knows = |e: &Engine| person(e).is_some_and(|c| c.understands >= CALLS_LEVEL);
        knows(alice) && knows(&main(app).engine)
    })
    .await;

    // Off: nothing to see, and no command.
    main(&mut app).input = Input::from("/decline");
    press(&mut app, KeyCode::Enter);
    assert!(main(&mut app).status.starts_with("unknown command"));
    main(&mut app).input = Input::default();
    main(&mut app).popup = Some(Popup::Settings { tab: 3, at: 2 });
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Enter);
    assert!(!app.settings.calls);
    let shot = draw(&app, (80, 30)).all();
    assert!(
        shot.contains("turn on voice calls?") && shot.contains("no sound"),
        "{shot}"
    );
    press(&mut app, KeyCode::Char('y'));
    let path = settings::path(&main(&mut app).path);
    assert!(app.settings.calls && Settings::load(&path).calls);
    // ADR-107: the main device tells the contacts, so it has the switch too.
    for on in [true, false] {
        main(&mut app).popup = Some(Popup::Settings { tab: 3, at: 9 });
        press(&mut app, KeyCode::Enter);
        if on {
            assert!(!app.settings.video);
            press(&mut app, KeyCode::Char('y'));
        }
        assert_eq!(app.settings.video, on);
        assert_eq!(Settings::load(&path).video, on);
    }
    // ADR-100: the row below, without a question; Enter again takes it back.
    for on in [true, false] {
        main(&mut app).popup = Some(Popup::Settings { tab: 3, at: 3 });
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.settings.no_voice, on);
        assert_eq!(Settings::load(&path).no_voice, on);
    }
    main(&mut app).popup = None;

    alice.set_calls(true);
    let bob = person(&alice).unwrap().key;
    let i = alice.index(&bob).unwrap();
    alice.send(i, "hello").unwrap();
    let m = main(&mut app);
    let i = m.engine.index(&key).unwrap();
    m.engine.send(i, "hello").unwrap();
    let ringing = |app: &mut App, _: &Engine| main(app).caller().is_some();
    let over =
        |app: &mut App, alice: &Engine| main(app).engine.call().is_none() && alice.call().is_none();
    for command in [false, true] {
        until(&mut app, &mut alice, |_, alice| alice.calls_with(&bob)).await;
        alice.start_call(&bob).unwrap();
        until(&mut app, &mut alice, ringing).await;
        until(&mut app, &mut alice, |app, _| app.call_rang.is_some()).await;
        let shot = draw(&app, (80, 24));
        let all = shot.all();
        assert!(
            all.contains("alice") && all.contains("is calling") && all.contains("F12 decline"),
            "{all}"
        );
        for size in SIZES {
            assert!(draw(&app, size).all().contains("F12 decline"), "{size:?}");
        }
        assert!(shot.hits.keys.iter().any(|(_, k)| k.code == DECLINE));
        assert!(main(&mut app).engine.call_audio().is_none());
        if command {
            // As `--plain` does it.
            let mut s = plain::Session::default();
            let m = main(&mut app);
            s.refresh(m);
            assert!(s.out[0].contains("is calling. /decline declines"));
            s.submit(m, "/decline").unwrap();
            s.refresh(m);
            assert!(s.out.iter().any(|l| l == "call declined"));
            assert!(s.out.iter().any(|l| l.contains("no longer rings")));
        } else {
            // A window takes the click away, not the key.
            main(&mut app).popup = Some(Popup::Commands);
            let keys = draw(&app, (80, 24)).hits.keys;
            assert!(keys.iter().all(|(_, k)| k.code != DECLINE));
            press(&mut app, DECLINE);
            assert!(matches!(main(&mut app).popup, Some(Popup::Commands)));
            main(&mut app).popup = None;
        }
        until(&mut app, &mut alice, over).await;
        app.on_tick();
        assert!(app.call_rang.is_none());
        assert!(!draw(&app, (80, 24)).all().contains("is calling"));
        let told = person(&alice).unwrap().messages.last().unwrap();
        assert_eq!(told.text, "call, declined");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// ADR-021, amendment 1: Never is in the round, and Ctrl+K still locks.
#[tokio::test(flavor = "multi_thread")]
async fn never_locks_only_by_hand() {
    let (dir, mut app) = deck("never-lock");
    app.settings.lock_minutes = 30;
    main(&mut app).popup = Some(Popup::Settings { tab: 4, at: 7 });
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.settings.lock_minutes, 0);
    assert!(draw(&app, (100, 30)).all().contains("lock after: never"));
    press(&mut app, KeyCode::Esc);
    app.on_tick();
    assert!(matches!(app.screen, Screen::Main(_)));
    app.on_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL));
    assert!(matches!(app.screen, Screen::Unlock(_)));
    let _ = std::fs::remove_dir_all(dir);
}
