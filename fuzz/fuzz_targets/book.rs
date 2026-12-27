#![no_main]

use std::io::{Cursor, Write};
use std::sync::atomic::AtomicBool;

use libfuzzer_sys::fuzz_target;
use termchat_engine::books::{
    read, Paragraph, MAX_CHAPTER, MAX_CHAPTERS, MAX_PARAGRAPH, MAX_PICTURES, MAX_PIECES,
    MAX_TEXT, MAX_TITLE,
};
use termchat_engine::clean;
use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

/// The parts of an EPUB, cut at zero bytes: a ZIP's checksums would stop
/// every change to them.
fn epub(data: &[u8]) -> Vec<u8> {
    let names = ["META-INF/container.xml", "o/b.opf", "o/toc", "o/a.xhtml", "o/p.png"];
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for (name, part) in names.iter().zip(data.split(|b| *b == 0)) {
        zip.start_file(*name, stored).unwrap();
        zip.write_all(part).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

// ADR-102: any file at all; out comes an error or a book within the limits.
fuzz_target!(|data: &[u8]| {
    let made = data.strip_prefix(b"EPUB").map(epub);
    let data = made.as_deref().unwrap_or(data);
    let parsed = match read(data, &AtomicBool::new(false)) {
        Ok(p) => p,
        Err(_) => return,
    };
    let book = parsed.book;
    assert!(!book.chapters.is_empty() && book.chapters.len() <= MAX_CHAPTERS);
    assert!(parsed.pictures.len() <= MAX_PICTURES);
    let short = |s: &str| assert!(s.chars().count() <= MAX_TITLE && clean(s) == s);
    short(&book.title);
    short(&book.author);
    let (mut text, mut pieces) = (0, 0);
    for c in &book.chapters {
        short(&c.title);
        let mut chapter = 0;
        for p in &c.paragraphs {
            pieces += 1;
            match p {
                Paragraph::Picture(n) => {
                    assert!(n.is_none_or(|n| (n as usize) < parsed.pictures.len()))
                }
                Paragraph::Text { spans, .. } => {
                    let size: usize = spans.iter().map(|s| s.text.len()).sum();
                    assert!(size <= MAX_PARAGRAPH);
                    assert!(spans.iter().all(|s| !s.text.is_empty() && clean(&s.text) == s.text));
                    pieces += spans.len();
                    chapter += size;
                }
            }
        }
        assert!(chapter <= MAX_CHAPTER + MAX_PARAGRAPH);
        text += chapter;
    }
    assert!(text <= MAX_TEXT && pieces <= MAX_PIECES);
});
