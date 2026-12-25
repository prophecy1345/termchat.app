#![no_main]

use std::sync::Once;

use libfuzzer_sys::fuzz_target;
use termchat_core::{CALL_VOICE, CallOpener, CallSealer};
use termchat_voice::Decoder;

// ADR-098: what a contact sends in a call: the packet, and the Opus in it.
// Several packets, since a decoder remembers the ones before.
fuzz_target!(|data: &[u8]| {
    // Known panics of opus-decoder are caught in `Decoder`; libFuzzer's hook
    // would end the run at them.
    static QUIET: Once = Once::new();
    QUIET.call_once(|| std::panic::set_hook(Box::new(|_| {})));
    if let Ok(mut opener) = CallOpener::new(&CallSealer::new().key()) {
        assert!(opener.open(data).is_err());
    }
    let mut decoder = Decoder::new().unwrap();
    for voice in data.as_chunks::<CALL_VOICE>().0.iter().take(8) {
        if let Ok(sound) = decoder.decode(voice) {
            assert!(sound.iter().all(|s| s.abs() <= 1.0));
        }
    }
});
