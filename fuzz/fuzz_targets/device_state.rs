//! ADR-070: arbitrary side-file bytes must never panic in the strict
//! fixed-size parser. Platform AEAD failure is covered separately.
//! ADR-083: nor may an arbitrary resume blob, slots or state file.
#![no_main]

use libfuzzer_sys::fuzz_target;
use termchat_core::store::{DEVICE_SLOTS, RESUME, open_resume, parse_device_file};

fuzz_target!(|data: &[u8]| {
    let _ = parse_device_file(data);
    let (blob, file) = data.split_at(data.len().min(RESUME));
    let _ = open_resume(file, None, blob);
    let _ = open_resume(file, file.get(..DEVICE_SLOTS), blob);
});
