//! ADR-082: who gets "Add to authorized_keys" for an SSH key in a message.

use crate::common::{engine, pump_two as pump, settle_two as settle, start_relay};

use termchat_engine::Engine;
use termchat_engine::engine::NOTES_KEY;
use termchat_engine::ssh::Offer;

const KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAII2Iasfo7+3nM55javU7sVWd2KzuQIHoyo5mFi+SDHvU bob@laptop";

/// Chat `i`'s message with `text`, if it arrived.
fn at(e: &Engine, i: usize, text: &str) -> Option<usize> {
    e.data.contacts[i]
        .messages
        .iter()
        .position(|m| m.text == text)
}

fn peer(e: &Engine) -> usize {
    e.data.contacts.iter().position(|c| !c.notes).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn keys_are_offered_only_from_verified_contacts_and_notes() {
    let dir = std::env::temp_dir().join(format!("termchat-ssh-{}", std::process::id()));
    let url = start_relay().await;
    std::fs::create_dir_all(&dir).unwrap();
    let mut alice = engine(&dir, "alice", &url);
    let mut bob = engine(&dir, "bob", &url);
    pump(&mut alice, &mut bob, |a, _| a.data.invite_queue.is_some()).await;
    settle(&mut alice, &mut bob).await;
    bob.add(&alice.invite().unwrap(), false).unwrap();
    pump(&mut alice, &mut bob, |a, _| {
        a.data.contacts.iter().any(|c| !c.notes)
    })
    .await;
    settle(&mut alice, &mut bob).await;

    // A request: nothing, not even the way to verify.
    let (a, b) = (peer(&alice), peer(&bob));
    let knock = format!("hello\n{KEY}");
    bob.send(b, &knock).unwrap();
    settle(&mut alice, &mut bob).await;
    // A request's text may wait for the accept; while it is a request, never.
    assert!(
        alice
            .signature_contact(&alice.data.contacts[a].key)
            .is_none()
    );
    if let Some(m) = at(&alice, a, &knock) {
        assert_eq!(alice.ssh_offer(a, m), Offer::None);
    }

    alice.accept(a);
    pump(&mut alice, &mut bob, |a, b| {
        a.rich(peer(a)) && b.rich(peer(b))
    })
    .await;
    let text = format!("my laptop:\n{KEY}");
    bob.send(b, &text).unwrap();
    pump(&mut alice, &mut bob, |a, _| at(a, peer(a), &text).is_some()).await;
    let m = at(&alice, a, &text).unwrap();
    assert_eq!(alice.ssh_offer(a, m), Offer::Verify);

    alice.edit(a, |c| c.verified = true);
    let Offer::Keys(keys) = alice.ssh_offer(a, m) else {
        panic!("a verified contact's key is offered");
    };
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].line(), KEY);
    // Our own message to them is not theirs to vouch for.
    alice.send(a, KEY).unwrap();
    assert_eq!(alice.ssh_offer(a, at(&alice, a, KEY).unwrap()), Offer::None);
    // Plain text offers nothing, out-of-range rows neither.
    bob.send(b, "no keys here").unwrap();
    pump(&mut alice, &mut bob, |a, _| {
        at(a, peer(a), "no keys here").is_some()
    })
    .await;
    assert_eq!(
        alice.ssh_offer(a, at(&alice, a, "no keys here").unwrap()),
        Offer::None
    );
    assert_eq!(alice.ssh_offer(a, usize::MAX), Offer::None);
    assert_eq!(alice.ssh_offer(usize::MAX, 0), Offer::None);

    // Notes: our own devices, our own keys.
    let n = alice.index(&NOTES_KEY).unwrap();
    alice.send(n, KEY).unwrap();
    assert!(matches!(
        alice.ssh_offer(n, at(&alice, n, KEY).unwrap()),
        Offer::Keys(_)
    ));
    let _ = std::fs::remove_dir_all(&dir);
}
