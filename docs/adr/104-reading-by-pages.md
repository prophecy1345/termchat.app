# ADR-104: Reading by pages, footnotes, highlights

Status: **accepted** 2026-12-28 (owner; the answers are at the end). Русская версия: [104-reading-by-pages.ru.md](104-reading-by-pages.ru.md). PLAN.md X4 and I18. Changes [ADR-102](102-books.md) sections 3 and 9 and rule 9 (links inside a book), extends [ADR-103](103-books-on-your-devices.md). One new `Body` kind; the relay does not change.

## Context

The owner, 2026-12-28: show pages; turn them with a swipe and with a press on the sides; set a bookmark in the top right corner and see it there; support footnotes and make them stand out. Then look at other readers for what is missing. All of it goes into one release.

What the code gives us:

- A chapter is one long scroll. The header shows the chapter and a percent.
- A place is a chapter and a paragraph (ADR-103), the same on all devices.
- A link in a book keeps its text and loses its address (ADR-102). FB2 notes are the last chapter; nothing leads to them from the text.
- The original file is not kept, so a book that is already here cannot learn where its footnotes lead.

Other readers, checked 2026-12-28. Apple Books: a press on the right margin or a swipe from right to left goes forward, a ribbon sets the bookmark, there is a slider, search, a way back after a jump, line spacing, margins, highlights and notes. KOReader: a press in the top right corner sets the bookmark, and an icon shows there; page numbers can be made independent of the font.

## Decision

### 1. Pages instead of scrolling

- A chapter is cut into pages that fit the screen. Scrolling goes away; there is no setting for it.
- A line is never cut in half. A picture larger than a page is made to fit it. A new chapter starts on a new page.
- A change of size, font or window lays the chapter out again and keeps the first words of the page in view.
- **Two numbers.** In the chapter: `3 of 12`, real pages of this screen. In the book: `p. 142 of 380`, where a page is 1,800 characters of text. The second does not depend on the screen or the font, so it is the same on the phone and in the terminal. One turn on a phone may leave it as it is, one on a large window may add two. A screen has the number of its last character, so the book ends on its last page.
- `9 pages left in chapter` is shown as well. The percent stays.
- Characters are counted by the engine, when a book is added; for one that is already here, once, when it is opened.

### 2. Turning

| | Forward | Back | Menu |
|---|---|---|---|
| Android | swipe from right to left, press the right side | swipe from left to right, press the left side | press the middle |
| Desktop | press the right side, →, PgDn, Space, wheel | press the left side, ←, PgUp, wheel | always shown |
| Terminal | →, PgDn, Space, ↓ | ←, PgUp, ↑ | always shown |

- The sides are 30% of the width each. Past the last page of a chapter comes the next chapter. In the terminal, chapters move from ←/→ to `[` and `]`.
- On Android the middle hides and shows the bars, so the text can have the whole screen.
- A screen reader gets **Next page** and **Previous page** as actions, without a swipe.
- **Volume keys** turn pages on Android if the person turns that on. Off by default, and never during a call or a voice message.
- **The screen stays on** while a book is open on Android, until 10 minutes pass without a turn. **Lock after** works as before.

### 3. A bookmark in the corner

- A press in the top right corner sets or removes the bookmark. It wins over the right side. The corner is 56 dp on Android.
- A page with a bookmark shows our own pixel ribbon there. In the terminal `b` sets it, and the ribbon is in the same corner.
- A bookmark is still a paragraph, so it stays right on any screen. It belongs to the page where that paragraph begins; if none begins on the page, to the paragraph that fills it.

### 4. Footnotes

- While a book is parsed, a link that is a footnote becomes a number: which note of this book. Nothing else of the link is kept.
- What counts as a footnote: in FB2, `type="note"` or an address in the notes; in EPUB, `epub:type="noteref"` or `role="doc-noteref"`, and in older books a link inside the book whose text is a number or a sign such as `*`.
- The address must be in the same book. **Links out of the book are dropped, as now**; other links inside it stay plain text.
- A footnote stands out: raised, in the accent colour of the page's palette. The contrast of each palette is checked. In the terminal it is coloured and underlined.
- A press opens the note over the page, with formatting and scrolling. **Go to note** leads to the notes chapter, **Back** returns. In the terminal `f` opens the first note of the page, `f` again the next one.
- A link inside a note does nothing.
- Limits: 20,000 notes in a book, 64 KiB shown of one note. A number that leads nowhere stays plain text.

**Books that are already here have no footnotes** until they are added again. If a book with the same title and author is here, the app offers **Replace**: when the words and the pictures of both copies are the same, the place, bookmarks and highlights move to the new one and the old one goes; with the sync on, on all devices. When they differ, both stay, and the app says so.

### 5. Finding one's way

- **Search** in the open book: whole text, without regard to case, `ё` equal to `е`. The engine does it off the interface thread, with a stop. Up to 500 results with the words around them. The query is not saved.
- **Go to page:** a slider and a number, by the pages of the book.
- **Back** after a jump by the contents, a bookmark, search, the slider or a note: the last 20 places, in memory only.

### 6. Selected text

- Select within a chapter: long press on Android, the mouse on desktop. In the terminal `v` selects by paragraphs.
- **Copy** puts the text on the ordinary clipboard. It is a book, not a secret, so it is not cleared after 30 seconds.
- **Highlight** in one of four colours, with a **note** of up to 2,000 characters if wanted. A list of highlights stands beside the bookmarks.
- **Quote** (I18): choose a contact or a group; the text goes into the message field as a quote with the title, the author and the chapter. Nothing is sent until the person presses Send. Up to 2,000 characters.
- **Find in my books** in the menu of a message with a quote, only when Books is on. The engine looks for the quoted words in the books on this device and opens the place. The sender does not learn whether the book is here.

The quote is plain Markdown of ADR-048. No book id goes to contacts: copies have different random ids, and the words find the place in another edition too.

Limits: 500 highlights in a book, 2 MiB of highlights and notes in all books together.

### 7. Highlights on one's own devices

With **Sync with my devices** on they go like bookmarks: each with its own version, a removed one leaves a mark without its text, the later one wins. Appended to `Body`, `Understands` level 33:

```rust
Body::BookHighlights { highlights: Vec<BookHighlight> }
// book, chapter, from and to (paragraph and character), version;
// colour, note: absent when it was removed
```

- Accepted from our own devices only, as all `Book…` bodies. Limits are checked on receipt.
- The text of a highlight is not sent: the other device has the book, or gets it later.
- A device with an older version is sent none, and gets all of them after its update.
- They are in the backup, with the bookmarks.

### 8. How a page looks

- **Line spacing** and **margins**: three steps each. **Justified** or left-aligned.
- **Font:** on Android sans, serif and mono, all from the system. On desktop sans and mono that are already in the app, and one serif font added to it, under the OFL, with Latin and Cyrillic.
- **Hyphenation** on Android, by the system, in the language the book names. Not on desktop and in the terminal: that needs a dictionary for each language and a new dependency.
- In the terminal the font and the spacing are the terminal's own; margins work.
- These settings stay on the device, as the size and colours do.

### 9. The list of books

Recently opened first, or by title, or by author. When a book was opened is kept in the sealed list and does not go to other devices.

### 10. Storage

- A span of text gets an optional note number; the contents of a book get the list of notes, the count of characters in each chapter and the language. The file format stays the same: an older version skips what it does not know, and shows such a book without footnotes.
- A book received from our own device is checked as in ADR-103 section 7; every note must lead inside the book.
- No new cryptography.

### 11. Rule 9

"links, styles and scripts are dropped" becomes: "links out of the book, styles and scripts are dropped; of links inside it only footnotes are kept, as a number of a note in the same book (ADR-104)".

## Threat model

- **A hostile book** gets one more thing to lie about: where a note leads. The number is checked when the book is parsed, received and opened. It cannot lead out of the book, open a file or make a request.
- **The relay** sees a few more messages between our own queues when highlights are made, as with bookmarks.
- **A stolen, unlocked device** shows notes on books and can change them on the others until it is unlinked.
- **The clipboard** is open to other apps; **Copy** is a press.
- **A screen that stays on** can be read by someone nearby for up to 10 minutes longer. The lock timer is not touched.
- **Contacts** see what is quoted, title included.

## Not included

- Dictionaries and translation over the network: the text would leave the device.
- Reading aloud and reading statistics.
- Search across all books at once, export of highlights, a page-turn animation.

## Checks

- A book of one long paragraph, of pictures only, an empty chapter; the smallest and the largest size; turning the phone.
- Every word of a chapter is on exactly one page, at several sizes.
- The page number of the book is the same in all three apps.
- FB2 and EPUB notes: a note that is missing, twice, in a circle, 20,000 and 20,001, an address out of the book. Fuzzing of both parsers and of a received book.
- Highlights changed apart, crossed, twice, out of order on three engines; an older version on one device; the same backup restored twice.
- Replace: the same text, another text, other pictures, with the sync on.
- By hand on a phone: swipe, sides, corner and footnote next to one another, TalkBack, animations off.

## Stages

1. **X4a.** Engine: footnotes, characters, search, Replace.
2. **X4b.** Pages, turning, the corner, footnotes, search, going to a page, Back: Android, desktop, terminal.
3. **X4c.** Highlights and notes with the sync, Quote and Find in my books.
4. **X4d.** The look, volume keys, the order of the list; docs in both languages, the threat model, the site.

One release, 0.101.0.

## The owner's answers (2026-12-28)

1. Highlights and notes go between one's own devices with the same switch: yes.
2. A quote is plain text with the title and chapter, the place is found by the words, no new message kind for contacts: yes.
3. One serif font is added to the desktop app: yes.
4. A page of the book is 1,800 characters: yes.

## Amendment 1: Replace on several devices

Status: **accepted** 2026-12-28 (owner). Found by an audit of the code before its release.

**The problem.** The device that replaces a book moves the bookmarks it knows and tells the others that the old copy is gone. A bookmark set on another device that it has not heard of goes with the old copy, without a word.

**Decision.** Another `Body` kind, between one's own devices only, at the same `Understands` level 33:

```rust
Body::BookReplaced { old: BookId, new: BookId }
```

- It is sent instead of "gone", after the new copy with its place and marks.
- A device that hears it moves its own place, bookmarks and highlights of the old copy to the new one, the removed ones too, each with the version it has: the later one wins, as always. Then the old copy goes, and the device tells the others what it added.
- Each device remembers which copy took over, in the list of removed books (400). A place or a bookmark that comes late for the old copy goes to the new one.
- If the new copy is not known yet, nothing is removed. The message comes again with the daily exchange.
- Accepted as all `Book…` bodies: from our own confirmed devices that sync. Equal ids are ignored, and so is a copy that was itself replaced by this one: no circles.

**Limits.** A device with an older version is told "gone", as now: what it had not sent is lost (changed by amendment 2). If two devices replace the same copy at once, both new copies stay.

**Not chosen.** Matching by title and author on the other device: marks could go to another edition. Keeping the old copy until every device has answered: one that is off for good would keep it forever.

## Amendment 2: Replace, and a device with an older version

Status: **accepted** 2026-12-28 (owner). Found by an audit of the code before its release; amends amendment 1.

**The problem.** A device with an older version is told "gone". It passes that on to the others in its own daily list. A third device, with the new version, may hear "gone" from it before it hears `BookReplaced`: its own bookmarks and highlights of the old copy that nobody has heard of yet are then lost. Amendment 1 promised this loss only for the older version.

**Decision.** A device with an older version is not told that the old copy is gone.

- It gets the new copy in the list, with the place and the marks, as now. The old copy stays there too, until that device is updated.
- Once it says level 33, it gets `BookReplaced` with everything else at once, moves its own marks and removes the old copy.
- What it says of the old copy meanwhile goes to the new one, as amendment 1 has it.
- A book removed by the person is "gone" for every version, as before. Only a replacement is kept from older versions, and only until the new copy is removed too.

**Cost.** Two copies in the list of a device that is not updated. Nothing on the wire changes.

**Not chosen.** Keeping the marks of a removed book for a late `BookReplaced`: what a person removed must go. Refusing **Replace** until all devices are updated: one that is off for good would block it forever.

## Amendment 3: A footnote leads to its note at once; brightness

Status: **accepted** 2026-12-29 (owner's request). Changes section 4.

- On Android and the desktop a press on a footnote goes to its note, without a window over the page. The first paragraph of the note is pointed out. A note already in view is only pointed out: the page and the way back stay.
- **Back to p. N** stays while the note is being read, also after turning pages. On Android the system's Back does the same instead of closing the book. Leafing back to the footnote ends it.
- While the note is being read, the place kept, here and on other devices, is the page of the footnote. A footnote inside a note leads on, and the place kept is still the first one.
- The note is no longer being read once the person turns the page into another chapter, or, when the note is in the chapter of the place kept, past the end of the note. From then on the place kept is the page in view; the way back is still in the list.
- The terminal stays as it was: `f` walks over the footnotes of a page, Enter goes to the note.
- On Android a finger moved up or down along the right edge (40 dp) changes the brightness of the app's window. It needs no permission, is not saved, and ends when the book closes.
