#![no_main]

use libfuzzer_sys::fuzz_target;
use termchat_proto::{
    Carried, CarriedReader, carried_piece_len, carried_pieces, read_carried, write_carried,
    write_carried_start,
};

// ADR-097: a file from a stick that anyone may have had.
fuzz_target!(|data: &[u8]| {
    if let Ok(envelopes) = read_carried(data) {
        assert_eq!(write_carried(&envelopes).as_deref(), Ok(data));
    }
    // Amendment 2: with documents, read piece by piece.
    let mut reader = CarriedReader::default();
    let (mut rest, mut envelopes, mut files) = (data, Vec::new(), 0);
    let mut documents = Vec::new();
    while reader.need() > 0 {
        assert!(reader.need() <= 1 << 20);
        let Some((next, tail)) = rest.split_at_checked(reader.need()) else {
            return;
        };
        match reader.feed(next) {
            Ok(Some(Carried::Envelope(e))) => envelopes.push(e),
            Ok(Some(Carried::File(pieces))) => {
                files += 1;
                documents.extend(carried_pieces(pieces.into()).unwrap());
            }
            Ok(Some(Carried::Piece)) => {
                documents.extend(carried_piece_len(next.len()).unwrap());
                documents.extend(next);
            }
            Ok(None) => {}
            Err(_) => return,
        }
        rest = tail;
    }
    if files > 0 && rest.is_empty() {
        let mut out = write_carried_start(&envelopes, files).unwrap();
        out.extend(documents);
        assert_eq!(out, data);
    }
});
