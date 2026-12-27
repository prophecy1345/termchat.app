---
title: "Your friend was told you read their message. You were reading Tolstoy"
description: "termchat.app 0.99 opens FB2 and EPUB books. Why the app keeps its own copy and never opens the original again, and what War and Peace found that my tests did not."
date: 2026-12-27T22:01:19Z
lang: en
draft: true
---

termchat.app 0.99 can open books. FB2 and EPUB, in the terminal, on the desktop and on Android, with bookmarks and a night mode. Why does a messenger need that? Well, most of us read on the same phone we write on, and a list of books says a lot about a person. It may as well sit behind the same password as the chats.

Opening a book turned out to be the dangerous part.

## A book is a stranger's file

An EPUB is a ZIP archive with web pages inside. It can hold scripts, links and pictures, and some of the pictures may be there to break whatever opens them. An FB2 is one big XML file with the pictures packed in as text. Both come from the internet, or from somebody who says "read this, it's great".

So the app reads such a file once, when you press **Add book**. It takes out the text and the pictures, and drops scripts, styles and link addresses. Every picture is decoded and saved anew. What goes on the shelf is our own copy, encrypted, and the app never opens the original again. When you turn a page, you are reading what we wrote, not what the stranger wrote.

There are limits for everything too, because a very small archive can unpack into a very large one. An audit found a hole there before the release: an EPUB of a hundred kilobytes could hold one "picture" of 120 megabytes, and on Android the app would copy it around before noticing that it is too big. Now one file inside a book stops at 25.

## Meanwhile, in the chat

The same audit found my favourite bug of the year. In the terminal a book opens on top of the chat you were in. The chat under it still counted as open. So a new message came, the app saw an open chat, and if you both had read receipts on, your friend was told that you had read it.

You had not. You were on page 40 of something else.

Now an open book hides the chat, and a message waits until you come back to it.

## Then came Tolstoy

All my tests passed. But I had written the test books myself, and they were suspiciously polite. So before the release I took real ones: eight works by Tolstoy from [tolstoy.ru](https://tolstoy.ru/), in both formats, and a few files that other readers use to test themselves.

All of them opened. War and Peace, 420 chapters, takes a third of a second on my Mac. But in two of the books some pictures had turned into the word `[picture]`. They were scanned pages, saved as transparent PNGs for some reason, and our own copy came out over the limit of two megabytes. Nothing in my polite books looked like that. Such pictures now go on a white background and are saved as JPEG, and they are back.

## Try it

Books are off until you turn them on: **Settings → Features → Books**. If a contact sends you a book, press **Add to Books** under it; they are not told. No PDF and no books with DRM.

Your books go into your backup, with the bookmarks and the page you stopped at. Versions before 0.99 do not open a backup with books, so update the other device first. And the file you added stays where it was, unencrypted, so delete it yourself if that matters to you.

More in the [guide](/docs/books/). The design is in [ADR-102](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/102-books.md), and the audit in [the report](https://github.com/prophecy1345/termchat.app/blob/main/docs/security/review-2026-12-27b.md).

If a book of yours does not open or looks strange, [tell me](https://github.com/prophecy1345/termchat.app/issues) which one. I would love to hear about it from somebody other than Tolstoy.
