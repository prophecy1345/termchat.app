//! The voice of one call (ADR-098) and its video (ADR-107): Megolm from
//! vodozemac, a new session for each direction of each. The keys go over Olm. No new cryptography.

use vodozemac::megolm::{
    GroupSession, InboundGroupSession, MegolmMessage, SessionConfig, SessionKey,
};
use zeroize::Zeroizing;

use crate::Error;
use crate::proto;

/// 60 ms of voice: three Opus frames of 20 ms at a constant 24 kbit/s. One
/// size for speech and silence, so that sizes tell the relay nothing.
pub const CALL_VOICE: usize = 180;

/// The numbers at the start of a video packet; with the camera off, all of it.
pub const VIDEO_HEAD: usize = 9;
/// The largest picture, in bytes.
pub const MAX_PICTURE: usize = 256 * 1024;

/// How good the video is. Each has one size of packet, so that sizes tell the
/// relay no more than this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoStep {
    High,
    Low,
}

impl VideoStep {
    pub fn size(self) -> (usize, usize) {
        match self {
            Self::High => (640, 360),
            Self::Low => (352, 288),
        }
    }

    /// Bytes of a packet before encryption, 15 a second.
    pub fn packet(self) -> usize {
        match self {
            Self::High => 3200,
            Self::Low => 1600,
        }
    }
}

/// One encoded picture of a camera.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    /// Stands without the ones before it, and says how good the next are.
    pub whole: Option<VideoStep>,
    /// Quarter turns clockwise, 0 to 3, that put it upright.
    pub turn: u8,
    pub slice: Zeroizing<Vec<u8>>,
}

/// Our voice, or our video, in one call. Lives in memory only. No `Debug`: a secret key.
pub struct CallSealer(GroupSession);

impl CallSealer {
    #[allow(clippy::new_without_default, reason = "makes keys, not a default")]
    pub fn new() -> Self {
        Self(GroupSession::new(SessionConfig::version_1()))
    }

    /// The key for the contact, to send over Olm before the first packet.
    pub fn key(&self) -> Zeroizing<Vec<u8>> {
        Zeroizing::new(self.0.session_key().to_bytes())
    }

    pub fn seal(&mut self, voice: &[u8; CALL_VOICE]) -> Vec<u8> {
        self.0.encrypt(voice).to_bytes()
    }

    /// `None`: not a size of video.
    pub fn seal_video(&mut self, packet: &[u8]) -> Option<Vec<u8>> {
        is_video(packet.len()).then(|| self.0.encrypt(packet).to_bytes())
    }

    /// The number the next packet will have.
    pub fn number(&self) -> u32 {
        self.0.message_index()
    }
}

fn is_video(size: usize) -> bool {
    [
        VIDEO_HEAD,
        VideoStep::High.packet(),
        VideoStep::Low.packet(),
    ]
    .contains(&size)
}

/// The contact's voice, or video, in one call. No `Debug`: a secret key.
pub struct CallOpener {
    session: InboundGroupSession,
    next: u32,
}

impl CallOpener {
    pub fn new(key: &[u8]) -> Result<Self, Error> {
        let key = SessionKey::from_bytes(key).map_err(|_| proto::Error::Malformed)?;
        Ok(Self {
            session: InboundGroupSession::new(&key, SessionConfig::version_1()),
            next: 0,
        })
    }

    /// The packet's number and its voice. A number seen or passed before is
    /// refused: the relay keeps the order, so only a repeat comes late.
    pub fn open(&mut self, packet: &[u8]) -> Result<(u32, Zeroizing<[u8; CALL_VOICE]>), Error> {
        let (number, voice) = self.take(packet, |size| size == CALL_VOICE)?;
        let voice = (voice.as_slice().try_into()).map_err(|_| Error::DecryptFailed)?;
        Ok((number, Zeroizing::new(voice)))
    }

    /// The same for video.
    pub fn open_video(&mut self, packet: &[u8]) -> Result<(u32, Zeroizing<Vec<u8>>), Error> {
        self.take(packet, is_video)
    }

    fn take(
        &mut self,
        packet: &[u8],
        fits: impl Fn(usize) -> bool,
    ) -> Result<(u32, Zeroizing<Vec<u8>>), Error> {
        let message = MegolmMessage::from_bytes(packet).map_err(|_| Error::DecryptFailed)?;
        let number = message.message_index();
        if number < self.next {
            return Err(Error::DecryptFailed);
        }
        let opened = self.session.decrypt(&message);
        let plain = Zeroizing::new(opened.map_err(|_| Error::DecryptFailed)?.plaintext);
        if !fits(plain.len()) {
            return Err(Error::DecryptFailed);
        }
        self.next = number.checked_add(1).ok_or(Error::DecryptFailed)?;
        Ok((number, plain))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_comes_back_once_and_in_order() {
        let mut ours = CallSealer::new();
        let mut theirs = CallOpener::new(&ours.key()).unwrap();
        let packets: Vec<_> = (0..5u8).map(|n| ours.seal(&[n; CALL_VOICE])).collect();
        // 2 was lost on the way.
        for n in [0, 1, 3, 4] {
            let (number, voice) = theirs.open(&packets[n]).unwrap();
            assert_eq!((number as usize, *voice), (n, [n as u8; CALL_VOICE]));
        }
        for again in &packets {
            assert!(theirs.open(again).is_err());
        }
    }

    #[test]
    fn only_the_other_side_of_this_call_is_heard() {
        let (mut ours, mut other) = (CallSealer::new(), CallSealer::new());
        let mut opener = CallOpener::new(&ours.key()).unwrap();
        assert!(opener.open(&other.seal(&[1; CALL_VOICE])).is_err());
        let packet = ours.seal(&[1; CALL_VOICE]);
        for at in 0..packet.len() {
            let mut bad = packet.clone();
            bad[at] ^= 1;
            assert!(opener.open(&bad).is_err(), "byte {at}");
            assert!(opener.open(&packet[..at]).is_err(), "cut at {at}");
        }
        // What was refused took nothing away.
        assert!(opener.open(&packet).is_ok());
        let long = ours.0.encrypt([1; CALL_VOICE + 1]).to_bytes();
        assert!(opener.open(&long).is_err());
        assert!(CallOpener::new(&[1, 2, 3]).is_err());
    }

    #[test]
    fn video_has_three_sizes_and_is_no_voice() {
        let mut ours = CallSealer::new();
        let mut theirs = CallOpener::new(&ours.key()).unwrap();
        for size in [VIDEO_HEAD, 1600, 3200] {
            let number = ours.number();
            let packet = ours.seal_video(&vec![7; size]).unwrap();
            assert!(packet.len() <= proto::MAX_VIDEO_PACKET);
            // As voice it is refused, and nothing is lost by that.
            assert!(theirs.open(&packet).is_err());
            let (n, plain) = theirs.open_video(&packet).unwrap();
            assert_eq!((n, plain.as_slice()), (number, vec![7; size].as_slice()));
            assert!(theirs.open_video(&packet).is_err());
        }
        assert!(ours.seal_video(&[1; CALL_VOICE]).is_none());
        let voice = ours.seal(&[1; CALL_VOICE]);
        assert!(theirs.open_video(&voice).is_err());
    }

    /// The size follows from the packet's number alone, never from the voice.
    #[test]
    fn silence_and_speech_are_one_size() {
        let (mut quiet, mut loud) = (CallSealer::new(), CallSealer::new());
        for n in 0..300u32 {
            let voice = std::array::from_fn(|i| (n as usize * 31 + i * 7) as u8);
            let (a, b) = (quiet.seal(&[0; CALL_VOICE]), loud.seal(&voice));
            assert_eq!(a.len(), b.len());
            assert!(a.len() <= proto::MAX_CALL_PACKET);
        }
    }
}
