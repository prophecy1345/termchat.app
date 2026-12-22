#![no_main]

use libfuzzer_sys::fuzz_target;
use termchat_proto::{NearFrame, near_hello, read_near_hello};

// ADR-091: what a phone parses from anyone on the local network (the hello)
// and from a contact on it (the frames).
fuzz_target!(|data: &[u8]| {
    if let Ok(tags) = read_near_hello(data) {
        assert_eq!(near_hello(&tags), data);
    }
    if let Ok(frame) = NearFrame::decode(data) {
        assert_eq!(frame.encode(), data);
    }
});
