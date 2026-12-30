//! The video of a call (ADR-107): our camera into packets, their pictures onto
//! the screen. Each has a thread of its own: whatever breaks here ends the
//! video, not the call.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, ColorImage, Pos2, Rect, Shape, TextureHandle, TextureOptions};
use termchat_core::VideoStep;
use termchat_engine::{CallCamera, CallScreen};
use termchat_video::{Decoder, Film, Frame};

use crate::camera;

/// The newest picture, until the window takes it, and its quarter turns.
type Newest = Arc<Mutex<Option<(ColorImage, u8)>>>;

/// A picture on the screen.
#[derive(Default)]
struct Shown {
    newest: Newest,
    texture: Option<(TextureHandle, u8)>,
}

fn put(newest: &Newest, frame: &Frame, turn: u8) {
    let image = ColorImage::from_rgba_unmultiplied([frame.width, frame.height], &frame.rgba());
    *newest.lock().unwrap_or_else(PoisonError::into_inner) = Some((image, turn));
}

impl Shown {
    fn clear(&mut self) {
        // A new place: what a thread that ends still puts is not for us.
        *self = Self::default();
    }

    /// Over all of `area` if little is cut off, else whole. `mirror`: as a
    /// person knows their own face.
    fn paint(&mut self, ui: &egui::Ui, area: Rect, mirror: bool) {
        let new = (self.newest.lock().unwrap_or_else(PoisonError::into_inner)).take();
        if let Some((image, turn)) = new {
            match &mut self.texture {
                Some((t, was)) => {
                    t.set(image, TextureOptions::LINEAR);
                    *was = turn;
                }
                None => {
                    let t = (ui.ctx()).load_texture("call", image, TextureOptions::LINEAR);
                    self.texture = Some((t, turn));
                }
            }
        }
        let Some((texture, turn)) = &self.texture else {
            return;
        };
        let mut size = texture.size_vec2();
        if turn % 2 == 1 {
            size = size.yx();
        }
        let (x, y) = (area.width() / size.x, area.height() / size.y);
        let scale = if x.min(y) / x.max(y) >= 0.75 {
            x.max(y)
        } else {
            x.min(y)
        };
        let to = Rect::from_center_size(area.center(), size * scale);
        let mut mesh = egui::Mesh::with_texture(texture.id());
        for (n, at) in [
            to.left_top(),
            to.right_top(),
            to.right_bottom(),
            to.left_bottom(),
        ]
        .into_iter()
        .enumerate()
        {
            let mut uv = corner(n, *turn);
            if mirror {
                uv.x = 1.0 - uv.x;
            }
            mesh.vertices.push(egui::epaint::Vertex {
                pos: at,
                uv,
                color: Color32::WHITE,
            });
        }
        mesh.indices = vec![0, 1, 2, 0, 2, 3];
        ui.painter().with_clip_rect(area).add(Shape::mesh(mesh));
    }
}

/// Which corner of the picture is seen at corner `n` of the screen, both
/// clockwise from the left top one, after `turn` quarter turns clockwise.
fn corner(n: usize, turn: u8) -> Pos2 {
    let [x, y] =
        [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]][(n + 4 - usize::from(turn % 4)) % 4];
    Pos2::new(x, y)
}

struct Filming {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<Result<(), String>>,
}

/// The pictures of one connection.
pub struct Video {
    line: CallCamera,
    filming: Option<Filming>,
    ours: Shown,
    theirs: Shown,
}

impl Drop for Video {
    fn drop(&mut self) {
        self.close();
    }
}

impl Video {
    pub fn start(line: CallCamera, mut screen: CallScreen) -> Self {
        let theirs = Shown::default();
        let newest = Arc::clone(&theirs.newest);
        std::thread::spawn(move || {
            let mut decoder = Decoder::new();
            // Until the engine ends the video.
            while let Some(p) = screen.wait() {
                match decoder.decode(&p) {
                    Ok(frame) => put(&newest, &frame, p.turn),
                    Err(_) => screen.broken(),
                }
            }
        });
        Self {
            line,
            filming: None,
            ours: Shown::default(),
            theirs,
        }
    }

    fn close(&mut self) {
        if let Some(f) = self.filming.take() {
            f.stop.store(true, Relaxed);
        }
        self.ours.clear();
    }

    /// The camera follows the engine: `on` is what it says. An error is why
    /// the camera ended by itself.
    pub fn follow(&mut self, on: bool, shown: bool) -> Result<(), String> {
        if !shown {
            self.theirs.texture = None;
            (self
                .theirs
                .newest
                .lock()
                .unwrap_or_else(PoisonError::into_inner))
            .take();
        }
        if !on {
            self.close();
            return Ok(());
        }
        if let Some(f) = self.filming.take_if(|f| f.thread.is_finished()) {
            self.ours.clear();
            return Err(match f.thread.join() {
                Ok(Err(why)) => why,
                _ => "it broke".into(),
            });
        }
        if self.filming.is_none() {
            let stop = Arc::new(AtomicBool::new(false));
            let (line, newest) = (self.line.clone(), Arc::clone(&self.ours.newest));
            let theirs = Arc::clone(&stop);
            let thread = std::thread::spawn(move || film(&line, &theirs, &newest));
            self.filming = Some(Filming { stop, thread });
        }
        Ok(())
    }

    pub fn paint_ours(&mut self, ui: &egui::Ui, area: Rect) {
        self.ours.paint(ui, area, true);
    }

    pub fn paint_theirs(&mut self, ui: &egui::Ui, area: Rect) {
        self.theirs.paint(ui, area, false);
    }
}

fn film(line: &CallCamera, stop: &AtomicBool, newest: &Newest) -> Result<(), String> {
    let mut film = Film::new(false);
    let mut last: Option<Instant> = None;
    let mut broken = false;
    camera::film(stop, |shot| {
        let begun = Instant::now();
        // 15 a second; cameras give 30.
        if broken || last.is_some_and(|t| begun - t < Duration::from_millis(60)) {
            return;
        }
        last = Some(begun);
        let want = line.want();
        let step = want.map_or(VideoStep::High, |(step, _)| step);
        let mut one = || {
            let frame = shot.frame(step)?;
            put(newest, &frame, 0);
            if let Some(want) = want {
                let (picture, slow) = film.encode(&frame, want, begun).ok()?;
                line.send(&picture);
                if slow {
                    line.slower();
                }
            }
            Some(())
        };
        if one().is_none() {
            broken = true;
            stop.store(true, Relaxed);
        }
    })?;
    match broken {
        true => Err("it gives strange pictures".into()),
        false => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_turns_clockwise() {
        let at = |x, y| Pos2::new(x, y);
        assert_eq!(corner(0, 0), at(0.0, 0.0));
        // One turn: what was at the left bottom comes to the left top.
        assert_eq!(corner(0, 1), at(0.0, 1.0));
        assert_eq!(corner(1, 1), at(0.0, 0.0));
        assert_eq!(corner(0, 2), at(1.0, 1.0));
        assert_eq!(corner(0, 3), at(1.0, 0.0));
    }
}
