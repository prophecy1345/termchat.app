---
title: "Twenty findings: an AI security review of termchat.app"
description: "An AI security review read all of termchat.app 0.87.3, unit by unit, and came back with 23 findings. Seventeen are fixed in 0.87.4, two were wrong, and one needs a protocol change, coming in 0.88. What it found, how it worked, and what a second reviewer, Codex, added: 8 more, all fixed."
date: 2026-12-21T09:32:00Z
lang: en
---

Before 1.0, termchat.app gets an independent audit. Until then the code gets reviewed in other ways, and this week it got the biggest review so far: an AI security review that read the whole repository, piece by piece, and asked one question of every piece. What can someone who should not be able to do this, do here?

It came back with 23 findings. Some were the same bug seen from two sides, so there are 20 distinct ones. Seventeen are fixed in 0.87.4. Two turned out to be wrong. One needs a change to the protocol and comes in 0.88. The full report is [review-2026-12-21](https://github.com/prophecy1345/termchat.app/blob/main/docs/security/review-2026-12-21.md). This post is the longer story.

## How it ran

The review was Claude Opus 5.5 with a security-audit skill. The skill cuts the repository into units: 46 of them, 236 files. A unit is a group of files that belong together, such as the relay's storage, Android's push code, or group rosters. Each unit is read against the [threat model](/threat-model/), which lists who we defend against and what we do not promise. Every unit got two passes.

Then a second check. For every finding of the first pass, a separate run went back to the code without the first run's reasoning and tried to prove the finding wrong. Of 16 first-pass findings, 13 held, one was a weakness without a complete attack, and two fell (more on those below). The 7 findings of the second pass were each checked by hand while they were fixed, and most now have a regression test.

## A device you removed could come back

This was the one marked high.

You can link up to four devices to one identity ([ADR-028](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/028-second-device.md)). When you remove one, it leaves your signed device list. But it kept its session with your other devices, and the code that handles `DeviceLinked`, the message a new device sends when you confirm it, would take that message again from a device that had already been linked once. So a removed device, say a lost phone in someone else's hands, could say "I'm linked" and be back.

Two more findings sat next to it. A brand-new device took your contacts, with their "verified" marks, from the primary before you had compared fingerprints. And `OwnGroupJoin`, the message that tells your other devices to join a group with you, was accepted from any device that had ever been yours.

All three now need the same thing: a sender that is in your current device list and that you have confirmed. `DeviceLinked` is taken once, only while a link is waiting.

## The replay guard that strangers could empty

A first message to a new contact is a pre-key message. Its keys are public, so the same bytes could be sent again, and the app keeps a list of the sessions it has already seen to refuse a replay. That list has a size limit, and when it was full it dropped its oldest entry, whoever that entry belonged to.

Anyone with your public invite can send pre-key messages. Enough of them, from throwaway keys, pushed your real contacts' entries out of the list. Then an old message from a contact could be replayed and would build its session again.

Now a full list drops a stranger's oldest entry first. A contact's entry goes only when there is no stranger left to drop.

## A group admin could speak as someone else in another group

This one is not fixed yet, and it is the most interesting.

In a group, the admin signs a roster: who is in the group, with each member's two keys. Ed25519 is who you are, Curve25519 is the key messages are encrypted to. Nothing in a roster entry proves that the member agreed to that Curve25519 key. The admin's word is all there is.

The app keeps one Curve25519 key per person, for all groups, and the first key it hears wins. So: Mallory makes a group and invites you. Her roster lists Bob's identity with a Curve25519 key that Mallory holds. You have not met Bob's key before, so your app stores Mallory's. Later you are in another group with Bob. In that group, what Mallory sends looks like Bob to you. She can send a group key as Bob and then post as Bob. If Bob is the admin there, she can act as the admin. Bob's real messages to you do not decrypt. Safety numbers do not show it, because they are built from the Ed25519 key only.

It needs a few things to line up: you accept Mallory's invite before you meet Bob's key anywhere else, and Mallory can write into the other group. If Bob is your direct contact, you are safe, because a contact's signed identity always wins over a roster.

Devices had the same gap once, and [ADR-030](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/030-keys-by-someones-word.md) closed it: every device signs its own key. Roster members never got that. [ADR-084](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/084-roster-members-prove-their-key.md) proposes the same for them. Each roster entry carries the member's own signature over their Curve25519 key. Every client already makes that signature for invites, so there is no new cryptography. A member without a valid signature is shown as "waiting for key", never trusted. It is a wire change, so it comes in 0.88.

## The monitoring hook

`termchat hook` takes alerts from your monitoring over HTTP and passes them on to you as messages ([alerts from your monitoring](/docs/scripts/#alerts-from-your-monitoring)). Two findings here.

It had 16 connection slots for everyone, taken before a sender showed its token. Sixteen idle connections from anywhere that could reach the port, and no alert got through. Now one address holds at most four.

Routes, the names an alert uses to say whom to tell, were checked against your verified contacts once at start, and then every alert went out by name. A nickname is chosen by its owner. A stranger who picked the same name could end up receiving your alerts. Now a route is pinned to the fingerprint it was checked with.

## Small things that a wipe or a log should not leave

Several findings were about what remains after you think something is gone.

- **Wipe left push registrations.** On Android the app registers one push instance per contact, per incognito identity and per group. A wipe unregistered only the default one, so after a duress or panic wipe a contact's message could still wake the phone and show "New message". Now every instance goes, and a wake-up after a wipe shows nothing.
- **Backups kept a little group state.** A backup without conversations still held group messages that had not been decrypted yet, the keys waiting to read them, and who reacted to what. Now those are stripped too.
- **The group join code went to the clipboard as normal text.** Android shows copied text in a preview and keyboards may keep it. Other secrets in the app are copied with the "sensitive" flag; this one now is too.
- **Event times showed in the process list.** To show a group event in your time zone, the desktop asks the system `date` command for the offset at that moment. It passed the exact time a group member chose, as a command-line argument, which other users of the same computer can read, and each new time started a new process. Now the time is rounded to the quarter hour, the step time zones change by.

## Images for the AI went around the sandbox

On Android, received images are decoded in a separate, isolated process with no access to the app's keys ([ADR-044](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/044-viewing-images.md), [the decoder sandbox](/blog/decoder-sandbox/)). If a bug in the decoder is ever hit, it hits a process that holds nothing.

Forwarding an image to an AI contact took another path. It decoded the image in the app process itself, with the desktop's limits. Now Android decodes it in the isolated process, and the engine gets only plain pixels, checks their size, shrinks them and encodes them again. The Android app no longer has a way to decode an image in its own process.

## The build

The Android release is signed by a CI job. That job ran the `gradle-wrapper.jar` from the repository without checking it, downloaded Gradle without a checksum, and then downloaded every plugin and library of the app without checking any of them.

Now the Gradle download has a pinned SHA-256, the wrapper is validated before the build, and `gradle/verification-metadata.xml` holds a SHA-256 for every plugin and library the release build uses. A changed artifact anywhere on the way stops the build.

Two Rust dependencies moved too: `serde_json` to 1.0.157 (deeply nested input could overflow the stack) and `rusqlite` to 0.42, which brings SQLite 3.54. The SQLite one we had been waiting on: Arti, the Tor client inside termchat.app, held SQLite back, and the new version now allows the fix. It covers the relay's database and Arti's directory cache.

## Two that were wrong

A review that only says yes is not worth much, so these matter too.

- **"The resume key works while the phone is locked on Android 8.1."** True, and already written in the [threat model](/threat-model/): that protection exists from Android 9.
- **"Stray replies to a secret request grow a list without limit."** Each such reply already lands in the chat history. The list adds nothing that a verified contact cannot already do by writing to you.

## The report journal

The relay keeps a journal of abuse reports for its operator, capped at 10 MiB. Reports are limited per queue and per connection, but a new queue and a new connection cost almost nothing. About 650 large reports fill the journal, and after that new reports are not written, while the sender still hears "reported". Now each address has a budget of its own, 10 reports and 64 KiB of text a day, and all onion clients together 100 and 640 KiB. It is kept in memory only, the same way the relay already limits how many queues one address can create ([ADR-085](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/085-report-journal-per-origin.md)). The operator also gets a warning in the log at 80 %.

## A second reviewer: Codex

Then the same code went to a second AI reviewer, Codex, with a different method. It did not only read: it ran two clients on a local relay and looked into the relay's database. It found 8 more, all fixed in 0.87.4 ([report](https://github.com/prophecy1345/termchat.app/blob/main/docs/security/review-2026-12-21-codex.ru.md), in Russian).

The two best were about push. A backup carried the phone's push addresses, for the account, every contact and every group. Restore it on a new phone, and the first connect told the relay the old phone's address again, without anyone turning push on. And turning push off while offline never reached the relay at all: the app only told the relay about queues that had an address. Neither leaks a message, but both tell a push server when you get one. Now push addresses never go into a backup, a restore clears those of older backups, and every connect tells the relay the current value, "off" included ([ADR-086](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/086-push-endpoints-stay-on-the-device.md)).

The rest: a duress wipe right after the phone started could miss push registrations made before the restart; a backup file existed for a moment before the wipe knew about it; a release could publish without `cargo vet` passing; the Android signing key was present while native code was built; a relay database left in the source folder could reach a Docker build; and auto-lock counted idle time on the wall clock, so setting the clock back kept the app open longer. Each one is fixed, and the backup and push ones have tests that run through a real relay.

## What we keep

Most of these bugs were not exotic. They repeat patterns that earlier reviews found too: a list that strangers can fill and push others out of, a message taken without checking that we asked for it, a name used where a key should be, a wipe that misses one more place. From now on every change is walked through a checklist of these patterns before it is reviewed.

termchat.app 0.87.4 has all seventeen fixes and the eight from Codex. The reports, with every finding, its fix and its test: [first review](https://github.com/prophecy1345/termchat.app/blob/main/docs/security/review-2026-12-21.md), [Codex](https://github.com/prophecy1345/termchat.app/blob/main/docs/security/review-2026-12-21-codex.ru.md).
