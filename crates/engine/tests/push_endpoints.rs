//! ADR-086 (Codex review 2026-12-21, findings 1 and 2), through a real
//! relay and its database.
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only file

use std::path::Path;
use std::time::{Duration, Instant};

use termchat_engine::engine::{Unlocked, restore};
use termchat_engine::{Engine, Setup};
use termchat_relay::db::Db;
use termchat_relay::{Config, Limits};
use tokio::net::TcpListener;

const PASSWORD: &str = "correct horse battery staple violin";
const BACKUP_PASSWORD: &str = "other mellow canyon pebble drift";

async fn start_relay(db: &Path) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://127.0.0.1:{}/", listener.local_addr().unwrap().port());
    let config = Config {
        trust_proxy: false,
        trusted_proxies: Vec::new(),
        db: Some(db.to_owned()),
        reports: None,
        limits: Limits::default(),
    };
    tokio::spawn(termchat_relay::serve(listener, None, config));
    url
}

async fn pump(e: &mut Engine, done: impl Fn(&Engine) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done(e) {
        assert!(Instant::now() < deadline, "timed out");
        while let Ok(ev) = e.events.try_recv() {
            e.on_relay(ev);
        }
        e.tick();
        e.happened.clear();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn open(u: Unlocked) -> Box<Engine> {
    match u {
        Unlocked::Open(e) => e,
        Unlocked::Wiped => panic!("wiped"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn push_off_and_restores_reach_the_relay() {
    let dir = std::env::temp_dir().join(format!("termchat-push-adr086-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let url = start_relay(&dir.join("relay.db")).await;
    let setup = Setup {
        relay_url: &url,
        onion_url: None,
        tor: false,
        nickname: "alice",
        password: PASSWORD,
    };
    let state = dir.join("alice");
    let mut a = Engine::setup(&state, &setup).unwrap();
    pump(&mut a, |e| e.data.invite_queue.is_some()).await;
    // The relay made its database by now.
    let db = Db::open(Some(&dir.join("relay.db"))).unwrap();
    let queue = a.data.invite_queue.as_ref().unwrap().recv_id;
    let g = a.create_group("g").unwrap();
    pump(&mut a, |e| e.data.groups[g].reader.is_some()).await;
    let reader = a.data.groups[g].reader.as_ref().unwrap().recv_id;
    let group = a.data.groups[g].id;
    let endpoint = |db: &Db| db.push(&queue).unwrap();
    let reader_push = |db: &Db| db.push(&reader).unwrap();
    let me = a.me();

    // Finding 2: "off" while the link is down reaches the relay at connect,
    // for an identity and a group reader alike.
    a.set_push(&me, Some("https://push.invalid/a".into()));
    a.set_group_push(&group, Some("https://push.invalid/g".into()));
    pump(&mut a, |_| {
        endpoint(&db).is_some() && reader_push(&db).is_some()
    })
    .await;
    drop(a);
    let mut a = open(Engine::unlock(&state, PASSWORD.as_bytes()).unwrap());
    a.set_push(&me, None);
    a.set_group_push(&group, None);
    pump(&mut a, |_| {
        endpoint(&db).is_none() && reader_push(&db).is_none()
    })
    .await;

    // Finding 1: a restored backup carries no endpoint, and its first
    // connect drops the one the relay still holds.
    a.set_push(&me, Some("https://push.invalid/b".into()));
    pump(&mut a, |_| endpoint(&db).is_some()).await;
    let backup = dir.join("backup");
    a.backup(&backup, BACKUP_PASSWORD, None).unwrap();
    drop(a);
    let mut b = open(restore(&dir.join("alice-new"), &backup, BACKUP_PASSWORD.as_bytes()).unwrap());
    assert!(b.data.push.is_none());
    pump(&mut b, |_| endpoint(&db).is_none()).await;
    drop(b);
    let _ = std::fs::remove_dir_all(&dir);
}
