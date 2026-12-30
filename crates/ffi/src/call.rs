//! ADR-098: voice calls for the app. The codec and the buffer are here; the
//! microphone, the speaker and the echo canceller are Android's.

use std::sync::{Arc, Mutex, PoisonError};

use termchat_core::CALL_VOICE;
use termchat_engine::engine::CallStage;
use termchat_engine::{CallAudio, Engine};
use termchat_voice::{Encoder, PACKET, Player};
use tokio::sync::mpsc::error::TryRecvError;

use crate::video::VideoView;
use crate::{Account, Result, runtime};

#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallState {
    /// Ours; it rings at theirs.
    Calling,
    /// Theirs; it rings here.
    Ringing,
    Connecting,
    Talking,
}

/// The call of now.
#[derive(uniffi::Record)]
pub struct CallView {
    /// For the buttons: they act on this call only.
    pub id: u64,
    pub name: String,
    pub state: CallState,
    /// Since both hear each other.
    pub seconds: Option<u64>,
    /// ADR-107; `None`: no button for it.
    pub video: Option<VideoView>,
}

/// What a person reads before turning calls on.
#[uniffi::export]
pub fn calls_notice() -> String {
    Engine::calls_notice().into()
}

#[uniffi::export]
impl Account {
    /// Calls, off by default. The app keeps it with its settings.
    pub fn set_calls(&self, on: bool) {
        let _rt = runtime().enter();
        self.lock().set_calls(on);
    }

    pub fn call(&self) -> Option<CallView> {
        let e = self.lock();
        let (key, stage) = e.call()?;
        let who = e.index(&key).map(|i| e.name(&e.data.contacts[i]));
        Some(CallView {
            id: e.call_id()?,
            name: who.unwrap_or_default(),
            state: match stage {
                CallStage::Calling => CallState::Calling,
                CallStage::Ringing => CallState::Ringing,
                CallStage::Connecting => CallState::Connecting,
                CallStage::Talking => CallState::Talking,
            },
            seconds: e.call_time().map(|t| t.as_secs()),
            video: VideoView::of(&e, &key, stage),
        })
    }

    pub fn start_call(&self, index: u32, fingerprint: String) -> Result<()> {
        self.with_contact(index, &fingerprint, |e, i| {
            let key = e.data.contacts[i].key;
            e.start_call(&key)
        })
    }

    pub fn answer_call(&self, id: u64) -> Result<()> {
        let _rt = runtime().enter();
        Ok(self.lock().answer_call(id)?)
    }

    /// Ends the call, or declines it while it rings.
    pub fn hang_up(&self, id: u64) {
        let _rt = runtime().enter();
        self.lock().hang_up_call(id);
    }

    /// The sound of the call of now, given once, when it connects.
    pub fn call_voice(&self) -> Result<Option<Arc<CallVoice>>> {
        let Some(audio) = self.lock().call_audio() else {
            return Ok(None);
        };
        Ok(Some(Arc::new(CallVoice::new(audio)?)))
    }
}

/// Android's sound as the codec takes it; `None` for a wrong size.
pub(crate) fn pcm_samples(pcm: &[u8]) -> Option<[f32; PACKET]> {
    let (samples, []) = pcm.as_chunks::<2>() else {
        return None;
    };
    let samples = <&[[u8; 2]; PACKET]>::try_from(samples).ok()?;
    Some(samples.map(|s| f32::from(i16::from_le_bytes(s)) / 32768.0))
}

pub(crate) fn pcm_bytes(sound: &[f32; PACKET]) -> Vec<u8> {
    let bytes = sound.map(|s| ((s * 32767.0) as i16).to_le_bytes());
    bytes.concat()
}

struct Mic {
    encoder: Encoder,
    line: tokio::sync::mpsc::Sender<termchat_engine::Voice>,
}

struct Speaker {
    player: Player,
    line: tokio::sync::mpsc::Receiver<(u32, termchat_engine::Voice)>,
}

/// The sound of one call: 60 ms at a time, 48 kHz, mono, 16 bit, low byte
/// first. Letting go of it ends the call.
#[derive(uniffi::Object)]
pub struct CallVoice {
    mic: Mutex<Mic>,
    speaker: Mutex<Speaker>,
}

impl CallVoice {
    fn new(audio: CallAudio) -> std::result::Result<Self, String> {
        let codec = |_| "the voice codec does not start".to_string();
        Ok(Self {
            mic: Mutex::new(Mic {
                encoder: Encoder::new().map_err(codec)?,
                line: audio.mic,
            }),
            speaker: Mutex::new(Speaker {
                player: Player::new().map_err(codec)?,
                line: audio.speaker,
            }),
        })
    }
}

#[uniffi::export]
impl CallVoice {
    /// How many bytes `say` takes and `hear` gives.
    pub fn bytes(&self) -> u32 {
        2 * PACKET as u32
    }

    /// What the microphone heard; `false` once the call is over. Not called
    /// while muted, the engine sends silence of the same size.
    pub fn say(&self, pcm: Vec<u8>) -> bool {
        let mut mic = self.mic.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(pcm) = pcm_samples(&pcm)
            && let Ok(voice) = mic.encoder.encode(&pcm)
        {
            let voice: [u8; CALL_VOICE] = voice;
            let _ = mic.line.try_send(voice.into());
        }
        !mic.line.is_closed()
    }

    /// The next 60 ms for the speaker; `None` once the call is over.
    pub fn hear(&self) -> Option<Vec<u8>> {
        let mut speaker = self.speaker.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            match speaker.line.try_recv() {
                Ok((_, voice)) => speaker.player.push(*voice),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return None,
            }
        }
        Some(pcm_bytes(&speaker.player.pull()))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // tests only
    use super::*;
    use tokio::sync::mpsc;

    /// Two apps, the line between them by hand: a tone gets through, a wrong
    /// size is ignored, and both ends see the end.
    #[test]
    fn a_tone_goes_from_one_phone_to_the_other() {
        let (mic, mut line) = mpsc::channel(16);
        let (line_in, speaker) = mpsc::channel(64);
        let voice = CallVoice::new(CallAudio { mic, speaker }).unwrap();
        let size = voice.bytes() as usize;
        assert!(voice.say(vec![0; size - 2]) && voice.say(vec![0; size + 1]));
        assert!(line.try_recv().is_err());
        let tone: Vec<u8> = (0..PACKET)
            .flat_map(|n| {
                let t = n as f32 / 48_000.0 * 300.0 * std::f32::consts::TAU;
                ((t.sin() * 10_000.0) as i16).to_le_bytes()
            })
            .collect();
        for n in 0..6 {
            assert!(voice.say(tone.clone()));
            line_in.try_send((n, line.try_recv().unwrap())).unwrap();
        }
        let loud = (0..6).filter(|_| {
            let heard = voice.hear().unwrap();
            assert_eq!(heard.len(), size);
            let peak = heard.as_chunks::<2>().0.iter();
            peak.map(|s| i16::from_le_bytes(*s).unsigned_abs()).max() > Some(5_000)
        });
        assert!(loud.count() >= 4);
        drop((line, line_in));
        assert!(!voice.say(tone) && voice.hear().is_none());
    }
}
