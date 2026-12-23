//! ADR-072 and ADR-074: mention labels and channels of a group, through a
//! real relay.

use crate::common::{pump, settle, start_relay};
use crate::group_packs::{dir_for, group_with, join};

#[tokio::test(flavor = "multi_thread")]
async fn mention_labels_reach_a_new_reader_once_then_clear_for_everyone() {
    let url = start_relay().await;
    let dir = dir_for("labels");
    let mut e = group_with(&dir, &url, "la", &[1]).await;
    let bob = e[1].me();
    let cy = e[2].me();
    e[0].set_member_labels(0, &bob, "backend").unwrap();
    pump(&mut e, |e| {
        e[..2]
            .iter()
            .all(|x| x.data.groups[0].labels_heard.is_some())
    })
    .await;
    for c in &mut e[0].data.contacts {
        c.understands = termchat_core::proto::GROUP_LABELS_LEVEL;
    }
    join(&mut e, 0, 2).await;
    pump(&mut e, |e| {
        e[2].data.groups[0].labels_of(&bob).next() == Some("backend")
    })
    .await;
    assert!(e[2].data.groups[0].labels_heard.is_none());
    assert_eq!(
        e[0].data.groups[0]
            .labels_sent
            .iter()
            .filter(|k| **k == cy)
            .count(),
        1
    );
    e[0].set_member_labels(0, &bob, "").unwrap();
    pump(&mut e, |e| {
        e.iter()
            .all(|x| x.data.groups[0].labels_of(&bob).next().is_none())
    })
    .await;
    let _ = std::fs::remove_dir_all(dir);
}

/// ADR-074, test 4: a joining member gets the confirmed channel register as
/// a one-to-one copy, once; the moderation rows wait for the group's echo.
#[tokio::test(flavor = "multi_thread")]
async fn group_channels_reach_a_new_member_once_and_log_after_echo() {
    let url = start_relay().await;
    let dir = dir_for("channels");
    let mut e = group_with(&dir, &url, "ch", &[1]).await;
    let cy = e[2].me();
    let dev = termchat_core::proto::Channel {
        admins_only: false,
        id: [1; 16],
        name: "dev".into(),
    };
    e[0].set_group_channels(0, vec![dev]).unwrap();
    pump(&mut e, |e| {
        e[..2]
            .iter()
            .all(|x| x.data.groups[0].channels_heard.is_some())
    })
    .await;
    let heard = e[0].data.groups[0].channels_heard.clone().unwrap();
    for c in &mut e[0].data.contacts {
        c.understands = termchat_core::proto::GROUP_CHANNELS_LEVEL;
    }

    join(&mut e, 0, 2).await;
    pump(&mut e, |e| {
        e[2].data
            .groups
            .first()
            .and_then(|g| g.channels.as_ref())
            .is_some_and(|w| !w.broadcast)
    })
    .await;
    let copied = e[2].data.groups[0].channels.as_ref().unwrap();
    assert_eq!(copied.seq, heard.seq);
    assert_eq!(copied.device, heard.device);
    assert_eq!(copied.channels, heard.channels);
    assert!(e[2].data.groups[0].channels_heard.is_none());
    assert!(
        e[2].group_modlog(0)
            .iter()
            .all(|r| !r.action.contains("channel"))
    );
    assert_eq!(
        e[0].data.groups[0]
            .channels_sent
            .iter()
            .filter(|k| **k == cy)
            .count(),
        1
    );

    e[0].set_group_channels(0, vec![]).unwrap();
    pump(&mut e, |e| {
        e.iter().all(|x| {
            x.data.groups[0]
                .channels
                .as_ref()
                .is_some_and(|w| w.broadcast && w.channels.is_empty())
        })
    })
    .await;
    pump(&mut e, |e| {
        let rows = e[0].group_modlog(0);
        rows.iter().any(|r| r.action == "created the channel")
            && rows.iter().any(|r| r.action == "removed the channel")
    })
    .await;
    assert_eq!(
        e[0].data.groups[0]
            .channels_sent
            .iter()
            .filter(|k| **k == cy)
            .count(),
        1
    );

    e[2].leave_group(0).unwrap();
    assert!(e[2].data.groups[0].channels.is_none());
    assert!(e[2].data.groups[0].channels_heard.is_none());
    assert!(e[2].data.groups[0].channels_sent.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

/// ADR-074, test 4: a member known as level 1–17 is skipped without a sent
/// mark; when their update says level 18, the register copy follows.
#[tokio::test(flavor = "multi_thread")]
async fn channel_copy_waits_for_the_level_update() {
    use termchat_core::proto::{Body, ServerFrame};
    use termchat_engine::Event;
    use termchat_engine::engine::Link;

    let url = start_relay().await;
    let dir = dir_for("channel-update");
    let mut e = group_with(&dir, &url, "cu", &[1]).await;
    let dev = termchat_core::proto::Channel {
        admins_only: false,
        id: [1; 16],
        name: "dev".into(),
    };
    e[0].set_group_channels(0, vec![dev]).unwrap();
    pump(&mut e, |e| {
        e[..2]
            .iter()
            .all(|x| x.data.groups[0].channels_heard.is_some())
    })
    .await;
    let (alice, cy) = (e[0].me(), e[2].me());
    let i = e[0].index(&cy).unwrap();
    e[0].data.contacts[i].understands = termchat_core::proto::GROUP_CHANNELS_LEVEL - 1;

    join(&mut e, 0, 2).await;
    settle(&mut e, 1000).await;
    assert!(e[2].data.groups[0].channels.is_none());
    assert!(e[0].data.groups[0].channels_sent.is_empty());

    let envelope = e[2]
        .core()
        .encrypt(
            &alice,
            Body::Understands {
                level: termchat_core::proto::GROUP_CHANNELS_LEVEL,
            },
        )
        .unwrap();
    let recv_id = e[0].data.contacts[i].mine.as_ref().unwrap().recv_id;
    let link = Link {
        who: cy,
        relay: url.clone(),
    };
    e[0].on_relay((
        link,
        Event::Frame(ServerFrame::Deliver {
            recv_id,
            relay_id: u64::MAX,
            envelope,
        }),
    ));
    pump(&mut e, |e| {
        e[2].data
            .groups
            .first()
            .and_then(|g| g.channels.as_ref())
            // ADR-074 amendment 3: the repeat broadcast may win over the copy.
            .is_some()
    })
    .await;
    assert_eq!(
        e[0].data.groups[0]
            .channels_sent
            .iter()
            .filter(|k| **k == cy)
            .count(),
        1
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// ADR-074 I17. The joining member sees only the Olm copy. A stale
/// sender can still transmit, but both up-to-date readers drop its post.
#[tokio::test(flavor = "multi_thread")]
async fn announcements_through_relay_and_direct_copy() {
    let url = start_relay().await;
    let dir = dir_for("announcements");
    let mut e = group_with(&dir, &url, "news", &[1]).await;
    let news = e[0].create_channel(0, "news", true).unwrap();
    pump(&mut e, |e| {
        e[..2]
            .iter()
            .all(|x| x.data.groups[0].channels_heard.is_some())
    })
    .await;
    join(&mut e, 0, 2).await;
    pump(&mut e, |e| e[2].group_replies_only(0, news)).await;
    assert!(e[2].send_group_in_channel(0, news, "denied").is_err());
    e[0].send_group_in_channel(0, news, "release").unwrap();
    pump(&mut e, |e| {
        e[2].data.groups[0]
            .messages
            .iter()
            .any(|m| m.text == "release")
    })
    .await;
    let row = e[2].data.groups[0]
        .messages
        .iter()
        .position(|m| m.text == "release")
        .unwrap();
    e[2].reply_group_in_thread(0, row, "thanks").unwrap();
    // Simulate a level-18 sender that missed the flag.
    let group = &mut e[1].data.groups[0];
    group.channels_heard.as_mut().unwrap().channels[0].admins_only = false;
    group.channels.as_mut().unwrap().channels[0].admins_only = false;
    e[1].send_group_in_channel(0, news, "not an announcement")
        .unwrap();
    e[1].send_group(0, "general").unwrap();
    pump(&mut e, |e| {
        [0, 2].iter().all(|&i| {
            let rows = &e[i].data.groups[0].messages;
            rows.iter().any(|m| m.text == "general") && rows.iter().any(|m| m.text == "thanks")
        })
    })
    .await;
    for i in [0, 2] {
        assert!(
            !e[i].data.groups[0]
                .messages
                .iter()
                .any(|m| m.text == "not an announcement")
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}
