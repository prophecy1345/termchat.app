//! ADR-098: two engines and a real relay behind a gate.

use super::super::near::tests::{Net, befriend, chat, offline, pump, settle};
use super::*;
use crate::voice::Voice;
use zeroize::Zeroizing;

/// Alice and bob, contacts who both take calls and know it.
async fn callers(net: &Net) -> (Vec<Box<Engine>>, [Ed25519Key; 2]) {
    let mut e = vec![net.engine("alice"), net.engine("bob")];
    befriend(&mut e, 0, 1).await;
    let keys = [e[0].me(), e[1].me()];
    assert!(e[0].start_call(&keys[1]).is_err());
    e.iter_mut().for_each(|x| x.set_calls(true));
    pump(&mut e, |e| {
        e[0].calls_with(&keys[1]) && e[1].calls_with(&keys[0])
    })
    .await;
    (e, keys)
}

fn stage(x: &Engine) -> Option<CallStage> {
    x.call().map(|(_, stage)| stage)
}

fn last(x: &Engine, who: Ed25519Key) -> &str {
    &chat(x, who).messages.last().unwrap().text
}

async fn talking(e: &mut [Box<Engine>]) {
    pump(e, |e| {
        e.iter().all(|x| stage(x) == Some(CallStage::Talking))
    })
    .await;
}

fn answer(x: &mut Engine) -> Result<(), String> {
    x.answer_call(x.call_id().unwrap())
}

fn voice(n: u8) -> Voice {
    Zeroizing::new([n; 180])
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_from_ring_to_hang_up() {
    let net = Net::new("call").await;
    let (mut e, [a, b]) = callers(&net).await;
    e[0].start_call(&b).unwrap();
    assert!(e[0].start_call(&b).is_err());
    pump(&mut e, |e| stage(&e[1]) == Some(CallStage::Ringing)).await;
    assert_eq!(e[1].call(), Some((a, CallStage::Ringing)));
    // No microphone before the answer.
    assert!(e[0].call_audio().is_none() && e[1].call_audio().is_none());
    answer(&mut e[1]).unwrap();
    talking(&mut e).await;
    let (mut at_a, mut at_b) = (e[0].call_audio().unwrap(), e[1].call_audio().unwrap());
    assert!(e[0].call_audio().is_none());
    for n in 1..=10 {
        at_a.mic.send(voice(n)).await.unwrap();
        at_b.mic.send(voice(100 + n)).await.unwrap();
        let (at, heard) = at_b.speaker.recv().await.unwrap();
        assert_eq!(*heard, [n; 180], "packet {at}");
        assert_eq!(*at_a.speaker.recv().await.unwrap().1, [100 + n; 180]);
    }
    e[0].hang_up();
    pump(&mut e, |e| e.iter().all(|x| x.call().is_none())).await;
    for (x, who) in [(&e[0], b), (&e[1], a)] {
        let line = last(x, who);
        assert!(line.starts_with("call, ") && line.ends_with(" s"), "{line}");
    }
    // Nothing of a call stays in the state.
    let state = e[1].data.to_json(&[]).unwrap();
    assert!(!state.contains("CallOffer") && !state.contains("CallAnswer"));
    // And another one goes the other way.
    e[1].start_call(&a).unwrap();
    pump(&mut e, |e| stage(&e[0]) == Some(CallStage::Ringing)).await;
    e[0].hang_up();
    pump(&mut e, |e| e.iter().all(|x| x.call().is_none())).await;
    assert_eq!(last(&e[0], b), "call, declined");
    assert_eq!(last(&e[1], a), "call, declined");
}

/// Without the relay nothing rings, and no call signal is kept for later.
#[tokio::test(flavor = "multi_thread")]
async fn no_relay_no_call() {
    let net = Net::new("calloff").await;
    let (mut e, [_, b]) = callers(&net).await;
    e[0].set_carry(true);
    net.off();
    pump(&mut e, offline).await;
    let i = e[0].index(&b).unwrap();
    e[0].send(i, "kept for a file").unwrap();
    let kept = chat(&e[0], b).near.kept.len();
    assert!(kept > 0);
    assert!(e[0].start_call(&b).is_err());
    let room = [5; 32];
    let end = Body::CallEnd {
        room,
        why: CallEnd::Over,
    };
    assert!(e[0].call_say(&b, &b, end).is_err());
    assert_eq!((e[0].call(), chat(&e[0], b).near.kept.len()), (None, kept));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_sound_going_away_ends_the_call() {
    let net = Net::new("callcrash").await;
    let (mut e, [a, b]) = callers(&net).await;
    e[0].start_call(&b).unwrap();
    pump(&mut e, |e| stage(&e[1]) == Some(CallStage::Ringing)).await;
    answer(&mut e[1]).unwrap();
    talking(&mut e).await;
    // As when the codec panics: its thread drops both ends.
    drop(e[1].call_audio());
    pump(&mut e, |e| e.iter().all(|x| x.call().is_none())).await;
    assert!(e[0].calls_with(&b) && e[1].calls_with(&a));
}

/// Both press Call at once: one call comes of it, and nobody has to answer.
#[tokio::test(flavor = "multi_thread")]
async fn crossed_calls_become_one() {
    let net = Net::new("callcross").await;
    let (mut e, [a, b]) = callers(&net).await;
    e[0].start_call(&b).unwrap();
    e[1].start_call(&a).unwrap();
    talking(&mut e).await;
    settle(&mut e).await;
    assert!(e.iter().all(|x| stage(x) == Some(CallStage::Talking)));
}

/// On a linked device it is the main device's key that decides: the contact
/// knows no other, and both sides have to choose the same call.
#[tokio::test(flavor = "multi_thread")]
async fn crossed_calls_go_by_the_main_key() {
    let net = Net::new("callcrossdev").await;
    let (mut e, [_, b]) = callers(&net).await;
    let i = e[0].index(&b).unwrap();
    e[0].start_call(&b).unwrap();
    let key = CallSealer::new().key().to_vec();
    for (main, then) in [(0, CallStage::Calling), (255, CallStage::Connecting)] {
        let mut primary = e[0].core().identity();
        primary.ed25519 = [main; 32];
        e[0].data.primary = Some(primary);
        let offer = Body::CallOffer {
            room: [5; 32],
            at: now(),
            key: proto::SecretBytes(key.clone()),
        };
        e[0].call_heard(i, b, offer);
        assert_eq!(stage(&e[0]), Some(then), "{main}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_nobody_takes() {
    let net = Net::new("callmiss").await;
    let (mut e, [a, b]) = callers(&net).await;
    // The caller gives up.
    e[0].start_call(&b).unwrap();
    pump(&mut e, |e| stage(&e[1]) == Some(CallStage::Ringing)).await;
    e[0].hang_up();
    pump(&mut e, |e| e[1].call().is_none()).await;
    assert_eq!(last(&e[0], b), "call, cancelled");
    assert_eq!(last(&e[1], a), "missed call");
    assert!(chat(&e[1], a).unread > 0);
    // Nobody answers.
    e[0].start_call(&b).unwrap();
    pump(&mut e, |e| stage(&e[1]) == Some(CallStage::Ringing)).await;
    e[0].calls.now.as_mut().unwrap().until = Instant::now();
    pump(&mut e, |e| e.iter().all(|x| x.call().is_none())).await;
    assert_eq!(last(&e[0], b), "call, no answer");
    // A muted chat does not ring, and the caller is not told.
    let i = e[1].index(&a).unwrap();
    e[1].data.contacts[i].muted_until = Some(u64::MAX);
    let missed = |x: &Engine| {
        let rows = &chat(x, a).messages;
        rows.iter().filter(|m| m.text == "missed call").count()
    };
    let before = missed(&e[1]);
    e[0].start_call(&b).unwrap();
    pump(&mut e, |e| missed(&e[1]) == before + 1).await;
    assert_eq!(e[1].call(), None);
    assert_eq!(stage(&e[0]), Some(CallStage::Calling));
    e[0].hang_up();
    // Late: it came long after it rang.
    e[1].data.contacts[i].muted_until = None;
    let key = CallSealer::new().key().to_vec();
    let offer = |at| Body::CallOffer {
        room: [5; 32],
        at,
        key: proto::SecretBytes(key.clone()),
    };
    e[1].call_heard(i, a, offer(now() - LATE - 1));
    // From the future: it would ring at any hour it is read.
    e[1].call_heard(i, a, offer(u64::MAX));
    e[1].call_heard(i, a, offer(now() + LATE + 5));
    assert_eq!((e[1].call(), missed(&e[1])), (None, before + 4));
    // Off: nothing rings and nothing is said.
    e[1].set_calls(false);
    e[1].call_heard(i, a, offer(now()));
    assert_eq!((e[1].call(), missed(&e[1])), (None, before + 4));
    pump(&mut e, |e| !e[0].calls_with(&b)).await;
    assert!(e[0].start_call(&b).is_err());
}

/// What names no call of ours, or comes from the wrong device, does nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_strange_answer_or_end_does_nothing() {
    let net = Net::new("callodd").await;
    let (mut e, [a, b]) = callers(&net).await;
    e[0].start_call(&b).unwrap();
    let i = e[0].index(&b).unwrap();
    let room = e[0].calls.now.as_ref().unwrap().rooms[0].1;
    let key = CallSealer::new().key().to_vec();
    let answer = |room, key: &[u8]| Body::CallAnswer {
        room,
        key: proto::SecretBytes(key.to_vec()),
    };
    let end = |room| Body::CallEnd {
        room,
        why: CallEnd::Declined,
    };
    e[0].call_heard(i, b, answer([9; 32], &key));
    e[0].call_heard(i, [8; 32], answer(room, &key));
    e[0].call_heard(i, b, answer(room, &[1, 2, 3]));
    e[0].call_heard(i, b, end([9; 32]));
    e[0].call_heard(i, [8; 32], end(room));
    assert_eq!(stage(&e[0]), Some(CallStage::Calling));
    // Busy: a call of somebody else while this one goes on.
    pump(&mut e, |e| stage(&e[1]) == Some(CallStage::Ringing)).await;
    let i = e[1].index(&a).unwrap();
    let before = chat(&e[1], a).messages.len();
    let offer = Body::CallOffer {
        room: [5; 32],
        at: now(),
        key: proto::SecretBytes(key.clone()),
    };
    e[1].call_heard(i, a, offer);
    assert_eq!(stage(&e[1]), Some(CallStage::Ringing));
    assert_eq!(chat(&e[1], a).messages.len(), before + 1);
    // Every device of theirs is busy.
    let i = e[0].index(&b).unwrap();
    let busy = Body::CallEnd {
        room,
        why: CallEnd::Busy,
    };
    e[0].call_heard(i, b, busy);
    assert_eq!((e[0].call(), last(&e[0], b)), (None, "call, busy"));
}

/// The setting reaches the contact again after they start over.
#[tokio::test(flavor = "multi_thread")]
async fn off_is_told_too_and_on_again() {
    let net = Net::new("calltold").await;
    let (mut e, [a, b]) = callers(&net).await;
    e[1].set_calls(false);
    pump(&mut e, |e| !chat(&e[0], b).calls.theirs).await;
    // Bob forgot that alice takes calls, and turns his on.
    let i = e[1].index(&a).unwrap();
    e[1].data.contacts[i].calls = data::Choice::default();
    e[1].set_calls(true);
    pump(&mut e, |e| e[0].calls_with(&b) && e[1].calls_with(&a)).await;
}

/// Audit 2026-12-25, 1: with Tor turned on no voice stays on the direct way.
#[tokio::test(flavor = "multi_thread")]
async fn turning_tor_on_ends_the_call() {
    let net = Net::new("calltor").await;
    let (mut e, [_, b]) = callers(&net).await;
    e[0].start_call(&b).unwrap();
    pump(&mut e, |e| stage(&e[1]) == Some(CallStage::Ringing)).await;
    answer(&mut e[1]).unwrap();
    talking(&mut e).await;
    let at_a = e[0].call_audio().unwrap();
    e[0].data.onion_url = Some(format!("ws://{}.onion/", "a".repeat(56)));
    let says = e[0].toggle_tor();
    assert!(e[0].data.tor, "{says}");
    assert!(e[0].call().is_none());
    // Bob's side ends with the room; ours takes no more voice.
    let start = Instant::now();
    while !at_a.mic.is_closed() || e[1].call().is_some() {
        assert!(start.elapsed() < Duration::from_secs(30));
        while let Ok(ev) = e[1].events.try_recv() {
            e[1].on_relay(ev);
        }
        e[1].tick();
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// A contact's record without the onion address of our own relay: the chat
/// goes over Tor all the same, and so does the call.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_knows_the_onion_of_our_relay() {
    let net = Net::new("callonion").await;
    let mut e = net.engine("alice");
    let onion = Some(format!("ws://{}.onion/", "a".repeat(56)));
    e.data.onion_url = onion.clone();
    let home = e.data.relay_url.clone();
    assert_eq!(e.call_onion(&home, None), onion);
    let other = "wss://other.example/";
    assert_eq!(e.call_onion(other, None), None);
    assert_eq!(e.call_onion(other, onion.as_deref()), onion);
}

/// Audit 2026-12-25, 3: a button for a call that is over does nothing to the
/// next one, and calls that crossed keep their name.
#[tokio::test(flavor = "multi_thread")]
async fn a_button_is_for_its_own_call() {
    let net = Net::new("callid").await;
    let (mut e, [a, b]) = callers(&net).await;
    e[0].start_call(&b).unwrap();
    pump(&mut e, |e| stage(&e[1]) == Some(CallStage::Ringing)).await;
    let first = e[1].call_id().unwrap();
    e[0].hang_up();
    pump(&mut e, |e| e[1].call().is_none()).await;
    e[0].start_call(&b).unwrap();
    pump(&mut e, |e| stage(&e[1]) == Some(CallStage::Ringing)).await;
    assert!(e[1].answer_call(first).is_err());
    e[1].hang_up_call(first);
    assert_eq!(stage(&e[1]), Some(CallStage::Ringing));
    let second = e[1].call_id().unwrap();
    e[1].hang_up_call(second);
    pump(&mut e, |e| e.iter().all(|x| x.call().is_none())).await;
    e[0].start_call(&b).unwrap();
    e[1].start_call(&a).unwrap();
    let ids = [e[0].call_id(), e[1].call_id()];
    talking(&mut e).await;
    assert_eq!([e[0].call_id(), e[1].call_id()], ids);
}

/// Audit 2026-12-25, 4: no way to their relay, so nothing is encrypted or
/// saved for it, tick after tick; it goes once there is one.
#[tokio::test(flavor = "multi_thread")]
async fn the_setting_waits_for_a_way() {
    let net = Net::new("callway").await;
    let (mut e, [a, b]) = callers(&net).await;
    settle(&mut e).await;
    let i = e[0].index(&b).unwrap();
    let links = std::mem::take(&mut e[0].links);
    e[0].set_calls(false);
    let before = e[0].data.contacts[i].next_client_id;
    for _ in 0..5 {
        e[0].choices.due.insert((b, About::Calls), 0);
        e[0].choice_tick();
    }
    assert_eq!(e[0].data.contacts[i].next_client_id, before);
    e[0].links = links;
    pump(&mut e, |e| !e[1].calls_with(&a)).await;
}

/// Audit 2026-12-25, 5: refused for good, it goes again, but not at once.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_setting_goes_again_later() {
    let net = Net::new("callrefused").await;
    let (mut e, [a, b]) = callers(&net).await;
    settle(&mut e).await;
    let i = e[0].index(&b).unwrap();
    let right = e[0].data.contacts[i].theirs.clone();
    e[0].data.contacts[i].theirs.as_mut().unwrap().send_id = [9; 16];
    e[0].set_calls(false);
    e[0].choices_tell(i).unwrap();
    assert!(!e[0].choices.telling.is_empty());
    pump(&mut e, |e| e[0].choices.telling.is_empty()).await;
    assert!(e[0].choices.due[&(b, About::Calls)] > now());
    e[0].data.contacts[i].theirs = right;
    e[0].choices.due.insert((b, About::Calls), 0);
    pump(&mut e, |e| !e[1].calls_with(&a)).await;
}

/// Audit 2026-12-25, 6: bob turns his on while alice turns hers off. He was
/// told before that she takes calls, so he has to hear that she does not.
#[tokio::test(flavor = "multi_thread")]
async fn on_and_off_at_once_agree() {
    let net = Net::new("callrace").await;
    let (mut e, [a, b]) = callers(&net).await;
    e[1].set_calls(false);
    pump(&mut e, |e| !chat(&e[0], b).calls.theirs).await;
    settle(&mut e).await;
    e[0].set_calls(false);
    e[1].set_calls(true);
    let i = e[0].index(&b).unwrap();
    e[0].call_heard(i, b, Body::Calls { on: true });
    pump(&mut e, |e| !chat(&e[1], a).calls.theirs).await;
    // One who never heard of our calls is told nothing.
    e[0].data.contacts[i].calls = data::Choice::default();
    e[0].call_heard(i, b, Body::Calls { on: true });
    assert!(!e[0].owes_choice(i, About::Calls));
}

/// In a call, with video on at both.
async fn watchers(net: &Net) -> (Vec<Box<Engine>>, [Ed25519Key; 2]) {
    let (mut e, keys) = callers(net).await;
    e.iter_mut().for_each(|x| x.set_video(true));
    pump(&mut e, |e| {
        e[0].video_with(&keys[1]) && e[1].video_with(&keys[0])
    })
    .await;
    e[0].start_call(&keys[1]).unwrap();
    let id = e[0].call_id().unwrap();
    assert!(e[0].set_camera(id, true).is_err());
    pump(&mut e, |e| stage(&e[1]) == Some(CallStage::Ringing)).await;
    answer(&mut e[1]).unwrap();
    talking(&mut e).await;
    (e, keys)
}

fn camera(x: &mut Engine, on: bool) -> Result<(), String> {
    x.set_camera(x.call_id().unwrap(), on)
}

/// Films until `n` pictures came at the other side.
async fn film(e: &mut [Box<Engine>], camera: &CallCamera, screen: &mut CallScreen, n: u8) {
    let start = Instant::now();
    let mut came = 0;
    while came < n {
        assert!(start.elapsed() < Duration::from_secs(30), "{came}");
        if let Some((step, whole)) = camera.want() {
            camera.send(&termchat_core::Picture {
                whole: whole.then_some(step),
                turn: 0,
                slice: Zeroizing::new(vec![7; 5000]),
            });
        }
        pump(e, |_| true).await;
        if let Ok(p) = tokio::time::timeout(Duration::from_millis(20), screen.next()).await {
            let p = p.unwrap();
            assert_eq!((p.slice.len(), p.whole.is_some()), (5000, came == 0));
            came += 1;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_camera_in_a_call() {
    let net = Net::new("video").await;
    let (mut e, _) = watchers(&net).await;
    assert!(e[0].video().is_none() && e[0].call_video().is_none());
    camera(&mut e[0], true).unwrap();
    pump(&mut e, |e| e[1].video().is_some_and(|v| v.theirs)).await;
    let now = e[1].video().unwrap();
    assert!(!now.ours && !now.shown);
    let (at_a, mut from_b) = e[0].call_video().unwrap();
    let (at_b, mut from_a) = e[1].call_video().unwrap();
    assert!(at_b.want().is_none());
    // Not before Show.
    let id = e[1].call_id().unwrap();
    e[1].show_video(id + 1, true);
    assert!(!e[1].video().unwrap().shown);
    e[1].show_video(id, true);
    film(&mut e, &at_a, &mut from_a, 5).await;
    // The other camera needs no new room.
    camera(&mut e[1], true).unwrap();
    pump(&mut e, |e| e[0].video().unwrap().theirs).await;
    let id = e[0].call_id().unwrap();
    e[0].show_video(id, true);
    film(&mut e, &at_b, &mut from_b, 5).await;
    camera(&mut e[0], false).unwrap();
    pump(&mut e, |e| !e[1].video().unwrap().theirs).await;
    assert!(at_a.want().is_none());
    e[0].hang_up();
    pump(&mut e, |e| e.iter().all(|x| x.call().is_none())).await;
    // What came before is there, then it ends.
    let end = async { while from_b.next().await.is_some() {} };
    (tokio::time::timeout(Duration::from_secs(5), end).await).unwrap();
}

/// Both press Camera at once: one room comes of it.
#[tokio::test(flavor = "multi_thread")]
async fn crossed_cameras_meet() {
    let net = Net::new("videocross").await;
    let (mut e, _) = watchers(&net).await;
    e.iter_mut().for_each(|x| camera(x, true).unwrap());
    pump(&mut e, |e| {
        e.iter()
            .all(|x| x.video().is_some_and(|v| v.ours && v.theirs))
    })
    .await;
    assert!(e.iter().all(|x| stage(x) == Some(CallStage::Talking)));
}

/// The video goes away on one side: the voice stays, and it can come back.
#[tokio::test(flavor = "multi_thread")]
async fn video_ends_without_the_call() {
    let net = Net::new("videoend").await;
    let (mut e, [a, b]) = watchers(&net).await;
    camera(&mut e[0], true).unwrap();
    pump(&mut e, |e| e[1].video().is_some_and(|v| v.theirs)).await;
    // Bob turns video off for good.
    e[1].set_video(false);
    assert!(e[1].video().is_none());
    pump(&mut e, |e| e[0].video().is_none()).await;
    pump(&mut e, |e| !e[0].video_with(&b)).await;
    assert!(camera(&mut e[0], true).is_err() && camera(&mut e[1], true).is_err());
    assert!(e.iter().all(|x| stage(x) == Some(CallStage::Talking)));
    e[1].set_video(true);
    pump(&mut e, |e| e[0].video_with(&b) && e[1].video_with(&a)).await;
    camera(&mut e[1], true).unwrap();
    pump(&mut e, |e| e[0].video().is_some_and(|v| v.theirs)).await;
}

/// Only the device in the call, for the call that goes on, with video on.
#[tokio::test(flavor = "multi_thread")]
async fn a_strange_camera_does_nothing() {
    let net = Net::new("videoodd").await;
    let (mut e, [a, _]) = watchers(&net).await;
    let i = e[1].index(&a).unwrap();
    let room = e[1].calls.now.as_ref().unwrap().rooms[0].1;
    let key = CallSealer::new().key().to_vec();
    let camera = |room, key: &[u8]| Body::CallVideo {
        room,
        video: [5; 32],
        key: proto::SecretBytes(key.to_vec()),
    };
    e[1].call_heard(i, a, camera([9; 32], &key));
    e[1].call_heard(i, [8; 32], camera(room, &key));
    e[1].call_heard(i, a, camera(room, &[1, 2, 3]));
    e[1].calls.video = false;
    e[1].call_heard(i, a, camera(room, &key));
    e[1].calls.video = true;
    assert!(e[1].video().is_none());
    // Tor on: no video is offered or taken.
    e[1].data.tor = true;
    e[1].call_heard(i, a, camera(room, &key));
    assert!(e[1].video().is_none() && !e[1].video_with(&a));
    e[1].data.tor = false;
    e[1].call_heard(i, a, camera(room, &key));
    assert!(e[1].video().is_some());
    // New rooms without end: each would cost an answer and a connection.
    for n in 0..50 {
        let video = [100 + n; 32];
        let key = proto::SecretBytes(key.clone());
        e[1].call_heard(i, a, Body::CallVideo { room, video, key });
    }
    let call = e[1].calls.now.as_ref().unwrap();
    assert!((5..8).contains(&call.video_asked), "{}", call.video_asked);
}

/// Their answer comes after we gave up: it is no camera of theirs, and the
/// next press works.
#[tokio::test(flavor = "multi_thread")]
async fn a_late_answer_is_no_new_camera() {
    let net = Net::new("videolate").await;
    let (mut e, _) = watchers(&net).await;
    camera(&mut e[0], true).unwrap();
    let v = e[0].calls.now.as_mut().unwrap().video.as_mut().unwrap();
    v.since = v.since.checked_sub(VIDEO_ANSWER * 2).unwrap();
    e[0].call_events();
    assert!(e[0].video().is_none());
    pump(&mut e, |e| e[1].video().is_some()).await;
    for _ in 0..20 {
        pump(&mut e, |_| true).await;
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(e[0].video().is_none());
    camera(&mut e[0], true).unwrap();
    pump(&mut e, |e| e[1].video().is_some_and(|v| v.theirs)).await;
    let id = e[1].call_id().unwrap();
    e[1].show_video(id, true);
    let (at_a, _from_b) = e[0].call_video().unwrap();
    let (_at_b, mut from_a) = e[1].call_video().unwrap();
    film(&mut e, &at_a, &mut from_a, 3).await;
}
