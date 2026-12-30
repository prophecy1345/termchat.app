//! ADR-097, amendment 2, section "Order and tests".

use super::*;
use crate::engine::carry::CarryRead;
use crate::engine::carry::tests::{file, read, relay, say, two};
use crate::engine::near::tests::{Net, befriend, chat, erase, offline, pump, settle, texts, whole};
use termchat_core::proto::write_carried_start;

const MIB: usize = 1 << 20;

fn bytes(size: usize) -> Vec<u8> {
    (0..size).map(|n| (n % 251) as u8).collect()
}

fn files(x: &Engine) -> Vec<&FileMsg> {
    let c = x.data.contacts.iter().find(|c| !c.notes).unwrap();
    c.messages.iter().filter_map(|m| m.file.as_ref()).collect()
}

/// What reader `x` has of a document called `name`.
fn got(x: &Engine, i: usize, name: &str) -> Option<Vec<u8>> {
    let rows = &x.data.contacts[i].messages;
    let of = |m: &Msg| !m.mine && m.file.as_ref().is_some_and(|f| f.name == name);
    x.file_bytes(i, rows.iter().position(of)?).map(|(_, b)| b)
}

/// Files in the spool of `x`.
fn spooled(x: &Engine) -> usize {
    std::fs::read_dir(data::spool_dir(&x.path)).map_or(0, Iterator::count)
}

/// Where the first document of `file` begins, with the number of its pieces.
fn documents_at(file: &[u8]) -> usize {
    let (mut reader, mut at) = (CarriedReader::default(), 0);
    loop {
        let next = &file[at..at + reader.need()];
        if let Some(Carried::File(_)) = reader.feed(next).unwrap() {
            return at;
        }
        at += next.len();
    }
}

#[tokio::test]
async fn documents_of_every_size_go_by_file() {
    let mut e = two("doc-sizes");
    let sizes = [("a", 1), ("b", MIB), ("c", 25 * MIB)];
    say(&mut e[0], "with them");
    for (name, size) in sizes {
        // The one before does not hold it up.
        e[0].send_file(0, name, bytes(size)).unwrap();
    }
    assert!(files(&e[0]).iter().all(|f| f.data.is_none() && f.held()));
    let first = file(&mut e[0]);
    let says = read(&mut e[1], &first);
    assert!(
        says.starts_with("1 new message and 3 documents from "),
        "{says}"
    );
    for (name, size) in sizes {
        assert!(got(&e[1], 0, name).unwrap() == bytes(size), "{name}");
    }
    assert!(e[1].data.contacts[0].carry_keys.is_empty());

    // The writer keeps them until the reader's word, which goes by file too.
    e[0].sweep_spool();
    assert_eq!(spooled(&e[0]), 3);
    let answer = file(&mut e[1]);
    read(&mut e[0], &answer);
    assert_eq!(spooled(&e[0]), 0);
    let done = |f: &&FileMsg| f.complete() && !f.held() && !f.offered() && f.carry.is_none();
    assert!(files(&e[0]).iter().all(done));
    let mine = e[0].data.contacts[0].messages.iter().filter(|m| m.mine);
    assert!(mine.clone().all(|m| m.status == Status::Sent));

    // The same file again, and the spool still has what is not saved.
    let says = read(&mut e[1], &first);
    assert_eq!(says, "Nothing new for you in this file");
    e[1].sweep_spool();
    assert_eq!((files(&e[1]).len(), spooled(&e[1])), (3, 3));
    erase([&e[0], &e[1]]);
}

/// Pieces in the Olm session would have cost these texts their keys.
#[tokio::test]
async fn lost_files_cost_later_texts_nothing() {
    let mut e = two("doc-lost");
    let a = e[0].me();
    for n in 0..5 {
        e[0].send_file(0, &format!("{n}"), bytes(MIB)).unwrap();
        let _lost = file(&mut e[0]);
    }
    for n in 0..45 {
        say(&mut e[0], &format!("text {n}"));
    }
    relay(&mut e, 0);
    assert_eq!(texts(&e[1], a).len(), 2 + 45);
    whole(&e[1], a);
    // Their keys came with the texts, and that is not the documents: the
    // writer keeps every one.
    assert!(files(&e[1]).is_empty());
    assert!(files(&e[0]).iter().all(|f| f.held()));
    let last = file(&mut e[0]);
    assert!(read(&mut e[1], &last).starts_with("5 documents from "));
    assert!((0..5).all(|n| got(&e[1], 0, &format!("{n}")).unwrap() == bytes(MIB)));
    erase([&e[0], &e[1]]);
}

#[tokio::test]
async fn a_damaged_document_spares_the_rest() {
    let mut e = two("doc-damaged");
    let a = e[0].me();
    say(&mut e[0], "text");
    e[0].send_file(0, "one", bytes(100_000)).unwrap();
    e[0].send_file(0, "two", bytes(50)).unwrap();
    let good = file(&mut e[0]);
    let mut bad = good.clone();
    // Deep in the second piece of the first document.
    bad[documents_at(&good) + 2 + 4 + 65_536 + 400 + 5_000] ^= 1;
    let says = read(&mut e[1], &bad);
    assert!(
        says.starts_with("1 new message and 1 document from "),
        "{says}"
    );
    assert!(says.contains("\none is damaged in this file."), "{says}");
    assert_eq!(texts(&e[1], a).last(), Some(&"text"));
    assert!(got(&e[1], 0, "one").is_none() && got(&e[1], 0, "two").is_some());
    e[1].sweep_spool();
    assert_eq!(spooled(&e[1]), 1);

    // Its first piece: no key opens it, and the person hears of it.
    let mut bad = good.clone();
    bad[documents_at(&good) + 200] ^= 1;
    let says = read(&mut e[1], &bad);
    assert!(
        says.contains("\n2 documents in this file did not open: "),
        "{says}"
    );
    // Cut short in it.
    let cut = &good[..documents_at(&good) + 70_000];
    let says = read(&mut e[1], cut);
    assert!(says.contains("the rest of it was not read"), "{says}");
    e[1].sweep_spool();
    assert_eq!(spooled(&e[1]), 1);
    // The key is still there for a good one.
    assert!(read(&mut e[1], &good).starts_with("1 document from "));
    assert!(got(&e[1], 0, "one").unwrap() == bytes(100_000));
    erase([&e[0], &e[1]]);
}

#[tokio::test]
async fn a_document_waits_for_room() {
    let mut e = two("doc-room");
    let mut full = Msg::default();
    let mut held = FileMsg::new("held", 0, None, Some(Large::default())).unwrap();
    held.size = MAX_SPOOLED_THEIRS as u32 - 99;
    if let Some(l) = &mut held.large {
        (l.held, l.wanted, l.spool) = (true, true, "none".into());
    }
    held.done = held.parts() as u16;
    full.file = Some(held);
    e[1].data.contacts[0].messages.push(full);
    e[0].send_file(0, "plan", bytes(100)).unwrap();
    let brought = file(&mut e[0]);
    let says = read(&mut e[1], &brought);
    assert!(says.contains("plan did not fit"), "{says}");
    assert!(got(&e[1], 0, "plan").is_none());
    let at = e[1].data.contacts[0]
        .messages
        .iter()
        .position(|m| m.file.is_some());
    e[1].discard_file(0, at.unwrap());
    assert!(read(&mut e[1], &brought).starts_with("1 document from "));
    assert!(got(&e[1], 0, "plan").unwrap() == bytes(100));
    erase([&e[0], &e[1]]);
}

/// The room and the keys may change while the file is read without the engine.
#[tokio::test]
async fn what_changed_meanwhile_counts() {
    let mut e = two("doc-meanwhile");
    e[0].send_file(0, "plan", bytes(100)).unwrap();
    let brought = file(&mut e[0]);
    let step = |x: &mut Engine| {
        let input = CarryIn::start(&brought[..]).unwrap();
        let CarryStep::Read(news) = x.carry_messages(&input, false).unwrap() else {
            panic!("a gap");
        };
        (news, input.documents(x.carry_keys()))
    };
    // A sweep in between leaves them alone.
    let (news, arrived) = step(&mut e[1]);
    e[1].sweep_spool();
    assert_eq!(spooled(&e[1]), 1);
    // The same file opened twice at once.
    let (again, twice) = step(&mut e[1]);
    let says = e[1].carry_take(news, arrived).unwrap();
    assert!(says.starts_with("1 document from "), "{says}");
    let says = e[1].carry_take(again, twice).unwrap();
    assert_eq!(says, "Nothing new for you in this file");
    e[1].sweep_spool();
    assert_eq!((files(&e[1]).len(), spooled(&e[1])), (1, 1));

    // Blocked while it was read.
    e[0].send_file(0, "later", bytes(9)).unwrap();
    let brought = file(&mut e[0]);
    let input = CarryIn::start(&brought[..]).unwrap();
    e[1].carry_messages(&input, true).unwrap();
    let arrived = input.documents(e[1].carry_keys());
    e[1].data.contacts[0].blocked = true;
    e[1].carry_take(CarryNews::default(), arrived).unwrap();
    assert_eq!((files(&e[1]).len(), spooled(&e[1])), (1, 1));
    erase([&e[0], &e[1]]);
}

/// Wiped while a file is read: nothing of the account comes back.
#[tokio::test]
async fn a_wipe_meanwhile_leaves_nothing() {
    let mut e = two("doc-wipe");
    e[0].send_file(0, "plan", bytes(100)).unwrap();
    let brought = file(&mut e[0]);
    let input = CarryIn::start(&brought[..]).unwrap();
    e[1].carry_messages(&input, false).unwrap();
    let keys = e[1].carry_keys();
    e[1].finish_wipe("");
    let arrived = input.documents(keys);
    assert!(!data::spool_dir(&e[1].path).exists());
    assert!(e[1].carry_take(CarryNews::default(), arrived).is_err());
    erase([&e[0], &e[1]]);
}

/// Not saved: an error, and the sender hears nothing yet.
#[tokio::test]
async fn an_unsaved_document_is_not_confirmed() {
    let mut e = two("doc-disk");
    e[0].send_file(0, "plan", bytes(100)).unwrap();
    let brought = file(&mut e[0]);
    let input = CarryIn::start(&brought[..]).unwrap();
    e[1].carry_messages(&input, false).unwrap();
    let arrived = input.documents(e[1].carry_keys());
    let before = e[1].data.contacts[0].near.kept.len();
    e[1].broken_disk = true;
    let why = e[1].carry_take(CarryNews::default(), arrived);
    assert!(why.unwrap_err().contains("SAVE FAILED"));
    assert_eq!(e[1].data.contacts[0].near.kept.len(), before);
    e[1].broken_disk = false;
    assert!(e[1].persist());
    assert!(got(&e[1], 0, "plan").unwrap() == bytes(100));
    assert_eq!(e[1].data.contacts[0].acks_due.len(), 1);
    erase([&e[0], &e[1]]);
}

#[tokio::test]
async fn an_older_app_gets_the_texts_alone() {
    let mut e = two("doc-older");
    let b = e[1].me();
    say(&mut e[0], "text");
    e[0].send_file(0, "secret-plan.pdf", bytes(100)).unwrap();
    e[0].data.contacts[0].understands = proto::CARRY_LEVEL;
    let out = e[0].carry_out(&b).unwrap();
    let left = "1 document waits for the relay: their app is older.";
    assert_eq!(out.left.as_deref(), Some(left));
    let mut old = Vec::new();
    out.write(&mut old).unwrap();
    assert_eq!(old[13], 1);
    assert!(proto::read_carried(&old).is_ok());
    // They updated.
    e[0].data.contacts[0].understands = CARRY_FILES_LEVEL;
    let new = file(&mut e[0]);
    assert_eq!(new[13], 2);
    let name = b"secret-plan";
    assert!(!new.windows(name.len()).any(|w| w == name));
    assert!(read(&mut e[1], &new).starts_with("1 new message and 1 document"));
    erase([&e[0], &e[1]]);
}

#[tokio::test]
async fn limits_name_what_stays() {
    let mut e = two("doc-limits");
    let b = e[1].me();
    for n in 0..MAX_CARRIED_FILES {
        e[0].send_file(0, &format!("{n}"), bytes(9)).unwrap();
    }
    let why = e[0].send_file(0, "over", bytes(9)).unwrap_err();
    assert!(why.contains("too many documents"), "{why}");
    let out = e[0].carry_out(&b).unwrap();
    assert_eq!((out.documents.len(), out.left), (MAX_CARRIED_FILES, None));
    // Three of 25 MiB: the third waits, a small one after it does not.
    let rows = &mut e[0].data.contacts[0].messages;
    for (n, m) in rows.iter_mut().filter(|m| m.file.is_some()).enumerate() {
        if let Some(f) = m.file.as_mut().filter(|_| n < 3) {
            f.size = 25 << 20;
        }
    }
    let out = e[0].carry_out(&b).unwrap();
    assert_eq!(out.documents.len(), MAX_CARRIED_FILES - 1);
    let left = "1 document waits for the next file.";
    assert_eq!(out.left.as_deref(), Some(left));
    // Keys of a contact who sends no documents do not pile up.
    for n in 0..MAX_CARRY_KEYS as u32 + 5 {
        let body = Body::CarryFile {
            id: n,
            name: "x".into(),
            size: 1,
            expires_in: None,
            key: proto::SecretBytes(vec![1; 9]),
        };
        e[1].carry_key_came(0, body.clone());
        e[1].carry_key_came(0, body);
    }
    let keys = &e[1].data.contacts[0].carry_keys;
    assert_eq!((keys.len(), keys[0].id), (MAX_CARRY_KEYS, 5));
    e[1].take_large(0, Body::FileStop { id: 5 });
    assert_eq!(e[1].data.contacts[0].carry_keys[0].id, 6);
    erase([&e[0], &e[1]]);
}

/// Begun over the relay at the reader's side: the file finishes the same row,
/// and what the relay still brings is dropped.
#[tokio::test]
async fn a_file_finishes_what_the_relay_began() {
    let mut e = two("doc-begun");
    e[0].send_file(0, "plan", bytes(40_000)).unwrap();
    let brought = file(&mut e[0]);
    let id = files(&e[0])[0].id;
    let chunk = |index: u16| {
        let at = usize::from(index) * proto::FILE_CHUNK;
        let data = bytes(40_000)[at..40_000.min(at + proto::FILE_CHUNK)].to_vec();
        Body::File {
            id,
            name: "plan".into(),
            size: 40_000,
            index,
            expires_in: None,
            data,
        }
    };
    e[1].data.take_chunk(0, [19; 32], chunk(0), 5);
    assert!(read(&mut e[1], &brought).starts_with("1 document from "));
    for index in [1, 2, 0] {
        assert!(!e[1].data.take_chunk(0, [19; 32], chunk(index), 6));
    }
    assert_eq!(files(&e[1]).len(), 1);
    assert!(got(&e[1], 0, "plan").unwrap() == bytes(40_000));
    let system = |m: &Msg| m.status == Status::System && m.text.contains("plan");
    assert!(!e[1].data.contacts[0].messages.iter().any(system));
    erase([&e[0], &e[1]]);
}

/// The half that came over the relay does not count against the whole one.
#[tokio::test]
async fn a_begun_document_does_not_take_room_twice() {
    let mut e = two("doc-twice");
    e[0].send_file(0, "plan", bytes(100)).unwrap();
    let brought = file(&mut e[0]);
    let id = files(&e[0])[0].id;
    for (id, size) in [(id, 100), (id ^ 1, MAX_SPOOLED_THEIRS as u32 - 100)] {
        let large = Large {
            held: true,
            wanted: true,
            spool: "none".into(),
            ..Default::default()
        };
        let mut begun = FileMsg::new("begun", size, None, Some(large)).unwrap();
        begun.id = id;
        let mut m = Msg::default();
        m.file = Some(begun);
        e[1].data.contacts[0].messages.push(m);
    }
    assert!(read(&mut e[1], &brought).starts_with("1 document from "));
    assert_eq!(files(&e[1]).len(), 2);
    assert!(got(&e[1], 0, "plan").unwrap() == bytes(100));
    erase([&e[0], &e[1]]);
}

/// The relay finishes an older document after a newer one came in a file.
#[tokio::test]
async fn the_key_of_the_finished_document_goes() {
    let mut e = two("doc-older-row");
    let b = e[1].me();
    e[0].send_file(0, "old", bytes(20_000)).unwrap();
    e[0].send_file(0, "new", bytes(9)).unwrap();
    let mut brought = file(&mut e[0]);
    let id = files(&e[0])[0].id;
    let a = e[0].me();
    // "old" is damaged there.
    let at = documents_at(&brought);
    brought[at + 200] ^= 1;
    let chunk = |x: &mut Engine, index: u16| {
        let at = usize::from(index) * proto::FILE_CHUNK;
        let body = Body::File {
            id,
            name: "old".into(),
            size: 20_000,
            index,
            expires_in: None,
            data: bytes(20_000)[at..20_000.min(at + proto::FILE_CHUNK)].to_vec(),
        };
        let slot = x.slot_for(&b).unwrap();
        x.core_at(slot).encrypt(&b, body).unwrap()
    };
    let first = chunk(&mut e[0], 0);
    e[1].receive(a, &first, &mut |_, _| {});
    read(&mut e[1], &brought);
    assert_eq!(e[1].data.contacts[0].carry_keys.len(), 1);
    let second = chunk(&mut e[0], 1);
    e[1].receive(a, &second, &mut |_, _| {});
    assert!(got(&e[1], 0, "old").unwrap() == bytes(20_000));
    assert!(e[1].data.contacts[0].carry_keys.is_empty());
    erase([&e[0], &e[1]]);
}

/// With a real relay, lost while a small and a large document are half over:
/// a file has both whole. Then the reader's word comes first, by file, or
/// the relay does, with the rest of the pieces.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_takes_over_from_the_relay() {
    for word_first in [true, false] {
        let net = Net::new(&format!("doc-half-{word_first}")).await;
        let mut e = vec![net.engine("alice"), net.engine("bob")];
        befriend(&mut e, 0, 1).await;
        let (a, b) = (e[0].me(), e[1].me());
        e.iter_mut().for_each(|x| x.set_carry(true));
        let at = [e[0].index(&b).unwrap(), e[1].index(&a).unwrap()];
        e[0].send(at[0], "hello").unwrap();
        pump(&mut e, |e| texts(&e[1], a).len() == 1).await;
        e[1].send(at[1], "hello you").unwrap();
        pump(&mut e, |e| texts(&e[0], b).len() == 2).await;
        settle(&mut e).await;

        let sizes = [("large", 10 * MIB), ("small", MIB)];
        let done = |x: &Engine, name| {
            let f = files(x).into_iter().find(|f| f.name == name);
            f.map_or(0, |f| f.done)
        };
        let send = |x: &mut Engine, n: usize| x.send_file(at[0], sizes[n].0, bytes(sizes[n].1));
        send(&mut e[0], 0).unwrap();
        pump(&mut e, |e| !files(&e[1]).is_empty()).await;
        let row = e[1].unsaved_file(at[1]).unwrap();
        e[1].download_file(at[1], row).unwrap();
        pump(&mut e, |e| done(&e[1], "large") > 5).await;
        send(&mut e[0], 1).unwrap();
        pump(&mut e, |e| done(&e[0], "small") > 1).await;
        // The sender stands still: on a slow machine it would hand over all
        // of it before the reader has two pieces.
        pump(&mut e[1..], |e| done(&e[0], "small") > 1).await;
        net.off();
        pump(&mut e[1..], offline).await;
        pump(&mut e, offline).await;
        for x in &e {
            let half: Vec<_> = files(x).iter().map(|f| (f.done, f.parts())).collect();
            assert!(
                half.iter().all(|&(n, of)| 0 < n && usize::from(n) < of),
                "{half:?}"
            );
        }

        let (_, brought) = e[0].carry_write(&b).unwrap();
        // Pieces may have been lost on the way: that is the gap.
        let CarryRead::Done(says) = e[1].carry_read(&brought, true).unwrap() else {
            panic!("a gap");
        };
        assert!(says.starts_with("2 documents from "), "{says}");
        let settled = |x: &Engine| {
            let mut mine = chat(x, b).messages.iter().filter(|m| m.file.is_some());
            mine.all(|m| {
                let f = m.file.as_ref().unwrap();
                m.status == Status::Sent && f.complete() && !f.held() && f.carry.is_none()
            })
        };
        assert!(!settled(&e[0]));
        if word_first {
            let (_, word) = e[1].carry_write(&a).unwrap();
            e[0].carry_read(&word, true).unwrap();
            assert!(settled(&e[0]));
        }
        net.on(&e);
        // The next one is not held up, on either side.
        e[0].send_file(at[0], "next", bytes(50_000)).unwrap();
        pump(&mut e, |e| {
            settled(&e[0]) && got(&e[1], at[1], "next").is_some()
        })
        .await;
        settle(&mut e).await;
        assert_eq!(files(&e[1]).len(), 3);
        for (name, size) in sizes {
            assert!(got(&e[1], at[1], name).unwrap() == bytes(size), "{name}");
        }
        let c = chat(&e[1], a);
        let broken = |m: &Msg| m.text.contains("did not arrive whole");
        assert!(!c.messages.iter().any(broken));
        assert!(c.carry_keys.is_empty());
        whole(&e[1], a);
        e.iter().for_each(|x| x.sweep_spool());
        assert_eq!((spooled(&e[0]), spooled(&e[1])), (0, 2));
    }
}

/// With a real relay: a file written before a restart opens, and when the
/// relay is back before the reader's word, there is one copy of each.
#[tokio::test(flavor = "multi_thread")]
async fn the_relay_comes_back_before_the_word() {
    let net = Net::new("doc-relay").await;
    let mut e = vec![net.engine("alice"), net.engine("bob")];
    befriend(&mut e, 0, 1).await;
    let (a, b) = (e[0].me(), e[1].me());
    e.iter_mut().for_each(|x| x.set_carry(true));
    let at = [e[0].index(&b).unwrap(), e[1].index(&a).unwrap()];
    e[0].send(at[0], "hello").unwrap();
    pump(&mut e, |e| texts(&e[1], a).len() == 1).await;
    e[1].send(at[1], "hello you").unwrap();
    pump(&mut e, |e| texts(&e[0], b).len() == 2).await;
    settle(&mut e).await;
    net.off();
    pump(&mut e, offline).await;
    let sizes = [("small", 700_000), ("large", 2 * MIB), ("left", 300_000)];
    for (name, size) in &sizes[..2] {
        e[0].send_file(at[0], name, bytes(*size)).unwrap();
    }
    let (_, first) = e[0].carry_write(&b).unwrap();
    e[0].persist();
    drop(e.remove(0));
    let mut again = net.restart("alice");
    again.set_nearby(false);
    again.set_carry(true);
    e.insert(0, again);
    // Into no file at all, from the spool to the relay.
    e[0].send_file(at[0], "left", bytes(300_000)).unwrap();
    let CarryRead::Done(says) = e[1].carry_read(&first, false).unwrap() else {
        panic!("a gap");
    };
    assert!(says.starts_with("2 documents from "), "{says}");
    net.on(&e);
    let settled = |x: &Engine| {
        let mine = chat(x, b).messages.iter().filter(|m| m.file.is_some());
        mine.clone()
            .all(|m| m.status == Status::Sent && !m.file.as_ref().unwrap().held())
    };
    pump(&mut e, |e| {
        settled(&e[0]) && got(&e[1], at[1], "left").is_some()
    })
    .await;
    settle(&mut e).await;
    assert_eq!(files(&e[1]).len(), 3);
    for (name, size) in sizes {
        assert!(got(&e[1], at[1], name).unwrap() == bytes(size), "{name}");
    }
    whole(&e[1], a);
    e[0].sweep_spool();
    assert_eq!(spooled(&e[0]), 0);
}

/// Turned off with documents waiting: the relay takes them, as ever.
#[tokio::test(flavor = "multi_thread")]
async fn turned_off_they_go_by_the_relay() {
    let net = Net::new("doc-off").await;
    let mut e = vec![net.engine("alice"), net.engine("bob")];
    befriend(&mut e, 0, 1).await;
    let (a, b) = (e[0].me(), e[1].me());
    let at = [e[0].index(&b).unwrap(), e[1].index(&a).unwrap()];
    e[0].set_carry(true);
    net.off();
    pump(&mut e, offline).await;
    for name in ["one", "two"] {
        e[0].send_file(at[0], name, bytes(100_000)).unwrap();
    }
    e[0].set_carry(false);
    assert!(e[0].send_file(at[0], "three", bytes(9)).is_err());
    net.on(&e);
    let have = |x: &Engine, name| got(x, at[1], name).is_some_and(|b| b == bytes(100_000));
    pump(&mut e, |e| have(&e[1], "one") && have(&e[1], "two")).await;
    e[0].sweep_spool();
    assert_eq!(spooled(&e[0]), 0);
}

// The audits of 2026-12-24, before 0.95.0.

/// Security, finding 1: anyone can make a file that opens nothing.
#[tokio::test]
async fn a_file_without_keys_names_no_document() {
    let mut e = two("doc-oracle");
    e[0].send_file(0, "secret-plan", bytes(100)).unwrap();
    let _lost = file(&mut e[0]);
    relay(&mut e, 0);
    assert_eq!(e[1].data.contacts[0].carry_keys.len(), 1);
    let mut forged = write_carried_start(&[], 1).unwrap();
    forged.extend(carried_pieces(1).unwrap());
    forged.extend(carried_piece_len(1_000).unwrap());
    forged.extend([7; 1_000]);
    let says = read(&mut e[1], &forged);
    assert!(
        says.contains("1 document in this file did not open"),
        "{says}"
    );
    assert!(!says.contains("secret-plan"), "{says}");
    erase([&e[0], &e[1]]);
}

/// Code, finding 18: the thread of a real file goes on under the wipe.
#[tokio::test]
async fn a_wipe_shuts_the_spool_for_a_file_being_read() {
    let mut e = two("doc-shut");
    for name in ["one", "two"] {
        e[0].send_file(0, name, bytes(MIB)).unwrap();
    }
    let brought = file(&mut e[0]);
    let input = CarryIn::start(&brought[..]).unwrap();
    let CarryStep::Read(news) = e[1].carry_messages(&input, false).unwrap() else {
        panic!("a gap");
    };
    let keys = e[1].carry_keys();
    let spool = data::spool_dir(&e[1].path);
    e[1].finish_wipe("");
    assert!(!spool.exists());
    // The folder is there again, as it is to a thread the wipe has not yet
    // got past: nothing goes in all the same.
    std::fs::create_dir(&spool).unwrap();
    let arrived = input.documents(keys);
    assert_eq!(spooled(&e[1]), 0);
    assert!(e[1].carry_take(news, arrived).is_err());
    std::fs::remove_dir(&spool).unwrap();
    // Nor do the keys of a file bring it back.
    e[1].carry_keys();
    assert!(!spool.exists());
    erase([&e[0], &e[1]]);
}

/// Finding 19, the owner's decision: what a person declined stays away.
#[tokio::test]
async fn a_declined_document_does_not_come_in_a_file() {
    for late in [false, true] {
        let mut e = two(["doc-no", "doc-no-late"][usize::from(late)]);
        e[0].send_file(0, "plan", bytes(MIB + 1)).unwrap();
        let brought = file(&mut e[0]);
        let offer = Body::FileOffer {
            id: files(&e[0])[0].id,
            name: "plan".into(),
            size: (MIB + 1) as u32,
            expires_in: None,
        };
        e[1].take_large(0, offer);
        let row = e[1].unsaved_file(0).unwrap();
        if !late {
            e[1].discard_file(0, row);
        }
        let input = CarryIn::start(&brought[..]).unwrap();
        let CarryStep::Read(news) = e[1].carry_messages(&input, false).unwrap() else {
            panic!("a gap");
        };
        let arrived = input.documents(e[1].carry_keys());
        if late {
            e[1].discard_file(0, row);
        }
        let says = e[1].carry_take(news, arrived).unwrap();
        assert!(!says.contains("1 document from"), "{says}");
        assert!(got(&e[1], 0, "plan").is_none());
        assert!(files(&e[1])[0].large.as_ref().unwrap().stopped);
        e[1].sweep_spool();
        assert_eq!(spooled(&e[1]), 0);
        erase([&e[0], &e[1]]);
    }
}

/// An offer that ran out by itself is not declined.
#[tokio::test]
async fn a_document_whose_offer_ran_out_comes_in_a_file() {
    let mut e = two("doc-ran-out");
    e[0].send_file(0, "plan", bytes(MIB + 1)).unwrap();
    let brought = file(&mut e[0]);
    let offer = Body::FileOffer {
        id: files(&e[0])[0].id,
        name: "plan".into(),
        size: (MIB + 1) as u32,
        expires_in: None,
    };
    e[1].take_large(0, offer);
    let last = e[1].data.contacts[0].messages.last_mut().unwrap();
    last.at -= 15 * 86_400;
    assert!(e[1].expire_offers());
    let says = read(&mut e[1], &brought);
    assert!(says.starts_with("1 document from "), "{says}");
    assert!(got(&e[1], 0, "plan").is_some());
    erase([&e[0], &e[1]]);
}

/// Finding 20.
#[tokio::test]
async fn a_full_spool_says_what_is_full() {
    let mut e = two("doc-full");
    for n in 0..4 {
        e[0].send_file(0, &format!("{n}"), bytes(25 * MIB)).unwrap();
    }
    let why = e[0].send_file(0, "more", bytes(1)).unwrap_err();
    assert!(why.contains("100 MiB together"), "{why}");
    erase([&e[0], &e[1]]);
}

/// Finding 21: the sender still hears, though the first save failed.
#[tokio::test]
async fn a_document_saved_at_the_second_try_is_confirmed() {
    let mut e = two("doc-second-try");
    e[0].send_file(0, "plan", bytes(100)).unwrap();
    let first = file(&mut e[0]);
    let input = CarryIn::start(&first[..]).unwrap();
    let CarryStep::Read(news) = e[1].carry_messages(&input, false).unwrap() else {
        panic!("a gap");
    };
    let arrived = input.documents(e[1].carry_keys());
    e[1].broken_disk = true;
    assert!(e[1].carry_take(news, arrived).is_err());
    e[1].broken_disk = false;
    read(&mut e[1], &first);
    assert!(got(&e[1], 0, "plan").is_some());
    let reply = file(&mut e[1]);
    read(&mut e[0], &reply);
    assert!(!files(&e[0])[0].held());
    erase([&e[0], &e[1]]);
}

/// Finding 22: the copy goes only once the state that names it has.
#[tokio::test]
async fn a_confirmation_that_is_not_saved_keeps_the_copy() {
    let mut e = two("doc-unsaved-ack");
    e[0].send_file(0, "plan", bytes(100)).unwrap();
    let first = file(&mut e[0]);
    read(&mut e[1], &first);
    let reply = file(&mut e[1]);
    e[0].broken_disk = true;
    assert!(e[0].carry_read(&reply, true).is_err());
    assert_eq!(spooled(&e[0]), 1);
    e[0].broken_disk = false;
    assert!(e[0].persist());
    e[0].sweep_spool();
    assert_eq!(spooled(&e[0]), 0);
    erase([&e[0], &e[1]]);
}

/// Finding 23: the relay took the key while files were off.
#[tokio::test]
async fn a_key_only_the_relay_has_goes_again() {
    let mut e = two("doc-key-again");
    e[0].send_file(0, "plan", bytes(100)).unwrap();
    let _lost = file(&mut e[0]);
    let kept = e[0].data.contacts[0].near.kept.iter();
    for id in kept.map(|k| k.client_id).collect::<Vec<_>>() {
        e[0].near_relayed(id);
    }
    e[0].set_carry(false);
    e[0].near_tick();
    e[0].set_carry(true);
    let second = file(&mut e[0]);
    let envelopes = |x: &Engine| x.data.contacts[0].near.kept.len();
    let before = envelopes(&e[0]);
    // Not once more for each file after it.
    let _third = file(&mut e[0]);
    assert_eq!(envelopes(&e[0]), before);
    let CarryRead::Done(says) = e[1].carry_read(&second, true).unwrap() else {
        panic!("a gap");
    };
    assert!(got(&e[1], 0, "plan").is_some(), "{says}");
    erase([&e[0], &e[1]]);
}

/// Finding 25: only a file that was written makes a document wait longer.
#[tokio::test]
async fn a_file_that_failed_does_not_prolong_the_wait() {
    let mut e = two("doc-failed-file");
    e[0].send_file(0, "plan", bytes(MIB + 1)).unwrap();
    let nowhere = e[0].path.with_file_name("no-dir");
    let b = e[1].me();
    assert!(e[0].carry_save(&b, &nowhere).is_err());
    let at = |x: &Engine| files(x)[0].carry.as_ref().map_or(0, |c| c.at);
    assert_eq!(at(&e[0]), 0);
    file(&mut e[0]);
    assert_ne!(at(&e[0]), 0);
    erase([&e[0], &e[1]]);
}

/// Finding 26: one that began over the relay counts too.
#[tokio::test]
async fn no_more_documents_wait_than_a_file_holds() {
    let mut e = two("doc-33");
    e[0].send_file(0, "first", bytes(MIB)).unwrap();
    let m = e[0].data.contacts[0].messages.len() - 1;
    e[0].leave_spool(0, m).unwrap();
    for n in 1..MAX_CARRIED_FILES {
        e[0].send_file(0, &format!("{n}"), bytes(1)).unwrap();
    }
    assert!(e[0].send_file(0, "extra", bytes(1)).is_err());
    erase([&e[0], &e[1]]);
}

/// ADR-100: one that was on its way in a file when bob asked for none.
#[tokio::test]
async fn an_unwanted_voice_message_in_a_file_is_not_taken() {
    let mut e = two("doc-novoice");
    let voice = voice_file::pack(&[[5; termchat_core::CALL_VOICE]; 40]).unwrap();
    e[0].send_file(0, voice_file::NAME, voice.to_vec()).unwrap();
    // Begun over the relay, for a script to fetch once whole.
    let mut begun = Msg::default();
    begun.unfetched = true;
    let id = files(&e[0])[0].id;
    let mut part = FileMsg::default();
    (part.id, part.size) = (id, voice.len() as u32);
    part.data = Some(Vec::new());
    begun.file = Some(part);
    e[1].data.contacts[0].messages.push(begun);
    let first = file(&mut e[0]);
    e[1].set_no_voice(true);
    read(&mut e[1], &first);
    assert_eq!(files(&e[1]).len(), 1, "the same row");
    let row = files(&e[1])[0];
    assert!(row.playable().is_none() && !row.held());
    assert_eq!(row.label(), "Voice message not taken");
    assert_eq!(spooled(&e[1]), 0, "its bytes are gone from the disk");
    let new = e[1].take_new(None);
    let texts: Vec<_> = new.iter().map(|(_, m, _)| &m.text).collect();
    assert!(new.iter().all(|(_, m, _)| m.file.is_none()), "{texts:?}");
    // Only its start and its size look right: a document like any other.
    let mut bad = voice.to_vec();
    *bad.last_mut().unwrap() ^= 1;
    e[0].send_file(0, "bad", bad.clone()).unwrap();
    let second = file(&mut e[0]);
    read(&mut e[1], &second);
    assert_eq!(got(&e[1], 0, "bad"), Some(bad));
    erase([&e[0], &e[1]]);
}

/// ADR-099: a voice message is a document, on this way too.
#[tokio::test]
async fn a_voice_message_goes_by_file_and_plays() {
    let mut e = two("doc-voice");
    let voice = vec![[5; termchat_core::CALL_VOICE]; 400];
    let good = voice_file::pack(&voice).unwrap();
    let mut bad = good.clone();
    bad[1_000] ^= 1;
    e[0].send_file(0, voice_file::NAME, good.to_vec()).unwrap();
    // Only its start and its size look right.
    e[0].send_file(0, "bad", bad.to_vec()).unwrap();
    e[0].send_file(0, "voice-message.ogg.txt", bytes(500))
        .unwrap();
    let first = file(&mut e[0]);
    read(&mut e[1], &first);
    let row = |x: &Engine, name: &str| {
        let rows = &x.data.contacts[0].messages;
        let of = |m: &Msg| m.file.as_ref().is_some_and(|f| f.name == name);
        rows.iter().position(of).unwrap()
    };
    let playable = |x: &Engine| files(x).iter().map(|f| f.playable()).collect::<Vec<_>>();
    assert_eq!(playable(&e[1]), [Some(400), Some(400), None]);
    let at = row(&e[1], voice_file::NAME);
    assert_eq!(*e[1].play_voice(0, at).unwrap(), voice);
    assert_eq!(files(&e[1])[0].voice, VoiceMark::New);
    e[1].voice_heard(0, at);
    assert_eq!(files(&e[1])[0].voice, VoiceMark::Heard);
    assert_eq!(*e[1].play_voice(0, at).unwrap(), voice, "again");
    for name in ["bad", "voice-message.ogg.txt"] {
        let at = row(&e[1], name);
        assert!(e[1].play_voice(0, at).is_err(), "{name}");
    }
    let mine = row(&e[0], voice_file::NAME);
    assert!(e[0].play_voice(0, mine).is_err(), "our own");
    e[1].discard_file(0, at);
    assert!(e[1].play_voice(0, at).is_err());
    assert_eq!(playable(&e[1])[0], None);
}
