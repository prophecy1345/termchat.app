//! The video codec of calls (ADR-107): H.264 Constrained Baseline in two sizes.
//! Apart from the engine, so that an app without video has none of it.

use std::panic::{AssertUnwindSafe, catch_unwind};

use rusty_h264_common::YuvPlanes;
use rusty_h264_decoder::Decoder as H264Decoder;
use rusty_h264_encoder::{Encoder as H264Encoder, EncoderConfig, Preset};
use termchat_core::{MAX_PICTURE, Picture, VideoStep};
use zeroize::Zeroizing;

/// Pictures a second.
pub const RATE: u32 = 15;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodecError;

/// A picture as I420: full brightness, colours at half the width and height.
#[derive(Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: usize,
    pub height: usize,
    pub y: Vec<u8>,
    pub u: Vec<u8>,
    pub v: Vec<u8>,
}

const START: [u8; 4] = [0, 0, 0, 1];
/// The first byte of the slice of a whole picture, and of any other.
const WHOLE: u8 = 0x65;
const NEXT: u8 = 0x61;

/// The stream's headers. They never travel: each side has them, so a contact
/// chooses neither the size of a picture nor the tools of the codec.
fn headers(step: VideoStep) -> &'static [u8] {
    match step {
        VideoStep::High => &[
            0, 0, 0, 1, 0x67, 0x42, 0x40, 0x1e, 0xe5, 0x40, 0x50, 0x17, 0xfc, 0xa8, 0, 0, 0, 1,
            0x68, 0xce, 0x3c, 0x80,
        ],
        VideoStep::Low => &[
            0, 0, 0, 1, 0x67, 0x42, 0x40, 0x1e, 0xe5, 0x40, 0xb0, 0x4b, 0x20, 0, 0, 0, 1, 0x68,
            0xce, 0x3c, 0x80,
        ],
    }
}

/// Our camera into pictures.
pub struct Encoder {
    inner: H264Encoder,
    step: VideoStep,
}

impl Encoder {
    /// `fast`: half the time for a slightly worse picture.
    pub fn new(step: VideoStep, fast: bool) -> Result<Self, CodecError> {
        let (width, height) = step.size();
        let mut config = EncoderConfig::baseline(width, height);
        // Whole pictures only when asked: each is as large as several others.
        config.gop_size = u32::MAX;
        config.framerate = RATE as f32;
        // Nine tenths of what the packets carry; the rest is for whole ones.
        config.bitrate = step.packet() as u32 * 8 * RATE / 10 * 9;
        config.preset = match fast {
            true => Preset::Fast,
            false => Preset::Balanced,
        };
        let inner = H264Encoder::new(config).map_err(|_| CodecError)?;
        Ok(Self { inner, step })
    }

    pub fn step(&self) -> VideoStep {
        self.step
    }

    /// `frame` has the size of the step. The first picture is whole anyway.
    pub fn encode(&mut self, frame: &Frame, whole: bool) -> Result<Picture, CodecError> {
        // It panics on a frame shorter than it says.
        let (width, height) = self.step.size();
        let colours = width / 2 * (height / 2);
        if (frame.width, frame.height) != (width, height)
            || frame.y.len() != width * height
            || frame.u.len() != colours
            || frame.v.len() != colours
        {
            return Err(CodecError);
        }
        if whole {
            self.inner.request_keyframe();
        }
        let planes = YuvPlanes {
            width: frame.width,
            height: frame.height,
            y: &frame.y,
            u: &frame.u,
            v: &frame.v,
            stride_y: frame.width,
            stride_c: frame.width / 2,
        };
        let out = Zeroizing::new(self.inner.encode_planes(&planes).map_err(|_| CodecError)?);
        let (whole, rest) = match out.strip_prefix(headers(self.step)) {
            Some(rest) => (Some(self.step), rest),
            None => (None, out.as_slice()),
        };
        let slice = rest.strip_prefix(&START).ok_or(CodecError)?;
        let picture = Picture {
            whole,
            slice: Zeroizing::new(slice.to_vec()),
        };
        match known(&picture) {
            true => Ok(picture),
            false => Err(CodecError),
        }
    }
}

/// One slice of the two kinds `Encoder` makes, and nothing hidden behind it.
fn known(p: &Picture) -> bool {
    let first = if p.whole.is_some() { WHOLE } else { NEXT };
    p.slice.first() == Some(&first)
        && p.slice.len() <= MAX_PICTURE
        // Where the decoder would see the next unit begin.
        && !p.slice.windows(3).any(|w| w[..2] == [0, 0] && w[2] <= 2)
}

/// A contact's pictures into frames.
#[derive(Default)]
pub struct Decoder {
    /// Since the last whole picture.
    inner: Option<(H264Decoder, VideoStep)>,
}

impl Decoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Bytes a contact chose. After an error it takes only a whole picture:
    /// ask for one.
    pub fn decode(&mut self, picture: &Picture) -> Result<Frame, CodecError> {
        let before = self.inner.take();
        if !known(picture) {
            return Err(CodecError);
        }
        let (mut decoder, step, head) = match (picture.whole, before) {
            (Some(step), _) => (H264Decoder::new(), step, headers(step)),
            (None, Some((decoder, step))) => (decoder, step, &[][..]),
            (None, None) => return Err(CodecError),
        };
        let unit = Zeroizing::new([head, &START, &picture.slice].concat());
        // No panic is known in it, but these are a contact's bytes.
        let done = catch_unwind(AssertUnwindSafe(|| decoder.decode(&unit)));
        let Ok(Ok(Some(f))) = done else {
            return Err(CodecError);
        };
        let (width, height) = step.size();
        let colours = width / 2 * (height / 2);
        if (f.width, f.height) != (width, height)
            || f.y.len() != width * height
            || f.u.len() != colours
            || f.v.len() != colours
        {
            return Err(CodecError);
        }
        self.inner = Some((decoder, step));
        Ok(Frame {
            width,
            height,
            y: f.y,
            u: f.u,
            v: f.v,
        })
    }
}

#[cfg(test)]
mod tests;
