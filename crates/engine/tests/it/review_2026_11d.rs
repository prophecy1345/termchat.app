//! Regression tests of review 2026-11d, from its proofs of concept
//! (docs/security/poc/review-2026-11d.rs): each states the safe behaviour,
//! failed on `b5a49c8` (0.28.0) and passes since ADR-042, amendment 4.
//! Finding 4 is in `crates/core/tests/groups.rs`.

use crate::common::{befriend, engine, pump, start_relay};
use std::path::PathBuf;

use termchat_engine::engine::Link;
use termchat_engine::{Engine, Event};
use termchat_proto::{AdminGrant, Body, Envelope, OLM_TYPE_MEGOLM, Roster, ServerFrame};

const ALICE: usize = 0;
const BOB: usize = 1;
const CAROL: usize = 2;

async fn world(name: &str) -> (Vec<Box<Engine>>, String, PathBuf) {
    let url = start_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-11d-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e: Vec<Box<Engine>> = ["alice", "bob", "carol"]
        .iter()
        .map(|n| engine(&dir, n, &url))
        .collect();
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    (e, url, dir)
}

fn admins(e: &Engine) -> Vec<[u8; 32]> {
    e.data
        .groups
        .first()
        .map(|g| g.admin_keys())
        .unwrap_or_default()
}

fn members(e: &Engine) -> usize {
    e.data.groups.first().map_or(0, |g| g.members().len())
}

async fn invite(e: &mut [Box<Engine>], who: usize, invitee: usize) {
    let n = members(&e[who]);
    let i = e[who].index(&e[invitee].me()).unwrap();
    e[who].invite_to_group(0, i).unwrap();
    pump(e, |e| e[invitee].data.group_invites.len() == 1).await;
    e[invitee].accept_group(0).unwrap();
    pump(e, |e| {
        members(&e[who]) == n + 1 && members(&e[invitee]) == n + 1
    })
    .await;
}

/// Alice's group with Bob and Carol, Bob her helper.
async fn group_with_helper(e: &mut [Box<Engine>]) {
    befriend(e, BOB, ALICE).await;
    befriend(e, CAROL, ALICE).await;
    e[ALICE].create_group("family").unwrap();
    pump(e, |e| e[ALICE].data.groups[0].reader.is_some()).await;
    invite(e, ALICE, BOB).await;
    invite(e, ALICE, CAROL).await;
    let bob = e[BOB].me();
    e[ALICE].make_admin(0, &bob).unwrap();
    let want = vec![e[ALICE].me(), bob];
    pump(e, |e| {
        [ALICE, BOB, CAROL].iter().all(|&x| admins(&e[x]) == want)
            && e[BOB].data.groups[0].is_admin()
    })
    .await;
}

/// `body` from `from`'s Megolm session straight into `to`'s group reader.
fn inject(e: &mut [Box<Engine>], url: &str, from: usize, to: usize, body: Body) {
    let gid = e[to].data.groups[0].id;
    let bytes = e[from].core().group_encrypt(gid, body).unwrap();
    let recv_id = e[to].data.groups[0].reader.as_ref().unwrap().recv_id;
    let mut who = [0xff; 32];
    who[..16].copy_from_slice(&gid);
    let link = Link {
        who,
        relay: url.to_owned(),
    };
    let frame = ServerFrame::Deliver {
        recv_id,
        relay_id: u64::MAX - 1,
        envelope: Envelope {
            version: termchat_proto::VERSION,
            olm_type: OLM_TYPE_MEGOLM,
            body: bytes,
        },
    };
    e[to].on_relay((link, Event::Frame(frame)));
}

/// `body` from contact `from` over their chat into `to`'s queue.
fn over_chat(e: &mut [Box<Engine>], url: &str, from: usize, to: usize, body: Body) {
    let (them, me) = (e[to].me(), e[from].me());
    let envelope = e[from].core().encrypt(&them, body).unwrap();
    let i = e[to].index(&me).unwrap();
    let recv_id = e[to].data.contacts[i].mine.as_ref().unwrap().recv_id;
    let link = Link {
        who: me,
        relay: url.to_owned(),
    };
    let frame = ServerFrame::Deliver {
        recv_id,
        relay_id: u64::MAX - 2,
        envelope,
    };
    e[to].on_relay((link, Event::Frame(frame)));
}

fn signed_by_bob(e: &[Box<Engine>], change: &dyn Fn(&mut Roster)) -> Roster {
    let mut r = e[BOB].data.groups[0].roster.clone().unwrap();
    r.no += 1;
    r.admin = e[BOB].me();
    change(&mut r);
    r.signature = e[BOB].core().sign_roster(&r.signed_bytes());
    r
}

/// Finding 1: whoever signed the last admin list stays a "giver" of the
/// queue token for good, also when that list took their own role away.
#[tokio::test(flavor = "multi_thread")]
async fn finding_1_a_former_helper_cannot_replace_the_main_admins_token() {
    let (mut e, url, dir) = world("token").await;
    group_with_helper(&mut e).await;
    let alice = e[ALICE].me();
    let before = e[ALICE].data.groups[0].send_id;
    e[BOB].step_down(0).unwrap();
    pump(&mut e, |e| {
        let g = &e[ALICE].data.groups[0];
        g.send_id != before
            && g.moving.is_none()
            && admins(&e[ALICE]) == vec![alice]
            && e[BOB].data.groups[0].send_id == g.send_id
    })
    .await;
    assert!(!e[BOB].data.groups[0].is_admin());
    let real = e[ALICE].data.groups[0].admin;
    let gid = e[ALICE].data.groups[0].id;
    let forged = Body::GroupAdminKeys {
        group: gid,
        roster_no: 0,
        grant: AdminGrant {
            queue: [0xaa; 16],
            token: [0xbb; 32],
        },
    };
    over_chat(&mut e, &url, BOB, ALICE, forged);
    assert!(
        e[ALICE].data.groups[0].admin == real,
        "a member who is no admin replaced the main admin's queue token"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Finding 2: a helper's roster may only add members, yet nothing bounds
/// its number: after `u64::MAX` no roster can follow, from anyone.
#[tokio::test(flavor = "multi_thread")]
async fn finding_2_a_helper_cannot_take_the_last_roster_number() {
    let (mut e, url, dir) = world("number").await;
    group_with_helper(&mut e).await;
    let last = signed_by_bob(&e, &|r| r.no = u64::MAX);
    for to in [CAROL, ALICE] {
        inject(
            &mut e,
            &url,
            BOB,
            to,
            Body::GroupRoster {
                roster: last.clone(),
            },
        );
    }
    for who in [CAROL, ALICE] {
        let no = e[who].data.groups[0].roster.as_ref().unwrap().no;
        assert!(no < u64::MAX, "the group can never change again");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
