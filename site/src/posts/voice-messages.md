---
title: "The voice message we check by recording it again"
description: "termchat.app 0.97 has voice messages. How to open a sound file from someone else without writing a parser, and why the microphone is so quick to give up."
date: 2026-12-25T19:43:09Z
lang: en
---

A sound file from somebody else is one of the nicer ways to break into a phone. The app has to take it apart before it can play it: headers, sizes, tables, optional fields that nobody uses. Every one of those is a place where a wrong number can do damage. Google's own researchers [showed it on a Pixel 9](https://projectzero.google/2026/01/pixel-0-click-part-1.html): the way in was a bug in an audio decoder, and the owner did not have to tap anything.

termchat.app 0.97 has voice messages, so it now gets sound files from other people. I did not want to write a parser for them.

## No parser

A voice message here is a perfectly ordinary file. Save it, and any player opens it. But our recorder writes only one kind: one voice, always the same quality, the same number of bytes for every 60 milliseconds. Once you know how many pieces there are, you know every other byte of the file except the voice itself.

So the app does not try to understand what it got. It takes out the pieces of voice, writes a whole new file around them, the way it would write its own, and compares the two byte by byte. The same? Then it plays. One bit off anywhere? Then it is just a document, and you can save it like any other.

The voice still has to be decoded, and that is done by the decoder from the calls, written in Rust without the unsafe parts. Nothing is decoded until you press **Play**. No automatic play, no little picture of the sound wave either, because drawing one would mean decoding the file before you asked.

## Not like a call

I like calls in one way more: when they are over, nothing is left. A voice message is a file on somebody else's device. They can keep it, pass it on, publish it. And a voice says who you are far better than a nickname does. The app tells you this once, before you turn recording on, because it is easy to forget while you are talking.

What it does for you is stay out of the way. The recording lives in memory until you press **Send**. Locking the app wipes it. The size gives away how long you spoke, to about five seconds, and nothing about what you said: the bitrate never changes.

## The microphone gives up easily

The rule was simple: the microphone is open only while you can see that it is. Switch to another chat, minimize the window, cover it with another one, and the recording stops and waits for you.

The audit before the release found that on Windows this was not true. The library that draws our window never hears that something covers it there, so you could open a browser on top, forget, and go on recording for up to five minutes. Linux turned out to be not much better.

Now on both of them the recording stops as soon as you click into another window, even one right beside it. That is stricter than it has to be, and it will annoy somebody who reads from notes. I would rather explain an interrupted recording than one you did not know about.

The same audit found copies of a recording left in memory when sending failed. Those are wiped now, and so are the bytes of every other document you send, save or discard. The whole list is in [the report](https://github.com/prophecy1345/termchat.app/blob/main/docs/security/review-2026-12-25b.md).

## Try it

Recording is off until you turn it on: on the desktop under **Contacts and devices**, on Android under **Security**, **Record voice messages**. Listening works without it. Up to five minutes, to a contact or a group. The terminal app has no sound, so it shows how long a message is and saves it for your own player.

Before the release I tested it with made-up sound, on a Mac and an Android emulator. Update, December 26: it now also works between two real Android phones, so it is no longer marked experimental. A real microphone on Windows or Linux is still ahead. If yours sounds wrong, [tell me](https://github.com/prophecy1345/termchat.app/issues) what you recorded it on.

More in the [guide](/docs/messages/#voice-messages), and the design is in [ADR-099](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/099-voice-messages.md).
