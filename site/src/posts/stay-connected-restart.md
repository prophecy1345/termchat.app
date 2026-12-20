---
title: "An update should not undo stay connected"
description: "termchat.app 0.87: with stay connected on, an unlocked Android app reopens after an update, a reboot or a killed process without asking for the password. What makes it work, and what it costs."
date: 2026-12-20T10:55:00Z
lang: en
---

On Android, termchat.app has a setting called **Stay connected in the background**. The app keeps its connection to the relay while it is closed, messages arrive, and time in the background no longer counts towards the idle lock. Whoever turns it on has decided that the phone's own lock is enough.

Then the app updated, and it asked for the password. So did a reboot, and so did Android closing the app to free memory. The unlocked state lived only in the process's memory, and any restart threw it away. A person who had turned the lock off still kept meeting a lock screen.

In 0.87 that stops. With stay connected on and the app unlocked, a restart opens it where it was.

## What is kept, and where

The state file on the phone is encrypted with a random data key. Normally the password opens one of two slots, the slot gives the data key, and the data key opens the state. While the app is open, the engine keeps the unlocked data key in memory, so it can save without running Argon2 again.

For a restart the app now keeps exactly that, and nothing more: the data key and which of the two slots is the real one, 33 bytes. Everything else comes back from where it already lives: the header and the older keys from the state file, the slots from the state file or from the phone-bound wrapper of [ADR-070](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/070-android-keystore.md). If the 33 bytes do not open the state, the app deletes them and asks for the password, as before.

The 33 bytes never touch the disk in the clear. They are encrypted with AES-256-GCM under a separate Android Keystore key, `termchat-resume`, in StrongBox where the phone has one. On Android 9 and later this key is created so that it works only while the phone itself is unlocked. A phone that restarted and was not unlocked yet cannot decrypt the file, and a copy of the app's files is useless on another device.

## A lock always locks

The file exists only while the account is open in stay connected. It goes, together with its Keystore key, when you:

- press **Lock**, or the idle lock fires while the app is on screen;
- turn **Stay connected** off;
- run a wipe: the duress password, the panic wipe, **Wipe everything from this phone**;
- or anything about it fails.

After a lock the next start asks for the password, whatever the setting says. Without stay connected nothing changed at all: the app never reads the file and deletes one if it finds it.

## What it costs

This is the step [ADR-070](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/070-android-keystore.md) refused on purpose, now taken on purpose, only for people who chose stay connected. The setting text says it, and so does the [threat model](/threat-model/):

- Whoever holds your unlocked phone after a reboot opens termchat.app too. Before 0.87 the password still stood in the way.
- The duress password is not asked at such a start, so it cannot be used then. It works again at the next real lock screen.
- Root, an exploit or malware running as the app can use the Keystore key and open the state without the password while the file exists. Under ADR-070 alone they still had to guess the password.

If any of that matters to you, leave stay connected off. Then the app is exactly as it was.

The decision is [ADR-083](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/083-stay-connected-resume.md). The setting is in **Settings → Notifications**, see the [Android guide](/docs/android/).

## Also in 0.87

- A changed [status](/docs/messages/#your-status) reaches contacts after 10 to 60 seconds instead of up to ten minutes.
- Android: a new message field, with the buttons inside the frame, up to four lines. Enter in a list item starts the next one.
- Desktop: lists in messages line up. A wrapped item starts under its own text, and numbers are right-aligned.
