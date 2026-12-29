//! ADR-106: the windows of "If I go silent".

use termchat_engine::engine::silence::{MAX_SILENCE_CONTACTS, SILENCE_DAYS, silence_message};

use super::*;

pub(super) const WARNING: &str = "Press any key: the message you left is about to go out";
/// While the warning stands, the notification comes again.
const AGAIN: Duration = Duration::from_secs(3600);

pub enum Silence {
    /// It is on, or the message went out.
    Show,
    /// Who gets it, with the highlighted row of `silence_people`.
    To(Plan, usize),
    Write(Plan),
    /// The message as they get it, before it is on.
    Ask(Plan),
    /// The automatic lock is being switched on where the message is kept.
    Lock,
}

/// What the setup has gathered so far.
#[derive(Clone)]
pub struct Plan {
    pub to: Vec<Ed25519Key>,
    pub text: Input,
    pub days: u16,
    pub error: String,
}

impl Plan {
    pub fn message(&self) -> String {
        silence_message(self.days, &self.text)
    }
}

impl App {
    /// Warns on this device when the time ran out, also a locked one: that
    /// one knows the date from before it locked.
    pub(super) fn silence_ring(&mut self) {
        match &self.screen {
            Screen::Main(m) => self.silence_due = m.engine.silence().map(|s| s.due),
            Screen::Unlock(_) => {}
            Screen::Setup(_) => self.silence_due = None,
        }
        if self.silence_due.is_none_or(|due| engine::now() < due) {
            if self.silence_rang.take().is_some()
                && let Screen::Main(m) = &mut self.screen
                && m.status == WARNING
            {
                m.status.clear();
            }
            return;
        }
        if self.silence_rang.is_some_and(|t| t.elapsed() < AGAIN) {
            return;
        }
        let first = self.silence_rang.replace(Instant::now()).is_none();
        if first && self.settings.sound {
            notify::sound(self.settings.sound_file.as_deref());
        }
        // Whatever the setting for new messages says: this was asked for.
        notify::open_app();
        if let Screen::Main(m) = &mut self.screen {
            m.status = WARNING.into();
        }
    }
}

impl Main {
    /// The contacts that can get it.
    pub fn silence_people(&self) -> Vec<usize> {
        (0..self.engine.data.contacts.len())
            .filter(|&i| self.engine.silence_takes(i).is_ok())
            .collect()
    }

    pub(super) fn silence_open(&self, settings: &Settings) -> Popup {
        match self.engine.silence().is_some() || !self.engine.silence_sent().is_empty() {
            true => Popup::Silence(Silence::Show),
            false => self.silence_setup(settings),
        }
    }

    fn silence_setup(&self, settings: &Settings) -> Popup {
        if settings.lock_minutes != 0 {
            return Popup::Notice(format!(
                "A locked app sends nothing, and this one locks after {} min idle. First choose \"lock after: never\" in Settings.\n\nBetter still, keep the message on a computer that is always on: set it up there, then leave \"termchat daemon\" running.",
                settings.lock_minutes.clamp(1, 30)
            ));
        }
        let now = self.engine.silence_plan();
        let plan = Plan {
            to: now.map_or(Vec::new(), |p| p.to.clone()),
            text: Input::from(now.map_or("", |p| p.text.as_str())),
            days: now.map_or(7, |p| p.days),
            error: String::new(),
        };
        Popup::Silence(Silence::To(plan, 0))
    }

    pub(super) fn on_silence_key(
        &mut self,
        window: Silence,
        k: KeyEvent,
        settings: &mut Settings,
    ) -> Option<Popup> {
        let back = Popup::Settings {
            tab: 3,
            at: self.settings_rows(settings, 3).len() - 1,
        };
        let stay = |s| Some(Popup::Silence(s));
        match window {
            Silence::Show => {
                let keeps = self.engine.silence_plan().is_some();
                let on = self.engine.silence().is_some();
                match k.code {
                    KeyCode::Esc => on.then_some(back),
                    KeyCode::Char('s') if on => Some(self.silence_setup(settings)),
                    KeyCode::Char('o') if keeps => match self.engine.stop_silence() {
                        Ok(()) => Some(back),
                        Err(e) => Some(Popup::Notice(e)),
                    },
                    KeyCode::Char('b') if !self.engine.silence_sent().is_empty() => {
                        match self.engine.silence_back() {
                            Ok(()) => None,
                            Err(e) => Some(Popup::Notice(e)),
                        }
                    }
                    KeyCode::Char('d') if !self.engine.silence_sent().is_empty() => {
                        self.engine.silence_seen();
                        None
                    }
                    _ => stay(Silence::Show),
                }
            }
            Silence::To(mut plan, at) => {
                let people = self.silence_people();
                let last = people.len().saturating_sub(1);
                let at = at.min(last);
                plan.error.clear();
                match k.code {
                    KeyCode::Esc => Some(back),
                    KeyCode::Up => stay(Silence::To(plan, at.saturating_sub(1))),
                    KeyCode::Down => stay(Silence::To(plan, (at + 1).min(last))),
                    KeyCode::Enter if !plan.to.is_empty() => stay(Silence::Write(plan)),
                    KeyCode::Enter => {
                        plan.error = "Choose at least one contact.".into();
                        stay(Silence::To(plan, at))
                    }
                    KeyCode::Char(' ') => {
                        if let Some(&i) = people.get(at) {
                            let key = self.engine.data.contacts[i].key;
                            match plan.to.iter().position(|k| *k == key) {
                                Some(n) => drop(plan.to.remove(n)),
                                None if plan.to.len() == MAX_SILENCE_CONTACTS => {
                                    plan.error = format!("At most {MAX_SILENCE_CONTACTS}.");
                                }
                                None => plan.to.push(key),
                            }
                        }
                        stay(Silence::To(plan, at))
                    }
                    _ => stay(Silence::To(plan, at)),
                }
            }
            Silence::Write(mut plan) => match k.code {
                KeyCode::Esc => stay(Silence::To(plan, 0)),
                KeyCode::Tab => {
                    let n = SILENCE_DAYS.iter().position(|d| *d == plan.days);
                    let next = n.map_or(0, |n| (n + 1) % SILENCE_DAYS.len());
                    plan.days = SILENCE_DAYS[next];
                    stay(Silence::Write(plan))
                }
                _ => match plan.text.on_key(k) {
                    true => stay(Silence::Ask(plan)),
                    false => stay(Silence::Write(plan)),
                },
            },
            Silence::Ask(mut plan) => match k.code {
                KeyCode::Esc => stay(Silence::Write(plan)),
                KeyCode::Char('y') => {
                    let to: Vec<_> = (plan.to.iter())
                        .filter_map(|k| self.engine.index(k))
                        .collect();
                    match self.engine.keep_silence(&to, &plan.text, plan.days) {
                        Ok(()) => stay(Silence::Show),
                        Err(e) => {
                            plan.error = e;
                            stay(Silence::To(plan, 0))
                        }
                    }
                }
                _ => stay(Silence::Ask(plan)),
            },
            Silence::Lock => match k.code {
                KeyCode::Char('y') => {
                    settings.next_lock();
                    if let Err(e) = settings.save(&settings::path(&self.path)) {
                        self.status = format!("cannot save settings: {e}");
                    }
                    Some(Popup::Settings { tab: 4, at: 7 })
                }
                KeyCode::Esc => Some(Popup::Settings { tab: 4, at: 7 }),
                _ => stay(Silence::Lock),
            },
        }
    }
}
