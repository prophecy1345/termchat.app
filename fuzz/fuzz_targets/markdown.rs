#![no_main]

use libfuzzer_sys::fuzz_target;
use termchat_engine::markdown::{Block, Span, parse};
use termchat_proto::{MAX_TEXT_BYTES, is_unsafe_char};

fn checked(text: &str) -> usize {
    assert!(text.chars().all(|ch| ch == '\n' || !is_unsafe_char(ch)));
    text.len()
}

fuzz_target!(|text: &str| {
    let result = parse(text);
    assert_eq!(result.is_some(), text.len() <= MAX_TEXT_BYTES);
    let Some(blocks) = result else {
        return;
    };
    assert!(blocks.len() <= text.len() + 1);
    let mut bytes = 0;
    let mut boxes = Vec::new();
    for block in blocks {
        let spans = match block {
            Block::Line { spans } | Block::Quote { spans } | Block::Bullet { spans } => spans,
            Block::Task { done, spans } => {
                boxes.push(done);
                spans
            }
            Block::Numbered { number, spans } => {
                bytes += checked(&number);
                spans
            }
            Block::Code { text, lines } => {
                if let Some(lines) = lines {
                    assert_eq!(lines.len(), text.split('\n').count());
                }
                bytes += checked(&text);
                continue;
            }
        };
        for span in spans {
            bytes += match span {
                Span::Plain { text }
                | Span::Bold { text }
                | Span::Italic { text }
                | Span::Strike { text }
                | Span::Code { text } => checked(&text),
                Span::Link { label, address } => {
                    assert!(!address.is_empty());
                    checked(&label) + checked(&address)
                }
                Span::Emoji {
                    reference,
                    name,
                    pack,
                } => {
                    assert!(reference.starts_with(':') && reference.ends_with(':'));
                    assert!(!name.is_empty());
                    checked(&name);
                    if let Some(pack) = &pack {
                        checked(pack);
                    }
                    // name and pack are cut out of reference: count its bytes once
                    checked(&reference)
                }
            };
        }
    }
    assert!(bytes <= text.len());
    let of = |text: &str| -> Vec<bool> {
        let tasks = termchat_engine::markdown::tasks(text);
        tasks.into_iter().map(|(done, _)| done).collect()
    };
    assert_eq!(of(text), boxes);
    for n in [0, boxes.len() / 2, boxes.len()] {
        let switched = termchat_engine::markdown::switch_task(text, n);
        assert_eq!(switched.is_some(), n < boxes.len());
        if let Some(switched) = switched {
            let mut want = boxes.clone();
            want[n] = !want[n];
            assert_eq!(of(&switched), want);
            assert_eq!(switched.lines().count(), text.lines().count());
        }
    }
    for cursor in [0, text.len() / 2, text.len()] {
        let mut edited = text.to_owned();
        if let Some(at) = termchat_engine::markdown::continue_list(&mut edited, cursor) {
            assert!(edited.is_char_boundary(at) && at <= edited.len());
        }
    }
    for block in termchat_engine::markdown::save_blocks(text) {
        assert!(block.text.ends_with('\n') && !block.text.ends_with("\n\n"));
        assert!(
            block
                .text
                .chars()
                .all(|c| matches!(c, '\n' | '\t') || (!is_unsafe_char(c) && c != '\u{200b}'))
        );
    }
});
