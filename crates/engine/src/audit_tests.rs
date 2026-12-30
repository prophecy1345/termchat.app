//! Regressions found by the audit of 2026-12-23, by its numbers.

use super::near::tests::{Net, befriend, chat, offline, pump, texts};
use super::*;

fn with(x: &Engine) -> usize {
    let contacts = x.data.contacts.iter();
    contacts.clone().position(|c| !c.notes).unwrap()
}

/// 1: a document half given to a link that never came up. After a restart it
/// said `Sent`, and the contact had nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_document_cut_by_a_restart_arrives_whole() {
    let net = Net::new("audit-file").await;
    let mut e = vec![net.engine("alice"), net.engine("bob")];
    befriend(&mut e, 0, 1).await;
    let (a, b) = (e[0].me(), e[1].me());
    let bytes: Vec<u8> = (0..700_000u32).map(|n| (n % 251) as u8).collect();
    for round in 0..2 {
        // The second time bob has the beginning.
        let name = format!("plan{round}.bin");
        if round == 0 {
            net.off();
            pump(&mut e, offline).await;
        }
        let i = with(&e[0]);
        e[0].send_file(i, &name, bytes.clone()).unwrap();
        let done = |x: &Engine| {
            let file = |m: &Msg| m.file.as_ref().filter(|f| f.name == name).map(|f| f.done);
            chat(x, b).messages.iter().find_map(file).unwrap_or(0)
        };
        pump(&mut e, |e| done(&e[0]) > 5).await;
        if round == 1 {
            let begun = |m: &Msg| m.file.as_ref().is_some_and(|f| f.name == name);
            pump(&mut e, |e| chat(&e[1], a).messages.iter().any(begun)).await;
        }
        assert!(done(&e[0]) < 40, "all of it went already");
        e[0].persist();
        drop(e.remove(0));
        let mut again = net.restart("alice");
        again.set_nearby(false);
        e.insert(0, again);
        net.on(&e);
        let whole = |m: &Msg| {
            (m.file.as_ref()).is_some_and(|f| f.name == name && f.data.as_ref() == Some(&bytes))
        };
        let sent =
            |m: &Msg| m.status == Status::Sent && m.file.as_ref().is_some_and(|f| f.name == name);
        pump(&mut e, |e| {
            let sent = chat(&e[0], b).messages.iter().any(sent);
            let whole = chat(&e[1], a).messages.iter().any(whole);
            sent && whole
        })
        .await;
    }
}

fn file(id: u32, mine: bool, large: Option<data::Large>) -> Msg {
    let mut m = Msg::default();
    (m.mine, m.unfetched, m.at) = (mine, !mine, 100);
    m.text = format!("f{id}");
    m.status = if mine { Status::Sent } else { Status::Received };
    m.file = Some(FileMsg {
        id,
        name: format!("f{id}"),
        size: 4,
        done: 1,
        data: large.is_none().then(|| vec![1; 4]),
        large,
        picture: false,
        book: false,
        voice: Default::default(),
        carry: None,
        device: None,
    });
    m
}

/// 5: "on its way" is what still moves, not what was offered or declined.
#[test]
fn a_document_on_request_stays_while_it_moves() {
    let large = |held, wanted, stopped| {
        Some(data::Large {
            held,
            wanted,
            stopped,
            ..Default::default()
        })
    };
    let of = |mine, large, done| {
        let mut m = file(1, mine, large);
        if let Some(f) = &mut m.file {
            (f.size, f.done) = (3 << 20, done);
        }
        on_its_way(&m)
    };
    // Ours: offered, being taken, all of it there, declined.
    assert!(of(true, large(true, false, false), 0));
    assert!(of(true, large(true, true, false), 9));
    assert!(!of(true, large(false, true, false), 9));
    assert!(!of(true, large(false, false, true), 0));
    // Theirs: offered, coming, declined.
    assert!(of(false, large(false, false, false), 0));
    assert!(of(false, large(true, true, false), 3));
    assert!(!of(false, large(false, false, true), 0));
}

/// 6 and 10: two documents of one second both come back, and one that another
/// reader wrote does not.
#[tokio::test(flavor = "multi_thread")]
async fn documents_not_written_come_back_each_by_itself() {
    let net = Net::new("audit-recv").await;
    let mut e = vec![net.engine("alice"), net.engine("bob")];
    befriend(&mut e, 0, 1).await;
    let i = with(&e[0]);
    let ids = |batch: &[(usize, Msg, Fetched)]| -> Vec<u32> {
        let file = |(_, m, _): &(usize, Msg, Fetched)| m.file.as_ref().map(|f| f.id);
        batch.iter().filter_map(file).collect()
    };
    e[0].take_new(None);
    e[0].data.contacts[i]
        .messages
        .extend([file(41, false, None), file(42, false, None)]);
    let batch = e[0].take_new(None);
    assert_eq!(ids(&batch), [41, 42]);
    e[0].untake(&batch);
    let batch = e[0].take_new(None);
    assert_eq!(ids(&batch), [41, 42]);
    e[0].untake(&batch[1..]);
    assert_eq!(ids(&e[0].take_new(None)), [42]);
    assert!(ids(&e[0].take_new(None)).is_empty());

    // One reader wrote it, the other could not: in either order.
    for (id, written_first) in [(41, true), (42, false)] {
        let row = |x: &Engine| x.file_row(i, id).unwrap();
        if written_first {
            let at = row(&e[0]);
            e[0].discard_file(i, at);
            e[0].keep_file(i, id);
        } else {
            e[0].keep_file(i, id);
            let at = row(&e[0]);
            e[0].discard_file(i, at);
        }
    }
    e[0].offer_kept();
    assert!(ids(&e[0].take_new(None)).is_empty());
    // The only reader could not: the next one gets it.
    e[0].data.contacts[i].messages.push(file(43, false, None));
    assert_eq!(ids(&e[0].take_new(None)), [43]);
    e[0].keep_file(i, 43);
    assert!(ids(&e[0].take_new(None)).is_empty());
    e[0].offer_kept();
    assert_eq!(ids(&e[0].take_new(None)), [43]);
}

/// 7: what no relay answered yet goes on when all connections are made anew.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_outlives_a_change_of_connections() {
    let net = Net::new("audit-relink").await;
    let mut e = vec![net.engine("alice"), net.engine("bob")];
    befriend(&mut e, 0, 1).await;
    let (a, b) = (e[0].me(), e[1].me());
    let i = with(&e[0]);
    for (n, shared) in [true, false].into_iter().enumerate() {
        net.off();
        pump(&mut e, offline).await;
        let text = format!("before {n}");
        e[0].send(i, &text).unwrap();
        assert!(matches!(
            chat(&e[0], b).messages.last().unwrap().status,
            Status::Sending(_)
        ));
        e[0].set_shared_link(shared).unwrap();
        // And once more before any of it could go.
        e[0].set_shared_link(!shared).unwrap();
        e[0].set_shared_link(shared).unwrap();
        net.on(&e);
        pump(&mut e, |e| {
            texts(&e[1], a).contains(&text.as_str())
                && chat(&e[0], b).messages.last().unwrap().status == Status::Sent
        })
        .await;
    }
    assert_eq!(texts(&e[1], a).len(), 2);
}

/// 18: a link does not remember every message it ever carried.
#[tokio::test(flavor = "multi_thread")]
async fn a_link_forgets_what_was_taken() {
    let net = Net::new("audit-near").await;
    let mut e = super::near::tests::friends(&net).await;
    let b = e[1].me();
    super::near::tests::meet(&mut e).await;
    for n in 0..30 {
        e[0].send(0, &format!("{n}")).unwrap();
    }
    pump(&mut e, |e| chat(&e[0], b).near.kept.is_empty()).await;
    assert_eq!(e[0].near.sent_to(&b), 0);
}

/// 17: the link still has the vote; a second one under another number would
/// go to everyone too.
#[tokio::test(flavor = "multi_thread")]
async fn a_vote_on_its_way_keeps_its_number() {
    let net = Net::new("audit-vote").await;
    let mut e = vec![net.engine("alice")];
    let g = e[0].create_group("team").unwrap();
    pump(&mut e, |e| {
        e[0].links.keys().any(|l| e[0].group_of_link(l) == Some(g))
    })
    .await;
    let link = e[0].links.keys().find(|l| e[0].group_of_link(l) == Some(g));
    let link = link.unwrap().clone();
    e[0].data.groups[g].poll_outbox_id = Some(5);
    for _ in 0..2 {
        e[0].on_relay((link.clone(), Event::Disconnected));
        assert_eq!(e[0].data.groups[g].poll_outbox_id, Some(5));
    }
}
