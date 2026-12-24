//! ADR-097, section "Acceptance". Most tests have no network at all: `relay`
//! hands over by itself what a relay would.

use super::*;
use crate::engine::near::tests::{
    Net, all_sent, apart, befriend, chat, erase, offline, pump, settle, texts, whole,
};
use termchat_core::proto::read_carried;

/// Alice and bob with files on, nearby off, past their first messages.
pub(in crate::engine) fn two(label: &str) -> [Box<Engine>; 2] {
    let (mut a, mut b) = apart(label);
    for x in [&mut a, &mut b] {
        x.near = near::Nearby::new(false);
        x.data.contacts[0].near = data::Near::default();
        x.data.nickname = "Rumpelstiltskin".into();
        x.set_carry(true);
    }
    let mut e = [a, b];
    say(&mut e[0], "hello");
    relay(&mut e, 0);
    say(&mut e[1], "hello you");
    relay(&mut e, 1);
    e
}

pub(in crate::engine) fn say(x: &mut Engine, text: &str) {
    x.send(0, text).unwrap();
}

fn hear(x: &mut Engine, from: Ed25519Key, envelope: &proto::Envelope) {
    let saved = x.receive(from, envelope, &mut |_, _| {});
    assert!(saved || x.persist());
}

/// The relay takes and delivers what `from` has kept.
pub(in crate::engine) fn relay(e: &mut [Box<Engine>; 2], from: usize) {
    let me = e[from].me();
    let waits = |k: &&data::Kept| !k.relayed;
    let kept: Vec<_> = (e[from].data.contacts[0].near.kept.iter().filter(waits))
        .cloned()
        .collect();
    for k in kept {
        hear(&mut e[1 - from], me, &near::opened(&k).unwrap());
        e[from].near_relayed(k.client_id);
        e[from].accepted(k.client_id);
    }
}

pub(in crate::engine) fn file(x: &mut Engine) -> Vec<u8> {
    let who = x.data.contacts[0].key;
    x.carry_write(&who).unwrap().1
}

#[track_caller]
pub(in crate::engine) fn read(x: &mut Engine, file: &[u8]) -> String {
    match x.carry_read(file, false).unwrap() {
        CarryRead::Done(says) => says,
        CarryRead::Gap(why) => panic!("{why}"),
    }
}

/// What a refused file must leave alone.
fn state(x: &Engine) -> (Vec<NearHave>, usize, usize) {
    let c = &x.data.contacts[0];
    let have = x.core_at(0).progress(&c.key);
    (have, c.messages.len(), c.near.kept.len())
}

/// With a real relay: what a file confirmed never goes to it.
#[tokio::test(flavor = "multi_thread")]
async fn files_carry_a_chat_and_the_relay_never_sees_it() {
    let net = Net::new("carry").await;
    let mut e = vec![net.engine("alice"), net.engine("bob")];
    befriend(&mut e, 0, 1).await;
    let (a, b) = (e[0].me(), e[1].me());
    e.iter_mut().for_each(|x| x.set_carry(true));
    pump(&mut e, |e| e[0].carry_with(&b) && e[1].carry_with(&a)).await;
    let at = [e[0].index(&b).unwrap(), e[1].index(&a).unwrap()];
    let mut want = vec!["hello".to_owned(), "hello you".to_owned()];
    e[0].send(at[0], "hello").unwrap();
    pump(&mut e, |e| texts(&e[1], a).len() == 1).await;
    e[1].send(at[1], "hello you").unwrap();
    pump(&mut e, |e| texts(&e[0], b).len() == 2).await;
    settle(&mut e).await;
    net.off();
    pump(&mut e, offline).await;
    let before = net.envelopes().await;
    for round in 0..3 {
        for (from, to) in [(0, 1), (1, 0)] {
            for n in 0..3 {
                let text = format!("{round} {from} {n}");
                e[from].send(at[from], &text).unwrap();
                want.push(text);
            }
            let who = [b, a][from];
            let (_, bytes) = e[from].carry_write(&who).unwrap();
            assert!(read(&mut e[to], &bytes).starts_with("3 new messages"));
        }
    }
    // Bob's last three are the only texts alice has not confirmed.
    assert!(all_sent(&e[0], b));
    let left: usize = (e.iter().zip([b, a]))
        .map(|(x, k)| chat(x, k).near.kept.iter().filter(|k| !k.relayed).count())
        .sum();
    net.on(&e);
    pump(&mut e, |e| all_sent(&e[1], a)).await;
    settle(&mut e).await;
    let went = net.envelopes().await - before;
    // Each side may answer with one receipt more.
    assert!(went <= left as u64 + 2, "{went} went, {left} were left");
    for (x, k) in [(&e[0], b), (&e[1], a)] {
        assert_eq!(texts(x, k), want);
        whole(x, k);
    }
}

#[tokio::test]
async fn a_lost_file_and_an_old_one_change_nothing() {
    let mut e = two("lost");
    let a = e[0].me();
    say(&mut e[0], "one");
    let first = file(&mut e[0]);
    say(&mut e[0], "two");
    let second = file(&mut e[0]);
    assert!(read(&mut e[1], &second).starts_with("2 new messages"));
    let then = state(&e[1]);
    for old in [&first, &second] {
        assert_eq!(read(&mut e[1], old), "Nothing new for you in this file");
    }
    assert_eq!(state(&e[1]), then);
    // The relay brings the same later.
    relay(&mut e, 0);
    assert_eq!(texts(&e[1], a), ["hello", "hello you", "one", "two"]);
    whole(&e[1], a);
    assert!(e[1].take_note().is_empty());
    erase([&e[0], &e[1]]);
}

/// More than Olm keeps keys for wait on the relay.
#[tokio::test]
async fn a_file_does_not_cost_what_waits_on_the_relay() {
    let mut e = two("gap");
    let (a, b) = (e[0].me(), e[1].me());
    let waiting: Vec<_> = (0..45)
        .map(|n| Body::Text {
            sent_at: 1,
            expires_in: None,
            text: format!("early {n}"),
        })
        .map(|body| e[0].core().encrypt(&b, body).unwrap())
        .collect();
    say(&mut e[0], "late");
    let bytes = file(&mut e[0]);
    let then = state(&e[1]);
    let Ok(CarryRead::Gap(why)) = e[1].carry_read(&bytes, false) else {
        panic!("it did not ask");
    };
    assert!(why.starts_with("45 earlier messages"), "{why}");
    assert_eq!(state(&e[1]), then);
    for envelope in &waiting {
        hear(&mut e[1], a, envelope);
    }
    assert!(read(&mut e[1], &bytes).starts_with("1 new message "));
    assert_eq!(texts(&e[1], a).len(), 2 + 45 + 1);
    whole(&e[1], a);

    // Told to go on, it does.
    e[0].core()
        .encrypt(&b, Body::Understands { level: 28 })
        .unwrap();
    say(&mut e[0], "later");
    let bytes = file(&mut e[0]);
    assert!(matches!(
        e[1].carry_read(&bytes, false),
        Ok(CarryRead::Gap(_))
    ));
    let done = e[1].carry_read(&bytes, true).unwrap();
    assert!(matches!(done, CarryRead::Done(_)));
    assert_eq!(texts(&e[1], a).last(), Some(&"later"));
    // A file does not say that the relay went past what is missing.
    say(&mut e[0], "last");
    let bytes = file(&mut e[0]);
    assert!(matches!(
        e[1].carry_read(&bytes, false),
        Ok(CarryRead::Gap(_))
    ));
    erase([&e[0], &e[1]]);
}

#[tokio::test]
async fn files_of_others_and_broken_ones_are_refused() {
    let mut e = two("refused");
    let mut other = two("refused-other");
    say(&mut e[0], "for bob");
    say(&mut other[0], "for someone else");
    let (ours, theirs) = (file(&mut e[0]), file(&mut other[0]));
    let then = state(&e[1]);
    assert_eq!(read(&mut e[1], &theirs), "Nothing new for you in this file");
    assert!(e[1].carry_read(&ours[..ours.len() - 1], false).is_err());
    assert!(e[1].carry_read(b"", false).is_err());
    // Our own file, back at us.
    assert_eq!(read(&mut e[0], &ours), "Nothing new for you in this file");
    e[1].data.contacts[0].blocked = true;
    assert_eq!(read(&mut e[1], &ours), "Nothing new for you in this file");
    e[1].data.contacts[0].blocked = false;
    assert_eq!(state(&e[1]), then);
    assert!(e[1].take_note().is_empty());

    // Someone put two files into one: ours is read, the rest is not.
    let mut both = read_carried(&theirs).unwrap();
    both.extend(read_carried(&ours).unwrap());
    let both = write_carried(&both).unwrap();
    assert!(read(&mut e[1], &both).starts_with("1 new message "));
    assert!(e[1].take_note().is_empty());
    erase([&e[0], &e[1]]);
    erase([&other[0], &other[1]]);
}

/// Two contacts of bob in one file: the first one's messages only.
#[tokio::test]
async fn one_file_is_from_one_contact() {
    let mut e = two("one");
    let mut carol = Client::default();
    let bob = e[1].me();
    carol.add_contact(&e[1].core().identity()).unwrap();
    let key = e[1].core().prekeys(0, true).fallback.unwrap();
    carol.start_session(&bob, &key).unwrap();
    let c = carol.identity().ed25519;
    e[1].core().add_contact(&carol.identity()).unwrap();
    let mut person = e[1].data.contacts[0].clone();
    (person.key, person.messages) = (c, Vec::new());
    e[1].data.push_person(person);
    let text = |text: &str| Body::Text {
        sent_at: 1,
        expires_in: None,
        text: text.into(),
    };
    let first = carol.encrypt(&bob, text("hi")).unwrap();
    hear(&mut e[1], c, &first);
    let answer = e[1].core().encrypt(&c, text("hi carol")).unwrap();
    carol.decrypt(Some(&bob), &answer).unwrap();

    say(&mut e[0], "from alice");
    let mut both = read_carried(&file(&mut e[0])).unwrap();
    both.push(carol.encrypt(&bob, text("from carol")).unwrap());
    let both = write_carried(&both).unwrap();
    assert!(read(&mut e[1], &both).starts_with("1 new message "));
    assert_eq!(texts(&e[1], c), ["hi"]);
    erase([&e[0], &e[1]]);
}

#[tokio::test]
async fn a_new_session_makes_no_file_and_no_file_names_anyone() {
    let (mut a, b) = apart("named");
    a.near = near::Nearby::new(false);
    a.data.contacts[0].near = data::Near::default();
    a.set_carry(true);
    say(&mut a, "the first");
    assert!(a.carry_write(&b.me()).unwrap_err().contains("relay first"));
    erase([&a, &b]);

    let mut e = two("named-later");
    say(&mut e[0], "text");
    let (name, bytes) = {
        let b = e[1].me();
        e[0].carry_write(&b).unwrap()
    };
    let mut secret = vec![b"Rumpelstiltskin".to_vec()];
    for x in &e {
        let id = x.core().identity();
        secret.extend([id.ed25519.to_vec(), id.curve25519.to_vec()]);
    }
    for s in &secret {
        assert!(!bytes.windows(s.len()).any(|w| w == s), "someone is named");
    }
    assert!(name.len() == 13 && name.ends_with(".pack"), "{name}");
    erase([&e[0], &e[1]]);
}

/// A full disk: an error each time, never "nothing new", until it is saved.
#[tokio::test]
async fn a_file_read_but_not_saved_says_so() {
    let mut e = two("disk");
    let a = e[0].me();
    say(&mut e[0], "text");
    let bytes = file(&mut e[0]);
    e[1].broken_disk = true;
    for _ in 0..2 {
        let why = e[1].carry_read(&bytes, false).unwrap_err();
        assert!(why.contains("SAVE FAILED"), "{why}");
    }
    e[1].broken_disk = false;
    read(&mut e[1], &bytes);
    assert!(!e[1].save_failed);
    assert_eq!(texts(&e[1], a).last(), Some(&"text"));
    erase([&e[0], &e[1]]);
}

/// A full disk: what is not saved leaves in no file, or a restart would
/// encrypt something else with the same key, or lose what we said we read.
#[tokio::test]
async fn nothing_unsaved_goes_into_a_file() {
    let mut e = two("unsaved");
    let a = e[0].me();
    say(&mut e[0], "text");
    let bytes = file(&mut e[0]);
    read(&mut e[1], &bytes);
    let before = e[1].data.contacts[0].near.kept.len();
    e[1].broken_disk = true;
    let why = e[1].carry_write(&a).unwrap_err();
    assert!(why.contains("SAVE FAILED"), "{why}");
    assert_eq!(e[1].data.contacts[0].near.kept.len(), before);
    e[1].broken_disk = false;
    // The numbers of what was given up are gone, so the reader is asked.
    let answer = file(&mut e[1]);
    assert!(matches!(
        e[0].carry_read(&answer, false),
        Ok(CarryRead::Gap(_))
    ));
    e[0].carry_read(&answer, true).unwrap();
    let text = |k: &data::Kept| k.msg.is_some();
    assert!(!e[0].data.contacts[0].near.kept.iter().any(text));
    erase([&e[0], &e[1]]);
}

#[tokio::test]
async fn off_keeps_nothing_and_a_full_store_fits_a_file() {
    let mut e = two("full");
    let b = e[1].me();
    e.iter_mut().for_each(|x| x.memory_only = true);
    for n in 0..230 {
        say(&mut e[0], &format!("{n}"));
    }
    let bytes = file(&mut e[0]);
    assert!(read(&mut e[1], &bytes).contains("new messages"));
    // The rest goes once these are confirmed.
    let answer = file(&mut e[1]);
    read(&mut e[0], &answer);
    e[0].near_tick();
    let bytes = file(&mut e[0]);
    read(&mut e[1], &bytes);
    assert_eq!(texts(&e[1], e[0].me()).len(), 2 + 230);
    whole(&e[1], e[0].me());

    relay(&mut e, 0);
    e[0].set_carry(false);
    e[0].near_tick();
    assert!(e[0].data.contacts[0].near.is_empty());
    assert!(!e[0].carry_with(&b) && e[0].carry_write(&b).is_err());
    assert!(e[0].carry_read(&bytes, false).is_err());
    erase([&e[0], &e[1]]);
}

/// Audit 2026-12-24, finding 14: a connection that comes up writes no profile
/// for a chat with nothing to go on with.
#[tokio::test]
async fn a_quiet_chat_resumes_without_a_save() {
    let mut e = two("quiet-resume");
    let before = e[0].saves;
    e[0].resume_large(0);
    assert_eq!(e[0].saves, before);
    erase([&e[0], &e[1]]);
}
