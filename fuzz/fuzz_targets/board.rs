#![no_main]

use libfuzzer_sys::fuzz_target;

// ADR-095: the stream of a LoRa board, and what it repeats from strangers.
fuzz_target!(|data: &[u8]| {
    termchat_engine::board::fuzz_board(data);
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = termchat_engine::board::Place::parse(text);
    }
});
