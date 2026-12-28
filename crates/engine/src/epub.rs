//! ADR-102: EPUB, and FB2 in a ZIP. Unpacked in memory, never to disk, and
//! by the bytes that really come out.

use std::collections::HashSet;
use std::io::{Cursor, Read};

use zip::ZipArchive;

use super::*;

const MAX_FILES: usize = 10_000;
const MAX_UNPACKED: u64 = 128 << 20;
const PROTECTED: &str = "this book is copy-protected (DRM) and cannot be opened";

/// The name of a ZIP's first file; `None`: not a ZIP.
pub(super) fn first_name(bytes: &[u8]) -> Option<&[u8]> {
    if !bytes.starts_with(b"PK\x03\x04") {
        return None;
    }
    let len = u16::from_le_bytes([*bytes.get(26)?, *bytes.get(27)?]);
    bytes.get(30..30 + usize::from(len))
}

struct Files<'a> {
    zip: ZipArchive<Cursor<&'a [u8]>>,
    left: u64,
    cancel: &'a AtomicBool,
}

impl<'a> Files<'a> {
    fn open(bytes: &'a [u8], cancel: &'a AtomicBool) -> Result<Self, String> {
        // Before the list is read: each entry of it costs memory.
        if bytes.windows(4).filter(|w| w == b"PK\x01\x02").count() > MAX_FILES {
            return Err(TOO_LARGE.into());
        }
        Ok(Self {
            zip: ZipArchive::new(Cursor::new(bytes)).map_err(|_| CANNOT)?,
            left: MAX_UNPACKED,
            cancel,
        })
    }

    /// `None`: no such file. One longer than `MAX_FILE` is cut right after it.
    fn unpack(&mut self, name: &str) -> Result<Option<Vec<u8>>, String> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let Some(n) = self.zip.index_for_name(name) else {
            return Ok(None);
        };
        let file = self.zip.by_index(n).map_err(|_| CANNOT)?;
        let mut out = Vec::new();
        let read = file
            .take(self.left.min(MAX_FILE as u64) + 1)
            .read_to_end(&mut out);
        read.map_err(|_| CANNOT)?;
        self.left = (self.left.checked_sub(out.len() as u64)).ok_or(TOO_LARGE)?;
        Ok(Some(out))
    }

    fn read(&mut self, name: &str) -> Result<Option<Vec<u8>>, String> {
        match self.unpack(name)? {
            Some(file) if file.len() > MAX_FILE => Err(TOO_LARGE.into()),
            file => Ok(file),
        }
    }

    fn need(&mut self, name: &str) -> Result<Vec<u8>, String> {
        self.read(name)?.ok_or_else(|| CANNOT.into())
    }
}

/// Where `to` leads from the file `from`: a file in the book and a place in
/// it. `None`: out of the book.
fn follow(from: &str, to: &str) -> Option<(String, String)> {
    let (path, place) = to.split_once('#').unwrap_or((to, ""));
    if path.contains(':') || path.starts_with('/') {
        return None;
    }
    if path.is_empty() {
        return Some((from.into(), unquote(place)));
    }
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop();
    let path = unquote(path);
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => drop(parts.pop()?),
            part => parts.push(part),
        }
    }
    Some((parts.join("/"), unquote(place)))
}

/// `%20` and the like.
fn unquote(s: &str) -> String {
    let mut out = Vec::with_capacity(s.len());
    let mut rest = s.as_bytes();
    while let [b, tail @ ..] = rest {
        let hex = |b: &u8| char::from(*b).to_digit(16);
        (rest, _) = match tail {
            [h, l, after @ ..] if *b == b'%' && hex(h).is_some() && hex(l).is_some() => {
                let byte = hex(h).zip(hex(l)).map_or(0, |(h, l)| h * 16 + l);
                (after, out.push(byte as u8))
            }
            _ => (tail, out.push(*b)),
        };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Files that are lists: what is in them is told by names alone.
#[derive(Default)]
struct Lists {
    /// `container.xml`: the first package.
    package: Option<String>,
    /// `encryption.xml`: files that are encrypted.
    encrypted: HashSet<String>,
    title: String,
    author: String,
    lang: String,
    /// The package: id, address, type and properties of each file.
    files: HashMap<String, (String, String, String)>,
    order: Vec<String>,
    /// The id of the old kind of contents.
    ncx: Option<String>,
    /// Contents: addresses and titles.
    contents: Vec<(String, String)>,
}

#[derive(Clone, Copy, PartialEq)]
enum In {
    Other,
    Title,
    Creator,
    Language,
    /// The part of the contents file that is the contents.
    Contents,
    Label,
}

impl<'a> Sink<'a> for Lists {
    type Open = In;

    fn start(&mut self, up: In, e: &BytesStart) -> Result<In, String> {
        let get = |name| attribute(e, name).unwrap_or_default();
        let mut inside = up;
        match e.local_name().as_ref() {
            b"rootfile" if self.package.is_none() => self.package = attribute(e, "full-path"),
            b"CipherReference" => drop(self.encrypted.insert(unquote(&get("URI")))),
            b"title" if self.title.is_empty() => inside = In::Title,
            b"creator" => {
                if !self.author.is_empty() {
                    add_short(&mut self.author, ", ");
                }
                inside = In::Creator;
            }
            b"language" if self.lang.is_empty() => inside = In::Language,
            b"item" => {
                let about = (get("href"), get("media-type"), get("properties"));
                self.files.insert(get("id"), about);
            }
            b"spine" => self.ncx = attribute(e, "toc"),
            b"itemref" => self.order.push(get("idref")),
            // EPUB 2: the label comes before its address. Page numbers have
            // labels too, outside the map.
            b"navMap" => inside = In::Contents,
            b"navLabel" if up == In::Contents => {
                self.contents.push(Default::default());
                inside = In::Label;
            }
            b"content" if up == In::Contents => {
                if let Some(last) = self.contents.last_mut() {
                    last.0 = get("src");
                }
            }
            // EPUB 3.
            b"nav" if get("type").split(' ').any(|t| t == "toc") => inside = In::Contents,
            b"a" if up == In::Contents => {
                self.contents.push((get("href"), String::new()));
                inside = In::Label;
            }
            _ => {}
        }
        let files = [self.order.len(), self.files.len(), self.encrypted.len()];
        if files.iter().any(|n| *n > MAX_FILES) || self.contents.len() > MAX_PIECES {
            return Err(TOO_LARGE.into());
        }
        Ok(inside)
    }

    fn text(&mut self, o: In, text: Cow<'a, str>) -> Result<(), String> {
        match o {
            In::Title => add_short(&mut self.title, &text),
            In::Creator => add_short(&mut self.author, &text),
            In::Language => add_short(&mut self.lang, &text),
            In::Label => {
                if let Some(last) = self.contents.last_mut() {
                    add_short(&mut last.1, &text);
                }
            }
            In::Other | In::Contents => {}
        }
        Ok(())
    }
}

/// An open element of a page.
#[derive(Clone, Copy)]
struct Part {
    /// Nothing inside is read.
    skip: bool,
    kind: Kind,
    face: Face,
    /// The place in the book this element names.
    anchor: Option<usize>,
    block: bool,
    gap: bool,
    /// Its text names the chapter.
    names: bool,
}

/// One file of the text.
struct Page<'p> {
    pages: &'p mut Pages,
    path: &'p str,
    /// Titles from the contents, by the place in this file.
    titles: Option<&'p HashMap<String, String>>,
    /// The book has no contents: a heading at the start is the title.
    headings: bool,
}

impl<'a> Sink<'a> for Page<'_> {
    type Open = Part;

    fn start(&mut self, up: Part, e: &BytesStart) -> Result<Part, String> {
        let name = e.local_name();
        let mut o = Part {
            anchor: None,
            block: true,
            gap: false,
            ..up
        };
        match name.as_ref() {
            b"head" | b"script" | b"style" | b"template" | b"math" => o.skip = true,
            b"h1" | b"h2" | b"h3" | b"h4" | b"h5" | b"h6" => o.kind = Kind::Heading,
            b"blockquote" => o.kind = Kind::Quote,
            b"hr" => o.gap = true,
            b"b" | b"strong" => (o.block, o.face.bold) = (false, true),
            b"i" | b"em" | b"cite" => (o.block, o.face.italic) = (false, true),
            b"body" | b"p" | b"div" | b"br" | b"li" | b"ul" | b"ol" | b"dl" | b"dt" | b"dd"
            | b"tr" | b"table" | b"caption" | b"pre" | b"section" | b"article" | b"aside"
            | b"header" | b"footer" | b"nav" | b"figure" | b"figcaption" | b"address"
            // Text in a drawing: each piece apart.
            | b"text" => {}
            _ => o.block = false,
        }
        if o.skip {
            o.block = false;
            return Ok(o);
        }
        if o.block {
            self.pages.end(up.kind)?;
        }
        if let Some(titles) = self.titles
            && let Some(title) = attribute(e, "id").and_then(|id| titles.get(&id))
            // The first place of a file already named keeps that name.
            && (self.pages.chapters.last())
                .is_none_or(|c| c.title.is_empty() || !c.paragraphs.is_empty())
        {
            self.pages.end(up.kind)?;
            self.pages.open(title)?;
        }
        o.names |= self.headings
            && o.kind == Kind::Heading
            && (self.pages.chapters.last())
                .is_some_and(|c| c.title.is_empty() && c.paragraphs.is_empty());
        match name.as_ref() {
            b"td" | b"th" => self.pages.text(" ", o.kind, Face::default())?,
            b"a" => {
                let to = attribute(e, "href").and_then(|t| follow(self.path, &t));
                let named = |name, what| {
                    attribute(e, name).is_some_and(|t| t.split(' ').any(|t| t == what))
                };
                let told = named("type", "noteref") || named("role", "doc-noteref");
                o.face.link =
                    to.filter(|(_, place)| !place.is_empty())
                        .and_then(|(path, place)| {
                            self.pages.links.link(format!("{path}#{place}"), told)
                        });
            }
            b"img" | b"image" => {
                self.pages.end(up.kind)?;
                let to = attribute(e, "src").or_else(|| attribute(e, "href"));
                let to = to.and_then(|t| follow(self.path, &t));
                self.pages.picture(to.as_ref().map(|(path, _)| &**path))?;
            }
            _ => {}
        }
        if let Some(id) = attribute(e, "id") {
            let name = format!("{}#{id}", self.path);
            o.anchor = self.pages.links.anchor(name).filter(|_| o.block);
        }
        Ok(o)
    }

    fn end(&mut self, o: Part) -> Result<(), String> {
        if o.block {
            self.pages.end(o.kind)?;
        }
        if let Some(n) = o.anchor {
            self.pages.links.close(n, &self.pages.chapters);
        }
        if o.gap {
            self.pages.blank()?;
        }
        Ok(())
    }

    fn text(&mut self, o: Part, text: Cow<'a, str>) -> Result<(), String> {
        if o.skip {
            return Ok(());
        }
        if o.names
            && let Some(c) = self.pages.chapters.last_mut()
        {
            add_short(&mut c.title, &text);
        }
        self.pages.text(&text, o.kind, o.face)
    }
}

pub(super) fn read(bytes: &[u8], cancel: &AtomicBool) -> Result<Parsed, String> {
    let mut files = Files::open(bytes, cancel)?;
    let Some(container) = files.read("META-INF/container.xml")? else {
        // FB2 is often passed around as `book.fb2.zip`.
        let name = (files.zip.file_names().flatten())
            .find(|n| n.to_ascii_lowercase().ends_with(".fb2"))
            .map(Cow::into_owned)
            .ok_or(CANNOT)?;
        let book = files.need(&name)?;
        return fb2(&book, cancel);
    };
    let mut lists = Lists::default();
    let mut list =
        |bytes: &[u8], root| walk(&decode(bytes)?, cancel, (root, In::Other), &mut lists);
    list(&container, "container")?;
    // Also there for fonts alone, which we do not read.
    if let Some(e) = files.read("META-INF/encryption.xml")? {
        list(&e, "encryption")?;
    }
    let package = lists.package.take().ok_or(CANNOT)?;
    if lists.encrypted.contains(&package) {
        return Err(PROTECTED.into());
    }
    walk(
        &decode(&files.need(&package)?)?,
        cancel,
        ("package", In::Other),
        &mut lists,
    )?;
    let names = [&lists.title, &lists.author, &lists.lang].map(String::clone);

    // The contents: the new kind, else the old one.
    let new = (lists.files.values()).find(|f| f.2.split(' ').any(|p| p == "nav"));
    let old = lists.ncx.as_ref().and_then(|id| lists.files.get(id));
    let found = new.map(|f| ("html", f)).or(old.map(|f| ("ncx", f)));
    let found = found.and_then(|(root, f)| Some((root, follow(&package, &f.0)?.0)));
    let mut titles: HashMap<String, HashMap<String, String>> = HashMap::new();
    if let Some((root, path)) = found
        && let Some(file) = files.read(&path)?
    {
        if lists.encrypted.contains(&path) {
            return Err(PROTECTED.into());
        }
        walk(&decode(&file)?, cancel, (root, In::Other), &mut lists)?;
        for (to, title) in lists.contents.drain(..) {
            if let Some((file, place)) = follow(&path, &to)
                && !title.is_empty()
            {
                let file = titles.entry(file).or_default();
                file.entry(place).or_insert(title);
            }
        }
    }

    let mut pages = Pages::default();
    pages.links.marks = true;
    for id in &lists.order {
        let (href, kind, _) = lists.files.get(id).ok_or(CANNOT)?;
        if !matches!(&**kind, "application/xhtml+xml" | "text/html") {
            continue;
        }
        let (path, _) = follow(&package, href).ok_or(CANNOT)?;
        if lists.encrypted.contains(&path) {
            return Err(PROTECTED.into());
        }
        let file = files.need(&path)?;
        let named = titles.get(&path);
        // A file the contents do not name goes on with the chapter before it.
        match named.and_then(|t| t.get("")) {
            Some(title) => pages.open(title)?,
            None if titles.is_empty() => pages.open("")?,
            None => {}
        }
        let part = Part {
            skip: false,
            kind: Kind::Text,
            face: Face::default(),
            anchor: None,
            block: false,
            gap: false,
            names: false,
        };
        let mut page = Page {
            headings: titles.is_empty(),
            titles: named,
            path: &path,
            pages: &mut pages,
        };
        walk(&decode(&file)?, cancel, ("html", part), &mut page)?;
        // A name at the very end is not the next file's text.
        pages.links.pending.clear();
    }

    let mut pictures = vec![None; pages.names.len()];
    for (name, &n) in &pages.names {
        if !lists.encrypted.contains(name) {
            // One too large to be decoded is left out here, not carried on.
            pictures[n as usize] = (files.unpack(name)?)
                .filter(|p| p.len() <= MAX_FILE && crate::picture::is_image(p));
        }
    }
    let mut chapters = pages.chapters;
    let body = chapters.len();
    let notes = pages.links.settle(&mut chapters, body)?;
    whole(chapters, notes, names.each_ref().map(|n| &**n), pictures)
}

#[cfg(test)]
#[path = "epub_tests.rs"]
mod tests;
