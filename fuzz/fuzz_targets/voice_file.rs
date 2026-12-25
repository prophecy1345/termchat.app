#![no_main]

use libfuzzer_sys::fuzz_target;
use termchat_core::CALL_VOICE;
use termchat_engine::voice_file::{open, pack, packets};
use termchat_voice::Decoder;

// ADR-099: a voice message from a contact. The first bytes say what is damaged
// and where, since the checksums stop nearly everything made up.
fuzz_target!(|data: &[u8]| {
    if let Some(voice) = open(data) {
        assert_eq!(pack(&voice).as_deref().map(Vec::as_slice), Some(data));
    }
    let [a, b, c, cut, rest @ ..] = data else {
        return;
    };
    let _ = packets(rest, usize::from_le_bytes([*a, *b, *c, *cut, 0, 0, 0, 0]));
    let Some(mut file) = pack(rest.as_chunks::<CALL_VOICE>().0) else {
        return;
    };
    let whole = open(&file).unwrap();
    let mut decoder = Decoder::new().unwrap();
    for voice in whole.iter().take(8) {
        if let Ok(sound) = decoder.decode(voice) {
            assert!(sound.iter().all(|s| s.abs() <= 1.0));
        }
    }
    let at = usize::from_le_bytes([*a, *b, 0, 0, 0, 0, 0, 0]) % file.len();
    file[at] ^= c;
    assert_eq!(open(&file).is_some(), *c == 0);
    file[at] ^= c;
    let left = file.len() - usize::from(*cut).min(file.len());
    file.truncate(left);
    assert_eq!(open(&file).is_some(), *cut == 0);
});
