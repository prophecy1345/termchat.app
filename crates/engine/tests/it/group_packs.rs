//! ADR-069: a group's emoji pack, through a real relay.

use crate::common::{befriend, engine, pump, settle, start_relay};
use std::path::Path;

use termchat_engine::Engine;

pub fn dir_for(label: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("termchat-gpacks-{label}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn garden(version: u32) -> Vec<u8> {
    format!(
        "termchat-emoji-pack 1\nname: garden\nauthor: lin\nversion: {version}\n\n[berry]\n1.\n.1\n"
    )
    .into_bytes()
}

/// Alice runs a group; the listed members join in turn. Everyone is Alice's
/// contact and the others are strangers to each other.
pub async fn group_with(dir: &Path, url: &str, label: &str, first: &[usize]) -> [Box<Engine>; 3] {
    let mut e = [
        engine(dir, &format!("{label}a"), url),
        engine(dir, &format!("{label}b"), url),
        engine(dir, &format!("{label}c"), url),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    settle(&mut e, 1000).await;
    befriend(&mut e, 1, 0).await;
    befriend(&mut e, 2, 0).await;
    let g = e[0].create_group("weekend").unwrap();
    pump(&mut e, |e| e[0].data.groups[0].reader.is_some()).await;
    for &who in first {
        join(&mut e, g, who).await;
    }
    e
}

pub async fn join(e: &mut [Box<Engine>; 3], g: usize, who: usize) {
    let k = e[who].me();
    let i = e[0].index(&k).unwrap();
    e[0].invite_to_group(g, i).unwrap();
    pump(e, |e| e[who].data.group_invites.len() == 1).await;
    e[who].accept_group(0).unwrap();
    let want = e[0].data.groups[0].members().len() + 1;
    pump(e, |e| {
        e.iter()
            .filter(|x| !x.data.groups.is_empty())
            .all(|x| x.data.groups[0].members().len() == want)
    })
    .await;
}

fn pack_of(e: &Engine) -> Option<(String, u32)> {
    e.group_pack(0).map(|p| (p.name, p.version))
}

/// ADR-069: the main admin attaches a pack; everyone in the group draws it
/// there and nowhere else; a member cannot attach; a removal and a second
/// change within a minute behave as the ADR says; the log has the rows.
#[tokio::test(flavor = "multi_thread")]
async fn the_main_admin_attaches_and_detaches_and_members_draw_it() {
    let url = start_relay().await;
    let dir = dir_for("basic");
    let mut e = group_with(&dir, &url, "ba", &[1, 2]).await;
    let (info, _) = e[0].install_emoji_pack(&garden(1)).unwrap();
    let (other, _) = e[1].install_emoji_pack(&garden(1)).unwrap();
    assert!(e[0].group_pack_menu(0));
    assert!(!e[1].group_pack_menu(0), "a member never sees the item");
    assert!(e[1].attach_group_pack(0, &other.hash).is_err());
    let (older, _unknown) = e[0].attach_group_pack(0, &info.hash).unwrap();
    assert_eq!(older, 0);
    assert_eq!(pack_of(&e[0]), Some(("garden".into(), 1)));
    pump(&mut e, |e| e.iter().all(|x| x.group_pack(0).is_some())).await;
    // Carol has no personal pack, and still draws it in this group.
    assert!(e[2].emoji_sprite(":garden/berry:").is_none());
    assert!(e[2].emoji_sprite_in_group(0, ":garden/berry:").is_some());
    assert!(e[2].data.emoji_packs.is_empty());
    // A second change at once is refused; after the wait a removal goes.
    assert!(
        e[0].detach_group_pack(0)
            .unwrap_err()
            .contains("wait a minute")
    );
    e[0].data.groups[0].pack_changed_at = 0;
    // Copy into our own list: once, then nothing.
    let seen = e[2].group_pack(0).unwrap().hash;
    assert!(
        e[2].add_group_pack_to_mine(0, &[0; 64]).is_err(),
        "a pack other than the one looked at is not copied"
    );
    let (_, added) = e[2].add_group_pack_to_mine(0, &seen).unwrap();
    assert!(added);
    assert!(!e[2].add_group_pack_to_mine(0, &seen).unwrap().1);
    assert_eq!(e[2].data.emoji_packs.len(), 1);
    e[0].detach_group_pack(0).unwrap();
    pump(&mut e, |e| e.iter().all(|x| x.group_pack(0).is_none())).await;
    assert!(
        e[1].emoji_sprite_in_group(0, ":garden/berry:").is_some(),
        "Bob's own pack still draws"
    );
    let rows = e[1].group_modlog(0);
    assert!(rows.iter().any(|r| {
        r.action == "attached the group emoji pack"
            && r.subject
                .as_deref()
                .is_some_and(|s| s.starts_with("garden v1 ("))
    }));
    assert!(
        rows.iter()
            .any(|r| r.action == "removed the group emoji pack")
    );
    // Alice's own echo wrote the same rows for her, once it came back.
    pump(&mut e, |e| {
        e[0].group_modlog(0)
            .iter()
            .filter(|r| r.action.contains("emoji pack"))
            .count()
            == 2
    })
    .await;
    assert_eq!(
        e[0].group_modlog(0)
            .iter()
            .filter(|r| r.action.contains("emoji pack"))
            .count(),
        2
    );
    // Nothing reached the feed.
    assert!(
        e[1].data.groups[0]
            .messages
            .iter()
            .all(|m| !m.text.contains("emoji"))
    );
}

/// ADR-069: a body from a member who is not the main admin, a pack that is
/// not canonical, and a seq far ahead change nothing at the others.
#[tokio::test(flavor = "multi_thread")]
async fn forged_writes_from_a_member_or_with_a_bad_pack_are_dropped() {
    let url = start_relay().await;
    let dir = dir_for("forged");
    let mut e = group_with(&dir, &url, "fo", &[1, 2]).await;
    let (info, _) = e[0].install_emoji_pack(&garden(1)).unwrap();
    e[0].attach_group_pack(0, &info.hash).unwrap();
    pump(&mut e, |e| e.iter().all(|x| x.group_pack(0).is_some())).await;
    let gid = e[1].data.groups[0].id;
    let bob = e[1].me();
    let body = |pack| termchat_core::proto::Body::GroupPack {
        group: gid,
        seq: u64::MAX / 2,
        device: bob,
        pack,
    };
    // Bob is no main admin: his removal and his attach are dropped.
    e[1].data.groups[0].outbox.push(body(None));
    e[1].data.groups[0].outbox.push(body(Some(garden(9))));
    // Alice's own device, but a pack that is not canonical, and a far seq.
    let me = e[0].me();
    let alice = |seq, pack| termchat_core::proto::Body::GroupPack {
        group: gid,
        seq,
        device: me,
        pack,
    };
    let mut loose = garden(7);
    loose.extend(b"\n");
    e[0].data.groups[0]
        .outbox
        .push(alice(u64::MAX / 2, Some(garden(8))));
    e[0].data.groups[0]
        .outbox
        .push(alice(u64::MAX / 2 + 1, Some(loose)));
    // Both flush on the next tick; Carol is the witness.
    settle(&mut e, 1000).await;
    settle(&mut e, 1000).await;
    assert_eq!(pack_of(&e[2]), Some(("garden".into(), 1)));
    assert_eq!(pack_of(&e[1]), Some(("garden".into(), 1)));
}

/// ADR-069, section 6: a joining member gets the pack from the main admin
/// once; a member who is not the main admin sends nothing; a rotation does
/// not send it again.
#[tokio::test(flavor = "multi_thread")]
async fn a_newcomer_gets_the_pack_once_from_the_main_admin() {
    let url = start_relay().await;
    let dir = dir_for("catch");
    let mut e = group_with(&dir, &url, "ca", &[1]).await;
    let (info, _) = e[0].install_emoji_pack(&garden(3)).unwrap();
    e[0].attach_group_pack(0, &info.hash).unwrap();
    pump(&mut e, |e| e[1].group_pack(0).is_some()).await;
    join(&mut e, 0, 2).await;
    pump(&mut e, |e| e[2].group_pack(0).is_some()).await;
    let w = e[2].data.groups[0].pack.as_ref().unwrap();
    assert!(!w.broadcast, "it came as a copy");
    assert_eq!(pack_of(&e[2]), Some(("garden".into(), 3)));
    assert_eq!(e[0].data.groups[0].packs_sent.len(), 1);
    assert!(
        e[1].data.groups[0].packs_sent.is_empty(),
        "a member sends none"
    );
    // Settling and a change in the group do not send it again.
    settle(&mut e, 1000).await;
    e[0].data.groups[0].pack_changed_at = 0;
    e[0].detach_group_pack(0).unwrap();
    pump(&mut e, |e| e.iter().all(|x| x.group_pack(0).is_none())).await;
    assert_eq!(e[0].data.groups[0].packs_sent.len(), 1);
    // Leaving erases the pack and its register.
    e[2].leave_group(0).unwrap();
    assert!(e[2].data.groups[0].pack.is_none());
}

/// ADR-069, section 6 and 9: a contact known to be below the level gets no
/// copy, and the group works for them as before.
#[tokio::test(flavor = "multi_thread")]
async fn a_contact_below_the_level_gets_no_copy() {
    let url = start_relay().await;
    let dir = dir_for("older");
    let mut e = group_with(&dir, &url, "ol", &[1]).await;
    let carol = e[2].me();
    let i = e[0].index(&carol).unwrap();
    e[0].data.contacts[i].understands = termchat_core::proto::GROUP_PACK_LEVEL - 1;
    let (info, _) = e[0].install_emoji_pack(&garden(1)).unwrap();
    e[0].attach_group_pack(0, &info.hash).unwrap();
    pump(&mut e, |e| e[1].group_pack(0).is_some()).await;
    join(&mut e, 0, 2).await;
    settle(&mut e, 1000).await;
    assert!(e[0].data.groups[0].packs_sent.is_empty());
    assert!(e[2].group_pack(0).is_none());
}
