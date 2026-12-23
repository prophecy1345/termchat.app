#![no_main]

use libfuzzer_sys::fuzz_target;
use termchat_proto::{read_carried, write_carried};

// ADR-097: a file from a stick that anyone may have had.
fuzz_target!(|data: &[u8]| {
    if let Ok(envelopes) = read_carried(data) {
        assert_eq!(write_carried(&envelopes).as_deref(), Ok(data));
    }
});
