//! A document in a file carried by hand (ADR-097, amendment 2): Megolm from
//! vodozemac, one session per document. Its key reaches the contact over Olm;
//! the number of a piece is its Megolm index. No new cryptography.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use vodozemac::megolm::{
    GroupSession, GroupSessionPickle, InboundGroupSession, MegolmMessage, SessionConfig, SessionKey,
};
use zeroize::Zeroizing;

use crate::Error;
use crate::proto::{self, large_chunk_len, large_chunks, pad_piece, unpad_piece};

/// The session of one document of ours, always at its beginning. It must
/// never encrypt anything but the pieces of that document, in order.
/// No `Debug`: holds secret keys.
pub struct DocumentSession(GroupSession);

impl DocumentSession {
    #[allow(clippy::new_without_default, reason = "makes keys, not a default")]
    pub fn new() -> Self {
        Self(GroupSession::new(SessionConfig::version_1()))
    }

    /// The key for the contact, to send over Olm.
    pub fn key(&self) -> Zeroizing<Vec<u8>> {
        Zeroizing::new(self.0.session_key().to_bytes())
    }

    /// Encrypts the document from its first piece on. The same document gives
    /// the same bytes every time, so no key ever covers two contents.
    pub fn sealer(&self) -> DocumentSealer {
        DocumentSealer(GroupSession::from_pickle(self.0.pickle()))
    }
}

impl Clone for DocumentSession {
    fn clone(&self) -> Self {
        Self(GroupSession::from_pickle(self.0.pickle()))
    }
}

impl Serialize for DocumentSession {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.0.pickle().serialize(s)
    }
}

impl<'de> Deserialize<'de> for DocumentSession {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Self(GroupSession::from_pickle(
            GroupSessionPickle::deserialize(d)?,
        )))
    }
}

/// The pieces of one document on their way into a file.
pub struct DocumentSealer(GroupSession);

impl DocumentSealer {
    /// The next piece: `LARGE_CHUNK` bytes, or what is left at the end.
    pub fn seal(&mut self, piece: &[u8]) -> Result<Vec<u8>, Error> {
        let padded = Zeroizing::new(pad_piece(piece)?);
        Ok(self.0.encrypt(&*padded).to_bytes())
    }
}

/// Reads a contact's document of `size` bytes, piece after piece.
/// No `Debug`: holds a secret key.
pub struct DocumentOpener {
    session: InboundGroupSession,
    size: u32,
    next: u16,
}

impl DocumentOpener {
    pub fn new(key: &[u8], size: u32) -> Result<Self, Error> {
        let key = SessionKey::from_bytes(key).map_err(|_| proto::Error::Malformed)?;
        Ok(Self {
            session: InboundGroupSession::new(&key, SessionConfig::version_1()),
            size,
            next: 0,
        })
    }

    /// The next piece. One of another document, out of its place or of
    /// another length is refused, and the opener stays where it was.
    pub fn open(&mut self, piece: &[u8]) -> Result<Zeroizing<Vec<u8>>, Error> {
        let len = large_chunk_len(self.size, self.next).ok_or(Error::DecryptFailed)?;
        let message = MegolmMessage::from_bytes(piece).map_err(|_| Error::DecryptFailed)?;
        if message.message_index() != u32::from(self.next) {
            return Err(Error::DecryptFailed);
        }
        let padded = self.session.decrypt(&message);
        let padded = Zeroizing::new(padded.map_err(|_| Error::DecryptFailed)?.plaintext);
        let data = unpad_piece(&padded)?;
        if data.len() != len {
            return Err(Error::DecryptFailed);
        }
        self.next += 1;
        Ok(Zeroizing::new(data.to_vec()))
    }

    /// Every piece was read.
    pub fn whole(&self) -> bool {
        usize::from(self.next) == large_chunks(self.size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{LARGE_CHUNK, MAX_LARGE_FILE_BYTES, carried_piece_len};

    fn seal(session: &DocumentSession, document: &[u8]) -> Vec<Vec<u8>> {
        let mut sealer = session.sealer();
        let pieces = document.chunks(LARGE_CHUNK);
        pieces.map(|p| sealer.seal(p).unwrap()).collect()
    }

    fn opener(session: &DocumentSession, size: usize) -> DocumentOpener {
        DocumentOpener::new(&session.key(), size as u32).unwrap()
    }

    fn document(size: usize) -> Vec<u8> {
        (0..size).map(|n| (n % 251) as u8).collect()
    }

    #[test]
    fn documents_of_every_size_come_back() {
        for size in [
            1,
            511,
            512,
            LARGE_CHUNK - 1,
            LARGE_CHUNK,
            LARGE_CHUNK + 1,
            1 << 20,
            MAX_LARGE_FILE_BYTES as usize,
        ] {
            let (session, document) = (DocumentSession::new(), document(size));
            let mut opener = opener(&session, size);
            let mut out = Vec::new();
            for piece in seal(&session, &document) {
                assert!(!opener.whole());
                // The file takes every piece we make.
                carried_piece_len(piece.len()).unwrap();
                out.extend_from_slice(&opener.open(&piece).unwrap());
            }
            assert!(opener.whole() && out == document, "{size}");
        }
    }

    /// A lost file: the next one holds the same bytes, also after a restart.
    #[test]
    fn a_second_file_holds_the_same_bytes() {
        let (session, document) = (DocumentSession::new(), document(LARGE_CHUNK + 9));
        let first = seal(&session, &document);
        assert_eq!(seal(&session, &document), first);
        let saved = serde_json::to_vec(&session).unwrap();
        let again: DocumentSession = serde_json::from_slice(&saved).unwrap();
        assert_eq!(seal(&again, &document), first);
        assert_eq!(*again.key(), *session.key());
    }

    #[test]
    fn a_piece_out_of_place_is_refused() {
        let size = 2 * LARGE_CHUNK + 5;
        let (session, document) = (DocumentSession::new(), document(size));
        let pieces = seal(&session, &document);
        let other = seal(&DocumentSession::new(), &document);
        let mut opener = opener(&session, size);
        let mut changed = pieces[0].clone();
        changed[100] ^= 1;
        let cut = &pieces[0][..pieces[0].len() - 1];
        for bad in [&pieces[1][..], &other[0], &changed, cut, &[]] {
            assert!(opener.open(bad).is_err());
        }
        // None of them moved it.
        opener.open(&pieces[0]).unwrap();
        // The same again, and one left out.
        assert!(opener.open(&pieces[0]).is_err());
        assert!(opener.open(&pieces[2]).is_err());
        opener.open(&pieces[1]).unwrap();
        assert!(!opener.whole());
        opener.open(&pieces[2]).unwrap();
        assert!(opener.whole() && opener.open(&pieces[2]).is_err());
    }

    /// The size came over Olm: pieces of any other do not fit it.
    #[test]
    fn a_piece_of_another_length_is_refused() {
        let session = DocumentSession::new();
        let pieces = seal(&session, &document(100));
        for size in [99, 101, LARGE_CHUNK, LARGE_CHUNK + 100] {
            assert!(opener(&session, size).open(&pieces[0]).is_err(), "{size}");
        }
        let mut sealer = session.sealer();
        assert!(sealer.seal(&[]).is_err());
        assert!(sealer.seal(&vec![0; LARGE_CHUNK + 1]).is_err());
        assert!(DocumentOpener::new(b"no key", 1).is_err());
        assert!(DocumentOpener::new(&[], 1).is_err());
    }
}
