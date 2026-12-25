//! The voice codec of calls (ADR-098). Apart from the engine, so that an app
//! without calls has none of it.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};

use opus_decoder::OpusDecoder;
use opus_rs::{Application, OpusEncoder};
use termchat_core::CALL_VOICE;

pub const RATE: u32 = 48_000;
/// Samples in 20 ms and in the 60 ms of one packet, mono.
const FRAME: usize = 960;
pub const PACKET: usize = 3 * FRAME;
const FRAME_BYTES: usize = CALL_VOICE / 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodecError;

/// Our microphone into packets.
pub struct Encoder(OpusEncoder);

impl Encoder {
    pub fn new() -> Result<Self, CodecError> {
        let encoder = OpusEncoder::new(RATE as i32, 1, Application::Voip);
        let mut encoder = encoder.map_err(|_| CodecError)?;
        encoder.bitrate_bps = 24_000;
        // Sizes that follow the voice would tell the relay what is said.
        encoder.use_cbr = true;
        Ok(Self(encoder))
    }

    /// Samples from -1 to 1.
    pub fn encode(&mut self, pcm: &[f32; PACKET]) -> Result<[u8; CALL_VOICE], CodecError> {
        let mut out = [0; CALL_VOICE];
        for (pcm, out) in pcm.chunks(FRAME).zip(out.chunks_mut(FRAME_BYTES)) {
            // Room for more than fits, so that a longer frame shows.
            let mut frame = [0; 2 * FRAME_BYTES];
            let len = self.0.encode(pcm, FRAME, &mut frame);
            if len != Ok(FRAME_BYTES) {
                return Err(CodecError);
            }
            out.copy_from_slice(&frame[..FRAME_BYTES]);
        }
        Ok(out)
    }
}

/// The first byte of a frame of 20 ms, mono, voice up to 12 or 20 kHz: all
/// that `Encoder` makes. Other kinds of Opus never reach the decoder.
const KINDS: [u8; 2] = [104, 120];

/// A contact's packets into sound.
pub struct Decoder(OpusDecoder);

impl Decoder {
    pub fn new() -> Result<Self, CodecError> {
        let decoder = OpusDecoder::new(RATE, 1);
        decoder.map(Self).map_err(|_| CodecError)
    }

    /// Bytes a contact chose. If the codec trips over them they are lost, and
    /// it starts afresh.
    pub fn decode(&mut self, voice: &[u8; CALL_VOICE]) -> Result<[f32; PACKET], CodecError> {
        let mut out = [0.0; PACKET];
        for (frame, out) in voice.chunks(FRAME_BYTES).zip(out.chunks_mut(FRAME)) {
            if !KINDS.contains(&frame[0]) {
                return Err(CodecError);
            }
            let decoder = &mut self.0;
            // No panic is known in our copy (vendor/), but these are a
            // contact's bytes.
            let done = catch_unwind(AssertUnwindSafe(|| decoder.decode_float(frame, out, false)));
            match done {
                Ok(Ok(FRAME)) => {}
                Ok(_) => return Err(CodecError),
                Err(_) => {
                    *self = Self::new()?;
                    return Err(CodecError);
                }
            }
        }
        // Louder than loud, or no number at all.
        for s in &mut out {
            *s = if s.is_finite() {
                s.clamp(-1.0, 1.0)
            } else {
                0.0
            };
        }
        Ok(out)
    }
}

/// Packets that wait before the first is heard: the network is not even.
const START: usize = 2;
/// More than this is delay: after a stall the oldest are skipped.
const MOST: usize = 6;

/// The buffer before the speaker, which asks for a packet every 60 ms.
pub struct Player {
    decoder: Decoder,
    waiting: VecDeque<[u8; CALL_VOICE]>,
    playing: bool,
}

impl Player {
    pub fn new() -> Result<Self, CodecError> {
        Ok(Self {
            decoder: Decoder::new()?,
            waiting: VecDeque::new(),
            playing: false,
        })
    }

    pub fn push(&mut self, voice: [u8; CALL_VOICE]) {
        self.waiting.push_back(voice);
        if self.waiting.len() > MOST {
            self.waiting.drain(..=MOST - START);
        }
    }

    /// The next 60 ms; silence while there is nothing to play.
    pub fn pull(&mut self) -> [f32; PACKET] {
        self.playing = match self.playing {
            true => !self.waiting.is_empty(),
            false => self.waiting.len() >= START,
        };
        let next = self.playing.then(|| self.waiting.pop_front()).flatten();
        next.and_then(|v| self.decoder.decode(&v).ok())
            .unwrap_or([0.0; PACKET])
    }
}

#[cfg(test)]
mod tests;
