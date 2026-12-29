//! ADR-106: a phone, a laptop that keeps the message, and contacts, over a
//! real relay. Time passes by moving the last sign of life back.

use super::super::near::tests::{Net, befriend, chat, pump, settle, texts};
use super::*;

const PHONE: usize = 0;
const LAPTOP: usize = 1;
const BOB: usize = 2;

async fn link(e: &mut [Box<Engine>], new: usize) {
    pump(e, |e| e[new].data.invite_queue.is_some()).await;
    let code = e[new].link_code().unwrap();
    let at_phone = e[PHONE].add_device(&code).unwrap();
    pump(e, |e| e[new].pending_link().is_some()).await;
    let at_new = e[new].pending_link().unwrap();
    e[new].confirm_link(at_new);
    e[PHONE].confirm_link(at_phone);
    let (phone, me) = (e[PHONE].me(), e[new].me());
    pump(e, |e| e[new].lists(&phone) && e[PHONE].lists(&me)).await;
}

/// The phone, its linked laptop, bob and carol.
async fn four(net: &Net) -> Vec<Box<Engine>> {
    let mut e: Vec<_> = (["alice", "laptop", "bob", "carol"].iter())
        .map(|n| net.engine(n))
        .collect();
    befriend(&mut e, PHONE, BOB).await;
    befriend(&mut e, PHONE, 3).await;
    link(&mut e, LAPTOP).await;
    let (phone, laptop) = (e[PHONE].me(), e[LAPTOP].me());
    let (bob, carol) = (e[BOB].me(), e[3].me());
    pump(&mut e, |e| {
        let writes = |k| {
            e[LAPTOP]
                .index(k)
                .is_some_and(|i| e[LAPTOP].writable(i).is_ok())
        };
        writes(&bob)
            && writes(&carol)
            && chat(&e[PHONE], laptop).understands >= SILENCE_LEVEL
            && chat(&e[LAPTOP], phone).understands >= SILENCE_LEVEL
    })
    .await;
    settle(&mut e).await;
    e
}

fn keep(e: &mut [Box<Engine>], keeper: usize, to: &[Ed25519Key]) {
    let to: Vec<_> = to.iter().map(|k| e[keeper].index(k).unwrap()).collect();
    e[keeper].keep_silence(&to, "Call my sister.", 7).unwrap();
}

/// The last sign of life the keeper has was `days` ago.
fn quiet(x: &mut Engine, days: u64) {
    let s = &mut x.data.silence;
    s.used = now() - days * DAY;
    s.watch.as_mut().unwrap().due = Some(s.used + 7 * DAY);
    s.known = 0;
    x.silence_run.tried = None;
}

/// The warning stands for `secs` more, a minute at a time.
fn stand(x: &mut Engine, secs: u32) {
    for _ in 0..secs / 60 {
        x.silence_step(now(), STEP);
    }
}

/// The random moment of each message has come.
fn now_go(x: &mut Engine) {
    x.silence_step(now() + SPREAD, Duration::ZERO);
}

fn warned(x: &Engine) -> bool {
    x.silence().unwrap().warning
}

#[tokio::test(flavor = "multi_thread")]
async fn silence_is_warned_of_then_told_once() {
    let net = Net::new("silence").await;
    let mut e = four(&net).await;
    let (phone, laptop, bob) = (e[PHONE].me(), e[LAPTOP].me(), e[BOB].me());
    let carol = e[3].me();
    assert!(e[PHONE].silence().is_none() && e[LAPTOP].silence_deaf().is_empty());
    keep(&mut e, LAPTOP, &[bob, carol]);
    pump(&mut e, |e| e[PHONE].silence().is_some()).await;
    let seen_by_phone = e[PHONE].silence().unwrap();
    assert_eq!(seen_by_phone.keeper, laptop);
    assert!(seen_by_phone.due.abs_diff(now() + 7 * DAY) < 60);
    assert!(e[PHONE].silence_plan().is_none(), "the text stays there");
    assert!(seen_by_phone.seen.is_none() && e[LAPTOP].silence().unwrap().seen.is_some());
    assert!(e[PHONE].stop_silence().is_err());

    // Off for a month: it warns, for a whole day, and sends nothing.
    quiet(&mut e[LAPTOP], 30);
    stand(&mut e[LAPTOP], WARNING - 60);
    now_go(&mut e[LAPTOP]);
    assert!(warned(&e[LAPTOP]) && e[LAPTOP].silence_plan().unwrap().to.len() == 2);
    settle(&mut e).await;
    assert!(texts(&e[BOB], phone).is_empty());

    stand(&mut e[LAPTOP], 120);
    now_go(&mut e[LAPTOP]);
    let text = silence_message(7, "Call my sister.");
    pump(&mut e, |e| {
        texts(&e[BOB], phone) == [&text] && texts(&e[3], phone) == [&text]
    })
    .await;
    // Once, and it is off everywhere; the phone has its copy of the message.
    pump(&mut e, |e| {
        e[PHONE].silence().is_none() && texts(&e[PHONE], bob) == [&text]
    })
    .await;
    assert!(e[LAPTOP].silence().is_none() && e[LAPTOP].silence_plan().is_none());
    let mut got: Vec<_> = e[LAPTOP].silence_sent().iter().map(|s| s.0).collect();
    got.sort_unstable();
    let mut both = [bob, carol];
    both.sort_unstable();
    assert_eq!(got, both);
    stand(&mut e[LAPTOP], WARNING * 2);
    settle(&mut e).await;
    assert_eq!(texts(&e[BOB], phone).len(), 1);
    e[LAPTOP].silence_back().unwrap();
    assert!(e[LAPTOP].silence_sent().is_empty());
    pump(&mut e, |e| {
        texts(&e[BOB], phone).last() == Some(&"I am back.") && texts(&e[3], phone).len() == 2
    })
    .await;
}

/// The phone in the hand stops the warning at home, also after the first
/// answer was lost, and one between two messages keeps the second.
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_of_life_from_another_device_stops_it() {
    let net = Net::new("silencesign").await;
    let mut e = four(&net).await;
    let (phone, bob, carol) = (e[PHONE].me(), e[BOB].me(), e[3].me());
    keep(&mut e, LAPTOP, &[bob, carol]);
    pump(&mut e, |e| e[PHONE].silence().is_some()).await;
    // Used again and again: one word in 12 hours, and it is answered.
    e[PHONE].person_here();
    pump(&mut e, |e| e[PHONE].data.silence.known > 0).await;
    e[PHONE].data.silence.used += 1;
    e[PHONE].silence_step(now() + 5, STEP);
    assert!(e[PHONE].silence_run.tried.is_none());

    // The phone does not know how late it is: its own count says so.
    for n in [LAPTOP, PHONE] {
        quiet(&mut e[n], 8);
    }
    stand(&mut e[LAPTOP], 600);
    assert!(warned(&e[LAPTOP]) && warned(&e[PHONE]));
    e[PHONE].person_here();
    pump(&mut e, |e| !warned(&e[LAPTOP]) && !warned(&e[PHONE])).await;
    assert_eq!(e[LAPTOP].silence_plan().unwrap().warned, 0);

    // Amendment 2: the phone's clock is years behind; what counts is how long
    // ago it was by that clock. What an own device says buys no time.
    let i = e[LAPTOP].index(&phone).unwrap();
    quiet(&mut e[LAPTOP], 8);
    e[LAPTOP].sign_heard(i, u64::MAX, 3 * DAY);
    let used = e[LAPTOP].data.silence.used;
    assert!(used.abs_diff(now() - 3 * DAY) < 5);
    e[LAPTOP].sign_heard(i, 5, 60);
    assert!(e[LAPTOP].data.silence.used.abs_diff(now() - 60) < 5);
    // Older news moves nothing back, and no number breaks it.
    let used = e[LAPTOP].data.silence.used;
    e[LAPTOP].sign_heard(i, u64::MAX, u64::MAX);
    assert_eq!(e[LAPTOP].data.silence.used, used);
    // It may have waited at the relay: the time it names, never a later one.
    quiet(&mut e[LAPTOP], 8);
    (e[LAPTOP].links.values_mut()).for_each(|l| l.caught_up.clear());
    e[LAPTOP].sign_heard(i, now() - 5 * DAY, 0);
    assert!(e[LAPTOP].data.silence.used.abs_diff(now() - 5 * DAY) < 5);
    e[LAPTOP].sign_heard(i, u64::MAX, 0);
    assert!(e[LAPTOP].data.silence.used <= now());
    let mine = chat(&e[LAPTOP], phone).mine.as_ref().unwrap().recv_id;
    (e[LAPTOP].links.values_mut()).for_each(|l| {
        l.caught_up.insert(mine);
    });

    quiet(&mut e[LAPTOP], 8);
    stand(&mut e[LAPTOP], WARNING);
    e[LAPTOP].silence_run.go = [(bob, 0), (carol, u64::MAX)].into();
    e[LAPTOP].silence_step(now(), Duration::ZERO);
    assert_eq!(e[LAPTOP].silence_plan().unwrap().to, [carol]);
    e[LAPTOP].person_here();
    pump(&mut e, |e| {
        e[PHONE].silence().is_none() && texts(&e[BOB], phone).len() == 1
    })
    .await;
    assert_eq!(e[LAPTOP].silence_sent().len(), 1);
    settle(&mut e).await;
    assert!(texts(&e[3], phone).is_empty());
}

/// Set up on both while they cannot hear each other: the later one stays, on
/// every device, in whatever order the words come.
#[tokio::test(flavor = "multi_thread")]
async fn the_later_keeper_wins() {
    let net = Net::new("silencetwo").await;
    let mut e = four(&net).await;
    let (phone, laptop, bob) = (e[PHONE].me(), e[LAPTOP].me(), e[BOB].me());
    keep(&mut e, LAPTOP, &[bob]);
    keep(&mut e, PHONE, &[bob]);
    e[PHONE].data.silence.watch.as_mut().unwrap().seq += 5;
    pump(&mut e, |e| {
        e[LAPTOP].silence_plan().is_none() && e[LAPTOP].silence().is_some_and(|s| s.keeper == phone)
    })
    .await;
    settle(&mut e).await;
    assert!(e[PHONE].silence_plan().is_some());
    // An old word, passed on late, changes nothing and is answered.
    let old = SilenceWatch {
        seq: 1,
        device: laptop,
        due: Some(now() + DAY),
    };
    let i = e[PHONE].index(&laptop).unwrap();
    e[PHONE].watch_heard(i, old);
    assert!(e[PHONE].silence_plan().is_some() && e[PHONE].silence_run.asked.contains(&laptop));
    for bad in [
        SilenceWatch {
            seq: u64::MAX,
            ..old
        },
        SilenceWatch {
            seq: now() + 99,
            device: bob,
            ..old
        },
    ] {
        e[PHONE].watch_heard(i, bad);
        assert!(e[PHONE].silence_plan().is_some());
    }

    // Off, and on again on the laptop at once: both words come.
    e[PHONE].stop_silence().unwrap();
    pump(&mut e, |e| e[LAPTOP].silence().is_none()).await;
    keep(&mut e, LAPTOP, &[bob]);
    pump(&mut e, |e| {
        e[PHONE].silence().is_some_and(|s| s.keeper == laptop)
    })
    .await;
    assert!(e[LAPTOP].silence_plan().is_some());

    // The laptop taken off the list: it erases, the phone says it is off.
    e[PHONE].remove_device(&laptop).unwrap();
    pump(&mut e, |e| e[LAPTOP].silence_plan().is_none()).await;
    pump(&mut e, |e| e[PHONE].silence().is_none()).await;
}

/// A contact, or a device not on our list, says nothing here.
#[tokio::test]
async fn a_contact_has_no_say_in_it() {
    let mut e = crate::engine::carry::tests::two("silence-contact");
    let (a, b) = (e[0].me(), e[1].me());
    keep(&mut e, 1, &[a]);
    quiet(&mut e[1], 8);
    let before = e[1].data.silence.clone();
    let off = Body::SilenceWatch {
        seq: now() + 9,
        device: b,
        due: None,
    };
    let sign = Body::SignOfLife { at: now(), ago: 0 };
    for body in [sign, off] {
        let envelope = e[0].core().encrypt(&b, body).unwrap();
        e[1].receive(a, &envelope, &mut |_, _| {});
    }
    assert!(e[1].data.silence == before && e[1].silence_run.asked.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_keeper_waits_online_and_loses_nothing() {
    let net = Net::new("silenceoffline").await;
    let mut e = vec![net.engine("alice"), net.engine("bob")];
    befriend(&mut e, 0, 1).await;
    let a = e[0].me();
    let x = &mut e[1];
    let i = x.index(&a).unwrap();
    // What cannot be set up.
    assert!(x.keep_silence(&[], "", 7).is_err());
    assert!(x.keep_silence(&[i], "", 5).is_err());
    let long = "x".repeat(MAX_SILENCE_TEXT + 1);
    assert!(x.keep_silence(&[i], &long, 7).is_err());
    assert!(x.keep_silence(&[i], &long[1..], 7).is_ok());
    x.data.contacts[i].no_history = true;
    assert!(x.keep_silence(&[i], "", 7).is_err());
    x.data.contacts[i].no_history = false;
    x.keep_silence(&[i], "", 7).unwrap();
    assert!(!silence_message(7, " ").contains('\n'));

    // Offline the warning does not count.
    x.links.values_mut().for_each(|l| l.connected = false);
    quiet(x, 8);
    stand(x, WARNING * 2);
    assert_eq!(x.silence_plan().unwrap().warned, 0);
    x.links.values_mut().for_each(|l| l.connected = true);
    // A program stopped for a week ran for no more than a step of it, and
    // short ticks add up.
    x.silence_step(now(), Duration::from_secs(7 * DAY));
    (0..10).for_each(|_| x.silence_step(now(), Duration::from_millis(300)));
    assert_eq!(x.silence_plan().unwrap().warned, 63);
    // A clock ahead warns; back in time, the count starts over.
    x.data.silence.used = now() + 99 * DAY;
    x.silence_step(now(), STEP);
    assert_eq!(x.silence_plan().unwrap().warned, 0);
    assert!(x.silence().unwrap().due <= now() + 7 * DAY);

    // Not saved, not sent, still kept.
    quiet(x, 8);
    stand(x, WARNING);
    x.broken_disk = true;
    now_go(x);
    assert_eq!(x.silence_plan().unwrap().to, [a]);
    assert!(x.data.contacts[i].messages.iter().all(|m| !m.mine));
    x.broken_disk = false;
    // Nor in a backup.
    let mut copy = x.data.clone();
    copy.strip_conversations();
    assert!(copy.silence == data::Silence::default());

    // Nobody left: off, and it says so.
    x.happened.clear();
    x.data.contacts[i].blocked = true;
    x.silence_step(now(), Duration::ZERO);
    assert!(x.silence().is_none() && x.silence_plan().is_none());
    assert!(matches!(&x.happened[..], [Happened::Notice(n)] if n.contains("nobody is left")));
}

/// After a restart the rest goes, not all of it again.
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_between_two_messages_repeats_none() {
    let net = Net::new("silencecrash").await;
    let mut e = four(&net).await;
    let (phone, bob, carol) = (e[PHONE].me(), e[BOB].me(), e[3].me());
    keep(&mut e, LAPTOP, &[bob, carol]);
    quiet(&mut e[LAPTOP], 8);
    stand(&mut e[LAPTOP], WARNING);
    e[LAPTOP].silence_run.go = [(bob, 0), (carol, u64::MAX)].into();
    e[LAPTOP].silence_step(now(), Duration::ZERO);
    pump(&mut e, |e| texts(&e[BOB], phone).len() == 1).await;
    drop(e.remove(LAPTOP));
    e.insert(LAPTOP, net.restart("laptop"));
    pump(&mut e, |e| e[LAPTOP].silence_online()).await;
    now_go(&mut e[LAPTOP]);
    now_go(&mut e[LAPTOP]);
    pump(&mut e, |e| texts(&e[3], phone).len() == 1).await;
    settle(&mut e).await;
    assert_eq!(texts(&e[BOB], phone).len(), 1);
    assert_eq!(e[LAPTOP].silence_sent().len(), 2);
}

/// The word of the setup is lost with the program: a phone that knows of no
/// keeper gives no signs, so the next start says it again. And a sign that
/// waits at the relay is read before anything goes.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_word_and_a_late_sign_do_not_cry_wolf() {
    let net = Net::new("silencelost").await;
    let mut e = four(&net).await;
    let (phone, bob) = (e[PHONE].me(), e[BOB].me());
    keep(&mut e, LAPTOP, &[bob]);
    e[LAPTOP].tell_watch();
    assert!(chat(&e[LAPTOP], phone).silence_told.is_some());
    // The phone never got it.
    settle(&mut e).await;
    e[PHONE].data.silence = data::Silence::default();
    drop(e.remove(LAPTOP));
    e.insert(LAPTOP, net.restart("laptop"));
    pump(&mut e, |e| e[PHONE].silence().is_some()).await;

    // Connected, but a sign may still wait at the relay.
    quiet(&mut e[LAPTOP], 8);
    (e[LAPTOP].links.values_mut()).for_each(|l| l.caught_up.clear());
    stand(&mut e[LAPTOP], WARNING);
    assert_eq!(e[LAPTOP].silence_plan().unwrap().warned, 0);

    e[LAPTOP].data.silence.plan.as_mut().unwrap().warned = WARNING;
    e[LAPTOP].persist();
    drop(e.remove(LAPTOP));
    e[PHONE].data.silence.known = 0;
    e[PHONE].silence_run.tried = None;
    e[PHONE].person_here();
    e[PHONE].silence_step(now(), STEP);
    assert!(e[PHONE].silence_run.tried.is_some());
    settle(&mut e).await;
    e.insert(LAPTOP, net.restart("laptop"));
    now_go(&mut e[LAPTOP]);
    pump(&mut e, |e| !warned(&e[LAPTOP])).await;
    assert_eq!(e[LAPTOP].silence_plan().unwrap().to, [bob]);
    settle(&mut e).await;
    assert!(texts(&e[BOB], phone).is_empty());
}

/// `termchat alive` through a daemon: the engine is open, so only the
/// password tells a person from a script. The duress password erases.
#[tokio::test]
async fn only_the_password_says_alive() {
    let mut e = crate::engine::carry::tests::two("silence-alive");
    let a = e[0].me();
    keep(&mut e, 1, &[a]);
    let x = &mut e[1];
    let password = "correct horse battery staple violin";
    x.set_duress(password, Some("another long phrase of words"))
        .unwrap();
    quiet(x, 8);
    let used = x.data.silence.used;
    assert!(x.alive(b"a guess").is_err() && x.data.silence.used == used);
    assert_eq!(x.alive(password.as_bytes()), Ok(true));
    assert!(x.data.silence.used > used);
    assert_eq!(x.alive(b"another long phrase of words"), Ok(false));
    assert!(x.gone && !x.path.exists());
}

/// A phone sleeps between two alarms: its sleep counts while the warning
/// stands, and nothing goes before the relay has proved to be in reach.
#[tokio::test(flavor = "multi_thread")]
async fn sleep_counts_only_with_the_relay_in_reach() {
    let net = Net::new("silencesleep").await;
    let mut e = four(&net).await;
    let bob = e[BOB].me();
    keep(&mut e, LAPTOP, &[bob]);
    let x = &mut e[LAPTOP];
    let warned = |x: &Engine| x.silence_plan().unwrap().warned;
    let sleep = |x: &mut Engine, secs: u64| {
        x.silence_woke(Duration::from_secs(secs));
        x.silence_step(now(), Duration::ZERO);
    };
    let awake = |x: &mut Engine| x.silence_step(now(), HOLD);

    // The time ran out in the sleep: the warning begins now.
    quiet(x, 8);
    sleep(x, 5 * DAY);
    awake(x);
    let start = warned(x);
    assert!(start <= HOLD.as_secs() as u32);
    // An hour of sleep counts, but only when the relay answered after it.
    sleep(x, 3600);
    assert_eq!(warned(x), start);
    awake(x);
    assert!(warned(x) >= start + 3600);
    // Nor are the sleeps between wakes of a second lost.
    let before = warned(x);
    (0..6).for_each(|_| sleep(x, 600));
    awake(x);
    assert!((before + 3600..before + 3700).contains(&warned(x)));
    // Without a network for days: two hours count, not all of them.
    let before = warned(x);
    x.links.values_mut().for_each(|l| l.connected = false);
    for _ in 0..40 {
        sleep(x, 3600);
        awake(x);
    }
    assert_eq!(warned(x), before);
    x.links.values_mut().for_each(|l| l.connected = true);
    awake(x);
    assert!((before + 7200..before + 7300).contains(&warned(x)));

    // The day is over: after a sleep the message still waits for the relay.
    stand(x, WARNING);
    assert_eq!(x.silence_plan().unwrap().to, [bob]);
    x.silence_run.go = [(bob, 0)].into();
    sleep(x, 3600);
    x.silence_step(now(), HOLD / 2);
    assert_eq!(x.silence_plan().unwrap().to, [bob]);
    // A sign that waited there stops it.
    let mut other = x.silence_run.go.clone();
    x.person_here();
    awake(x);
    assert!(x.silence_plan().is_some_and(|p| p.warned == 0));
    // Without one it goes.
    quiet(x, 8);
    stand(x, WARNING);
    x.silence_run.go.append(&mut other);
    awake(x);
    assert!(x.silence_plan().is_none() && x.silence_sent().len() == 1);
}

/// `silence_tick` itself notices a sleep, or a clock that was set.
#[tokio::test(flavor = "multi_thread")]
async fn a_jump_of_the_clock_holds_the_message() {
    let net = Net::new("silencejump").await;
    let mut e = four(&net).await;
    let bob = e[BOB].me();
    keep(&mut e, LAPTOP, &[bob]);
    let x = &mut e[LAPTOP];
    x.silence_tick();
    x.silence_run.hold = Duration::ZERO;
    x.silence_tick();
    assert!(x.silence_run.hold.is_zero());
    let (at, _) = x.silence_run.ticked.unwrap();
    x.silence_run.ticked = Some((at, now() - 3600));
    x.silence_tick();
    assert!(!x.silence_run.hold.is_zero());
}

#[test]
fn the_alarm_comes_at_the_time_then_hourly() {
    assert_eq!(silence_alarm(1000, 10), 1000);
    assert_eq!(silence_alarm(1000, 1000), 4600);
    // The same moment however often it is asked, so arming again delays nothing.
    assert_eq!(silence_alarm(1000, 4599), 4600);
    assert_eq!(silence_alarm(1000, 4600), 8200);
    assert_eq!(silence_alarm(u64::MAX, u64::MAX), u64::MAX);
}

/// Audit 2026-12-29: unlocked before the word of the keeper came, and a clock
/// that ran ahead and was set right.
#[tokio::test(flavor = "multi_thread")]
async fn an_early_unlock_and_a_corrected_clock_still_tell_the_keeper() {
    let net = Net::new("silenceearly").await;
    let mut e = four(&net).await;
    let (laptop, bob) = (e[LAPTOP].me(), e[BOB].me());
    e[PHONE].person_here();
    let here = e[PHONE].silence_run.here;
    keep(&mut e, LAPTOP, &[bob]);
    quiet(&mut e[LAPTOP], 8);
    pump(&mut e, |e| e[PHONE].silence().is_some()).await;
    pump(&mut e, |e| e[LAPTOP].silence().unwrap().seen >= Some(here)).await;
    assert!(!warned(&e[LAPTOP]));

    settle(&mut e).await;
    let x = &mut e[PHONE];
    x.data.silence.known = now() + 3 * DAY;
    x.silence_step(now(), Duration::ZERO);
    assert!(x.data.silence.known <= now());
    x.data.silence.watch.as_mut().unwrap().due = Some(now() - 1);
    x.data.silence.used = now() + 5;
    x.silence_run.tried = None;
    assert!(x.owes_sign(now()) && !x.sign_given());
    assert_eq!(x.data.silence.watch.unwrap().device, laptop);
}

/// Audit 2026-12-29: a request nobody answered yet is no contact to tell, and
/// a message that waits is not called sent.
#[tokio::test]
async fn only_an_accepted_contact_and_only_a_sent_message() {
    let (mut e, dir) = super::super::tests::offline("silence-queued");
    e.data.push_person(super::super::tests::contact(4, "bob"));
    let i = e.index(&[4; 32]).unwrap();
    let theirs = e.data.contacts[i].theirs.take();
    assert!(e.silence_takes(i).is_err());
    e.data.contacts[i].theirs = theirs.or(Some(data::Addr {
        relay_url: "ws://127.0.0.1:9".into(),
        onion_url: None,
        send_id: [1; 16],
    }));
    e.data.contacts[i].request_pending = true;
    assert!(e.silence_takes(i).is_err());
    e.data.contacts[i].request_pending = false;
    e.silence_takes(i).unwrap();

    let key = e.data.contacts[i].key;
    e.keep_silence(&[i], "", 7).unwrap();
    assert!(e.silence_send(key, now()));
    e.silence_over();
    assert!(e.silence_went().contains("not sent yet"));
    e.data.contacts[i].messages.last_mut().unwrap().status = Status::Failed("full".into());
    assert!(e.silence_went().contains("not sent: full"));
    e.data.contacts[i].messages.last_mut().unwrap().status = Status::Sent;
    assert!(!e.silence_went().contains("not sent"));

    e.data.contacts[i].silence_told = Some(SilenceTold { seq: 1, due: None });
    let mut backup = e.data.clone();
    backup.strip_conversations();
    assert!(backup.contacts.iter().all(|c| c.silence_told.is_none()));
    drop(e);
    let _ = std::fs::remove_dir_all(dir);
}

/// A program without a screen says the warning once, again for the next one.
#[tokio::test]
async fn a_command_says_the_warning_once() {
    let (mut e, dir) = super::super::tests::offline("silence-says");
    let due = |e: &mut Engine, due| {
        let (seq, device) = (1, e.me());
        e.data.silence.watch = Some(SilenceWatch {
            seq,
            device,
            due: Some(due),
        });
    };
    for _ in 0..2 {
        due(&mut e, now() - 1);
        assert!(e.silence_warns() && !e.silence_warns());
        due(&mut e, now() + DAY);
        assert!(!e.silence_warns());
    }
    // Not to who is here while the keeper has yet to hear of it.
    due(&mut e, now() - 1);
    e.silence_run.here = now();
    assert!(!e.silence_warns());
    drop(e);
    let _ = std::fs::remove_dir_all(dir);
}
