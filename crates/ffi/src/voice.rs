//! ADR-099: voice messages for the app. What was said stays on this side,
//! compressed, and is wiped here; the microphone and the speaker are Android's.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use termchat_engine::voice_file::{self, MAX_PACKETS, VoicePackets};
use termchat_voice::{Decoder, Encoder};
use zeroize::Zeroizing;

use crate::call::{pcm_bytes, pcm_samples};
use crate::{Account, GONE, Result};

/// ADR-100: the hint on the microphone.
#[uniffi::export]
pub fn no_voice_please() -> String {
    termchat_engine::engine::NO_VOICE_PLEASE.into()
}

/// What a person reads before turning recording on.
#[uniffi::export]
pub fn voice_notice() -> String {
    voice_file::NOTICE.into()
}

/// How long `packets` sound, as "0:42".
#[uniffi::export]
pub fn voice_clock(packets: u32) -> String {
    voice_file::clock(packets as usize)
}

/// The most a message holds, in packets.
#[uniffi::export]
pub fn voice_most() -> u32 {
    MAX_PACKETS as u32
}

struct Said {
    encoder: Encoder,
    packets: VoicePackets,
}

/// A voice message being recorded: 60 ms at a time, as `CallVoice` takes it.
#[derive(uniffi::Object)]
pub struct VoiceRecorder(Mutex<Said>);

impl VoiceRecorder {
    fn lock(&self) -> MutexGuard<'_, Said> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn file(&self) -> std::result::Result<Zeroizing<Vec<u8>>, String> {
        voice_file::pack(&self.lock().packets).ok_or_else(|| "nothing was recorded".into())
    }
}

#[uniffi::export]
impl VoiceRecorder {
    #[uniffi::constructor]
    pub fn new() -> Result<Self> {
        let encoder = Encoder::new().map_err(|_| "the voice codec does not start".to_string())?;
        // Room for all of it: growing would leave copies behind.
        let packets = Zeroizing::new(Vec::with_capacity(MAX_PACKETS));
        Ok(Self(Mutex::new(Said { encoder, packets })))
    }

    /// What the microphone heard; `false` once it is full.
    pub fn say(&self, pcm: Vec<u8>) -> bool {
        let pcm = Zeroizing::new(pcm);
        let mut said = self.lock();
        if said.packets.len() < MAX_PACKETS
            && let Some(samples) = pcm_samples(&pcm)
            && let Ok(packet) = said.encoder.encode(&samples)
        {
            said.packets.push(packet);
        }
        said.packets.len() < MAX_PACKETS
    }

    pub fn packets(&self) -> u32 {
        self.lock().packets.len() as u32
    }

    /// To listen before it is sent.
    pub fn play(&self) -> Result<Arc<VoicePlayer>> {
        let packets = self.lock().packets.clone();
        VoicePlayer::new(packets)
    }
}

struct Reel {
    decoder: Decoder,
    voice: VoicePackets,
    at: usize,
}

/// A voice message being played, decoded packet by packet.
#[derive(uniffi::Object)]
pub struct VoicePlayer(Mutex<Reel>);

impl VoicePlayer {
    fn new(voice: VoicePackets) -> Result<Arc<Self>> {
        let decoder = decoder()?;
        let reel = Reel {
            decoder,
            voice,
            at: 0,
        };
        Ok(Arc::new(Self(Mutex::new(reel))))
    }

    fn lock(&self) -> MutexGuard<'_, Reel> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn decoder() -> std::result::Result<Decoder, String> {
    Decoder::new().map_err(|_| "the voice codec does not start".into())
}

#[uniffi::export]
impl VoicePlayer {
    pub fn packets(&self) -> u32 {
        self.lock().voice.len() as u32
    }

    /// The packet that comes next.
    pub fn at(&self) -> u32 {
        self.lock().at as u32
    }

    pub fn seek(&self, to: u32) -> Result<()> {
        let mut reel = self.lock();
        reel.decoder = decoder()?;
        reel.at = (to as usize).min(reel.voice.len());
        Ok(())
    }

    /// The next 60 ms for the speaker; `None` at the end.
    pub fn next(&self) -> Result<Option<Vec<u8>>> {
        let mut reel = self.lock();
        let Some(packet) = reel.voice.get(reel.at).copied() else {
            return Ok(None);
        };
        reel.at += 1;
        let sound = reel.decoder.decode(&packet);
        let sound = sound.map_err(|_| "it is damaged".to_string())?;
        Ok(Some(pcm_bytes(&sound)))
    }
}

#[uniffi::export]
impl Account {
    /// Received voice message `file` (its id), on a tap only.
    pub fn play_voice(
        &self,
        index: u32,
        fingerprint: String,
        file: u32,
    ) -> Result<Arc<VoicePlayer>> {
        let voice = self.with_contact(index, &fingerprint, |e, i| {
            let m = e.file_row(i, file).ok_or(GONE)?;
            e.play_voice(i, m)
        })?;
        VoicePlayer::new(voice)
    }

    pub fn play_group_voice(&self, group: u32, id: String, file: u32) -> Result<Arc<VoicePlayer>> {
        let voice = self.with_this_group(group, &id, |e, g| {
            let m = e.group_file_row(g, file).ok_or(GONE)?;
            e.play_group_voice(g, m)
        })?;
        VoicePlayer::new(voice)
    }

    /// The speaker took some of voice message `file`: it counts as heard.
    pub fn voice_heard(&self, index: u32, fingerprint: String, file: u32) -> Result<()> {
        self.with_contact(index, &fingerprint, |e, i| {
            let m = e.file_row(i, file).ok_or(GONE)?;
            e.voice_heard(i, m);
            Ok(())
        })
    }

    pub fn group_voice_heard(&self, group: u32, id: String, file: u32) -> Result<()> {
        self.with_this_group(group, &id, |e, g| {
            let m = e.group_file_row(g, file).ok_or(GONE)?;
            e.group_voice_heard(g, m);
            Ok(())
        })
    }

    /// ADR-100: contacts are asked for no voice messages; off by default. The
    /// app keeps it with its settings.
    pub fn set_no_voice(&self, on: bool) {
        let _rt = crate::runtime().enter();
        self.lock().set_no_voice(on);
    }

    /// Sends what was recorded, as `send_file` does; an error keeps it.
    pub fn send_voice(
        &self,
        index: u32,
        fingerprint: String,
        voice: Arc<VoiceRecorder>,
    ) -> Result<()> {
        let mut file = voice.file()?;
        self.with_contact(index, &fingerprint, |e, i| {
            e.send_file(i, voice_file::NAME, std::mem::take(&mut *file))
        })
    }

    pub fn send_group_voice(
        &self,
        group: u32,
        id: String,
        channel: String,
        voice: Arc<VoiceRecorder>,
    ) -> Result<()> {
        let channel = crate::channel_key(&channel)?;
        let mut file = voice.file()?;
        self.with_this_group(group, &id, |e, g| {
            let file = std::mem::take(&mut *file);
            e.send_group_file_in_channel(g, channel, voice_file::NAME, file)
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // tests only
    use super::*;
    use termchat_voice::PACKET;

    fn tone(n: usize) -> Vec<u8> {
        let wave =
            |i| (((n * PACKET + i) as f32 / 48_000.0 * 300.0 * std::f32::consts::TAU).sin()) * 0.3;
        pcm_bytes(&std::array::from_fn(wave))
    }

    fn peak(pcm: &[u8]) -> u16 {
        let samples = pcm.as_chunks::<2>().0.iter();
        let loud = samples.map(|s| i16::from_le_bytes(*s).unsigned_abs());
        loud.max().unwrap()
    }

    #[test]
    fn what_was_said_plays_from_any_place() {
        let recorder = VoiceRecorder::new().unwrap();
        assert!(recorder.file().is_err(), "nothing yet");
        // A wrong size is not taken.
        assert!(recorder.say(vec![0; 2 * PACKET - 2]) && recorder.packets() == 0);
        for n in 0..20 {
            assert!(recorder.say(tone(n)));
        }
        let file = voice_file::open(&recorder.file().unwrap()).unwrap();
        assert_eq!(file.len(), 20);
        let player = recorder.play().unwrap();
        let mut heard = 0;
        while let Some(pcm) = player.next().unwrap() {
            assert_eq!(pcm.len(), 2 * PACKET);
            heard += usize::from(peak(&pcm) > 5_000);
        }
        assert!(heard >= 18, "{heard}");
        player.seek(15).unwrap();
        assert_eq!(player.at(), 15);
        assert!(player.next().unwrap().is_some());
        player.seek(99).unwrap();
        assert_eq!((player.at(), player.packets()), (20, 20));
        assert!(player.next().unwrap().is_none());
    }

    #[test]
    fn a_full_one_takes_no_more_and_a_damaged_one_ends() {
        let recorder = VoiceRecorder::new().unwrap();
        recorder.lock().packets.resize(MAX_PACKETS - 1, [0; 180]);
        assert!(!recorder.say(tone(0)));
        assert!(!recorder.say(tone(1)));
        assert_eq!(recorder.packets(), voice_most());
        assert!(recorder.play().unwrap().next().is_err());
    }
}
