//! Measures a call (ADR-098): two accounts in one process call each other over
//! a relay, one speaks a recording, and the other notes how late it comes.
//!
//! call RELAY_URL SPEECH.wav [SECONDS] [ONION_URL]
//!
//! The recording: 48 kHz, mono, 16 bit. With an onion address both use Tor.
#![allow(clippy::unwrap_used, clippy::expect_used)] // a tool for measuring

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use termchat_core::proto::CALLS_LEVEL;
use termchat_engine::engine::CallStage;
use termchat_engine::{Engine, PACKET_TIME, Setup};
use termchat_voice::{Encoder, PACKET, Player};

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
            start.elapsed() < Duration::from_secs(400),
            "{what}: too long"
        );
        turn(e);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    println!("{what}: {:.2} s", start.elapsed().as_secs_f32());
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let seconds: u64 = args.get(2).map_or(45, |s| s.parse().unwrap());
    let onion = args.get(3).map(String::as_str);
    let wav = std::fs::read(&args[1]).unwrap();
    let start = wav.windows(4).position(|w| w == b"data").unwrap() + 8;
    let sound: Vec<f32> = (wav[start..].as_chunks::<2>().0.iter())
        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
        .collect();

    let dir = std::env::temp_dir().join(format!("termchat-call-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e: Vec<_> = (["a", "b"].iter())
        .map(|name| {
            let setup = Setup {
                relay_url: &args[0],
                onion_url: onion,
                tor: onion.is_some(),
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
    e.iter_mut().for_each(|x| x.set_calls(true));
    let i = [person(&e[0]).unwrap(), person(&e[1]).unwrap()];
    let (a, b) = (e[1].data.contacts[i[1]].key, e[0].data.contacts[i[0]].key);
    until(&mut e, "contacts", |e| {
        (0..2).all(|n| e[n].data.contacts[i[n]].understands >= CALLS_LEVEL)
    })
    .await;
    // Else each says that they take calls up to a minute later.
    (0..2).for_each(|n| e[n].send(i[n], "hello").unwrap());
    until(&mut e, "contacts who take calls", |e| {
        e[0].calls_with(&b) && e[1].calls_with(&a)
    })
    .await;
    e[0].start_call(&b).unwrap();
    until(&mut e, "ringing", |e| e[1].call().is_some()).await;
    let id = e[1].call_id().unwrap();
    e[1].answer_call(id).unwrap();
    until(&mut e, "from the answer to the first word", |e| {
        e.iter()
            .all(|x| x.call().is_some_and(|c| c.1 == CallStage::Talking))
    })
    .await;

    let (speaks, mut hears) = (e[0].call_audio().unwrap(), e[1].call_audio().unwrap());
    let sent: Arc<Mutex<HashMap<[u8; 180], Instant>>> = Arc::default();
    let said = Arc::clone(&sent);
    let quiet = Arc::new(AtomicBool::new(false));
    let done = Arc::clone(&quiet);
    let mic = tokio::spawn(async move {
        let mut encoder = Encoder::new().unwrap();
        let mut tick = tokio::time::interval(PACKET_TIME);
        let mut count = 0u32;
        for pcm in sound.as_chunks::<PACKET>().0.iter().cycle() {
            tick.tick().await;
            let voice = encoder.encode(pcm).unwrap();
            said.lock().unwrap().insert(voice, Instant::now());
            if speaks.mic.try_send(voice.into()).is_err() || count >= seconds as u32 * 50 / 3 {
                break;
            }
            count += 1;
        }
        done.store(true, Ordering::Relaxed);
        // Holds the line for what is on its way.
        tokio::time::sleep(Duration::from_secs(3)).await;
        count
    });
    let ear = tokio::spawn(async move {
        let (mut late, mut longest, mut came) = (Vec::new(), Duration::ZERO, Instant::now());
        let (mut player, mut silent) = (Player::new().unwrap(), 0u32);
        let mut tick = tokio::time::interval(PACKET_TIME);
        let mut played = 0u32;
        loop {
            tokio::select! {
                got = hears.speaker.recv() => {
                    let Some((_, voice)) = got else { break };
                    if let Some(at) = sent.lock().unwrap().get(&*voice) {
                        late.push(at.elapsed());
                    }
                    longest = longest.max(came.elapsed());
                    came = Instant::now();
                    player.push(*voice);
                }
                _ = tick.tick(), if !late.is_empty() && !quiet.load(Ordering::Relaxed) => {
                    played += 1;
                    silent += u32::from(player.pull().iter().all(|s| *s == 0.0));
                }
            }
        }
        (late, longest, played, silent)
    });
    let talk = Instant::now();
    while !mic.is_finished() {
        turn(&mut e);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    println!("call: {:.1} s", talk.elapsed().as_secs_f32());
    let spoken = mic.await.unwrap();
    e.iter_mut().for_each(|x| x.hang_up());
    let (mut late, longest, played, silent) = ear.await.unwrap();
    late.sort_unstable();
    let at = |part: usize| late[(late.len() - 1) * part / 1000].as_millis();
    println!(
        "said {spoken}, came {}; late by {} ms (half), {} ms (95%), {} ms (99%), {} ms (most)",
        late.len(),
        at(500),
        at(950),
        at(990),
        at(1000)
    );
    println!(
        "longest pause between packets {} ms; silent {silent} of {played} moments of 60 ms",
        longest.as_millis()
    );
    drop(e);
    let _ = std::fs::remove_dir_all(dir);
}
