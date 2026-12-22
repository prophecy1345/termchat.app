//! ADR-084: roster members prove their Curve25519 key (finding F-571f of
//! the 2026-12-21 review), through a real relay.
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only file

use std::panic::Location;
use std::path::Path;
use std::time::{Duration, Instant};

use termchat_core::proto::{Identity, RosterMember};
use termchat_engine::engine::Unlocked;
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

/// Two 15 s waits for a member's key (`RECLAIM_AFTER`) fit in the deadline.
#[track_caller]
fn pump(e: &mut [Box<Engine>], done: impl Fn(&[Box<Engine>]) -> bool) -> impl Future<Output = ()> {
    let step = Location::caller();
    let deadline = Instant::now() + Duration::from_secs(60);
    async move {
        while !done(e) {
            assert!(Instant::now() < deadline, "timed out: {step}");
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
}

async fn settle(e: &mut [Box<Engine>]) {
    let until = Instant::now() + Duration::from_millis(800);
    pump(e, |_| Instant::now() > until).await;
}

/// `a` adds `b`'s invite and `b` accepts.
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
    let dir = std::env::temp_dir().join(format!("termchat-adr084-{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Group `name` of engine `x`.
fn group(x: &Engine, name: &str) -> Option<usize> {
    x.data
        .groups
        .iter()
        .position(|g| g.name() == name && !g.left)
}

fn said(x: &Engine, name: &str, text: &str) -> bool {
    group(x, name).is_some_and(|g| x.data.groups[g].messages.iter().any(|m| m.text == text))
}

fn members(x: &Engine, name: &str) -> usize {
    group(x, name).map_or(0, |g| x.data.groups[g].members().len())
}

fn waiting(x: &Engine, name: &str) -> Vec<[u8; 32]> {
    group(x, name).map_or_else(Vec::new, |g| x.data.groups[g].waiting.clone())
}

/// `admin` makes group `name` and invites `who`, who accept.
async fn group_of(e: &mut [Box<Engine>], admin: usize, name: &str, who: &[usize]) {
    let g = e[admin].create_group(name).unwrap();
    pump(e, |e| e[admin].data.groups[g].reader.is_some()).await;
    for &w in who {
        let i = e[admin].index(&e[w].me()).unwrap();
        e[admin].invite_to_group(g, i).unwrap();
    }
    pump(e, |e| {
        who.iter().all(|&w| {
            e[w].data
                .group_invites
                .iter()
                .any(|i| i.roster.name == name)
        })
    })
    .await;
    for &w in who {
        let n = e[w]
            .data
            .group_invites
            .iter()
            .position(|i| i.roster.name == name)
            .unwrap();
        e[w].accept_group(n).unwrap();
    }
    let n = who.len() + 1;
    pump(e, |e| {
        std::iter::once(admin)
            .chain(who.iter().copied())
            .all(|x| members(&e[x], name) == n && waiting(&e[x], name).is_empty())
    })
    .await;
}

/// F-571f: Mallory's roster names Bob with her Curve25519 key, with no proof
/// or a forged one. The victim never stores it; in a group with the real Bob,
/// Bob's own key is the one held, and Bob reads.
#[tokio::test(flavor = "multi_thread")]
async fn a_planted_roster_key_is_never_stored() {
    const ALICE: usize = 0;
    const BOB: usize = 1;
    const VICTIM: usize = 2;
    const MALLORY: usize = 3;
    let url = start_relay().await;
    let dir = dir_for("plant");
    let mut e = vec![
        engine(&dir, "alice", &url),
        engine(&dir, "bob", &url),
        engine(&dir, "victim", &url),
        engine(&dir, "mallory", &url),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e).await;
    befriend(&mut e, VICTIM, MALLORY).await;
    befriend(&mut e, VICTIM, ALICE).await;
    befriend(&mut e, BOB, ALICE).await;
    let bob = e[BOB].core().identity();
    let mallory = e[MALLORY].core().identity();

    // Mallory's group names Bob with her own Curve25519 key, no proof yet.
    let g = e[MALLORY].create_group("trap").unwrap();
    pump(&mut e, |e| e[MALLORY].data.groups[g].reader.is_some()).await;
    {
        let m = &mut e[MALLORY];
        let roster = m.data.groups[g].roster.as_mut().unwrap();
        roster.members.push(RosterMember {
            ed25519: bob.ed25519,
            curve25519: mallory.curve25519,
            nickname: "bob".into(),
            reader: [9; 16],
        });
        roster.no += 1;
        let bytes = roster.signed_bytes();
        let signature = m.core().sign_roster(&bytes);
        m.data.groups[g].roster.as_mut().unwrap().signature = signature;
    }
    let i = e[MALLORY].index(&e[VICTIM].me()).unwrap();
    e[MALLORY].invite_to_group(g, i).unwrap();
    pump(&mut e, |e| !e[VICTIM].data.group_invites.is_empty()).await;
    e[VICTIM].accept_group(0).unwrap();
    pump(&mut e, |e| {
        members(&e[VICTIM], "trap") == 3 && waiting(&e[VICTIM], "trap").contains(&bob.ed25519)
    })
    .await;
    assert_eq!(e[VICTIM].core().curve_of(&bob.ed25519), None);

    // Forged proofs: Mallory's signature, Bob's signature over his own key,
    // a zero and a broken one. Each rides a new roster; none is kept.
    let mut broken = bob.signature;
    broken[5] ^= 1;
    let forged = [
        Identity {
            ed25519: bob.ed25519,
            ..mallory.clone()
        },
        Identity {
            curve25519: mallory.curve25519,
            ..bob.clone()
        },
        Identity {
            curve25519: mallory.curve25519,
            signature: [0; 64],
            ..bob.clone()
        },
        Identity {
            curve25519: mallory.curve25519,
            signature: broken,
            ..bob.clone()
        },
    ];
    for (n, f) in forged.into_iter().enumerate() {
        e[MALLORY].data.groups[g].proofs = vec![f];
        let timer = 60 * (n as u32 + 1);
        e[MALLORY].set_group_timer(g, Some(timer)).unwrap();
        pump(&mut e, |e| {
            group(&e[VICTIM], "trap")
                .is_some_and(|t| e[VICTIM].data.groups[t].timer() == Some(timer))
        })
        .await;
        settle(&mut e).await;
        assert_eq!(e[VICTIM].core().curve_of(&bob.ed25519), None, "forged {n}");
        assert!(waiting(&e[VICTIM], "trap").contains(&bob.ed25519));
    }

    // Alice's group with the real Bob: his proof comes, his key is held.
    group_of(&mut e, ALICE, "real", &[BOB, VICTIM]).await;
    assert_eq!(
        e[VICTIM].core().curve_of(&bob.ed25519),
        Some(bob.curve25519)
    );
    let real = group(&e[BOB], "real").unwrap();
    e[BOB].send_group(real, "bob here").unwrap();
    pump(&mut e, |e| said(&e[VICTIM], "real", "bob here")).await;
    // Mallory's entry still names her key: it stays unproven in her group.
    assert!(waiting(&e[VICTIM], "trap").contains(&bob.ed25519));
    drop(e);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A member listed before ADR-084 waits until its own proof comes; every
/// member holds every proof, so a new main admin has them all.
#[tokio::test(flavor = "multi_thread")]
async fn an_old_member_catches_up_and_a_handover_keeps_proofs() {
    const ALICE: usize = 0;
    const BOB: usize = 1;
    const CAROL: usize = 2;
    let url = start_relay().await;
    let dir = dir_for("catchup");
    let mut e = vec![
        engine(&dir, "alice", &url),
        engine(&dir, "bob", &url),
        engine(&dir, "carol", &url),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e).await;
    befriend(&mut e, BOB, ALICE).await;
    befriend(&mut e, CAROL, ALICE).await;
    group_of(&mut e, ALICE, "club", &[BOB, CAROL]).await;
    let ids: Vec<Identity> = e.iter().map(|x| x.core().identity()).collect();
    // The invite path gave every member everyone's proof.
    for x in [BOB, CAROL] {
        for (n, id) in ids.iter().enumerate() {
            if n != x {
                assert!(e[x].data.groups[0].proofs.contains(id), "{x} holds {n}");
            }
        }
    }

    // Carol as if listed before ADR-084: nobody holds her proof, and Bob
    // never stored her key.
    let carol = ids[CAROL].ed25519;
    for x in e.iter_mut() {
        x.data.groups[0].proofs.retain(|p| p.ed25519 != carol);
    }
    e[BOB].core().remove_contact(&carol);
    e[ALICE].set_group_timer(0, Some(3600)).unwrap();
    pump(&mut e, |e| waiting(&e[BOB], "club").contains(&carol)).await;
    assert_eq!(e[BOB].core().curve_of(&carol), None);

    // Carol starts again: she offers her proof once, Alice passes it on.
    e[CAROL].persist();
    e[CAROL] = match Engine::unlock(&dir.join("carol"), PASSWORD.as_bytes()).unwrap() {
        Unlocked::Open(x) => x,
        _ => panic!("carol's state"),
    };
    pump(&mut e, |e| waiting(&e[BOB], "club").is_empty()).await;
    assert_eq!(e[BOB].core().curve_of(&carol), Some(ids[CAROL].curve25519));
    e[CAROL].send_group(0, "carol again").unwrap();
    pump(&mut e, |e| said(&e[BOB], "club", "carol again")).await;

    // Alice hands the group to Carol: Carol already holds every proof.
    e[ALICE].hand_over_group(0, &carol, false).unwrap();
    pump(&mut e, |e| {
        e[CAROL].data.groups[0].is_admin()
            && e[CAROL].data.groups[0].moving.is_none()
            && e.iter()
                .all(|x| x.data.groups[0].main_admin() == Some(carol))
    })
    .await;
    for n in [ALICE, BOB] {
        assert!(e[CAROL].data.groups[0].proofs.contains(&ids[n]));
    }
    e[CAROL].set_group_timer(0, Some(60)).unwrap();
    pump(&mut e, |e| {
        e.iter()
            .all(|x| x.data.groups[0].timer() == Some(60) && x.data.groups[0].waiting.is_empty())
    })
    .await;
    drop(e);
    let _ = std::fs::remove_dir_all(&dir);
}

/// ADR-084, section 4: a proven key replaces a member entry and says so; a
/// contact's key never changes, the mismatch is said in the group.
#[tokio::test(flavor = "multi_thread")]
async fn a_proven_key_replaces_a_member_entry_not_a_contact() {
    const ALICE: usize = 0;
    const BOB: usize = 1;
    const CAROL: usize = 2;
    let url = start_relay().await;
    let dir = dir_for("conflict");
    let mut e = vec![
        engine(&dir, "alice", &url),
        engine(&dir, "bob", &url),
        engine(&dir, "carol", &url),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e).await;
    befriend(&mut e, BOB, ALICE).await;
    befriend(&mut e, CAROL, ALICE).await;
    group_of(&mut e, ALICE, "club", &[BOB, CAROL]).await;
    let (alice, carol) = (e[ALICE].core().identity(), e[CAROL].core().identity());

    // Bob holds a stale member entry for Carol: her proven key wins.
    e[BOB].core().remove_contact(&carol.ed25519);
    e[BOB].core().add_member(carol.ed25519, [7; 32]).unwrap();
    e[ALICE].set_group_timer(0, Some(3600)).unwrap();
    // Alice too must hear her own change before she may make the next one.
    pump(&mut e, |e| {
        said(&e[BOB], "club", "carol's key changed")
            && e[ALICE].data.groups[0].unconfirmed.is_none()
    })
    .await;
    assert_eq!(
        e[BOB].core().curve_of(&carol.ed25519),
        Some(carol.curve25519)
    );

    // Bob's contact Alice, held with another key: it stays, the group says so.
    e[BOB].core().remove_contact(&alice.ed25519);
    e[BOB].core().add_from_primary(alice.ed25519, [8; 32]);
    e[ALICE].set_group_timer(0, Some(60)).unwrap();
    pump(&mut e, |e| {
        said(
            &e[BOB],
            "club",
            "alice's key in this group differs from your contact's",
        )
    })
    .await;
    assert_eq!(e[BOB].core().curve_of(&alice.ed25519), Some([8; 32]));
    drop(e);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A join code and an invite give proofs without a step of their own.
#[tokio::test(flavor = "multi_thread")]
async fn a_code_joiner_and_an_invitee_are_proven() {
    const ALICE: usize = 0;
    const BOB: usize = 1;
    const CAROL: usize = 2;
    let url = start_relay().await;
    let dir = dir_for("code");
    let mut e = vec![
        engine(&dir, "alice", &url),
        engine(&dir, "bob", &url),
        engine(&dir, "carol", &url),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e).await;
    befriend(&mut e, CAROL, ALICE).await;
    group_of(&mut e, ALICE, "open", &[CAROL]).await;
    let code = e[ALICE].issue_group_code(0).unwrap();
    e[BOB].join_group_with_code(&code, "robert").unwrap();
    pump(&mut e, |e| {
        e.iter()
            .all(|x| members(x, "open") == 3 && waiting(x, "open").is_empty())
    })
    .await;
    let (bob, carol) = (e[BOB].core().identity(), e[CAROL].core().identity());
    assert!(e[ALICE].data.groups[0].proofs.contains(&bob));
    assert_eq!(e[CAROL].core().curve_of(&bob.ed25519), Some(bob.curve25519));
    assert_eq!(
        e[BOB].core().curve_of(&carol.ed25519),
        Some(carol.curve25519)
    );
    e[BOB].send_group(0, "from the code").unwrap();
    e[CAROL].send_group(0, "from the invite").unwrap();
    pump(&mut e, |e| {
        said(&e[CAROL], "open", "from the code") && said(&e[BOB], "open", "from the invite")
    })
    .await;
    drop(e);
    let _ = std::fs::remove_dir_all(&dir);
}
