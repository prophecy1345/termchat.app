---
title: "Books in termchat.app: read FB2 and EPUB where your chats are"
description: "An encrypted bookshelf inside termchat.app: how to turn Books on, add an FB2 or EPUB file, read with bookmarks and colours, and what a backup with books means for older versions."
---

# Books

Русская версия: [books.ru.md](books.ru.md).

From 0.99.0 termchat.app can keep books and show them, encrypted like your messages. Books are off by default: until you turn them on, nothing about them shows. They need no network: nothing about your books goes to the relay or to your contacts.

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
- Text with headings, quotes, verse, bold and italic. Links keep their text and lose their address; styles and scripts are dropped.
- Pictures, up to 1,000 in a book. They are stored again at up to 2,048 pixels a side, and `[picture]` stands where one cannot be shown.

The book is copied into termchat.app. **A file you picked stays where it was, unencrypted.** Delete it yourself if it should not be found.

## Read

| | Desktop | Android | Terminal |
|---|---|---|---|
| Turn pages | wheel, arrows, **PgUp/PgDn**, **Space** | scroll | arrows, **PgUp/PgDn**, **Space** |
| Another chapter | **←/→** or the buttons | **Previous**, **Next chapter** | **←/→** |
| Contents, bookmarks | **Contents**, **Bookmarks** | ⋮ → **Contents**, **Bookmarks** | **t**, **m** |
| Mark this place | **Add bookmark** | ⋮ → **Add bookmark** | **b** |
| Colours | the list over the text | ⋮ → **Colours** | **c** |
| Text size | **A−**, **A+** | ⋮ → **Larger text**, **Smaller text** | the terminal's own |

The colours are those of your theme, paper, sepia and night. A book opens where you stopped. Beside its title are the chapter and how much of the text you have read, in percent. The terminal shows `[picture]` for every picture, but keeps them: they show on a phone or computer restored from its backup.

Search does not look into books, and books are never given to an [AI contact](ai.md).

## Books and backups

- [A backup](safety.md#backup) holds your books, their pictures, your places and bookmarks. The backup form shows the size beforehand: with a full shelf it is over 200 MiB.
- **Versions before 0.99.0 do not open a backup with books**: they say it is not a termchat.app backup. Update the app on the new device first. A backup without books opens as before.
- A new book does not bring back the backup reminder. Make a new backup when the books matter to you.
- Restoring a backup with books turns Books on. If part of the books in the file is damaged, your identity and contacts are still restored, and the app says how many books were lost.
- Books are not copied between your [devices](devices.md). Only the main device makes backups, so **books on a linked device are in no backup**.

Every wipe erases the books too: `WIPE`, `MOVED`, the duress password and the panic wipe.

## What it does not hide

Someone who copies the disk cannot read the books without your password. They can see that Books is on, how many files there are, when they changed and about how large each is, and a size can hint at a well-known book. A file from someone else may also try to exploit a bug in the reader, so add books from sources you trust. Details are in the [threat model](../threat-model.md).
