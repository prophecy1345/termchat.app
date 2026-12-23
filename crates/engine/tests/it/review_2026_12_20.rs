//! Code review of 2026-12-20 (docs/security/review-2026-12-20.md), through
//! a real relay.

use crate::common::{befriend, engine, pump, start_roomy_relay as start_relay};

use termchat_engine::Engine;
use termchat_engine::data::{FileMsg, Msg};

fn dir_for(label: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("termchat-r1220-{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Finding 5: a queued document keeps the timer it was queued with, even
/// if the chat's timer changes before it goes out.
#[tokio::test(flavor = "multi_thread")]
async fn a_queued_document_keeps_its_own_timer() {
    let url = start_relay().await;
    let dir = dir_for("timer");
    let mut e = vec![engine(&dir, "alice", &url), engine(&dir, "bob", &url)];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    befriend(&mut e, 0, 1).await;
    let bob = e[0].index(&e[1].me()).unwrap();
    for (name, queued, now) in [
        ("timed.txt", Some(3600), None),
        ("plain.txt", None, Some(3600)),
    ] {
        let file = FileMsg::new(name, 3, Some(b"abc".to_vec()), None).unwrap();
        e[0].data.contacts[bob]
            .messages
            .push(Msg::outgoing_file(file, queued));
        e[0].data.contacts[bob].expires_in = now;
    }
    let alice = e[1].index(&e[0].me()).unwrap();
    let got = |e: &[Box<Engine>], name: &str| {
        e[1].data.contacts[alice]
            .messages
            .iter()
            .find(|m| {
                m.file
                    .as_ref()
                    .is_some_and(|f| f.name == name && f.complete())
            })
            .map(|m| m.expires_at)
    };
    pump(&mut e, |e| {
        got(e, "timed.txt").is_some() && got(e, "plain.txt").is_some()
    })
    .await;
    assert!(got(&e, "timed.txt").unwrap().is_some(), "timer kept");
    assert_eq!(got(&e, "plain.txt").unwrap(), None, "no timer added");
    drop(e);
    let _ = std::fs::remove_dir_all(&dir);
}
