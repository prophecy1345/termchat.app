//! A voice message as a file (ADR-099): Ogg Opus, which any player takes, in
//! the one layout `pack` makes. Everything but the voice itself follows from
//! the number of packets, so `open` needs no parser: it builds the file again
//! and compares.

use termchat_core::CALL_VOICE;
use zeroize::Zeroizing;

use crate::voice::PACKET_TIME;

/// What the codec takes, one after another. Wiped when dropped.
pub type VoicePackets = Zeroizing<Vec<[u8; CALL_VOICE]>>;

pub const NAME: &str = "voice-message.ogg";
/// What a person reads before turning recording on.
pub const NOTICE: &str = "Experimental. You can record up to five minutes and send it to a contact or a group. It goes as an end-to-end encrypted document, and only when you press Send. The microphone is open only while you record.\n\nUnlike in a call, your voice stays with whoever gets it. They can save it and pass it on, and a voice tells who you are better than a nickname does.";
/// Five minutes.
pub const MAX_PACKETS: usize = 5_000;

/// Opus frames of 20 ms in one packet of ours, as in a call.
const FRAMES: usize = 3;
const FRAME_BYTES: usize = CALL_VOICE / FRAMES;
/// Samples in a frame, at 48 kHz.
const FRAME_SAMPLES: u64 = 960;
/// Packets of ours in an Ogg page: just under a second.
const PAGE: usize = 16;
const PAGE_HEAD: usize = 27;
/// A packet in the file: a length byte for each frame, and the voice.
const STORED: usize = FRAMES + CALL_VOICE;
const FULL_PAGE: usize = PAGE_HEAD + PAGE * STORED;

/// RFC 7845: version 1, one channel, 312 samples to skip, 48 kHz, no gain.
const HEAD: &[u8] = b"OpusHead\x01\x01\x38\x01\x80\xbb\0\0\0\0\0";
/// Only the maker's name, which the format wants. No version, no date.
const TAGS: &[u8] = b"OpusTags\x08\0\0\0termchat\0\0\0\0";
const START: usize = 2 * (PAGE_HEAD + 1) + HEAD.len() + TAGS.len();

const FIRST: u8 = 2;
const LAST: u8 = 4;

/// Packets in the file of `size` bytes that begins with `head`, if it can be
/// a voice message. Cheap, for showing Play; `open` checks the rest.
pub fn packets(head: &[u8], size: usize) -> Option<usize> {
    packets_in(size).filter(|_| head.starts_with(&start()))
}

/// The same by the size alone, for a file whose start was checked before.
pub(crate) fn packets_in(size: usize) -> Option<usize> {
    let voice = size.checked_sub(START)?;
    let tail = match voice % FULL_PAGE {
        0 => 0,
        n => n.checked_sub(PAGE_HEAD).filter(|n| n % STORED == 0)? / STORED,
    };
    let n = voice / FULL_PAGE * PAGE + tail;
    (1..=MAX_PACKETS).contains(&n).then_some(n)
}

/// The same as a person reads it: "0:42".
pub fn clock(packets: usize) -> String {
    let s = seconds(packets);
    format!("{}:{:02}", s / 60, s % 60)
}

/// How long `packets` of them sound.
pub fn seconds(packets: usize) -> u64 {
    (PACKET_TIME.as_millis() as u64 * packets as u64).div_ceil(1000)
}

/// The file, wiped when dropped; `None` for nothing said, or more than five minutes.
pub fn pack(voice: &[[u8; CALL_VOICE]]) -> Option<Zeroizing<Vec<u8>>> {
    if !(1..=MAX_PACKETS).contains(&voice.len()) {
        return None;
    }
    // All of it at once: growing would leave copies of the voice behind.
    let pages = voice.len().div_ceil(PAGE);
    let size = START + pages * PAGE_HEAD + voice.len() * STORED;
    let mut out = Zeroizing::new(Vec::with_capacity(size));
    out.extend(start());
    let mut samples = 0;
    for (i, part) in voice.chunks(PAGE).enumerate() {
        samples += (part.len() * FRAMES) as u64 * FRAME_SAMPLES;
        let flags = if i + 1 == pages { LAST } else { 0 };
        let sizes = [FRAME_BYTES as u8; PAGE * FRAMES];
        let sizes = &sizes[..part.len() * FRAMES];
        page(
            &mut out,
            flags,
            samples,
            i as u32 + 2,
            sizes,
            part.as_flattened(),
        );
    }
    Some(out)
}

/// The voice in a file someone sent, if `pack` could have made it.
pub fn open(file: &[u8]) -> Option<VoicePackets> {
    let n = packets(file, file.len())?;
    let mut voice = Zeroizing::new(Vec::with_capacity(n));
    for page in file[START..].chunks(FULL_PAGE) {
        let count = (page.len() - PAGE_HEAD) / STORED;
        let sound = &page[PAGE_HEAD + count * FRAMES..];
        voice.extend_from_slice(sound.as_chunks().0);
    }
    let again = pack(&voice)?;
    (*again == file).then_some(voice)
}

/// The two pages before the voice, always the same.
fn start() -> Vec<u8> {
    let mut out = Vec::with_capacity(START);
    page(&mut out, FIRST, 0, 0, &[HEAD.len() as u8], HEAD);
    page(&mut out, 0, 0, 1, &[TAGS.len() as u8], TAGS);
    out
}

/// One Ogg page (RFC 3533). The stream number is always 1: a random one
/// would only mark the file.
fn page(out: &mut Vec<u8>, flags: u8, samples: u64, no: u32, sizes: &[u8], body: &[u8]) {
    let at = out.len();
    out.extend_from_slice(b"OggS\0");
    out.push(flags);
    out.extend_from_slice(&samples.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&no.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.push(sizes.len() as u8);
    out.extend_from_slice(sizes);
    out.extend_from_slice(body);
    let sum = checksum(&out[at..]);
    out[at + 22..at + 26].copy_from_slice(&sum.to_le_bytes());
}

/// The CRC-32 of Ogg: finds damage, protects nothing.
fn checksum(page: &[u8]) -> u32 {
    page.iter().fold(0, |sum, &b| {
        (0..8).fold(sum ^ (u32::from(b) << 24), |sum, _| {
            (sum << 1) ^ (0x04c1_1db7 * (sum >> 31))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn voice(n: usize) -> Vec<[u8; CALL_VOICE]> {
        (0..n)
            .map(|i| std::array::from_fn(|b| (i * 7 + b) as u8))
            .collect()
    }

    #[test]
    fn every_length_comes_back() {
        for n in [1, 2, 15, 16, 17, 32, 33, 1_000, MAX_PACKETS] {
            let file = pack(&voice(n)).unwrap();
            assert_eq!(packets(&file[..START], file.len()), Some(n));
            assert_eq!(*open(&file).unwrap(), voice(n), "{n}");
            assert!(file.len() <= termchat_proto::MAX_FILE_BYTES as usize);
        }
        assert_eq!(
            (seconds(1), seconds(1_000), seconds(MAX_PACKETS)),
            (1, 60, 300)
        );
    }

    #[test]
    fn nothing_and_too_much_are_no_message() {
        assert!(pack(&[]).is_none());
        assert!(pack(&voice(MAX_PACKETS + 1)).is_none());
        let size = START + 313 * PAGE_HEAD + (MAX_PACKETS + 1) * STORED;
        assert_eq!(packets(&start(), size), None);
        assert_eq!(packets(&start(), START), None);
        assert_eq!(packets(&start(), usize::MAX), None);
    }

    #[test]
    fn one_changed_byte_or_another_length_is_refused() {
        let file = pack(&voice(17)).unwrap();
        for at in 0..file.len() {
            let mut bad = file.clone();
            bad[at] ^= 1;
            assert!(open(&bad).is_none(), "byte {at}");
            assert!(open(&file[..at]).is_none(), "cut at {at}");
        }
        let mut long = file.clone();
        long.push(0);
        assert!(open(&long).is_none());
    }

    /// The check value of this CRC for "123456789", without which other
    /// players refuse the file.
    #[test]
    fn the_checksum_is_the_one_of_ogg() {
        assert_eq!(checksum(b"123456789"), 0x89a1_897f);
    }
}
