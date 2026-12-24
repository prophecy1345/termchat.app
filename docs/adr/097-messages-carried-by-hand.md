# ADR-097: messages carried by hand

Status: **accepted and implemented** 2026-12-23, for 0.94.0 (owner: all five questions as proposed). Checked between the terminal, the desktop app and an Android emulator, with an external disk and FAT32 and exFAT images; a real phone with a stick is still to be tried. Review: [2026-12-23c](../security/review-2026-12-23c.md). Русская версия: [097-messages-carried-by-hand.ru.md](097-messages-carried-by-hand.ru.md). PLAN H8. Builds on [ADR-091](091-nearby-without-internet.md) (the store of kept envelopes, `have`) and [ADR-095](095-lora-through-meshtastic.md) (trying the sessions, no first messages of a session).

## Context

Two contacts have no internet, are not on one network and have no radio. Someone can still carry a USB stick or a memory card from one to the other. Briar calls this removable drives.

Most of it exists. ADR-091 keeps sent envelopes in the encrypted state until the contact says they have them, and the reader drops repeats. What is missing is a file and a way to say "I have read these" in it.

One limit decides the design. Olm keeps at most 40 skipped keys in a chain and 5 receiving chains. If a file overtakes messages that still wait on the relay, their keys can be lost, and those messages with them.

## Decision

### 1. One file for one contact

`Save messages to a file` in a chat writes everything the contact has not confirmed, oldest first: the same Olm envelopes, byte for byte. The contact opens the file in their app and the messages appear in the chat.

In it: what ADR-091 keeps for a chat of two (texts, edits, deletes, reactions, receipts, service messages). Not in it: documents, groups, linked devices, incognito contacts. They wait for the relay. Only the primary device writes and opens files.

Saving again gives a newer file with everything still unconfirmed, so a lost stick loses nothing. The same file may be opened twice, and files in any order.

### 2. The setting

`Carry messages by hand` in Settings of the terminal, desktop and Android apps, off by default (rule 18). While off, no button or menu item shows.

While on, envelopes to eligible contacts are kept as for nearby: at most 200 per contact; those the relay took, for 14 days; those it never took, until they get there. When 200 wait, newer messages stay queued behind them.

Nothing has to be agreed beforehand, unlike nearby and LoRa: the contact needs a version that knows level 27, and turns the setting on when a file comes. Both must already have written to each other (section 4), so nobody can meet for the first time by a file.

### 3. The file

```
"termchat-pack", version: u8, count: u16, then count × (length: u32, envelope)
```

- At most 256 envelopes and 1 MiB; anything else is refused before memory is taken for it. The parser is in `proto`, with negative tests and fuzzing (rule 4).
- The name is random, for example `3f9a1c07.pack`. No name or key of a person in the name or inside.
- The last envelope carries a new body, level 27, between primary devices of two accepted contacts:

```
Carry { have: Vec<NearHave> }
```

`have` is the list of ADR-091: what this side has read. It is inside Olm, so only the contact can say it. What it confirms leaves the store and does not go to the relay any more. It is made only if the list changed since the last file, and is kept like any other envelope.

A message stays "waiting" after it was saved to a file. Writing a file proves nothing.

### 4. No first messages of a session

As in ADR-095: they carry the sender's permanent key in the open, and a stick can be found. If the session is that new, the app says that both must write to each other over the relay first, and writes no file.

Clarified while building: what decides is the newest envelope. A session starts with such messages and leaves them behind once the contact has answered. Older ones of that kind that are still kept are left out of the file, they went by the relay; what the contact lacks of them shows as a gap (section 5).

### 5. Opening

1. The app tries the envelopes on the sessions of its contacts, as with the radio. The first that opens says who the file is from; the rest are tried with that contact only.
2. **Before it accepts a message, the app looks for a gap.** It opens the envelope on a copy of the session. If earlier messages are missing and may still be on the relay, the copy is thrown away and the person is asked: "3 earlier messages have not come yet. Opening this file now may lose them." `Wait` is the default, `Open anyway` the other.
3. The messages are saved, then shown. The result is one line: "12 new messages from Anna", or "Nothing new for you in this file". The app cannot tell a file for someone else from one read long ago, and says no more than that.

The file is not deleted: the stick may be needed elsewhere. The app never looks for files by itself and opens nothing without a press (rule 9).

The list of envelopes already read grows from 256 to 1024. Otherwise two or three full files would push out the digests, and the relay's repeats would show as "could not be decrypted".

### 6. When the internet comes back

What was not confirmed goes to the relay as usual, and the reader drops the repeats. The order of paths does not change: nearby, relay, radio. A file is made only by hand.

## Metadata

A stick can be lost, seized or copied. Whoever has the file learns:

- that it is a termchat.app file, how many messages are in it and about how long they are;
- when it was written, from the file system;
- by the open part of Olm messages, which files belong to one stretch of a conversation.

Not the text, the names or the keys of people. But whoever takes the stick from a person knows who carried it. A deleted file can often be recovered from a stick.

The carrier can destroy, hold back or repeat a file. They cannot read, forge or confirm anything. They can also hand over a newer file and hide the older one: the newer has everything unconfirmed in it.

The relay learns nothing of a message confirmed by a file.

The setting, the guide and the threat model will say this.

## QR: not now

The shortest envelope is 580 bytes. One text is a code of about 85×85 modules: in a terminal 93 columns by 47 lines. A few messages would need a moving code and a format of its own for lost frames. Computers have no camera in our app. Two phones close enough to scan each other can use nearby through the hotspot of one of them. So QR costs much and adds little.

## Rejected

- **A password on the file:** it would hide the number of messages, but both must agree on it beforehand, and a forgotten one makes the file useless. The content is encrypted by Olm already.
- **One file for all contacts:** whoever opens it learns how many others there are, and it ties them together.
- **A separate Olm session for files:** see ADR-091, the same reasons.
- **Asking the sender about the gap:** the sender does not know what the relay has delivered. The reader does.
- **Passing files on through other people's apps by themselves:** a mesh, its own ADR.

## What changes

- `proto`: the file, `Body::Carry`, level 27.
- `core`: opening an envelope on a copy of the session.
- `engine`: the setting, writing and opening; the store also keeps for this setting. `core` and `proto` stay without IO; the callers read and write the file.
- Terminal, desktop, `ffi` and Android: the setting, two actions, the question about the gap.
- `relay`: no change. No new dependency.
- Documents: protocol, threat model, a guide (EN/RU).

Order: (1) `proto` with fuzzing; (2) `core` and the engine, two engines and no apps; (3) terminal and desktop; (4) Android; (5) documents, security review, release.

Second slice, by a separate amendment: documents. A stick suits them best, but they are too big for the state file and need a store of their own.

## Acceptance

Tests, each failing without its safeguard:

- the relay is off: files go both ways three times, all messages arrive in order; the relay comes back, no repeats and no "missing", and what was confirmed never went to it;
- a lost file: the next one has everything;
- the same file twice, and an old file after a newer one: nothing changes, no error in the chat;
- 45 messages wait on the relay, then a file: the app asks; after `Wait` all of them still open;
- a file for someone else, from a blocked contact, cut short, with a wrong count or length: refused, the state is unchanged;
- envelopes of two contacts in one file: only the first contact's are read;
- a session with only first messages: no file;
- no file contains a key or a name of either side;
- with the setting off nothing is kept and nothing shows.

Live check: a stick between a Mac and an Android phone.

## Questions for the owner

1. **No password on the file** (sections 3, Metadata)? I propose yes: nothing to agree on, and the content is encrypted.
2. **A file only, no QR**? I propose yes.
3. **On a gap, ask, with `Wait` as the default** (section 5)? I propose yes. The other way is to refuse always, but then a file would be useless to someone whose relay is blocked for good.
4. **Texts first, documents as the second slice**? I propose yes.
5. **On Android only "save to a file", without "share"** through other apps? I propose yes: with "share" another messenger or mail service would learn who sends to whom. The price: no sending over Bluetooth in one step.

## Amendment 1 (2026-12-24): a file takes everything, also with LoRa on

Status: **accepted** 2026-12-24 (owner). Closes finding 8 of the [review of 2026-12-24](../security/review-2026-12-24.md).

With LoRa agreed and no other way to the contact, the app encrypts at most 16 unconfirmed messages ahead and leaves the rest queued ([ADR-095](095-lora-through-meshtastic.md)). Writing a file lifted the other limits of the radio, but not this one, so of 17 messages the file held 16, and nothing said so.

**Decision.** While a file is written, the limit of 16 does not apply. The file holds up to the 200 messages the store keeps (section 2).

- What goes on the air does not change. The radio decides that for each envelope: how many chains it may be ahead, and how many messages the contact may lack. An encrypted envelope that was not sent pushes nothing out.
- After the file, 16 or more may wait. New messages then stay queued until enough of them are confirmed, by radio, by a file or by the relay.
- As already accepted for ADR-095: a text too long for the radio, once encrypted for a file, can stop the radio after a few turns until it arrives by a file or by the relay.

Tests: 15, 16, 17 and 230 messages go by file and the radio carries on after it; a file that got lost leaves all 40 messages to the radio, in order.

## Amendment 2 (2026-12-24): documents in the file

Status: **accepted and implemented** 2026-12-24, for 0.95.0 (owner: all four questions as proposed; question 4 changed later the same day). Review: [2026-12-24b](../security/review-2026-12-24b.md). The second slice named in "What changes".

### Context

A document waits for the relay today, also with this setting on. Three things keep it out of the file:

- **Keys.** Documents travel as pieces inside the Olm session: up to 66 for 1 MiB, up to 410 for 25 MiB. Olm keeps 40 skipped keys. One lost stick with a document on it, and texts written before it could no longer be read.
- **Size.** What is sent has to be kept until it is confirmed. The state file is rewritten whole on every change, so it cannot hold documents.
- **One at a time.** While a small document waits, the app takes no other for that contact.

### Decision

#### 1. A key inside Olm, the pieces outside it

Each document gets a Megolm session of its own from vodozemac, used for nothing else. Its key goes to the contact in an ordinary Olm message, level 28:

```
CarryFile { id: u32, name, size: u32, expires_in: Option<u32>, key: SecretBytes }
```

The document is cut into pieces of 64,000 bytes, padded as now and encrypted with that session. This is how groups work already (ADR-027): the key over Olm, the content over Megolm. No new primitive and no new dependency.

- The Olm session spends one message per document, whatever its size. A lost stick costs the texts nothing.
- The number of a piece is its Megolm index. A piece that is missing, moved or foreign is refused, and the document with it.
- The session is made once per document. Each file encrypts the same bytes from its start again, so one key never covers two different contents.
- Both sides erase the key when the document has arrived or is cancelled.

#### 2. The file, version 2

After the envelopes: `count: u8`, then for each document `pieces: u16` and `pieces × (length: u32, Megolm message)`.

- At most 32 documents and 64 MiB of them in one file. The envelopes keep their own limits (section 3).
- Without documents the app still writes version 1, so a contact on 0.94 can open it. Version 2 goes only to a contact at level 28. For an older one the file has the texts, and the app says that the documents wait for the relay.
- With documents, the list of envelopes may be empty: the key may have come before.
- The file is read and written piece by piece, outside the engine's lock. Android goes through a private temporary file, which holds only ciphertext and is deleted afterwards.

#### 3. Which documents go

Those to this contact that the app still holds, oldest first, up to 25 MiB each. One that has started over the relay goes too, and whole: the file does not depend on which pieces arrived. A large one is held until the contact confirms all of it, a small one until its last piece is handed to the relay connection. What does not fit waits for the next file, and the app says how many.

While the setting is on, waiting documents for such a contact lie in the encrypted store next to the state file (ADR-043, section 7), small ones too, and a waiting one does not block the next. At most 32 per contact; the limit of 100 MiB for everything stays. A large document is dropped 14 days after it was last saved to a file, not 7 days after it was sent.

#### 4. Opening

First the messages, with the question about the gap as now. `Wait` leaves the documents unread too. Then the documents: the app tries the keys it holds.

- Opening the file is the consent: a large document in it is not offered first, as it is over the relay. The bytes are already here and cost no traffic.
- They go into the encrypted store and wait there for Save or Discard, as now. Nothing is opened, and nothing is written elsewhere, without a press (rule 9). The limit of 64 MiB unsaved stays.
- One that does not fit, or is damaged, is named. Its key stays, so the file can be opened again after making room. At most 64 such keys per contact.
- The result: "12 new messages and 3 documents from Anna".

Clarified 2026-12-24, after the [audits before 0.95.0](../security/review-2026-12-24c.md):

- **A document the person declined or discarded does not come back from a file** (owner), also when that happens while the file is read. Its key is erased, and one that comes later is not kept. A document whose offer ran out still comes: nobody refused it.
- **A document that no key opened is not named, only counted.** Anyone can make a file that opens nothing, and the names of what the person waits for would then show on the screen. One is still named if it opened and then broke, or did not fit.

#### 5. Confirming

When a document is whole and saved, the contact's app sends the `FileAck` of ADR-043 for all of it, by any path, also in the next file. Only then does the sender drop its copy. That the key arrived proves nothing about the document.

If the relay comes back first, the document goes over it as usual, from where it stopped. The reader recognises it by its id and drops the second copy. A half that came over the relay is replaced by the whole document from the file, in the same row of the chat, and does not count twice against the 64 MiB.

### What it does not do

- Groups, linked devices and incognito contacts: as before. A document confirmed by a file does not reach linked devices, neither ours nor theirs; a small one that had started over the relay stays unfinished on theirs.
- Nearby and the radio do not carry documents.

### Metadata

Whoever has the file also learns how many documents are in it and about how large each is: to within 64 KB, more closely for small ones. Two files with the same document contain the same bytes, so they can be tied together. Names, types and contents stay hidden. The setting, the guide and the threat model will say this.

### Rejected

- **Pieces in the Olm session**, as over the relay: see Context.
- **One key for all documents of a contact:** whoever got it would read all of them, and a lost file would leave gaps to keep track of.
- **A key of our own with XChaCha20, or `age`:** a new format next to Olm (rule 1); Megolm does the same and is already here.
- **Asking which documents to take:** the oldest first is enough, and what does not fit is named.

### Order and tests

(1) `proto` with negative tests and fuzzing; (2) `core`: the session of one document; (3) the engine: store, writing, opening, confirming; (4) terminal and desktop; (5) `ffi` and Android; (6) documents, security review, release.

Each test fails without its safeguard:

- documents of 1 byte, 1 MiB and 25 MiB go by file with the relay off, and the bytes are the same;
- five files with documents are lost, then 45 texts come over the relay: all of them open;
- a piece missing, swapped, cut short or from another document: that document is refused, the messages and the other documents stay;
- the same file twice, and the relay coming back before the confirmation: one copy;
- the relay is lost while a small and a large document are half over: the file brings both whole, whether the confirmation or the relay comes first afterwards;
- no room at the reader: it is named, and opening again after a Discard brings it;
- the key without the document: the sender keeps its copy;
- a wrong count or length, or more than the limits: refused before memory is taken;
- the contact is at level 27: version 1, texts only, and the app says so;
- no name, exact size or key of a document stands open in the file; WIPE erases the store.

Live check: a 25 MiB document on a stick between a Mac and an Android phone.

### Questions for the owner

1. **A Megolm session per document, its key over Olm** (section 1)? I propose yes. It is the one new use of cryptography here.
2. **No question before a large document is taken from a file** (section 4)? I propose yes.
3. **At most 32 documents and 64 MiB per file** (section 2)? I propose yes: the reader cannot hold more than 64 MiB unsaved anyway.
4. **A document that has started over the relay stays there** (section 3)? I propose yes. Taking it over as well would need rules for two halves on two paths. **Changed by the owner 2026-12-24: it goes into the file too.** The proposal relied on deleting it and sending it again, and no app can cancel a document on its way. There are no two halves to join: the file has the whole document.
