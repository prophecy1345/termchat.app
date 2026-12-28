---
title: "I only wanted to open a book. Now it has footnotes"
description: "termchat.app 0.101 reads books by pages, with footnotes, search, highlights and notes. How a small viewer grew into a proper reader, and what we left out on purpose."
date: 2026-12-28T21:38:13Z
lang: en
draft: true
---

The plan was modest. Someone sends you a book, you open it right there in the messenger, you read. Text on the screen, a bookmark, a night mode. What else does a person need?

That was 0.99, and it worked. Then I started reading in it.

## One very long scroll

A chapter was one long column of text, and you scrolled it. For the first evening it was fine. On the second I lost my line for the tenth time, went for the page I had been on, and remembered that there are no pages.

Then I met a footnote. Well, I met a small number that did nothing. The note itself was at the very end of the book, in a chapter of its own, and there was no way to get there and back except by scrolling through everything in between. In one of my books there are 278 of them.

So the goal changed. A viewer was not enough any more. I wanted a reader I would not leave for another one.

## What a reader has to do

I looked at Apple Books and KOReader and wrote down what I miss when it is not there. The list was shorter than I expected, and all of it is in 0.101:

- pages you turn with a swipe or a press on the side, and with the volume keys if you like;
- a bookmark in the top right corner, where your thumb looks for it anyway;
- footnotes that open over the page;
- search, a jump to a page, and a way back after it;
- highlights in four colours, with your own notes;
- the font, the line spacing, the margins.

Pages gave me something to think about. A phone and a wide monitor cut the same chapter differently, so "page 142" means nothing on the other device. Now there are two numbers. One counts the real pages of the chapter on your screen. The other counts the book in pages of 1,800 characters, and it is the same on the phone, on the desktop and in the terminal.

Yes, in the terminal too. Footnotes open there with **f**.

## What it does not do

There is no shop. No streaks, no "you have read 14 minutes today", no goals for the year. Nobody sees what you are reading, and nobody suggests what to read next. The page does not curl when you turn it; it just turns.

There is no online dictionary either. The word you looked up would leave your device, and I would rather it stayed.

And since this is a messenger after all, one thing fits here better than anywhere else: select a passage, press **Quote**, and it lands in the message field of the chat you choose, with the title and the author. You still press send yourself. If your friend has the same book in termchat.app, **Find in my books** opens it at that passage.

## The note that vanished

Two audits went through all this before the release, and one of them found the kind of bug I am most afraid of. On the desktop you could highlight a sentence, write a note, then select the same sentence again and pick another colour. The colour changed. The note was gone, and it was gone on your other devices as well, because they sync.

It is fixed, along with everything else they found. If you write something in the margins, it stays there.

## Try it

Books are off until you turn them on: **Settings → Features → Books**. If you had books before 0.101, add them again to get the footnotes. The app offers to replace the old copy and moves your place and bookmarks to the new one.

More in the [guide](/docs/books/). The design is in [ADR-104](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/104-reading-by-pages.md), and the audits in [the report](https://github.com/prophecy1345/termchat.app/blob/main/docs/security/review-2026-12-28c.md).

What do you miss when you read in it? [Tell me](https://github.com/prophecy1345/termchat.app/issues). Just not the page curl, please.
