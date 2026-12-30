//! ADR-087 (review 2026-12-21c: X-2e63, X-5783, X-248b), through a real
//! relay and its database: a restore keeps only what it can prove.

use crate::common::{befriend, engine, pump, settle};
use std::path::{Path, PathBuf};
use std::time::Duration;

use termchat_engine::Engine;
use termchat_engine::engine::{IntroAnswer, PendingIntro, Unlocked, restore};
use termchat_proto::QueueId;
use termchat_relay::db::Db;
use termchat_relay::{Config, Limits, Rate};
use tokio::net::TcpListener;

const BACKUP_PASSWORD: &str = "other mellow canyon pebble drift";

fn tmp(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("termchat-adr087-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn start_relay(dir: &Path) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://127.0.0.1:{}/", listener.local_addr().unwrap().port());
    let config = Config {
        trust_proxy: false,
        trusted_proxies: Vec::new(),
        db: Some(dir.join("relay.db")),
        reports: None,
        // Every device here comes from 127.0.0.1.
        limits: Limits {
            queues_per_ip: Rate::per(1000.0, 3600.0),
            ..Limits::default()
        },
    };
    tokio::spawn(termchat_relay::serve(listener, None, config));
    url
}

/// The phone `a` links the new device `b`.
pub(crate) async fn link(e: &mut [Box<Engine>], a: usize, b: usize) {
    let code = e[b].link_code().unwrap();
    let at_phone = e[a].add_device(&code).unwrap();
    pump(e, |e| e[b].pending_link().is_some()).await;
    let at_laptop = e[b].pending_link().unwrap();
    e[b].confirm_link(at_laptop);
    e[a].confirm_link(at_phone);
    pump(e, |e| e[b].data.devices.is_some()).await;
}

fn restored(dir: &Path, name: &str, backup: &Path) -> Box<Engine> {
    match restore(&dir.join(name), backup, BACKUP_PASSWORD.as_bytes()).unwrap() {
        Unlocked::Open(e) => e,
        Unlocked::Wiped => panic!("wiped"),
    }
}

fn has(e: &Engine, contact: &[u8; 32], text: &str, mine: bool) -> bool {
    e.index(contact).is_some_and(|i| {
        (e.data.contacts[i].messages.iter()).any(|m| m.text == text && m.mine == mine)
    })
}

fn said(e: &Engine, text: &str) -> bool {
    (e.data.groups.first()).is_some_and(|g| g.messages.iter().any(|m| m.text == text))
}

/// Envelopes waiting in each queue, as the relay's database counts them.
fn waiting(db: &Db, queues: &[QueueId]) -> Vec<usize> {
    (queues.iter())
        .map(|q| db.queue_stats(q).unwrap().0)
        .collect()
}

/// Our queues of `e`: where the others write to it.
fn queues(e: &Engine) -> Vec<QueueId> {
    (e.data.contacts.iter())
        .filter_map(|c| c.mine.as_ref().map(|q| q.recv_id))
        .collect()
}

/// The key handed out when no one-time key is left, if the queue has one.
fn fallback(db: &Db, queue: &QueueId) -> Option<[u8; 32]> {
    let k = db.claim(queue, false).unwrap()?;
    // Looking is not using: a used key is replaced anyway.
    db.publish(queue, &[], Some(&k), 100).unwrap();
    Some(k.key)
}

fn their_list(e: &Engine, of: &[u8; 32]) -> (usize, u64) {
    let c = &e.data.contacts[e.index(of).unwrap()];
    let list = c.their_devices.as_ref().unwrap();
    (list.devices.len(), list.no)
}

/// X-2e63: a laptop removed after the backup gets nothing from the restored
/// phone, no copy, note or contact; Bob takes the new list, newer than the
/// one without the laptop, and writes to the phone alone.
#[tokio::test(flavor = "multi_thread")]
async fn a_restored_primary_writes_to_no_device_it_did_not_link_again() {
    let dir = tmp("devices");
    let url = start_relay(&dir).await;
    let mut e = vec![
        engine(&dir, "alice", &url),
        engine(&dir, "laptop", &url),
        engine(&dir, "bob", &url),
        engine(&dir, "carol", &url),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    let db = Db::open(Some(&dir.join("relay.db"))).unwrap();
    befriend(&mut e, 0, 2).await;
    link(&mut e, 0, 1).await;
    let (alice, laptop, bob) = (e[0].me(), e[1].me(), e[2].me());
    let level = termchat_core::proto::NOTES_LEVEL;
    pump(&mut e, |e| {
        let i = e[0].index(&bob).unwrap();
        e[2].data.contacts[e[2].index(&alice).unwrap()]
            .device_addrs
            .len()
            == 1
            && (e[0].data.contacts[i].siblings.iter()).any(|(k, _)| *k == laptop)
            && (e[0].data.contacts.iter()).any(|c| c.own && c.understands >= level)
    })
    .await;
    let backup = dir.join("backup");
    e[0].backup(&backup, BACKUP_PASSWORD, None).unwrap();

    // The laptop is stolen and removed; Bob hears the list without it.
    e[0].remove_device(&laptop).unwrap();
    assert!(e[0].data.changed_since_backup);
    pump(&mut e, |e| {
        e[1].removed() && their_list(&e[2], &alice).0 == 1
    })
    .await;
    let told = their_list(&e[2], &alice).1;
    // From here on, whatever reaches the laptop stays in its queues.
    let stolen = queues(&e[1]);
    assert!(stolen.len() >= 2);
    drop(e.remove(1));
    settle(&mut e, 500).await;
    let before = waiting(&db, &stolen);

    // The phone is lost too, and the backup comes back on a new one.
    drop(e.remove(0));
    e.insert(0, restored(&dir, "alice-new", &backup));
    let i = e[0].index(&bob).unwrap();
    e[0].send(i, "restored").unwrap();
    let notes = e[0].notes().unwrap();
    e[0].send(notes, "a note").unwrap();
    pump(&mut e, |e| has(&e[1], &alice, "restored", false)).await;
    let j = e[1].index(&alice).unwrap();
    e[1].send(j, "hi").unwrap();
    pump(&mut e, |e| has(&e[0], &bob, "hi", false)).await;
    befriend(&mut e, 2, 0).await;
    settle(&mut e, 1500).await;
    assert_eq!(
        waiting(&db, &stolen),
        before,
        "nothing for the laptop: no copy, note, contact, nor Bob's words"
    );

    let (devices, no) = their_list(&e[1], &alice);
    assert_eq!(devices, 1);
    assert!(
        no > told,
        "Bob took a list newer than the one without the laptop"
    );
    assert!(e[1].data.contacts[j].device_addrs.is_empty());
    let a = &e[0];
    let list = a.data.devices.as_ref().unwrap();
    assert_eq!(list.devices.len(), 1);
    assert_eq!(list.devices[0].ed25519, alice);
    assert!(
        a.data
            .contacts
            .iter()
            .all(|c| !c.own && c.siblings.is_empty())
    );
    assert!(a.data.device_labels.is_empty() && a.notes_reach_a_device().is_none());
    assert!(!a.data.changed_since_backup);
    let _ = std::fs::remove_dir_all(&dir);
}

/// F-Droid review 2026-12-27: the restored device speaks first, by itself, so
/// a contact does not go on writing into a session that is gone. Also after a
/// second restore, whose backup already holds a device list.
#[tokio::test(flavor = "multi_thread")]
async fn a_contact_hears_of_every_restore_before_anyone_writes() {
    let dir = tmp("speaks-first");
    let url = start_relay(&dir).await;
    let mut e = vec![engine(&dir, "alice", &url), engine(&dir, "bob", &url)];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    befriend(&mut e, 0, 1).await;
    let (alice, bob) = (e[0].me(), e[1].me());
    let j = e[1].index(&alice).unwrap();
    for n in 1..=2 {
        let backup = dir.join(format!("backup-{n}"));
        e[0].backup(&backup, BACKUP_PASSWORD, None).unwrap();
        drop(e.remove(0));
        e.insert(0, restored(&dir, &format!("alice-{n}"), &backup));
        pump(&mut e, |e| {
            (e[1].data.contacts[j].messages.iter())
                .filter(|m| m.text.contains("restarted the conversation"))
                .count()
                == n
        })
        .await;
        let text = format!("first words {n}");
        e[1].send(j, &text).unwrap();
        pump(&mut e, |e| has(&e[0], &bob, &text, false)).await;
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The same backup restored twice, itself made after a restore, with a laptop
/// linked in between: the second list is newer all the same (audit 2026-12-27).
#[tokio::test(flavor = "multi_thread")]
async fn a_backup_restored_twice_drops_the_device_linked_between() {
    let dir = tmp("twice");
    let url = start_relay(&dir).await;
    let mut e = vec![engine(&dir, "alice", &url), engine(&dir, "bob", &url)];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    befriend(&mut e, 0, 1).await;
    let alice = e[0].me();
    let first = dir.join("backup-1");
    e[0].backup(&first, BACKUP_PASSWORD, None).unwrap();
    drop(e.remove(0));
    let mut again = restored(&dir, "alice-1", &first);
    let backup = dir.join("backup-2");
    again.backup(&backup, BACKUP_PASSWORD, None).unwrap();
    drop(again);

    e.insert(0, restored(&dir, "alice-2", &backup));
    e.push(engine(&dir, "laptop", &url));
    pump(&mut e, |e| e[2].data.invite_queue.is_some()).await;
    pump(&mut e, |e| e[1].data.contacts[0].their_devices.is_some()).await;
    link(&mut e, 0, 2).await;
    pump(&mut e, |e| their_list(&e[1], &alice).0 == 2).await;
    let told = their_list(&e[1], &alice).1;
    drop(e.remove(2));
    drop(e.remove(0));
    // The list's number counts seconds: two restores within one get the same.
    tokio::time::sleep(Duration::from_secs(2)).await;

    e.insert(0, restored(&dir, "alice-3", &backup));
    pump(&mut e, |e| their_list(&e[1], &alice).0 == 1).await;
    assert!(their_list(&e[1], &alice).1 > told);
    assert!(e[1].data.contacts[0].device_addrs.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A backup from before the first link holds no list; the restore signs one
/// all the same, and Bob stops writing to the laptop linked after it.
#[tokio::test(flavor = "multi_thread")]
async fn a_backup_from_before_the_first_link_drops_the_later_device() {
    let dir = tmp("first-link");
    let url = start_relay(&dir).await;
    let mut e = vec![
        engine(&dir, "alice", &url),
        engine(&dir, "laptop", &url),
        engine(&dir, "bob", &url),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    let db = Db::open(Some(&dir.join("relay.db"))).unwrap();
    befriend(&mut e, 0, 2).await;
    assert!(e[0].data.devices.is_none());
    let backup = dir.join("backup");
    e[0].backup(&backup, BACKUP_PASSWORD, None).unwrap();
    link(&mut e, 0, 1).await;
    let (alice, bob) = (e[0].me(), e[2].me());
    pump(&mut e, |e| {
        let c = &e[2].data.contacts[e[2].index(&alice).unwrap()];
        their_list(&e[2], &alice).0 == 2 && c.device_addrs.len() == 1
    })
    .await;
    let told = their_list(&e[2], &alice).1;
    let later = queues(&e[1]);
    drop(e.remove(1));
    settle(&mut e, 500).await;
    let before = waiting(&db, &later);

    drop(e.remove(0));
    e.insert(0, restored(&dir, "alice-new", &backup));
    let i = e[0].index(&bob).unwrap();
    e[0].send(i, "restored").unwrap();
    pump(&mut e, |e| has(&e[1], &alice, "restored", false)).await;
    let j = e[1].index(&alice).unwrap();
    e[1].send(j, "after restore").unwrap();
    pump(&mut e, |e| has(&e[0], &bob, "after restore", false)).await;
    settle(&mut e, 1000).await;
    assert_eq!(
        waiting(&db, &later),
        before,
        "Bob writes to the phone alone"
    );
    let (devices, no) = their_list(&e[1], &alice);
    assert!(devices == 1 && no > told);
    assert_eq!(e[0].data.devices.as_ref().unwrap().devices.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Alice's group with Bob and Carol, all three her contacts' and in it.
async fn group_of_three(e: &mut [Box<Engine>]) {
    pump(e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(e, 500).await;
    befriend(e, 1, 0).await;
    befriend(e, 2, 0).await;
    let g = e[0].create_group("trip").unwrap();
    pump(e, |e| e[0].data.groups[0].reader.is_some()).await;
    for who in [1, 2] {
        let i = e[0].index(&e[who].me()).unwrap();
        e[0].invite_to_group(g, i).unwrap();
    }
    pump(e, |e| {
        e[1..].iter().all(|x| x.data.group_invites.len() == 1)
    })
    .await;
    e[1].accept_group(0).unwrap();
    e[2].accept_group(0).unwrap();
    pump(e, |e| {
        (e.iter()).all(|x| (x.data.groups.first()).is_some_and(|g| g.members().len() == 3))
    })
    .await;
    e[1].send_group(0, "hi").unwrap();
    pump(e, |e| said(&e[0], "hi") && said(&e[2], "hi")).await;
}

/// The group readers of Bob and Carol, and the group queue's own.
fn readers(e: &[Box<Engine>]) -> (Vec<QueueId>, QueueId) {
    let reader = |x: &Engine| x.data.groups[0].reader.as_ref().unwrap().recv_id;
    let group = e[0].data.groups[0].admin.unwrap().0;
    (vec![reader(&e[1]), reader(&e[2])], group)
}

/// X-5783: a restored group reads but sends nothing, not a frame, until a
/// roster of another admin newer than the restored one comes.
#[tokio::test(flavor = "multi_thread")]
async fn a_restored_group_waits_for_a_newer_roster_of_another_admin() {
    let dir = tmp("held");
    let url = start_relay(&dir).await;
    let mut e = vec![
        engine(&dir, "alice", &url),
        engine(&dir, "bob", &url),
        engine(&dir, "carol", &url),
    ];
    group_of_three(&mut e).await;
    let bob = e[1].me();
    e[0].make_admin(0, &bob).unwrap();
    pump(&mut e, |e| {
        e[1].data.groups[0].is_admin()
            && (e.iter()).all(|x| x.data.groups[0].admin_keys().len() == 2)
    })
    .await;
    let db = Db::open(Some(&dir.join("relay.db"))).unwrap();
    let (theirs, group) = readers(&e);
    let backup = dir.join("backup");
    e[0].backup(&backup, BACKUP_PASSWORD, None).unwrap();
    let no = e[0].data.groups[0].roster.as_ref().unwrap().no;
    settle(&mut e, 500).await;
    // What is still on its way to Bob and Carol would leave while we look.
    pump(&mut e, |_| waiting(&db, &theirs) == [0, 0]).await;
    let before = (waiting(&db, &theirs), db.readers(&group).unwrap());

    drop(e.remove(0));
    e.insert(0, restored(&dir, "alice-new", &backup));
    let lines = |x: &Engine| {
        let g = &x.data.groups[0];
        (g.messages.iter())
            .filter(|m| m.text == termchat_engine::data::RESTORE_HOLD_LINE)
            .count()
    };
    assert!(e[0].data.groups[0].restore_hold);
    assert_eq!(lines(&e[0]), 1);
    let refused = e[0].send_group(0, "too soon").unwrap_err();
    assert!(refused.contains("resume"), "{refused}");
    let i = e[0].index(&bob).unwrap();
    assert!(e[0].invite_to_group(0, i).is_err());
    // Only Alice runs: nothing reaches the group from her.
    settle(&mut e[..1], 2500).await;
    let after = (waiting(&db, &theirs), db.readers(&group).unwrap());
    assert_eq!(after, before, "not a frame into the group while held");

    // Bob, another admin, steps down: his roster is newer and ends the hold.
    e[1].step_down(0).unwrap();
    pump(&mut e, |e| !e[0].data.groups[0].restore_hold).await;
    assert!(e[0].data.groups[0].roster.as_ref().unwrap().no > no);
    assert_eq!(lines(&e[0]), 0);
    e[0].send_group(0, "back").unwrap();
    pump(&mut e, |e| said(&e[1], "back") && said(&e[2], "back")).await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// ADR-073 amendment 2: keys a later copy of the same backup left on the
/// relay cannot be read, so they are gone before anyone is answered: from the
/// group reader while the group is still held, and from the invite queue.
/// The mark survives an app that closed before it got online.
#[tokio::test(flavor = "multi_thread")]
async fn a_restored_device_replaces_keys_newer_than_its_backup() {
    let dir = tmp("stale-keys");
    let url = start_relay(&dir).await;
    let mut e = vec![
        engine(&dir, "alice", &url),
        engine(&dir, "bob", &url),
        engine(&dir, "carol", &url),
    ];
    group_of_three(&mut e).await;
    let db = Db::open(Some(&dir.join("relay.db"))).unwrap();
    let reader = readers(&e).0[0];
    let invites = e[1].data.invite_queue.as_ref().unwrap().recv_id;
    let backup = dir.join("backup");
    e[1].backup(&backup, BACKUP_PASSWORD, None).unwrap();
    settle(&mut e, 500).await;
    let fresh = |e: &[Box<Engine>]| {
        let d = &e[1].data;
        d.groups[0].stale_keys.is_none() && !d.stale_keys
    };
    // Every key the relay holds for a queue; they stay there.
    let held = |q: &QueueId| {
        let all: Vec<_> = std::iter::from_fn(|| db.claim(q, true).unwrap())
            .take_while(|k| Some(k.key) != fallback(&db, q))
            .collect();
        db.publish(q, &all, None, 100).unwrap();
        all.iter().map(|k| k.key).collect::<Vec<_>>()
    };

    drop(e.remove(1));
    e.insert(1, restored(&dir, "bob-new", &backup));
    pump(&mut e, fresh).await;
    settle(&mut e, 500).await;
    let old = [held(&reader), held(&invites)];
    assert!(!old[0].is_empty() && !old[1].is_empty());
    // This copy replaces its fallback key too (amendment 3).
    let before = fallback(&db, &invites);
    (e[1].data.fallback_since, e[1].data.old_fallback_since) = (Some(0), None);
    pump(&mut e, |_| fallback(&db, &invites) != before).await;
    let lost = fallback(&db, &invites);

    drop(e.remove(1));
    drop(restored(&dir, "bob-again", &backup));
    let Unlocked::Open(bob) =
        Engine::unlock(&dir.join("bob-again"), BACKUP_PASSWORD.as_bytes()).unwrap()
    else {
        panic!("wiped");
    };
    assert_eq!(bob.data.groups[0].stale_keys, Some(reader));
    assert!(bob.data.stale_keys);
    e.insert(1, bob);
    pump(&mut e, fresh).await;
    settle(&mut e, 500).await;
    assert!(e[1].data.groups[0].restore_hold);
    for (queue, old) in [reader, invites].iter().zip(&old) {
        let now = held(queue);
        assert!(!now.is_empty());
        assert!(now.iter().all(|k| !old.contains(k)), "an old key is left");
    }
    assert_ne!(
        fallback(&db, &invites),
        lost,
        "nobody can read what it seals"
    );

    e[1].resume_group(0).unwrap();
    e[1].send_group(0, "back").unwrap();
    pump(&mut e, |e| said(&e[0], "back") && said(&e[2], "back")).await;
    e[2].send_group(0, "welcome back").unwrap();
    pump(&mut e, |e| said(&e[1], "welcome back")).await;
    e.push(engine(&dir, "dave", &url));
    pump(&mut e, |e| e[3].data.invite_queue.is_some()).await;
    // No one-time key left: the request is sealed with the fallback key.
    while db.claim(&invites, true).unwrap().map(|k| k.key) != fallback(&db, &invites) {}
    befriend(&mut e, 3, 1).await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// X-5783: Alice removes Carol while the restored group waits; the removal
/// goes, as a move, once she resumes and before any key: Carol never holds
/// Alice's new key and reads nothing more. A backup from before ADR-087,
/// without its fields, restores.
#[tokio::test(flavor = "multi_thread")]
async fn a_removal_while_held_goes_before_any_key() {
    let dir = tmp("removal");
    let url = start_relay(&dir).await;
    let mut e = vec![
        engine(&dir, "alice", &url),
        engine(&dir, "bob", &url),
        engine(&dir, "carol", &url),
    ];
    group_of_three(&mut e).await;
    let db = Db::open(Some(&dir.join("relay.db"))).unwrap();
    let (theirs, group) = readers(&e);
    let backup = dir.join("backup");
    e[0].backup(&backup, BACKUP_PASSWORD, None).unwrap();
    let bytes = std::fs::read(&backup).unwrap();
    let (_, _, json) = termchat_core::Client::load(BACKUP_PASSWORD.as_bytes(), &bytes).unwrap();
    for field in ["restore_hold", "pending_removals", "changed_since_backup"] {
        assert!(!json.contains(field), "{field} in the backup");
    }
    settle(&mut e, 500).await;
    let before = (waiting(&db, &theirs), db.readers(&group).unwrap());

    drop(e.remove(0));
    e.insert(0, restored(&dir, "alice-new", &backup));
    let carol = e[2].me();
    e[0].remove_from_group(0, &carol).unwrap();
    assert!(e[0].data.changed_since_backup);
    assert_eq!(e[0].data.groups[0].pending_removals, [carol]);
    settle(&mut e[..1], 2000).await;
    let after = (waiting(&db, &theirs), db.readers(&group).unwrap());
    assert_eq!(after, before, "the removal waits for Resume");

    // Held, Alice holds a session of her own that went to nobody.
    let gid = e[0].data.groups[0].id;
    assert!(e[0].core().group_index(&gid).is_some());
    assert!(e[0].data.groups[0].shared.is_empty());
    e[0].resume_group(0).unwrap();
    assert!(!e[0].data.groups[0].restore_hold);
    assert!(e[0].data.groups[0].moving.is_some(), "the move goes first");
    assert!(e[0].data.groups[0].shared.is_empty(), "keys only after it");
    e[0].send_group(0, "after").unwrap();
    pump(&mut e, |e| {
        let shared = &e[0].data.groups[0].shared;
        assert!(!shared.contains(&carol), "no key of ours for Carol");
        said(&e[1], "after") && e[2].data.groups[0].left
    })
    .await;
    settle(&mut e, 1000).await;
    assert!(!said(&e[2], "after"));
    assert!(e[0].data.groups[0].pending_removals.is_empty());
    assert_eq!(e[1].data.groups[0].members().len(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

fn ask_id(e: &Engine, i: usize) -> Option<u64> {
    match e.pending_intro(i)? {
        PendingIntro::Ask { id, .. } => Some(id),
        PendingIntro::Offer { .. } => None,
    }
}

fn offer_id(e: &Engine, i: usize) -> Option<u64> {
    match e.pending_intro(i)? {
        PendingIntro::Offer { id, .. } => Some(id),
        PendingIntro::Ask { .. } => None,
    }
}

/// X-248b: an invite, a group join code and an introduction Carol gave
/// before her backup open nothing once it is restored.
#[tokio::test(flavor = "multi_thread")]
async fn codes_given_before_the_backup_open_nothing_after_it() {
    let dir = tmp("codes");
    let url = start_relay(&dir).await;
    let mut e = vec![
        engine(&dir, "alice", &url),
        engine(&dir, "bob", &url),
        engine(&dir, "carol", &url),
        engine(&dir, "dave", &url),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e, 500).await;
    befriend(&mut e, 1, 0).await;
    befriend(&mut e, 2, 0).await;
    let invite = e[2].invite().unwrap();
    let g = e[2].create_group("club").unwrap();
    pump(&mut e, |e| e[2].data.groups[0].reader.is_some()).await;
    let code = e[2].issue_group_code(g).unwrap();
    let (bob, carol) = (
        e[0].index(&e[1].me()).unwrap(),
        e[0].index(&e[2].me()).unwrap(),
    );
    e[0].introduce_contacts(bob, carol).unwrap();
    pump(&mut e, |e| ask_id(&e[2], 0).is_some()).await;
    let id = ask_id(&e[2], 0).unwrap();
    e[2].answer_intro(0, id, IntroAnswer::Allow).unwrap();
    pump(&mut e, |e| offer_id(&e[1], 0).is_some()).await;
    let backup = dir.join("backup");
    e[2].backup(&backup, BACKUP_PASSWORD, None).unwrap();

    drop(e.remove(2));
    e.insert(2, restored(&dir, "carol-new", &backup));
    let (bob, dave) = (e[1].me(), e[3].me());
    e[3].add(&invite, false).unwrap();
    let id = offer_id(&e[1], 0).unwrap();
    e[1].answer_offer(0, id, true).unwrap();
    e[3].join_group_with_code(&code, "dave").unwrap();
    settle(&mut e, 4000).await;
    let c = &e[2];
    assert!(c.index(&dave).is_none(), "the invite is spent");
    assert!(c.index(&bob).is_none(), "the introduction is spent");
    assert_eq!(
        c.data.groups[0].members().len(),
        1,
        "the join code is spent"
    );
    assert!(c.data.intros.is_empty() && c.data.invites.once.is_empty());

    // A new invite works: the old code was what failed.
    e[3].cancel_group_join();
    let invite = e[2].invite().unwrap();
    e[3].add(&invite, false).unwrap();
    pump(&mut e, |e| e[2].index(&dave).is_some()).await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// ADR-087 §4: blocks, refusals and removals mark the backup screen until
/// the next backup.
#[tokio::test(flavor = "multi_thread")]
async fn blocks_refusals_and_removals_ask_for_a_new_backup() {
    let dir = tmp("changed");
    let url = start_relay(&dir).await;
    let mut e = vec![
        engine(&dir, "alice", &url),
        engine(&dir, "bob", &url),
        engine(&dir, "carol", &url),
        engine(&dir, "dave", &url),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    befriend(&mut e, 1, 0).await;
    befriend(&mut e, 2, 0).await;
    let backup = dir.join("backup");
    let backed_up = |x: &mut Engine| {
        assert!(x.data.changed_since_backup);
        x.backup(&backup, BACKUP_PASSWORD, None).unwrap();
        assert!(!x.data.changed_since_backup);
    };
    assert!(!e[0].data.changed_since_backup);
    let (bob, carol, dave) = (e[1].me(), e[2].me(), e[3].me());
    let i = e[0].index(&bob).unwrap();
    e[0].block(i, true);
    backed_up(&mut e[0]);
    e[0].block(i, false);
    assert!(!e[0].data.changed_since_backup, "unblocking undoes nothing");
    e[0].block_in_group([9; 32], true);
    backed_up(&mut e[0]);
    let i = e[0].index(&carol).unwrap();
    e[0].delete(i);
    backed_up(&mut e[0]);
    let invite = e[0].invite().unwrap();
    e[3].add(&invite, false).unwrap();
    pump(&mut e, |e| e[0].index(&dave).is_some()).await;
    let i = e[0].index(&dave).unwrap();
    e[0].delete(i);
    assert!(e[0].data.rejected.contains(&dave));
    backed_up(&mut e[0]);
    let _ = std::fs::remove_dir_all(&dir);
}
