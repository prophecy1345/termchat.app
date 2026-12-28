use super::*;

pub(crate) fn fb2(body: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<FictionBook xmlns:l=\"x\"><description><title-info>\
         <author><first-name>Ann</first-name><last-name>Lee</last-name></author>\
         <book-title>A  Book</book-title></title-info></description>{body}</FictionBook>"
    )
}

fn parse(text: &str) -> Result<Parsed, String> {
    read(text.as_bytes(), &AtomicBool::new(false))
}

fn failed(text: &str) -> String {
    match parse(text) {
        Err(why) => why,
        Ok(_) => panic!("opened"),
    }
}

/// Each paragraph as `kind:text`, with `*` for bold and `/` for italic.
pub(crate) fn plain(c: &Chapter) -> Vec<String> {
    let line = |p: &Paragraph| match p {
        Paragraph::Picture(n) => format!("picture:{n:?}"),
        Paragraph::Text { kind, spans } => {
            let mut out = format!("{kind:?}:");
            for s in spans {
                let mark = format!(
                    "{}{}",
                    ["", "*"][s.bold as usize],
                    ["", "/"][s.italic as usize]
                );
                let note = s.note.map_or(String::new(), |n| format!("^{n}"));
                out += &format!("{mark}{}{note}{mark}", s.text);
            }
            out
        }
    };
    c.paragraphs.iter().map(line).collect()
}

pub(crate) fn png() -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbImage::new(3, 2)
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

#[test]
fn a_book_becomes_chapters_and_paragraphs() {
    let text = fb2(&format!(
        "<body name=\"notes\"><section id=\"n1\"><title><p>1</p></title><p>A note.</p></section></body>\
         <body><title><p>A Book</p></title>\
         <section><title><p>Part</p><p>One</p></title>\
         <epigraph><p>Wise</p><text-author>Someone</text-author></epigraph>\
         <section><title><p>First</p></title>\n <p>Plain <strong>bold <emphasis>both</emphasis></strong>\n   end\
         <a l:href=\"https://evil.example\" type=\"note\">[1]</a> 2 &lt; 3 &#1078; &who;</p>\
         <empty-line/><empty-line/><subtitle>* * *</subtitle>\
         <poem><stanza><v>line one</v><v>line two</v></stanza></poem>\
         <image l:href=\"#p.png\"/><image l:href=\"https://evil.example/x.png\"/><image l:href=\"#none\"/>\
         <table><tr><th>a</th><td>b</td></tr></table></section></section></body>\
         <binary id=\"p.png\" content-type=\"image/png\">{}\n</binary>",
        B64.encode(png())
    ));
    let Parsed { book, pictures } = parse(&text).unwrap();
    assert_eq!((&*book.title, &*book.author), ("A Book", "Ann Lee"));
    let titles: Vec<_> = book.chapters.iter().map(|c| &*c.title).collect();
    assert_eq!(titles, ["A Book", "Part One", "First", "Notes"]);
    assert_eq!(
        plain(&book.chapters[1]),
        ["Heading:Part", "Heading:One", "Quote:Wise", "Quote:Someone"]
    );
    assert_eq!(
        plain(&book.chapters[2]),
        [
            "Heading:First",
            "Text:Plain *bold **/both*/ end[1] 2 < 3 ж &who;",
            "Text:",
            "Heading:* * *",
            "Verse:line one",
            "Verse:line two",
            "Text:",
            "picture:Some(0)",
            "picture:None",
            "picture:Some(1)",
            "Text:a b",
        ]
    );
    assert_eq!(plain(&book.chapters[3]), ["Heading:1", "Text:A note."]);
    assert_eq!(pictures, [Some(png()), None]);
}

fn note(book: &Book, n: usize) -> Vec<String> {
    let Note(chapter, first, count) = book.notes[n];
    let all = plain(&book.chapters[chapter as usize]);
    all[first as usize..(first + count) as usize].to_vec()
}

/// ADR-104: only links inside the book, only to notes that are there.
#[test]
fn footnotes_lead_to_their_text() {
    let text = fb2(
        "<body><section><title><p>One</p></title><p>a<a l:href=\"#n2\" type=\"note\">[2]</a> b\
         <a l:href=\"#n1\"><sup>1</sup></a> <a l:href=\"#n2\">again</a>\
         <a l:href=\"#none\" type=\"note\">[3]</a><a l:href=\"#far\">4</a>\
         <a l:href=\"https://evil.example#n1\" type=\"note\">[5]</a>\
         <a l:href=\"#told\" type=\"note\">*</a></p></section><section/>\
         <section id=\"far\"><title><p>Two</p></title><p>x</p><p id=\"told\">Told.</p><p>y</p></section></body>\
         <body name=\"notes\"><title><p>Notes</p></title>\
         <section id=\"n1\"><title><p>1</p></title><p>First.</p><p>More.</p></section>\
         <section id=\"n2\"><p>Second.<a l:href=\"#n2\">self</a></p></section>\
         <section id=\"n2\"><p>Twice.</p></section></body>",
    )
    .replace("<book-title>", "<lang>r\u{202e}u-RU!</lang><book-title>");
    let book = parse(&text).unwrap().book;
    assert_eq!(book.lang, "ru-RU");
    assert_eq!(
        plain(&book.chapters[0])[1],
        "Text:a[2]^0 b1^1 again^0[3]4[5]*^2"
    );
    assert_eq!(note(&book, 0), ["Text:Second.self^0"]);
    assert_eq!(note(&book, 1), ["Heading:1", "Text:First.", "Text:More."]);
    assert_eq!(note(&book, 2), ["Text:Told."]);
    assert!(notes_lead(&book.notes, &book.chapters));
    assert_eq!(book.notes.len(), 3);
}

#[test]
fn notes_have_a_limit() {
    let many = |n: usize| {
        let mut text = String::from("<body><p>");
        for i in 0..n {
            text += &format!("<a l:href=\"#{i}\">{}</a>", i % 10);
        }
        text += "</p></body><body name=\"notes\">";
        for i in 0..n {
            text += &format!("<p id=\"{i}\">x</p>");
        }
        fb2(&(text + "</body>"))
    };
    assert_eq!(parse(&many(MAX_NOTES)).unwrap().book.notes.len(), MAX_NOTES);
    assert_eq!(failed(&many(MAX_NOTES + 1)), TOO_LARGE);
    // Names are kept, so long ones are not, and not too many.
    let mut links = Links::default();
    let long = |n| "x".repeat(n);
    assert!(links.link(long(MAX_NAME), true).is_some() && links.anchor(long(MAX_NAME)).is_some());
    assert!(links.link(long(MAX_NAME + 1), true).is_none());
    assert!(links.anchor(long(MAX_NAME + 1)).is_none());
    for n in 1..MAX_LINKS {
        assert!(links.link(n.to_string(), true).is_some() && links.anchor(n.to_string()).is_some());
    }
    assert!(links.link("a".into(), true).is_none() && links.anchor("a".into()).is_none());
    assert_eq!(links.link("7".into(), true), Some(7));
    let there = [Chapter {
        title: String::new(),
        paragraphs: vec![Paragraph::EMPTY; 3],
    }];
    assert!(notes_lead(&[Note(0, 0, 3), Note(0, 2, 1)], &there));
    for bad in [
        Note(0, 0, 0),
        Note(0, 3, 1),
        Note(0, 1, 3),
        Note(1, 0, 1),
        Note(0, u32::MAX, u32::MAX),
    ] {
        assert!(!notes_lead(&[bad], &there), "{bad:?}");
    }
}

/// Only the notes go to the end; another name says nothing.
#[test]
fn a_body_with_a_name_keeps_its_chapters() {
    let text = "<body name=\"main\"><section><title><p>One</p></title><p>x</p></section></body>";
    let book = parse(&fb2(text)).unwrap().book;
    assert_eq!(book.chapters[0].title, "One");
}

#[test]
fn windows_1251_is_read_and_the_rest_refused() {
    let text = fb2("<body><p>Ёж — это №1</p></body>").replace("utf-8", "Windows-1251");
    let table: HashMap<char, u8> = (0..=255).map(|b| (cp1251(b), b)).collect();
    let bytes: Vec<u8> = text.chars().map(|c| table[&c]).collect();
    let none = AtomicBool::new(false);
    let book = read(&bytes, &none).unwrap().book;
    assert_eq!(plain(&book.chapters[0]), ["Text:Ёж — это №1"]);
    assert_eq!((cp1251(0xc0), cp1251(0xff)), ('А', 'я'));

    for name in ["koi8-r", "utf-16"] {
        assert_eq!(failed(&text.replace("Windows-1251", name)), ENCODING);
    }
    // Said to be UTF-8, and is not.
    let wrong = String::from_utf8_lossy(&bytes[..60]).replace("Windows-1251", "utf-8");
    let wrong = [wrong.as_bytes(), &bytes[60..]].concat();
    assert_eq!(read(&wrong, &none).err().unwrap(), ENCODING);
}

#[test]
fn nothing_unsafe_reaches_the_screen() {
    let text = fb2("<body><section><title><p>T\u{202e}x</p></title><p>a\u{202e}b\u{7}c&#x202E;&#27;[2Jd</p></section></body>")
        .replace("A  Book", "Bo\u{202e}ok&#8238;");
    let book = parse(&text).unwrap().book;
    assert_eq!(book.title, "Book");
    assert_eq!(book.chapters[0].title, "Tx");
    assert_eq!(plain(&book.chapters[0])[1], "Text:abc[2Jd");
}

#[test]
fn entities_and_the_dtd_are_not_expanded() {
    let text = fb2("<body><p>&a;&file;&nbsp;</p></body>").replace(
        "?>\n",
        "?>\n<!DOCTYPE x [<!ENTITY a \"boom\"><!ENTITY file SYSTEM \"file:///etc/passwd\">]>",
    );
    assert_eq!(
        plain(&parse(&text).unwrap().book.chapters[0]),
        ["Text:&a;&file;&nbsp;"]
    );
}

#[test]
fn a_broken_file_is_refused_everywhere_it_may_be_cut() {
    let whole = fb2("<body><p>text</p></body><binary id=\"a\">AAAA</binary>");
    assert!(parse(&whole).is_ok());
    for n in 0..whole.len() {
        assert!(parse(&whole[..n]).is_err(), "cut at {n}");
    }
    for bad in [
        "",
        "<html><body>x</body></html>",
        &whole.replace("</p>", "</q>"),
        &format!("{whole}{whole}"),
        &fb2("<body><section/></body>"),
        &fb2(""),
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn a_book_over_a_limit_is_refused_whole() {
    let deep = |n: usize| {
        let (a, b) = ("<section>".repeat(n), "</section>".repeat(n));
        fb2(&format!("<body>{a}<p>x</p>{b}</body>"))
    };
    // FictionBook, body and p are three of them.
    assert!(parse(&deep(MAX_DEPTH - 3)).is_ok());
    assert_eq!(failed(&deep(MAX_DEPTH - 2)), CANNOT);
    assert_eq!(failed(&deep(100_000)), CANNOT);

    let many = |one: &str, n: usize| fb2(&format!("<body>{}</body>", one.repeat(n)));
    assert!(parse(&many("<p>x</p>", MAX_PIECES / 2)).is_ok());
    assert_eq!(failed(&many("<p>x</p>", MAX_PIECES / 2 + 1)), TOO_LARGE);
    assert_eq!(
        failed(&many("<strong>x</strong>y", MAX_PIECES / 2 + 1)),
        TOO_LARGE
    );
    let chapter = "<section><title><p>x</p></title></section>";
    assert!(parse(&many(chapter, MAX_CHAPTERS)).is_ok());
    assert_eq!(failed(&many(chapter, MAX_CHAPTERS + 1)), TOO_LARGE);
    let pictures = |n| {
        let all: String = (0..n).map(|n| format!("<image href=\"#{n}\"/>")).collect();
        fb2(&format!("<body>{all}</body>"))
    };
    assert_eq!(
        parse(&pictures(MAX_PICTURES)).unwrap().pictures.len(),
        MAX_PICTURES
    );
    assert_eq!(failed(&pictures(MAX_PICTURES + 1)), TOO_LARGE);
    let binaries: String = (0..=MAX_BINARIES)
        .map(|n| format!("<binary id=\"{n}\">AAAA</binary>"))
        .collect();
    assert_eq!(failed(&fb2(&binaries)), TOO_LARGE);
    assert_eq!(failed(&many(&"x".repeat(1024), (16 << 10) + 1)), TOO_LARGE);
    assert_eq!(
        read(&vec![b' '; MAX_FILE + 1], &AtomicBool::new(false))
            .err()
            .unwrap(),
        TOO_LARGE
    );
}

#[test]
fn a_huge_paragraph_and_a_book_without_chapters_are_cut() {
    let long = "ж".repeat(MAX_CHAPTER);
    let book = parse(&fb2(&format!("<body><p>{long}</p><p>end</p></body>")))
        .unwrap()
        .book;
    let mut all = String::new();
    for c in &book.chapters {
        let mut size = 0;
        for p in &c.paragraphs {
            let Paragraph::Text { spans, .. } = p else {
                panic!()
            };
            let text: String = spans.iter().map(|s| &*s.text).collect();
            assert!(text.len() <= MAX_PARAGRAPH);
            size += text.len();
            all += &text;
        }
        assert!(size <= MAX_CHAPTER + MAX_PARAGRAPH);
    }
    assert!(book.chapters.len() > 1);
    assert_eq!(all, long + "end");
    let title = format!(
        "<body><section><title><p>{}</p></title></section></body>",
        "x".repeat(5000)
    );
    let book = parse(&fb2(&title)).unwrap().book;
    assert_eq!(book.chapters[0].title.len(), MAX_TITLE);
}

/// Attributes and names in numbers that a slow check would choke on.
#[test]
fn odd_markup_takes_no_long_time() {
    let attributes: String = (0..200_000).map(|n| format!(" a{n}=\"\"")).collect();
    let start = std::time::Instant::now();
    let text = fb2(&format!("<body><image{attributes}/><p>x</p></body>"));
    parse(&text).unwrap();
    let _ = parse(&fb2(&format!(
        "<body><p>{}</p></body>",
        "&".repeat(1 << 20)
    )));
    let _ = parse(&fb2(&"<!--".repeat(1 << 18)));
    assert!(start.elapsed() < std::time::Duration::from_secs(20));
}

#[test]
fn a_cancelled_book_stops() {
    let why = read(
        fb2("<body><p>x</p></body>").as_bytes(),
        &AtomicBool::new(true),
    );
    assert_eq!(why.err().unwrap(), "cancelled");
}

#[test]
fn a_book_is_told_by_its_first_bytes() {
    assert!(is_book("a", fb2("").as_bytes()));
    assert!(!is_book("a", b"<?xml version=\"1.0\"?><html>"));
    assert!(!is_book("a", b""));
}
