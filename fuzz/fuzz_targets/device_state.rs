//! ADR-070: arbitrary side-file bytes must never panic in the strict
//! fixed-size parser. Platform AEAD failure is covered separately.
//! ADR-083: nor may an arbitrary resume blob, slots or state file.
//! ADR-088: nor the version-2 side file, a version-3 state or its seal check.
#![no_main]

use libfuzzer_sys::fuzz_target;
use termchat_core::store::{
    DEVICE_PLAIN, DEVICE_SLOTS, RESUME, device_fits, open_resume, parse_device_file,
};

fuzz_target!(|data: &[u8]| {
    let _ = parse_device_file(data);
    let (blob, file) = data.split_at(data.len().min(RESUME));
    let _ = open_resume(file, None, blob);
    for len in [DEVICE_SLOTS, DEVICE_PLAIN] {
        if let Some(plain) = file.get(..len) {
            let _ = device_fits(file, plain);
            let _ = open_resume(file, Some(plain), blob);
        }
    }
});
