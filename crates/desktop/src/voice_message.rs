//! ADR-099: recording a voice message, and playing one that came. The sound
//! itself is `sound.rs`; the microphone opens on a press and nowhere else.

use std::time::Duration;

use eframe::egui::{self, RichText};
use termchat_engine::engine::{GroupFeed, NO_VOICE_PLEASE};
use termchat_engine::icons::Icon;
use termchat_engine::voice_file::{self, MAX_PACKETS, VoicePackets, clock};

use crate::chat::{Chat, Key, Open, Pal};
use crate::sound::{Playing, Recording};
use crate::sprites;
use crate::synth::Raised;

/// The chat, or the group and its channel, a recording was begun in. It is
/// shown and sent there only.
type Place = (Option<Key>, Option<([u8; 16], GroupFeed)>);

enum Said {
    Going(Recording),
    Done(VoicePackets),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Of {
    /// Our own, before it is sent.
    Draft,
    /// The received document with this id, in the open chat.
    File(u32),
}

/// Dropped, as on lock, it is silent and what was not sent is gone.
#[derive(Default)]
pub(crate) struct Voices {
    /// The setting: recording is offered.
    pub on: bool,
    draft: Option<(Place, Said)>,
    /// The draft was on screen in this frame.
    drawn: bool,
    playing: Option<(Of, Playing)>,
}

impl Voices {
    /// Somebody talks or listens: the app does not lock itself meanwhile.
    pub fn busy(&self) -> bool {
        matches!(self.draft, Some((_, Said::Going(_))))
            || self.playing.as_ref().is_some_and(|(_, s)| !s.paused())
    }

    pub fn silence(&mut self) {
        self.playing = None;
    }

    /// How received document `id` plays now, if it does.
    pub fn plays(&self, id: u32) -> Option<&Playing> {
        let (of, playing) = self.playing.as_ref()?;
        (*of == Of::File(id)).then_some(playing)
    }
}

/// What a person did with the sound of a message.
#[derive(Clone, Copy)]
pub(crate) enum Press {
    Play,
    Pause(bool),
    Seek(usize),
}

/// Play; or, while it plays, Pause, how far it is, and a bar to move along.
pub(crate) fn controls(
    ui: &mut egui::Ui,
    p: &Pal,
    packets: usize,
    playing: Option<&Playing>,
) -> Option<Press> {
    let Some(s) = playing else {
        let play = ui.link(RichText::new("Play").color(p.accent)).clicked();
        ui.label(RichText::new(clock(packets)).color(p.dim));
        return play.then_some(Press::Play);
    };
    ui.ctx().request_repaint_after(Duration::from_millis(100));
    let label = if s.paused() { "Resume" } else { "Pause" };
    let pause = ui.link(RichText::new(label).color(p.accent)).clicked();
    let mut at = s.at();
    ui.spacing_mut().slider_width = 140.0;
    let bar = ui.add(egui::Slider::new(&mut at, 0..=s.of).show_value(false));
    let time = format!("{} of {}", clock(at), clock(s.of));
    ui.label(RichText::new(time).color(p.dim));
    match (pause, bar.changed()) {
        (true, _) => Some(Press::Pause(!s.paused())),
        (_, true) => Some(Press::Seek(at)),
        _ => None,
    }
}

#[cfg(not(test))]
fn microphone() -> Recording {
    Recording::start()
}

#[cfg(test)]
fn microphone() -> Recording {
    let _ = Recording::start; // used, but never opened by a test
    Recording::fake(VoicePackets::default())
}

impl Chat {
    fn place(&self) -> Place {
        (self.open, self.group.map(|g| (g, self.feed)))
    }

    /// Before the window is drawn, and after it.
    pub(crate) fn voice_frame(&mut self, done: bool) {
        if !done {
            self.voices.drawn = false;
        } else if !self.voices.drawn {
            // No microphone, and no sound, without its buttons on screen.
            self.stop_recording();
            (self.voices.playing).take_if(|(of, _)| *of == Of::Draft);
        }
    }

    /// `away`: the window is not on the screen. `perhaps`: it may be covered.
    pub(crate) fn voice_step(&mut self, away: bool, perhaps: bool) {
        let there = |(place, _): &(Place, Said)| match *place {
            (_, Some((id, feed))) => (self.engine.data.groups.iter())
                .find(|g| g.id == id)
                .is_some_and(|g| feed.channel().is_some_and(|c| g.channel_known(&c))),
            (key, None) => key.is_some_and(|k| self.engine.index(&k).is_some()),
        };
        let there = self.voices.draft.as_ref().is_some_and(there);
        if (!there || !self.voices.on) && self.voices.draft.take().is_some() && !there {
            self.status = "the voice message is gone with its chat".into();
        }
        self.mark_heard();
        let call = self.engine.call().is_some();
        let full = matches!(&self.voices.draft, Some((_, Said::Going(r))) if r.over());
        if away || perhaps || call || full {
            self.stop_recording();
        }
        let Some((of, playing)) = &self.voices.playing else {
            return;
        };
        let here = match of {
            Of::Draft => self.voices.draft.is_some(),
            // Its timer ran out, it was deleted, saved or discarded.
            Of::File(id) => self.voice_row(*id).is_some(),
        };
        if away || call || !here {
            self.voices.silence();
        } else if playing.over()
            && let Some((_, playing)) = self.voices.playing.take()
            && let Err(e) = playing.end()
        {
            self.status = format!("cannot play the voice message: {e}");
        }
    }

    /// ADR-099: only what was heard may make room for newer documents.
    fn mark_heard(&mut self) {
        let Some((Of::File(id), playing)) = &self.voices.playing else {
            return;
        };
        if !playing.heard() {
            return;
        }
        match (self.voice_row(*id), self.open_at()) {
            (Some(n), Some(Open::Chat(i))) => self.engine.voice_heard(i, n),
            (Some(n), Some(Open::Group(g))) => self.engine.group_voice_heard(g, n),
            _ => {}
        }
    }

    /// Where received voice message `id` is in the open chat, if it can be
    /// played.
    fn voice_row(&self, id: u32) -> Option<usize> {
        let at = self.open_at()?;
        self.msgs(at).iter().position(|m| {
            let file = m.file.as_ref().filter(|f| !m.mine && f.id == id);
            file.is_some_and(|f| f.playable().is_some())
        })
    }

    fn stop_recording(&mut self) {
        let going = |(_, said): &mut (Place, Said)| matches!(said, Said::Going(_));
        let Some((place, Said::Going(recording))) = self.voices.draft.take_if(going) else {
            return;
        };
        let (said, end) = recording.end();
        match end {
            Err(e) => self.status = format!("the recording stopped: {e}"),
            Ok(()) if said.len() >= MAX_PACKETS => {
                self.status = "the recording stopped: five minutes is the most".into();
            }
            Ok(()) => {}
        }
        if !said.is_empty() {
            self.voices.draft = Some((place, Said::Done(said)));
        }
    }

    /// The microphone, beside the formatting buttons.
    pub(crate) fn mic_button(&mut self, ui: &mut egui::Ui, p: &Pal) {
        let place = self.place();
        if !self.voices.on || self.voices.draft.as_ref().is_some_and(|(d, _)| *d == place) {
            return;
        }
        if sprites::button(ui, p, Icon::Mic, "Record a voice message").clicked() {
            self.mic_pressed();
        }
    }

    fn mic_pressed(&mut self) {
        let place = self.place();
        let refuses = |at| matches!(at, Open::Chat(i) if self.engine.refuses_voice(i));
        if self.open_at().is_some_and(refuses) {
            self.status = NO_VOICE_PLEASE.into();
        } else if self.engine.call().is_some() {
            self.status = "no voice messages during a call".into();
        } else if let Some((other, _)) = &self.voices.draft {
            let name = match other {
                (_, Some((id, _))) => (self.engine.data.groups.iter())
                    .find(|g| g.id == *id)
                    .map(|g| g.name().to_string()),
                (key, None) => (key.and_then(|k| self.engine.index(&k)))
                    .map(|i| self.engine.name(&self.engine.data.contacts[i])),
            };
            let name = termchat_engine::engine::clean_text(&name.unwrap_or_default());
            self.status = format!("a voice message in {name} waits: send or delete it first");
        } else {
            self.voices.silence();
            self.voices.draft = Some((place, Said::Going(microphone())));
            // Its buttons come with the next frame.
            self.voices.drawn = true;
        }
    }

    /// The recording of this chat, over the message box, or in its place where
    /// nothing can be sent now: it can still be heard and deleted.
    pub(crate) fn voice_bar(&mut self, ui: &mut egui::Ui, p: &Pal, at: Open, sends: bool) {
        let place = self.place();
        let Some((_, said)) = self.voices.draft.as_ref().filter(|(d, _)| *d == place) else {
            return;
        };
        self.voices.drawn = true;
        let (mut stop, mut send, mut delete, mut press) = (false, false, false, None);
        ui.horizontal_wrapped(|ui| match said {
            Said::Going(recording) => {
                ui.ctx().request_repaint_after(Duration::from_millis(100));
                sprites::icon(ui, Icon::Mic, 1.0, p.danger);
                let time = format!(
                    "Recording {} of {}",
                    clock(recording.packets()),
                    clock(MAX_PACKETS)
                );
                ui.label(RichText::new(time).color(p.danger));
                stop = ui.button("Stop").raised().clicked();
                delete = ui.button("Delete").raised().clicked();
            }
            Said::Done(said) => {
                sprites::icon(ui, Icon::Mic, 1.0, p.accent);
                ui.label("Voice message");
                let playing = self.voices.playing.as_ref();
                let playing = playing.filter(|(of, _)| *of == Of::Draft);
                press = controls(ui, p, said.len(), playing.map(|(_, s)| s));
                let button = ui.add_enabled(sends, egui::Button::new("Send"));
                send = button.raised().clicked();
                delete = ui.button("Delete").raised().clicked();
            }
        });
        if delete {
            self.voices.draft = None;
            (self.voices.playing).take_if(|(of, _)| *of == Of::Draft);
        } else if stop {
            self.stop_recording();
        } else if send {
            self.send_voice(at);
        } else if let Some(press) = press {
            self.voice_press(Of::Draft, press);
        }
    }

    fn send_voice(&mut self, at: Open) {
        let Some((_, Said::Done(said))) = &self.voices.draft else {
            return;
        };
        let file = voice_file::pack(said).ok_or_else(|| "nothing was recorded".to_string());
        let sent = file.and_then(|mut file| match at {
            Open::Chat(i) => {
                let file = std::mem::take(&mut *file);
                self.engine.send_file(i, voice_file::NAME, file)
            }
            Open::Group(g) => {
                let channel = self.write_channel(g)?;
                let file = std::mem::take(&mut *file);
                (self.engine).send_group_file_in_channel(g, channel, voice_file::NAME, file)
            }
        });
        match sent {
            Ok(()) => {
                self.voices.draft = None;
                (self.voices.playing).take_if(|(of, _)| *of == Of::Draft);
            }
            // It stays here to try again.
            Err(e) => self.status = e,
        }
    }

    /// Play, Pause or the bar under received message `n`.
    pub(crate) fn play_message(&mut self, at: Open, n: usize, press: Press) {
        if let Some(f) = self.msgs(at).get(n).and_then(|m| m.file.as_ref()) {
            self.voice_press(Of::File(f.id), press);
        }
    }

    fn voice_press(&mut self, of: Of, press: Press) {
        let playing = self.voices.playing.as_ref().filter(|(o, _)| *o == of);
        match (press, playing) {
            (Press::Pause(on), Some((_, s))) => return s.pause(on),
            (Press::Seek(to), Some((_, s))) => return s.seek(to),
            (Press::Play, _) => {}
            _ => return,
        }
        if self.engine.call().is_some() {
            self.status = "no voice messages during a call".into();
            return;
        }
        let sound = match (of, self.open_at()) {
            (Of::Draft, _) => match &self.voices.draft {
                Some((_, Said::Done(said))) => Ok(said.clone()),
                _ => return,
            },
            (Of::File(id), Some(at)) => match (self.voice_row(id), at) {
                (Some(n), Open::Chat(i)) => self.engine.play_voice(i, n),
                (Some(n), Open::Group(g)) => self.engine.play_group_voice(g, n),
                (None, _) => return,
            },
            (Of::File(_), None) => return,
        };
        // One at a time, and not into our own microphone.
        self.stop_recording();
        self.voices.silence();
        match sound {
            Ok(voice) => self.voices.playing = Some((of, Playing::start(voice))),
            Err(e) => self.status = e,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // tests only
    use super::*;
    use termchat_engine::data::{Addr, Contact, FileMsg, Group, Msg, MuteWrite, Status};
    use termchat_engine::settings::Settings;
    use termchat_engine::{Engine, Setup};
    use zeroize::Zeroizing;

    fn voice(packets: usize) -> VoicePackets {
        Zeroizing::new(vec![[7; termchat_core::CALL_VOICE]; packets])
    }

    /// Two contacts, with a voice message of 42 s from the first, and a group.
    fn chat(name: &str) -> (Chat, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("termchat-gui-{name}-{}", std::process::id()));
        let setup = Setup {
            relay_url: "ws://127.0.0.1:9/",
            onion_url: None,
            tor: false,
            nickname: "me",
            password: "correct horse battery staple violin",
        };
        let mut engine = Engine::setup(&dir.join("state"), &setup).unwrap();
        let bytes = voice_file::pack(&voice(700)).unwrap();
        for n in [1, 2] {
            let mut c = Contact {
                key: [n; 32],
                petname: Some(format!("Person {n}")),
                theirs: Some(Addr {
                    relay_url: "ws://127.0.0.1:9/".into(),
                    onion_url: None,
                    send_id: [3; 16],
                }),
                ..Contact::default()
            };
            if n == 1 {
                let size = bytes.len() as u32;
                let mut file = FileMsg::new("x.ogg", size, Some(bytes.to_vec()), None).unwrap();
                file.done = file.parts() as u16;
                let mut m = Msg::default();
                (m.file, m.status) = (Some(file), Status::Received);
                c.messages.push(m);
            }
            engine.data.push_person(c);
        }
        engine.data.groups.push(Group::default());
        let mut chat = Chat::new(engine);
        chat.select([1; 32]);
        (chat, dir)
    }

    fn shown(chat: &mut Chat) -> String {
        let (ctx, pal) = (egui::Context::default(), Pal::named("termchat"));
        Pal::fonts(&ctx);
        pal.apply(&ctx);
        let mut settings = Settings::default();
        // Twice: a panel knows its size from the frame before.
        let frames = (0..2).map(|_| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                chat.ui(ui, &pal, &mut settings);
            });
            out.textures_delta.clear();
            crate::chat::tests::texts(&out)
        });
        frames.last().unwrap()
    }

    fn held(chat: &Chat) -> Option<usize> {
        match &chat.voices.draft {
            Some((_, Said::Done(said))) => Some(said.len()),
            _ => None,
        }
    }

    #[test]
    fn a_received_one_can_be_played_with_recording_off() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _rt = rt.enter();
        let (mut chat, dir) = chat("voice-play");
        assert!(!chat.voices.on);
        let text = shown(&mut chat);
        assert!(text.contains("Play") && text.contains("0:42"), "{text}");
        let id = chat.msgs(Open::Chat(0))[0].file.as_ref().unwrap().id;
        assert_eq!(chat.voice_row(id), Some(0));
        // Discarded, there is nothing to play.
        chat.engine.discard_file(0, 0);
        assert_eq!(chat.voice_row(id), None);
        assert!(!shown(&mut chat).contains("Play"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ADR-100: the hint, and no recording; other chats record as before.
    #[test]
    fn who_takes_none_gets_a_hint_on_the_microphone() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _rt = rt.enter();
        let (mut chat, dir) = chat("voice-refused");
        chat.voices.on = true;
        chat.engine.data.contacts[0].no_voice.theirs = true;
        chat.mic_pressed();
        assert!(chat.voices.draft.is_none());
        assert_eq!(chat.status, NO_VOICE_PLEASE);
        // One recorded before they said so stays, and does not go.
        chat.voices.draft = Some((chat.place(), Said::Done(voice(20))));
        chat.status.clear();
        chat.send_voice(Open::Chat(0));
        assert_eq!(held(&chat), Some(20));
        assert_eq!(chat.status, NO_VOICE_PLEASE);
        chat.voices.draft = None;
        chat.select([2; 32]);
        chat.mic_pressed();
        assert!(chat.voices.draft.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_recording_stays_in_its_chat_and_goes_there_only() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _rt = rt.enter();
        let (mut chat, dir) = chat("voice-send");
        chat.voices.on = true;
        chat.voices.draft = Some((chat.place(), Said::Done(voice(20))));
        assert!(shown(&mut chat).contains("Voice message"));
        chat.select([2; 32]);
        assert!(!shown(&mut chat).contains("Voice message"));
        chat.select_group(0);
        assert!(!shown(&mut chat).contains("Voice message"));
        chat.voice_step(false, false);
        assert_eq!(held(&chat), Some(20), "it waits");

        // It does not go while a document is on its way, and is not lost.
        chat.select([1; 32]);
        assert!(shown(&mut chat).contains("Voice message"));
        chat.engine.send_file(0, "a.txt", vec![1]).unwrap();
        chat.send_voice(Open::Chat(0));
        assert_eq!(held(&chat), Some(20));
        assert!(!chat.status.is_empty());
        chat.engine.data.contacts[0].messages.pop();
        chat.send_voice(Open::Chat(0));
        assert_eq!(held(&chat), None);
        let sent = chat.msgs(Open::Chat(0)).last().unwrap();
        let file = sent.file.as_ref().unwrap();
        assert!(sent.mine && file.name == voice_file::NAME);
        assert_eq!(
            *voice_file::open(file.data.as_ref().unwrap()).unwrap(),
            *voice(20)
        );

        // The switch off, or the chat gone: so is the recording.
        chat.voices.draft = Some((chat.place(), Said::Done(voice(3))));
        chat.voices.on = false;
        chat.voice_step(false, false);
        assert_eq!(held(&chat), None);
        chat.voices.on = true;
        let gone = (Some([9; 32]), None);
        chat.voices.draft = Some((gone, Said::Done(voice(3))));
        chat.voice_step(false, false);
        assert_eq!(held(&chat), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The press itself, in a real frame: the buttons come one frame later, and
    /// the microphone must not close before them.
    #[test]
    fn a_press_starts_a_recording_that_goes_on() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _rt = rt.enter();
        let (mut chat, dir) = chat("voice-press");
        chat.voices.on = true;
        let (ctx, pal) = (egui::Context::default(), Pal::named("termchat"));
        Pal::fonts(&ctx);
        pal.apply(&ctx);
        ctx.enable_accesskit();
        let mut settings = Settings::default();
        let mut frame = |chat: &mut Chat, events| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                chat.ui(ui, &pal, &mut settings);
            });
            out.textures_delta.clear();
            out
        };
        frame(&mut chat, vec![]);
        let out = frame(&mut chat, vec![]);
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        let mic = |n: &egui::accesskit::Node| n.label() == Some("Record a voice message");
        let at = nodes.iter().find(|(_, n)| mic(n)).unwrap().1.bounds();
        let at = at.unwrap();
        let pos = egui::pos2((at.x0 + at.x1) as f32 / 2.0, (at.y0 + at.y1) as f32 / 2.0);
        for pressed in [true, false] {
            let press = egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            frame(&mut chat, vec![egui::Event::PointerMoved(pos), press]);
        }
        assert!(chat.voices.busy(), "closed in the frame of the press");
        for _ in 0..2 {
            frame(&mut chat, vec![]);
            chat.voice_step(false, false);
        }
        assert!(chat.voices.busy());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Muted in the group meanwhile: it can be deleted, though not sent.
    #[test]
    fn a_recording_shows_where_nothing_can_be_sent() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _rt = rt.enter();
        let (mut chat, dir) = chat("voice-muted");
        chat.voices.on = true;
        chat.select_group(0);
        chat.voices.draft = Some((chat.place(), Said::Done(voice(20))));
        let me = chat.engine.me();
        chat.engine.data.groups[0].mutes.push(MuteWrite {
            member: me,
            by: [9; 32],
            list_no: 1,
            at: 1,
            until: Some(u64::MAX / 2),
        });
        let text = shown(&mut chat);
        assert!(
            text.contains("Voice message") && text.contains("Delete"),
            "{text}"
        );
        assert!(!text.contains("SEND"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Another chat, or the window away: the microphone is closed as soon as its buttons are not on screen, and nothing is lost.
    #[test]
    fn no_microphone_without_its_buttons() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _rt = rt.enter();
        let (mut chat, dir) = chat("voice-hidden");
        chat.voices.on = true;
        let begin = |chat: &mut Chat| {
            let going = Said::Going(Recording::fake(voice(20)));
            chat.voices.draft = Some((chat.place(), going));
            assert!(chat.voices.busy());
        };
        begin(&mut chat);
        let text = shown(&mut chat);
        assert!(text.contains("Recording 0:02 of 5:00"), "{text}");
        chat.voice_step(false, false);
        assert_eq!(held(&chat), None, "still going");
        chat.select([2; 32]);
        shown(&mut chat);
        assert_eq!(held(&chat), Some(20));

        // It may be covered, and nobody tells: closed as well.
        begin(&mut chat);
        chat.voice_step(false, true);
        assert_eq!(held(&chat), Some(20));

        begin(&mut chat);
        chat.voice_step(true, false);
        assert_eq!(held(&chat), Some(20));
        assert!(!chat.voices.busy());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
