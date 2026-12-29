---
title: "Books in termchat.app: read FB2 and EPUB where your chats are"
description: "An encrypted bookshelf inside termchat.app: how to turn Books on, add an FB2 or EPUB file, read by pages with footnotes, bookmarks and highlights, and what a backup with books means for older versions."
---

# Books

Русская версия: [books.ru.md](books.ru.md).

From 0.99.0 termchat.app can keep books and show them, encrypted like your messages. Books are off by default: until you turn them on, nothing about them shows. Reading needs no network, and your contacts learn nothing about your books. Only [sync with your own devices](#on-your-other-devices), off by default too, sends anything, end-to-end encrypted.

## Turn it on

- **Desktop:** settings, **Features**, **Books**. A **Books** row appears over your contacts.
- **Android:** ⋮ → **Settings → Features → Books**. A **Books** row appears under Notes.
- **Terminal:** **Ctrl+P**, **s**, the **features** tab, **books**. Then **Ctrl+P**, **B** opens them. There are no books in `--plain`.

If you turn it off while there are books, the app asks whether to **Keep** them for later or **Erase books**.

## Add a book

**Add book** opens the file picker; in the terminal **a** asks for the path. A book is added in the background, with its progress shown and a way to stop it, one book at a time. Locking the app stops it too: add that book again.

A book a contact sent you has **Add to Books** under the document (in the terminal pick the message and press **B**). It is there in chats with accepted contacts, not in groups, once the whole document has arrived. The sender is not told.

What fits:

- **FB2**, **`.fb2.zip`** and **EPUB** without copy protection (DRM). FB2 in UTF-8 or windows-1251. PDF and MOBI are not supported.
- A file of up to 25 MiB; up to 200 books, 256 MiB together.
- Text with headings, quotes, verse, bold and italic. Links keep their text and lose their address, except footnotes, which lead to their notes; styles and scripts are dropped.
- Pictures, up to 1,000 in a book. They are stored again at up to 2,048 pixels a side, and `[picture]` stands where one cannot be shown.

The book is copied into termchat.app. **A file you picked stays where it was, unencrypted.** Delete it yourself if it should not be found.

## Read

A book is shown by pages, as many lines as fit your screen.

| | Desktop | Android | Terminal |
|---|---|---|---|
| Next page | press the right side, **→**, **PgDn**, **Space**, the wheel | swipe to the left, press the right side | **→**, **↓**, **PgDn**, **Space** |
| Page before | press the left side, **←**, **PgUp**, the wheel | swipe to the right, press the left side | **←**, **↑**, **PgUp** |
| Another chapter | **Contents** | ⋮ → **Contents** | **[**, **]**, **t** |
| Bookmark | press the top right corner | press the top right corner | **b** |
| Bookmarks | **Bookmarks** | ⋮ → **Bookmarks** | **m** |
| Search in the book | **Search** | ⋮ → **Search** | **/** |
| Go to a page | **Go to page** | ⋮ → **Go to page** | **p** |
| Back after a jump | **Back to p. 12** | the line under the page, or ⋮ | **u** |
| Footnote | press its mark | press its mark | **f**, again for the next one |

On Android a press in the middle hides and shows the bar over the page. The screen stays on while you read, until 10 minutes pass without a turn; **Lock after** works as before. **Volume keys turn pages** in ⋮ is off until you turn it on; during a call or a voice message the keys change the volume.

**Brightness** on Android: move a finger up or down along the right edge of the page. It lasts until you close the book; then the screen is as the system has it.

- **Two numbers.** `3 of 12` are the pages of this chapter on this screen. `p. 142 of 380` are pages of 1,800 characters, the same on all your devices whatever the text size. Beside them is how much you have read, in percent.
- **A bookmark** shows as a ribbon in the corner of its page.
- **Search** looks through the whole book in any case of letters, and takes `ё` and `е` for one letter. What you look for is not kept.
- **A footnote** leads to its note at once on the desktop and Android, and the note is marked. **Back to p. 12** returns to the page you pressed it on; on Android so does the system's Back. While you read the note, your place in the book stays where it was. In the terminal the note opens over the page, and **Enter** goes to it. Footnotes work in books added from 0.101.0 on. Add an older book again, and the app offers to **Replace** the copy you have: when the text and the pictures are the same, your place, bookmarks and highlights move to the new one.
- **A book opens where you stopped.** The terminal shows `[picture]` for every picture, but keeps them: they show on a phone or computer restored from its backup.

The list of books has an **Order**: recent, title or author (**o** in the terminal). Recent means the one you opened last comes first.

## How a page looks

On the desktop **A−** and **A+** change the text size, and the rest is under **Page look**. On Android everything is in ⋮. In the terminal the font, its size and the space between lines are the terminal's own.

- **Colours:** as in your theme, paper, sepia, night (**c** in the terminal).
- **Font:** sans, serif or mono.
- **Line spacing** and **Margins:** small, normal, large (**w** changes the margins in the terminal).
- **Justified:** lines end together on the right.
- **Hyphenation** works on Android, for books that name their language, in the languages your Android knows.

Each device keeps its own look.

## Highlight and quote

Select text: a long press on Android, then drag or move the round handles; the mouse on the desktop; **v** in the terminal, which takes whole paragraphs (**↑/↓** choose, **→/←** more or less). Then:

- **A colour** highlights it, one of four. **Note** adds a note of up to 2,000 characters.
- **Copy** puts it on the ordinary clipboard, where other apps can read it.
- **Quote** asks for a chat and puts the text into its message field, with the title, the author and the chapter, after anything you were writing there. Nothing goes until you send it. Up to 2,000 characters.

A press on a highlight opens it to change or remove; **Highlights** lists them all (**h** in the terminal). A book holds up to 500.

**Find in my books**, in the menu of a message with a quote, looks for its words in the books on this device and opens the place (in the terminal pick the message and press **B**). The sender is not told whether you have the book.

## On your other devices

From 0.100.0 you can read a book on the phone and go on in the terminal. This needs a [linked device](devices.md), 0.100.0 or newer on both, and is off until you turn it on, **on each device**: open Books and choose **Sync with my devices** (in the terminal **s**). Without a linked device the switch does not show.

- **By themselves** go the list of books, the place where you stopped, the bookmarks and, from 0.101.0, the highlights with their notes. A device with an older version gets the highlights after its update; until then it also shows a book you replaced next to the new copy. The place goes when you close the book, lock the app, or stop for about ten seconds.
- **The book itself goes when you ask.** One that is only on another device is in the list with its size. **Get** (in the terminal **Enter**) brings it, **Stop** (**x**) ends that. One book at a time, and termchat.app must be open on both devices. After a break it goes on from where it was, from another device if that one has the book too.
- **An open book does not jump.** If you read it further on another device, a line says "You read on another device", and **Go there** (**g**) takes you to that place. The later place wins, not the further one.
- **Without a network** you can read and set bookmarks as always: the other devices hear of it once you are connected again.
- **Remove** asks where from. **This device only**: the book stays on the others and can be had again. **Everywhere**: it is erased from all your devices that sync, with its place, bookmarks and highlights.

Turning the sync or Books off, **Erase books** and every wipe touch only the device you do it on. The same file added on two devices makes two books: remove one of them. The look of a page and the order of the list are each device's own.

## Search and AI

Search does not look into books, and books are never given to an [AI contact](ai.md).

## Books and backups

- [A backup](safety.md#backup) holds your books, their pictures, your places, bookmarks and highlights. The backup form shows the size beforehand: with a full shelf it is over 200 MiB.
- **Versions before 0.99.0 do not open a backup with books**: they say it is not a termchat.app backup. Update the app on the new device first. A backup without books opens as before.
- A new book does not bring back the backup reminder. Make a new backup when the books matter to you.
- Restoring a backup with books turns Books on. If part of the books in the file is damaged, your identity and contacts are still restored, and the app says how many books were lost.
- Only the main device makes backups, so **books that are only on a linked device are in no backup**. With the sync on, the backup form says how many those are: **Get** them on the main device first.

Every wipe erases the books too: `WIPE`, `MOVED`, the duress password and the panic wipe.

## What it does not hide

Someone who copies the disk cannot read the books without your password. They can see that Books is on, how many files there are, when they changed and about how large each is, and a size can hint at a well-known book. A file from someone else may also try to exploit a bug in the reader, so add books from sources you trust. With the sync on, the relay sees more messages between your own devices: not what is in them, but their times may show when you read, and a large transfer shows about how large it is. Details are in the [threat model](../threat-model.md).
