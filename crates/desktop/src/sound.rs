//! The sound of a call (ADR-098): the microphone without the speaker's echo
//! into packets, their packets into the speaker. It runs in a thread of its
//! own: whatever breaks here ends the call, not the app.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, FromSample, Sample, SampleFormat, SizedSample, SupportedStreamConfig};
use sonora::config::{AdaptiveDigital, EchoCanceller, GainController2, NoiseSuppression};
use sonora::{AudioProcessing, Config, StreamConfig};
use termchat_engine::CallAudio;
use termchat_voice::{Encoder, PACKET, Player, RATE};

/// 10 ms, what `sonora` takes at once.
const STEP: usize = RATE as usize / 100;
/// A sound card that breaks again so soon is not opened a third time.
const STEADY: Duration = Duration::from_secs(3);

/// The sound of one call. The thread ends with the call.
pub struct Sound {
    muted: Arc<AtomicBool>,
    thread: JoinHandle<Result<(), String>>,
}

impl Sound {
    /// Opens the microphone: only after Call or Answer.
    pub fn start(audio: CallAudio) -> Self {
        let muted = Arc::new(AtomicBool::new(false));
        let quiet = Arc::clone(&muted);
        let thread = std::thread::spawn(move || run(audio, &quiet));
        Self { muted, thread }
    }

    pub fn muted(&self) -> bool {
        self.muted.load(Relaxed)
    }

    pub fn mute(&self, on: bool) {
        self.muted.store(on, Relaxed);
    }

    pub fn over(&self) -> bool {
        self.thread.is_finished()
    }

    /// Waits for the end; an error says why the sound broke.
    pub fn end(self) -> Result<(), String> {
        let end = self.thread.join();
        end.unwrap_or_else(|_| Err("the sound of the call broke".into()))
    }
}

/// Samples between a callback of the sound card and our thread, one channel.
type Queue = Arc<Mutex<VecDeque<f32>>>;

fn lock(q: &Queue) -> MutexGuard<'_, VecDeque<f32>> {
    q.lock().unwrap_or_else(PoisonError::into_inner)
}

fn run(mut audio: CallAudio, muted: &AtomicBool) -> Result<(), String> {
    let mut voice = Voice::new()?;
    loop {
        let opened = Instant::now();
        let card = Card::open()?;
        while card.works.load(Relaxed) {
            if audio.mic.is_closed() {
                return Ok(());
            }
            while let Ok((_, packet)) = audio.speaker.try_recv() {
                voice.player.push(*packet);
            }
            // As much as the card takes at once, and a little more for the
            // time until we look again.
            let enough = card.takes.load(Relaxed) + 2 * card.speaker_step();
            while lock(&card.speaker).len() < enough {
                let next = voice.hear(card.speaker_rate)?;
                lock(&card.speaker).extend(next);
            }
            let step = card.mic_rate as usize / 100;
            loop {
                let mut mic = lock(&card.mic);
                if mic.len() < step {
                    break;
                }
                let said: Vec<f32> = mic.drain(..step).collect();
                drop(mic);
                if let Some(packet) = voice.say(&said, card.mic_rate)?
                    // The engine fills the silence, so the relay sees no pause.
                    && !muted.load(Relaxed)
                {
                    let _ = audio.mic.try_send(packet.into());
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        // Headphones pulled out: on with what is there now.
        if opened.elapsed() < STEADY {
            return Err("the sound card stopped".into());
        }
    }
}

/// The way of the sound, without a sound card.
struct Voice {
    clean: AudioProcessing,
    encoder: Encoder,
    player: Player,
    /// Ours until a packet is full, theirs until it is played.
    said: Vec<f32>,
    heard: VecDeque<f32>,
}

impl Voice {
    fn new() -> Result<Self, String> {
        let config = Config {
            echo_canceller: Some(EchoCanceller::default()),
            noise_suppression: Some(NoiseSuppression::default()),
            gain_controller2: Some(GainController2 {
                adaptive_digital: Some(AdaptiveDigital::default()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let codec = |_| "the voice codec does not start".to_string();
        Ok(Self {
            clean: AudioProcessing::builder().config(config).build(),
            encoder: Encoder::new().map_err(codec)?,
            player: Player::new().map_err(codec)?,
            said: Vec::new(),
            heard: VecDeque::new(),
        })
    }

    /// The next 10 ms for a speaker of `rate`.
    fn hear(&mut self, rate: u32) -> Result<Vec<f32>, String> {
        if self.heard.len() < STEP {
            self.heard.extend(self.player.pull());
        }
        let theirs: Vec<f32> = self.heard.drain(..STEP).collect();
        let (from, to) = (StreamConfig::new(RATE, 1), StreamConfig::new(rate, 1));
        let mut out = vec![0.0; to.num_frames()];
        let done =
            (self.clean).process_render_f32_with_config(&[&theirs], &from, &to, &mut [&mut out]);
        done.map_err(|e| format!("speaker: {e}"))?;
        Ok(out)
    }

    /// 10 ms of a microphone of `rate`, without echo and noise, at `RATE`.
    fn cleaned(&mut self, mic: &[f32], rate: u32) -> Result<[f32; STEP], String> {
        let (from, to) = (StreamConfig::new(rate, 1), StreamConfig::new(RATE, 1));
        let mut out = [0.0; STEP];
        let done =
            (self.clean).process_capture_f32_with_config(&[mic], &from, &to, &mut [&mut out]);
        done.map_err(|e| format!("microphone: {e}"))?;
        Ok(out)
    }

    /// The same, and a packet each time 60 ms are full.
    fn say(
        &mut self,
        mic: &[f32],
        rate: u32,
    ) -> Result<Option<[u8; termchat_core::CALL_VOICE]>, String> {
        let clean = self.cleaned(mic, rate)?;
        self.said.extend(clean);
        let Some(pcm) = self.said.first_chunk::<PACKET>() else {
            return Ok(None);
        };
        let packet = self.encoder.encode(pcm);
        self.said.clear();
        Ok(packet.ok())
    }
}

/// The system's microphone and speaker, running while this lives.
struct Card {
    mic: Queue,
    mic_rate: u32,
    speaker: Queue,
    speaker_rate: u32,
    /// How much the speaker asks for at once.
    takes: Arc<AtomicUsize>,
    works: Arc<AtomicBool>,
    _streams: [cpal::Stream; 2],
}

impl Card {
    fn open() -> Result<Self, String> {
        let host = cpal::default_host();
        let input = host.default_input_device().ok_or("no microphone found")?;
        let output = host.default_output_device().ok_or("no speaker found")?;
        let mic_is = |e| format!("microphone: {e}");
        let speaker_is = |e| format!("speaker: {e}");
        let from = input.default_input_config().map_err(mic_is)?;
        let to = output.default_output_config().map_err(speaker_is)?;
        let (mic, speaker) = (Queue::default(), Queue::default());
        let takes = Arc::new(AtomicUsize::new(0));
        let works = Arc::new(AtomicBool::new(true));

        let q = Arc::clone(&mic);
        let mic_stream = match from.sample_format() {
            SampleFormat::F32 => listen::<f32>(&input, &from, q, &works),
            SampleFormat::I16 => listen::<i16>(&input, &from, q, &works),
            SampleFormat::I32 => listen::<i32>(&input, &from, q, &works),
            _ => Err(ErrorKind::UnsupportedConfig.into()),
        };
        let mic_stream = mic_stream.map_err(mic_is)?;
        let (q, asks) = (Arc::clone(&speaker), Arc::clone(&takes));
        let speaker_stream = match to.sample_format() {
            SampleFormat::F32 => play::<f32>(&output, &to, q, asks, &works),
            SampleFormat::I16 => play::<i16>(&output, &to, q, asks, &works),
            SampleFormat::I32 => play::<i32>(&output, &to, q, asks, &works),
            _ => Err(ErrorKind::UnsupportedConfig.into()),
        };
        let speaker_stream = speaker_stream.map_err(speaker_is)?;
        speaker_stream.play().map_err(speaker_is)?;
        mic_stream.play().map_err(mic_is)?;
        Ok(Self {
            mic,
            mic_rate: from.sample_rate(),
            speaker,
            speaker_rate: to.sample_rate(),
            takes,
            works,
            _streams: [mic_stream, speaker_stream],
        })
    }

    fn speaker_step(&self) -> usize {
        self.speaker_rate as usize / 100
    }
}

/// What the system says about a running stream.
fn watch(works: &Arc<AtomicBool>) -> impl FnMut(cpal::Error) + Send + 'static {
    let works = Arc::clone(works);
    move |e| match e.kind() {
        // It goes on by itself.
        ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied | ErrorKind::Xrun => {}
        _ => works.store(false, Relaxed),
    }
}

fn listen<T>(
    device: &cpal::Device,
    config: &SupportedStreamConfig,
    q: Queue,
    works: &Arc<AtomicBool>,
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample + Send + 'static,
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels()).max(1);
    let most = config.sample_rate() as usize;
    let heard = move |data: &[T], _: &cpal::InputCallbackInfo| {
        let mut q = lock(&q);
        // Our thread stood still for a second: that second is gone.
        if q.len() > most {
            q.clear();
        }
        q.extend(data.chunks_exact(channels).map(|frame| {
            let sum: f32 = frame.iter().map(|s| f32::from_sample(*s)).sum();
            sum / channels as f32
        }));
    };
    device.build_input_stream(config.config(), heard, watch(works), None)
}

fn play<T>(
    device: &cpal::Device,
    config: &SupportedStreamConfig,
    q: Queue,
    takes: Arc<AtomicUsize>,
    works: &Arc<AtomicBool>,
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample + FromSample<f32> + Send + 'static,
{
    let channels = usize::from(config.channels()).max(1);
    let ask = move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
        takes.store(data.len() / channels, Relaxed);
        let mut q = lock(&q);
        for frame in data.chunks_exact_mut(channels) {
            frame.fill(T::from_sample(q.pop_front().unwrap_or(0.0)));
        }
    };
    device.build_output_stream(config.config(), ask, watch(works), None)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // tests only
    use super::*;

    /// Something like a voice: a buzz of 140 Hz in syllables.
    fn speech(n: usize) -> f32 {
        let t = n as f32 / RATE as f32;
        let turn = |f: f32| (t * f * std::f32::consts::TAU).sin();
        let buzz: f32 = (1..20).map(|k| turn(140.0 * k as f32) / k as f32).sum();
        0.2 * buzz * turn(2.0).max(0.0)
    }

    fn loud(pcm: &[f32]) -> f32 {
        (pcm.iter().map(|s| s * s).sum::<f32>() / pcm.len() as f32).sqrt()
    }

    /// Theirs goes to the speaker and comes back into the microphone: they
    /// must not hear themselves. What we say has to get through.
    #[test]
    fn an_echo_goes_and_a_voice_stays() {
        let mut theirs = Encoder::new().unwrap();
        let mut voice = Voice::new().unwrap();
        let (mut room, mut echo, mut left) = (VecDeque::from(vec![0.0; 40 * 48]), vec![], vec![]);
        for step in 0..600 {
            if step % 6 == 0 {
                let pcm = std::array::from_fn(|i| speech(step * STEP + i));
                voice.player.push(theirs.encode(&pcm).unwrap());
            }
            room.extend(voice.hear(RATE).unwrap());
            let mic: Vec<f32> = room.drain(..STEP).map(|s| s * 0.3).collect();
            let clean = voice.cleaned(&mic, RATE).unwrap();
            // It takes a moment to learn the room.
            if step >= 300 {
                echo.extend(mic);
                left.extend(clean);
            }
        }
        assert!(loud(&echo) > 0.01, "{}", loud(&echo));
        assert!(
            loud(&left) < loud(&echo) / 10.0,
            "{} of {}",
            loud(&left),
            loud(&echo)
        );

        let (mut voice, mut said, mut got) = (Voice::new().unwrap(), vec![], vec![]);
        for step in 0..300 {
            voice.hear(RATE).unwrap();
            let mic: Vec<f32> = (0..STEP).map(|i| speech(step * STEP + i)).collect();
            got.extend(voice.cleaned(&mic, RATE).unwrap());
            said.extend(mic);
        }
        assert!(loud(&got) > loud(&said) / 3.0, "{}", loud(&got));
    }

    /// Sound cards of any rate; a packet for every 60 ms of the microphone.
    #[test]
    fn every_rate_makes_a_packet_each_60_ms() {
        for rate in [8_000, 16_000, 44_100, 48_000, 96_000, 192_000] {
            let mut voice = Voice::new().unwrap();
            let mic = vec![0.1; rate as usize / 100];
            let mut packets = 0;
            for _ in 0..60 {
                assert_eq!(voice.hear(rate).unwrap().len(), mic.len(), "{rate}");
                packets += usize::from(voice.say(&mic, rate).unwrap().is_some());
            }
            assert_eq!(packets, 10, "{rate}");
        }
    }

    /// The real sound card, which no build machine has:
    /// `cargo test -p termchat-desktop --release -- --ignored real_card`.
    #[test]
    #[ignore = "opens the microphone"]
    fn real_card_opens_and_runs() {
        let card = Card::open().unwrap();
        std::thread::sleep(Duration::from_secs(1));
        assert!(card.works.load(Relaxed));
        let (mic, takes) = (lock(&card.mic).len(), card.takes.load(Relaxed));
        println!(
            "microphone {} Hz, {mic} samples in 1 s; speaker {} Hz, {takes} at once",
            card.mic_rate, card.speaker_rate
        );
        assert!(mic > 0 && takes > 0);
    }
}
