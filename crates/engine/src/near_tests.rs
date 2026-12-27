//! ADR-091, section "Acceptance": two engines, a real relay behind a gate
//! that turns the internet off, and the local network of this machine.

use super::*;
use crate::{Setup, Unlocked};
use std::panic::Location;
use termchat_relay::{Config, Limits, Rate};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

const PASSWORD: &str = "correct horse battery staple violin";

pub(in crate::engine) struct Net {
    url: String,
    metrics: SocketAddr,
    up: watch::Sender<bool>,
    dir: PathBuf,
}

impl Net {
    pub(in crate::engine) async fn new(label: &str) -> Self {
        let bind = || TcpListener::bind("127.0.0.1:0");
        let (relay, metrics, gate) = (
            bind().await.unwrap(),
            bind().await.unwrap(),
            bind().await.unwrap(),
        );
        let (behind, metrics_at) = (relay.local_addr().unwrap(), metrics.local_addr().unwrap());
        let url = format!("ws://127.0.0.1:{}/", gate.local_addr().unwrap().port());
        let config = Config {
            trust_proxy: false,
            trusted_proxies: Vec::new(),
            db: None,
            reports: None,
            limits: Limits {
                queues_per_ip: Rate::per(1000.0, 3600.0),
                sends_per_queue: Rate::per(1000.0, 1.0),
                ..Limits::default()
            },
        };
        tokio::spawn(termchat_relay::serve_with_metrics(
            relay,
            None,
            Some(metrics),
            config,
        ));
        let (up, open) = watch::channel(true);
        tokio::spawn(async move {
            while let Ok((mut from, _)) = gate.accept().await {
                let mut open = open.clone();
                tokio::spawn(async move {
                    if !*open.borrow_and_update() {
                        return;
                    }
                    let mut to = TcpStream::connect(behind).await.unwrap();
                    tokio::select! {
                        _ = tokio::io::copy_bidirectional(&mut from, &mut to) => {}
                        _ = open.changed() => {}
                    }
                });
            }
        });
        let dir =
            std::env::temp_dir().join(format!("termchat-near-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self {
            url,
            metrics: metrics_at,
            up,
            dir,
        }
    }

    pub(in crate::engine) fn engine(&self, name: &str) -> Box<Engine> {
        let setup = Setup {
            relay_url: &self.url,
            onion_url: None,
            tor: false,
            nickname: name,
            password: PASSWORD,
        };
        Engine::setup(&self.dir.join(name), &setup).unwrap()
    }

    /// The app again after a restart, nearby on as its settings say.
    pub(in crate::engine) fn restart(&self, name: &str) -> Box<Engine> {
        let state = self.dir.join(name);
        let Ok(Unlocked::Open(mut e)) = Engine::unlock(&state, PASSWORD.as_bytes()) else {
            panic!("{name} does not open");
        };
        e.near.on = true;
        e
    }

    pub(in crate::engine) fn off(&self) {
        self.up.send(false).unwrap();
    }

    pub(in crate::engine) fn on(&self, e: &[Box<Engine>]) {
        self.up.send(true).unwrap();
        e.iter()
            .flat_map(|x| x.links.values())
            .for_each(|l| l.relay.hurry());
    }

    /// Envelopes the relay ever took.
    pub(in crate::engine) async fn envelopes(&self) -> u64 {
        let mut s = TcpStream::connect(self.metrics).await.unwrap();
        let ask = b"GET /metrics HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n";
        s.write_all(ask).await.unwrap();
        let mut page = String::new();
        s.read_to_string(&mut page).await.unwrap();
        let line = page
            .lines()
            .find_map(|l| l.strip_prefix("termchat_relay_envelopes_total "));
        line.unwrap().trim().parse().unwrap()
    }
}

impl Drop for Net {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub(in crate::engine) fn turn(e: &mut [Box<Engine>]) {
    for x in e.iter_mut() {
        while let Ok(ev) = x.events.try_recv() {
            x.on_relay(ev);
        }
        x.tick();
    }
}

#[track_caller]
pub(in crate::engine) fn pump(
    e: &mut [Box<Engine>],
    done: impl Fn(&[Box<Engine>]) -> bool,
) -> impl Future<Output = ()> {
    let step = Location::caller();
    async move {
        let deadline = Instant::now() + Duration::from_secs(60);
        while !done(e) {
            assert!(Instant::now() < deadline, "timed out: {step}");
            turn(e);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

pub(in crate::engine) async fn settle(e: &mut [Box<Engine>]) {
    let until = Instant::now() + Duration::from_millis(1200);
    pump(e, |_| Instant::now() > until).await;
}

pub(in crate::engine) fn linked(e: &[Box<Engine>]) -> bool {
    e.iter().all(|x| x.links.values().all(|l| l.connected))
}

pub(in crate::engine) fn offline(e: &[Box<Engine>]) -> bool {
    e.iter().all(|x| x.links.values().all(|l| !l.connected))
}

/// The chat of `x` with `who`.
pub(in crate::engine) fn chat(x: &Engine, who: Ed25519Key) -> &Contact {
    &x.data.contacts[x.index(&who).unwrap()]
}

pub(in crate::engine) fn texts(x: &Engine, who: Ed25519Key) -> Vec<&str> {
    let real = |m: &&Msg| m.status != Status::System && m.file.is_none();
    let rows = chat(x, who).messages.iter().filter(real);
    rows.map(|m| m.text.as_str()).collect()
}

/// The row that says `text`.
fn row(x: &Engine, who: Ed25519Key, text: &str) -> usize {
    let rows = &chat(x, who).messages;
    rows.iter().position(|m| m.text == text).unwrap()
}

/// Every message of ours to them counts as sent.
pub(in crate::engine) fn all_sent(x: &Engine, who: Ed25519Key) -> bool {
    let mut mine = chat(x, who).messages.iter().filter(|m| m.mine);
    mine.all(|m| m.status == Status::Sent)
}

/// Nothing doubled, nothing said to be missing.
pub(in crate::engine) fn whole(x: &Engine, who: Ed25519Key) {
    let c = chat(x, who);
    let system: Vec<_> = (c.messages.iter())
        .filter(|m| m.status == Status::System && m.text.contains("message(s)"))
        .map(|m| &m.text)
        .collect();
    assert!(system.is_empty(), "{system:?}");
    let mut ids: Vec<_> = c.messages.iter().filter_map(|m| m.id).collect();
    let all = ids.len();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), all, "a message came twice");
}

pub(in crate::engine) async fn befriend(e: &mut [Box<Engine>], a: usize, b: usize) {
    pump(e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    let invite = e[b].invite().unwrap();
    e[a].add(&invite, false).unwrap();
    let (ka, kb) = (e[a].me(), e[b].me());
    pump(e, |e| e[b].index(&ka).is_some()).await;
    let i = e[b].index(&ka).unwrap();
    e[b].accept(i);
    pump(e, |e| {
        [(a, kb), (b, ka)]
            .iter()
            .all(|(x, k)| chat(&e[*x], *k).understands >= NEAR_LEVEL)
    })
    .await;
}

/// Alice and bob, contacts with nearby on and their keys exchanged.
pub(in crate::engine) async fn friends(net: &Net) -> Vec<Box<Engine>> {
    let mut e = vec![net.engine("alice"), net.engine("bob")];
    befriend(&mut e, 0, 1).await;
    e.iter_mut().for_each(|x| x.set_nearby(true));
    let (a, b) = (e[0].me(), e[1].me());
    let known = |x: &Engine, k| {
        let n = &chat(x, k).near;
        n.ours.is_some() && n.theirs.is_some() && !n.owed
    };
    pump(&mut e, |e| known(&e[0], b) && known(&e[1], a)).await;
    settle(&mut e).await;
    e
}

/// Both phones on one local network, each announced to the other.
fn announce(e: &mut [Box<Engine>]) {
    let at: Vec<_> = e
        .iter_mut()
        .map(|x| x.nearby_start().unwrap())
        .map(|(name, port)| (name, SocketAddr::from(([127, 0, 0, 1], port))))
        .collect();
    for x in e.iter_mut() {
        at.iter()
            .for_each(|(name, addr)| x.nearby_found(name, &[*addr], None));
    }
}

pub(in crate::engine) async fn meet(e: &mut [Box<Engine>]) {
    announce(e);
    let (a, b) = (e[0].me(), e[1].me());
    pump(e, |e| e[0].nearby_with(&b) && e[1].nearby_with(&a)).await;
}

/// ADR-094: two computers without the internet find each other by themselves,
/// over real multicast, and leave when nearby stops.
#[tokio::test(flavor = "multi_thread")]
async fn computers_meet_by_themselves() {
    let net = Net::new("mdns").await;
    let mut e = friends(&net).await;
    let (a, b) = (e[0].me(), e[1].me());
    net.off();
    pump(&mut e, offline).await;
    for x in e.iter_mut() {
        x.nearby_open().unwrap();
        // Again, the same one.
        x.nearby_open().unwrap();
    }
    e[0].send(0, "over").unwrap();
    pump(&mut e, |e| texts(&e[1], a) == ["over"]).await;
    e[1].send(0, "and out").unwrap();
    pump(&mut e, |e| texts(&e[0], b).contains(&"and out")).await;
    e[1].set_nearby(false);
    assert!(!e[1].nearby_running() && e[1].nearby_open().is_err());
    pump(&mut e, |e| !e[0].nearby_with(&b)).await;
}

/// The two, the one with the smaller name first.
fn by_name(e: &mut [Box<Engine>]) -> [(usize, String, SocketAddr); 2] {
    let mut at: Vec<_> = (e.iter_mut().enumerate())
        .map(|(n, x)| (n, x.nearby_start().unwrap()))
        .map(|(n, (name, port))| (n, name, SocketAddr::from(([127, 0, 0, 1], port))))
        .collect();
    at.sort_by(|x, y| x.1.cmp(&y.1));
    at.try_into().unwrap()
}

/// ADR-094: the first caller's way is blocked, so the second one calls, after
/// giving it time.
#[tokio::test(flavor = "multi_thread")]
async fn the_second_calls_when_the_first_cannot() {
    let net = Net::new("second").await;
    let mut e = friends(&net).await;
    let (a, b) = (e[0].me(), e[1].me());
    let [first, second] = by_name(&mut e);
    let start = Instant::now();
    // Only the second hears of the first: their call never comes.
    e[second.0].nearby_found(&first.1, &[first.2], None);
    pump(&mut e, |e| e[0].nearby_with(&b) && e[1].nearby_with(&a)).await;
    assert!(start.elapsed() >= SECOND_CALL, "it did not wait");
}

/// ADR-094: a link that works is not replaced by a second call, and calls
/// that cross lose and repeat nothing.
#[tokio::test(flavor = "multi_thread")]
async fn calls_that_cross_lose_nothing() {
    let net = Net::new("cross").await;
    let mut e = friends(&net).await;
    let (a, b) = (e[0].me(), e[1].me());
    net.off();
    pump(&mut e, offline).await;
    let [first, second] = by_name(&mut e);
    e[first.0].nearby_found(&second.1, &[second.2], None);
    e[second.0].nearby_found(&first.1, &[first.2], None);
    // Both at the same moment.
    for x in e.iter_mut() {
        (x.near.found.values_mut()).for_each(|f| f.next = Instant::now());
    }
    let mut want = Vec::new();
    for n in 0..20 {
        let text = format!("{n}");
        e[n % 2].send(0, &text).unwrap();
        want.push(text);
        turn(&mut e);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let all = |x: &Engine, k| {
        let mut got: Vec<u32> = texts(x, k).iter().map(|t| t.parse().unwrap()).collect();
        got.sort_unstable();
        got.len() == want.len()
    };
    pump(&mut e, |e| all(&e[0], b) && all(&e[1], a)).await;
    whole(&e[0], b);
    whole(&e[1], a);
    // Each may have kept another of the two: then both end, and one call remains.
    let until = Instant::now() + SECOND_CALL + RETRY_LOST;
    pump(&mut e, |_| Instant::now() > until).await;
    pump(&mut e, |e| e[0].nearby_with(&b) && e[1].nearby_with(&a)).await;
    let links = |e: &[Box<Engine>]| (e[0].near.links[&b].id, e[1].near.links[&a].id);
    let before = links(&e);
    let until = Instant::now() + SECOND_CALL * 3;
    pump(&mut e, |_| Instant::now() > until).await;
    assert_eq!(links(&e), before, "a working link was replaced");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chat_without_the_internet_never_reaches_the_relay() {
    let net = Net::new("chat").await;
    let mut e = friends(&net).await;
    let (a, b) = (e[0].me(), e[1].me());
    let before = net.envelopes().await;
    net.off();
    pump(&mut e, offline).await;
    // Written before they meet, and after.
    e[0].send(0, "are you here?").unwrap();
    settle(&mut e).await;
    assert!(texts(&e[1], a).is_empty());
    meet(&mut e).await;
    pump(&mut e, |e| texts(&e[1], a) == ["are you here?"]).await;
    // More turns than Olm keeps chains for.
    for n in 0..8 {
        let (from, to, k) = [(1, 0, b), (0, 1, a)][n % 2];
        let text = format!("turn {n}");
        e[from].send(0, &text).unwrap();
        pump(&mut e, |e| texts(&e[to], k).contains(&text.as_str())).await;
    }
    let m = row(&e[0], b, "are you here?");
    e[0].edit_message(0, m, "are you there?").unwrap();
    let m = row(&e[1], a, "turn 1");
    e[1].react(0, m, Some(1)).unwrap();
    pump(&mut e, |e| {
        texts(&e[1], a)[0] == "are you there?"
            && chat(&e[0], b)
                .messages
                .iter()
                .any(|m| m.their_reaction == Some(1))
    })
    .await;
    pump(&mut e, |e| {
        [(0, b), (1, a)]
            .iter()
            .all(|(x, k)| chat(&e[*x], *k).near.kept.is_empty() && all_sent(&e[*x], *k))
    })
    .await;

    net.on(&e);
    pump(&mut e, linked).await;
    // Past the time an unconfirmed one would wait, and a receipt's.
    let until = Instant::now() + HOLD * 2;
    pump(&mut e, |_| Instant::now() > until).await;
    assert_eq!(net.envelopes().await, before, "the relay heard of the chat");
    for (x, k) in [(0, b), (1, a)] {
        whole(&e[x], k);
        assert_eq!(texts(&e[x], k).len(), 9);
        let c = chat(&e[x], k);
        assert!(
            c.messages
                .iter()
                .filter(|m| m.id.is_some())
                .all(|m| m.nearby)
        );
        // The state file does not say when they were in one place.
        let saved = serde_json::to_value(&c.messages).unwrap().to_string();
        assert!(!saved.contains("nearby"));
    }

    // Side by side with the internet on: the same.
    e[0].send(0, "still nearby").unwrap();
    pump(&mut e, |e| texts(&e[1], a).contains(&"still nearby")).await;
    let until = Instant::now() + HOLD * 2;
    pump(&mut e, |_| Instant::now() > until).await;
    assert_eq!(net.envelopes().await, before);
    // Apart again: by the relay, at once.
    e[1].nearby_stop();
    pump(&mut e, |e| !e[0].nearby_with(&b)).await;
    e[0].send(0, "from afar").unwrap();
    pump(&mut e, |e| {
        texts(&e[1], a).contains(&"from afar") && all_sent(&e[0], b)
    })
    .await;
    assert!(net.envelopes().await > before);
    for (x, k) in [(0, b), (1, a)] {
        let m = &chat(&e[x], k).messages;
        let near = |t: &str| m.iter().find(|m| m.text == t).unwrap().nearby;
        assert!(near("still nearby") && !near("from afar"));
    }
    whole(&e[1], a);
}

/// More than Olm keeps skipped keys for: 60 texts on the relay come nearby
/// first, in order, and their copies on the relay change nothing.
#[tokio::test(flavor = "multi_thread")]
async fn what_waits_on_the_relay_comes_first() {
    let net = Net::new("backlog").await;
    let mut e = friends(&net).await;
    let (a, b) = (e[0].me(), e[1].me());
    e.pop();
    let want: Vec<String> = (0..60).map(|n| format!("text {n}")).collect();
    for text in &want {
        e[0].send(0, text).unwrap();
    }
    pump(&mut e, |e| all_sent(&e[0], b)).await;
    net.off();
    pump(&mut e, offline).await;
    e.push(net.restart("bob"));
    e[0].send(0, "last").unwrap();
    meet(&mut e).await;
    pump(&mut e, |e| texts(&e[1], a).contains(&"last")).await;
    let mut want: Vec<&str> = want.iter().map(String::as_str).collect();
    want.push("last");
    assert_eq!(texts(&e[1], a), want);
    // The relay had taken them, but this is how they came.
    let near = |x: &Engine, k| {
        let mut m = chat(x, k).messages.iter().filter(|m| m.id.is_some());
        m.all(|m| m.nearby)
    };
    pump(&mut e, |e| near(&e[0], b) && near(&e[1], a)).await;
    net.on(&e);
    pump(&mut e, linked).await;
    settle(&mut e).await;
    whole(&e[1], a);
    assert_eq!(texts(&e[1], a), want);
}

/// A document still on the relay: nothing overtakes it nearby, and it comes
/// whole. One not begun waits for the relay and holds nothing up.
#[tokio::test(flavor = "multi_thread")]
async fn a_document_on_the_relay_is_not_lost() {
    let net = Net::new("document").await;
    let mut e = friends(&net).await;
    let (a, b) = (e[0].me(), e[1].me());
    e.pop();
    let doc: Vec<u8> = (0..100_000u32).map(|n| n as u8).collect();
    e[0].send_file(0, "map.bin", doc.clone()).unwrap();
    pump(&mut e, |e| all_sent(&e[0], b)).await;
    net.off();
    pump(&mut e, offline).await;
    e.push(net.restart("bob"));
    meet(&mut e).await;
    e[0].send(0, "did you see the map?").unwrap();
    settle(&mut e).await;
    assert!(texts(&e[1], a).is_empty(), "it went past the document");
    // The other way nothing is in the way.
    e[1].send(0, "no map here").unwrap();
    pump(&mut e, |e| texts(&e[0], b).contains(&"no map here")).await;
    net.on(&e);
    let came = |x: &Engine, name: &str| {
        (chat(x, a).messages.iter())
            .filter(|m| m.text == name)
            .filter_map(|m| m.file.as_ref().filter(|f| f.complete())?.data.clone())
            .any(|d| d == doc)
    };
    pump(&mut e, |e| {
        came(&e[1], "map.bin") && texts(&e[1], a) == ["no map here", "did you see the map?"]
    })
    .await;
    whole(&e[1], a);

    // Offline, a new document is not begun, so texts go on.
    settle(&mut e).await;
    net.off();
    pump(&mut e, offline).await;
    e[0].send_file(0, "later.bin", doc.clone()).unwrap();
    e[0].send(0, "a document follows").unwrap();
    pump(&mut e, |e| texts(&e[1], a).contains(&"a document follows")).await;
    net.on(&e);
    pump(&mut e, |e| came(&e[1], "later.bin")).await;
    whole(&e[1], a);
}

/// A message the relay lost for good is not waited for: once a later one
/// came through it, nearby goes on.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_lost_for_good_holds_nothing_up() {
    let net = Net::new("gap").await;
    let mut e = friends(&net).await;
    let (a, b) = (e[0].me(), e[1].me());
    let lose = |x: &Engine| {
        let lost = Body::Goodbye;
        x.core().encrypt(&b, lost).unwrap();
    };
    lose(&e[0]);
    e[0].send(0, "after the gap").unwrap();
    pump(&mut e, |e| texts(&e[1], a) == ["after the gap"]).await;
    net.off();
    pump(&mut e, offline).await;
    meet(&mut e).await;
    e[0].send(0, "nearby").unwrap();
    pump(&mut e, |e| texts(&e[1], a).contains(&"nearby")).await;
    // One that may still be on the relay is waited for.
    lose(&e[0]);
    e[0].send(0, "held").unwrap();
    settle(&mut e).await;
    assert!(!texts(&e[1], a).contains(&"held"));
    net.on(&e);
    pump(&mut e, |e| texts(&e[1], a).contains(&"held")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_offline_loses_and_repeats_nothing() {
    let net = Net::new("restart").await;
    let mut e = friends(&net).await;
    let (a, b) = (e[0].me(), e[1].me());
    net.off();
    pump(&mut e, offline).await;
    e[0].send(0, "one").unwrap();
    turn(&mut e);
    // The alice of before is gone, with all her connections had in memory.
    let bob = e.pop().unwrap();
    e.clear();
    e.extend([net.restart("alice"), bob]);
    e[0].send(0, "two").unwrap();
    let m = row(&e[0], b, "one");
    let one = &chat(&e[0], b).messages[m].status;
    assert!(matches!(one, Status::Sending(_)), "it goes on by itself");
    meet(&mut e).await;
    pump(&mut e, |e| texts(&e[1], a) == ["one", "two"]).await;
    // And when only the relay comes back.
    e[1].nearby_stop();
    pump(&mut e, |e| !e[0].nearby_with(&b)).await;
    e[0].send(0, "three").unwrap();
    turn(&mut e);
    let bob = e.pop().unwrap();
    e.clear();
    e.extend([net.restart("alice"), bob]);
    net.on(&e);
    pump(&mut e, |e| {
        texts(&e[1], a) == ["one", "two", "three"] && all_sent(&e[0], b)
    })
    .await;
    settle(&mut e).await;
    whole(&e[1], a);
}

/// Bob has it, but his word of it is lost with the connection.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_confirmation_costs_one_repeat_nobody_sees() {
    let net = Net::new("lost").await;
    let mut e = friends(&net).await;
    let (a, b) = (e[0].me(), e[1].me());
    net.off();
    pump(&mut e, offline).await;
    meet(&mut e).await;
    e[0].send(0, "once").unwrap();
    pump(&mut e[1..], |e| texts(&e[0], a) == ["once"]).await;
    // Alice's side of the connection breaks before she reads the answer.
    e[0].near.links.clear();
    e[1].near.links.clear();
    while e[0].near.rx.try_recv().is_ok() {}
    assert_eq!(chat(&e[0], b).near.kept.len(), 1);
    e.iter_mut().for_each(|x| x.nearby_stop());
    let before = net.envelopes().await;
    net.on(&e);
    pump(&mut e, |e| all_sent(&e[0], b) && linked(e)).await;
    settle(&mut e).await;
    assert!(net.envelopes().await > before);
    whole(&e[1], a);
    assert_eq!(texts(&e[1], a), ["once"]);
    let broken = |h: &Happened| matches!(h, Happened::Note(t) if t.contains("decrypted"));
    assert!(!e[1].happened.iter().any(broken), "the repeat is silent");
}

/// A phone linked to another device stops, and says nothing on the network.
#[tokio::test(flavor = "multi_thread")]
async fn a_linked_device_does_not_announce_itself() {
    let net = Net::new("secondary").await;
    let mut e = vec![net.engine("phone"), net.engine("tablet")];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    e[1].set_nearby(true);
    let (_, port) = e[1].nearby_start().unwrap();
    let code = e[1].link_code().unwrap();
    let at_phone = e[0].add_device(&code).unwrap();
    pump(&mut e, |e| e[1].pending_link().is_some()).await;
    let at_tablet = e[1].pending_link().unwrap();
    e[1].confirm_link(at_tablet);
    e[0].confirm_link(at_phone);
    pump(&mut e, |e| {
        !e[1].is_primary() && std::net::TcpStream::connect(("127.0.0.1", port)).is_err()
    })
    .await;
    assert!(e[1].nearby_start().is_err());
}

/// A contact who sends us another's overheard tags does not take their place.
#[tokio::test]
async fn overheard_tags_are_refused() {
    let (mut a, b) = apart("stolen");
    let mallory = a
        .data
        .push_person(super::super::tests::contact(4, "mallory"));
    let bobs = a.data.contacts[0].near.theirs.clone().unwrap();
    a.near_heard(mallory, [3; 32], bobs.first_day, bobs.tags.clone());
    assert!(a.data.contacts[mallory].near.theirs.is_none());
    let i = a.index(&b.me()).unwrap();
    a.near_heard(i, [4; 32], bobs.first_day, bobs.tags);
    assert_eq!(
        a.data.contacts[i].near.theirs.as_ref().unwrap().key,
        [4; 32]
    );
    erase([&a, &b]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deleted_contact_leaves_no_link() {
    let net = Net::new("deleted").await;
    let mut e = friends(&net).await;
    let b = e[1].me();
    meet(&mut e).await;
    e[1].delete(0);
    let gone = |e: &[Box<Engine>]| e[1].near.links.is_empty() && !e[0].nearby_with(&b);
    pump(&mut e, gone).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn off_blocked_and_incognito_contacts_get_no_link() {
    let net = Net::new("refused").await;
    let mut e = friends(&net).await;
    let (a, b) = (e[0].me(), e[1].me());

    // An address outside the local network, or our own name, is not dialled.
    let (name, port) = e[0].nearby_start().unwrap();
    assert_eq!(e[0].nearby_start().unwrap(), (name.clone(), port));
    let far: SocketAddr = "8.8.8.8:443".parse().unwrap();
    e[0].nearby_found("zz", &[far], None);
    e[0].nearby_found(&name, &[SocketAddr::from(([127, 0, 0, 1], port))], None);
    assert!(e[0].near.found.is_empty());

    meet(&mut e).await;
    // What waits for someone we block does not say "sending" for ever.
    net.off();
    pump(&mut e, offline).await;
    e[0].near.links.clear();
    e[0].send(0, "too late").unwrap();
    e[0].block(0, true);
    pump(&mut e, |e| !e[0].nearby_with(&b) && !e[1].nearby_with(&a)).await;
    assert!(chat(&e[0], b).near.is_empty());
    let m = row(&e[0], b, "too late");
    let status = &chat(&e[0], b).messages[m].status;
    assert!(matches!(status, Status::Failed(_)), "{status:?}");
    net.on(&e);
    pump(&mut e, linked).await;
    announce(&mut e);
    settle(&mut e).await;
    assert!(!e[1].nearby_with(&a), "a blocked contact came back");

    // Lifted: new keys go out, bob answers with his, and they meet again.
    e[0].block(0, false);
    let old = chat(&e[1], a).near.theirs.as_ref().unwrap().key;
    pump(&mut e, |e| {
        let theirs = |x: &Engine, k| chat(x, k).near.theirs.as_ref().map(|t| t.key);
        theirs(&e[0], b).is_some() && theirs(&e[1], a) != Some(old)
    })
    .await;
    pump(&mut e, |e| e[0].nearby_with(&b) && e[1].nearby_with(&a)).await;

    // Off: the port closes, bob hears it and stops looking.
    e[0].set_nearby(false);
    assert!(e[0].nearby_start().is_err());
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    pump(&mut e, |e| {
        chat(&e[1], a).near.theirs.is_none() && std::net::TcpStream::connect(addr).is_err()
    })
    .await;
    assert!(!e[1].nearby_with(&a));

    // An app that finds nearby off, but keys in the state, ends that too.
    e[1].near.on = false;
    assert!(chat(&e[1], a).near.ours.is_some());
    e[1].set_nearby(false);
    assert!(chat(&e[1], a).near.ours.is_none() && chat(&e[1], a).near.owed);

    // An incognito contact never gets keys: one phone would tie two
    // identities together.
    e[0].set_nearby(true);
    e.push(net.engine("carol"));
    e[2].set_nearby(true);
    pump(&mut e, |e| e[2].data.invite_queue.is_some()).await;
    e[0].happened.clear();
    e[0].incognito_invite("someone").unwrap();
    let invite = |x: &Engine| {
        x.happened.iter().find_map(|h| match h {
            Happened::Invite(i) => Some(i.clone()),
            _ => None,
        })
    };
    pump(&mut e, |e| invite(&e[0]).is_some()).await;
    let code = invite(&e[0]).unwrap();
    e[2].add(&code, false).unwrap();
    let c = e[2].me();
    pump(&mut e, |e| e[0].index(&c).is_some()).await;
    let i = e[0].index(&c).unwrap();
    e[0].accept(i);
    pump(&mut e, |e| chat(&e[0], c).understands >= NEAR_LEVEL).await;
    settle(&mut e).await;
    settle(&mut e).await;
    assert!(chat(&e[0], c).profile.is_some());
    assert!(chat(&e[0], c).near.is_empty());
}

/// ADR-028: what bob's phone took nearby still reaches bob's laptop, and
/// alice's own, once there is a relay; a restart in between changes nothing.
#[tokio::test(flavor = "multi_thread")]
async fn linked_devices_get_their_copies_later() {
    let net = Net::new("devices").await;
    let mut e = friends(&net).await;
    let (a, b) = (e[0].me(), e[1].me());
    e.push(net.engine("laptop"));
    pump(&mut e, |e| e[2].data.invite_queue.is_some()).await;
    let code = e[2].link_code().unwrap();
    let at_phone = e[1].add_device(&code).unwrap();
    pump(&mut e, |e| e[2].pending_link().is_some()).await;
    let at_laptop = e[2].pending_link().unwrap();
    e[2].confirm_link(at_laptop);
    e[1].confirm_link(at_phone);
    pump(&mut e, |e| {
        e[2].index(&a).is_some() && !chat(&e[0], b).device_addrs.is_empty()
    })
    .await;
    settle(&mut e).await;
    e[0].send(0, "hello, both").unwrap();
    pump(&mut e, |e| texts(&e[2], a) == ["hello, both"]).await;
    let laptop = e.pop().unwrap();
    drop(laptop);
    net.off();
    pump(&mut e, offline).await;
    meet(&mut e).await;
    e[0].send(0, "only nearby").unwrap();
    pump(&mut e, |e| {
        texts(&e[1], a).contains(&"only nearby")
            && chat(&e[0], b).near.kept.iter().all(|k| k.seq.is_none())
    })
    .await;
    assert_eq!(chat(&e[0], b).near.kept.len(), 1, "the laptop's copy waits");
    let bob = e.pop().unwrap();
    e.clear();
    e.extend([net.restart("alice"), bob, net.restart("laptop")]);
    net.on(&e);
    pump(&mut e, |e| texts(&e[2], a).contains(&"only nearby")).await;
    pump(&mut e, |e| chat(&e[0], b).near.kept.is_empty()).await;
    whole(&e[2], a);
    // The laptop is not the primary: it takes no part in nearby.
    assert!(e[2].data.contacts.iter().all(|c| c.near.is_empty()));
}

#[tokio::test]
async fn tags_last_and_overlap_and_backups_hold_none() {
    let mut ours = NearOurs::new().unwrap();
    let day = today();
    assert_eq!(ours.days_left(), TAG_DAYS as u32);
    let tag = |o: &NearOurs, d| tag_of(o.first_day, &o.tags, d);
    assert!(tag(&ours, day - 1).is_some() && tag(&ours, day - 2).is_none());
    // Twenty days on: what is left stays, and a month is ahead again.
    ours.first_day -= 20;
    let (now, last) = (tag(&ours, day), tag(&ours, day + 11));
    assert!(ours.days_left() < RENEW_DAYS && last.is_some());
    ours.renew().unwrap();
    assert_eq!((tag(&ours, day), tag(&ours, day + 11)), (now, last));
    assert_eq!(ours.days_left(), TAG_DAYS as u32);
    // Made while the clock was a year ahead: today has a tag again.
    ours.first_day += 400;
    assert!(tag(&ours, day).is_none());
    ours.renew().unwrap();
    assert!(tag(&ours, day).is_some() && tag(&ours, day + 31).is_some());
    assert_eq!(ours.days_left(), TAG_DAYS as u32);
    let now = tag(&ours, day);
    // Long past its days: all new.
    ours.first_day -= 300;
    ours.renew().unwrap();
    assert_eq!(ours.days_left(), TAG_DAYS as u32);
    assert_ne!(tag(&ours, day), now);

    let (mut e, dir) = super::super::tests::offline("near-backup");
    let mut c = super::super::tests::contact(4, "bob");
    c.near.ours = Some(ours);
    c.near.kept.push(kept(1, true));
    e.data.push_person(c);
    e.data.near_filler = Some((day, vec![[1; 16]]));
    let mut backup = e.data.clone();
    backup.strip_conversations();
    assert!(backup.near_filler.is_none());
    assert!(backup.contacts.iter().all(|c| c.near.is_empty()));
    let _ = std::fs::remove_dir_all(&dir);
}

fn kept(client_id: u64, relayed: bool) -> Kept {
    Kept {
        radio: false,
        air: data::Air::No,
        at: now(),
        client_id,
        seq: Some(([1; 16], client_id)),
        addr: None,
        msg: None,
        envelope: "AA==".into(),
        relayed,
        chain: 0,
        proved: false,
        since: None,
    }
}

/// Two contacts with nearby on and no network at all.
pub(in crate::engine) fn apart(label: &str) -> (Box<Engine>, Box<Engine>) {
    let make = |side: &str| {
        let fast = store::KdfParams {
            m_kib: 64,
            t: 1,
            p: 1,
        };
        let key = create_file_key(PASSWORD.as_bytes(), fast).unwrap();
        let dir = std::env::temp_dir();
        let dir = dir.join(format!(
            "termchat-apart-{label}-{side}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let data = Data {
            relay_url: "ws://127.0.0.1:9/".into(),
            ..Default::default()
        };
        let path = dir.join("state");
        let mut x = Engine::open(Client::default(), key, data, path, None, None, false).unwrap();
        x.near.on = true;
        x
    };
    let (mut a, mut b) = (make("a"), make("b"));
    let know = |x: &mut Engine, y: &Engine| {
        x.core().add_contact(&y.core().identity()).unwrap();
        let q = Queue {
            relay_url: x.home(),
            onion_url: None,
            recv_id: [5; 16],
            send_id: [6; 16],
            token: [7; 32],
        };
        let theirs = NearTheirs {
            key: [8; 32],
            first_day: today(),
            tags: vec![[9; 16]],
        };
        x.data.push_person(Contact {
            key: y.me(),
            near: data::Near {
                ours: NearOurs::new(),
                theirs: Some(theirs),
                ..Default::default()
            },
            theirs: Some(q.addr()),
            mine: Some(q),
            understands: proto::UNDERSTANDS,
            told: proto::UNDERSTANDS,
            next_client_id: 10,
            ..Default::default()
        });
    };
    know(&mut a, &b);
    know(&mut b, &a);
    let key = b.core().prekeys(0, true).fallback.unwrap();
    a.core().start_session(&b.me(), &key).unwrap();
    (a, b)
}

fn link(x: &mut Engine, who: Ed25519Key) -> mpsc::UnboundedReceiver<NearFrame> {
    let (tx, rx) = mpsc::unbounded_channel();
    let link = NearLink {
        id: 1,
        tx,
        have: Some(Vec::new()),
        told: None,
        sent: BTreeSet::new(),
    };
    x.near.links.insert(who, link);
    rx
}

pub(in crate::engine) fn erase(e: [&Engine; 2]) {
    for x in e {
        let _ = std::fs::remove_dir_all(x.path.parent().unwrap());
    }
}

/// The app dies between the save of the envelope and of the message's mark:
/// the message goes on as that envelope, not as a second one.
#[tokio::test]
async fn a_crash_right_after_the_save_sends_once() {
    let (mut a, mut b) = apart("crash");
    let mut m = Msg::default();
    (m.mine, m.at, m.id) = (true, now(), Some(17));
    m.status = Status::Queued;
    m.once = Some(data::Once::Held("once".into()));
    let body = m.message_body(17, None);
    a.data.contacts[0].messages.push(m);
    a.transmit_all(&b.me(), body).unwrap();
    let path = a.path.clone();
    drop(a);
    let Ok(Unlocked::Open(mut a)) = Engine::unlock_offline(&path, PASSWORD.as_bytes()) else {
        panic!("it does not open");
    };
    a.near.on = true;
    a.flush(0);
    let kept = a.data.contacts[0].near.kept.clone();
    assert_eq!(kept.len(), 1);
    assert_eq!(
        a.data.contacts[0].messages[0].status,
        Status::Sending(kept[0].client_id)
    );
    b.near_receive(a.me(), &opened(&kept[0]).unwrap(), &mut |_, _| {});
    assert_eq!(b.data.contacts[0].messages.len(), 1);
    erase([&a, &b]);
}

/// The relay keeps the only other copy until the first one is on disk.
#[tokio::test]
async fn a_repeat_is_not_acked_before_the_first_copy_is_saved() {
    let (mut a, mut b) = apart("ack");
    a.send(0, "hello").unwrap();
    let envelope = opened(&a.data.contacts[0].near.kept[0]).unwrap();
    b.broken_disk = true;
    b.near_receive(a.me(), &envelope, &mut |_, _| {});
    assert_eq!(b.held_acks(), 1);
    assert!(!b.receive(a.me(), &envelope, &mut |_, _| {}));
    b.broken_disk = false;
    b.ack_saved();
    assert_eq!(b.held_acks(), 0);
    assert!(b.receive(a.me(), &envelope, &mut |_, _| {}));
    erase([&a, &b]);
}

#[tokio::test]
async fn refused_by_the_relay_but_taken_nearby_is_sent() {
    let (mut a, b) = apart("refused");
    a.send(0, "hello").unwrap();
    let at_relay = Link {
        who: b.me(),
        relay: a.home(),
    };
    let refusal = ServerFrame::Error {
        client_id: Some(a.data.contacts[0].near.kept[0].client_id),
        code: ErrorCode::UnknownQueue,
    };
    a.on_frame(&at_relay, refusal, &mut |_, _| {});
    let status = |a: &Engine| a.data.contacts[0].messages[0].status.clone();
    assert!(matches!(status(&a), Status::Failed(_)));
    let mut out = link(&mut a, b.me());
    a.near_they_have(0, Vec::new());
    let Ok(NearFrame::Envelope(envelope)) = out.try_recv() else {
        panic!("nothing went nearby");
    };
    b.core().decrypt(Some(&a.me()), &envelope).unwrap();
    a.near_they_have(0, b.core().progress(&a.me()));
    assert_eq!(status(&a), Status::Sent);
    erase([&a, &b]);
}

/// More than we keep: the rest waits its turn, also after nearby is turned
/// off, and everything arrives in order.
#[tokio::test]
async fn nothing_overtakes_a_full_store() {
    let (mut a, b) = apart("full");
    a.memory_only = true;
    for n in 0..MAX_KEPT + 60 {
        if n == MAX_KEPT + 30 {
            a.set_nearby(false);
        }
        a.send(0, &format!("text {n}")).unwrap();
    }
    assert_eq!(a.data.contacts[0].near.kept.len(), MAX_KEPT);
    let queued = |a: &Engine| {
        let rows = a.data.contacts[0].messages.iter();
        rows.filter(|m| m.status == Status::Queued).count()
    };
    assert_eq!(queued(&a), 60);
    let mut read = 0;
    while read < MAX_KEPT + 60 {
        let next = a.data.contacts[0].near.kept[0].clone();
        let envelope = opened(&next).unwrap();
        let got = b.core().decrypt(Some(&a.me()), &envelope).unwrap();
        if let Body::Message { text, .. } = got.body {
            assert_eq!(text, format!("text {read}"));
            read += 1;
        }
        a.near_relayed(next.client_id);
        a.accepted(next.client_id);
        a.near_tick();
    }
    assert_eq!(queued(&a), 0);
    erase([&a, &b]);
}

/// Room is made only from what the relay already took.
#[tokio::test]
async fn the_store_is_bounded_and_drops_nothing_unsent() {
    let (mut e, dir) = super::super::tests::offline("near-bounds");
    let i = e.data.push_person(super::super::tests::contact(4, "bob"));
    let envelope = proto::Envelope {
        version: proto::VERSION,
        olm_type: 1,
        body: vec![7; 600],
    };
    let store = &mut e.data.contacts[i].near.kept;
    store.extend((0..MAX_KEPT as u64).map(|n| kept(n, n == 5)));
    let ids = |e: &Engine| -> Vec<u64> {
        let kept = &e.data.contacts[i].near.kept;
        kept.iter().map(|k| k.client_id).collect()
    };
    assert!(!e.near_full(i));
    let seq = Some(([1; 16], 1000));
    e.near_keep(i, 1000, seq, (None, data::Air::No), None, &envelope)
        .unwrap();
    assert_eq!(ids(&e).len(), MAX_KEPT);
    assert!(!ids(&e).contains(&5));
    assert!(e.near_full(i));
    // Few but large: the bytes count, too.
    let store = &mut e.data.contacts[i].near.kept;
    store.truncate(1);
    store[0].envelope = "A".repeat(MAX_KEPT_BYTES - LONGEST + 1);
    assert!(e.near_full(i));
    // A save that fails keeps nothing: the ratchet must not go out unsaved.
    e.data.contacts[i].near.kept.clear();
    e.broken_disk = true;
    let failed = e.near_keep(i, 1002, seq, (None, data::Air::No), None, &envelope);
    assert!(failed.is_err() && ids(&e).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Sixty texts and a document written offline, then only the relay comes
/// back: the document must not get ahead, or Olm loses the oldest texts.
#[tokio::test(flavor = "multi_thread")]
async fn a_document_does_not_overtake_texts() {
    let net = Net::new("overtake").await;
    let mut e = friends(&net).await;
    let (a, b) = (e[0].me(), e[1].me());
    net.off();
    pump(&mut e, offline).await;
    let want: Vec<String> = (0..60).map(|n| format!("text {n}")).collect();
    for text in &want {
        e[0].send(0, text).unwrap();
    }
    e[0].send_file(0, "map.bin", vec![7; 3000]).unwrap();
    settle(&mut e).await;
    net.on(&e);
    let came = |x: &Engine| {
        let rows = &chat(x, a).messages;
        rows.iter()
            .any(|m| m.file.as_ref().is_some_and(FileMsg::complete))
    };
    pump(&mut e, |e| all_sent(&e[0], b) && came(&e[1])).await;
    settle(&mut e).await;
    assert_eq!(texts(&e[1], a), want);

    // The same while a burst is held for the phone nearby, which then leaves.
    meet(&mut e).await;
    let burst: Vec<String> = (0..60).map(|n| format!("burst {n}")).collect();
    for text in &burst {
        e[0].send(0, text).unwrap();
    }
    e[0].send_file(0, "again.bin", vec![7; 3000]).unwrap();
    let until = Instant::now() + Duration::from_millis(800);
    pump(&mut e[..1], |_| Instant::now() > until).await;
    e[1].nearby_stop();
    while e[1].near.rx.try_recv().is_ok() {}
    pump(&mut e, |e| {
        all_sent(&e[0], b) && texts(&e[1], a).len() == 120
    })
    .await;
    assert_eq!(texts(&e[1], a)[60..], burst);
}

/// A document on request waits behind a full store instead of failing.
#[tokio::test(flavor = "multi_thread")]
async fn a_large_document_waits_behind_a_full_store() {
    let net = Net::new("large").await;
    let mut e = friends(&net).await;
    let b = e[1].me();
    net.off();
    pump(&mut e, offline).await;
    // Hundreds of saves of a debug build are slow, and not what this is about.
    e[0].memory_only = true;
    for n in 0..MAX_KEPT {
        e[0].send(0, &format!("text {n}")).unwrap();
    }
    let bytes = vec![7; 2 * 1024 * 1024];
    let offer = e[0].prepare_large_file(0, "big.bin", bytes.len()).unwrap();
    let offer = offer.seal(bytes).unwrap();
    e[0].offer_large_file(0, offer).unwrap();
    let m = row(&e[0], b, "big.bin");
    let status = |e: &[Box<Engine>]| chat(&e[0], b).messages[m].status.clone();
    settle(&mut e).await;
    assert_eq!(status(&e), Status::Queued);
    net.on(&e);
    pump(&mut e, |e| status(e) != Status::Queued).await;
    assert!(!matches!(status(&e), Status::Failed(_)), "{:?}", status(&e));
}

/// Off and on again before the "off" went out: the new keys go too.
#[tokio::test(flavor = "multi_thread")]
async fn off_and_on_again_tells_the_new_keys() {
    let net = Net::new("toggle").await;
    let mut e = friends(&net).await;
    let (a, b) = (e[0].me(), e[1].me());
    net.off();
    pump(&mut e, offline).await;
    e[0].set_nearby(false);
    pump(&mut e, |e| !e[0].near.telling.is_empty()).await;
    e[0].set_nearby(true);
    settle(&mut e).await;
    net.on(&e);
    pump(&mut e, |e| {
        let ours = chat(&e[0], b).near.ours.as_ref().map(|o| o.key);
        ours.is_some() && ours == chat(&e[1], a).near.theirs.as_ref().map(|t| t.key)
    })
    .await;
}

#[tokio::test]
async fn a_refused_near_goes_again_later() {
    let (mut a, b) = apart("near-refused");
    a.data.contacts[0].near.owed = true;
    a.flush(0);
    let (&id, _) = a.near.telling.first_key_value().unwrap();
    let at_relay = Link {
        who: b.me(),
        relay: a.home(),
    };
    let refusal = ServerFrame::Error {
        client_id: Some(id),
        code: ErrorCode::UnknownQueue,
    };
    a.on_frame(&at_relay, refusal, &mut |_, _| {});
    a.near_tick();
    assert!(a.near.telling.is_empty(), "not on every tick");
    a.data.contacts[0].near.due = Some(now());
    a.near_tick();
    assert!(a.near.telling.keys().any(|k| *k != id));
    erase([&a, &b]);
}

/// Copies for a linked device that never comes do not stop the phone that
/// is here, and go with the device.
#[tokio::test]
async fn copies_do_not_hold_up_the_phone_itself() {
    let (mut a, b) = apart("copies");
    a.memory_only = true;
    let mut laptop = Client::default();
    let id = laptop.identity();
    a.core().add_member(id.ed25519, id.curve25519).unwrap();
    let key = laptop.prekeys(0, true).fallback.unwrap();
    a.core().start_session(&id.ed25519, &key).unwrap();
    let list = |devices| proto::DeviceList {
        identity: b.me(),
        no: 1,
        devices,
        signature: [0; 64],
    };
    let device = proto::Device {
        ed25519: id.ed25519,
        curve25519: id.curve25519,
        proof: [0; 64],
    };
    let gone = Addr {
        relay_url: "wss://gone.example/".into(),
        onion_url: None,
        send_id: [3; 16],
    };
    a.data.contacts[0].their_devices = Some(list(vec![device]));
    a.data.contacts[0].device_addrs = vec![(id.ed25519, gone)];
    let mut out = link(&mut a, b.me());
    for n in 0..MAX_KEPT + 50 {
        a.send(0, &format!("text {n}")).unwrap();
        while let Ok(NearFrame::Envelope(envelope)) = out.try_recv() {
            b.core().decrypt(Some(&a.me()), &envelope).unwrap();
        }
        a.near_they_have(0, b.core().progress(&a.me()));
    }
    let sent = |m: &Msg| m.status == Status::Sent;
    assert!(a.data.contacts[0].messages.iter().all(sent));
    let kept = &a.data.contacts[0].near.kept;
    assert_eq!(kept.len(), MAX_KEPT, "the oldest copies went");
    assert!(kept.iter().all(|k| k.seq.is_none()));
    // Off the list: nothing more goes to it.
    a.data.contacts[0].their_devices = Some(list(Vec::new()));
    a.near_tick();
    assert!(a.data.contacts[0].near.kept.is_empty());
    erase([&a, &b]);
}

/// The app dies between the message's mark and the end of its envelope: it
/// stays sent, and at worst the envelope goes once more.
#[tokio::test]
async fn a_crash_after_the_answer_keeps_the_mark() {
    let (mut a, b) = apart("mark");
    a.send(0, "hello").unwrap();
    let id = a.data.contacts[0].near.kept[0].client_id;
    a.accepted(id);
    let path = a.path.clone();
    drop(a);
    let Ok(Unlocked::Open(a)) = Engine::unlock_offline(&path, PASSWORD.as_bytes()) else {
        panic!("it does not open");
    };
    let c = &a.data.contacts[0];
    assert_eq!(c.messages[0].status, Status::Sent);
    assert_eq!(c.near.kept.len(), 1);
    erase([&a, &b]);
}

/// One word about a hundred messages is one save, so no crash splits it.
#[tokio::test]
async fn many_taken_at_once_are_one_save() {
    let (mut a, b) = apart("saves");
    a.memory_only = true;
    for n in 0..100 {
        a.send(0, &format!("text {n}")).unwrap();
    }
    for k in &a.data.contacts[0].near.kept {
        b.core()
            .decrypt(Some(&a.me()), &opened(k).unwrap())
            .unwrap();
    }
    let before = a.saves;
    a.near_they_have(0, b.core().progress(&a.me()));
    assert_eq!(a.saves - before, 1);
    let sent = |m: &Msg| m.status == Status::Sent;
    assert!(a.data.contacts[0].messages.iter().all(sent));
    erase([&a, &b]);
}

/// ADR-077: refused by the relay, then taken nearby: the secret leaves here.
#[tokio::test]
async fn a_secret_taken_nearby_is_not_kept() {
    let (mut a, b) = apart("secret");
    a.send_once(0, "hunter2").unwrap();
    let kept = a.data.contacts[0].near.kept[0].clone();
    let at_relay = Link {
        who: b.me(),
        relay: a.home(),
    };
    let refusal = ServerFrame::Error {
        client_id: Some(kept.client_id),
        code: ErrorCode::UnknownQueue,
    };
    a.on_frame(&at_relay, refusal, &mut |_, _| {});
    b.core()
        .decrypt(Some(&a.me()), &opened(&kept).unwrap())
        .unwrap();
    a.near_they_have(0, b.core().progress(&a.me()));
    let m = &a.data.contacts[0].messages[0];
    assert_eq!(m.status, Status::Sent);
    assert!(!matches!(m.once, Some(data::Once::Held(_))));
    erase([&a, &b]);
}

/// Edits and deletes behind a full store go as room is made.
#[tokio::test]
async fn changes_go_once_there_is_room() {
    let (mut a, b) = apart("changes");
    a.memory_only = true;
    let store = &mut a.data.contacts[0].near.kept;
    store.extend((1000..1000 + MAX_KEPT as u64).map(|n| kept(n, false)));
    a.data.contacts[0].outbox = (0..5).map(|id| Body::Delete { id }).collect();
    a.flush(0);
    assert_eq!(a.data.contacts[0].outbox.len(), 5);
    for n in 1000..1005 {
        a.accepted(n);
        a.near_relayed(n);
        a.near_tick();
    }
    assert!(a.data.contacts[0].outbox.is_empty());
    erase([&a, &b]);
}

/// Bob's phone took sixty texts nearby and his laptop's copies wait. Alice's
/// app starts again, online and with a document queued, and is connected
/// before its first tick: the copies still go first.
#[tokio::test(flavor = "multi_thread")]
async fn a_document_does_not_overtake_a_laptops_copies() {
    let net = Net::new("laptop").await;
    let mut e = friends(&net).await;
    let (a, b) = (e[0].me(), e[1].me());
    e.push(net.engine("laptop"));
    pump(&mut e, |e| e[2].data.invite_queue.is_some()).await;
    let code = e[2].link_code().unwrap();
    let at_phone = e[1].add_device(&code).unwrap();
    pump(&mut e, |e| e[2].pending_link().is_some()).await;
    let at_laptop = e[2].pending_link().unwrap();
    e[2].confirm_link(at_laptop);
    e[1].confirm_link(at_phone);
    pump(&mut e, |e| {
        e[2].index(&a).is_some() && !chat(&e[0], b).device_addrs.is_empty()
    })
    .await;
    settle(&mut e).await;
    e[0].send(0, "hello, both").unwrap();
    pump(&mut e, |e| texts(&e[2], a) == ["hello, both"]).await;
    drop(e.pop().unwrap());
    net.off();
    pump(&mut e, offline).await;
    meet(&mut e).await;
    for n in 0..60 {
        e[0].send(0, &format!("text {n}")).unwrap();
    }
    let only_copies = |x: &Engine| chat(x, b).near.kept.iter().all(|k| k.seq.is_none());
    pump(&mut e, |e| {
        texts(&e[1], a).len() == 61 && only_copies(&e[0])
    })
    .await;
    e[0].send_file(0, "map.bin", vec![7; 3000]).unwrap();
    let bob = e.pop().unwrap();
    e.clear();
    net.up.send(true).unwrap();
    e.push(net.restart("alice"));
    let from = Instant::now();
    while from.elapsed() < Duration::from_secs(1) {
        tokio::time::sleep(Duration::from_millis(100)).await;
        while let Ok(ev) = e[0].events.try_recv() {
            e[0].on_relay(ev);
        }
    }
    e.extend([bob, net.restart("laptop")]);
    pump(&mut e, |e| {
        all_sent(&e[0], b) && texts(&e[2], a).len() == 61
    })
    .await;
}

/// Bob starts over while our keys are on their way to the old him.
#[tokio::test]
async fn keys_go_again_to_a_contact_who_started_over() {
    let (mut a, b) = apart("over");
    a.data.contacts[0].near.owed = true;
    a.flush(0);
    let (&id, _) = a.near.telling.first_key_value().unwrap();
    a.near_heard(0, [77; 32], today(), vec![[1; 16]]);
    a.accepted(id);
    a.near_relayed(id);
    assert!(a.data.contacts[0].near.owed);
    a.near_tick();
    assert!(a.near.telling.keys().any(|k| *k != id));
    erase([&a, &b]);
}

/// Audit 2026-12-24, finding 1: the file is replaced, only the directory does
/// not sync. The message is on disk, so it is sent, once; the relay keeps what
/// it delivered until a save is known to last.
#[tokio::test(flavor = "multi_thread")]
async fn a_save_that_landed_is_not_taken_back() {
    let net = Net::new("landed").await;
    let mut e = vec![net.engine("alice"), net.engine("bob")];
    befriend(&mut e, 0, 1).await;
    let (a, b) = (e[0].me(), e[1].me());
    settle(&mut e).await;
    crate::data::DIR_SYNC_FAILS.set(true);
    e[0].send(0, "landed").unwrap();
    assert_eq!(texts(&e[0], b), ["landed"]);
    assert!(e[0].save_failed);
    pump(&mut e, |e| texts(&e[1], a) == ["landed"]).await;
    e[1].persist();
    assert!(e[1].held_acks() > 0, "acked before the save was sure");
    crate::data::DIR_SYNC_FAILS.set(false);
    e[1].persist();
    assert_eq!(e[1].held_acks(), 0);
    drop(e.remove(0));
    e.insert(0, net.restart("alice"));
    pump(&mut e, linked).await;
    settle(&mut e).await;
    assert_eq!(texts(&e[1], a), ["landed"]);
}

/// Audit 2026-12-24, finding 4: one relay, written with and without the
/// closing slash.
#[tokio::test(flavor = "multi_thread")]
async fn a_closing_slash_makes_no_other_relay() {
    for inviter in [0, 1] {
        let mut net = Net::new(&format!("slash-{inviter}")).await;
        let a = net.engine("alice");
        assert_eq!(net.url.pop(), Some('/'));
        let mut e = vec![a, net.engine("bob")];
        befriend(&mut e, inviter, 1 - inviter).await;
        let (a, b) = (e[0].me(), e[1].me());
        e[0].send(0, "from alice").unwrap();
        e[1].send(0, "from bob").unwrap();
        pump(&mut e, |e| {
            texts(&e[1], a).contains(&"from alice") && texts(&e[0], b).contains(&"from bob")
        })
        .await;
    }
}

/// Alice, bob's phone and bob's laptop, which alice knows and has no session
/// with; her claim's answer is lost. The laptop's key and address come back.
async fn lost_claim(net: &Net) -> (Vec<Box<Engine>>, Ed25519Key) {
    let mut e = friends(net).await;
    let (a, b) = (e[0].me(), e[1].me());
    e.push(net.engine("laptop"));
    pump(&mut e, |e| e[2].data.invite_queue.is_some()).await;
    let code = e[2].link_code().unwrap();
    let at_phone = e[1].add_device(&code).unwrap();
    pump(&mut e, |e| e[2].pending_link().is_some()).await;
    let at_laptop = e[2].pending_link().unwrap();
    e[2].confirm_link(at_laptop);
    e[1].confirm_link(at_phone);
    pump(&mut e, |e| {
        e[2].index(&a).is_some() && !chat(&e[0], b).device_addrs.is_empty()
    })
    .await;
    settle(&mut e).await;
    let laptop = e[2].me();
    let addr = chat(&e[0], b).device_addrs[0].1.send_id;
    e[0].core().forget_sessions(&laptop);
    e[0].send(0, "one").unwrap();
    assert!(e[0].claiming.contains(&laptop));
    let lost = async {
        while let Some(ev) = e[0].events.recv().await {
            if matches!(&ev.1, crate::relay::Event::Frame(ServerFrame::ClaimedKey { send_id, .. }) if *send_id == addr)
            {
                return;
            }
            e[0].on_relay(ev);
        }
    };
    tokio::time::timeout(Duration::from_secs(6), lost)
        .await
        .expect("no answer to the claim");
    assert_eq!(chat(&e[0], b).device_outbox.len(), 1);
    (e, a)
}

/// Audit 2026-12-24, finding 5: without another message.
#[tokio::test(flavor = "multi_thread")]
async fn a_claim_lost_with_the_connection_goes_again() {
    let net = Net::new("lost-claim").await;
    let (mut e, a) = lost_claim(&net).await;
    net.off();
    pump(&mut e, offline).await;
    net.on(&e);
    pump(&mut e, |e| texts(&e[2], a) == ["one"]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_claim_for_a_device_goes_again() {
    let net = Net::new("refused-claim").await;
    let (mut e, a) = lost_claim(&net).await;
    e[0].reclaim = Some(Instant::now());
    pump(&mut e, |e| texts(&e[2], a) == ["one"]).await;
}

/// A restore finds no key of a contact's on the relay: they still hear of it,
/// and get what was written, once they have made new ones.
#[tokio::test(flavor = "multi_thread")]
async fn a_restored_contact_without_keys_is_claimed_again() {
    let net = Net::new("no-keys").await;
    let mut e = friends(&net).await;
    settle(&mut e).await;
    let (a, b) = (e[0].me(), e[1].me());
    // Bob does not get to the relay's news that his keys are used up.
    (0..=CONTACT_KEYS).for_each(|_| e[0].claim(b));
    settle(&mut e[..1]).await;
    assert!(e[0].reclaim.is_some());
    // As a restore leaves the contact.
    e[0].core().forget_sessions(&b);
    e[0].data.contacts[0].told = 0;
    e[0].reclaim = None;
    e[0].send(0, "one").unwrap();
    settle(&mut e[..1]).await;
    assert!(e[0].reclaim.is_some());
    e[0].data.contacts[0].blocked = true;
    assert!(!e[0].owes(0), "nobody asks for a blocked contact's keys");
    e[0].data.contacts[0].blocked = false;

    // Now he does.
    e[0].reclaim = None;
    settle(&mut e).await;
    assert!(texts(&e[1], a).is_empty());
    e[0].reclaim = Some(Instant::now());
    pump(&mut e, |e| texts(&e[1], a) == ["one"]).await;
    assert_eq!(chat(&e[0], b).told, proto::UNDERSTANDS);
}

/// Short visits without a message are remembered, or two weeks of them would
/// read as two weeks away.
#[tokio::test(flavor = "multi_thread")]
async fn a_short_quiet_visit_is_saved() {
    let net = Net::new("quiet-visit").await;
    let mut e = vec![net.engine("alice")];
    pump(&mut e, |e| e[0].data.invite_queue.is_some()).await;
    let relay = e[0].home();
    let old = now() - 3 * 86_400;
    settle(&mut e).await;
    e[0].data.synced_at.insert(relay.clone(), old);
    e[0].persist();
    drop(e.remove(0));
    e.push(net.restart("alice"));
    assert_eq!(e[0].data.synced_at[&relay], old);
    pump(&mut e, linked).await;
    drop(e.remove(0));
    assert!(net.restart("alice").data.synced_at[&relay] > old);
}
