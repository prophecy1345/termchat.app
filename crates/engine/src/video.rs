//! The video of one call (ADR-107): a second connection and a room of its own.
//! With the camera on, 15 packets of one size a second, whatever it shows.
//!
//! A packet before encryption: `seen` (u32, how many of theirs came, by
//! number), flags, `first` (u16, where the first picture that begins in it
//! begins), `used` (u16), then the pictures as one stream of bytes, padded.
//! In the stream each picture has a kind and its length (u32) before it.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use termchat_core::{CallOpener, CallSealer, MAX_PICTURE, Picture, VIDEO_HEAD, VideoStep};
use termchat_proto::{CallRoom, ClientFrame, ServerFrame, VERSION};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio::time::{Instant, MissedTickBehavior, timeout};
use tokio_tungstenite::WebSocketStream;
use zeroize::Zeroizing;

use crate::relay::{Dialer, Ws, write};
use crate::voice::{SILENCE, next, reach};

/// Alone in the room at most. Who offers gives up after 20 s (`VIDEO_ANSWER`):
/// longer than that and a little more nobody comes.
const JOIN: Duration = Duration::from_secs(30);
/// Between two packets with the camera on: 15 a second.
const TICK: Duration = Duration::from_nanos(1_000_000_000 / 15);
/// With the camera off, or while the line is stuck, one packet in so many.
const IDLE: u32 = 3;
/// A packet they have not seen for so long: the line is stuck (amendment 1).
const STUCK: Duration = Duration::from_millis(1500);
/// The camera goes off after ten seconds of a stuck line at the lower step;
/// two good ticks make up for a bad one.
const GIVE_UP: u32 = 2 * 10 * 15;
/// The kind and the length before a picture.
const PREFIX: usize = 5;
/// Only the oldest counts; they may never say that they saw one.
const MOST_AWAY: usize = 1000;
const NO_PICTURE: u16 = u16::MAX;

const CAMERA: u8 = 1;
const WHOLE: u8 = 2;
const CUT: u8 = 4;
/// The bits above are the number of this camera (amendment 5).
const PRESS: u8 = 3;

/// Both directions of the video, without the network and the codec.
struct Flow {
    camera: bool,
    /// How often it was turned on, modulo 32.
    press: u8,
    step: VideoStep,
    /// The next picture has to be whole.
    whole_due: bool,
    /// The stream was cut: a packet has to say so before a new one begins.
    cut: bool,
    out: VecDeque<u8>,
    /// Where in `out` pictures begin.
    begins: VecDeque<usize>,
    /// How much of `out` is up to the end of the last whole picture.
    whole_left: usize,
    /// The packet with that end; an answer to an older one is no new request.
    whole_in: u32,
    ticks: u32,
    /// Packets of ours they have not seen.
    away: VecDeque<(u32, Instant)>,
    trouble: u32,
    too_slow: bool,

    show: bool,
    /// Changes with each `show`: what came for an earlier one is not shown.
    round: u32,
    their_camera: bool,
    their_press: u8,
    /// How many packets of theirs came, by number.
    seen: u32,
    /// Only a whole picture helps.
    lost: bool,
    /// The picture that is coming; `None`: wait for one that begins.
    coming: Option<Zeroizing<Vec<u8>>>,
}

impl Flow {
    fn new() -> Self {
        Self {
            camera: false,
            press: 0,
            step: VideoStep::High,
            whole_due: true,
            cut: false,
            out: VecDeque::new(),
            begins: VecDeque::new(),
            whole_left: 0,
            whole_in: 0,
            ticks: 0,
            away: VecDeque::new(),
            trouble: 0,
            too_slow: false,
            show: false,
            round: 0,
            their_camera: false,
            their_press: 0,
            seen: 0,
            lost: true,
            coming: None,
        }
    }

    fn set_camera(&mut self, on: bool) {
        if on == self.camera {
            return;
        }
        self.camera = on;
        self.trouble = 0;
        if on {
            self.press = (self.press + 1) % 32;
            self.step = VideoStep::High;
            self.too_slow = false;
        }
        self.restart();
    }

    /// Drops what waits; the next picture is a whole one.
    fn restart(&mut self) {
        self.out.clear();
        self.begins.clear();
        self.whole_left = 0;
        self.whole_due = true;
        self.cut = true;
    }

    /// This device is too slow for the higher step.
    fn slower(&mut self) {
        if self.camera && self.step == VideoStep::High {
            self.step = VideoStep::Low;
            self.restart();
        }
    }

    fn stuck(&self, now: Instant) -> bool {
        (self.away.front()).is_some_and(|(_, sent)| now.duration_since(*sent) > STUCK)
    }

    /// What the camera should make now; `None`: skip this moment.
    fn want(&self, now: Instant) -> Option<(VideoStep, bool)> {
        let room = self.out.len() <= self.step.packet();
        (self.camera && room && !self.stuck(now)).then_some((self.step, self.whole_due))
    }

    fn send(&mut self, p: &Picture) {
        let kind = match p.whole {
            None if !self.whole_due => 0,
            Some(step) if step == self.step => 1 + step as u8,
            // Made for what was wanted before: the ones after it need it.
            _ => return self.whole_due = true,
        };
        if !self.camera || p.slice.is_empty() || p.slice.len() > MAX_PICTURE {
            return self.whole_due = true;
        }
        self.begins.push_back(self.out.len());
        self.out.push_back(kind | (p.turn & 3) << 2);
        self.out.extend((p.slice.len() as u32).to_le_bytes());
        self.out.extend(p.slice.iter());
        if kind > 0 {
            self.whole_due = false;
            self.whole_left = self.out.len();
        }
    }

    /// One tick: the packet that goes out with `number`, if one does.
    fn packet(&mut self, number: u32, now: Instant) -> Option<Zeroizing<Vec<u8>>> {
        let stuck = self.camera && self.stuck(now);
        if stuck && self.step == VideoStep::High {
            self.slower();
        } else if self.step == VideoStep::Low {
            self.trouble = match stuck {
                true => self.trouble + 2,
                false => self.trouble.saturating_sub(1),
            };
            if self.trouble >= GIVE_UP {
                self.set_camera(false);
                self.too_slow = true;
            }
        }
        let full = self.camera && !stuck && !self.cut;
        self.ticks = self.ticks.wrapping_add(1);
        if !full && !self.cut && !self.ticks.is_multiple_of(IDLE) {
            return None;
        }
        let room = if full {
            self.step.packet() - VIDEO_HEAD
        } else {
            0
        };
        let used = room.min(self.out.len());
        let first =
            (self.begins.front().filter(|at| **at < used)).map_or(NO_PICTURE, |a| *a as u16);
        let mut flags = self.press << PRESS;
        if self.camera {
            flags |= CAMERA;
        }
        if self.cut {
            flags |= CUT;
        }
        if self.show && self.lost {
            flags |= WHOLE;
        }
        self.cut = false;
        let mut p = Zeroizing::new(Vec::with_capacity(VIDEO_HEAD + room));
        p.extend(self.seen.to_le_bytes());
        p.push(flags);
        p.extend(first.to_le_bytes());
        p.extend((used as u16).to_le_bytes());
        p.extend(self.out.drain(..used));
        p.resize(VIDEO_HEAD + room, 0);
        self.begins.retain(|at| *at >= used);
        self.begins.iter_mut().for_each(|at| *at -= used);
        if self.whole_left > 0 {
            self.whole_left = self.whole_left.saturating_sub(used);
            self.whole_in = number;
        }
        if self.away.len() < MOST_AWAY {
            self.away.push_back((number, now));
        }
        Some(p)
    }

    /// Their packet `number`, whose bytes they chose; pictures to show.
    fn heard(&mut self, number: u32, p: &[u8]) -> Vec<Picture> {
        let Some((head, data)) = p.split_first_chunk::<VIDEO_HEAD>() else {
            return Vec::new();
        };
        let [a, b, c, d, flags, f, g, h, i] = *head;
        let seen = u32::from_le_bytes([a, b, c, d]);
        let first = u16::from_le_bytes([f, g]);
        let used = usize::from(u16::from_le_bytes([h, i]));
        while self.away.front().is_some_and(|(n, _)| *n < seen) {
            self.away.pop_front();
        }
        // They may have written it before the last whole one was there.
        if flags & WHOLE != 0 && self.whole_left == 0 && seen > self.whole_in {
            self.whole_due = true;
        }
        let gap = number != self.seen;
        self.seen = number.saturating_add(1);
        self.their_camera = flags & CAMERA != 0;
        // Each camera is a press of its own (ADR-107, section 1), also when the
        // packets that said "off" were lost.
        let press = flags >> PRESS;
        if !self.their_camera || press != self.their_press {
            self.set_show(false);
        }
        self.their_press = press;
        if gap || flags & CUT != 0 || !self.show {
            self.miss();
        }
        let mut pictures = Vec::new();
        if !self.show {
            return pictures;
        }
        let Some(mut data) = data.get(..used) else {
            self.miss();
            return pictures;
        };
        if self.coming.is_none() {
            let Some(begins) = data
                .get(usize::from(first)..)
                .filter(|_| first != NO_PICTURE)
            else {
                return pictures;
            };
            data = begins;
            self.coming = Some(Zeroizing::default());
        }
        while let Some(coming) = self.coming.as_mut().filter(|_| !data.is_empty()) {
            let size = match coming.first_chunk::<PREFIX>() {
                None => PREFIX,
                Some(&[_, a, b, c, d]) => PREFIX + u32::from_le_bytes([a, b, c, d]) as usize,
            };
            let (now, rest) = data.split_at(data.len().min(size - coming.len()));
            coming.extend_from_slice(now);
            data = rest;
            let Some(&[kind, a, b, c, d]) = coming.first_chunk::<PREFIX>() else {
                continue;
            };
            let size = u32::from_le_bytes([a, b, c, d]) as usize;
            let (kind, turn) = (kind & 3, kind >> 2);
            if kind > 2 || turn > 3 || size == 0 || size > MAX_PICTURE {
                self.miss();
            } else if coming.len() == PREFIX + size {
                let whole = match kind {
                    0 => None,
                    1 => Some(VideoStep::High),
                    _ => Some(VideoStep::Low),
                };
                self.lost &= whole.is_none();
                if !self.lost {
                    let slice = Zeroizing::new(coming[PREFIX..].to_vec());
                    pictures.push(Picture { whole, turn, slice });
                }
                self.coming = Some(Zeroizing::default());
            }
        }
        pictures
    }

    fn set_show(&mut self, on: bool) {
        if on != self.show {
            self.show = on;
            self.round = self.round.wrapping_add(1);
            self.miss();
        }
    }

    fn miss(&mut self) {
        (self.coming, self.lost) = (None, true);
    }
}

/// How the video of a call is now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoNow {
    pub ours: bool,
    /// Their camera is on; nothing of it is decoded before `shown`.
    pub theirs: bool,
    pub shown: bool,
    /// Our camera went off by itself: the network does not carry it.
    pub too_slow: bool,
}

#[derive(Clone)]
pub(crate) struct Shared(Arc<Mutex<Flow>>);

impl Shared {
    pub(crate) fn new() -> Self {
        Self(Arc::new(Mutex::new(Flow::new())))
    }

    fn lock(&self) -> MutexGuard<'_, Flow> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn set_camera(&self, on: bool) {
        self.lock().set_camera(on);
    }

    pub(crate) fn show(&self, on: bool) {
        let mut flow = self.lock();
        let on = on && flow.their_camera;
        flow.set_show(on);
    }

    pub(crate) fn now(&self) -> VideoNow {
        let flow = self.lock();
        VideoNow {
            ours: flow.camera,
            theirs: flow.their_camera,
            shown: flow.show,
            too_slow: flow.too_slow,
        }
    }
}

/// The camera's end. For each picture of the camera: `want`, encode, `send`.
#[derive(Clone)]
pub struct CallCamera(Shared);

impl CallCamera {
    /// How to encode this moment, and whether as a whole picture; `None`:
    /// not at all, the camera is off or the network is behind.
    pub fn want(&self) -> Option<(VideoStep, bool)> {
        self.0.lock().want(Instant::now())
    }

    pub fn send(&self, picture: &Picture) {
        self.0.lock().send(picture);
    }

    /// Encoding takes too long here: one step down.
    pub fn slower(&self) {
        self.0.lock().slower();
    }
}

/// A picture and the round of `Flow::show` it came in.
type Shown = (u32, Picture);

/// The contact's pictures, to decode on a thread of its own.
pub struct CallScreen {
    flow: Shared,
    pictures: mpsc::Receiver<Shown>,
}

impl CallScreen {
    /// `None`: the video is over.
    pub async fn next(&mut self) -> Option<Picture> {
        loop {
            let p = self.pictures.recv().await?;
            if let Some(p) = self.wanted(p) {
                return Some(p);
            }
        }
    }

    /// Not what waited here since before **Hide**.
    fn wanted(&self, (round, p): Shown) -> Option<Picture> {
        let flow = self.flow.lock();
        (flow.show && flow.round == round).then_some(p)
    }

    /// The same for a thread outside the runtime.
    pub fn wait(&mut self) -> Option<Picture> {
        loop {
            let p = self.pictures.blocking_recv()?;
            if let Some(p) = self.wanted(p) {
                return Some(p);
            }
        }
    }

    /// The last picture did not decode: ask for a whole one.
    pub fn broken(&self) {
        self.flow.lock().miss();
    }
}

/// Pictures that wait for the decoder.
const WAITING: usize = 30;

pub(crate) fn ends(flow: &Shared) -> (CallCamera, CallScreen, mpsc::Sender<Shown>) {
    let (tx, pictures) = mpsc::channel(WAITING);
    let screen = CallScreen {
        flow: flow.clone(),
        pictures,
    };
    (CallCamera(flow.clone()), screen, tx)
}

/// Runs the video until either side leaves the room. `changed` is called when
/// `Shared::now` says something new.
pub(crate) async fn run(
    to: Dialer,
    room: CallRoom,
    keys: (CallSealer, CallOpener),
    flow: Shared,
    screen: mpsc::Sender<Shown>,
    changed: impl Fn(),
) {
    let by = Instant::now() + JOIN;
    match reach(to, by).await {
        Some(Ws::Direct(ws)) => pass(*ws, room, keys, flow, screen, changed, by).await,
        // ADR-107: no video over Tor.
        #[cfg(feature = "tor")]
        Some(Ws::Tor(_)) => None,
        None => None,
    };
}

async fn pass<S: AsyncRead + AsyncWrite + Unpin>(
    mut ws: WebSocketStream<S>,
    room: CallRoom,
    (mut ours, mut theirs): (CallSealer, CallOpener),
    flow: Shared,
    screen: mpsc::Sender<Shown>,
    changed: impl Fn(),
    by: Instant,
) -> Option<()> {
    write(&mut ws, &ClientFrame::Hello { version: VERSION }).await?;
    write(&mut ws, &ClientFrame::JoinVideo { room }).await?;
    loop {
        match next(&mut ws, by).await? {
            Some(ServerFrame::CallReady) => break,
            Some(_) => return None,
            None => {}
        }
    }
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut heard = Instant::now();
    let mut was = flow.now();
    loop {
        tokio::select! {
            frame = next(&mut ws, heard + SILENCE) => {
                heard = Instant::now();
                match frame? {
                    // One that does not open is as good as lost.
                    Some(ServerFrame::VideoPacket(p)) => if let Ok((n, p)) = theirs.open_video(&p) {
                        let mut flow = flow.lock();
                        for picture in flow.heard(n, &p) {
                            if screen.try_send((flow.round, picture)).is_err() {
                                flow.miss();
                                break;
                            }
                        }
                    },
                    Some(_) => return None,
                    None => {}
                }
            }
            _ = tick.tick() => {
                let packet = flow.lock().packet(ours.number(), Instant::now());
                if let Some(p) = packet {
                    let frame = ClientFrame::VideoPacket(ours.seal_video(&p)?);
                    timeout(SILENCE, write(&mut ws, &frame)).await.ok()??;
                }
            }
        }
        let is = flow.now();
        if is != was {
            was = is;
            changed();
        }
    }
}

/// For the fuzz target: packets of a contact, which must neither panic nor
/// make this side keep more than one picture.
#[doc(hidden)]
pub fn heard_all(packets: &[u8]) -> usize {
    let mut flow = Flow::new();
    let mut pictures = 0;
    // The first byte: how far the number jumps, and how long the packet is.
    let (mut number, mut rest) = (0u32, packets);
    while let Some((&how, more)) = rest.split_first() {
        number = number.saturating_add(u32::from(how == 0));
        let size = VIDEO_HEAD + usize::from(how);
        let (packet, more) = more.split_at(size.min(more.len()));
        flow.show = true;
        flow.their_press = packet.get(4).map_or(0, |flags| flags >> PRESS);
        pictures += flow.heard(number, packet).len();
        assert!((flow.coming.as_ref()).is_none_or(|c| c.len() < PREFIX + MAX_PICTURE));
        number = number.saturating_add(1);
        rest = more;
    }
    pictures
}

#[cfg(test)]
#[path = "video_tests.rs"]
mod tests;
