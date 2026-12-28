use std::io::Write;

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use super::super::tests::{fb2, plain, png};
use super::*;

const CONTAINER: &str = r#"<?xml version="1.0"?><container><rootfiles><rootfile full-path="O E/book.opf"/></rootfiles></container>"#;

fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut z = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in files {
        let how = match *name {
            "mimetype" => CompressionMethod::Stored,
            _ => CompressionMethod::Deflated,
        };
        z.start_file(*name, SimpleFileOptions::default().compression_method(how))
            .unwrap();
        z.write_all(bytes).unwrap();
    }
    z.finish().unwrap().into_inner()
}

fn package(manifest: &str, spine: &str) -> String {
    format!(
        "<package xmlns:dc=\"d\"><metadata><dc:title>A &amp; B</dc:title><dc:creator>Ann Lee</dc:creator>\
         <dc:creator>Bo</dc:creator></metadata><manifest>{manifest}</manifest>{spine}</package>"
    )
}

fn page(body: &str) -> String {
    format!(
        "<!DOCTYPE html><html><head><title>no</title><style>p{{}}</style></head><body>{body}</body></html>"
    )
}

/// A book of these files beside the package.
fn epub(package: &str, files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut all: Vec<(&str, &[u8])> = vec![
        ("mimetype", b"application/epub+zip"),
        ("META-INF/container.xml", CONTAINER.as_bytes()),
        ("O E/book.opf", package.as_bytes()),
    ];
    all.extend_from_slice(files);
    zip(&all)
}

/// One page and nothing else.
fn small(body: &str) -> Vec<u8> {
    let item = "<item id=\"a\" href=\"a.xhtml\" media-type=\"application/xhtml+xml\"/>";
    let package = package(item, "<spine><itemref idref=\"a\"/></spine>");
    epub(&package, &[("O E/a.xhtml", page(body).as_bytes())])
}

fn parse(bytes: &[u8]) -> Result<Parsed, String> {
    super::super::read(bytes, &AtomicBool::new(false))
}

fn failed(bytes: &[u8]) -> String {
    parse(bytes).err().expect("opened")
}

const ITEMS: &str = r#"<item id="n" href="nav.xhtml" media-type="application/xhtml+xml" properties="scripted nav"/>
    <item id="x" href="toc.ncx" media-type="application/x-dtbncx+xml"/>
    <item id="c" href="cover.xhtml" media-type="application/xhtml+xml"/>
    <item id="one" href="text/one%20.xhtml" media-type="application/xhtml+xml"/>
    <item id="two" href="text/two.xhtml" media-type="application/xhtml+xml"/>
    <item id="css" href="a.css" media-type="text/css"/>"#;
const ORDER: &str = r#"<spine toc="x"><itemref idref="c"/><itemref idref="one"/><itemref idref="css"/><itemref idref="two"/></spine>"#;

fn pages() -> [(&'static str, Vec<u8>); 4] {
    let page = |body| page(body).into_bytes();
    [
        (
            "O E/cover.xhtml",
            page("<svg><image xlink:href=\"p/c.png\"/></svg>"),
        ),
        (
            "O E/text/one .xhtml",
            page(
                "<h1>First</h1><p>a <b>b</b> <i>c</i>&nbsp;&mdash; d<br/>next</p>\
                 <script>alert(1)</script><blockquote><p>said</p></blockquote><hr/>\
                 <img src=\"../p/c.png\"/><img src=\"https://evil.example/x.png\"/><img src=\"../../../x\"/>\
                 <h2 id=\"s\">Second</h2><p><a href=\"https://evil.example\">link</a></p>\
                 <table><tr><td>1</td><td>2</td></tr></table>",
            ),
        ),
        ("O E/text/two.xhtml", page("<p>goes on</p>")),
        ("O E/p/c.png", png()),
    ]
}

fn check(parsed: Parsed) {
    let Parsed { book, pictures } = parsed;
    assert_eq!((&*book.title, &*book.author), ("A & B", "Ann Lee, Bo"));
    let titles: Vec<_> = book.chapters.iter().map(|c| &*c.title).collect();
    assert_eq!(titles, ["", "One", "Two"]);
    assert_eq!(plain(&book.chapters[0]), ["picture:Some(0)"]);
    assert_eq!(
        plain(&book.chapters[1]),
        [
            "Heading:First",
            "Text:a *b* /c/\u{a0}— d",
            "Text:next",
            "Quote:said",
            "Text:",
            "picture:Some(0)",
            "picture:None",
            "picture:None",
        ]
    );
    assert_eq!(
        plain(&book.chapters[2]),
        ["Heading:Second", "Text:link", "Text:1 2", "Text:goes on"]
    );
    assert_eq!(pictures, [Some(png())]);
}

#[test]
fn both_kinds_of_contents_name_the_chapters() {
    let nav = "<html><body><nav epub:type=\"landmarks\"><a href=\"cover.xhtml\">Cover</a></nav>\
               <nav epub:type=\"toc\"><ol><li><a href=\"text/one%20.xhtml\"><span>O</span>ne</a><ol><li>\
               <a href=\"text/one%20.xhtml#s\">Two</a></li></ol></li></ol></nav></body></html>";
    let ncx = "<ncx><docTitle><text>B</text></docTitle><navMap><navPoint><navLabel><text>One</text></navLabel>\
               <content src=\"text/one%20.xhtml\"/><navPoint><navLabel><text>Two</text></navLabel>\
               <content src=\"text/one%20.xhtml#s\"/></navPoint></navPoint></navMap>\
               <pageList><pageTarget><navLabel><text>7</text></navLabel><content src=\"text/two.xhtml\"/></pageTarget></pageList></ncx>";
    let pages = pages();
    let mut files: Vec<(&str, &[u8])> = pages.iter().map(|(n, b)| (*n, &**b)).collect();
    files.push(("O E/nav.xhtml", nav.as_bytes()));
    let new = epub(&package(ITEMS, ORDER), &files);
    assert!(is_book("a", &new));
    check(parse(&new).unwrap());
    files.pop();
    files.push(("O E/toc.ncx", ncx.as_bytes()));
    let old = ITEMS.replace("scripted nav", "");
    check(parse(&epub(&package(&old, ORDER), &files)).unwrap());
}

#[test]
fn without_contents_headings_name_the_chapters() {
    let pages = pages();
    let files: Vec<(&str, &[u8])> = pages.iter().map(|(n, b)| (*n, &**b)).collect();
    let items = ITEMS.replace("scripted nav", "");
    let book = parse(&epub(&package(&items, ORDER), &files)).unwrap().book;
    let titles: Vec<_> = book.chapters.iter().map(|c| &*c.title).collect();
    assert_eq!(titles, ["", "First", ""]);
}

#[test]
fn fb2_in_a_zip_is_read() {
    let book = fb2("<body><p>text</p></body>");
    let packed = zip(&[("read me.txt", b"x"), ("Book.FB2", book.as_bytes())]);
    assert_eq!(parse(&packed).unwrap().book.title, "A Book");
    assert!(is_book("a", &zip(&[("Book.FB2", b"x")])));
    assert!(!is_book(
        "a",
        &zip(&[("mimetype", b"application/vnd.oasis")])
    ));
    let other = zip(&[("a.txt", b"x")]);
    assert!(!is_book("a.zip", &other) && is_book("A.EPUB", &other));
    assert!(!is_book("a.epub", b"plain text"));
    assert_eq!(failed(&zip(&[("a.txt", b"x")])), CANNOT);
    // Too long for a plain FB2, though it packs well.
    let long = vec![b' '; MAX_FILE + 1];
    assert_eq!(failed(&zip(&[("a.fb2", &long)])), TOO_LARGE);
}

#[test]
fn a_protected_book_says_so_and_fonts_do_not_count() {
    let lock = |what: &str| {
        let xml = format!("<encryption><e><CipherReference URI=\"{what}\"/></e></encryption>");
        let item = "<item id=\"a\" href=\"a.xhtml\" media-type=\"application/xhtml+xml\"/>";
        let package = package(item, "<spine><itemref idref=\"a\"/></spine>");
        let page = page("<p>x</p>");
        let files: [(&str, &[u8]); 2] = [
            ("META-INF/encryption.xml", xml.as_bytes()),
            ("O E/a.xhtml", page.as_bytes()),
        ];
        epub(&package, &files)
    };
    assert_eq!(failed(&lock("O%20E/a.xhtml")), PROTECTED);
    assert_eq!(failed(&lock("O E/book.opf")), PROTECTED);
    assert!(parse(&lock("O E/font.otf")).is_ok());
}

#[test]
fn a_bomb_is_counted_by_what_comes_out() {
    let part = vec![b' '; 24 << 20];
    let names: Vec<String> = (0..6).map(|n| format!("O E/{n}.png")).collect();
    let body: String = (0..6).map(|n| format!("<img src=\"{n}.png\"/>")).collect();
    let item = "<item id=\"a\" href=\"a.xhtml\" media-type=\"application/xhtml+xml\"/>";
    let package = package(item, "<spine><itemref idref=\"a\"/></spine>");
    let page = page(&body);
    let mut files: Vec<(&str, &[u8])> = names.iter().map(|n| (&**n, &*part)).collect();
    files.push(("O E/a.xhtml", page.as_bytes()));
    let bomb = epub(&package, &files);
    assert!(bomb.len() < 1 << 20);
    assert_eq!(failed(&bomb), TOO_LARGE);
    // The size it names is not believed: said to be 1 byte, it is refused or
    // read, and never past the limit.
    let mut lies = small("<p>text</p>");
    let at = lies.windows(4).rposition(|w| w == b"PK\x01\x02").unwrap();
    lies[at + 24..at + 28].copy_from_slice(&1u32.to_le_bytes());
    let _ = parse(&lies);
    lies[at + 24..at + 28].copy_from_slice(&u32::MAX.to_le_bytes());
    let _ = parse(&lies);

    let names: Vec<String> = (0..=MAX_FILES).map(|n| n.to_string()).collect();
    let many: Vec<(&str, &[u8])> = names.iter().map(|n| (&**n, &b""[..])).collect();
    assert_eq!(failed(&zip(&many)), TOO_LARGE);
}

/// Audit 2026-12-27: one file could take all 128 MiB, and be copied on.
#[test]
fn no_one_file_is_unpacked_past_the_limit() {
    let item = "<item id=\"a\" href=\"a.xhtml\" media-type=\"application/xhtml+xml\"/>";
    let package = package(item, "<spine><itemref idref=\"a\"/></spine>");
    let mut long = png();
    long.resize(MAX_FILE + 1, 0);
    let text = page("<p>x</p><img src=\"p.png\"/>");
    let with = |picture: &[u8]| {
        epub(
            &package,
            &[("O E/a.xhtml", text.as_bytes()), ("O E/p.png", picture)],
        )
    };
    assert_eq!(parse(&with(&long)).unwrap().pictures, [None]);
    long.pop();
    assert_eq!(parse(&with(&long)).unwrap().pictures, [Some(long)]);
    let blank = " ".repeat(MAX_FILE);
    assert_eq!(failed(&small(&blank)), TOO_LARGE);

    let stopped = super::super::read(&small("<p>x</p>"), &AtomicBool::new(true));
    assert!(stopped.is_err());
}

/// Audit 2026-12-27: contents and encrypted files were added past the limit.
#[test]
fn every_list_of_a_package_has_a_limit() {
    let walked = |xml: &str, root| {
        let mut lists = Lists::default();
        let cancel = AtomicBool::new(false);
        walk(xml, &cancel, (root, In::Other), &mut lists).map(|_| ())
    };
    let new = |n| format!("<html><nav type=\"toc\">{}</nav></html>", "<a/>".repeat(n));
    let old = |n| format!("<ncx><navMap>{}</navMap></ncx>", "<navLabel/>".repeat(n));
    let locked = |n| {
        let all: String = (0..n)
            .map(|i| format!("<CipherReference URI=\"{i}\"/>"))
            .collect();
        format!("<encryption>{all}</encryption>")
    };
    assert_eq!(walked(&new(MAX_PIECES), "html"), Ok(()));
    assert_eq!(walked(&new(MAX_PIECES + 1), "html"), Err(TOO_LARGE.into()));
    assert_eq!(walked(&old(MAX_PIECES), "ncx"), Ok(()));
    assert_eq!(walked(&old(MAX_PIECES + 1), "ncx"), Err(TOO_LARGE.into()));
    assert_eq!(walked(&locked(MAX_FILES), "encryption"), Ok(()));
    let over = walked(&locked(MAX_FILES + 1), "encryption");
    assert_eq!(over, Err(TOO_LARGE.into()));
}

#[test]
fn a_broken_archive_is_refused() {
    let whole = small("<p>text</p>");
    assert!(parse(&whole).is_ok());
    for n in 0..whole.len() {
        assert!(parse(&whole[..n]).is_err(), "cut at {n}");
    }
    // Any one byte changed: a book or an error, never a panic.
    for n in 0..whole.len() {
        let mut bad = whole.clone();
        bad[n] ^= 0xff;
        let _ = parse(&bad);
    }
    // Two files of one name: one of them is read, and nothing else happens.
    let mut twice = epub(
        &package(
            "<item id=\"a\" href=\"a.xhtml\" media-type=\"text/html\"/>",
            "<spine><itemref idref=\"a\"/></spine>",
        ),
        &[
            ("O E/a.xhtml", page("<p>one</p>").as_bytes()),
            ("O E/b.xhtml", page("<p>two</p>").as_bytes()),
        ],
    );
    for n in 0..twice.len() - 11 {
        if &twice[n..n + 11] == b"O E/b.xhtml" {
            twice[n + 4] = b'a';
        }
    }
    if let Ok(p) = parse(&twice) {
        let text = plain(&p.book.chapters[0]);
        assert!(text == ["Text:one"] || text == ["Text:two"], "{text:?}");
    }
    // A file of the text is not there.
    let item = "<item id=\"a\" href=\"a.xhtml\" media-type=\"text/html\"/>";
    let order = "<spine><itemref idref=\"a\"/></spine>";
    assert_eq!(failed(&epub(&package(item, order), &[])), CANNOT);
    assert_eq!(failed(&epub(&package("", order), &[])), CANNOT);
    assert_eq!(failed(&small("<p>not closed")), CANNOT);
    assert_eq!(failed(&small("")), "there is no text in this book");
}

#[test]
fn an_address_stays_in_the_book() {
    let to = |from, to| follow(from, to).map(|(a, b)| format!("{a}|{b}"));
    assert_eq!(to("a/b.x", "../c%20d.x#e").as_deref(), Some("c d.x|e"));
    assert_eq!(to("a/b.x", "#e").as_deref(), Some("a/b.x|e"));
    assert_eq!(to("b.x", "./c/./d.x").as_deref(), Some("c/d.x|"));
    for out in [
        "../../x",
        "/etc/passwd",
        "https://x/y",
        "file:x",
        "%2e%2e/%2e%2e/x",
    ] {
        assert_eq!(to("a/b.x", out), None, "{out}");
    }
    assert_eq!(unquote("%d0%b6%"), "ж%");
    assert_eq!(unquote("%zz%4"), "%zz%4");
}

/// ADR-104: told by the book, or a sign that leads down to plain text.
#[test]
fn footnotes_of_an_epub() {
    let one = page(
        "<h1 id=\"h\">First</h1><p id=\"r\">a<a epub:type=\"x noteref\" href=\"two.xhtml#n1\">1</a>\
         b<a href=\"two.xhtml#n2\"><sup>[2]</sup></a> c<a href=\"two.xhtml#n2\">words</a>\
         d<a href=\"two.xhtml#h\">3</a> e<a href=\"https://evil.example/#n1\">4</a>\
         f<a role=\"doc-noteref\" href=\"#s\">5</a> g<a href=\"two.xhtml\">6</a></p>\
         <aside id=\"s\"><p>Aside.</p><p>More.</p></aside><p>goes on</p>",
    );
    let two = page(
        "<h1 id=\"h\">Notes</h1><p id=\"n1\">One.</p>\
         <p><a id=\"n2\" href=\"text/../one%20.xhtml#r\">2</a> Two.</p>",
    );
    let files = [
        ("O E/cover.xhtml", page("")),
        ("O E/text/one .xhtml", one),
        ("O E/text/two.xhtml", two),
    ];
    let files: Vec<_> = files.iter().map(|(n, b)| (*n, b.as_bytes())).collect();
    let items = ITEMS.replace("scripted nav", "");
    let book = parse(&epub(&package(&items, ORDER), &files)).unwrap().book;
    assert_eq!(
        plain(&book.chapters[0])[1],
        "Text:a1^0b[2]^1 cwordsd3 e4f5^2 g6"
    );
    assert_eq!(plain(&book.chapters[1])[2], "Text:2 Two.");
    // The chapter of the cover is empty, and gone.
    assert_eq!(book.notes, [Note(1, 1, 1), Note(1, 2, 1), Note(0, 2, 2)]);
}

/// Each link by itself; and a note is only what its own element holds.
#[test]
fn a_footnote_is_no_other_link_and_no_other_text() {
    let one = page(
        "<p>a<a href=\"#n\">more</a> b<a role=\"doc-noteref\" href=\"#n\">*</a>\
         c<a role=\"doc-noteref\" href=\"#none\">1</a>\
         d<a role=\"doc-noteref\" href=\"#line\">2</a>\
         e<a role=\"doc-noteref\" href=\"#in\">3</a></p>\
         <aside id=\"none\"></aside><p id=\"n\">Note.</p>\
         <a id=\"line\"/><hr/><p>After a line.</p>\
         <aside id=\"in\"><hr/></aside><p>Last.</p>",
    );
    let files = [("O E/text/one .xhtml", one.as_bytes())];
    let items = ITEMS.replace("scripted nav", "");
    let order = "<spine><itemref idref=\"one\"/></spine>";
    let book = parse(&epub(&package(&items, order), &files)).unwrap().book;
    let lines = plain(&book.chapters[0]);
    assert_eq!(lines[0], "Text:amore b*^0c1d2^1e3");
    let text = |n: &Note| lines[n.1 as usize].as_str();
    let notes: Vec<_> = book.notes.iter().map(text).collect();
    assert_eq!(notes, ["Text:Note.", "Text:After a line."]);
}

#[test]
fn a_name_at_the_end_of_a_file_is_not_the_next_one() {
    let one = page(r##"<p>A<a role="doc-noteref" href="#n">1</a></p><a id="n"/>"##);
    let two = page("<p>Next chapter, not a note.</p>");
    let cover = page("");
    let files = [
        ("O E/cover.xhtml", cover.as_bytes()),
        ("O E/text/one .xhtml", one.as_bytes()),
        ("O E/text/two.xhtml", two.as_bytes()),
    ];
    let items = ITEMS.replace("scripted nav", "");
    let book = parse(&epub(&package(&items, ORDER), &files)).unwrap().book;
    assert!(book.notes.is_empty(), "{:?}", book.notes);
}
