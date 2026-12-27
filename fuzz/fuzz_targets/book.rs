#![no_main]

use std::sync::atomic::AtomicBool;

use libfuzzer_sys::fuzz_target;
use termchat_engine::books::{
    read, Paragraph, MAX_CHAPTER, MAX_CHAPTERS, MAX_PARAGRAPH, MAX_PICTURES, MAX_PIECES,
    MAX_TEXT, MAX_TITLE,
};
use termchat_engine::clean;

// ADR-102: any file at all; out comes an error or a book within the limits.
fuzz_target!(|data: &[u8]| {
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
