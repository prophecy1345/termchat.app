# ADR-103: Books on your own devices

Status: **accepted** 2026-12-28 (owner; the answers are at the end). Русская версия: [103-books-on-your-devices.ru.md](103-books-on-your-devices.ru.md). PLAN.md X3. Changes [ADR-102](102-books.md) section 7 ("Books do not sync"), builds on [ADR-028](028-second-device.md), [ADR-043](043-large-documents.md) and [ADR-046](046-notes-to-self.md). New `Body` kinds; the relay does not change.

## Context

The owner, 2026-12-28: I read on the phone; while something runs in the terminal I go on reading there, set a bookmark, and return to the phone. Today each device has a shelf of its own, and a book, its place and its bookmarks stay where they are.

What the code gives us:

- The original file is not kept (ADR-102 section 3). Only the parsed book can be sent: up to 16 MiB of text and 64 MiB of pictures.
- A book has a random id. The same file added on two devices makes two books.
- A place is a chapter and a paragraph. It is exact only in the same parsed copy, so the copy has to travel, not the file.

## Decision

### 1. A switch of its own, off by default

- **Sync with my devices**, in the Books section, shown only when there is a linked device. ADR-102 promises that books make no traffic; an update does not change that for anyone who did not ask.
- It works between devices that both have it on. A device with Books or the switch off gets nothing and shows nothing.
- Only between devices of the main identity. A `Book…` body from anyone who is not on our own device list is dropped.

### 2. What goes by itself, and what on a press

- **By itself:** the list (title, author, size), places, bookmarks, removals.
- **On a press:** the book. A book that is only on another device is in the list with **Get** and its size. After that it is here and opens without a network.

So a shelf of 256 MiB does not go over mobile data without a word, and nothing foreign is parsed on the second device.

### 3. The place

- **The later one wins**, not the further one: going back to an earlier chapter is a move too.
- Each change has a version: the larger of the clock in milliseconds and the last version seen plus one, then the device key when two are equal. All devices end with the same place, also after changes made apart and with a wrong clock. A version more than ten years ahead is refused, or a broken device could leave no later one for the others.
- It goes out when the book closes, the app locks or leaves the screen, and 10 seconds after the reader stops moving; at most once in 30 seconds while reading, only the last place.
- A closed book opens at the newest place. **An open book never jumps:** a line says "You read on another device" with **Go there**.

### 4. Bookmarks

- Each bookmark has its own version, by the same rule. A removed one leaves a mark without its words, or another device would bring it back.
- Bookmarks set apart on two devices are all kept. The limit of 200 a book stops only adding by hand. A device takes at most 800 for a book (four devices of 200).
- At most 400 marks of removed bookmarks for a book; the oldest go first.

### 5. Removing a book

- **Remove from this device:** the file goes, the book stays in the list with **Get** while another device has it.
- **Remove everywhere:** goes to all devices, with a confirmation that says so. At most 400 marks of removed books are kept.
- Turning Books off with **Erase books**, a wipe and the duress password erase **this device only** and remove nothing on the others. Turning Books or the switch off tells them only that this device no longer syncs.

### 6. On the wire

Appended to `Body`, `Understands` level 32, over Olm straight to each of our devices, as `Note`:

```rust
Body::BookSync  { on: bool, again: bool }  // this device's switch; `again`: send me everything
Body::BookList  { books: Vec<BookEntry> }  // here with its place, not here, or removed everywhere
Body::BookPlace { id, place }              // chapter, paragraph, version
Body::BookMarks { marks: Vec<BookMark> }   // of any books; in parts that fit the 16 KiB bucket
Body::BookWant  { id, transfer, next: u16 } // send it from part `next` on; transfer: 16 random bytes
Body::BookStart { transfer, size: u32, list: u32 } // the answer: bytes in all, the last `list` are the contents
Body::BookPart  { transfer, index: u16, data }
Body::BookAck   { transfer, next: u16 }
Body::BookStop  { transfer }
```

- Every state message can come twice or late: the version decides, so there is no order to keep.
- A device that was just linked or just turned the switch on sends `again`, and the others send their whole list. It asks once a day as well: so what was lost on the way or while it was away longer than the relay keeps messages (14 days) comes too.
- What changes while the relay is out of reach is not queued: that device is marked, and gets the whole list once the relay is back, also after a lock or a restart. That goes for a place and bookmarks in a book removed from this device meanwhile, too, and for the switch itself, on or off. The relay that counts is the one the other device reads from.
- State is taken only from a device that said it syncs. A device that was removed stops syncing by itself; its own books stay.
- The book goes as in ADR-043: parts of 64,000 bytes, a window, acknowledgements, resume after a restart. Both apps must run for it to move. One transfer at a time.
- The device that gets the book drives: parts that are here are on its disk, and it asks from the first missing one after a restart, after 30 seconds without a part, then after twice as long each time, up to an hour. The device that has the book keeps nothing about it on the disk. When several have it, the one heard last is asked first, and the next one when nothing comes, when it says it cannot, or when it has the book no more (amended 2026-12-28; no new messages).
- By the relay's present limits 3 MiB would take some seconds and 80 MiB a few minutes. Measured 2026-12-28 through relay.termchat.app, both devices on one computer, without Tor: 3.1 MiB in 11 s, 12.4 MiB in 30 s; by that speed 80 MiB is a little over 3 minutes.

### 7. Taking a book in

Our own device is not trusted blindly: it may be stolen or broken.

- A part is taken only for a transfer we asked for, from the device we asked, in order.
- All limits of ADR-102 section 5 are checked again, on real bytes. Text is cleaned again. A picture must be a PNG or JPEG of up to 2,048 pixels and 2 MiB; the ADR-044 decoder shows it, with its limits.
- The book is sealed with this device's key into a temporary file and joins the shelf when it is whole. It keeps its id.
- Over the limit of 200 books or 256 MiB, **Get** says so and asks for nothing.

### 8. Backup

- A backup holds the books that are on the main device, now also those it got from others. The backup screen says how many books are only on other devices and so not in it.
- After a restore linked devices are gone (ADR-087), so entries without a file leave the list. Once a device is linked again, versions decide: a place from the old backup does not win over a newer one.

## Threat model

- **The relay** sees more messages between our own queues. It cannot tell them from notes or copies by their contents, but **the times may show when you read**, and a large transfer shows that something big moves and its rough size.
- **A stolen, unlocked device** can remove books everywhere and change places until it is unlinked. It can already do as much to notes.
- **A removed device** keeps the books it has and gets nothing more.
- **Contacts** learn nothing.

## Not included

- Joining two copies of one file added on two devices: they stay two books, and one can be removed.
- Text size and colours: screens differ.
- Getting books over Nearby or LoRa; getting all books by themselves.

## Checks

- Three engines: a place and bookmarks changed apart, crossed, twice, out of order, with a clock a year ahead: all end the same.
- A device linked later; the switch turned on later; 14 days away; an older version on one device.
- `Book…` from a contact, from a removed device, a part nobody asked for, a wrong size, a hostile picture.
- Each limit at the limit and one past it. A failed save changes nothing. **Erase books** and a wipe remove nothing on the others.
- The same backup restored twice. Fuzzing of the new bodies and of a received book.
- By hand: phone, terminal, phone, as in the owner's story.

## Stages

1. **X3a.** Bodies, versions and merging in `proto` and the engine.
2. **X3b.** The transfer of a book.
3. **X3c.** Terminal, desktop, Android; docs in both languages, the threat model.

One release.

## The owner's answers (2026-12-28)

1. The list, places and bookmarks go by themselves, the book on **Get**: yes.
2. The switch is off by default: yes.
3. Two ways to remove, from this device and everywhere: yes.
4. The later place wins, and an open book does not jump: yes.
