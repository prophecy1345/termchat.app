//! What a stop, a full disk or a busy relay must not lose. First tests of the
//! audit of 2026-11-25 (0.34.0, `42773b1`); its finding 8 is in `backups`.

use crate::common::{PASSWORD, befriend, pump, start_relay, start_relay_with};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use termchat_engine::{Engine, Setup};
use termchat_relay::Limits;

pub const ALICE: usize = 0;
pub const BOB: usize = 1;

/// Each engine in a folder of its own, so one can be made read-only.
pub fn state(dir: &Path, name: &str) -> PathBuf {
    let own = dir.join(name);
    std::fs::create_dir_all(&own).unwrap();
    own.join("state")
}

pub async fn world(name: &str) -> (Vec<Box<Engine>>, PathBuf) {
    world_on(name, start_relay().await).await
}

async fn world_on(name: &str, url: String) -> (Vec<Box<Engine>>, PathBuf) {
    let dir = std::env::temp_dir().join(format!("termchat-11e-{name}-{}", std::process::id()));
    let e = ["alice", "bob"]
        .iter()
        .map(|n| {
            let setup = Setup {
                relay_url: &url,
                onion_url: None,
                tor: false,
                nickname: n,
                password: PASSWORD,
            };
            Engine::setup(&state(&dir, n), &setup).unwrap()
        })
        .collect();
    let mut e: Vec<Box<Engine>> = e;
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    (e, dir)
}

fn has(e: &Engine, who: &[u8; 32], text: &str) -> bool {
    e.index(who)
        .is_some_and(|i| e.data.contacts[i].messages.iter().any(|m| m.text == text))
}

fn unlock(path: &Path) -> Box<Engine> {
    match Engine::unlock(path, PASSWORD.as_bytes()).unwrap() {
        termchat_engine::Unlocked::Open(x) => x,
        _ => panic!("state"),
    }
}

/// Finding 2: a message decrypted while the disk refuses the save is not
/// acked, so after a restart from disk it comes again; and once a save
/// works, it is acked and on disk.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_message_not_saved_is_not_lost() {
    use std::os::unix::fs::PermissionsExt;
    let (mut e, dir) = world("unsaved").await;
    befriend(&mut e, ALICE, BOB).await;
    let (ka, bob_dir) = (e[ALICE].me(), dir.join("bob"));
    let lock = |mode| std::fs::set_permissions(&bob_dir, std::fs::Permissions::from_mode(mode));

    lock(0o500).unwrap();
    let i = e[ALICE].index(&e[BOB].me()).unwrap();
    e[ALICE].send(i, "kept 1").unwrap();
    pump(&mut e, |e| has(&e[BOB], &ka, "kept 1")).await;
    // Bob stops without a save; on disk is the state before the message.
    lock(0o700).unwrap();
    e[BOB] = unlock(&state(&dir, "bob"));
    pump(&mut e, |e| has(&e[BOB], &ka, "kept 1")).await;

    // The same with the save coming back while Bob runs.
    lock(0o500).unwrap();
    e[ALICE].send(i, "kept 2").unwrap();
    pump(&mut e, |e| has(&e[BOB], &ka, "kept 2")).await;
    lock(0o700).unwrap();
    let settle = Instant::now() + Duration::from_secs(2);
    pump(&mut e, |_| Instant::now() > settle).await;
    e[BOB] = unlock(&state(&dir, "bob"));
    assert!(has(&e[BOB], &ka, "kept 2"), "saved once the disk took it");
    let settle = Instant::now() + Duration::from_secs(2);
    pump(&mut e, |_| Instant::now() > settle).await;
    let kept = |e: &Engine| {
        let i = e.index(&ka).unwrap();
        e.data.contacts[i]
            .messages
            .iter()
            .filter(|m| m.text == "kept 2")
            .count()
    };
    assert_eq!(kept(&e[BOB]), 1, "acked: not delivered again");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Finding 4: a large document goes on after either side restarts from
/// disk in the middle of it, and arrives whole.
#[tokio::test(flavor = "multi_thread")]
async fn a_large_document_survives_restarts_on_both_sides() {
    let (mut e, dir) = world("large").await;
    befriend(&mut e, ALICE, BOB).await;
    let (ka, kb) = (e[ALICE].me(), e[BOB].me());
    let doc: Vec<u8> = (0..3_000_000u32).map(|n| (n % 253) as u8).collect();
    let to_bob = e[ALICE].index(&kb).unwrap();
    e[ALICE].send_file(to_bob, "big.bin", doc.clone()).unwrap();
    let offered = |e: &Engine| {
        let i = e.index(&ka)?;
        e.data.contacts[i]
            .messages
            .iter()
            .position(|m| m.file.as_ref().is_some_and(|f| f.offered()))
    };
    pump(&mut e, |e| offered(&e[BOB]).is_some()).await;
    let m = offered(&e[BOB]).unwrap();
    let from_alice = e[BOB].index(&ka).unwrap();
    e[BOB].download_file(from_alice, m).unwrap();
    let done = |e: &Engine| {
        e.data.contacts[e.index(&ka).unwrap()].messages[m]
            .file
            .as_ref()
            .map_or(0, |f| f.done)
    };
    pump(&mut e, |e| done(&e[BOB]) >= 5).await;
    // A part counted and saved, then lost with the app before it went out.
    let mine = e[ALICE].data.contacts[to_bob]
        .messages
        .iter()
        .position(|m| m.mine && m.file.is_some())
        .unwrap();
    if let Some(f) = e[ALICE].data.contacts[to_bob].messages[mine].file.as_mut() {
        f.done += 1;
    }
    assert!(e[ALICE].persist());
    e[ALICE] = unlock(&state(&dir, "alice"));
    pump(&mut e, |e| done(&e[BOB]) >= 20).await;
    e[BOB] = unlock(&state(&dir, "bob"));
    pump(&mut e, |e| e[BOB].unsaved_file(from_alice).is_some()).await;
    let saved = e[BOB].save_file(from_alice, m, &dir).unwrap();
    assert_eq!(std::fs::read(&saved).unwrap(), doc);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Finding 7: a queue the relay refused for its rate limit is asked for
/// again later, and every owner still gets its own queue.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_queue_is_asked_for_again() {
    let limits = Limits {
        queues_per_ip: termchat_relay::Rate {
            burst: 1.0,
            per_sec: 0.5,
        },
        ..Limits::default()
    };
    let (mut e, dir) = world_on("refused", start_relay_with(limits).await).await;
    befriend(&mut e, ALICE, BOB).await;
    let (ka, kb) = (e[ALICE].me(), e[BOB].me());
    let i = e[ALICE].index(&kb).unwrap();
    e[ALICE].send(i, "through").unwrap();
    pump(&mut e, |e| has(&e[BOB], &ka, "through")).await;
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Audit 2026-11-30 F4: a final `FileAck` the relay never took goes again on
/// the next start, even after the file was saved, and frees the sender.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_final_ack_goes_again_after_a_restart() {
    let (mut e, dir) = world("final-ack").await;
    befriend(&mut e, ALICE, BOB).await;
    let (ka, kb) = (e[ALICE].me(), e[BOB].me());
    let doc = vec![7u8; 1_500_000];
    let to_bob = e[ALICE].index(&kb).unwrap();
    e[ALICE].send_file(to_bob, "big.bin", doc.clone()).unwrap();
    let from_alice = e[BOB].index(&ka).unwrap();
    let offered = |e: &Engine| {
        e.data.contacts[from_alice]
            .messages
            .iter()
            .position(|m| m.file.as_ref().is_some_and(|f| f.offered()))
    };
    pump(&mut e, |e| offered(&e[BOB]).is_some()).await;
    let m = offered(&e[BOB]).unwrap();
    e[BOB].download_file(from_alice, m).unwrap();
    let sending = |e: &Engine| {
        e.data.contacts[to_bob]
            .messages
            .iter()
            .any(|m| m.mine && m.file.as_ref().is_some_and(|f| f.held()))
    };
    pump(&mut e, |e| !sending(&e[ALICE])).await;
    let saved = e[BOB].save_file(from_alice, m, &dir).unwrap();
    assert_eq!(std::fs::read(&saved).unwrap(), doc);

    // As if the app stopped before the relay took the last ack: Alice still
    // holds her copy, Bob's ack is due.
    large(&mut e[ALICE], to_bob, true).held = true;
    large(&mut e[ALICE], to_bob, true).acked = 0;
    // G4: and the history cleared too: the due ack is kept with the contact.
    let (file_id, next) = e[BOB].data.contacts[from_alice]
        .messages
        .iter()
        .find_map(|m| {
            m.file
                .as_ref()
                .filter(|f| f.large.is_some())
                .map(|f| (f.id, f.done))
        })
        .unwrap();
    let now = termchat_engine::engine::now();
    e[BOB].data.contacts[from_alice].acks_due = vec![(file_id, next, now)];
    e[BOB].data.contacts[from_alice].messages.clear();
    assert!(e[ALICE].persist() && e[BOB].persist());
    assert!(
        e[ALICE]
            .send_file(to_bob, "next.bin", vec![1; 2_000_000])
            .is_err()
    );
    e[BOB] = unlock(&state(&dir, "bob"));
    pump(&mut e, |e| !sending(&e[ALICE])).await;
    e[ALICE]
        .send_file(to_bob, "next.bin", vec![1; 2_000_000])
        .unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

fn large(e: &mut Engine, i: usize, mine: bool) -> &mut termchat_engine::data::Large {
    e.data.contacts[i]
        .messages
        .iter_mut()
        .find_map(|m| {
            (m.mine == mine)
                .then_some(m.file.as_mut()?.large.as_mut())
                .flatten()
        })
        .unwrap()
}

/// ADR-053: a backlog of texts costs a few saves, not one each, even when
/// the caller ticks after every event (audit 2026-11-30d, finding 6); a
/// stop before the save loses nothing and shows each text once.
#[tokio::test(flavor = "multi_thread")]
async fn a_burst_of_texts_is_saved_together() {
    const N: usize = 12;
    let (mut e, dir) = world("burst").await;
    befriend(&mut e, ALICE, BOB).await;
    let (ka, kb) = (e[ALICE].me(), e[BOB].me());
    let to_bob = e[ALICE].index(&kb).unwrap();
    for n in 0..N {
        e[ALICE].send(to_bob, &format!("burst {n}")).unwrap();
    }
    // The relay paces a queue to about a text a second: let them all in
    // while Bob does not read, so they wait for him together.
    let sent = |x: &Engine| {
        x.data.contacts[to_bob]
            .messages
            .iter()
            .filter(|m| {
                m.text.starts_with("burst ") && m.status == termchat_engine::data::Status::Sent
            })
            .count()
            == N
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    while !sent(&e[ALICE]) {
        assert!(Instant::now() < deadline, "timed out");
        while let Ok(ev) = e[ALICE].events.try_recv() {
            e[ALICE].on_relay(ev);
        }
        e[ALICE].tick();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let all = |x: &Engine| (0..N).all(|n| has(x, &ka, &format!("burst {n}")));
    // As the CLI's loop does: one event, then `tick`.
    let before = e[BOB].saves;
    let deadline = Instant::now() + Duration::from_secs(40);
    while !all(&e[BOB]) {
        assert!(Instant::now() < deadline, "timed out");
        match e[BOB].events.try_recv() {
            Ok(ev) => e[BOB].on_relay(ev),
            Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
        }
        e[BOB].tick();
    }
    let saves = e[BOB].saves - before;
    assert!(saves <= 3, "{saves} saves for {N} texts");
    // Stopped before the save: from disk, the relay brings them again.
    e[BOB] = unlock(&state(&dir, "bob"));
    pump(&mut e, |e| all(&e[BOB])).await;
    let from_alice = e[BOB].index(&ka).unwrap();
    for n in 0..N {
        let text = format!("burst {n}");
        let count = e[BOB].data.contacts[from_alice]
            .messages
            .iter()
            .filter(|m| m.text == text)
            .count();
        assert_eq!(count, 1, "{text}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Audit 2026-11-30e, finding 1: any good save sends the acks held for
/// ADR-053, not only the `tick` timer, which a busy chat keeps resetting.
#[tokio::test(flavor = "multi_thread")]
async fn a_save_for_any_reason_sends_the_held_acks() {
    let (mut e, dir) = world("held-acks").await;
    befriend(&mut e, ALICE, BOB).await;
    let (ka, kb) = (e[ALICE].me(), e[BOB].me());
    let to_bob = e[ALICE].index(&kb).unwrap();
    e[ALICE].send(to_bob, "held").unwrap();
    // Bob takes it in without `tick`: its ack is held.
    let deadline = Instant::now() + Duration::from_secs(40);
    while !has(&e[BOB], &ka, "held") {
        assert!(Instant::now() < deadline, "timed out");
        while let Ok(ev) = e[ALICE].events.try_recv() {
            e[ALICE].on_relay(ev);
        }
        e[ALICE].tick();
        while let Ok(ev) = e[BOB].events.try_recv() {
            e[BOB].on_relay(ev);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(e[BOB].held_acks() > 0);
    // Bob writes back: that save covers what came in, and the ack goes.
    let to_alice = e[BOB].index(&ka).unwrap();
    e[BOB].send(to_alice, "back").unwrap();
    assert!(e[BOB].persist());
    assert_eq!(e[BOB].held_acks(), 0);
    std::fs::remove_dir_all(&dir).unwrap();
}
