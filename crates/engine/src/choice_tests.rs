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

/// From an older version, or on its way already: kept, without Play. What
/// came before keeps it.
#[tokio::test(flavor = "multi_thread")]
async fn one_that_comes_anyway_has_no_play() {
    let net = Net::new("novoiceold").await;
    let (mut e, [a, b]) = friends(&net).await;
    let i = e[0].index(&b).unwrap();
    e[0].send_file(i, voice_file::NAME, voice()).unwrap();
    pump(&mut e, |e| came(&e[1], a).len() == 1).await;
    settle(&mut e).await;
    e[1].set_no_voice(true);
    pump(&mut e, |e| e[0].refuses_voice(i)).await;
    e[0].data.contacts[i].no_voice.theirs = false;
    e[0].send_file(i, voice_file::NAME, voice()).unwrap();
    pump(&mut e, |e| came(&e[1], a).len() == 2).await;
    let files = came(&e[1], a);
    assert_eq!([files[0].playable(), files[1].playable()], [Some(40), None]);
    assert!(files[1].held(), "it can still be saved");
    let at = file_row(&chat(&e[1], a).messages, files[1].id).unwrap();
    let from = e[1].index(&a).unwrap();
    assert!(e[1].play_voice(from, at).is_err());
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
