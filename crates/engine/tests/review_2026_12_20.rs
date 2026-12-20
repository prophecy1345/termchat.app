//! Code review of 2026-12-20 (docs/security/review-2026-12-20.md), through
//! a real relay.
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only file

use std::path::Path;
use std::time::{Duration, Instant};

use termchat_engine::data::{FileMsg, Msg};
use termchat_engine::{Engine, Setup};
use termchat_relay::{Config, Limits, Rate};
use tokio::net::TcpListener;

const PASSWORD: &str = "correct horse battery staple violin";

async fn start_relay() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://127.0.0.1:{}/", listener.local_addr().unwrap().port());
    let config = Config {
        trust_proxy: false,
        trusted_proxies: Vec::new(),
        db: None,
        reports: None,
        limits: Limits {
            queues_per_ip: Rate::per(1000.0, 3600.0),
            ..Limits::default()
        },
    };
    tokio::spawn(termchat_relay::serve(listener, None, config));
    url
}

fn engine(dir: &Path, name: &str, url: &str) -> Box<Engine> {
    let setup = Setup {
        relay_url: url,
        onion_url: None,
        tor: false,
        nickname: name,
        password: PASSWORD,
    };
    Engine::setup(&dir.join(name), &setup).unwrap()
}

async fn pump(e: &mut [Box<Engine>], done: impl Fn(&[Box<Engine>]) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done(e) {
        assert!(Instant::now() < deadline, "timed out");
        for x in e.iter_mut() {
            while let Ok(ev) = x.events.try_recv() {
                x.on_relay(ev);
            }
            x.tick();
            x.happened.clear();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// `b` accepts `a`; both have heard each other's level.
async fn befriend(e: &mut [Box<Engine>], a: usize, b: usize) {
    let invite = e[b].invite().unwrap();
    e[a].add(&invite, false).unwrap();
    pump(e, |e| {
        e[b].data.contacts.iter().any(|c| e[b].is_request(&c.key))
    })
    .await;
    let i = e[b]
        .data
        .contacts
        .iter()
        .position(|c| e[b].is_request(&c.key))
        .unwrap();
    e[b].accept(i);
    let (ka, kb) = (e[a].me(), e[b].me());
    pump(e, |e| {
        let knows = |x: &Engine, k| {
            x.index(&k).is_some_and(|i| {
                x.data.contacts[i].understands >= termchat_core::proto::UNDERSTANDS
            })
        };
        knows(&e[a], kb) && knows(&e[b], ka)
    })
    .await;
}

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
