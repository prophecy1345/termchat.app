//! The sound of a call (ADR-098): the microphone without the speaker's echo
//! into packets, their packets into the speaker. And of a voice message
//! (ADR-099): only the microphone, or only the speaker. It runs in a thread of
//! its own: whatever breaks here ends the call, not the app.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, FromSample, Sample, SampleFormat, SizedSample, SupportedStreamConfig};
use sonora::config::{AdaptiveDigital, EchoCanceller, GainController2, NoiseSuppression};
use sonora::{AudioProcessing, Config, StreamConfig};
use termchat_core::CALL_VOICE;
use termchat_engine::CallAudio;
use termchat_engine::voice_file::{MAX_PACKETS, VoicePackets};
use termchat_voice::{Decoder, Encoder, PACKET, Player, RATE};
use zeroize::{Zeroize, Zeroizing};

/// 10 ms, what `sonora` takes at once.
const STEP: usize = RATE as usize / 100;
/// Steps thrown away after the microphone is back on: the sound card and the
/// echo canceller still hold what was said before.
const STALE: usize = 10;
/// A sound card that breaks again so soon is not opened a third time.
const STEADY: Duration = Duration::from_secs(3);

/// The sound of one call. The thread ends with the call.
pub struct Sound {
    /// How often the microphone went off and on: odd is off.
    turns: Arc<AtomicUsize>,
    thread: JoinHandle<Result<(), String>>,
}

impl Sound {
    /// Opens the microphone: only after Call or Answer.
    pub fn start(audio: CallAudio) -> Self {
        let turns = Arc::new(AtomicUsize::new(0));
        let theirs = Arc::clone(&turns);
        let thread = std::thread::spawn(move || run(audio, &theirs));
        Self { turns, thread }
    }

    pub fn muted(&self) -> bool {
        self.turns.load(Relaxed) % 2 == 1
    }

    pub fn mute(&self, on: bool) {
        if on != self.muted() {
            self.turns.fetch_add(1, Relaxed);
        }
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

fn run(mut audio: CallAudio, turns: &AtomicUsize) -> Result<(), String> {
    let mut voice = Voice::new(true)?;
    loop {
        let opened = Instant::now();
        let card = Card::open()?;
        while card.works() {
            if audio.mic.is_closed() {
                return Ok(());
            }
            while let Ok((_, packet)) = audio.speaker.try_recv() {
                voice.player.push(*packet);
            }
            while card.speaker.wants() {
                let next = voice.hear(card.speaker.rate)?;
                lock(&card.speaker.queue).extend(next);
            }
            let step = card.mic.step();
            loop {
                let turn = turns.load(Relaxed);
                let mut mic = lock(&card.mic.queue);
                if turn != voice.turn {
                    mic.clear();
                }
                if mic.len() < step {
                    break;
                }
                let said = Zeroizing::new(mic.drain(..step).collect::<Vec<f32>>());
                drop(mic);
                // The engine fills the silence, so the relay sees no pause.
                if let Some(packet) = voice.say(&said, card.mic.rate, turn)? {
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
    said: Zeroizing<Vec<f32>>,
    heard: VecDeque<f32>,
    /// `Sound::turns` as last seen, and the steps still to throw away.
    turn: usize,
    stale: usize,
}

impl Voice {
    /// `echo`: the speaker plays meanwhile.
    fn new(echo: bool) -> Result<Self, String> {
        let config = Config {
            echo_canceller: echo.then(EchoCanceller::default),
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
            // Growing would leave copies behind.
            said: Zeroizing::new(Vec::with_capacity(PACKET)),
            heard: VecDeque::new(),
            turn: 0,
            stale: 0,
        })
    }

    /// The next 10 ms of a call for a speaker of `rate`.
    fn hear(&mut self, rate: u32) -> Result<Vec<f32>, String> {
        if self.heard.len() < STEP {
            self.heard.extend(self.player.pull());
        }
        let theirs: Vec<f32> = self.heard.drain(..STEP).collect();
        self.at_rate(&theirs, rate)
    }

    /// 10 ms of ours at `RATE`, for a speaker of `rate`.
    fn at_rate(&mut self, theirs: &[f32], rate: u32) -> Result<Vec<f32>, String> {
        let (from, to) = (StreamConfig::new(RATE, 1), StreamConfig::new(rate, 1));
        let mut out = vec![0.0; to.num_frames()];
        let done =
            (self.clean).process_render_f32_with_config(&[theirs], &from, &to, &mut [&mut out]);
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

    /// The same, and a packet each time 60 ms are full. None has a sound from
    /// while the microphone was off.
    fn say(
        &mut self,
        mic: &[f32],
        rate: u32,
        turn: usize,
    ) -> Result<Option<[u8; CALL_VOICE]>, String> {
        let clean = self.cleaned(mic, rate)?;
        if turn != self.turn {
            (self.turn, self.stale) = (turn, STALE);
        }
        if turn % 2 == 1 || self.stale > 0 {
            self.stale = self
                .stale
                .saturating_sub(usize::from(turn.is_multiple_of(2)));
            self.said.clear();
            return Ok(None);
        }
        self.said.extend(clean);
        let Some(pcm) = self.said.first_chunk::<PACKET>() else {
            return Ok(None);
        };
        let packet = self.encoder.encode(pcm);
        self.said.clear();
        Ok(packet.ok())
    }
}

/// The system's microphone, open while this lives.
struct Mic {
    queue: Queue,
    rate: u32,
    works: Arc<AtomicBool>,
    stream: cpal::Stream,
}

/// What nobody took yet is wiped.
impl Drop for Mic {
    fn drop(&mut self) {
        let _ = self.stream.pause();
        let mut queue = lock(&self.queue);
        let all = queue.capacity();
        queue.resize(all, 0.0);
        let (a, b) = queue.as_mut_slices();
        a.zeroize();
        b.zeroize();
    }
}

impl Mic {
    fn open() -> Result<Self, String> {
        let input = cpal::default_host().default_input_device();
        let input = input.ok_or("no microphone found")?;
        let is = |e| format!("microphone: {e}");
        let from = input.default_input_config().map_err(is)?;
        // Over a second, the most it holds: growing would leave copies behind.
        let room = VecDeque::with_capacity(2 * from.sample_rate() as usize);
        let (queue, works) = (Arc::new(Mutex::new(room)), Arc::new(AtomicBool::new(true)));
        let q = Arc::clone(&queue);
        let stream = match from.sample_format() {
            SampleFormat::F32 => listen::<f32>(&input, &from, q, &works),
            SampleFormat::I16 => listen::<i16>(&input, &from, q, &works),
            SampleFormat::I32 => listen::<i32>(&input, &from, q, &works),
            _ => Err(ErrorKind::UnsupportedConfig.into()),
        };
        let stream = stream.map_err(is)?;
        stream.play().map_err(is)?;
        Ok(Self {
            queue,
            rate: from.sample_rate(),
            works,
            stream,
        })
    }

    fn step(&self) -> usize {
        self.rate as usize / 100
    }
}

/// The system's speaker, open while this lives.
struct Speaker {
    queue: Queue,
    rate: u32,
    /// How much it asks for at once.
    takes: Arc<AtomicUsize>,
    works: Arc<AtomicBool>,
    _stream: cpal::Stream,
}

impl Speaker {
    fn open() -> Result<Self, String> {
        let output = cpal::default_host().default_output_device();
        let output = output.ok_or("no speaker found")?;
        let is = |e| format!("speaker: {e}");
        let to = output.default_output_config().map_err(is)?;
        let (queue, takes) = (Queue::default(), Arc::new(AtomicUsize::new(0)));
        let works = Arc::new(AtomicBool::new(true));
        let (q, asks) = (Arc::clone(&queue), Arc::clone(&takes));
        let stream = match to.sample_format() {
            SampleFormat::F32 => play::<f32>(&output, &to, q, asks, &works),
            SampleFormat::I16 => play::<i16>(&output, &to, q, asks, &works),
            SampleFormat::I32 => play::<i32>(&output, &to, q, asks, &works),
            _ => Err(ErrorKind::UnsupportedConfig.into()),
        };
        let stream = stream.map_err(is)?;
        stream.play().map_err(is)?;
        Ok(Self {
            queue,
            rate: to.sample_rate(),
            takes,
            works,
            _stream: stream,
        })
    }

    /// Less is there than the card takes at once, and a little more for the
    /// time until we look again.
    fn wants(&self) -> bool {
        let enough = self.takes.load(Relaxed) + 2 * self.rate as usize / 100;
        lock(&self.queue).len() < enough
    }
}

/// Both, for a call.
struct Card {
    mic: Mic,
    speaker: Speaker,
}

impl Card {
    fn open() -> Result<Self, String> {
        let speaker = Speaker::open()?;
        let mic = Mic::open()?;
        Ok(Self { mic, speaker })
    }

    fn works(&self) -> bool {
        self.mic.works.load(Relaxed) && self.speaker.works.load(Relaxed)
    }
}

/// How long to wait for a microphone to close.
const CLOSING: Duration = Duration::from_secs(2);

/// ADR-099: a voice message being recorded. Dropped, the microphone closes
/// and what was said is wiped.
pub struct Recording {
    said: Arc<Mutex<VoicePackets>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<Result<(), String>>>,
}

impl Recording {
    /// Opens the microphone: only on a press.
    pub fn start() -> Self {
        // Room for all of it: growing would leave copies behind.
        let said = Zeroizing::new(Vec::with_capacity(MAX_PACKETS));
        let said = Arc::new(Mutex::new(said));
        let stop = Arc::new(AtomicBool::new(false));
        let (to, ends) = (Arc::clone(&said), Arc::clone(&stop));
        let thread = std::thread::spawn(move || record(&to, &ends));
        Self {
            said,
            stop,
            thread: Some(thread),
        }
    }

    /// One that said `said` already, without a microphone.
    #[cfg(test)]
    pub fn fake(said: VoicePackets) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let ends = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            while !ends.load(Relaxed) {
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(())
        });
        Self {
            said: Arc::new(Mutex::new(said)),
            stop,
            thread: Some(thread),
        }
    }

    /// How much is there.
    pub fn packets(&self) -> usize {
        packets(&self.said).len()
    }

    /// Full, or the microphone broke.
    pub fn over(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// Closes the microphone; what was said so far, and why it broke.
    pub fn end(mut self) -> (VoicePackets, Result<(), String>) {
        let end = self.close();
        (std::mem::take(&mut *packets(&self.said)), end)
    }

    /// Waits until the microphone is closed, but not for ever: a driver that
    /// hangs must not keep the app from locking. Its thread adds nothing more
    /// then, and closes the microphone as soon as it is let go.
    fn close(&mut self) -> Result<(), String> {
        self.stop.store(true, Relaxed);
        let Some(thread) = self.thread.take() else {
            return Ok(());
        };
        let until = Instant::now() + CLOSING;
        while !thread.is_finished() {
            if Instant::now() > until {
                return Err("the microphone does not answer".into());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let end = thread.join();
        end.unwrap_or_else(|_| Err("the recording broke".into()))
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        let _ = self.close();
        packets(&self.said).zeroize();
    }
}

fn packets(said: &Mutex<VoicePackets>) -> MutexGuard<'_, VoicePackets> {
    said.lock().unwrap_or_else(PoisonError::into_inner)
}

fn record(said: &Mutex<VoicePackets>, stop: &AtomicBool) -> Result<(), String> {
    let mut voice = Voice::new(false)?;
    let mic = Mic::open()?;
    let step = mic.step();
    while !stop.load(Relaxed) {
        if !mic.works.load(Relaxed) {
            return Err("the microphone stopped".into());
        }
        loop {
            let mut heard = lock(&mic.queue);
            if heard.len() < step || stop.load(Relaxed) {
                break;
            }
            let heard = Zeroizing::new(heard.drain(..step).collect::<Vec<f32>>());
            if let Some(packet) = voice.say(&heard, mic.rate, 0)? {
                let mut said = packets(said);
                said.push(packet);
                if said.len() >= MAX_PACKETS {
                    return Ok(());
                }
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

/// No place to go to in `Dials::seek`.
const NOWHERE: usize = usize::MAX;

/// What the window and the thread of a `Playing` tell each other.
struct Dials {
    stop: AtomicBool,
    paused: AtomicBool,
    /// The packet to go on from.
    seek: AtomicUsize,
    /// The packet that comes next.
    at: AtomicUsize,
    /// The sound card took some of it.
    heard: AtomicBool,
}

/// ADR-099: a voice message being played. Dropped, it is silent.
pub struct Playing {
    dials: Arc<Dials>,
    /// Packets in all.
    pub of: usize,
    thread: Option<JoinHandle<Result<(), String>>>,
}

impl Playing {
    pub fn start(voice: VoicePackets) -> Self {
        let dials = Arc::new(Dials {
            stop: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            seek: AtomicUsize::new(NOWHERE),
            at: AtomicUsize::new(0),
            heard: AtomicBool::new(false),
        });
        let (of, theirs) = (voice.len(), Arc::clone(&dials));
        let thread = std::thread::spawn(move || speak(Reel::new(voice)?, &theirs));
        Self {
            dials,
            of,
            thread: Some(thread),
        }
    }

    pub fn paused(&self) -> bool {
        self.dials.paused.load(Relaxed)
    }

    pub fn pause(&self, on: bool) {
        self.dials.paused.store(on, Relaxed);
    }

    /// The sound card took some of it.
    pub fn heard(&self) -> bool {
        self.dials.heard.load(Relaxed)
    }

    /// The packet it is at, or goes to.
    pub fn at(&self) -> usize {
        match self.dials.seek.load(Relaxed) {
            NOWHERE => self.dials.at.load(Relaxed),
            to => to,
        }
    }

    pub fn seek(&self, to: usize) {
        self.dials.seek.store(to.min(self.of), Relaxed);
    }

    pub fn over(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// Stops it; an error says why it broke.
    pub fn end(mut self) -> Result<(), String> {
        self.dials.stop.store(true, Relaxed);
        let end = self.thread.take().map(JoinHandle::join);
        let end = end.unwrap_or(Ok(Ok(())));
        end.unwrap_or_else(|_| Err("the sound broke".into()))
    }
}

impl Drop for Playing {
    fn drop(&mut self) {
        self.dials.stop.store(true, Relaxed);
    }
}

/// The packets of a voice message, decoded one by one as they are played.
struct Reel {
    voice: VoicePackets,
    decoder: Decoder,
    at: usize,
}

impl Reel {
    fn new(voice: VoicePackets) -> Result<Self, String> {
        Ok(Self {
            voice,
            decoder: Self::decoder()?,
            at: 0,
        })
    }

    fn decoder() -> Result<Decoder, String> {
        Decoder::new().map_err(|_| "the voice codec does not start".into())
    }

    fn seek(&mut self, to: usize) -> Result<(), String> {
        (self.decoder, self.at) = (Self::decoder()?, to);
        Ok(())
    }

    /// The next 60 ms; `None` at the end.
    fn next(&mut self) -> Result<Option<[f32; PACKET]>, String> {
        let Some(packet) = self.voice.get(self.at) else {
            return Ok(None);
        };
        self.at += 1;
        let sound = self.decoder.decode(packet);
        sound.map(Some).map_err(|_| "it is damaged".into())
    }
}

fn speak(mut reel: Reel, dials: &Dials) -> Result<(), String> {
    let mut voice = Voice::new(false)?;
    let speaker = Speaker::open()?;
    let mut given = false;
    while !dials.stop.load(Relaxed) {
        if !speaker.works.load(Relaxed) {
            return Err("the speaker stopped".into());
        }
        let to = dials.seek.load(Relaxed);
        if to != NOWHERE {
            reel.seek(to)?;
            lock(&speaker.queue).clear();
            given = false;
            dials.at.store(to, Relaxed);
            // Unless they moved on meanwhile.
            let _ = (dials.seek).compare_exchange(to, NOWHERE, Relaxed, Relaxed);
        }
        while !dials.paused.load(Relaxed) && speaker.wants() {
            // It wants more only when the card took what it was given.
            if given {
                dials.heard.store(true, Relaxed);
            }
            let Some(sound) = reel.next()? else {
                if lock(&speaker.queue).is_empty() {
                    return Ok(());
                }
                break;
            };
            dials.at.store(reel.at, Relaxed);
            given = true;
            for step in sound.as_chunks::<STEP>().0 {
                let step = voice.at_rate(step, speaker.rate)?;
                lock(&speaker.queue).extend(step);
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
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

    /// Audit 2026-12-25: whoever lets a recording go, by Delete or by a lock,
    /// waits until its microphone is closed; one that hangs keeps nobody.
    #[test]
    fn a_dropped_recording_waits_for_its_microphone() {
        let recording = |closes_in: Duration| {
            let (stop, closed) = (Arc::<AtomicBool>::default(), Arc::<AtomicBool>::default());
            let (ends, done) = (Arc::clone(&stop), Arc::clone(&closed));
            let thread = std::thread::spawn(move || {
                while !ends.load(Relaxed) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                std::thread::sleep(closes_in);
                done.store(true, Relaxed);
                Ok(())
            });
            let said = Arc::new(Mutex::new(Zeroizing::new(vec![[7; CALL_VOICE]; 3])));
            let kept = Arc::clone(&said);
            let thread = Some(thread);
            (Recording { said, stop, thread }, closed, kept)
        };
        let (r, closed, kept) = recording(Duration::from_millis(100));
        drop(r);
        assert!(closed.load(Relaxed) && packets(&kept).is_empty());
        let (r, closed, kept) = recording(CLOSING + Duration::from_secs(2));
        let (said, end) = r.end();
        assert!(!closed.load(Relaxed) && end.is_err());
        assert!(said.len() == 3 && packets(&kept).is_empty());
    }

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
        let mut voice = Voice::new(true).unwrap();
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

        let (mut voice, mut said, mut got) = (Voice::new(true).unwrap(), vec![], vec![]);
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
            let mut voice = Voice::new(true).unwrap();
            let mic = vec![0.1; rate as usize / 100];
            let mut packets = 0;
            for _ in 0..60 {
                assert_eq!(voice.hear(rate).unwrap().len(), mic.len(), "{rate}");
                packets += usize::from(voice.say(&mic, rate, 0).unwrap().is_some());
            }
            assert_eq!(packets, 10, "{rate}");
        }
    }

    /// Off in the middle of a packet and on again: what was said meanwhile
    /// is in no packet, not even its last steps still on their way.
    #[test]
    fn nothing_said_while_muted_gets_out() {
        let mut voice = Voice::new(true).unwrap();
        let mut theirs = Player::new().unwrap();
        let hum = |step: usize| -> Vec<f32> {
            let t = |i: usize| (step * STEP + i) as f32 / RATE as f32;
            (0..STEP)
                .map(|i| 0.5 * (t(i) * 400.0 * std::f32::consts::TAU).sin())
                .collect()
        };
        let mut say = |mic: &[f32], turn| voice.say(mic, RATE, turn).unwrap();
        for step in 0..3 {
            assert!(say(&vec![0.0; STEP], 0).is_none(), "{step}");
        }
        for step in 0..25 {
            assert!(say(&hum(step), 1).is_none());
        }
        // On again; the sound card still had 50 ms of before.
        let mut packets = Vec::new();
        for step in 25..80 {
            let mic = if step < 30 {
                hum(step)
            } else {
                vec![0.0; STEP]
            };
            packets.extend(say(&mic, 2));
        }
        assert!(packets.len() >= 6, "{}", packets.len());
        for packet in packets {
            theirs.push(packet);
            theirs.push(packet);
            assert!(loud(&theirs.pull()) < 0.001);
        }
    }

    /// The real sound card, which no build machine has:
    /// `cargo test -p termchat-desktop --release -- --ignored real_card`.
    #[test]
    #[ignore = "opens the microphone"]
    fn real_card_opens_and_runs() {
        let card = Card::open().unwrap();
        std::thread::sleep(Duration::from_secs(1));
        assert!(card.works());
        let (mic, takes) = (
            lock(&card.mic.queue).len(),
            card.speaker.takes.load(Relaxed),
        );
        println!(
            "microphone {} Hz, {mic} samples in 1 s; speaker {} Hz, {takes} at once",
            card.mic.rate, card.speaker.rate
        );
        assert!(mic > 0 && takes > 0);
    }

    /// ADR-099: what the recorder makes, from any place on; and a frame of a
    /// kind it never makes ends it.
    #[test]
    fn a_message_plays_from_any_place_and_stops_when_damaged() {
        let mut encoder = Encoder::new().unwrap();
        let said: Vec<[f32; PACKET]> = (0..40)
            .map(|p| std::array::from_fn(|i| speech(p * PACKET + i)))
            .collect();
        let mut voice: Vec<_> = said.iter().map(|p| encoder.encode(p).unwrap()).collect();
        let mut reel = Reel::new(Zeroizing::new(voice.clone())).unwrap();
        let mut all = |from: usize| {
            reel.seek(from).unwrap();
            let mut out = Vec::new();
            while let Some(sound) = reel.next().unwrap() {
                out.extend(sound);
            }
            out
        };
        for from in [0, 25, 40] {
            let out = all(from);
            assert_eq!(out.len(), (40 - from) * PACKET);
            let ours = said[from..].concat();
            assert!(from == 40 || loud(&out) > loud(&ours) / 2.0, "{from}");
        }
        voice[1] = [0; CALL_VOICE];
        let mut reel = Reel::new(Zeroizing::new(voice)).unwrap();
        assert!(reel.next().unwrap().is_some());
        assert!(reel.next().is_err());
    }

    /// The real speaker, with silence, and no microphone:
    /// `cargo test -p termchat-desktop --release -- --ignored real_speaker`.
    #[test]
    #[ignore = "opens the speaker"]
    fn real_speaker_plays_pauses_and_ends() {
        let mut encoder = Encoder::new().unwrap();
        let voice = vec![encoder.encode(&[0.0; PACKET]).unwrap(); 50];
        let playing = Playing::start(Zeroizing::new(voice));
        let wait = |ms| std::thread::sleep(Duration::from_millis(ms));
        // A busy machine opens the card late.
        for _ in 0..500 {
            if playing.at() >= 10 || playing.over() {
                break;
            }
            wait(10);
        }
        let at = playing.at();
        assert!((10..30).contains(&at) && !playing.over(), "{at}");
        assert!(playing.heard());
        playing.pause(true);
        wait(100);
        let at = playing.at();
        wait(300);
        assert_eq!(playing.at(), at);
        playing.seek(40);
        playing.pause(false);
        for _ in 0..500 {
            if playing.over() {
                break;
            }
            wait(10);
        }
        assert!(playing.over());
        assert_eq!(playing.end(), Ok(()));
    }
}
