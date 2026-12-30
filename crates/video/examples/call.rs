//! Measures the video of a call (ADR-107): two accounts in one process call
//! each other over a relay, one films a clip, and the other notes how late
//! its pictures come and how much they lost. The voice goes on beside it.
//!
//! call RELAY_URL CLIP.yuv [SECONDS]
//!
//! The clip: 640×360, I420, 15 pictures a second, nothing else in the file.
#![allow(clippy::unwrap_used, clippy::expect_used)] // a tool for measuring

use std::time::{Duration, Instant};

use termchat_core::VideoStep;
use termchat_core::proto::VIDEO_LEVEL;
use termchat_engine::engine::CallStage;
use termchat_engine::{Engine, PACKET_TIME, Setup};
use termchat_video::{Decoder, Encoder, Frame, RATE};

const PASSWORD: &str = "correct horse battery staple violin";

fn turn(e: &mut [Box<Engine>]) {
    for x in e.iter_mut() {
        while let Ok(ev) = x.events.try_recv() {
            x.on_relay(ev);
        }
        x.tick();
    }
}

async fn until(e: &mut [Box<Engine>], what: &str, done: impl Fn(&[Box<Engine>]) -> bool) {
    let start = Instant::now();
    while !done(e) {
        assert!(
            start.elapsed() < Duration::from_secs(100),
            "{what}: too long"
        );
        turn(e);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    println!("{what}: {:.2} s", start.elapsed().as_secs_f32());
}

/// The clip at the size of `step`, taking the nearest points.
fn film(clip: &[u8], n: usize, step: VideoStep) -> Frame {
    let (w, h) = VideoStep::High.size();
    let all = clip.len() / (w * h * 3 / 2);
    let picture = &clip[n % all * (w * h * 3 / 2)..][..w * h * 3 / 2];
    let (y, rest) = picture.split_at(w * h);
    let (u, v) = rest.split_at(w * h / 4);
    let (width, height) = step.size();
    let plane = |from: &[u8], (w, h): (usize, usize), (width, height): (usize, usize)| {
        (0..width * height)
            .map(|i| from[i / width * h / height * w + i % width * w / width])
            .collect()
    };
    let half = |(a, b)| (a / 2, b / 2);
    Frame {
        width,
        height,
        y: plane(y, (w, h), (width, height)),
        u: plane(u, half((w, h)), half((width, height))),
        v: plane(v, half((w, h)), half((width, height))),
    }
}

/// How like the two are, in dB.
fn psnr(a: &Frame, b: &Frame) -> f64 {
    let sum: u64 = (a.y.iter().zip(&b.y))
        .map(|(a, b)| u64::from(a.abs_diff(*b)).pow(2))
        .sum();
    10.0 * (65025.0 * a.y.len() as f64 / sum.max(1) as f64).log10()
}

fn line(what: &str, mut ms: Vec<f64>) {
    ms.sort_by(f64::total_cmp);
    let at = |part: usize| ms.get((ms.len().max(1) - 1) * part / 100).copied();
    let [half, most, all] = [50, 95, 100].map(|p| at(p).unwrap_or(f64::NAN));
    println!("{what}: {half:.1} (half), {most:.1} (95%), {all:.1} (most)");
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let seconds: u64 = args.get(2).map_or(30, |s| s.parse().unwrap());
    let clip: &'static [u8] = std::fs::read(&args[1]).unwrap().leak();

    let dir = std::env::temp_dir().join(format!("termchat-video-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e: Vec<_> = (["a", "b"].iter())
        .map(|name| {
            let setup = Setup {
                relay_url: &args[0],
                onion_url: None,
                tor: false,
                nickname: name,
                password: PASSWORD,
            };
            Engine::setup(&dir.join(name).join("state"), &setup).unwrap()
        })
        .collect();
    until(&mut e, "connected", |e| {
        e.iter().all(|x| x.data.invite_queue.is_some())
    })
    .await;
    let invite = e[1].invite().unwrap();
    e[0].add(&invite, false).unwrap();
    let person = |x: &Engine| x.data.contacts.iter().position(|c| !c.notes);
    until(&mut e, "asked", |e| person(&e[1]).is_some()).await;
    let i = person(&e[1]).unwrap();
    e[1].accept(i);
    for x in &mut e {
        x.set_calls(true);
        x.set_video(true);
    }
    let i = [person(&e[0]).unwrap(), person(&e[1]).unwrap()];
    let (a, b) = (e[1].data.contacts[i[1]].key, e[0].data.contacts[i[0]].key);
    until(&mut e, "contacts", |e| {
        (0..2).all(|n| e[n].data.contacts[i[n]].understands >= VIDEO_LEVEL)
    })
    .await;
    // Else each says so up to a minute later.
    (0..2).for_each(|n| e[n].send(i[n], "hello").unwrap());
    until(&mut e, "contacts who take video", |e| {
        e[0].video_with(&b) && e[1].video_with(&a)
    })
    .await;
    e[0].start_call(&b).unwrap();
    until(&mut e, "ringing", |e| e[1].call().is_some()).await;
    let ids = [e[0].call_id().unwrap(), e[1].call_id().unwrap()];
    e[1].answer_call(ids[1]).unwrap();
    until(&mut e, "talking", |e| {
        e.iter()
            .all(|x| x.call().is_some_and(|c| c.1 == CallStage::Talking))
    })
    .await;
    let (mut voice_a, mut voice_b) = (e[0].call_audio().unwrap(), e[1].call_audio().unwrap());
    let pressed = Instant::now();
    e[0].set_camera(ids[0], true).unwrap();
    until(&mut e, "from Camera to the other side", |e| {
        e[1].video().is_some_and(|v| v.theirs)
    })
    .await;
    e[1].show_video(ids[1], true);
    let (camera, _) = e[0].call_video().unwrap();
    let (_, mut screen) = e[1].call_video().unwrap();

    // The number of the picture travels as the brightness of a corner.
    let start = Instant::now();
    let moment = Duration::from_secs(1) / RATE;
    let mark = |f: &mut Frame, n: usize| {
        for bit in 0..12 {
            let light = if n >> bit & 1 == 1 { 220 } else { 30 };
            for row in 0..16 {
                f.y[row * f.width + bit * 16..][..16].fill(light);
            }
        }
    };
    let read = |f: &Frame| {
        (0..12)
            .map(|bit| usize::from(f.y[8 * f.width + bit * 16 + 8] > 125) << bit)
            .sum::<usize>()
    };
    let filming = std::thread::spawn(move || {
        let (mut encoder, mut took, mut skipped, mut bytes) = (None::<Encoder>, vec![], 0, 0);
        for n in 0..(seconds * u64::from(RATE)) as usize {
            let at = moment * n as u32;
            std::thread::sleep(at.saturating_sub(start.elapsed()));
            let Some((step, whole)) = camera.want() else {
                skipped += 1;
                continue;
            };
            let mut frame = film(clip, n, step);
            mark(&mut frame, n);
            let begun = Instant::now();
            let encoder = match &mut encoder {
                Some(e) if e.step() == step => e,
                other => other.insert(Encoder::new(step, false).unwrap()),
            };
            let picture = encoder.encode(&frame, whole).unwrap();
            took.push(begun.elapsed().as_secs_f64() * 1000.0);
            bytes += picture.slice.len();
            camera.send(&picture);
        }
        (took, skipped, bytes)
    });
    let showing = std::thread::spawn(move || {
        let mut decoder = Decoder::new();
        let (mut took, mut late, mut like, mut bad) = (vec![], vec![], vec![], 0);
        let mut first = None;
        while let Some(p) = screen.wait() {
            let begun = Instant::now();
            let Ok(frame) = decoder.decode(&p) else {
                bad += 1;
                screen.broken();
                continue;
            };
            took.push(begun.elapsed().as_secs_f64() * 1000.0);
            first.get_or_insert_with(|| pressed.elapsed());
            let n = read(&frame);
            let was = start + moment * n as u32;
            late.push((Instant::now() - was).as_secs_f64() * 1000.0);
            let step = match frame.width {
                640 => VideoStep::High,
                _ => VideoStep::Low,
            };
            let mut original = film(clip, n, step);
            mark(&mut original, n);
            like.push(psnr(&frame, &original));
        }
        (took, late, like, bad, first)
    });
    let mut voice = [0u32; 2];
    let mut said = tokio::time::interval(PACKET_TIME);
    while !filming.is_finished() {
        said.tick().await;
        turn(&mut e);
        let _ = voice_a.mic.try_send([1; 180].into());
        let _ = voice_b.mic.try_send([2; 180].into());
        while voice_a.speaker.try_recv().is_ok() {
            voice[0] += 1;
        }
        while voice_b.speaker.try_recv().is_ok() {
            voice[1] += 1;
        }
    }
    let (took, skipped, bytes) = filming.join().unwrap();
    println!("at the end: {:?}, {:?}", e[0].video(), e[1].video());
    until(&mut e, "the rest", |_| true).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    e[0].hang_up();
    until(&mut e, "over", |e| e.iter().all(|x| x.call().is_none())).await;
    let filmed = took.len();
    line("encode, ms", took);
    let (took, late, like, bad, first) = showing.join().unwrap();
    println!(
        "filmed {filmed}, left out {skipped}, shown {}, broken {bad}; {} kbit/s; the first {:?} after Camera",
        took.len(),
        bytes as u64 * 8 / 1000 / seconds,
        first
    );
    line("decode, ms", took);
    line("late, ms", late);
    let worst = like.iter().copied().fold(f64::INFINITY, f64::min);
    let mean = like.iter().sum::<f64>() / like.len() as f64;
    println!("like the clip: {mean:.1} dB on average, {worst:.1} at worst");
    println!("voice packets heard: {voice:?} in {seconds} s");
    drop(e);
    let _ = std::fs::remove_dir_all(dir);
}
