//! Two full engines meeting and talking through anonymous queues (ADR-023).

use crate::common::{PASSWORD, engine, pump_two as pump, start_relay};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use termchat_engine::data::Status;
use termchat_engine::engine::NEEDS_INVITE;
use termchat_engine::{Engine, Happened};
use tokio::net::TcpListener;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("termchat-q-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn texts(e: &Engine) -> Vec<String> {
    e.data.contacts[0]
        .messages
        .iter()
        .map(|m| m.text.clone())
        .collect()
}

fn got(text: &'static str) -> impl Fn(&Engine) -> bool {
    move |e| e.data.contacts.iter().any(|c| !c.notes) && texts(e).iter().any(|t| t == text)
}

/// Alice hands Bob an invite, Bob asks, Alice accepts.
async fn meet(url: &str, name: &str) -> (Box<Engine>, Box<Engine>, PathBuf) {
    meet_with(url, name, false).await
}

/// `shared`: one connection per identity for all contacts (ADR-023, section 7).
async fn meet_with(url: &str, name: &str, shared: bool) -> (Box<Engine>, Box<Engine>, PathBuf) {
    let d = dir(name);
    let mut alice = engine(&d, "alice", url);
    let mut bob = engine(&d, "bob", url);
    if shared {
        alice.set_shared_link(true).unwrap();
        bob.set_shared_link(true).unwrap();
    }
    // Her keys must be on the relay before Bob claims one.
    pump(&mut alice, &mut bob, |a, _| a.data.fallback_published).await;
    let settle = Instant::now() + Duration::from_millis(300);
    pump(&mut alice, &mut bob, |_, _| Instant::now() > settle).await;
    let invite = alice.invite().unwrap();
    bob.add(&invite, false).unwrap();
    pump(&mut alice, &mut bob, |a, _| {
        a.data.contacts.iter().any(|c| !c.notes) && a.data.contacts[0].theirs.is_some()
    })
    .await;
    alice.accept(0);
    pump(&mut alice, &mut bob, |_, b| got("accepted your request")(b)).await;
    (alice, bob, d)
}

#[tokio::test(flavor = "multi_thread")]
async fn contacts_meet_through_queues_and_talk_both_ways() {
    let url = start_relay().await;
    let (mut alice, mut bob, d) = meet(&url, "meet").await;
    let (ca, cb) = (&alice.data.contacts[0], &bob.data.contacts[0]);
    // Each writes to the queue the other made for them, not to an invite queue.
    assert_eq!(cb.theirs, ca.mine.as_ref().map(|q| q.addr()));
    assert_eq!(ca.theirs, cb.mine.as_ref().map(|q| q.addr()));
    assert_eq!(cb.their_invite, None);
    assert_ne!(
        ca.mine.as_ref().map(|q| q.send_id),
        alice.data.invite_queue.as_ref().map(|q| q.send_id)
    );

    bob.send(0, "hi alice").unwrap();
    pump(&mut alice, &mut bob, |a, _| got("hi alice")(a)).await;
    alice.send(0, "hi bob").unwrap();
    pump(&mut alice, &mut bob, |_, b| got("hi bob")(b)).await;
    let _ = std::fs::remove_dir_all(d);
}

#[tokio::test(flavor = "multi_thread")]
async fn blocking_deletes_the_queue_and_unblocking_makes_a_new_one() {
    let url = start_relay().await;
    let (mut alice, mut bob, d) = meet(&url, "block").await;
    let old = alice.data.contacts[0].mine.as_ref().unwrap().send_id;
    alice.block(0, true);
    assert!(alice.data.contacts[0].mine.is_none());
    // Answered on the connection already open: nothing left to send again.
    pump(&mut alice, &mut bob, |a, _| a.data.undeleted.is_empty()).await;
    // Bob's message finds no queue: refused for good.
    pump(&mut alice, &mut bob, |_, _| true).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    bob.send(0, "let me in").unwrap();
    pump(&mut alice, &mut bob, |_, b| {
        b.data.contacts[0]
            .messages
            .iter()
            .any(|m| matches!(&m.status, Status::Failed(_)))
    })
    .await;

    alice.block(0, false);
    pump(&mut alice, &mut bob, |_, b| {
        b.data.contacts[0]
            .theirs
            .as_ref()
            .is_some_and(|a| a.send_id != old)
    })
    .await;
    bob.send(0, "back again").unwrap();
    pump(&mut alice, &mut bob, |a, _| got("back again")(a)).await;
    let _ = std::fs::remove_dir_all(d);
}

/// A way to the relay at `url` that is open only while `up` says so.
async fn bridge(url: &str, up: tokio::sync::watch::Receiver<bool>) -> String {
    let to = url.trim_start_matches("ws://").trim_end_matches('/');
    let to = to.to_string();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let here = format!("ws://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut from, _)) = listener.accept().await {
            let (to, mut up) = (to.clone(), up.clone());
            tokio::spawn(async move {
                if !*up.borrow_and_update() {
                    return;
                }
                let mut to = tokio::net::TcpStream::connect(to).await.unwrap();
                tokio::select! {
                    _ = tokio::io::copy_bidirectional(&mut from, &mut to) => {}
                    _ = up.changed() => {}
                }
            });
        }
    });
    here
}

/// ADR-090: blocked while the relay is away, app closed at once: the queue
/// still goes once the relay is back.
#[tokio::test(flavor = "multi_thread")]
async fn a_deletion_the_relay_missed_goes_after_a_restart() {
    let (up, is_up) = tokio::sync::watch::channel(true);
    let url = bridge(&start_relay().await, is_up).await;
    let (mut alice, mut bob, d) = meet(&url, "lost-deletion").await;
    up.send(false).unwrap();
    alice.block(0, true);
    assert_eq!(alice.data.undeleted.len(), 1);
    // As if the first try had had its minute.
    alice.data.undeleted[0].at -= 60;
    assert!(alice.persist());
    drop(alice);
    let mut alice = match Engine::unlock(&d.join("alice"), PASSWORD.as_bytes()).unwrap() {
        termchat_engine::Unlocked::Open(e) => e,
        termchat_engine::Unlocked::Wiped => panic!("wiped"),
    };
    up.send(true).unwrap();
    pump(&mut alice, &mut bob, |a, _| a.data.undeleted.is_empty()).await;
    bob.send(0, "let me in").unwrap();
    pump(&mut alice, &mut bob, |_, b| {
        b.data.contacts[0]
            .messages
            .iter()
            .any(|m| matches!(&m.status, Status::Failed(_)))
    })
    .await;
    let _ = std::fs::remove_dir_all(d);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_contact_from_before_queues_needs_an_invite_and_keeps_its_history() {
    let url = start_relay().await;
    let (mut alice, mut bob, d) = meet(&url, "migrate").await;
    bob.send(0, "before the move").unwrap();
    pump(&mut alice, &mut bob, |a, _| got("before the move")(a)).await;
    let bob_name = alice.name(&alice.data.contacts[0]);

    // What a state file from version 1 looks like: no queues either way.
    for e in [&mut alice, &mut bob] {
        let c = &mut e.data.contacts[0];
        (c.mine, c.theirs, c.their_invite) = (None, None, None);
        e.persist();
    }
    assert!(alice.needs_invite(&alice.data.contacts[0]));
    assert_eq!(alice.send(0, "hello?"), Err(NEEDS_INVITE.into()));

    // Bob sends a new invite; Alice adds it, and the old chat goes on.
    pump(&mut alice, &mut bob, |_, b| b.data.invite_queue.is_some()).await;
    let invite = bob.invite().unwrap();
    alice.add(&invite, false).unwrap();
    // Bob and Notes (ADR-046).
    assert_eq!(
        alice.data.contacts.len(),
        2,
        "the same contact, not a new one"
    );
    pump(&mut alice, &mut bob, |a, b| {
        a.data.contacts[0].theirs.is_some() && b.data.contacts[0].theirs.is_some()
    })
    .await;
    assert!(!bob.is_request(&bob.data.contacts[0].key), "no new request");
    alice.send(0, "after the move").unwrap();
    pump(&mut alice, &mut bob, |_, b| got("after the move")(b)).await;
    assert!(texts(&alice).iter().any(|t| t == "before the move"));
    assert_eq!(alice.name(&alice.data.contacts[0]), bob_name);
    let _ = std::fs::remove_dir_all(d);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_incognito_invite_comes_once_its_queue_exists() {
    let url = start_relay().await;
    let d = dir("incognito");
    let mut alice = engine(&d, "alice", &url);
    let mut bob = engine(&d, "bob", &url);
    alice.incognito_invite("").unwrap();
    pump(&mut alice, &mut bob, |a, _| {
        a.happened.iter().any(|h| matches!(h, Happened::Invite(_)))
    })
    .await;
    let invite = alice
        .happened
        .iter()
        .find_map(|h| match h {
            Happened::Invite(i) => Some(i.clone()),
            _ => None,
        })
        .unwrap();
    bob.add(&invite, false).unwrap();
    pump(&mut alice, &mut bob, |a, _| {
        a.data.contacts.iter().any(|c| !c.notes)
    })
    .await;
    let c = &alice.data.contacts[0];
    assert_eq!(c.profile, Some(alice.data.profiles[0].key));
    let _ = std::fs::remove_dir_all(d);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_shared_connection_carries_every_queue() {
    let url = start_relay().await;
    let (mut alice, mut bob, d) = meet_with(&url, "shared", true).await;
    assert!(alice.data.contacts[0].mine.is_some() && bob.data.contacts[0].mine.is_some());
    bob.send(0, "over one link").unwrap();
    pump(&mut alice, &mut bob, |a, _| got("over one link")(a)).await;
    alice.send(0, "and back").unwrap();
    pump(&mut alice, &mut bob, |_, b| got("and back")(b)).await;

    // Blocking deletes the queue but keeps the shared link for the rest.
    alice.block(0, true);
    pump(&mut alice, &mut bob, |a, _| a.data.undeleted.is_empty()).await;
    alice.block(0, false);
    let old = bob.data.contacts[0].theirs.clone();
    pump(&mut alice, &mut bob, |_, b| {
        b.data.contacts[0].theirs != old
    })
    .await;
    bob.send(0, "still here").unwrap();
    pump(&mut alice, &mut bob, |a, _| got("still here")(a)).await;

    // Back to a connection per contact: the same queues, new connections.
    alice.set_shared_link(false).unwrap();
    bob.send(0, "after the switch").unwrap();
    pump(&mut alice, &mut bob, |a, _| got("after the switch")(a)).await;
    let _ = std::fs::remove_dir_all(d);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_contact_who_lost_us_learns_our_name_again() {
    // Bob deleted Alice (or lost his phone); Alice still has him. He adds her
    // invite again: she joins it to the contact she has, and he must learn her
    // name, which travels only in `ContactAccept`.
    let url = start_relay().await;
    let (mut alice, mut bob, d) = meet(&url, "lost").await;
    bob.delete(0);
    assert!(bob.data.contacts.iter().all(|c| c.notes));
    let invite = alice.invite().unwrap();
    bob.add(&invite, false).unwrap();
    pump(&mut alice, &mut bob, |_, b| {
        b.name(&b.data.contacts[0]).starts_with("alice")
    })
    .await;
    assert!(
        !alice.is_request(&alice.data.contacts[0].key),
        "no new request"
    );
    bob.send(0, "hi again").unwrap();
    pump(&mut alice, &mut bob, |a, _| got("hi again")(a)).await;
    let _ = std::fs::remove_dir_all(d);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_acceptance_that_did_not_go_out_goes_after_unlock() {
    // Android 0.8.0: accepting saved the state, then the link could not
    // start. The app is locked and unlocked: the engine opens from the file.
    let url = start_relay().await;
    let d = dir("unsent");
    let mut alice = engine(&d, "alice", &url);
    let mut bob = engine(&d, "bob", &url);
    pump(&mut alice, &mut bob, |a, _| a.data.fallback_published).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let invite = alice.invite().unwrap();
    bob.add(&invite, false).unwrap();
    pump(&mut alice, &mut bob, |a, _| {
        a.data.contacts.iter().any(|c| !c.notes) && a.data.contacts[0].theirs.is_some()
    })
    .await;
    // Accepted and saved, but nothing sent: as if the link never started.
    let key = alice.data.contacts[0].key;
    alice.core().accept(&key);
    alice.data.contacts[0].accept_pending = true;
    assert!(alice.persist());
    drop(alice);
    let mut alice = match Engine::unlock(&d.join("alice"), PASSWORD.as_bytes()).unwrap() {
        termchat_engine::Unlocked::Open(e) => e,
        termchat_engine::Unlocked::Wiped => panic!("wiped"),
    };
    // Links come up spread over 0-30 s after an unlock; the test does not wait for that.
    alice.connect_now().unwrap();
    pump(&mut alice, &mut bob, |_, b| got("accepted your request")(b)).await;
    let _ = std::fs::remove_dir_all(d);
}

/// Review 2026-12-21c: a stranger who asks again and again is one line and
/// one alert, until we accept.
#[tokio::test(flavor = "multi_thread")]
async fn a_repeated_request_is_shown_once() {
    let url = start_relay().await;
    let d = dir("asks-again");
    let mut alice = engine(&d, "alice", &url);
    let mut bob = engine(&d, "bob", &url);
    pump(&mut alice, &mut bob, |a, _| a.data.fallback_published).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    bob.add(&alice.invite().unwrap(), false).unwrap();
    pump(&mut alice, &mut bob, |a, _| {
        a.data.contacts.iter().any(|c| !c.notes) && a.data.contacts[0].theirs.is_some()
    })
    .await;
    for n in 1..4 {
        // A session of its own each time, as from someone who starts over.
        let to = bob.data.contacts[0].key;
        bob.core().forget_sessions(&to);
        bob.data.contacts[0].request_pending = true;
        bob.send(0, "hello?").unwrap();
        pump(&mut alice, &mut bob, |a, _| {
            a.data.contacts[0].hidden.len() == n
        })
        .await;
    }
    assert_eq!(texts(&alice).len(), 1, "{:?}", texts(&alice));
    let alerts = alice.happened.iter();
    let alerts = alerts.filter(|h| matches!(h, Happened::Alert { .. }));
    assert_eq!(alerts.count(), 1);
    let _ = std::fs::remove_dir_all(d);
}

/// Review 2026-12-21c: over a shared connection, what still waits for a
/// contact does not go to them once they left or are blocked.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_waiting_goes_to_a_contact_who_left_or_is_blocked() {
    let url = start_relay().await;
    let (mut alice, mut bob, d) = meet_with(&url, "blocked-late", true).await;
    alice.send(0, "before").unwrap();
    pump(&mut alice, &mut bob, |_, b| got("before")(b)).await;
    let mut late = alice.data.contacts[0].messages.last().unwrap().clone();
    (late.text, late.status) = ("late".into(), Status::Queued);
    late.id = late.id.map(|id| id + 1);
    let c = &mut alice.data.contacts[0];
    c.messages.push(late);
    (c.left, c.request_pending) = (true, true);
    for blocked in [false, true] {
        if blocked {
            alice.data.contacts[0].left = false;
            alice.block(0, true);
        }
        assert!(alice.persist());
        drop(alice);
        alice = match Engine::unlock(&d.join("alice"), PASSWORD.as_bytes()).unwrap() {
            termchat_engine::Unlocked::Open(e) => e,
            termchat_engine::Unlocked::Wiped => panic!("wiped"),
        };
        alice.connect_now().unwrap();
        let settle = Instant::now() + Duration::from_secs(2);
        pump(&mut alice, &mut bob, |_, _| Instant::now() > settle).await;
        assert!(alice.data.contacts[0].request_pending, "blocked: {blocked}");
        assert!(!got("late")(&bob), "blocked: {blocked}");
    }
    // Unblocked, it goes.
    alice.block(0, false);
    pump(&mut alice, &mut bob, |_, b| got("late")(b)).await;
    let _ = std::fs::remove_dir_all(d);
}

/// The `termchat add` path: Bob's request goes, his app closes, and he writes
/// after Alice accepted. Nothing was lost, so Alice must not hear of a gap.
#[tokio::test(flavor = "multi_thread")]
async fn no_gap_is_reported_when_the_asker_restarts_before_the_accept() {
    let url = start_relay().await;
    let d = dir("restart-ask");
    let mut alice = engine(&d, "alice", &url);
    let mut bob = engine(&d, "bob", &url);
    pump(&mut alice, &mut bob, |a, _| a.data.fallback_published).await;
    let settle = Instant::now() + Duration::from_millis(300);
    pump(&mut alice, &mut bob, |_, _| Instant::now() > settle).await;
    let invite = alice.invite().unwrap();
    bob.add(&invite, false).unwrap();
    pump(&mut alice, &mut bob, |_, b| {
        let c = &b.data.contacts[0];
        !c.request_pending && !c.offer_pending && c.mine.is_some()
    })
    .await;
    // What `termchat add` waits for before it exits.
    pump(&mut alice, &mut bob, |_, b| b.all_answered()).await;
    drop(bob);
    let mut bob = match Engine::unlock(&d.join("bob"), PASSWORD.as_bytes()).unwrap() {
        termchat_engine::Unlocked::Open(e) => e,
        termchat_engine::Unlocked::Wiped => panic!("wiped"),
    };
    bob.connect_now().unwrap();
    pump(&mut alice, &mut bob, |a, _| {
        a.data.contacts.iter().any(|c| !c.notes) && a.data.contacts[0].theirs.is_some()
    })
    .await;
    alice.accept(0);
    pump(&mut alice, &mut bob, |_, b| got("accepted your request")(b)).await;
    bob.send(0, "hello").unwrap();
    pump(&mut alice, &mut bob, |a, _| got("hello")(a)).await;
    let gaps: Vec<String> = texts(&alice)
        .into_iter()
        .filter(|t| t.contains("missing"))
        .collect();
    assert!(gaps.is_empty(), "{gaps:?}");
    let _ = std::fs::remove_dir_all(d);
}

/// ADR-038: without Tor the relay ties the links together by IP anyway, so
/// after an unlock every link comes up at once, not over 0-30 s.
#[tokio::test(flavor = "multi_thread")]
async fn without_tor_links_come_up_at_once_after_unlock() {
    let url = start_relay().await;
    let (alice, mut bob, d) = meet(&url, "unlock-now").await;
    let key = alice.data.contacts[0].key;
    drop(alice);
    let mut alice = match Engine::unlock(&d.join("alice"), PASSWORD.as_bytes()).unwrap() {
        termchat_engine::Unlocked::Open(e) => e,
        termchat_engine::Unlocked::Wiped => panic!("wiped"),
    };
    bob.send(0, "right after unlock").unwrap();
    let start = Instant::now();
    pump(&mut alice, &mut bob, |a, _| got("right after unlock")(a)).await;
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "{:?}",
        start.elapsed()
    );
    assert!(!alice.chat_connecting(&key));
    let _ = std::fs::remove_dir_all(d);
}

/// ADR-030 amendment 1: a link back up after longer than the relay keeps
/// messages is remembered as an absence; a short one is not.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_absence_is_remembered() {
    use termchat_engine::Event;
    use termchat_engine::engine::Link;
    let url = start_relay().await;
    let (mut alice, mut bob, d) = meet(&url, "away").await;
    let link = Link {
        who: alice.data.contacts[0].key,
        relay: url.clone(),
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    alice.data.synced_at.insert(url.clone(), now - 86_400);
    alice.on_relay((link.clone(), Event::Connected));
    assert_eq!(alice.data.away, None);
    let old = now - 15 * 86_400;
    alice.data.synced_at.insert(url.clone(), old);
    alice.on_relay((link, Event::Connected));
    assert!(
        alice
            .data
            .away
            .is_some_and(|(from, to)| from == old && to >= now)
    );
    pump(&mut alice, &mut bob, |_, _| true).await;
    let _ = std::fs::remove_dir_all(d);
}

/// Both add each other's invite, and neither has heard of it yet: nothing
/// said next is lost. Alice once wrote on in Bob's session to his invite
/// queue, which reads only the first message of one.
#[tokio::test(flavor = "multi_thread")]
async fn two_who_add_each_other_at_once_lose_nothing() {
    use termchat_engine::Event;
    use termchat_proto::ServerFrame;
    let url = start_relay().await;
    let d = dir("crossed");
    let (mut alice, mut bob) = (engine(&d, "alice", &url), engine(&d, "bob", &url));
    pump(&mut alice, &mut bob, |a, b| {
        a.data.fallback_published && b.data.fallback_published
    })
    .await;
    let (to_alice, to_bob) = (alice.invite().unwrap(), bob.invite().unwrap());
    alice.add(&to_bob, false).unwrap();
    bob.add(&to_alice, false).unwrap();
    let mut held = [Vec::new(), Vec::new()];
    let asked = |e: &Engine| !e.data.contacts[0].request_pending && e.all_answered();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !(asked(&alice) && asked(&bob) && held.iter().all(|h| !h.is_empty())) {
        assert!(Instant::now() < deadline, "timed out");
        for (e, held) in [&mut alice, &mut bob].into_iter().zip(&mut held) {
            while let Ok(ev) = e.events.try_recv() {
                match ev.1 {
                    Event::Frame(ServerFrame::Deliver { .. }) => held.push(ev),
                    _ => e.on_relay(ev),
                }
            }
            e.tick();
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // Alice hears Bob and writes before he hears her.
    let [first, second] = held;
    first.into_iter().for_each(|ev| alice.on_relay(ev));
    alice.send(0, "one").unwrap();
    let wait = Instant::now() + Duration::from_secs(1);
    while Instant::now() < wait {
        while let Ok(ev) = alice.events.try_recv() {
            alice.on_relay(ev);
        }
        alice.tick();
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    second.into_iter().for_each(|ev| bob.on_relay(ev));
    pump(&mut alice, &mut bob, |_, b| got("one")(b)).await;
    bob.send(0, "two").unwrap();
    pump(&mut alice, &mut bob, |a, _| got("two")(a)).await;
    for e in [&alice, &bob] {
        let all = texts(e);
        assert!(!all.iter().any(|t| t.contains("missing")), "{all:?}");
    }
    let _ = std::fs::remove_dir_all(d);
}
