//! The computer's own camera (ADR-107, amendment 4), through the system's own
//! service. It is open only while `film` runs.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use termchat_core::VideoStep;
use termchat_video::{Frame, Plane};

#[cfg(target_os = "linux")]
#[path = "camera/linux.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
#[path = "camera/macos.rs"]
mod platform;
#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
#[path = "camera/windows.rs"]
mod platform;

/// The smallest picture that is enough for a call.
const ENOUGH: (u32, u32) = (640, 360);
/// A camera that gives nothing for so long does not work.
const SILENT: Duration = Duration::from_secs(10);

/// One picture of the camera, while the system lends it.
pub struct Shot<'a> {
    size: (usize, usize),
    planes: [Plane<'a>; 3],
    /// Its numbers go from 16 to 235, as on television, not from 0 to 255.
    narrow: bool,
}

impl<'a> Shot<'a> {
    /// Brightness, then both colours by turns, at half the width and height.
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    fn nv12(
        size: (usize, usize),
        (y, y_row): (&'a [u8], usize),
        (uv, uv_row): (&'a [u8], usize),
        narrow: bool,
    ) -> Self {
        let colour = |bytes| Plane {
            bytes,
            row: uv_row,
            point: 2,
        };
        let light = Plane {
            bytes: y,
            row: y_row,
            point: 1,
        };
        let planes = [light, colour(uv), colour(uv.get(1..).unwrap_or_default())];
        Self {
            size,
            planes,
            narrow,
        }
    }

    /// Two points in four bytes: light, blue, light, red.
    #[cfg(any(target_os = "linux", test))]
    fn yuyv(size: (usize, usize), bytes: &'a [u8], row: usize) -> Self {
        // Every second row of the colours, as 4:2:0 has them.
        let colour = |at: usize| Plane {
            bytes: bytes.get(at..).unwrap_or_default(),
            row: row * 2,
            point: 4,
        };
        let light = Plane {
            bytes,
            row,
            point: 2,
        };
        Self {
            size,
            planes: [light, colour(1), colour(3)],
            narrow: true,
        }
    }

    /// `None`: it is shorter than the camera says.
    pub fn frame(&self, step: VideoStep) -> Option<Frame> {
        let mut frame = Frame::of_camera(step, self.size, self.planes)?;
        if self.narrow {
            frame.widen();
        }
        Some(frame)
    }
}

/// Gives each picture of the default camera to `take`, until `stop`. An error
/// says why there is no picture; the camera is closed either way.
pub fn film(stop: &AtomicBool, mut take: impl FnMut(&Shot)) -> Result<(), String> {
    // Off and on again at once: the camera before this one has to close first,
    // or Linux and Windows say that another program uses it.
    static OPEN: Mutex<()> = Mutex::new(());
    let _open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
    if stop.load(Relaxed) {
        return Ok(());
    }
    platform::film(&|| stop.load(Relaxed), &mut take)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // tests only
    use super::*;

    /// Waits for the one before, and does not open for a press taken back.
    #[test]
    fn a_camera_not_wanted_any_more_stays_closed() {
        let taken = film(&AtomicBool::new(true), |_| panic!("it opened"));
        assert_eq!(taken, Ok(()));
    }

    #[test]
    fn a_yuyv_picture_keeps_its_places_and_colours() {
        // The left half dark and blue, the right half light and red.
        let (w, h, row) = (640, 480, 640 * 2 + 32);
        let mut bytes = vec![0; row * h];
        for line in bytes.chunks_mut(row) {
            for (x, two) in line[..w * 2].chunks_mut(4).enumerate() {
                let right = x * 2 >= w / 2;
                two.copy_from_slice(if right {
                    &[235, 16, 235, 240]
                } else {
                    &[16, 240, 16, 16]
                });
            }
        }
        let frame = Shot::yuyv((w, h), &bytes, row)
            .frame(VideoStep::High)
            .unwrap();
        let (last, half) = (frame.y.len() - 1, frame.u.len() - 1);
        assert_eq!((frame.y[0], frame.y[last]), (0, 255));
        assert!(frame.u[0] > 253 && frame.u[half] < 2);
        assert!(frame.v[0] < 2 && frame.v[half] > 253);
        let cut = Shot::yuyv((w, h), &bytes[..row * h / 2], row);
        assert!(cut.frame(VideoStep::High).is_none());
    }
}
