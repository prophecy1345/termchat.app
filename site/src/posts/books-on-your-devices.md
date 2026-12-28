---
title: "Start a book on the phone, go on in the terminal while the build runs"
description: "termchat.app 0.100 takes your place in a book from one of your devices to another. Why the later place wins and not the further one, and what a clock 584 million years ahead has to do with it."
date: 2026-12-28T14:00:37Z
lang: en
draft: true
---

I read on the phone. Then I sit down at the computer, start something long in the terminal, and wait. The book is on the phone, the phone is in the other room, and the messenger with a bookshelf in it is open right in front of me. So why am I looking at a progress bar?

From 0.100 termchat.app takes the book along. Your list of books, the place where you stopped and your bookmarks go between your own devices by themselves. Open the book in the terminal, and it is where the phone left it.

## The book itself waits for a button

A shelf can hold 256 megabytes. You do not want that arriving over mobile data because you linked a laptop. So a book that is only on another device shows up in the list with its size and a **Get** button, and comes when you press it. Over our public relay a book of 12 megabytes took 30 seconds in my test, without Tor. If the connection breaks, it goes on from where it was.

It all travels like your messages do, end-to-end encrypted. The relay sees that your devices are talking and roughly how much, not what you read.

## Later, not further

What happens if the phone says chapter 12 and the terminal says chapter 3? The easy answer is to take the further one. But I go back to earlier chapters all the time, usually to find out who this Prince Vasili is again. So the later place wins, even when it is closer to the start.

And an open book never jumps under your eyes. If you read on elsewhere, a line says "You read on another device", and **Go there** takes you to that place. Or you ignore it.

## The clock from the far future

"Later" needs a clock, and clocks are wrong. So a change takes the time, or the last version it has seen plus one, whichever is larger. A device whose clock is behind still gets its turn.

Then an audit asked a nasty question. What if a broken device says that its bookmark was made 584 million years from now? That is the largest number that fits. Nothing can ever be later than that, so your place in that book would be stuck for good.

The audit suggested a fixed limit, and it looked fine until I tried to count. Take a version exactly at the limit, add one, and your own next bookmark is over it. Your other devices would refuse it. The cure had the same disease. So now the limit moves with the clock: ten years ahead of today, and that is it.

The other findings were mostly about trains and tunnels: set a bookmark without a network, remove the book from the phone, restart the app. That bookmark would have vanished. It never got that far: all of it was fixed before the release, and now it arrives.

## Try it

You need a [linked device](/docs/devices/) and 0.100 on both. Open Books and turn on **Sync with my devices** on each of them. It is off until you do, and without a linked device you will not even see the switch. For a book to come over, termchat.app must be open on both.

Two small things came along. Books now show how much you have read, in percent. And **Lock after** has **Never** in the terminal and on the desktop, for those who lock the computer itself.

More in the [guide](/docs/books/). The design is in [ADR-103](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/103-books-on-your-devices.md), and all nine findings are in [the report](https://github.com/prophecy1345/termchat.app/blob/main/docs/security/review-2026-12-28.md).

The build, by the way, has finished. I have not noticed.
