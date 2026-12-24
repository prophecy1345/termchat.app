//! ADR-089: a page belongs to the source that opened it, through a real
//! daemon and a real `termchat hook`.

use super::*;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpStream, UnixStream};

/// One request on the daemon's socket, as `hook` sends it.
async fn call(home: &Path, request: Value) -> Value {
    let mut stream = UnixStream::connect(home.join("daemon.sock")).await.unwrap();
    stream
        .write_all(format!("{request}\n").as_bytes())
        .await
        .unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).await.unwrap();
    serde_json::from_str(&line).unwrap()
}

async fn page(home: &Path, source: &Value, key: &str, text: &str) -> String {
    let v = call(
        home,
        json!({ "cmd": "page", "to": ["alice"], "text": text, "key": key,
                "wait": false, "source": source }),
    )
    .await;
    v["page"].as_str().unwrap().to_string()
}

/// `POST /ops` with one alert per name; the status code.
async fn post(at: &str, token: &str, status: &str, names: &[String]) -> u16 {
    let alerts: Vec<Value> = names
        .iter()
        .map(|n| json!({ "status": status, "fingerprint": n, "labels": { "alertname": n } }))
        .collect();
    let body = json!({ "status": status, "alerts": alerts }).to_string();
    let mut stream = TcpStream::connect(at).await.unwrap();
    let head = format!(
        "POST /ops HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    stream
        .write_all(format!("{head}{body}").as_bytes())
        .await
        .unwrap();
    let mut out = String::new();
    stream.read_to_string(&mut out).await.unwrap();
    out.split(' ').nth(1).unwrap().parse().unwrap()
}

/// How many messages alice got that start with `prefix`.
fn count(e: &Engine, prefix: &str) -> usize {
    let messages = &e.data.contacts[0].messages;
    messages
        .iter()
        .filter(|m| !m.mine && m.text.starts_with(prefix))
        .count()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_belongs_to_the_source_that_opened_it() {
    // Well over a hundred messages to one queue; the default is one a second.
    let url = start_relay_with(Limits {
        sends_per_queue: termchat_relay::Rate {
            burst: 1000.0,
            per_sec: 100.0,
        },
        ..Limits::default()
    })
    .await;
    let dir = tmp("paging");
    let pw = secret(&dir, PASSWORD, 0o600);
    let engine = |name| {
        Engine::setup(
            &dir.join(name).join("state"),
            &Setup {
                relay_url: &url,
                onion_url: None,
                tor: false,
                nickname: name,
                password: PASSWORD,
            },
        )
        .unwrap()
    };
    let (mut box_, mut alice) = (engine("box"), engine("alice"));
    pair(&mut box_, &mut alice).await;
    drop(box_);
    let home = dir.join("box");
    let start = |args: &[&str]| {
        Reap(
            Command::new(env!("CARGO_BIN_EXE_termchat"))
                .env("TERMCHAT_HOME", &home)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        )
    };
    let _daemon = start(&["daemon", "--password-file", pw.to_str().unwrap()]);
    pump(&mut alice, |_| home.join("daemon.sock").exists()).await;

    // One key, four sources: a route, its neighbour, another hook, the CLI.
    let sources = [
        json!(["127.0.0.1:1", "ops"]),
        json!(["127.0.0.1:1", "web"]),
        json!(["127.0.0.1:2", "ops"]),
        Value::Null,
    ];
    for (i, source) in sources.iter().enumerate() {
        assert_eq!(
            page(&home, source, "k", &format!("page {i}")).await,
            "opened"
        );
    }
    pump(&mut alice, |e| count(e, "page ") == 4).await;
    assert_eq!(count(&alice, "Still firing"), 0);
    assert_eq!(page(&home, &json!("ops"), "k", "odd").await, "invalid");

    // Resolved by its own source only, and only once.
    let resolve = |i: usize| {
        call(
            &home,
            json!({ "cmd": "resolve", "key": "k", "source": sources[i] }),
        )
    };
    assert_eq!(resolve(0).await["ok"], true);
    assert_eq!(resolve(0).await["code"], 3);

    // Its code ends that page alone; the others still fire.
    let messages = &alice.data.contacts[0].messages;
    let paged = messages
        .iter()
        .find(|m| m.text.starts_with("page 2"))
        .unwrap();
    let (_, code) = paged.text.split_once("\"ack ").unwrap();
    let ack = format!("ack {}", &code[..16]);
    alice.send(0, &ack).unwrap();
    pump(&mut alice, |e| count(e, "Acknowledged: page 2") == 1).await;
    // Audit 2026-12-24 (before 0.95.0), finding 16: who waits on it hears.
    let again = json!({ "cmd": "page", "to": ["alice"], "text": "x", "key": "k",
                        "wait": true, "source": sources[2] });
    let known = tokio::time::timeout(std::time::Duration::from_secs(5), call(&home, again));
    assert_eq!(known.await.unwrap()["page"], "acknowledged");
    for (i, source) in sources.iter().enumerate().skip(1) {
        page(&home, source, "k", &format!("again {i}")).await;
    }
    pump(&mut alice, |e| count(e, "Still firing (2): page 3") == 1).await;
    assert_eq!(count(&alice, "Still firing (2): page 1"), 1);
    assert_eq!(count(&alice, "Still firing (2): page 2"), 0);
    assert_eq!(count(&alice, "Acknowledged"), 1);
    assert_eq!(count(&alice, "Resolved after"), 1);
    assert_eq!(count(&alice, "again"), 0);

    // A full hook, over both its routes, leaves room for the others.
    for n in 1..64 {
        let source = &sources[n % 2];
        assert_eq!(
            page(&home, source, &format!("f{n}"), "fill").await,
            "opened"
        );
    }
    assert_eq!(page(&home, &sources[0], "more", "x").await, "too_many");
    assert_eq!(page(&home, &sources[1], "more", "x").await, "too_many");
    assert_eq!(page(&home, &sources[2], "more", "x").await, "opened");
    assert_eq!(page(&home, &sources[3], "more", "x").await, "opened");

    // The real hook: a firing alert costs a slot, a resolved one does not.
    let token = "a".repeat(64);
    let token_file = dir.join("token");
    std::fs::rename(secret(&dir, &token, 0o600), &token_file).unwrap();
    let mut hook = start(&[
        "hook",
        "--token-file",
        token_file.to_str().unwrap(),
        "--listen",
        "127.0.0.1:0",
        "--route",
        "ops=page:alice",
    ]);
    let mut log = std::io::BufReader::new(hook.stderr.take().unwrap());
    let mut ready = String::new();
    std::io::BufRead::read_line(&mut log, &mut ready).unwrap();
    let (_, at) = ready.split_once("listening on ").unwrap();
    let (at, _) = at.split_once(',').unwrap();
    // Read on, so the hook never waits to write its log.
    std::thread::spawn(move || std::io::copy(&mut log, &mut std::io::sink()));
    let names = |p: &str, n: usize| (0..n).map(|i| format!("{p}{i}")).collect::<Vec<_>>();
    assert_eq!(post(at, &token, "firing", &names("one", 1)).await, 200);
    let foreign = json!({ "cmd": "resolve", "key": "am:one0" });
    assert_eq!(call(&home, foreign).await["code"], 3);
    assert_eq!(post(at, &token, "resolved", &names("one", 1)).await, 200);
    pump(&mut alice, |e| count(e, "Resolved after") == 2).await;
    assert_eq!(post(at, &token, "resolved", &names("gone", 10)).await, 200);
    assert_eq!(post(at, &token, "firing", &names("a", 10)).await, 200);
    assert_eq!(post(at, &token, "firing", &names("b", 10)).await, 200);
    // 23 of 30 taken: ten do not fit and none is paged, seven do.
    assert_eq!(post(at, &token, "firing", &names("late", 10)).await, 503);
    assert_eq!(post(at, &token, "firing", &names("c", 7)).await, 200);
    assert_eq!(post(at, &token, "firing", &names("late", 1)).await, 503);
    pump(&mut alice, |e| count(e, "c6") == 1).await;
    assert_eq!(count(&alice, "late"), 0);
    let _ = std::fs::remove_dir_all(&dir);
}
