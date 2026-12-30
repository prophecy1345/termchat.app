//! Linking a second device (ADR-028) through a real relay: the link code,
//! the fingerprint on both screens, and the list the primary signs.

use crate::common::{PASSWORD, befriend, engine, pump, settle, start_roomy_relay as start_relay};
use std::path::Path;
use std::time::{Duration, Instant};

use termchat_engine::Engine;

#[tokio::test(flavor = "multi_thread")]
async fn a_laptop_links_to_the_phone_once_both_screens_agree() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-devices-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = vec![engine(&dir, "alice", &url), engine(&dir, "new", &url)];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    let (phone, laptop) = (0, 1);

    let code = e[laptop].link_code().unwrap();
    assert!(code.starts_with("termchat-link:"));
    assert!(e[phone].add_device("termchat:not-a-link").is_err());
    let at_phone = e[phone].add_device(&code).unwrap();
    assert_eq!(e[phone].pending_link(), Some(at_phone));
    // The phone waits until the laptop can show the fingerprint too.
    assert!(e[phone].link_waiting(at_phone));

    // The laptop hears from the phone, and both show the phone's fingerprint.
    // The phone stops waiting only once the laptop's answer is back: one
    // more trip through the relay.
    pump(&mut e, |e| {
        e[laptop].pending_link().is_some() && !e[phone].link_waiting(at_phone)
    })
    .await;
    assert_eq!(e[phone].link_fingerprint(), e[laptop].link_fingerprint());
    // Nothing is linked before both screens are confirmed.
    settle(&mut e, 500).await;
    assert!(e[phone].data.devices.is_none() && e[laptop].data.devices.is_none());

    let at_laptop = e[laptop].pending_link().unwrap();
    e[laptop].confirm_link(at_laptop);
    settle(&mut e, 1000).await;
    assert!(
        e[phone].data.devices.is_none(),
        "the phone has not confirmed"
    );
    e[phone].confirm_link(at_phone);
    pump(&mut e, |e| e[1].data.devices.is_some()).await;

    let list = e[phone].data.devices.clone().unwrap();
    assert_eq!(e[laptop].data.devices.as_ref(), Some(&list));
    assert_eq!(list.identity, e[phone].me());
    assert_eq!(list.devices.len(), 2);
    assert_eq!(list.devices[1].ed25519, e[laptop].me());
    assert!(!e[laptop].is_primary());
    assert_eq!(e[laptop].data.nickname, "alice");
    // A linked device links no one, and asks for no code of its own.
    assert!(e[laptop].link_code().is_err());
    assert!(e[laptop].add_device(&code).is_err());
    // ADR-030: every device on the list proved itself.
    termchat_core::verify_devices(&list).unwrap();

    // A state from before ADR-030: the list's devices carry no proofs. On
    // the next unlock the phone keeps itself, and the laptop must link again.
    let mut old = list.clone();
    old.devices.iter_mut().for_each(|d| d.proof = [0; 64]);
    old.signature = e[phone].core().sign_devices(&old).unwrap();
    e[phone].data.devices = Some(old);
    assert!(e[phone].persist());
    let phone_dir = dir.join("alice");
    e.remove(phone);
    let reopened = match termchat_engine::Engine::unlock(&phone_dir, PASSWORD.as_bytes()).unwrap() {
        termchat_engine::Unlocked::Open(x) => x,
        termchat_engine::Unlocked::Wiped => panic!("wiped"),
    };
    let fresh = reopened.data.devices.clone().unwrap();
    assert_eq!(fresh.devices.len(), 1);
    termchat_core::verify_devices(&fresh).unwrap();
    assert!(reopened.data.contacts.iter().all(|c| !c.own));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_code_the_device_did_not_give_links_nothing() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-devices2-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = vec![engine(&dir, "alice", &url), engine(&dir, "new", &url)];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;

    // A code made, then forgotten: a new one replaces it.
    let old = e[1].link_code().unwrap();
    let _new = e[1].link_code().unwrap();
    e[0].add_device(&old).unwrap();
    settle(&mut e, 2000).await;
    assert_eq!(e[1].pending_link(), None);
    assert!(e[1].data.primary.is_none());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Phone and laptop linked; bob a contact of the phone from before.
async fn linked_with_bob(dir: &Path, url: &str) -> Vec<Box<Engine>> {
    let mut e = vec![
        engine(dir, "alice", url),
        engine(dir, "new", url),
        engine(dir, "bob", url),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    befriend(&mut e, 0, 2).await;
    let code = e[1].link_code().unwrap();
    let at_phone = e[0].add_device(&code).unwrap();
    pump(&mut e, |e| e[1].pending_link().is_some()).await;
    let at_laptop = e[1].pending_link().unwrap();
    e[1].confirm_link(at_laptop);
    e[0].confirm_link(at_phone);
    pump(&mut e, |e| e[1].data.devices.is_some()).await;
    e
}

#[tokio::test(flavor = "multi_thread")]
async fn the_new_device_gets_the_contacts_and_both_know_each_others_queues() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-devices3-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = linked_with_bob(&dir, &url).await;
    let (phone, laptop, bob) = (e[0].me(), e[1].me(), e[2].me());

    pump(&mut e, |e| {
        e[1].index(&bob).is_some_and(|i| {
            let c = &e[1].data.contacts[i];
            c.mine.is_some() && c.siblings.iter().any(|(k, _)| *k == phone)
        })
    })
    .await;
    let i = e[1].index(&bob).unwrap();
    let c = &e[1].data.contacts[i];
    assert!(e[1].name(c).starts_with("bob"), "{}", e[1].name(c));
    assert!(c.theirs.is_some() && !c.own);
    // The phone learns where the laptop reads bob.
    pump(&mut e, |e| {
        let i = e[0].index(&bob).unwrap();
        e[0].data.contacts[i]
            .siblings
            .iter()
            .any(|(k, _)| *k == laptop)
    })
    .await;
    // Bob heard the list from both devices.
    pump(&mut e, |e| {
        let i = e[0].index(&bob).unwrap();
        let j = e[1].index(&bob).unwrap();
        e[0].data.contacts[i].devices_told == 1 && e[1].data.contacts[j].devices_told == 1
    })
    .await;
    std::fs::remove_dir_all(&dir).unwrap();
}

fn has(e: &Engine, contact: &[u8; 32], text: &str, mine: bool) -> bool {
    e.index(contact).is_some_and(|i| {
        e.data.contacts[i]
            .messages
            .iter()
            .any(|m| m.text == text && m.mine == mine)
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_contact_writes_to_both_devices_and_each_device_sees_what_the_other_sent() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-devices4-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = linked_with_bob(&dir, &url).await;
    let (alice, bob) = (e[0].me(), e[2].me());

    // Bob learns the laptop and where it reads him.
    pump(&mut e, |e| {
        let i = e[2].index(&alice).unwrap();
        let c = &e[2].data.contacts[i];
        c.their_devices
            .as_ref()
            .is_some_and(|d| d.devices.len() == 2)
            && c.device_addrs.len() == 1
    })
    .await;

    let i = e[2].index(&alice).unwrap();
    e[2].send(i, "hi alice").unwrap();
    pump(&mut e, |e| {
        has(&e[0], &bob, "hi alice", false) && has(&e[1], &bob, "hi alice", false)
    })
    .await;

    let j = e[1].index(&bob).unwrap();
    e[1].send(j, "from the laptop").unwrap();
    pump(&mut e, |e| {
        has(&e[2], &alice, "from the laptop", false) && has(&e[0], &bob, "from the laptop", true)
    })
    .await;

    // A contact on 0.25 (devices, no receipts) still takes the laptop's texts.
    e[1].data.contacts[j].understands = termchat_core::proto::DEVICES_LEVEL;
    e[1].send(j, "still from the laptop").unwrap();
    pump(&mut e, |e| {
        has(&e[2], &alice, "still from the laptop", false)
    })
    .await;

    let k = e[0].index(&bob).unwrap();
    e[0].send(k, "from the phone").unwrap();
    pump(&mut e, |e| {
        has(&e[2], &alice, "from the phone", false) && has(&e[1], &bob, "from the phone", true)
    })
    .await;

    // An edit made on the laptop reaches bob and the phone.
    let m = e[1].data.contacts[j]
        .messages
        .iter()
        .position(|m| m.text == "from the laptop")
        .unwrap();
    e[1].edit_message(j, m, "from the laptop, fixed").unwrap();
    pump(&mut e, |e| {
        has(&e[2], &alice, "from the laptop, fixed", false)
            && has(&e[0], &bob, "from the laptop, fixed", true)
    })
    .await;
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_device_hears_so_and_contacts_stop_writing_to_it() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-devices5-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = linked_with_bob(&dir, &url).await;
    let (alice, laptop, bob) = (e[0].me(), e[1].me(), e[2].me());
    pump(&mut e, |e| {
        let i = e[2].index(&alice).unwrap();
        e[2].data.contacts[i].device_addrs.len() == 1
    })
    .await;

    assert!(e[1].remove_device(&laptop).is_err(), "only the primary");
    assert!(
        e[0].remove_device(&alice).is_err(),
        "not the primary itself"
    );
    let level = termchat_core::proto::NOTES_LEVEL;
    pump(&mut e, |e| {
        e[0].data
            .contacts
            .iter()
            .any(|c| c.own && c.understands >= level)
    })
    .await;
    assert!(e[0].notes_reach_a_device().is_some());
    e[0].remove_device(&laptop).unwrap();
    // Audit 2026-12-21 X-d046dd9b7f: notes stop going to a removed device.
    assert!(e[0].notes_reach_a_device().is_none());
    pump(&mut e, |e| {
        let i = e[2].index(&alice).unwrap();
        let c = &e[2].data.contacts[i];
        e[1].removed()
            && c.their_devices
                .as_ref()
                .is_some_and(|d| d.devices.len() == 1)
            && c.device_addrs.is_empty()
    })
    .await;

    let j = e[1].index(&bob).unwrap();
    assert!(e[1].send(j, "still here?").is_err());
    let i = e[2].index(&alice).unwrap();
    e[2].send(i, "after").unwrap();
    pump(&mut e, |e| has(&e[0], &bob, "after", false)).await;
    settle(&mut e, 1500).await;
    assert!(
        !has(&e[1], &bob, "after", false),
        "the removed laptop reads nothing new"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn labels_reach_our_devices_and_only_the_primary_sets_them() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-devices6-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = linked_with_bob(&dir, &url).await;
    let laptop = e[1].me();
    assert!(e[1].set_device_label(&laptop, "laptop").is_err());
    assert!(e[0].set_device_label(&laptop, "a\u{1b}[2J").is_err());
    e[0].set_device_label(&laptop, "laptop").unwrap();
    pump(&mut e, |e| {
        e[1].device_rows()
            .iter()
            .any(|(k, l)| *k == laptop && l == "laptop")
    })
    .await;
    e[0].set_device_label(&laptop, " ").unwrap();
    pump(&mut e, |e| {
        e[1].device_rows().iter().all(|(_, l)| l.is_empty())
    })
    .await;
    // Bob never hears a label: it is not in what contacts get.
    let i = e[2].index(&e[0].me()).unwrap();
    assert!(e[2].data.contacts[i].their_devices.is_some());
    assert!(e[2].data.device_labels.is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

fn has_file(e: &Engine, contact: &[u8; 32], name: &str, mine: bool) -> bool {
    e.index(contact).is_some_and(|i| {
        e.data.contacts[i].messages.iter().any(|m| {
            m.mine == mine
                && m.file
                    .as_ref()
                    .is_some_and(|f| f.name == name && f.complete())
        })
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn documents_reach_every_device_and_ours_see_what_we_sent() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-devices7-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = linked_with_bob(&dir, &url).await;
    let (alice, bob) = (e[0].me(), e[2].me());
    pump(&mut e, |e| {
        let i = e[2].index(&alice).unwrap();
        e[2].data.contacts[i].device_addrs.len() == 1
    })
    .await;

    // Two chunks and a bit, to both of alice's devices.
    let i = e[2].index(&alice).unwrap();
    e[2].send_file(i, "notes.txt", vec![7u8; 33_000]).unwrap();
    pump(&mut e, |e| {
        has_file(&e[0], &bob, "notes.txt", false) && has_file(&e[1], &bob, "notes.txt", false)
    })
    .await;

    // From the laptop: bob gets it whole, the phone sees it as sent.
    let j = e[1].index(&bob).unwrap();
    e[1].send_file(j, "plan.pdf", vec![1u8; 20_000]).unwrap();
    pump(&mut e, |e| {
        has_file(&e[2], &alice, "plan.pdf", false) && has_file(&e[0], &bob, "plan.pdf", true)
    })
    .await;
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn linked_devices_meet_each_other_and_see_each_others_copies() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-devices8-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = linked_with_bob(&dir, &url).await;
    e.push(engine(&dir, "tablet", &url));
    pump(&mut e, |e| e[3].data.invite_queue.is_some()).await;
    let code = e[3].link_code().unwrap();
    let at_phone = e[0].add_device(&code).unwrap();
    pump(&mut e, |e| e[3].pending_link().is_some()).await;
    let at_tablet = e[3].pending_link().unwrap();
    e[3].confirm_link(at_tablet);
    e[0].confirm_link(at_phone);
    pump(&mut e, |e| {
        e[3].data
            .devices
            .as_ref()
            .is_some_and(|d| d.devices.len() == 3)
    })
    .await;

    // Laptop and tablet find each other through the phone.
    let (laptop, tablet, bob) = (e[1].me(), e[3].me(), e[2].me());
    pump(&mut e, |e| {
        let met = |x: &Engine, k| {
            x.index(&k)
                .is_some_and(|i| x.data.contacts[i].theirs.is_some())
        };
        met(&e[1], tablet) && met(&e[3], laptop)
    })
    .await;
    // And each learns where the other reads bob.
    pump(&mut e, |e| {
        let knows = |x: &Engine, k| {
            x.index(&bob)
                .is_some_and(|i| x.data.contacts[i].siblings.iter().any(|(s, _)| *s == k))
        };
        knows(&e[1], tablet) && knows(&e[3], laptop)
    })
    .await;
    let j = e[1].index(&bob).unwrap();
    e[1].send(j, "from the laptop, seen on the tablet").unwrap();
    pump(&mut e, |e| {
        has(&e[3], &bob, "from the laptop, seen on the tablet", true)
            && has(&e[0], &bob, "from the laptop, seen on the tablet", true)
    })
    .await;
    // None of our devices shows up as a person: Bob and Notes (ADR-046).
    assert!(
        e.iter()
            .take(2)
            .chain(e.iter().skip(3))
            .all(|x| x.data.people() == 2)
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Bob makes a group and invites alice, who has a phone and a laptop: each
/// device gets a reader; alice accepts on the phone, the laptop follows.
async fn group_with_alice_on_two_devices(e: &mut [Box<Engine>]) -> usize {
    let alice = e[0].me();
    pump(e, |e| {
        let i = e[2].index(&alice).unwrap();
        e[2].data.contacts[i]
            .their_devices
            .as_ref()
            .is_some_and(|d| d.devices.len() == 2)
    })
    .await;
    let g = e[2].create_group("trip").unwrap();
    pump(e, |e| e[2].data.groups[0].reader.is_some()).await;
    let i = e[2].index(&alice).unwrap();
    e[2].invite_to_group(g, i).unwrap();
    pump(e, |e| e[0].data.group_invites.len() == 1).await;
    e[0].accept_group(0).unwrap();
    pump(e, |e| {
        e[1].data.groups.first().is_some_and(|g| g.reader.is_some())
    })
    .await;
    g
}

/// ADR-028, amendment of 2026-12-30.
#[tokio::test(flavor = "multi_thread")]
async fn a_group_looks_the_same_on_both_devices() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-devices-same-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = linked_with_bob(&dir, &url).await;
    let g = group_with_alice_on_two_devices(&mut e).await;
    let (alice, bob) = (e[0].me(), e[2].me());
    e[2].send_group(g, "hello").unwrap();
    pump(&mut e, |e| {
        (0..2).all(|n| in_group(&e[n], "hello", false, Some(bob)))
    })
    .await;
    let row = |e: &Engine, text: &str| {
        let rows = &e.data.groups[0].messages;
        rows.iter().position(|m| m.text == text).unwrap()
    };
    let id = e[0].data.groups[0].messages[row(&e[0], "hello")]
        .id
        .unwrap();
    let seen = |e: &Engine, who| {
        let list: Vec<_> = e.data.groups[0].reactions_to(id).collect();
        match list[..] {
            [(k, r)] if k == who => Some(r),
            [] => None,
            _ => panic!("more than one reaction of ours"),
        }
    };

    // Put on one, taken back on the other.
    let n = row(&e[0], "hello");
    e[0].react_group(0, n, Some(1)).unwrap();
    pump(&mut e, |e| {
        seen(&e[1], e[1].me()) == Some(1) && seen(&e[2], alice) == Some(1)
    })
    .await;
    let n = row(&e[1], "hello");
    e[1].react_group(0, n, None).unwrap();
    pump(&mut e, |e| {
        seen(&e[0], e[0].me()).is_none() && seen(&e[2], alice).is_none()
    })
    .await;
    // Both at once: all three end with the same one.
    let (a, b) = (row(&e[0], "hello"), row(&e[1], "hello"));
    e[0].react_group(0, a, Some(2)).unwrap();
    e[1].react_group(0, b, Some(3)).unwrap();
    pump(&mut e, |e| {
        let last = seen(&e[2], alice);
        last.is_some() && seen(&e[0], e[0].me()) == last && seen(&e[1], e[1].me()) == last
    })
    .await;

    // A document: its line on the other device, never its bytes.
    e[1].send_group_file(0, "plan.txt", vec![7; 40_000])
        .unwrap();
    pump(&mut e, |e| {
        in_group(&e[0], "plan.txt", true, None) && in_group(&e[2], "plan.txt", false, Some(alice))
    })
    .await;
    let m = &e[0].data.groups[0].messages[row(&e[0], "plan.txt")];
    let file = m.file.as_ref().unwrap();
    assert!(file.complete() && file.data.is_none() && !m.unfetched);

    // A message written on one, deleted on the other; bob's stays.
    e[0].send_group(0, "oops").unwrap();
    pump(&mut e, |e| {
        in_group(&e[1], "oops", true, None) && in_group(&e[2], "oops", false, Some(alice))
    })
    .await;
    let n = row(&e[1], "oops");
    e[1].delete_group_message(0, n).unwrap();
    pump(&mut e, |e| {
        (0..3).all(|n| e[n].data.groups[0].messages.iter().any(|m| m.deleted))
    })
    .await;
    assert!((0..3).all(|n| !e[n].data.groups[0].messages[row(&e[n], "hello")].deleted));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn each_device_of_a_member_gets_a_reader_and_the_laptop_follows_the_phone() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-devices9-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = linked_with_bob(&dir, &url).await;
    group_with_alice_on_two_devices(&mut e).await;
    let (alice, laptop) = (e[0].me(), e[1].me());
    assert!(
        e[1].data.group_invites.is_empty(),
        "the laptop took its invite itself"
    );
    // Bob and alice's phone know alice's devices and the laptop's reader.
    pump(&mut e, |e| {
        [&e[0], &e[2]].iter().all(|x| {
            x.data.groups.first().is_some_and(|g| {
                g.member_devices
                    .iter()
                    .any(|(m, _, r)| *m == alice && r.iter().any(|(d, _)| *d == laptop))
            })
        })
    })
    .await;
    std::fs::remove_dir_all(&dir).unwrap();
}

fn in_group(e: &Engine, text: &str, mine: bool, author: Option<[u8; 32]>) -> bool {
    e.data.groups.first().is_some_and(|g| {
        g.messages
            .iter()
            .any(|m| m.text == text && m.mine == mine && m.author == author)
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn every_device_of_a_member_reads_and_writes_in_the_group() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-devices10-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = linked_with_bob(&dir, &url).await;
    let g = group_with_alice_on_two_devices(&mut e).await;
    let (alice, bob) = (e[0].me(), e[2].me());

    e[2].send_group(g, "hi both of you").unwrap();
    pump(&mut e, |e| {
        in_group(&e[0], "hi both of you", false, Some(bob))
            && in_group(&e[1], "hi both of you", false, Some(bob))
    })
    .await;

    e[1].send_group(0, "from alice's laptop").unwrap();
    pump(&mut e, |e| {
        in_group(&e[2], "from alice's laptop", false, Some(alice))
            && in_group(&e[0], "from alice's laptop", true, None)
    })
    .await;

    // A contact's new device is not a restarted conversation.
    let restarted = |x: &Engine| {
        x.data
            .contacts
            .iter()
            .flat_map(|c| &c.messages)
            .any(|m| m.text.contains("restarted"))
    };
    assert!(!e.iter().any(|x| restarted(x)));
    e[0].send_group(0, "and from her phone").unwrap();
    pump(&mut e, |e| {
        in_group(&e[2], "and from her phone", false, Some(alice))
            && in_group(&e[1], "and from her phone", true, None)
    })
    .await;

    // ADR-101 amendment 1: tasks ticked on two devices add up.
    let list = "- [ ] milk\n- [ ] tea";
    e[0].send_group(0, list).unwrap();
    pump(&mut e, |e| in_group(&e[1], list, true, None)).await;
    let last = |e: &Engine| e.data.groups[0].messages.len() - 1;
    let m = last(&e[0]);
    e[0].switch_group_task(0, m, 0, list).unwrap();
    let one = "- [x] milk\n- [ ] tea";
    pump(&mut e, |e| in_group(&e[1], one, true, None)).await;
    let m = last(&e[1]);
    e[1].switch_group_task(0, m, 1, one).unwrap();
    let both = "- [x] milk\n- [x] tea";
    pump(&mut e, |e| {
        in_group(&e[0], both, true, None) && in_group(&e[2], both, false, Some(alice))
    })
    .await;

    let id = e[1]
        .poll(
            0,
            "Which day?",
            vec!["Today".into(), "Tomorrow".into()],
            false,
        )
        .unwrap();
    let row = |e: &Engine| {
        e.data.groups[0]
            .messages
            .iter()
            .position(|m| m.id == Some(id))
    };
    pump(&mut e, |e| {
        e.iter().all(|e| {
            row(e)
                .and_then(|n| e.group_poll(0, n))
                .is_some_and(|p| p.active)
        })
    })
    .await;
    let (phone, laptop, bob) = (
        row(&e[0]).unwrap(),
        row(&e[1]).unwrap(),
        row(&e[2]).unwrap(),
    );
    assert!(e[0].data.groups[0].messages[phone].mine);
    assert!(e[2].close_poll(g, bob).is_err());
    e[0].vote(0, phone, vec![1]).unwrap();
    pump(&mut e, |e| {
        e[1].group_poll(0, laptop).unwrap().options[1].selected
            && e[2].group_poll(g, bob).unwrap().options[1].voters.len() == 1
    })
    .await;
    e[0].close_poll(0, phone).unwrap();
    pump(&mut e, |e| {
        e[1].group_poll(0, laptop).unwrap().closed && e[2].group_poll(g, bob).unwrap().closed
    })
    .await;
    e[1].delete_group_message(0, laptop).unwrap();
    pump(&mut e, |e| {
        e[0].data.groups[0].messages[phone].deleted && e[2].data.groups[g].messages[bob].deleted
    })
    .await;
    assert!(e[0].group_poll(0, phone).is_none() && e[2].group_poll(g, bob).is_none());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Alice's phone links one more device, a tablet, as e[3].
#[allow(clippy::vec_box)] // the engines the other helpers make
async fn link_tablet(e: &mut Vec<Box<Engine>>, dir: &Path, url: &str) {
    e.push(engine(dir, "tablet", url));
    pump(e, |e| e[3].data.invite_queue.is_some()).await;
    let code = e[3].link_code().unwrap();
    let at_phone = e[0].add_device(&code).unwrap();
    pump(e, |e| e[3].pending_link().is_some()).await;
    let at_tablet = e[3].pending_link().unwrap();
    e[3].confirm_link(at_tablet);
    e[0].confirm_link(at_phone);
    pump(e, |e| {
        e[3].data
            .devices
            .as_ref()
            .is_some_and(|d| d.devices.len() == 3)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_linked_later_joins_and_a_removed_one_reads_no_more() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-devices11-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = linked_with_bob(&dir, &url).await;
    let g = group_with_alice_on_two_devices(&mut e).await;
    let (alice, bob, laptop) = (e[0].me(), e[2].me(), e[1].me());
    link_tablet(&mut e, &dir, &url).await;

    // The tablet joins by itself: alice is in the group already.
    pump(&mut e, |e| {
        e[3].data.groups.first().is_some_and(|g| g.reader.is_some())
    })
    .await;
    e[2].send_group(g, "welcome, tablet").unwrap();
    pump(&mut e, |e| {
        (0..4)
            .filter(|&n| n != 2)
            .all(|n| in_group(&e[n], "welcome, tablet", false, Some(bob)))
    })
    .await;
    e[3].send_group(0, "from the tablet").unwrap();
    pump(&mut e, |e| {
        in_group(&e[2], "from the tablet", false, Some(alice))
            && in_group(&e[1], "from the tablet", true, None)
    })
    .await;
    assert!(
        e[1].take_group_texts(0, usize::MAX)
            .unwrap()
            .0
            .iter()
            .all(|m| m.text != "from the tablet")
    );

    // The laptop is removed: the group moves without it.
    let gid = e[1].data.groups[0].id;
    e[1].connect_now().unwrap();
    let pending = e[1].send_group_text(0, "pending at revocation").unwrap();
    e[0].remove_device(&laptop).unwrap();
    pump(&mut e, |e| {
        e[2].data.groups[0].moving.is_none()
            && e[2].data.groups[0]
                .member_devices
                .iter()
                .all(|(_, l, _)| l.devices.iter().all(|d| d.ed25519 != laptop))
            && e[1].data.groups[0].left
    })
    .await;
    assert!(!e[1].group_access(0));
    assert!(e[1].group_text_accepted(&gid, pending).is_err());
    assert!(e[1].take_group_texts(0, usize::MAX).is_err());
    e[2].send_group(g, "after the laptop went").unwrap();
    pump(&mut e, |e| {
        in_group(&e[0], "after the laptop went", false, Some(bob))
            && in_group(&e[3], "after the laptop went", false, Some(bob))
    })
    .await;
    assert!(!in_group(&e[1], "after the laptop went", false, Some(bob)));

    // Bob removes alice: her devices leave too.
    e[2].remove_from_group(g, &alice).unwrap();
    pump(&mut e, |e| {
        e[0].data.groups[0].left && e[3].data.groups[0].left
    })
    .await;
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_admins_own_linked_device_joins_its_groups() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-devices12-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = linked_with_bob(&dir, &url).await;
    let (alice, bob) = (e[0].me(), e[2].me());
    pump(&mut e, |e| {
        let i = e[2].index(&alice).unwrap();
        e[2].data.contacts[i].understands >= 3
            && e[0]
                .index(&bob)
                .is_some_and(|j| e[0].data.contacts[j].understands >= 3)
    })
    .await;

    // Alice makes a group on her phone; the laptop joins without asking.
    let g = e[0].create_group("ours").unwrap();
    pump(&mut e, |e| {
        e[1].data.groups.first().is_some_and(|g| g.reader.is_some())
    })
    .await;
    assert!(e[1].data.group_invites.is_empty());
    // Our own devices are no one to invite: they joined by themselves.
    let laptop = e[1].me();
    let own = e[0].index(&laptop).unwrap();
    assert!(!e[0].invitable(g).contains(&own));
    assert!(e[0].invite_to_group(g, own).is_err());
    let i = e[0].index(&bob).unwrap();
    assert!(e[0].invitable(g).contains(&i));
    e[0].invite_to_group(g, i).unwrap();
    pump(&mut e, |e| e[2].data.group_invites.len() == 1).await;
    e[2].accept_group(0).unwrap();
    pump(&mut e, |e| e[1].data.groups[0].members().len() == 2).await;

    e[1].send_group(0, "from the admin's laptop").unwrap();
    pump(&mut e, |e| {
        in_group(&e[2], "from the admin's laptop", false, Some(alice))
            && in_group(&e[0], "from the admin's laptop", true, None)
    })
    .await;
    e[2].send_group(0, "bob to both").unwrap();
    pump(&mut e, |e| {
        in_group(&e[0], "bob to both", false, Some(bob))
            && in_group(&e[1], "bob to both", false, Some(bob))
    })
    .await;
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Contacts made on the phone after the laptop was linked, either way round,
/// reach the laptop too, and their messages with them.
#[tokio::test(flavor = "multi_thread")]
async fn a_contact_made_after_linking_reaches_the_linked_device() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-devices-late-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = vec![
        engine(&dir, "alice", &url),
        engine(&dir, "new", &url),
        engine(&dir, "bob", &url),
        engine(&dir, "carol", &url),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    let code = e[1].link_code().unwrap();
    let at_phone = e[0].add_device(&code).unwrap();
    pump(&mut e, |e| e[1].pending_link().is_some()).await;
    let at_laptop = e[1].pending_link().unwrap();
    e[1].confirm_link(at_laptop);
    e[0].confirm_link(at_phone);
    pump(&mut e, |e| e[1].data.devices.is_some()).await;

    // Bob asks the phone; the phone asks carol.
    befriend(&mut e, 2, 0).await;
    befriend(&mut e, 0, 3).await;
    let (alice, laptop) = (e[0].me(), e[1].me());
    for (who, text) in [(2, "hello"), (3, "hi")] {
        let them = e[who].me();
        // The laptop has them, and they have the laptop's address.
        pump(&mut e, |e| {
            let i = e[who].index(&alice).unwrap();
            e[1].index(&them).is_some()
                && e[who].data.contacts[i]
                    .device_addrs
                    .iter()
                    .any(|(k, _)| *k == laptop)
        })
        .await;
        let i = e[who].index(&alice).unwrap();
        e[who].send(i, text).unwrap();
        pump(&mut e, |e| has(&e[1], &them, text, false)).await;
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// ADR-028, amendment of 2026-11-26: a laptop behind on a contact's level
/// catches up once the phone, updated, connects.
#[tokio::test(flavor = "multi_thread")]
async fn a_laptop_behind_on_a_level_catches_up_after_the_update() {
    use termchat_core::proto::{DEVICES_LEVEL, UNDERSTANDS};
    use termchat_engine::Event;
    use termchat_engine::engine::Link;

    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-devices-level-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = linked_with_bob(&dir, &url).await;
    let bob = e[2].me();
    pump(&mut e, |e| e[1].index(&bob).is_some()).await;
    settle(&mut e, 3000).await;
    let j = e[1].index(&bob).unwrap();
    // The laptop stuck on an old level; the phone's data as just updated.
    e[1].data.contacts[j].understands = DEVICES_LEVEL - 1;
    assert!(e[1].send(j, "too early").is_err());
    let i = e[0].index(&bob).unwrap();
    e[0].data.contacts[i].handed = false;
    let link = Link {
        who: bob,
        relay: url.clone(),
    };
    e[0].on_relay((link, Event::Connected));
    pump(&mut e, |e| e[1].data.contacts[j].understands == UNDERSTANDS).await;
    e[1].send(j, "from the laptop").unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

/// ADR-030, section 4 (review 2026-11c, finding 4): a copy from our own device
/// is filed only under the chat it names, and only if it came in that chat's
/// queue; a bare one, as a relay could move it, is not filed at all.
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_lands_only_in_the_chat_it_names() {
    use termchat_core::proto::{Body, ServerFrame};
    use termchat_engine::Event;
    use termchat_engine::engine::Link;

    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-devices-copy-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = linked_with_bob(&dir, &url).await;
    let (laptop, bob) = (e[1].me(), e[2].me());
    pump(&mut e, |e| {
        e[1].index(&bob)
            .is_some_and(|i| e[1].data.contacts[i].mine.is_some())
            && e[0].core().has_session(&laptop)
    })
    .await;
    let i = e[1].index(&bob).unwrap();
    let recv_id = e[1].data.contacts[i].mine.as_ref().unwrap().recv_id;
    let text = |t: &str| Body::Text {
        sent_at: 0,
        expires_in: None,
        text: t.into(),
    };
    let bodies = [
        text("bare"),
        Body::Copy {
            contact: [9; 32],
            body: Box::new(text("for someone else")),
        },
        Body::Copy {
            contact: bob,
            body: Box::new(text("for bob")),
        },
    ];
    for body in bodies {
        let envelope = e[0].core().encrypt(&laptop, body).unwrap();
        let link = Link {
            who: bob,
            relay: url.clone(),
        };
        let frame = ServerFrame::Deliver {
            recv_id,
            relay_id: u64::MAX,
            envelope,
        };
        e[1].on_relay((link, Event::Frame(frame)));
    }
    assert!(has(&e[1], &bob, "for bob", true));
    assert!(!has(&e[1], &bob, "bare", true) && !has(&e[1], &bob, "bare", false));
    assert!(!has(&e[1], &bob, "for someone else", true));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A group keeps to main devices while a member cannot read device lists;
/// once that member's app says it can, the admin's device linked later joins.
#[tokio::test(flavor = "multi_thread")]
async fn the_admins_device_joins_once_the_last_old_member_updates() {
    use termchat_core::proto::{Body, DEVICES_LEVEL, ServerFrame};
    use termchat_engine::Event;
    use termchat_engine::engine::Link;

    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-devices-old-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = vec![
        engine(&dir, "alice", &url),
        engine(&dir, "new", &url),
        engine(&dir, "bob", &url),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    befriend(&mut e, 0, 2).await;
    let (alice, bob) = (e[0].me(), e[2].me());
    let b = e[0].index(&bob).unwrap();
    // The group first, with Bob in it.
    let g = e[0].create_group("ours").unwrap();
    pump(&mut e, |e| e[0].data.groups[0].reader.is_some()).await;
    e[0].invite_to_group(g, b).unwrap();
    pump(&mut e, |e| e[2].data.group_invites.len() == 1).await;
    e[2].accept_group(0).unwrap();
    pump(&mut e, |e| e[0].data.groups[0].members().len() == 2).await;
    // Bob's app as if it were older; then the laptop is linked.
    e[0].data.contacts[b].understands = DEVICES_LEVEL - 1;
    let code = e[1].link_code().unwrap();
    let at_phone = e[0].add_device(&code).unwrap();
    pump(&mut e, |e| e[1].pending_link().is_some()).await;
    let at_laptop = e[1].pending_link().unwrap();
    e[1].confirm_link(at_laptop);
    e[0].confirm_link(at_phone);
    pump(&mut e, |e| e[1].data.devices.is_some()).await;
    settle(&mut e, 2000).await;
    assert!(
        e[1].data
            .groups
            .iter()
            .all(|g| g.reader.is_none() || g.left),
        "kept to main devices"
    );

    // Bob's app says it reads device lists.
    let envelope = e[2]
        .core()
        .encrypt(
            &alice,
            Body::Understands {
                level: DEVICES_LEVEL,
            },
        )
        .unwrap();
    let recv_id = e[0].data.contacts[b].mine.as_ref().unwrap().recv_id;
    let frame = ServerFrame::Deliver {
        recv_id,
        relay_id: u64::MAX,
        envelope,
    };
    let link = Link {
        who: bob,
        relay: url.clone(),
    };
    e[0].on_relay((link, Event::Frame(frame)));
    pump(&mut e, |e| {
        e[1].data
            .groups
            .first()
            .is_some_and(|g| g.reader.is_some() && !g.left)
    })
    .await;
    // The laptop, which heard bob's old level when it was linked, may write.
    let j = e[1].index(&bob).unwrap();
    pump(&mut e, |e| {
        e[1].data.contacts[j].understands >= DEVICES_LEVEL
    })
    .await;
    e[1].send(j, "from the laptop").unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The Notes chat's texts, as each device shows them.
fn notes(e: &Engine) -> Vec<String> {
    let i = e.notes().unwrap();
    e.data.contacts[i]
        .messages
        .iter()
        .map(|m| m.text.clone())
        .collect()
}

/// ADR-046: notes reach our other device both ways, edits and deletes too,
/// and never a contact.
#[tokio::test(flavor = "multi_thread")]
async fn notes_go_to_our_other_device_and_nowhere_else() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-notes-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = linked_with_bob(&dir, &url).await;
    let level = termchat_core::proto::NOTES_LEVEL;
    pump(&mut e, |e| {
        e[..2].iter().all(|x| {
            x.data
                .contacts
                .iter()
                .filter(|c| c.own)
                .all(|c| c.understands >= level)
                && x.data.contacts.iter().any(|c| c.own)
        })
    })
    .await;

    let (phone, laptop) = (e[0].notes().unwrap(), e[1].notes().unwrap());
    assert!(e[0].send_file(phone, "a.txt", vec![1]).is_err());
    e[0].send(phone, "buy milk").unwrap();
    pump(&mut e, |e| notes(&e[1]) == ["buy milk"]).await;
    e[1].send(laptop, "call mum").unwrap();
    pump(&mut e, |e| notes(&e[0]) == ["buy milk", "call mum"]).await;

    let m = e[1].data.contacts[laptop]
        .messages
        .iter()
        .position(|m| m.text == "buy milk")
        .unwrap();
    e[1].edit_message(laptop, m, "buy oat milk").unwrap();
    pump(&mut e, |e| notes(&e[0]) == ["buy oat milk", "call mum"]).await;
    let m = e[0].data.contacts[phone]
        .messages
        .iter()
        .position(|m| m.text == "call mum")
        .unwrap();
    e[0].delete_message(phone, m).unwrap();
    pump(&mut e, |e| {
        notes(&e[1]).get(1).is_some_and(String::is_empty)
    })
    .await;

    // ADR-046 amendment 1: a star follows the note to the other device.
    e[0].send(phone, "read later #reading").unwrap();
    pump(&mut e, |e| {
        notes(&e[1]).iter().any(|t| t == "read later #reading")
    })
    .await;
    let m = e[0].data.contacts[phone]
        .messages
        .iter()
        .position(|m| m.text == "read later #reading")
        .unwrap();
    e[0].toggle_star(m).unwrap();
    pump(&mut e, |e| {
        let i = e[1].notes().unwrap();
        e[1].data.contacts[i]
            .messages
            .iter()
            .any(|m| m.text == "read later #reading" && m.my_reaction.is_some())
    })
    .await;
    assert_eq!(e[1].note_tags(), [("reading".to_string(), 1)]);

    // ADR-101: a switched task reaches the other device; a note that changed
    // since it was shown stays as it is.
    let list = "- [ ] milk\n- [ ] tea";
    e[0].send(phone, list).unwrap();
    pump(&mut e, |e| notes(&e[1]).iter().any(|t| t == list)).await;
    let m = e[1].data.contacts[laptop].messages.len() - 1;
    e[1].switch_task(laptop, m, 1, list).unwrap();
    pump(&mut e, |e| {
        notes(&e[0]).iter().any(|t| t == "- [ ] milk\n- [x] tea")
    })
    .await;
    assert!(e[1].switch_task(laptop, m, 0, list).is_err());
    assert!(
        e[1].switch_task(laptop, m, 2, "- [ ] milk\n- [x] tea")
            .is_err()
    );
    let other = e[1].data.contacts.iter().position(|c| !c.notes).unwrap();
    assert!(e[1].switch_task(other, 0, 0, "").is_err());
    assert_eq!(
        e[1].data.contacts[laptop].messages[m].text,
        "- [ ] milk\n- [x] tea"
    );

    // ADR-046 amendment 2: a note written while the laptop did not read
    // notes yet, and its star, reach it once it says it does.
    let laptop_device = e[0].data.contacts.iter().position(|c| c.own).unwrap();
    e[0].data.contacts[laptop_device].understands = 0;
    e[0].send(phone, "missed #later").unwrap();
    let m = e[0].data.contacts[phone].messages.len() - 1;
    e[0].toggle_star(m).unwrap();
    e[0].tick();
    assert!(!notes(&e[1]).iter().any(|t| t == "missed #later"));
    let phone_device = e[1].data.contacts.iter().position(|c| c.own).unwrap();
    e[1].data.contacts[phone_device].told = 0;
    // As after an update: the laptop starts again and says its level.
    assert!(e[1].persist());
    e[1] = match termchat_engine::Engine::unlock(&dir.join("new"), PASSWORD.as_bytes()).unwrap() {
        termchat_engine::Unlocked::Open(x) => x,
        termchat_engine::Unlocked::Wiped => panic!("wiped"),
    };
    pump(&mut e, |e| {
        let i = e[1].notes().unwrap();
        e[1].data.contacts[i]
            .messages
            .iter()
            .any(|m| m.text == "missed #later" && m.my_reaction.is_some())
    })
    .await;

    // Bob, a contact, has seen none of it.
    let alice = e[0].me();
    let i = e[2].index(&alice).unwrap();
    assert!(
        e[2].data.contacts[i]
            .messages
            .iter()
            .all(|m| !m.text.contains("milk") && !m.text.contains("mum"))
    );
    assert!(
        e[2].notes()
            .is_some_and(|n| e[2].data.contacts[n].messages.is_empty())
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// ADR-045 amendment 1: introductions (and documents on request, ADR-043)
/// come from a contact's primary device only; the same from a linked one is
/// dropped.
#[tokio::test(flavor = "multi_thread")]
async fn introductions_come_from_a_contacts_primary_device_only() {
    use termchat_core::proto::{Body, ServerFrame};
    use termchat_engine::Event;
    use termchat_engine::engine::Link;

    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-devices-intro-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = linked_with_bob(&dir, &url).await;
    let (alice, laptop, bob) = (e[0].me(), e[1].me(), e[2].me());
    pump(&mut e, |e| {
        e[2].index(&alice).is_some_and(|i| {
            e[2].data.contacts[i]
                .their_devices
                .as_ref()
                .is_some_and(|l| l.devices.iter().any(|d| d.ed25519 == laptop))
        }) && e[1].core().has_session(&bob)
    })
    .await;
    let a = e[2].index(&alice).unwrap();
    let recv_id = e[2].data.contacts[a].mine.as_ref().unwrap().recv_id;
    for (from, intro) in [(1, 1), (0, 2)] {
        let ask = Body::IntroAsk {
            intro,
            nickname: "carol".into(),
            key: [9; 32],
        };
        let envelope = e[from].core().encrypt(&bob, ask).unwrap();
        let frame = ServerFrame::Deliver {
            recv_id,
            relay_id: u64::MAX,
            envelope,
        };
        let link = Link {
            who: alice,
            relay: url.clone(),
        };
        e[2].on_relay((link, Event::Frame(frame)));
    }
    let ids: Vec<u64> = e[2].data.intros.iter().map(|x| x.id).collect();
    assert_eq!(ids, [2], "only the primary's introduction waits");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// ADR-097: what a contact has read is their primary device's word; a linked
/// one's would drop messages the primary never got.
#[tokio::test(flavor = "multi_thread")]
async fn what_was_read_is_the_primary_devices_word() {
    use termchat_core::proto::{Body, CARRY_LEVEL, NearHave, ServerFrame};
    use termchat_engine::Event;
    use termchat_engine::engine::Link;

    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-devices-carry-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = linked_with_bob(&dir, &url).await;
    let (alice, laptop, bob) = (e[0].me(), e[1].me(), e[2].me());
    e[2].set_carry(true);
    pump(&mut e, |e| {
        e[2].index(&alice).is_some_and(|i| {
            let c = &e[2].data.contacts[i];
            c.understands >= CARRY_LEVEL
                && (c.their_devices.as_ref())
                    .is_some_and(|l| l.devices.iter().any(|d| d.ed25519 == laptop))
        }) && e[1].core().has_session(&bob)
    })
    .await;
    let a = e[2].index(&alice).unwrap();
    e[2].send(a, "kept").unwrap();
    let kept = |x: &Engine| {
        let all = x.data.contacts[a].near.kept.iter();
        all.filter_map(|k| k.seq).collect::<Vec<_>>()
    };
    let (session, last) = *kept(&e[2]).last().unwrap();
    let recv_id = e[2].data.contacts[a].mine.as_ref().unwrap().recv_id;
    for (from, left) in [(1, true), (0, false)] {
        let have = vec![NearHave {
            session,
            last,
            settled: 0,
            missing: Vec::new(),
        }];
        let envelope = (e[from].core().encrypt(&bob, Body::Carry { have })).unwrap();
        let frame = ServerFrame::Deliver {
            recv_id,
            relay_id: u64::MAX - from as u64,
            envelope,
        };
        let link = Link {
            who: alice,
            relay: url.clone(),
        };
        e[2].on_relay((link, Event::Frame(frame)));
        let still = kept(&e[2]).contains(&(session, last));
        assert_eq!(still, left, "from device {from}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// ADR-049: a new note from our other device reaches the daemon's observer
/// as from Notes; an edit does not, and a contact's text stays theirs.
#[tokio::test(flavor = "multi_thread")]
async fn a_note_from_our_device_is_observed_as_from_notes() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-notes-ask-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = linked_with_bob(&dir, &url).await;
    let level = termchat_core::proto::NOTES_LEVEL;
    pump(&mut e, |e| {
        e[0].data
            .contacts
            .iter()
            .any(|c| c.own && c.understands >= level)
    })
    .await;
    assert!(e[0].notes_reach_a_device().is_some());
    assert!(e[2].notes_reach_a_device().is_none());

    let mut seen: Vec<(bool, String)> = Vec::new();

    let laptop = e[1].notes().unwrap();
    e[1].send(laptop, "yes 0123456789abcdef").unwrap();
    observe(&mut e, &mut seen, |s| !s.is_empty(), 0).await;
    assert_eq!(seen, [(true, "yes 0123456789abcdef".to_string())]);

    // An edit of that note, then a contact's text: neither is from Notes.
    e[1].edit_message(laptop, 0, "no 0123456789abcdef").unwrap();
    let alice = e[2].find("alice").unwrap();
    e[2].send(alice, "yes 0123456789abcdef").unwrap();
    observe(&mut e, &mut seen, |s| s.len() >= 2, 500).await;
    assert_eq!(seen[1], (false, "yes 0123456789abcdef".to_string()));
    assert_eq!(seen.len(), 2, "{seen:?}");
}

/// Pumps like `pump`, with `e[0]` telling what it observes into `seen`;
/// then `linger` ms more, to catch what should not come.
async fn observe(
    e: &mut [Box<Engine>],
    seen: &mut Vec<(bool, String)>,
    until: impl Fn(&[(bool, String)]) -> bool,
    linger: u64,
) {
    use termchat_engine::engine::NOTES_KEY;
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut stop: Option<Instant> = None;
    while stop.is_none_or(|t| Instant::now() < t) {
        assert!(Instant::now() < deadline, "timed out with {seen:?}");
        if stop.is_none() && until(seen) {
            stop = Some(Instant::now() + Duration::from_millis(linger));
        }
        for (n, x) in e.iter_mut().enumerate() {
            while let Ok(ev) = x.events.try_recv() {
                if n == 0 {
                    x.on_relay_observing_direct_text(ev, &mut |key, text| {
                        seen.push((key == NOTES_KEY, text.to_string()));
                    });
                } else {
                    x.on_relay(ev);
                }
            }
            x.tick();
            x.happened.clear();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// ADR-051: a secret goes to the contact's primary device alone: no copy to
/// our laptop, and on the phone that sent it only a line stays.
#[tokio::test(flavor = "multi_thread")]
async fn a_secret_reaches_the_contact_alone_and_leaves_a_line_here() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-secret-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = linked_with_bob(&dir, &url).await;
    let bob = e[2].me();
    let alice = e[0].me();
    let i = e[0].index(&bob).unwrap();
    // The phone knows where the laptop reads its copies of this chat.
    pump(&mut e, |e| {
        e[1].index(&bob).is_some() && !e[0].data.contacts[i].siblings.is_empty()
    })
    .await;
    // A plain message first, which the laptop does get a copy of.
    e[0].send(i, "before").unwrap();
    pump(&mut e, |e| has(&e[1], &bob, "before", true)).await;
    e[0].send_secret(i, "0123456789abcdef", "hunter2 ё")
        .unwrap();
    assert!(
        e[0].send_secret(i, "0123456789abcdef", "two\nlines")
            .is_err()
    );
    let secret = "secret 0123456789abcdef hunter2 ё";
    pump(&mut e, |e| {
        has(&e[2], &alice, "secret received", false) && has(&e[0], &bob, "secret sent", true)
    })
    .await;
    // ADR-051 amendment 1: the receiving engine keeps no value either.
    let got = e[2].data.contacts[e[2].index(&alice).unwrap()]
        .messages
        .iter()
        .find(|m| m.text == "secret received")
        .unwrap();
    assert!(
        got.expires_at.is_some(),
        "gone from the contact in a minute"
    );
    e[0].send(i, "after").unwrap();
    pump(&mut e, |e| has(&e[1], &bob, "after", true)).await;
    let laptop = &e[1].data.contacts[e[1].index(&bob).unwrap()].messages;
    assert!(laptop.iter().all(|m| !m.text.contains("hunter2")));
    assert!(!has(&e[0], &bob, secret, true));
    let _ = std::fs::remove_dir_all(&dir);
}

/// One device refused a reader is all of them refused: the reader made for
/// the phone goes, and neither device gets an invite (2026-11-30).
#[tokio::test(flavor = "multi_thread")]
async fn a_reader_refused_for_one_device_refuses_them_all() {
    use termchat_engine::Event;
    use termchat_engine::engine::Link;
    use termchat_proto::{ErrorCode, ServerFrame};
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-devices-refused-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = linked_with_bob(&dir, &url).await;
    let (alice, laptop) = (e[0].me(), e[1].me());
    pump(&mut e, |e| {
        let i = e[2].index(&alice).unwrap();
        e[2].data.contacts[i]
            .their_devices
            .as_ref()
            .is_some_and(|d| d.devices.len() == 2)
    })
    .await;
    let g = e[2].create_group("trip").unwrap();
    pump(&mut e, |e| e[2].data.groups[0].reader.is_some()).await;
    let i = e[2].index(&alice).unwrap();
    e[2].invite_to_group(g, i).unwrap();
    assert_eq!(e[2].data.groups[g].asking, [alice, laptop]);

    // The relay's answers, before its real ones: the phone gets a reader,
    // the laptop is refused. The real answers then find nobody waiting.
    let gid = e[2].data.groups[g].id;
    let mut who = [0xff; 32];
    who[..16].copy_from_slice(&gid);
    let link = || Link {
        who,
        relay: url.clone(),
    };
    let group_id = e[2].data.groups[g].admin.unwrap().0;
    let added = ServerFrame::ReaderAdded {
        group_id,
        recv_id: [7; 16],
        send_id: [8; 16],
        token: [9; 32],
    };
    e[2].on_relay((link(), Event::Frame(added)));
    assert_eq!(
        e[2].data.groups[g].held,
        [alice],
        "the phone's invite waits"
    );
    let refused = ServerFrame::Error {
        client_id: None,
        code: ErrorCode::QueueFull,
    };
    e[2].on_relay((link(), Event::Frame(refused)));
    let group = &e[2].data.groups[g];
    assert!(group.asking.is_empty() && group.held.is_empty() && group.refused.is_empty());
    assert!(
        !group
            .invited
            .iter()
            .any(|(k, _)| *k == alice || *k == laptop)
    );
    assert!(
        !group
            .readers
            .iter()
            .any(|(k, _)| *k == alice || *k == laptop)
    );

    settle(&mut e, 2000).await;
    assert!(e[0].data.group_invites.is_empty() && e[1].data.group_invites.is_empty());
    assert_eq!(e[2].invite_to_group(g, i), Ok(()), "can be asked again");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// ADR-074, test 4: the confirmed channel register reaches a member's linked
/// device through the contact's device channel, byte-for-byte and once.
#[tokio::test(flavor = "multi_thread")]
async fn channel_copy_reaches_a_members_linked_device() {
    let url = start_relay().await;
    let dir =
        std::env::temp_dir().join(format!("termchat-devices-channels-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = linked_with_bob(&dir, &url).await;
    let (alice, laptop) = (e[0].me(), e[1].me());
    pump(&mut e, |e| {
        let i = e[2].index(&alice).unwrap();
        e[2].data.contacts[i]
            .their_devices
            .as_ref()
            .is_some_and(|d| d.devices.len() == 2)
    })
    .await;
    let i = e[2].index(&alice).unwrap();
    e[2].data.contacts[i].understands = termchat_core::proto::GROUP_CHANNELS_LEVEL;

    let g = e[2].create_group("trip").unwrap();
    pump(&mut e, |e| e[2].data.groups[0].reader.is_some()).await;
    let dev = termchat_core::proto::Channel {
        admins_only: false,
        id: [1; 16],
        name: "dev".into(),
    };
    e[2].set_group_channels(g, vec![dev]).unwrap();
    pump(&mut e, |e| e[2].data.groups[0].channels_heard.is_some()).await;
    let heard = e[2].data.groups[0].channels_heard.clone().unwrap();

    let i = e[2].index(&alice).unwrap();
    e[2].invite_to_group(g, i).unwrap();
    pump(&mut e, |e| e[0].data.group_invites.len() == 1).await;
    e[0].accept_group(0).unwrap();
    pump(&mut e, |e| {
        e[1].data
            .groups
            .first()
            .and_then(|g| g.channels.as_ref())
            .is_some_and(|w| !w.broadcast)
    })
    .await;

    let copied = e[1].data.groups[0].channels.as_ref().unwrap();
    assert_eq!(copied.seq, heard.seq);
    assert_eq!(copied.device, heard.device);
    assert_eq!(copied.channels, heard.channels);
    assert!(e[1].data.groups[0].channels_heard.is_none());
    assert!(
        e[1].group_modlog(0)
            .iter()
            .all(|r| !r.action.contains("channel"))
    );
    assert_eq!(
        e[2].data.groups[0]
            .channels_sent
            .iter()
            .filter(|k| **k == laptop)
            .count(),
        1
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The main admin's channels reach the admin's own other device: those made
/// before it was linked and those made after, from either device.
#[tokio::test(flavor = "multi_thread")]
async fn channels_reach_the_admins_own_linked_device() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!(
        "termchat-devices-own-channels-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let names = |e: &Engine| -> Vec<String> {
        e.data
            .groups
            .first()
            .and_then(|g| g.channels.as_ref())
            .map(|w| w.channels.iter().map(|c| c.name.clone()).collect())
            .unwrap_or_default()
    };
    let channel = |n: u8, name: &str| termchat_core::proto::Channel {
        admins_only: false,
        id: [n; 16],
        name: name.into(),
    };
    let mut e = vec![engine(&dir, "alice", &url), engine(&dir, "new", &url)];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;

    // The phone has a group with a channel before the laptop is linked.
    let g = e[0].create_group("ours").unwrap();
    pump(&mut e, |e| e[0].data.groups[0].reader.is_some()).await;
    e[0].set_group_channels(g, vec![channel(1, "dev")]).unwrap();
    pump(&mut e, |e| e[0].data.groups[0].channels_heard.is_some()).await;
    let code = e[1].link_code().unwrap();
    let at_phone = e[0].add_device(&code).unwrap();
    pump(&mut e, |e| e[1].pending_link().is_some()).await;
    let at_laptop = e[1].pending_link().unwrap();
    e[1].confirm_link(at_laptop);
    e[0].confirm_link(at_phone);
    pump(&mut e, |e| names(&e[1]) == ["dev"]).await;

    // Made on the phone after, and then on the laptop.
    e[0].set_group_channels(g, vec![channel(1, "dev"), channel(2, "weekend")])
        .unwrap();
    pump(&mut e, |e| names(&e[1]) == ["dev", "weekend"]).await;
    e[1].set_group_channels(0, vec![channel(2, "weekend")])
        .unwrap();
    pump(&mut e, |e| names(&e[0]) == ["weekend"]).await;
    std::fs::remove_dir_all(&dir).unwrap();
}

/// ADR-077: a secret shown once reaches the contact as a line, opens once,
/// and leaves no text with us, on our laptop or after it is opened.
#[tokio::test(flavor = "multi_thread")]
async fn a_secret_shown_once_opens_once_and_leaves_lines() {
    use termchat_engine::data::Once;
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-once-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = linked_with_bob(&dir, &url).await;
    let bob = e[2].me();
    let alice = e[0].me();
    let i = e[0].index(&bob).unwrap();
    pump(&mut e, |e| {
        e[1].index(&bob).is_some()
            && !e[0].data.contacts[i].siblings.is_empty()
            && e[0].data.contacts[i].understands >= termchat_proto::ONCE_LEVEL
    })
    .await;
    assert!(e[0].send_once(i, "").is_err());
    assert!(e[0].send_once(i, &"x".repeat(1025)).is_err());
    e[0].send_once(i, "wifi: hunter2 ё").unwrap();
    pump(&mut e, |e| {
        has(&e[2], &alice, "Secret", false) && has(&e[0], &bob, "Secret sent", true)
    })
    .await;
    let mine = e[0].data.contacts[i].messages.last().unwrap();
    assert!(matches!(mine.once, Some(Once::Gone)));
    e[0].send(i, "after").unwrap();
    pump(&mut e, |e| has(&e[1], &bob, "after", true)).await;
    let laptop = &e[1].data.contacts[e[1].index(&bob).unwrap()].messages;
    assert!(
        laptop
            .iter()
            .all(|m| m.once.is_none() && m.text != "Secret sent")
    );

    let j = e[2].index(&alice).unwrap();
    let m = e[2].data.contacts[j]
        .messages
        .iter()
        .position(|m| m.once.is_some())
        .unwrap();
    let row = &e[2].data.contacts[j].messages[m];
    assert!(
        row.expires_at.is_some(),
        "an unopened secret goes in a week"
    );
    assert!(!row.unfetched, "`termchat recv` gets no line for a secret");
    assert!(row.forwardable().is_none());
    assert!(e[2].reply(j, m, "thanks").is_err());
    assert!(e[2].react(j, m, Some(0)).is_err());
    assert_eq!(e[2].open_once(j, m).unwrap().as_str(), "wifi: hunter2 ё");
    assert!(e[2].open_once(j, m).is_err());
    assert_eq!(e[2].data.contacts[j].messages[m].text, "Secret opened");
    // An app before ADR-077 never gets one, not even as plain text.
    e[0].data.contacts[i].understands = termchat_proto::ONCE_LEVEL - 1;
    assert!(e[0].send_once(i, "no").is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Alice makes a group on her phone and invites bob; her laptop follows.
async fn alice_admin_on_two_devices(e: &mut [Box<Engine>]) -> usize {
    let bob = e[2].me();
    let g = e[0].create_group("crew").unwrap();
    pump(e, |e| e[0].data.groups[0].reader.is_some()).await;
    let i = e[0].index(&bob).unwrap();
    e[0].invite_to_group(g, i).unwrap();
    pump(e, |e| e[2].data.group_invites.len() == 1).await;
    e[2].accept_group(0).unwrap();
    pump(e, |e| {
        e[1].data.groups.first().is_some_and(|g| g.reader.is_some())
            && e[2].data.groups.first().is_some_and(|g| g.reader.is_some())
    })
    .await;
    g
}

fn channel_names(e: &Engine) -> Vec<String> {
    e.group_channel_infos(0)
        .unwrap_or_default()
        .into_iter()
        .map(|c| c.name)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_announcement_channel_from_the_laptop_reaches_the_phone() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-devices-ann-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = linked_with_bob(&dir, &url).await;
    alice_admin_on_two_devices(&mut e).await;
    let has = |x: &Engine, n: &str| channel_names(x).iter().any(|c| c == n);

    let alice = e[0].me();
    pump(&mut e, |e| {
        e[1].data.groups[0]
            .messages
            .iter()
            .any(|m| m.text == "bob joined the group")
            && e[1].data.groups[0].shared.len() == 2
    })
    .await;
    e[1].send_group(0, "from the laptop").unwrap();
    pump(&mut e, |e| {
        in_group(&e[2], "from the laptop", false, Some(alice))
    })
    .await;
    e[1].create_channel(0, "dev", false).unwrap();
    pump(&mut e, |e| has(&e[0], "dev") && has(&e[2], "dev")).await;

    e[1].create_channel(0, "announcements", true).unwrap();
    pump(&mut e, |e| {
        has(&e[0], "announcements") && has(&e[2], "announcements")
    })
    .await;
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Audit 2026-12-24 (before 0.95.0), finding 4: an open screen names a group by
/// its place.
#[tokio::test(flavor = "multi_thread")]
async fn a_rejoin_keeps_the_other_groups_in_place() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-rejoin-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = vec![engine(&dir, "alice", &url), engine(&dir, "bob", &url)];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    befriend(&mut e, 0, 1).await;
    e[1].create_group("alpha").unwrap();
    pump(&mut e, |e| e[1].data.groups[0].reader.is_some()).await;
    let alice = e[0].me();
    let i = e[1].index(&alice).unwrap();
    e[1].invite_to_group(0, i).unwrap();
    pump(&mut e, |e| e[0].data.group_invites.len() == 1).await;
    e[0].accept_group(0).unwrap();
    pump(&mut e, |e| e[1].data.groups[0].members().len() == 2).await;
    e[0].leave_group(0).unwrap();
    pump(&mut e, |e| e[1].data.groups[0].members().len() == 1).await;
    e[0].create_group("beta").unwrap();
    e[0].create_group("gamma").unwrap();
    pump(&mut e, |e| {
        e[0].data.groups.iter().skip(1).all(|g| g.reader.is_some())
    })
    .await;
    let beta = e[0].data.groups[1].id;
    settle(&mut e, 1000).await;
    let i = e[1].index(&alice).unwrap();
    e[1].invite_to_group(0, i).unwrap();
    pump(&mut e, |e| e[0].data.group_invites.len() == 1).await;
    e[0].accept_group(0).unwrap();
    let at = e[0].data.groups.iter().position(|g| g.id == beta);
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(at, Some(1), "an open screen holds index 1 for beta");
}

/// The same, finding 7.
#[tokio::test(flavor = "multi_thread")]
async fn a_disappearing_text_keeps_its_timer_past_the_accept() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-request-timer-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = vec![engine(&dir, "alice", &url), engine(&dir, "bob", &url)];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;

    // Bob asks; his chat already has the disappearing timer on.
    let invite = e[0].invite().unwrap();
    e[1].add(&invite, false).unwrap();
    pump(&mut e, |e| e[0].data.contacts.iter().any(|c| !c.notes)).await;
    e[1].data.contacts[0].expires_in = Some(3600);
    e[1].send(0, "gone in an hour").unwrap();
    pump(&mut e, |e| {
        e[0].data.contacts[0]
            .hidden
            .iter()
            .any(|m| m.text == "gone in an hour")
    })
    .await;

    e[0].accept(0);
    pump(&mut e, |e| {
        e[0].data.contacts[0]
            .messages
            .iter()
            .any(|m| m.text == "gone in an hour")
    })
    .await;
    let m = e[0].data.contacts[0]
        .messages
        .iter()
        .find(|m| m.text == "gone in an hour")
        .unwrap();
    assert!(
        m.expires_at.is_some(),
        "the sender's disappearing timer survived the accept on the receiver's side"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The same, finding 3: only the main device can hand the role on.
#[tokio::test(flavor = "multi_thread")]
async fn an_admin_leaves_from_the_main_device() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-admin-leave-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = linked_with_bob(&dir, &url).await;
    let g = alice_admin_on_two_devices(&mut e).await;
    let bob = e[2].me();
    pump(&mut e, |e| e[0].data.groups[g].members().len() == 2).await;
    e[0].make_admin(g, &bob).unwrap();
    pump(&mut e, |e| {
        (0..3).all(|x| e[x].data.groups[0].admin_keys().len() == 2)
    })
    .await;
    let why = e[1].leave_group(0).unwrap_err();
    assert!(why.contains("main device"), "{why}");
    assert!(!e[1].data.groups[0].left);
    e[0].leave_group(g).unwrap();
    pump(&mut e, |e| e[2].data.groups[0].main_admin() == Some(bob)).await;
    std::fs::remove_dir_all(&dir).unwrap();
}

/// ADR-098: a call rings on every device; the first to answer has it.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_rings_on_both_devices_and_one_takes_it() {
    use termchat_engine::engine::CallStage;
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-devices-call-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = linked_with_bob(&dir, &url).await;
    let (alice, bob) = (e[0].me(), e[2].me());
    e.iter_mut().for_each(|x| x.set_calls(true));
    let send = |x: &mut Engine, who: &[u8; 32], text: &str| {
        let i = x.index(who).unwrap();
        x.send(i, text).unwrap();
    };
    // Bob writes to both devices, and what each side says of calls rides along.
    pump(&mut e, |e| e[1].index(&bob).is_some()).await;
    pump(&mut e, |e| {
        let i = e[2].index(&alice).unwrap();
        !e[2].data.contacts[i].device_addrs.is_empty()
    })
    .await;
    send(&mut e[2], &alice, "to both");
    pump(&mut e, |e| {
        has(&e[0], &bob, "to both", false) && has(&e[1], &bob, "to both", false)
    })
    .await;
    send(&mut e[0], &bob, "from the phone");
    pump(&mut e, |e| {
        e[2].calls_with(&alice) && e[0].calls_with(&bob) && e[1].calls_with(&bob)
    })
    .await;
    let stage = |x: &Engine| x.call().map(|(_, s)| s);
    let line = |x: &Engine, who: &[u8; 32]| {
        let c = &x.data.contacts[x.index(who).unwrap()];
        c.messages.last().unwrap().text.clone()
    };
    let ring = Some(CallStage::Ringing);

    e[2].start_call(&alice).unwrap();
    pump(&mut e, |e| stage(&e[0]) == ring && stage(&e[1]) == ring).await;
    let id = e[1].call_id().unwrap();
    e[1].answer_call(id).unwrap();
    let talk = Some(CallStage::Talking);
    pump(&mut e, |e| {
        stage(&e[0]).is_none() && stage(&e[1]) == talk && stage(&e[2]) == talk
    })
    .await;
    assert_eq!(line(&e[0], &bob), "call, taken on another device");
    let (says, mut hears) = (e[1].call_audio().unwrap(), e[2].call_audio().unwrap());
    says.mic.send([7; 180].into()).await.unwrap();
    assert_eq!(*hears.speaker.recv().await.unwrap().1, [7; 180]);
    e[2].hang_up();
    pump(&mut e, |e| e.iter().all(|x| x.call().is_none())).await;

    // Declined on one, quiet on the other.
    e[2].start_call(&alice).unwrap();
    pump(&mut e, |e| stage(&e[0]) == ring && stage(&e[1]) == ring).await;
    e[0].hang_up();
    pump(&mut e, |e| e.iter().all(|x| x.call().is_none())).await;
    assert_eq!(line(&e[2], &alice), "call, declined");

    // The linked device calls too, and bob's answer finds it.
    e[1].start_call(&bob).unwrap();
    pump(&mut e, |e| stage(&e[2]) == ring).await;
    let id = e[2].call_id().unwrap();
    e[2].answer_call(id).unwrap();
    pump(&mut e, |e| stage(&e[1]) == talk && stage(&e[2]) == talk).await;
    assert!(e[0].call().is_none());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Audit 2026-12-26: the address of a new device can come after the list that
/// names it; it hears then what the other devices were told.
#[tokio::test(flavor = "multi_thread")]
async fn a_device_linked_later_hears_of_no_voice_messages() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-devices-nv-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = linked_with_bob(&dir, &url).await;
    let bob = e[2].me();
    let refuses = |x: &Engine| x.index(&bob).is_some_and(|i| x.refuses_voice(i));
    e[2].set_no_voice(true);
    pump(&mut e, |e| refuses(&e[0]) && refuses(&e[1])).await;
    settle(&mut e, 500).await;
    link_tablet(&mut e, &dir, &url).await;
    pump(&mut e, |e| refuses(&e[3])).await;
    std::fs::remove_dir_all(&dir).unwrap();
}

/// ADR-046, amendment 5: edits that cross leave one text on every device, and
/// one made later wins even where the other never came.
#[tokio::test(flavor = "multi_thread")]
async fn edits_of_a_note_that_cross_end_the_same() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-devices-x-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = linked_with_bob(&dir, &url).await;
    let ready = |x: &Engine| x.notes_reach_a_device().is_some();
    pump(&mut e, |e| ready(&e[0]) && ready(&e[1])).await;
    let list = "- [ ] a\n- [ ] b";
    let i = [e[0].notes().unwrap(), e[1].notes().unwrap()];
    e[0].send(i[0], list).unwrap();
    pump(&mut e, |e| notes(&e[1]) == [list]).await;
    let row = |x: &Engine, i: usize| {
        let all = &x.data.contacts[i].messages;
        all.iter().position(|m| m.id.is_some()).unwrap()
    };
    let m = [row(&e[0], i[0]), row(&e[1], i[1])];
    e[0].switch_task(i[0], m[0], 0, list).unwrap();
    e[1].switch_task(i[1], m[1], 1, list).unwrap();
    assert_ne!(notes(&e[0]), notes(&e[1]));
    settle(&mut e, 1500).await;
    assert_eq!(notes(&e[0]), notes(&e[1]));
    // The laptop answers what it saw: later, whatever the clocks say.
    e[1].edit_message(i[1], m[1], "!").unwrap();
    pump(&mut e, |e| notes(&e[0]) == ["!"]).await;
    // An older version takes a plain edit, and its own is taken.
    let level = termchat_core::proto::NOTE_EDIT_LEVEL - 1;
    let laptop = e[0].data.contacts.iter().position(|c| c.own).unwrap();
    e[0].data.contacts[laptop].understands = level;
    e[0].edit_message(i[0], m[0], "plain").unwrap();
    pump(&mut e, |e| notes(&e[1]) == ["plain"]).await;
    std::fs::remove_dir_all(&dir).unwrap();
}

/// ADR-100, amendment 1: the linked devices do as the main one was told, and
/// only the main one is heard.
#[tokio::test(flavor = "multi_thread")]
async fn no_voice_messages_holds_on_every_device_of_ours() {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-devices-nv2-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = linked_with_bob(&dir, &url).await;
    let (phone, laptop, bob) = (e[0].me(), e[1].me(), e[2].me());
    pump(&mut e, |e| has_bob_and_queue(&e[1], &bob)).await;
    let voice = [[5; termchat_core::CALL_VOICE]; 40];
    let voice = termchat_engine::voice_file::pack(&voice).unwrap().to_vec();
    let refuses = |x: &Engine, who| x.index(who).is_some_and(|i| x.refuses_voice(i));
    let play = |x: &Engine, name: &str| {
        let i = x.index(&bob).unwrap();
        let file = x.data.contacts[i]
            .messages
            .iter()
            .filter_map(|m| m.file.as_ref());
        let mut file = file.filter(|f| f.complete() && f.name == name);
        file.next().map(|f| f.playable().is_some())
    };
    let to = e[2].index(&phone).unwrap();
    pump(&mut e, |e| e[2].data.contacts[to].their_devices.is_some()).await;
    settle(&mut e, 500).await;
    e[2].send_file(to, "before.ogg", voice.clone()).unwrap();
    pump(&mut e, |e| {
        e[..2].iter().all(|x| play(x, "before.ogg") == Some(true))
    })
    .await;
    // A linked device has no say.
    e[1].set_no_voice(true);
    settle(&mut e, 500).await;
    assert!(!refuses(&e[0], &laptop) && !refuses(&e[2], &phone));
    e[0].set_no_voice(true);
    let start = Instant::now();
    pump(&mut e, |e| refuses(&e[1], &phone)).await;
    // Contacts wait at least 10 seconds; our own devices do not.
    assert!(start.elapsed() < Duration::from_secs(8));
    pump(&mut e, |e| refuses(&e[2], &phone)).await;
    // As an older version of theirs would.
    e[2].data.contacts[to].no_voice.theirs = false;
    e[2].send_file(to, "after.ogg", voice).unwrap();
    pump(&mut e, |e| {
        e[..2].iter().all(|x| play(x, "after.ogg") == Some(false))
    })
    .await;
    e[0].set_no_voice(false);
    pump(&mut e, |e| !refuses(&e[1], &phone)).await;
    std::fs::remove_dir_all(&dir).unwrap();
}

fn has_bob_and_queue(x: &Engine, bob: &[u8; 32]) -> bool {
    x.index(bob)
        .is_some_and(|i| x.data.contacts[i].mine.is_some())
}
