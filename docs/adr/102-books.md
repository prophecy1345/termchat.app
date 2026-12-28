# ADR-102: Books, a reader inside termchat.app

Status: **accepted** 2026-12-27 (owner; the answers are at the end). Русская версия: [102-books.ru.md](102-books.ru.md). PLAN.md X0. Refines rule 9, [ADR-044](044-viewing-images.md) and the backup of [ADR-003](003-duress-password.md), uses the storage of [ADR-043](043-large-documents.md) and [ADR-070](070-android-keystore.md). The protocol and the relay do not change. The backup file gets a new format version.

## Context

The owner wants (2026-12-06) a Books section beside Contacts and Groups: reading a book where the chats are, with bookmarks, a font size and colours. Books are local and need no network.

A book from the internet or from a contact is external input. FB2 is XML; EPUB is a ZIP with XHTML inside. Both can carry what rule 9 forbids: links, styles, pictures, and in EPUB scripts too. Both let a small file take a lot of memory.

A check on 2026-12-27 corrected three points in PLAN.md:

- `quick-xml` is in `Cargo.lock`, but only at build time, through `wayland-scanner`. It is not in the app today, so it is a **new dependency**.
- The ADR-048 subset has **no headings**, on purpose: large text in a chat could pass for a system notice. There is a second reason not to turn a book into Markdown text: an asterisk in the book itself would become formatting.
- `rbook` turns on the `zlib-rs` backend of `flate2`. Cargo merges such settings, so decompression would change in the whole app, PNG included.

## Decision

### 1. Off until turned on (rule 18)

- A **Books** setting, off by default. While off there is no section, no menu item and no button on a document.
- When it is turned off and there are books, the app asks: **Erase books** or **Keep**. Kept books come back with the setting.

### 2. How a book gets in

- **Add book**: the person picks a file. In the terminal they type a path.
- A received, complete document gets **Add to Books** if its first bytes look like a supported format. That check parses nothing. The conditions are those of the View button in ADR-044: accepted contacts only, on a press only.
- Nothing is parsed without a press. No folders are scanned, no covers or descriptions are fetched.
- The original file stays where it was. The app says so: deleting it is up to the person.

### 3. Parsing: once, in the engine

A new module, `engine::books`, shared by the three apps. It takes bytes and returns simple types of its own, not Markdown text:

- a chapter: a title and paragraphs;
- a paragraph: plain, heading, quote, a line of verse or a picture;
- a span of text: plain, bold, italic.

Parsing rules:

- **A book is parsed once, when it is added.** The result is stored, the original bytes are not. Reading no longer touches foreign XML. The cost: if the parser gets better, the book has to be added again.
- All text, title and author included, goes through the same removal of control and bidi characters as messages.
- Styles, scripts, forms and unknown tags are dropped. A link keeps its text and loses its address. FB2 footnotes become the last chapter.
- The DTD is not read; external and custom entities are not expanded. Only the five standard ones and numeric ones work, plus the HTML names for EPUB.
- Parsing runs off the interface thread and can be cancelled. Progress is shown. An error or a panic gives "this book cannot be opened"; the app and the chats go on. The error text holds no part of the book.

### 4. Pictures

- A book's pictures, the cover included, stand in the text where they belong. They need no press each: adding the book was the press.
- **Each picture is decoded once, when the book is added, and stored re-encoded.** The ADR-044 decoder (PNG, JPEG, GIF, WebP, the same limits) gives pixels; the engine shrinks them to 2,048 on the longest side and writes its own JPEG or PNG of up to 2 MiB; a transparent picture too large for that goes on white, as a JPEG. Pictures for AI contacts are already prepared this way. A picture's original bytes and metadata are not stored. While reading, the app opens only files it made itself.
- On Android a foreign picture is decoded by the ADR-044 sandbox, as in the viewer. On desktop, by a worker thread, also as in the viewer.
- A GIF shows its first frame. SVG is not supported; a raster picture inside an SVG cover is shown.
- A picture that cannot be shown does not stop the book from being added: `[picture]` stands in its place. The terminal shows `[picture]` for all pictures, as it shows none in chats, but stores them when adding: from a backup they open on a phone.
- Picture addresses on the network are not fetched.
- The list of books has no covers, only title and author.

### 5. Limits

| What | Limit |
|---|---|
| File | 25 MiB, as for a document |
| Text of a book once parsed | 16 MiB |
| Pictures in a book | 1,000, no more than 64 MiB together once re-encoded |
| XML depth | 64 |
| Chapters in a book | 5,000 |
| Paragraph | 64 KiB, a longer one is split |
| Books | 200, no more than 256 MiB together |
| Bookmarks per book | 200 |
| EPUB: files in the archive | 10,000 |
| EPUB: unpacked in total | 128 MiB, counting real bytes, not the declared size |
| EPUB: one file once unpacked | 25 MiB; a longer picture becomes `[picture]` |

A book over a limit is not added at all; it is never cut short. The exception is a single picture over an ADR-044 limit: `[picture]` replaces it. The numbers are checked by measuring memory on Android before the release.

### 6. Formats and dependencies

**X1, FB2.** `quick-xml` with no extra features. MIT, `forbid(unsafe_code)` in the crate, brings only `memchr`. Not the `fb2` crate: abandoned since 2023.

Many Russian FB2 files are in windows-1251. A 128-entry table of our own covers it instead of `encoding_rs`. UTF-8 and windows-1251 are supported; anything else is refused with a clear message.

**X2, EPUB and `.fb2.zip`.** Proposed: `zip` with deflate only, over the `flate2` the engine already has through `image`, and our own reading of the contents on `quick-xml`. An EPUB gives us `container.xml`, the chapter order, the titles and the pictures. Not `rbook`: it unpacks without limits, changes the `flate2` backend for the whole app and brings the same `zip`. An EPUB with DRM does not open. Files from the archive are never written to disk, so a name cannot smuggle in a path.

Checked on 2026-12-27 for `zip` 9.10.1: it brings two more new crates, `typed-path` and `constant_time_eq`. It has `unsafe` in AES encryption, in writing archives and in unpacking to disk, none of which we use, and in reading a file's date. Both dependencies go through `cargo deny`.

### 7. Storage

- The folder `<state file>.books`. Each book is a file with a random name, cut into 64 KiB records, the last one padded to full size. The existing `seal_record` and `open_record` seal them with the state key, as for large documents. Pictures are in the same file. There is no new cryptography.
- The label of each record starts with the word `book`, then the book's random number and the record's number. Records cannot be swapped or passed off as a document.
- The list of books, reading positions, bookmarks, font size and colours sit in one sealed file in the same folder. The plain `settings.json` holds only the `books` flag, as for other features.
- The position is saved when the chapter changes, when the book closes and when the app locks.
- Books do not sync between a person's own devices. Changed by [ADR-103](103-books-on-your-devices.md).
- Erasing the account, `MOVED`, the panic button and the duress password erase this folder too.

### 8. Backup

Books, pictures, reading positions and bookmarks are in the backup.

- A backup today is one sealed piece held in memory whole. With books it can grow to 256 MiB, a lot for a phone. So a backup with books has a **new format version**: first what there is now, then the books in 64 KiB records. The same functions seal them, with that backup's key. It is written and read in parts. Version 4: the header with the length of the main part, the main part with the list of books in it, then the records of each book in that order.
- Without books the file has the old version, as now. An older app does not open a backup with books and says it is not a termchat.app backup; the guide warns about this.
- The backup screen shows the size beforehand. The Android limit on reading a backup goes from 64 to 320 MiB. The check after writing (ADR-093) compares in parts.
- **The identity comes before the books.** If a book's record is damaged or the file is cut off, the identity and contacts are restored, and the app says how many books were lost.
- On restore, books are resealed under the new state key into a temporary folder, which takes its place after the state is written. A failure midway leaves no half of a book.
- A backup's duress password erases the whole file, as now.
- A new book does not turn on the backup reminder.
- Only the main device makes backups (ADR-028). **Books added on a linked device are not in the backup**; the Books section there says so.

### 9. Reading

- A list of books, the contents, the text, bookmarks. A position is a chapter and a paragraph, so changing the font does not lose it.
- Font size on desktop and Android. In the terminal it is the terminal's own.
- Colours: ready pairs of background and text: as in the theme, paper, sepia, night. The contrast of each is checked.
- Locking the app closes the book. The Android screenshot block applies here too.
- Message search does not see books. A book is not passed to AI contacts.

### 10. Rule 9

The rule gains: "A book is parsed only on an explicit press, only by the engine, with limits, into plain text with paragraphs; its links, styles and scripts are dropped. Its pictures are decoded during that same adding by the engine's Rust decoder, with limits; only re-encoded ones are stored and shown (ADR-102)."

## Threat model

- **A hostile book** may use a bug in the parser. What stands against it: the press, the limits, Rust without `unsafe` in the XML parser, one parse per book, re-encoded pictures, fuzzing. What remains: parsing runs in the process that holds the keys. On Android the sandbox decodes the pictures; on desktop and in the terminal they are decoded in the app's process, and one book hands the decoder many foreign pictures at once. That is more than viewing one on a press.
- **Someone who copied the disk** cannot read the books without the password. They see that Books is on, how many files the folder has, their size to within 64 KiB and when they changed. The size may suggest a known book.
- **A backup** with books is clearly larger than usual, and its size shows that it holds more than an identity. The backup password protects the contents.
- **The original file** outside the app is not protected.
- **The relay and contacts** learn nothing: books make no traffic, and the sender is not told a book was added.

## Checks

- Negative tests: a cut-off file, depth, entities, a huge paragraph, a wrong encoding, control characters in the title; for EPUB a false size, a zip bomb, repeated names, a `../` path.
- Pictures: broken, huge, with metadata (none is stored), a forged sandbox answer.
- Backup: there and back with and without books; a cut or damaged book record does not stop the identity; a failure midway through a restore; the old format opens; Android memory measured at 256 MiB.
- A fuzz target for each book format and for a backup with books.
- Storage tests: swapped records, another book's record, a password change, the folder erased by every path.
- With the setting off there is no trace, in all three apps.

## Stages

Everything ships in one release. Inside it, in order, each stage with its tests:

1. **X1a.** FB2 parsing, pictures, storage. No interface.
2. **X2.** EPUB and `.fb2.zip` in the engine.
3. **X1c.** Backup with books, and restore.
4. **X1b.** The setting, the section and reading in the terminal, on desktop and Android. Docs in both languages, the threat model.

Not included: PDF, MOBI, search in a book, text to speech, quoting into a chat (I18), a book club (I19).

## The owner's answers (2026-12-27)

1. Pictures: if the book has them, so do we (section 4).
2. Books, positions and bookmarks are in the backup (section 8).
3. Only the parsed result is stored, without the original file: yes.
4. Colours as ready pairs: yes.
5. FB2 and EPUB ship in one release.

## Confirmed by the owner (2026-12-27)

Answers 1 and 2 lead to three decisions:

1. Pictures are re-encoded when a book is added: up to 2,048 pixels, with a small loss of quality. The terminal shows `[picture]` instead.
2. A backup with books gets a new format version, and older apps do not open it.
3. Books on a linked device are not in the backup, because only the main device makes one.
