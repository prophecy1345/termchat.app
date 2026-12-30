#![no_main]

use std::sync::OnceLock;

use libfuzzer_sys::fuzz_target;
use termchat_core::{CallOpener, CallSealer, Picture, VideoStep};
use termchat_engine::video::heard_all;
use termchat_video::{Decoder, Encoder, Frame};

/// A whole picture and three after it, for damage that gets past the start.
fn good() -> &'static [Picture] {
    static GOOD: OnceLock<Vec<Picture>> = OnceLock::new();
    GOOD.get_or_init(|| {
        let step = VideoStep::Low;
        let (width, height) = step.size();
        let mut encoder = Encoder::new(step, false).unwrap();
        let film = (0..4).map(|n| {
            let y = (0..width * height).map(|i| ((i % width + n * 5) ^ (i / width)) as u8);
            let colours = vec![90 + n as u8; width / 2 * (height / 2)];
            Frame {
                width,
                height,
                y: y.collect(),
                u: colours.clone(),
                v: colours,
            }
        });
        film.map(|f| encoder.encode(&f, false).unwrap()).collect()
    })
}

// ADR-107: what a contact sends as video: the packet, the stream of pictures
// in it, and the H.264 in them.
fuzz_target!(|data: &[u8]| {
    if let Ok(mut opener) = CallOpener::new(&CallSealer::new().key()) {
        assert!(opener.open_video(data).is_err());
    }
    heard_all(data);
    // The first byte: made up from the start, or good pictures with damage.
    let Some((&how, rest)) = data.split_first() else {
        return;
    };
    let mut decoder = Decoder::new();
    if how % 2 == 0 {
        // Three pictures, or one as large as they come.
        let pictures = if how & 4 == 0 { 3 } else { 1 };
        for (n, slice) in rest.chunks(rest.len().div_ceil(pictures).max(1)).enumerate() {
            let step = if how & 2 == 0 { VideoStep::High } else { VideoStep::Low };
            let first = if n == 0 { 0x65 } else { 0x61 };
            let slice = [&[first], slice].concat().into();
            let whole = (n == 0).then_some(step);
            let _ = decoder.decode(&Picture { whole, turn: 0, slice });
        }
        return;
    }
    for (n, p) in good().iter().enumerate() {
        let mut p = p.clone();
        for &[which, a, b, x] in rest.as_chunks::<4>().0 {
            if usize::from(which) % 4 == n {
                let at = usize::from(u16::from_le_bytes([a, b])) % p.slice.len();
                p.slice[at] ^= x;
            }
        }
        if let Ok(f) = decoder.decode(&p) {
            assert_eq!((f.width, f.height), VideoStep::Low.size());
        }
    }
});
