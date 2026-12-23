//! What the tests share: a relay in this process, engines on it, and turns of
//! the crank until something holds.

use std::panic::Location;
use std::path::Path;
use std::time::{Duration, Instant};

use termchat_core::proto::UNDERSTANDS;
use termchat_engine::{Engine, Setup};
use termchat_relay::{Config, Limits, Rate};
use tokio::net::TcpListener;

pub const PASSWORD: &str = "correct horse battery staple violin";
/// Longer than any step takes on a busy machine; a test that hangs still ends.
const PATIENCE: Duration = Duration::from_secs(60);

pub async fn start_relay_with(limits: Limits) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://127.0.0.1:{}/", listener.local_addr().unwrap().port());
    let config = Config {
        trust_proxy: false,
        trusted_proxies: Vec::new(),
        db: None,
        reports: None,
        limits,
    };
    tokio::spawn(termchat_relay::serve(listener, None, config));
    url
}

pub async fn start_relay() -> String {
    start_relay_with(Limits::default()).await
}

/// Every device here comes from 127.0.0.1: one address' queue budget is too
/// small for four devices, their contacts and group moves.
pub async fn start_roomy_relay() -> String {
    start_relay_with(Limits {
        queues_per_ip: Rate::per(1000.0, 3600.0),
        ..Limits::default()
    })
    .await
}

pub fn engine(dir: &Path, name: &str, url: &str) -> Box<Engine> {
    let setup = Setup {
        relay_url: url,
        onion_url: None,
        tor: false,
        nickname: name,
        password: PASSWORD,
    };
    Engine::setup(&dir.join(name), &setup).unwrap()
}

/// Where an engine stands, for a step that never came.
fn dump(n: usize, x: &Engine) {
    for c in &x.data.contacts {
        let texts: Vec<_> = c.messages.iter().map(|m| (&m.text, &m.status)).collect();
        eprintln!(
            "#{n} contact {:?}: mine={} theirs={} request={} offer={} accept={} level={} {texts:?}",
            c.key[0],
            c.mine.is_some(),
            c.theirs.is_some(),
            c.request_pending,
            c.offer_pending,
            c.accept_pending,
            c.understands,
        );
    }
    for g in &x.data.groups {
        let texts: Vec<_> = g.messages.iter().map(|m| (&m.text, &m.status)).collect();
        eprintln!(
            "#{n} group {:?}: members={} admins={} asking={} moving={} left={} outbox={} early={} {texts:?}",
            &g.send_id[..2],
            g.members().len(),
            g.admin_keys().len(),
            g.asking.len(),
            g.moving.is_some(),
            g.left,
            g.outbox.len(),
            g.early.len(),
        );
    }
    eprintln!("#{n} happened {:?}", x.happened);
}

/// Feeds relay events and ticks all engines until `done` holds.
#[track_caller]
pub fn pump(
    e: &mut [Box<Engine>],
    done: impl Fn(&[Box<Engine>]) -> bool,
) -> impl Future<Output = ()> {
    let step = Location::caller();
    async move {
        let deadline = Instant::now() + PATIENCE;
        while !done(e) {
            if Instant::now() >= deadline {
                e.iter().enumerate().for_each(|(n, x)| dump(n, x));
                panic!("timed out: {step}");
            }
            let mut any = false;
            for x in e.iter_mut() {
                while let Ok(ev) = x.events.try_recv() {
                    x.on_relay(ev);
                    any = true;
                }
                x.tick();
                x.happened.clear();
            }
            match any {
                true => tokio::task::yield_now().await,
                false => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        }
    }
}

/// For a while, to see that something does not come.
pub async fn settle(e: &mut [Box<Engine>], ms: u64) {
    let until = Instant::now() + Duration::from_millis(ms);
    pump(e, |_| Instant::now() > until).await;
}

/// `pump` for two, which keeps what `happened`.
#[track_caller]
pub fn pump_two(
    a: &mut Engine,
    b: &mut Engine,
    done: impl Fn(&Engine, &Engine) -> bool,
) -> impl Future<Output = ()> {
    let step = Location::caller();
    async move {
        let deadline = Instant::now() + PATIENCE;
        while !done(a, b) {
            if Instant::now() >= deadline {
                dump(0, a);
                dump(1, b);
                panic!("timed out: {step}");
            }
            tokio::select! {
                Some(ev) = a.events.recv() => a.on_relay(ev),
                Some(ev) = b.events.recv() => b.on_relay(ev),
                () = tokio::time::sleep(Duration::from_millis(50)) => {}
            }
            a.tick();
            b.tick();
        }
    }
}

pub async fn settle_two(a: &mut Engine, b: &mut Engine) {
    let until = Instant::now() + Duration::from_secs(1);
    pump_two(a, b, |_, _| Instant::now() > until).await;
}

/// `a` adds `b`'s invite and `b` accepts; each has heard all the other reads.
pub async fn befriend(e: &mut [Box<Engine>], a: usize, b: usize) {
    let invite = e[b].invite().unwrap();
    e[a].add(&invite, false).unwrap();
    let asks = |x: &Engine| x.data.contacts.iter().position(|c| x.is_request(&c.key));
    pump(e, |e| asks(&e[b]).is_some()).await;
    let i = asks(&e[b]).unwrap();
    e[b].accept(i);
    let (ka, kb) = (e[a].me(), e[b].me());
    pump(e, |e| {
        let knows = |x: &Engine, k| {
            x.index(&k)
                .is_some_and(|i| x.rich(i) && x.data.contacts[i].understands >= UNDERSTANDS)
        };
        knows(&e[a], kb) && knows(&e[b], ka)
    })
    .await;
}
