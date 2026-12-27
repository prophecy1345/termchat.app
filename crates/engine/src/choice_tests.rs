//! ADR-100: two engines and a real relay.

use super::super::near::tests::{Net, befriend, chat, pump, settle};
use super::*;

fn voice() -> Vec<u8> {
    let voice = [[5; termchat_core::CALL_VOICE]; 40];
    voice_file::pack(&voice).unwrap().to_vec()
}

async fn friends(net: &Net) -> (Vec<Box<Engine>>, [Ed25519Key; 2]) {
    let mut e = vec![net.engine("alice"), net.engine("bob")];
    befriend(&mut e, 0, 1).await;
    settle(&mut e).await;
    let keys = [e[0].me(), e[1].me()];
    (e, keys)
}

/// The documents from the other one, whole.
fn came(x: &Engine, who: Ed25519Key) -> Vec<&FileMsg> {
    let files = chat(x, who).messages.iter().filter(|m| !m.mine);
    let files = files.filter_map(|m| m.file.as_ref());
    files.filter(|f| f.complete()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn no_voice_message_goes_to_who_takes_none() {
    let net = Net::new("novoice").await;
    let (mut e, [a, b]) = friends(&net).await;
    let i = e[0].index(&b).unwrap();
    // Who never touched it says nothing.
    assert!(chat(&e[1], a).no_voice.is_empty());
    assert!(!e[1].owes_choice(e[1].index(&a).unwrap(), About::NoVoice));
    e[1].set_no_voice(true);
    pump(&mut e, |e| e[0].refuses_voice(i)).await;
    // The name does not matter, and other documents go.
    for name in [voice_file::NAME, "notes.txt"] {
        assert_eq!(
            e[0].send_file(i, name, voice()),
            Err(NO_VOICE_PLEASE.into())
        );
    }
    let what = data::Forward::File("x".into(), voice());
    assert!(e[0].forward(i, what).is_err());
    e[0].send_file(i, voice_file::NAME, vec![1; 500]).unwrap();
    pump(&mut e, |e| came(&e[1], a).len() == 1).await;
    // Bob forgets nothing over a backup: his settings are not in it.
    e[1].data.strip_conversations();
    e[1].set_no_voice(false);
    pump(&mut e, |e| !e[0].refuses_voice(i)).await;
    e[0].send_file(i, voice_file::NAME, voice()).unwrap();
    pump(&mut e, |e| came(&e[1], a).len() == 1).await;
    assert_eq!(came(&e[1], a)[0].playable(), Some(40));
}

/// From an older version, or on its way already: erased, with a line in its
/// place, and the sender is told again. What came before stays.
#[tokio::test(flavor = "multi_thread")]
async fn one_that_comes_anyway_is_not_taken() {
    let net = Net::new("novoiceold").await;
    let (mut e, [a, b]) = friends(&net).await;
    let (i, j) = (e[0].index(&b).unwrap(), e[1].index(&a).unwrap());
    e[0].send_file(i, voice_file::NAME, voice()).unwrap();
    pump(&mut e, |e| came(&e[1], a).len() == 1).await;
    settle(&mut e).await;
    e[1].set_no_voice(true);
    pump(&mut e, |e| e[0].refuses_voice(i)).await;
    settle(&mut e).await;
    assert!(!e[1].owes_choice(j, About::NoVoice));
    e[0].data.contacts[i].no_voice.theirs = false;
    e[0].send_file(i, voice_file::NAME, voice()).unwrap();
    pump(&mut e, |e| came(&e[1], a).len() == 2).await;
    let files = came(&e[1], a);
    assert_eq!([files[0].playable(), files[1].playable()], [Some(40), None]);
    assert!(
        files[0].held() && !files[1].held(),
        "nothing to save either"
    );
    assert_eq!(files[1].label(), "Voice message not taken");
    let at = file_row(&chat(&e[1], a).messages, files[1].id).unwrap();
    assert!(!chat(&e[1], a).messages[at].unfetched);
    assert!(e[1].play_voice(j, at).is_err());
    pump(&mut e, |e| e[0].refuses_voice(i)).await;
    // Any other document still comes.
    e[0].send_file(i, voice_file::NAME, vec![1; 500]).unwrap();
    pump(&mut e, |e| came(&e[1], a).len() == 3).await;
    assert!(came(&e[1], a)[2].held());
}

/// In a group on this device alone, by its author: another's document with
/// the same id stays.
#[tokio::test(flavor = "multi_thread")]
async fn a_group_voice_message_is_not_taken() {
    let net = Net::new("novoicegroup").await;
    let (mut e, _) = friends(&net).await;
    let row = |author: u8, data: Vec<u8>| {
        let mut f = FileMsg::default();
        (f.id, f.size) = (7, data.len() as u32);
        f.done = f.parts() as u16;
        f.data = Some(data);
        let mut m = Msg::default();
        (m.author, m.file) = (Some([author; 32]), Some(f));
        m
    };
    // Only its start and its size look right: it stays a document.
    let mut damaged = voice();
    *damaged.last_mut().unwrap() ^= 1;
    e[1].data.groups.push(data::Group {
        messages: vec![row(1, voice()), row(2, voice()), row(3, damaged)],
        ..Default::default()
    });
    let held = |e: &Engine| -> Vec<bool> {
        let rows = e.data.groups[0].messages.iter();
        rows.map(|m| m.file.as_ref().unwrap().held()).collect()
    };
    e[1].unwanted_group_voice(0, [1; 32], 7);
    assert_eq!(held(&e[1]), [true; 3], "only with the setting on");
    e[1].set_no_voice(true);
    e[1].unwanted_group_voice(0, [1; 32], 7);
    e[1].unwanted_group_voice(0, [3; 32], 7);
    assert_eq!(held(&e[1]), [false, true, true]);
}

/// After they start over, or have a new device, the word goes again.
#[tokio::test(flavor = "multi_thread")]
async fn the_word_goes_again_to_who_may_have_lost_it() {
    let net = Net::new("novoiceagain").await;
    let (mut e, [a, b]) = friends(&net).await;
    let (i, j) = (e[0].index(&b).unwrap(), e[1].index(&a).unwrap());
    e[1].set_no_voice(true);
    pump(&mut e, |e| e[0].refuses_voice(i)).await;
    settle(&mut e).await;
    assert!(!e[1].owes_choice(j, About::NoVoice), "told once");
    e[0].data.contacts[i].no_voice = Choice::default();
    e[1].choices_unsure(j);
    pump(&mut e, |e| e[0].refuses_voice(i)).await;
    // An older version is told nothing.
    e[1].choices_unsure(j);
    e[1].data.contacts[j].understands = NO_VOICE_LEVEL - 1;
    assert!(!e[1].owes_choice(j, About::NoVoice));
}
