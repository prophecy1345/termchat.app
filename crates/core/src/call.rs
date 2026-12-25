//! The voice of one call (ADR-098): Megolm from vodozemac, a new session for
//! each direction of each call. The keys go over Olm. No new cryptography.

use vodozemac::megolm::{
    GroupSession, InboundGroupSession, MegolmMessage, SessionConfig, SessionKey,
};
use zeroize::Zeroizing;

use crate::Error;
use crate::proto;

/// 60 ms of voice: three Opus frames of 20 ms at a constant 24 kbit/s. One
/// size for speech and silence, so that sizes tell the relay nothing.
pub const CALL_VOICE: usize = 180;

/// Our voice in one call. Lives in memory only. No `Debug`: a secret key.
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
}

/// The contact's voice in one call. No `Debug`: a secret key.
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
        let message = MegolmMessage::from_bytes(packet).map_err(|_| Error::DecryptFailed)?;
        let number = message.message_index();
        if number < self.next {
            return Err(Error::DecryptFailed);
        }
        let opened = self.session.decrypt(&message);
        let voice = Zeroizing::new(opened.map_err(|_| Error::DecryptFailed)?.plaintext);
        let voice: &[u8; CALL_VOICE] =
            (voice.as_slice().try_into()).map_err(|_| Error::DecryptFailed)?;
        self.next = number.checked_add(1).ok_or(Error::DecryptFailed)?;
        Ok((number, Zeroizing::new(*voice)))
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
