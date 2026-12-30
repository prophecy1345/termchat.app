//! ADR-095, "How it is tested without boards": two engines, a real relay that
//! can be turned off, and an air that loses, repeats and reorders packets.

use super::super::near::tests::{
    Net, all_sent, befriend, chat, offline, pump, settle, texts, turn, whole,
};
use super::*;
use crate::lora::Modem;
use crate::lora::tests::Dice;
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};

struct Air {
    dice: Dice,
    loss: u64,
    flying: Vec<(u64, usize, Vec<u8>)>,
    clock: u64,
    /// All that was ever sent, and by whom.
    heard: Vec<(usize, Vec<u8>)>,
    /// Someone who answers every message with a forged `Got`.
    forger: bool,
}

impl Air {
    fn new(seed: u64, loss: u64) -> Self {
        Self {
            dice: Dice::new(seed),
            loss,
            flying: Vec::new(),
            clock: 0,
            heard: Vec::new(),
            forger: false,
        }
    }

    /// One second of the air. The engines' clocks run with it.
    fn second(&mut self, e: &mut [Box<Engine>]) {
        self.clock += 1;
        e.iter_mut()
            .for_each(|x| x.radio.ahead += Duration::from_secs(1));
        turn(e);
        // Saves wait by the real clock, and answers for them.
        for x in e.iter_mut().filter(|x| !x.unsaved.is_empty()) {
            x.persist();
        }
        for (n, x) in e.iter_mut().enumerate() {
            for p in std::mem::take(&mut x.radio.sent) {
                self.heard.push((n, p.clone()));
                for _ in 0..1 + u64::from(self.dice.chance(10)) {
                    self.flying
                        .push((self.clock + self.dice.roll() % 10, n, p.clone()));
                }
            }
        }
        let flying = std::mem::take(&mut self.flying);
        let (land, fly) = flying.into_iter().partition(|(at, ..)| *at <= self.clock);
        self.flying = fly;
        let land: Vec<(u64, usize, Vec<u8>)> = land;
        for (_, from, p) in land {
            for (_, x) in e.iter_mut().enumerate().filter(|(to, _)| *to != from) {
                if !self.dice.chance(self.loss) {
                    x.radio_packet(from as u32 + 1, &p, &mut |_, _| {});
                }
            }
            if self.forger && p[1] == 0 {
                let got = [&[1, 2], &p[2..6]].concat();
                e[from].radio_packet(666, &got, &mut |_, _| {});
            }
        }
    }

    /// Until `done`, at most so many seconds.
    #[track_caller]
    fn run(&mut self, e: &mut [Box<Engine>], most: u64, done: impl Fn(&[Box<Engine>]) -> bool) {
        for _ in 0..most {
            if done(e) {
                return;
            }
            self.second(e);
        }
        assert!(done(e), "not done in {most} s");
    }

    fn pause(&mut self, e: &mut [Box<Engine>], seconds: u64) {
        (0..seconds).for_each(|_| self.second(e));
    }
}

const LONG_FAST: Modem = Modem {
    spread: 11,
    bandwidth: 250_000.0,
    coding: 5,
};

/// As if a board said hello.
fn board(x: &mut Engine) {
    x.radio.station.modem = LONG_FAST;
    x.radio.view = RadioView::Ready {
        place_known: false,
        uplink: false,
    };
}

/// Alice and bob have written to each other, and both have a radio.
async fn far(net: &Net) -> Vec<Box<Engine>> {
    let mut e = vec![net.engine("alice"), net.engine("bob")];
    befriend(&mut e, 0, 1).await;
    let (a, b) = (e[0].me(), e[1].me());
    // Both ways, so that no message is the first of its session any more.
    e[0].send(0, "hello").unwrap();
    pump(&mut e, |e| texts(&e[1], a) == ["hello"]).await;
    e[1].send(0, "hello you").unwrap();
    pump(&mut e, |e| texts(&e[0], b).len() == 2).await;
    // After the greetings: on a slow computer they would be kept, or not.
    e.iter_mut().for_each(|x| x.set_radio(true));
    let told = |x: &Engine, k| {
        let l = &chat(x, k).lora;
        l.ours && l.theirs && !l.owed
    };
    pump(&mut e, |e| told(&e[0], b) && told(&e[1], a)).await;
    settle(&mut e).await;
    e.iter_mut().for_each(|x| board(x));
    e
}

fn with(x: &Engine) -> usize {
    (x.data.contacts.iter())
        .position(|c| !c.notes)
        .unwrap_or_default()
}

fn say(x: &mut Engine, text: &str) {
    let i = with(x);
    x.send(i, text).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_text_goes_over_the_air_only_when_nothing_else_works() {
    let net = Net::new("lora").await;
    let mut e = far(&net).await;
    let (a, b) = (e[0].me(), e[1].me());
    let mut air = Air::new(1, 0);
    say(&mut e[0], "by the relay");
    pump(&mut e, |e| texts(&e[1], a).contains(&"by the relay")).await;
    air.pause(&mut e, 60);
    assert!(air.heard.is_empty(), "the relay works, and it transmits");

    let before = net.envelopes().await;
    net.off();
    pump(&mut e, offline).await;
    say(&mut e[0], "do you hear me?");
    air.pause(&mut e, 25);
    assert!(air.heard.is_empty(), "it did not wait for the relay");
    assert!(!e[0].radio_alone(&b));
    air.run(&mut e, 120, |e| {
        texts(&e[1], a).contains(&"do you hear me?")
    });
    assert!(e[0].radio_alone(&b));
    let last = |x: &Engine, k| chat(x, k).messages.last().unwrap().clone();
    assert!(last(&e[1], a).radio);
    air.run(&mut e, 60, |e| last(&e[0], b).radio);
    // Someone said it came. We do not call it sent.
    assert!(matches!(last(&e[0], b).status, Status::Sending(_)));
    say(&mut e[1], "loud and clear");
    air.run(&mut e, 120, |e| texts(&e[0], b).contains(&"loud and clear"));
    // Bob says inside Olm what he read, ten minutes later.
    air.run(&mut e, 900, |e| all_sent(&e[0], b));
    assert!(
        chat(&e[0], b)
            .near
            .kept
            .iter()
            .all(|k| !k.radio || k.msg.is_none())
    );

    // The relay is back: what it hears of is dropped as repeats.
    net.on(&e);
    pump(&mut e, super::super::near::tests::linked).await;
    settle(&mut e).await;
    pump(&mut e, |e| all_sent(&e[0], b) && all_sent(&e[1], a)).await;
    settle(&mut e).await;
    for (x, k) in [(0, b), (1, a)] {
        whole(&e[x], k);
        assert_eq!(texts(&e[x], k).len(), 5);
        let saved = serde_json::to_value(&chat(&e[x], k).messages).unwrap();
        assert!(!saved.to_string().contains("radio"));
    }
    assert!(net.envelopes().await >= before);
}

/// 30% loss, with doubled and reordered packets: all of it, in order, once,
/// also far past what goes without a word from the reader.
#[tokio::test(flavor = "multi_thread")]
async fn a_bad_air_keeps_every_message_and_their_order() {
    for seed in [1, 2] {
        let net = Net::new(&format!("lora-bad{seed}")).await;
        let mut e = far(&net).await;
        let (a, b) = (e[0].me(), e[1].me());
        net.off();
        pump(&mut e, offline).await;
        let mut air = Air::new(seed, 30);
        let mut want: [Vec<String>; 2] = Default::default();
        for n in 0..30 {
            for side in 0..2 {
                let text = format!("{side}-{n}");
                say(&mut e[side], &text);
                want[side].push(text);
            }
        }
        let got = |x: &Engine, k, side: usize| -> Vec<String> {
            let all = texts(x, k).into_iter().map(str::to_string);
            all.filter(|t| t.starts_with(&format!("{side}-"))).collect()
        };
        air.run(&mut e, 40 * 3600, |e| {
            got(&e[1], a, 0).len() == 30 && got(&e[0], b, 1).len() == 30
        });
        assert_eq!(got(&e[1], a, 0), want[0]);
        assert_eq!(got(&e[0], b, 1), want[1]);
        whole(&e[0], b);
        whole(&e[1], a);
        nobody_is_named(&air, &e);
    }
}

/// `turns` short texts each way, one after another.
fn talk(air: &mut Air, e: &mut [Box<Engine>], turns: usize) {
    let (a, b) = (e[0].me(), e[1].me());
    for n in 0..turns {
        for (from, to, who) in [(0, 1, a), (1, 0, b)] {
            let text = format!("turn {from}-{n}");
            say(&mut e[from], &text);
            air.run(e, 4 * 3600, |e| texts(&e[to], who).contains(&&*text));
        }
    }
}

/// Amendment 1: Olm keeps five receiving chains, and each turn takes one.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_text_outlives_many_turns() {
    let net = Net::new("lora-turns").await;
    let mut e = far(&net).await;
    let (a, b) = (e[0].me(), e[1].me());
    net.off();
    pump(&mut e, offline).await;
    let long = "long ".repeat(200) + "end";
    say(&mut e[0], &long);
    let mut air = Air::new(3, 0);
    talk(&mut air, &mut e, 20);
    assert!(!texts(&e[1], a).contains(&&*long));
    net.on(&e);
    pump(&mut e, |e| texts(&e[1], a).contains(&&*long)).await;
    settle(&mut e).await;
    assert_eq!(texts(&e[1], a).len(), 2 + 40 + 1);
    whole(&e[0], b);
    whole(&e[1], a);
}

/// Amendment 1: a quick chat over the relay, not confirmed by `have` yet, does
/// not stop the radio that takes over.
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_over_the_relay_goes_on_by_radio() {
    let net = Net::new("lora-over").await;
    let mut e = far(&net).await;
    let who = [e[0].me(), e[1].me()];
    e.iter_mut().for_each(|x| x.receipts = false);
    for n in 0..8 {
        for from in [0, 1] {
            let text = format!("relay {from}-{n}");
            say(&mut e[from], &text);
            pump(&mut e, |e| {
                texts(&e[1 - from], who[from]).contains(&&*text)
                    && all_sent(&e[from], who[1 - from])
            })
            .await;
        }
    }
    let open = |k: &&data::Kept| !k.proved && k.air == data::Air::Yes;
    assert!(chat(&e[0], who[1]).near.kept.len() > 4);
    assert!(chat(&e[0], who[1]).near.kept.iter().filter(open).count() < 4);
    net.off();
    pump(&mut e, offline).await;
    talk(&mut Air::new(6, 0), &mut e, 6);
}

/// Amendment 1: one that was encrypted before the radio took over, and does
/// not fit it, stops the radio in time. What does fit goes by radio itself.
#[tokio::test(flavor = "multi_thread")]
async fn what_waits_on_the_relay_is_not_pushed_out() {
    let net = Net::new("lora-behind").await;
    let mut e = far(&net).await;
    let (a, b) = (e[0].me(), e[1].me());
    net.off();
    pump(&mut e, offline).await;
    let encrypted = |x: &mut Engine, body| {
        x.transmit(&b, body).unwrap();
        x.data.contacts[with(x)].near.kept.last().unwrap().client_id
    };
    let small = encrypted(&mut e[0], Body::Understands { level: 27 });
    let mut air = Air::new(4, 0);
    talk(&mut air, &mut e, 12);
    let kept = |x: &Engine, id| {
        chat(x, b)
            .near
            .kept
            .iter()
            .any(|k| k.client_id == id && !k.radio)
    };
    assert!(!kept(&e[0], small), "it did not go by radio");

    let long = "long ".repeat(200) + "end";
    let body = Body::Message {
        id: 77,
        sent_at: 1,
        expires_in: None,
        reply_to: None,
        text: long.clone(),
    };
    encrypted(&mut e[0], body);
    for n in 0..12 {
        say(&mut e[0], &format!("after {n}"));
        say(&mut e[1], &format!("back {n}"));
        air.pause(&mut e, 900);
    }
    let came = (texts(&e[1], a).iter())
        .filter(|t| t.starts_with("after"))
        .count();
    assert!((1..12).contains(&came), "{came} came");
    assert!(e[0].radio_stuck(with(&e[0])));
    assert_eq!(
        e[0].radio_hint(&b, "hi").unwrap(),
        "Waiting for your contact to confirm earlier messages"
    );
    net.on(&e);
    pump(&mut e, |e| {
        let all = |x, k, what: &str| texts(x, k).iter().filter(|t| t.starts_with(what)).count();
        all(&e[1], a, "after") == 12 && all(&e[0], b, "back") == 12 && all(&e[1], a, "long") == 1
    })
    .await;
    settle(&mut e).await;
    whole(&e[0], b);
    whole(&e[1], a);
}

/// Every packet, and every envelope put together from them: no permanent key,
/// no nickname, never a message that names its sender.
fn nobody_is_named(air: &Air, e: &[Box<Engine>]) {
    let mut secret: Vec<Vec<u8>> = Vec::new();
    for x in e {
        let id = x.core_at(0).identity();
        secret.push(id.ed25519.to_vec());
        secret.push(id.curve25519.to_vec());
        secret.push(x.data.nickname.clone().into_bytes());
    }
    let mut whole: BTreeMap<(usize, Vec<u8>), BTreeMap<u8, Vec<u8>>> = BTreeMap::new();
    for (from, p) in &air.heard {
        assert!(p.len() <= 227);
        if p[1] == 0 {
            let message = whole.entry((*from, p[2..6].to_vec())).or_default();
            message.insert(p[6], p[8..].to_vec());
        }
    }
    assert!(!whole.is_empty());
    let messages = whole
        .values()
        .map(|m| m.values().flatten().copied().collect());
    for bytes in messages.chain(air.heard.iter().map(|(_, p)| p.clone())) {
        let bytes: Vec<u8> = bytes;
        for s in &secret {
            assert!(!bytes.windows(s.len()).any(|w| w == s), "someone is named");
        }
        if let Ok(envelope) = proto::Envelope::decode(&bytes) {
            assert_eq!(envelope.olm_type, 1, "it names its sender");
        }
    }
}

/// Jammed, with a forged `Got` for each message: they stop after twenty, and
/// once the relay is back nothing was lost.
#[tokio::test(flavor = "multi_thread")]
async fn forged_answers_lose_nothing() {
    let net = Net::new("lora-forged").await;
    let mut e = far(&net).await;
    let a = e[0].me();
    net.off();
    pump(&mut e, offline).await;
    let mut air = Air::new(5, 100);
    air.forger = true;
    let want: Vec<String> = (0..60).map(|n| format!("m{n}")).collect();
    want.iter().for_each(|t| say(&mut e[0], t));
    air.pause(&mut e, 5 * 3600);
    let ids: BTreeSet<Vec<u8>> = (air.heard.iter())
        .filter(|(n, p)| *n == 0 && p[1] == 0)
        .map(|(_, p)| p[2..6].to_vec())
        .collect();
    assert!((10..=AHEAD as usize).contains(&ids.len()), "{}", ids.len());
    net.on(&e);
    pump(&mut e, |e| texts(&e[1], a).len() == 62).await;
    assert_eq!(texts(&e[1], a)[2..], want);
    whole(&e[1], a);
}

/// Audit 2026-12-23, finding 19: what the person did goes over the air, and
/// what the app says by itself waits for the relay.
#[tokio::test(flavor = "multi_thread")]
async fn receipts_wait_for_the_relay() {
    let net = Net::new("lora-receipts").await;
    let mut e = far(&net).await;
    let (a, b) = (e[0].me(), e[1].me());
    assert!(e[1].receipts);
    net.off();
    pump(&mut e, offline).await;
    say(&mut e[0], "one");
    let mut air = Air::new(7, 0);
    air.run(&mut e, 200, |e| texts(&e[1], a).contains(&"one"));
    // Its receipt is due, and waits as it is: encrypted, it would fall behind.
    let i = with(&e[1]);
    e[1].data.contacts[i].receipts.due = Some(0);
    air.pause(&mut e, 300);
    let kept = &chat(&e[1], a).near.kept;
    assert!(kept.iter().all(|k| k.relayed || k.air != data::Air::No));
    let parts = |air: &Air| {
        air.heard
            .iter()
            .filter(|(n, p)| *n == 1 && p[1] == 0)
            .count()
    };
    assert_eq!(parts(&air), 0, "the receipt went over the air");
    // A text after it does not wait for it.
    say(&mut e[1], "two");
    air.run(&mut e, 200, |e| texts(&e[0], b).contains(&"two"));
    net.on(&e);
    pump(&mut e, |e| {
        chat(&e[0], b)
            .messages
            .iter()
            .any(|m| m.text == "one" && m.delivered)
    })
    .await;
    whole(&e[0], b);
    whole(&e[1], a);
}

/// Two real firmwares without a radio (`meshtasticd --sim`), named in
/// `TERMCHAT_MESH` as `host:port,host:port`: CI runs it, see ci.yml. What one
/// puts on the air comes back marked and is given to the other, as if heard.
#[test]
#[ignore = "needs two meshtasticd"]
fn two_real_firmwares_carry_a_chat() {
    let at = std::env::var("TERMCHAT_MESH").unwrap();
    let at: Vec<String> = at.split(',').map(str::to_string).collect();
    let places = crate::board::tests::mesh(&at);
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let net = Net::new("lora-firmware").await;
        let mut e = far(&net).await;
        let (a, b) = (e[0].me(), e[1].me());
        for (x, place) in e.iter_mut().zip(&places) {
            x.radio_open(place).unwrap();
        }
        let ready = |x: &Engine| matches!(x.radio_view(), RadioView::Ready { .. });
        pump(&mut e, |e| ready(&e[0]) && ready(&e[1])).await;
        net.off();
        pump(&mut e, offline).await;
        turn(&mut e);
        e.iter_mut().for_each(|x| x.radio.ahead += ALONE);
        let long = "z".repeat(LORA_TEXT);
        say(&mut e[0], &long);
        pump(&mut e, |e| texts(&e[1], a).contains(&long.as_str())).await;
        say(&mut e[1], "over a real firmware");
        pump(&mut e, |e| {
            texts(&e[0], b).contains(&"over a real firmware")
        })
        .await;
        pump(&mut e, |e| chat(&e[1], a).messages.last().unwrap().radio).await;
        whole(&e[0], b);
        whole(&e[1], a);
    });
}

/// A new session's first messages carry the sender's permanent key.
#[tokio::test(flavor = "multi_thread")]
async fn the_first_messages_of_a_session_stay_off_the_air() {
    let net = Net::new("lora-first").await;
    let mut e = far(&net).await;
    let b = e[1].me();
    net.off();
    pump(&mut e, offline).await;
    // As after a restore: the next one begins a session.
    let i = with(&e[0]);
    say(&mut e[0], "an ordinary one");
    let k = e[0].data.contacts[i].near.kept.last_mut().unwrap();
    let mut first = near::opened(k).unwrap();
    first.olm_type = 0;
    k.envelope = B64.encode(first.encode());
    let mut air = Air::new(2, 0);
    // Before they say what they read of each other.
    air.pause(&mut e, 400);
    assert!(air.heard.is_empty(), "it went out");
    // Nor do we read one.
    e[0].radio_packet(9, &[1, 0, 0, 0, 0, 0, 0, 1, 1], &mut |_, _| {});
    let _ = b;
}

/// A long text waits for another way; a short one after it does not.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_text_waits_and_a_short_one_goes() {
    let net = Net::new("lora-long").await;
    let mut e = far(&net).await;
    let a = e[0].me();
    net.off();
    pump(&mut e, offline).await;
    let long = "x".repeat(LORA_TEXT + 200);
    let fits = "y".repeat(LORA_TEXT);
    say(&mut e[0], &long);
    say(&mut e[0], &fits);
    let mut air = Air::new(3, 0);
    air.run(&mut e, 300, |e| texts(&e[1], a).contains(&fits.as_str()));
    assert!(!texts(&e[1], a).contains(&long.as_str()));
    net.on(&e);
    pump(&mut e, |e| texts(&e[1], a).contains(&long.as_str())).await;
    whole(&e[1], a);
}

/// ADR-097, amendment 1: a file takes everything that waits, not only as much
/// as is prepared for the radio, and the radio goes on after it.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_takes_more_than_the_radio_prepares() {
    for count in [QUEUE - 1, QUEUE, QUEUE + 1, 230] {
        let net = Net::new(&format!("lora-file-{count}")).await;
        let mut e = far(&net).await;
        let who = [e[0].me(), e[1].me()];
        e.iter_mut().for_each(|x| x.set_carry(true));
        net.off();
        pump(&mut e, offline).await;
        for n in 0..count {
            say(&mut e[0], &format!("{n}"));
        }
        let carry = |e: &mut [Box<Engine>], from: usize| {
            let (_, file) = e[from].carry_write(&who[1 - from]).unwrap();
            e[1 - from].carry_read(&file, false).unwrap();
        };
        carry(&mut e, 0);
        let came = texts(&e[1], who[0]).len() - 2;
        assert!(came == count || (count > 200 && came > 150), "{came}");
        // The rest of a full store goes once this is confirmed.
        carry(&mut e, 1);
        carry(&mut e, 0);
        assert_eq!(texts(&e[1], who[0]).len(), 2 + count);
        carry(&mut e, 1);
        talk(&mut Air::new(7, 0), &mut e, 4);
        net.on(&e);
        pump(&mut e, |e| all_sent(&e[0], who[1])).await;
        settle(&mut e).await;
        assert_eq!(texts(&e[1], who[0]).len(), 2 + count + 8);
        whole(&e[0], who[1]);
        whole(&e[1], who[0]);
    }
}

/// The same with a file that never got there: the radio carries it all, in
/// order, within its own limits.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_file_leaves_everything_to_the_radio() {
    let net = Net::new("lora-file-lost").await;
    let mut e = far(&net).await;
    let (a, b) = (e[0].me(), e[1].me());
    e.iter_mut().for_each(|x| x.set_carry(true));
    net.off();
    pump(&mut e, offline).await;
    let said: Vec<String> = (0..40).map(|n| format!("{n}")).collect();
    said.iter().for_each(|t| say(&mut e[0], t));
    e[0].carry_write(&b).unwrap();
    let mut air = Air::new(8, 10);
    air.run(&mut e, 8 * 3600, |e| texts(&e[1], a).len() == 2 + 40);
    assert_eq!(texts(&e[1], a)[2..], said);
    whole(&e[1], a);
}

/// Closed in the middle and opened again without a relay: nothing lost,
/// nothing twice.
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_goes_on_with_what_was_left() {
    let net = Net::new("lora-restart").await;
    let mut e = far(&net).await;
    let a = e[0].me();
    net.off();
    pump(&mut e, offline).await;
    let mut air = Air::new(4, 20);
    for n in 0..6 {
        say(&mut e[0], &format!("r{n}"));
    }
    air.run(&mut e, 3 * 3600, |e| texts(&e[1], a).len() == 4);
    let ahead = e[0].radio.ahead;
    drop(e.remove(0));
    let mut again = net.restart("alice");
    again.radio.on = true;
    again.set_nearby(false);
    again.radio.ahead = ahead;
    board(&mut again);
    e.insert(0, again);
    air.run(&mut e, 6 * 3600, |e| texts(&e[1], a).len() == 8);
    let want: Vec<String> = (0..6).map(|n| format!("r{n}")).collect();
    assert_eq!(texts(&e[1], a)[2..], want);
    whole(&e[1], a);
}

#[tokio::test(flavor = "multi_thread")]
async fn off_or_blocked_is_silent() {
    let net = Net::new("lora-off").await;
    let mut e = far(&net).await;
    let (a, b) = (e[0].me(), e[1].me());
    assert!(e[0].radio_with(&b));
    // Off on one side: the other hears of it, and stops.
    e[1].set_radio(false);
    assert_eq!(*e[1].radio_view(), RadioView::Off);
    pump(&mut e, |e| !chat(&e[0], b).lora.theirs).await;
    net.off();
    pump(&mut e, offline).await;
    let mut air = Air::new(6, 0);
    say(&mut e[0], "anyone?");
    air.pause(&mut e, 300);
    assert!(air.heard.is_empty());
    net.on(&e);
    pump(&mut e, |e| texts(&e[1], a).contains(&"anyone?")).await;
    // On again: both know without asking.
    e[1].set_radio(true);
    board(&mut e[1]);
    pump(&mut e, |e| e[0].radio_with(&b) && e[1].radio_with(&a)).await;
    // Blocked: what waits is not for them any more, and theirs is not read.
    net.off();
    pump(&mut e, offline).await;
    let i = with(&e[0]);
    e[0].block(i, true);
    say(&mut e[1], "still there?");
    air.pause(&mut e, 600);
    assert!(air.heard.iter().all(|(n, _)| *n == 1), "it answered");
    assert!(!e[0].radio_with(&b));
    // No board and no setting: nothing is opened.
    assert!(e[1].radio_open("not a place at all").is_err());
    e[1].set_radio(false);
    assert!(e[1].radio_open("/dev/null").is_err());
}
