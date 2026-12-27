//! ADR-102: a backup picked by hand, any bytes at all, before and after its
//! password: the header with the length, and the state with its list of books.
#![no_main]

use std::sync::LazyLock;

use libfuzzer_sys::fuzz_target;
use termchat_core::store::{backup_main, backup_params, open_backup, seal_with_books};
use termchat_core::{create_file_key, Client, FileKey, KdfParams};
use termchat_engine::data::Data;

const CHEAP: KdfParams = KdfParams { m_kib: 8, t: 1, p: 1 };
static KEY: LazyLock<FileKey> = LazyLock::new(|| create_file_key(b"x", CHEAP).unwrap());

fuzz_target!(|data: &[u8]| {
    let _ = backup_main(data);
    // Any other cost would only run Argon2 for longer.
    if backup_params(data).is_ok_and(|p| p == CHEAP) {
        assert!(open_backup(b"x", data).is_err());
    }
    let _ = std::str::from_utf8(data).map(Data::from_json);
    let mut file = seal_with_books(&KEY, data).unwrap();
    let end = file.len();
    file.extend_from_slice(data);
    assert_eq!(backup_main(&file), Ok(Some(end)));
    let (_, plain) = open_backup(b"x", &file).unwrap();
    assert_eq!(plain.as_slice(), data);
    let _ = Client::load_backup(b"x", &file);
});
