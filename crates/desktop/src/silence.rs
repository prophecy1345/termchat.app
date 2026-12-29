//! ADR-106: "If I go silent": its windows, the warning, and what counts as a
//! sign of life.

use std::time::{Duration, Instant};

use eframe::egui::{self, RichText};
use termchat_core::proto::Ed25519Key;
use termchat_engine::engine::silence::{
    MAX_SILENCE_CONTACTS, SILENCE_DAYS, SILENCE_LOCK, silence_locks, silence_message,
};
use termchat_engine::engine::{clean_text, now};
use termchat_engine::notify;
use termchat_engine::settings::Settings;

use crate::chat::{Chat, Pal};
use crate::dialog::{Dialog, actions, buttons, error_line, hint};
use crate::synth::Raised;
use crate::{App, Screen};

pub(crate) const WARNING: &str = "Press any key or click: the message you left is about to go out";
/// While the warning stands, the notification comes again.
const AGAIN: Duration = Duration::from_secs(3600);

pub enum Silence {
    /// It is on, or the message went out.
    Show,
    Write(Plan),
    /// The message as they get it, before it is on.
    Ask(Plan),
    /// The automatic lock, after so many minutes, where the message is kept.
    Lock(u64),
}

/// What the setup has gathered so far.
#[derive(Clone)]
pub struct Plan {
    to: Vec<Ed25519Key>,
    text: String,
    days: u16,
    error: String,
}

/// Whether `events` of one frame show that somebody is here. A mouse on a
/// shaking table moves by itself, focus comes and goes with other windows, and
/// a book on the keyboard holds a key down for days.
pub(crate) fn by_a_person(events: &[egui::Event]) -> bool {
    use egui::Event;
    let held = |e: &Event| matches!(e, Event::Key { repeat: true, .. });
    let typed = !events.iter().any(held);
    events.iter().any(|e| match e {
        Event::Text(_) => typed,
        e => one_by_a_person(e),
    })
}

fn one_by_a_person(e: &egui::Event) -> bool {
    use egui::Event;
    matches!(
        e,
        Event::Key {
            pressed: true,
            repeat: false,
            ..
        } | Event::PointerButton { pressed: true, .. }
            | Event::Paste(_)
            | Event::Copy
            | Event::Cut
            | Event::MouseWheel { .. }
    )
}

impl App {
    /// Warns on this device when the time ran out, also a locked one: that
    /// one knows the date from before it locked.
    pub(crate) fn silence_ring(&mut self) {
        match &self.screen {
            Screen::Main(chat) => self.silence_due = chat.engine.silence().map(|s| s.due),
            Screen::Unlock(_) | Screen::Busy => {}
            Screen::Setup(_) => self.silence_due = None,
        }
        let late = self.silence_due.is_some_and(|due| now() >= due);
        if let Screen::Main(chat) = &mut self.screen {
            if late && chat.status.is_empty() {
                chat.status = WARNING.into();
            } else if !late && chat.status == WARNING {
                chat.status.clear();
            }
        }
        if !late {
            self.silence_rang = None;
            return;
        }
        if self.silence_rang.is_some_and(|t| t.elapsed() < AGAIN) {
            return;
        }
        let first = self.silence_rang.replace(Instant::now()).is_none();
        if first && self.settings.sound {
            notify::sound_custom(self.settings.sound_file.as_deref());
        }
        // Whatever the setting for new messages says: this was asked for.
        #[cfg(not(test))]
        crate::badge::alert(notify::Notice::OpenApp);
    }
}

impl Chat {
    pub(crate) fn silence_open(&self, s: &Settings) -> Dialog {
        match self.engine.silence().is_some() || !self.engine.silence_sent().is_empty() {
            true => Dialog::Silence(Silence::Show),
            false => self.silence_setup(s),
        }
    }

    fn silence_setup(&self, s: &Settings) -> Dialog {
        if s.lock_minutes != 0 {
            return Dialog::Notice(silence_locks(s.lock_minutes));
        }
        // On macOS permission to notify is asked once, and the warning needs it.
        crate::badge::allow();
        let now = self.engine.silence_plan();
        Dialog::Silence(Silence::Write(Plan {
            to: now.map_or(Vec::new(), |p| p.to.clone()),
            text: now.map_or(String::new(), |p| p.text.clone()),
            days: now.map_or(7, |p| p.days),
            error: String::new(),
        }))
    }

    /// One window's content. False: close it.
    pub(crate) fn silence_window(
        &mut self,
        ui: &mut egui::Ui,
        p: &Pal,
        s: &mut Settings,
        window: &mut Silence,
    ) -> bool {
        let next = match window {
            Silence::Show if self.engine.silence().is_some() => return self.silence_on(ui, p, s),
            // Turned off on another device meanwhile.
            Silence::Show if self.engine.silence_sent().is_empty() => return false,
            Silence::Show => return self.silence_went(ui, p),
            Silence::Write(plan) => {
                ui.heading("If I go silent");
                let (go, stay) = self.silence_write(ui, p, plan);
                if !go {
                    return stay;
                }
                Silence::Ask(plan.clone())
            }
            Silence::Ask(plan) => {
                ui.heading("Turn it on?");
                egui::ScrollArea::vertical()
                    .max_height(360.0)
                    .show(ui, |ui| {
                        ui.label(self.engine.silence_asks(&plan.to, plan.days));
                        ui.add_space(6.0);
                        let message = clean_text(&silence_message(plan.days, &plan.text));
                        ui.label(RichText::new(message).color(p.dim));
                    });
                let (go, stay) = buttons(ui, p, "Turn on");
                if !stay {
                    Silence::Write(plan.clone())
                } else if go {
                    let to: Vec<_> = (plan.to.iter())
                        .filter_map(|k| self.engine.index(k))
                        .collect();
                    match self.engine.keep_silence(&to, &plan.text, plan.days) {
                        Ok(()) => Silence::Show,
                        Err(error) => Silence::Write(Plan {
                            error,
                            ..plan.clone()
                        }),
                    }
                } else {
                    return true;
                }
            }
            Silence::Lock(minutes) => {
                ui.heading("Lock by itself?");
                ui.label(SILENCE_LOCK);
                let (go, stay) = buttons(ui, p, "Lock anyway");
                if go {
                    s.lock_minutes = *minutes;
                }
                if go || !stay {
                    self.dialog = Some(Dialog::Settings(4));
                }
                return stay;
            }
        };
        *window = next;
        true
    }

    /// The contacts, the days and the words: (Next clicked, keep open).
    fn silence_write(&self, ui: &mut egui::Ui, p: &Pal, plan: &mut Plan) -> (bool, bool) {
        let e = &self.engine;
        let people: Vec<_> = (0..e.data.contacts.len())
            .filter(|&i| e.silence_takes(i).is_ok())
            .collect();
        ui.label(format!(
            "Who gets it: {} of {MAX_SILENCE_CONTACTS}",
            plan.to.len()
        ));
        if people.is_empty() {
            hint(ui, p, "No contact can get it yet.");
        }
        egui::ScrollArea::vertical()
            .max_height(180.0)
            .show(ui, |ui| {
                for i in people {
                    let c = &e.data.contacts[i];
                    let mut on = plan.to.contains(&c.key);
                    let room = on || plan.to.len() < MAX_SILENCE_CONTACTS;
                    let r = ui.add_enabled(room, egui::Checkbox::new(&mut on, e.name(c)));
                    if r.changed() {
                        match on {
                            true => plan.to.push(c.key),
                            false => plan.to.retain(|k| *k != c.key),
                        }
                    }
                }
            });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("Without me for");
            egui::ComboBox::from_id_salt("silence-days")
                .selected_text(format!("{} days", plan.days))
                .show_ui(ui, |ui| {
                    for d in SILENCE_DAYS {
                        ui.selectable_value(&mut plan.days, d, format!("{d} days"));
                    }
                });
        });
        ui.add_space(6.0);
        ui.label("Your words, after the first line:");
        ui.add(
            egui::TextEdit::multiline(&mut plan.text)
                .desired_rows(4)
                .desired_width(f32::INFINITY),
        );
        error_line(ui, p, &plan.error);
        let (go, stay) = buttons(ui, p, "Next");
        if go && plan.to.is_empty() {
            plan.error = "Choose at least one contact.".into();
        }
        (go && !plan.to.is_empty(), stay)
    }

    fn silence_on(&mut self, ui: &mut egui::Ui, p: &Pal, s: &Settings) -> bool {
        ui.heading("If I go silent");
        ui.label(self.engine.silence_says());
        ui.add_space(10.0);
        let keeps = self.engine.silence_plan().is_some();
        let (mut close, mut change, mut off) = (false, false, false);
        actions(ui, |ui| {
            let size = egui::vec2(110.0, 32.0);
            close = crate::synth::button(ui, p, "Close", size).clicked();
            let mut button = |text| {
                let button = egui::Button::new(text).min_size(size);
                ui.add(button).raised().clicked()
            };
            change = button(if keeps {
                "Change"
            } else {
                "Keep it here instead"
            });
            off = keeps && button("Turn off");
        });
        if change {
            self.dialog = Some(self.silence_setup(s));
        } else if off {
            self.dialog = Some(match self.engine.stop_silence() {
                Ok(()) => Dialog::Settings(3),
                Err(e) => Dialog::Notice(e),
            });
        }
        !close
    }

    fn silence_went(&mut self, ui: &mut egui::Ui, p: &Pal) -> bool {
        ui.heading("You were silent");
        ui.label(self.engine.silence_went());
        ui.add_space(10.0);
        let (mut back, mut quiet, mut later) = (false, false, false);
        actions(ui, |ui| {
            let size = egui::vec2(110.0, 32.0);
            back = crate::synth::button(ui, p, "I am back", size).clicked();
            let mut button = |text| {
                let button = egui::Button::new(text).min_size(size);
                ui.add(button).raised().clicked()
            };
            quiet = button("Do not write");
            later = button("Later");
        });
        if back && let Err(e) = self.engine.silence_back() {
            self.dialog = Some(Dialog::Notice(e));
        }
        if quiet {
            self.engine.silence_seen();
        }
        !(back || quiet || later)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // tests only
    use super::*;
    use crate::chat::tests::texts;
    use std::path::PathBuf;
    use termchat_engine::data::{Addr, Contact};
    use termchat_engine::settings::Idle;
    use termchat_engine::{Engine, Setup};

    const PASSWORD: &str = "correct horse battery staple violin";

    /// An app with one contact, "Alice", that never locks.
    fn app(name: &str) -> (PathBuf, App) {
        let dir = std::env::temp_dir().join(format!("termchat-gui-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("state");
        let setup = Setup {
            relay_url: "ws://127.0.0.1:9/",
            onion_url: None,
            tor: false,
            nickname: "me",
            password: PASSWORD,
        };
        let mut engine = Engine::setup(&path, &setup).unwrap();
        engine.data.contacts.push(Contact {
            key: [1; 32],
            petname: Some("Alice".into()),
            verified: true,
            theirs: Some(Addr {
                relay_url: "ws://127.0.0.1:9/".into(),
                onion_url: None,
                send_id: [3; 16],
            }),
            ..Contact::default()
        });
        let settings = Settings {
            lock_minutes: 0,
            sound: false,
            ..Settings::default()
        };
        let app = App {
            path,
            screen: Screen::Main(Box::new(Chat::new(engine))),
            pal: Pal::named("termchat"),
            settings,
            idle: Idle::default(),
            _lock: Ok(None),
            badge: 0,
            tray: None,
            silence_due: None,
            silence_rang: None,
        };
        (dir, app)
    }

    fn chat(app: &mut App) -> &mut Chat {
        match &mut app.screen {
            Screen::Main(chat) => chat,
            _ => panic!("locked"),
        }
    }

    struct Window(egui::Context, f64);

    impl Window {
        fn new(app: &App) -> Self {
            let ctx = egui::Context::default();
            Pal::fonts(&ctx);
            app.pal.apply(&ctx);
            Self(ctx, 0.0)
        }

        fn frame(&mut self, app: &mut App, events: Vec<egui::Event>) -> egui::FullOutput {
            // A longer press is no click.
            self.1 += 0.1;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 640.0),
                )),
                time: Some(self.1),
                events,
                ..Default::default()
            };
            let pal = Pal::named("termchat");
            let mut settings = app.settings.clone();
            let mut out = self.0.run_ui(input, |ui| {
                chat(app).ui(ui, &pal, &mut settings);
            });
            app.settings = settings;
            out.textures_delta.clear();
            out
        }

        fn shown(&mut self, app: &mut App) -> String {
            self.frame(app, Vec::new());
            texts(&self.frame(app, Vec::new()))
        }

        /// Clicks the middle of the text `label`.
        fn click(&mut self, app: &mut App, label: &str) {
            self.frame(app, Vec::new());
            let out = self.frame(app, Vec::new());
            let at = (out.shapes.iter().rev())
                .find_map(|s| find(&s.shape, label))
                .unwrap_or_else(|| panic!("no {label:?} in {}", texts(&out)));
            let press = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            self.frame(app, vec![egui::Event::PointerMoved(at)]);
            self.frame(app, vec![press(true)]);
            self.frame(app, vec![press(false)]);
        }
    }

    fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == label => {
                Some(t.pos + t.galley.rect.center().to_vec2())
            }
            egui::Shape::Vec(all) => all.iter().rev().find_map(|s| find(s, label)),
            _ => None,
        }
    }

    /// From the settings to "on" by clicks, the lock that asks, and off.
    #[test]
    fn it_is_set_up_by_clicks_where_the_app_does_not_lock() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _rt = rt.enter();
        let (dir, mut app) = app("silence");
        let mut w = Window::new(&app);
        app.settings.lock_minutes = 5;
        chat(&mut app).dialog = Some(Dialog::Settings(3));
        w.click(&mut app, "If I go silent");
        let shown = w.shown(&mut app);
        assert!(shown.contains("A locked app sends nothing"), "{shown}");

        app.settings.lock_minutes = 0;
        chat(&mut app).dialog = Some(Dialog::Settings(3));
        w.click(&mut app, "If I go silent");
        w.click(&mut app, "Next");
        let shown = w.shown(&mut app);
        assert!(shown.contains("Choose at least one contact."), "{shown}");
        w.click(&mut app, "Alice");
        if let Some(Dialog::Silence(Silence::Write(plan))) = &mut chat(&mut app).dialog {
            assert_eq!(plan.to, [[1; 32]]);
            plan.text = "Call my sister.".into();
        }
        w.click(&mut app, "Next");
        let shown = w.shown(&mut app);
        for want in ["not an emergency service", "Alice", "Call my sister."] {
            assert!(shown.contains(want), "{want} missing in {shown}");
        }
        assert!(chat(&mut app).engine.silence().is_none(), "asked first");
        // Back keeps what was typed.
        w.click(&mut app, "Cancel");
        w.click(&mut app, "Next");
        w.click(&mut app, "Turn on");
        let plan = chat(&mut app).engine.silence_plan().unwrap();
        assert_eq!((plan.text.as_str(), plan.days), ("Call my sister.", 7));
        let shown = w.shown(&mut app);
        assert!(shown.contains("Last sign of you"), "{shown}");

        chat(&mut app).dialog = Some(Dialog::Silence(Silence::Lock(5)));
        w.click(&mut app, "Cancel");
        assert_eq!(app.settings.lock_minutes, 0);
        chat(&mut app).dialog = Some(Dialog::Settings(4));
        w.click(&mut app, "Never");
        w.click(&mut app, "5 min idle");
        assert_eq!(app.settings.lock_minutes, 0);
        w.click(&mut app, "Lock anyway");
        assert_eq!(app.settings.lock_minutes, 5);

        chat(&mut app).dialog = Some(Dialog::Silence(Silence::Show));
        w.click(&mut app, "Turn off");
        assert!(chat(&mut app).engine.silence().is_none());
        drop(app);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The warning stays in the open app and rings in a locked one. What
    /// went out comes up once by itself.
    #[test]
    fn the_warning_stands_until_a_person_comes() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _rt = rt.enter();
        let (dir, mut app) = app("silence-warn");
        let mut w = Window::new(&app);
        chat(&mut app).engine.keep_silence(&[0], "", 7).unwrap();
        app.silence_ring();
        assert!(app.silence_rang.is_none());
        chat(&mut app).engine.data.silence.used = now() - 8 * 86_400;
        chat(&mut app).engine.tick();
        app.silence_ring();
        let rang = app.silence_rang.unwrap();
        app.silence_ring();
        assert_eq!(app.silence_rang, Some(rang), "once an hour");
        assert_eq!(chat(&mut app).status, WARNING);
        chat(&mut app).engine.person_here();
        chat(&mut app).engine.tick();
        app.silence_ring();
        assert!(app.silence_rang.is_none() && chat(&mut app).status.is_empty());

        // As the engine leaves it: off, with who got it.
        chat(&mut app).engine.stop_silence().unwrap();
        chat(&mut app).engine.data.silence.sent = vec![([1; 32], now())];
        chat(&mut app).step(true, false, false);
        let shown = w.shown(&mut app);
        assert!(shown.contains("You were silent"), "{shown}");
        w.click(&mut app, "Later");
        chat(&mut app).step(true, false, false);
        assert!(chat(&mut app).dialog.is_none(), "once");
        chat(&mut app).dialog = Some(Dialog::Silence(Silence::Show));
        w.click(&mut app, "Do not write");
        assert!(chat(&mut app).engine.silence_sent().is_empty());

        app.screen = Screen::Unlock(crate::Unlock::default());
        app.silence_due = Some(now() - 1);
        app.silence_ring();
        assert!(app.silence_rang.is_some());
        drop(app);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_mouse_that_only_moves_is_nobody() {
        use egui::Event;
        assert!(by_a_person(&[Event::Paste("x".into())]));
        let key = |repeat| Event::Key {
            key: egui::Key::A,
            physical_key: None,
            pressed: true,
            repeat,
            modifiers: egui::Modifiers::NONE,
        };
        assert!(by_a_person(&[key(false), Event::Text("a".into())]));
        assert!(!by_a_person(&[key(true), Event::Text("a".into())]));
        for e in [
            Event::PointerMoved(egui::Pos2::ZERO),
            Event::PointerGone,
            Event::WindowFocused(true),
        ] {
            assert!(!by_a_person(std::slice::from_ref(&e)), "{e:?}");
        }
    }
}
