#![no_main]

use libfuzzer_sys::fuzz_target;
use termchat_proto::LoraFrame;

// ADR-095: what a radio brings from anyone within kilometres.
fuzz_target!(|data: &[u8]| {
    if let Ok(frame) = LoraFrame::decode(data) {
        assert_eq!(frame.encode(), data);
    }
});
