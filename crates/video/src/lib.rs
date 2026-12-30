//! The video codec of calls (ADR-107): H.264 Constrained Baseline in two sizes.
//! Apart from the engine, so that an app without video has none of it.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, Instant};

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

/// One plane of a camera's picture: bytes from one row, and from one point,
/// to the next.
#[derive(Clone, Copy)]
pub struct Plane<'a> {
    pub bytes: &'a [u8],
    pub row: usize,
    pub point: usize,
}

impl Frame {
    /// The middle of a camera's picture, `width` × `height` in 4:2:0, at the
    /// size of `step`. `None`: a plane is shorter than it says.
    pub fn of_camera(
        step: VideoStep,
        (width, height): (usize, usize),
        [y, u, v]: [Plane; 3],
    ) -> Option<Self> {
        let (w, h) = step.size();
        // The largest part of the same shape.
        let (cut_w, cut_h) = match width * h >= height * w {
            true => (height * w / h, height),
            false => (width, width * h / w),
        };
        let (left, top) = ((width - cut_w) / 2, (height - cut_h) / 2);
        // shortcut: the nearest point, so fine lines flicker a little when the
        // camera's picture is larger; average the points if it shows.
        let plane = |p: Plane, half: usize| {
            let columns: Vec<_> = (0..w / half)
                .map(|x| (left + x * half * cut_w / w) / half * p.point)
                .collect();
            let mut out = Vec::with_capacity(w / half * (h / half));
            for row in 0..h / half {
                let row = (top + row * half * cut_h / h) / half * p.row;
                let row = p.bytes.get(row..)?;
                for &x in &columns {
                    out.push(*row.get(x)?);
                }
            }
            Some(out)
        };
        Some(Self {
            width: w,
            height: h,
            y: plane(y, 1)?,
            u: plane(u, 2)?,
            v: plane(v, 2)?,
        })
    }

    /// From the range of television, 16 to 235 (colours to 240), to the full one.
    pub fn widen(&mut self) {
        for y in &mut self.y {
            *y = ((i32::from(*y) - 16) * 255 / 219).clamp(0, 255) as u8;
        }
        for c in self.u.iter_mut().chain(&mut self.v) {
            *c = ((i32::from(*c) - 128) * 255 / 224 + 128).clamp(0, 255) as u8;
        }
    }

    /// Red, green, blue and an opaque alpha for each point: BT.601, the full
    /// range, as cameras of phones give it.
    pub fn rgba(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.y.len() * 4);
        for (n, row) in self.y.chunks(self.width).enumerate() {
            let at = n / 2 * (self.width / 2);
            for (x, &y) in row.iter().enumerate() {
                let y = i32::from(y) << 16;
                let u = i32::from(self.u[at + x / 2]) - 128;
                let v = i32::from(self.v[at + x / 2]) - 128;
                let light = |c: i32| ((y + c + (1 << 15)) >> 16).clamp(0, 255) as u8;
                out.extend([
                    light(91_881 * v),
                    light(-22_554 * u - 46_802 * v),
                    light(116_130 * u),
                    255,
                ]);
            }
        }
        out
    }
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
            turn: 0,
            slice: Zeroizing::new(slice.to_vec()),
        };
        match known(&picture) {
            true => Ok(picture),
            false => Err(CodecError),
        }
    }
}

/// The encoder of one camera, whose step can change on the way.
pub struct Film {
    fast: bool,
    encoder: Option<Encoder>,
    late: u32,
}

impl Film {
    /// A second of pictures that each took longer than their time.
    const TOO_LATE: u32 = 2 * RATE;

    pub fn new(fast: bool) -> Self {
        Self {
            fast,
            encoder: None,
            late: 0,
        }
    }

    /// `frame` has the size of `step`; `begun`: when the work on it began.
    /// `true`: this device does not keep to the time, a step down would help.
    pub fn encode(
        &mut self,
        frame: &Frame,
        (step, whole): (VideoStep, bool),
        begun: Instant,
    ) -> Result<(Picture, bool), CodecError> {
        let mut encoder = match self.encoder.take() {
            Some(e) if e.step() == step => e,
            _ => Encoder::new(step, self.fast)?,
        };
        let picture = encoder.encode(frame, whole)?;
        self.encoder = Some(encoder);
        self.late = match begun.elapsed() > Duration::from_secs(1) / RATE {
            true => self.late + 2,
            false => self.late.saturating_sub(1),
        };
        let slow = self.late >= Self::TOO_LATE;
        if slow {
            self.late = 0;
        }
        Ok((picture, slow))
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
