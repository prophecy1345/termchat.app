#![allow(clippy::unwrap_used)] // tests only

use super::*;

fn picture(n: usize, size: usize, whole: Option<VideoStep>) -> Picture {
    let slice = (0..size).map(|i| (i * 7 + n) as u8).collect::<Vec<_>>();
    Picture {
        whole,
        turn: (n % 4) as u8,
        slice: Zeroizing::new(slice),
    }
}

/// Two sides and a line between them that a test can break.
struct Pair {
    a: Flow,
    b: Flow,
    numbers: [u32; 2],
    now: Instant,
    made: usize,
}

impl Pair {
    /// Alice's camera is on and bob watches.
    fn new() -> Self {
        let mut p = Self {
            a: Flow::new(),
            b: Flow::new(),
            numbers: [0; 2],
            now: Instant::now(),
            made: 0,
        };
        p.a.set_camera(true);
        (p.b.show, p.b.their_press) = (true, p.a.press);
        p
    }

    /// Alice's camera makes a picture of `size`, if it should.
    fn film(&mut self, size: usize) -> Option<Picture> {
        let (step, whole) = self.a.want(self.now)?;
        self.made += 1;
        let p = picture(self.made, size, whole.then_some(step));
        self.a.send(&p);
        Some(p)
    }

    /// One tick; `to_b`, `to_a`: what the line carries. Alice's packet size.
    fn tick(&mut self, to_b: bool, to_a: bool) -> (Option<usize>, Vec<Picture>) {
        self.now += TICK;
        let mut came = Vec::new();
        let ours = self.a.packet(self.numbers[0], self.now);
        if let Some(p) = &ours {
            if to_b {
                came = self.b.heard(self.numbers[0], p);
            }
            self.numbers[0] += 1;
        }
        if let Some(p) = self.b.packet(self.numbers[1], self.now) {
            if to_a {
                self.a.heard(self.numbers[1], &p);
            }
            self.numbers[1] += 1;
        }
        (ours.map(|p| p.len()), came)
    }
}

#[test]
fn pictures_of_any_size_come_whole_and_in_order() {
    let mut p = Pair::new();
    let (mut sent, mut came) = (Vec::new(), Vec::new());
    for _ in 0..200 {
        let size = [20_000, 1, 40, 3186, 3191, 6000, 2][sent.len() % 7];
        sent.extend(p.film(size));
        came.extend(p.tick(true, true).1);
    }
    for _ in 0..20 {
        came.extend(p.tick(true, true).1);
    }
    assert!(sent.len() > 60);
    assert!(sent == came, "{} of {}", came.len(), sent.len());
    assert_eq!(sent[0].whole, Some(VideoStep::High));
    assert!(sent[1..].iter().all(|p| p.whole.is_none()));
}

/// Rule of ADR-107, section 4: the sizes say nothing about the picture.
#[test]
fn packets_have_one_size_whatever_the_camera_sees() {
    for size in [1, 900, 50_000] {
        let mut p = Pair::new();
        p.tick(true, true);
        for _ in 0..100 {
            p.film(size);
            assert_eq!(p.tick(true, true).0, Some(3200));
        }
        // The encoder made too much: some moments are left out.
        assert!(p.a.out.len() <= 3200 + PREFIX + size);
    }
    // Off: small ones, a third as many.
    let mut p = Pair::new();
    p.a.set_camera(false);
    let sizes: Vec<_> = (0..31).filter_map(|_| p.tick(true, true).0).collect();
    assert!(sizes.iter().all(|s| *s == VIDEO_HEAD));
    assert!((10..=11).contains(&sizes.len()), "{}", sizes.len());
}

/// A packet is lost: nothing broken is shown, and a whole picture comes, once.
#[test]
fn after_a_gap_comes_one_whole_picture() {
    let mut p = Pair::new();
    let (mut whole, mut last) = (0, 0);
    for n in 0..150 {
        whole += usize::from(p.film(4000).is_some_and(|p| p.whole.is_some()));
        for got in p.tick(n != 50, true).1 {
            let made = (1..=p.made).find(|m| got == picture(*m, 4000, got.whole));
            assert!(made.unwrap() > last);
            last = made.unwrap();
        }
    }
    assert_eq!(whole, 2);
    assert!(!p.b.lost && last > p.made - 5);
}

#[test]
fn nothing_is_taken_before_show() {
    let mut p = Pair::new();
    p.b.show = false;
    for _ in 0..30 {
        p.film(3000);
        assert!(p.tick(true, true).1.is_empty());
        assert!(p.b.coming.is_none());
    }
    assert!(p.b.their_camera);
    p.b.show = true;
    let mut came = Vec::new();
    for _ in 0..15 {
        p.film(3000);
        came.extend(p.tick(true, true).1);
    }
    assert!(came.len() > 8 && came[0].whole.is_some());
}

/// The camera goes off and on between two packets: a new stream, and a new
/// press on Show, though nobody heard that it was off (amendment 5).
#[test]
fn a_new_camera_starts_a_new_stream() {
    let mut p = Pair::new();
    p.film(10_000);
    p.tick(true, true);
    p.tick(true, true);
    p.a.set_camera(false);
    p.a.set_camera(true);
    let sent = p.film(500).unwrap();
    assert!(p.b.their_camera && p.b.show);
    assert!(p.tick(true, true).1.is_empty());
    assert!(p.b.their_camera && !p.b.show);
    p.b.set_show(true);
    let mut came = Vec::new();
    for _ in 0..5 {
        came.extend(p.tick(true, true).1);
    }
    assert!(came == [sent]);
    // Off for real: the next time they press Show again.
    p.a.set_camera(false);
    p.tick(true, true);
    assert!(!p.b.their_camera && !p.b.show);
    p.a.set_camera(true);
    p.film(500);
    for _ in 0..5 {
        assert!(p.tick(true, true).1.is_empty());
    }
}

/// Amendment 1: a pause, a step down, then off; a short trouble costs a step.
#[test]
fn a_stuck_line_ends_the_camera_and_a_short_one_does_not() {
    let mut p = Pair::new();
    let run = |p: &mut Pair, ticks: usize, open: bool| {
        for _ in 0..ticks {
            p.film(2000);
            p.tick(open, open);
        }
    };
    run(&mut p, 60, true);
    assert_eq!(p.a.step, VideoStep::High);
    run(&mut p, 30, false);
    assert_eq!(p.a.step, VideoStep::Low);
    assert!(p.a.camera && p.film(1).is_none());
    // Paused: a few small packets ask whether it is over.
    let small: Vec<_> = (0..30).filter_map(|_| p.tick(false, false).0).collect();
    assert_eq!(small, [VIDEO_HEAD; 10]);
    run(&mut p, 60, true);
    assert!(p.a.camera && p.film(1).is_some() && !p.b.lost);
    assert_eq!(p.tick(true, true).0, Some(1600));
    run(&mut p, 200, false);
    assert!(!p.a.camera && p.a.too_slow);
    p.a.set_camera(true);
    assert!(p.a.step == VideoStep::High && !p.a.too_slow);
}

#[test]
fn a_slow_device_goes_one_step_down() {
    let mut p = Pair::new();
    p.film(2000);
    p.tick(true, true);
    p.a.slower();
    p.a.slower();
    // Not a new camera: nobody presses Show again.
    assert!(p.a.camera && p.a.press == p.b.their_press);
    let mut came = Vec::new();
    for _ in 0..6 {
        p.film(2000);
        came.extend(p.tick(true, true).1);
    }
    assert_eq!(came[0].whole, Some(VideoStep::Low));
}

/// A picture encoded for a step that changed meanwhile would not decode.
#[test]
fn a_picture_nobody_wants_now_is_dropped() {
    let mut p = Pair::new();
    p.a.send(&picture(1, 50, None));
    p.a.send(&picture(1, 50, Some(VideoStep::Low)));
    p.a.send(&picture(1, MAX_PICTURE + 1, Some(VideoStep::High)));
    p.a.send(&picture(1, 0, Some(VideoStep::High)));
    assert!(p.a.out.is_empty() && p.a.whole_due);
    p.a.send(&picture(1, 50, Some(VideoStep::High)));
    assert!(!p.a.out.is_empty() && !p.a.whole_due);
}

/// Bytes a contact chose: no panic, nothing shown, nothing large kept.
#[test]
fn strange_packets_do_nothing() {
    let packet = |first: u16, used: u16, data: &[u8]| {
        let mut p = vec![0, 0, 0, 0, CAMERA];
        p.extend(first.to_le_bytes());
        p.extend(used.to_le_bytes());
        p.extend(data);
        p
    };
    let huge = [&[0][..], &u32::MAX.to_le_bytes(), &[1; 50]].concat();
    let empty = [1, 0, 0, 0, 0, 1, 1];
    let kind = [3, 1, 0, 0, 0, 1];
    let turn = [16, 1, 0, 0, 0, 1];
    for p in [
        vec![],
        vec![1; VIDEO_HEAD - 1],
        packet(0, 60, &[0; 10]),
        packet(500, 10, &[0; 10]),
        packet(10, 10, &[0; 10]),
        packet(0, 55, &huge),
        packet(0, 7, &empty),
        packet(0, 6, &kind),
        packet(0, 6, &turn),
        packet(NO_PICTURE, 10, &[1; 10]),
    ] {
        let mut flow = Flow::new();
        flow.show = true;
        assert!(flow.heard(0, &p).is_empty(), "{p:?}");
        assert!(flow.coming.as_ref().is_none_or(|c| c.len() < PREFIX));
        // And a good one after it is taken.
        let good = [1, 2, 0, 0, 0, 8, 9];
        assert_eq!(flow.heard(1, &packet(0, 7, &good)).len(), 1);
    }
    let mut seed = 9u64;
    let noise: Vec<u8> = std::iter::repeat_with(|| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as u8
    })
    .take(200_000)
    .collect();
    heard_all(&noise);
}

/// What waits for the decoder when Hide is pressed is not decoded, not even
/// after another Show.
#[tokio::test]
async fn hide_drops_what_waits() {
    let flow = Shared::new();
    let (_camera, mut screen, tx) = ends(&flow);
    flow.lock().their_camera = true;
    let put = |n| {
        let round = flow.lock().round;
        assert!(tx.try_send((round, picture(n, 9, None))).is_ok());
    };
    flow.show(true);
    put(1);
    put(2);
    flow.show(false);
    put(3);
    flow.show(true);
    put(4);
    assert!(screen.next().await == Some(picture(4, 9, None)));
    drop(tx);
    assert!(screen.next().await.is_none());
}
