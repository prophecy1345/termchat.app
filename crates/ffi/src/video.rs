//! ADR-107: video in calls. The camera is Android's; the pictures of a contact
//! are decoded by `VideoDecoder` in the isolated process of ADR-044.

use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use termchat_core::proto::Ed25519Key;
use termchat_core::{Picture as Encoded, VideoStep};
use termchat_engine::engine::CallStage;
use termchat_engine::{CallCamera, CallScreen, Engine};
use termchat_video::{Decoder, Encoder, Frame, Plane, RATE};

use crate::{Account, Picture, Result, runtime};

/// The cameras of the call of now.
#[derive(uniffi::Record)]
pub struct VideoView {
    pub ours: bool,
    /// Theirs is on; nothing is decoded before `shown`.
    pub theirs: bool,
    pub shown: bool,
    /// Ours went off by itself: the network does not carry it.
    pub too_slow: bool,
}

impl VideoView {
    pub(crate) fn of(e: &Engine, who: &Ed25519Key, stage: CallStage) -> Option<Self> {
        if stage != CallStage::Talking || !e.video_with(who) {
            return None;
        }
        let now = e.video();
        let is = |what: fn(termchat_engine::VideoNow) -> bool| now.is_some_and(what);
        Some(Self {
            ours: is(|v| v.ours),
            theirs: is(|v| v.theirs),
            shown: is(|v| v.shown),
            too_slow: is(|v| v.too_slow),
        })
    }
}

/// What a person reads before turning video on.
#[uniffi::export]
pub fn video_notice() -> String {
    Engine::video_notice().into()
}

#[uniffi::export]
impl Account {
    /// Video in calls, off by default. The app keeps it with its settings.
    pub fn set_video(&self, on: bool) {
        let _rt = runtime().enter();
        self.lock().set_video(on);
    }

    pub fn set_camera(&self, id: u64, on: bool) -> Result<()> {
        let _rt = runtime().enter();
        Ok(self.lock().set_camera(id, on)?)
    }

    pub fn show_video(&self, id: u64, on: bool) {
        self.lock().show_video(id, on);
    }

    /// The pictures of the call of now, given once for each connection.
    pub fn call_video(&self) -> Option<Arc<CallVideo>> {
        let (line, screen) = self.lock().call_video()?;
        let camera = Camera {
            line,
            encoder: None,
            late: 0,
        };
        Some(Arc::new(CallVideo {
            camera: Mutex::new(camera),
            screen: Mutex::new(screen),
        }))
    }
}

/// One plane of a camera's picture, as `android.media.Image.Plane` has it.
#[derive(uniffi::Record)]
pub struct CameraPlane {
    pub bytes: Vec<u8>,
    pub row: u32,
    pub point: u32,
}

impl CameraPlane {
    fn plane(&self) -> Plane<'_> {
        Plane {
            bytes: &self.bytes,
            row: self.row as usize,
            point: self.point as usize,
        }
    }
}

/// A contact's picture on its way to the isolated process.
#[derive(uniffi::Record)]
pub struct VideoPicture {
    /// 1 = whole, 640 × 360, 2 = whole, 352 × 288, 0 = as the one before.
    pub step: u8,
    /// Quarter turns clockwise that put it upright, 0 to 3.
    pub turn: u8,
    pub slice: Vec<u8>,
}

struct Camera {
    line: CallCamera,
    encoder: Option<Encoder>,
    late: u32,
}

/// A second of pictures that each took longer than their time.
const TOO_LATE: u32 = 2 * RATE;

#[derive(uniffi::Object)]
pub struct CallVideo {
    camera: Mutex<Camera>,
    screen: Mutex<CallScreen>,
}

#[uniffi::export]
impl CallVideo {
    /// Whether to film this moment: the camera is on and the network keeps up.
    pub fn wants(&self) -> bool {
        let camera = self.camera.lock().unwrap_or_else(PoisonError::into_inner);
        camera.line.want().is_some()
    }

    /// One picture of the camera, 4:2:0, at most 15 a second; `turn` puts it
    /// upright. On one thread of its own.
    pub fn film(
        &self,
        width: u32,
        height: u32,
        y: CameraPlane,
        u: CameraPlane,
        v: CameraPlane,
        turn: u8,
    ) -> Result<()> {
        let begun = Instant::now();
        let mut camera = self.camera.lock().unwrap_or_else(PoisonError::into_inner);
        let Some((step, whole)) = camera.line.want() else {
            return Ok(());
        };
        let size = (width as usize, height as usize);
        let frame = Frame::of_camera(step, size, [y.plane(), u.plane(), v.plane()]);
        let frame = frame.ok_or_else(|| String::from("the camera gives a strange picture"))?;
        let broken = |_| String::from("the video codec does not work");
        let mut encoder = match camera.encoder.take() {
            Some(e) if e.step() == step => e,
            // The fast preset: on phones it keeps to the time (ADR-107).
            _ => Encoder::new(step, true).map_err(broken)?,
        };
        let mut picture = encoder.encode(&frame, whole).map_err(broken)?;
        picture.turn = turn;
        camera.line.send(&picture);
        camera.encoder = Some(encoder);
        camera.late = match begun.elapsed() > Duration::from_secs(1) / RATE {
            true => camera.late + 2,
            false => camera.late.saturating_sub(1),
        };
        if camera.late >= TOO_LATE {
            camera.late = 0;
            camera.line.slower();
        }
        Ok(())
    }

    /// The next picture of theirs, once there is one; `None`: the video is over.
    pub fn next(&self) -> Option<VideoPicture> {
        let mut screen = self.screen.lock().unwrap_or_else(PoisonError::into_inner);
        let p = screen.wait()?;
        Some(VideoPicture {
            step: match p.whole {
                None => 0,
                Some(VideoStep::High) => 1,
                Some(VideoStep::Low) => 2,
            },
            turn: p.turn,
            slice: p.slice.to_vec(),
        })
    }

    /// The last one could not be shown: they send a whole one. Not while
    /// another thread waits in `next`.
    pub fn broken(&self) {
        let screen = self.screen.lock().unwrap_or_else(PoisonError::into_inner);
        screen.broken();
    }
}

/// Decode-only, for the isolated process: no account, storage or network. The
/// decoder has a thread of its own, as it may not move between threads.
#[derive(uniffi::Object)]
pub struct VideoDecoder(Mutex<Worker>);

struct Worker {
    work: mpsc::Sender<Encoded>,
    done: mpsc::Receiver<Option<Picture>>,
}

#[uniffi::export]
impl VideoDecoder {
    #[uniffi::constructor]
    #[allow(clippy::new_without_default)] // for Kotlin
    pub fn new() -> Self {
        let (work, pictures) = mpsc::channel::<Encoded>();
        let (shown, done) = mpsc::channel();
        std::thread::spawn(move || {
            let mut decoder = Decoder::new();
            for p in pictures {
                let frame = decoder.decode(&p).ok().map(|f| Picture {
                    width: f.width as u32,
                    height: f.height as u32,
                    rgba: f.rgba(),
                });
                if shown.send(frame).is_err() {
                    break;
                }
            }
        });
        Self(Mutex::new(Worker { work, done }))
    }

    /// `None`: it cannot be shown, and neither can the next before a whole one.
    pub fn decode(&self, step: u8, slice: Vec<u8>) -> Option<Picture> {
        let whole = match step {
            0 => None,
            1 => Some(VideoStep::High),
            2 => Some(VideoStep::Low),
            _ => return None,
        };
        let picture = Encoded {
            whole,
            turn: 0,
            slice: slice.into(),
        };
        let worker = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        worker.work.send(picture).ok()?;
        worker.done.recv().ok()?
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // tests only
    use super::*;

    #[test]
    fn a_picture_goes_through_the_isolated_side() {
        let (w, h) = VideoStep::Low.size();
        let grey = |light| Frame {
            width: w,
            height: h,
            y: vec![light; w * h],
            u: vec![128; w * h / 4],
            v: vec![128; w * h / 4],
        };
        let mut encoder = Encoder::new(VideoStep::Low, true).unwrap();
        let first = encoder.encode(&grey(100), false).unwrap().slice.to_vec();
        let next = encoder.encode(&grey(180), false).unwrap().slice.to_vec();
        let decoder = VideoDecoder::new();
        assert!(decoder.decode(0, next.clone()).is_none());
        assert!(decoder.decode(3, first.clone()).is_none());
        let p = decoder.decode(2, first).unwrap();
        assert_eq!((p.width, p.height), (352, 288));
        assert!(p.rgba[0].abs_diff(100) < 4 && p.rgba[3] == 255);
        assert!(decoder.decode(0, next).unwrap().rgba[0].abs_diff(180) < 4);
        assert!(decoder.decode(2, vec![0x65; 30]).is_none());
    }
}
