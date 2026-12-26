# ADR-099: voice messages

Status: **accepted** 2026-12-25 (owner: all five questions as proposed), all four stages built. Русская версия: [099-voice-messages.ru.md](099-voice-messages.ru.md). PLAN.md W14. Builds on [ADR-017](017-documents.md) (documents), [ADR-044](044-viewing-images.md) (View on a tap) and [ADR-098](098-voice-calls.md) (the codec). Changes rule 9.

## Context

A call needs both people at the same moment. A voice message does not, and a slow network or Tor only makes it arrive later, not worse. Since 0.96.0 the app has the codec, the microphone and the speaker.

Rule 9 allows voice only in a call and says it is never recorded, so voice messages need a decision.

## Decision

### 1. A voice message is an ordinary document

- The app records Opus and sends it as a document named `voice-message.ogg`, through the path of ADR-017. **No new message type, no new level, no change to the relay, no new cryptography.**
- The file is standard Ogg Opus. A contact with an older version, or in the terminal, gets a document, saves it and plays it in any player.
- What holds for documents holds here: disappearing messages, **No history**, forwarding, carried files, wiping, groups. Our own linked devices show the line without the sound.
- The file has no date, device name or app version inside.

### 2. Recording

- **Off by default** (rule 18). The switch **Voice messages** is in the settings, apart from the one for calls. While it is off there is no microphone button. Android asks for the microphone when it is turned on.
- One press on the microphone starts, one press on **Stop** ends. Then **Play**, **Send** or **Delete**. Nothing goes out without **Send**.
- Up to **5 minutes**. At the limit the recording stops and waits.
- The recording stays in memory, compressed, and is never written to disk before **Send**. Locking the app, or quitting it, wipes what was not sent.
- It records only while the app is on the screen. Leaving it stops the recording and keeps it for **Send**, so Android needs no further background service.
- If an earlier document is still going out, the recording waits in the message box. It is not lost.
- During a call there is no recording, and an incoming call stops one.

### 3. Listening

- A received document that is whole and still held gets **Play** if it is exactly the kind of file our recorder makes: one voice channel, frames of 60 bytes, 20 ms each, at most 5 minutes. The file name is ignored. Every other sound file stays a plain document.
- **Play** shows whether the switch is on or off, like **View** for a picture: it is an answer to something a contact sent.
- **Nothing is decoded before the tap.** No automatic play, no waveform, no play of the next one. The length shown comes from the size of the file.
- Pause, and a bar to move along. Leaving the chat, locking or leaving the app stops the sound. So does the message's timer.
- The contact is not told that you listened. Receipts work as for any document.
- No transcription.

### 4. Room

Unsaved documents share 8 MiB (ADR-017), which is about 45 minutes of voice. Today the newest document is dropped when the room is full. A voice message should not be lost to old ones, so: **when there is no room, the oldest voice messages already listened to lose their sound first.** The line stays, with "no longer here". Documents, and voice not yet heard, are never dropped for this.

### 5. The code that reads a contact's bytes

- The reader of the file is ours, small, in Rust, and strict: one fixed layout, sizes checked, anything else is refused. It is not a general Ogg library. It gets negative tests and a fuzz target (rule 4).
- The decoder is the one of the calls, patched in `vendor/`, without `unsafe`. The check of the frame kind stays in front of it. If it fails, the playing stops, not the app.
- It decodes while it plays, so a long message does not fill the memory.

### 6. Where

- **Desktop and Android:** record and listen.
- **Terminal:** shows the line and saves the file. It has no sound (ADR-098).

### 7. Rule 9 becomes

"The voice of a call is decoded only after the answer, only from packets Megolm accepted, only by the Rust codec, and is never recorded. **A voice message is recorded only on an explicit press, and sent only on another. A received one is decoded only on an explicit press, by the same codec, with limits (ADR-099).**"

## Limits

- **The relay** sees a document and its size to about 16 KB. If it guesses that this is voice, that is the length to about 5 seconds. The bitrate is constant, so the size tells nothing about the words.
- **Your voice stays with the contact.** Unlike in a call, there is a file: they can save, forward and publish it, and a voice identifies a person better than a nickname. The guide and the switch say so.
- **Saved files** live outside termchat.app. No wipe reaches them.
- **The operating system** knows that the app uses the microphone.
- **In groups** documents go at a slower pace: a minute of voice takes a few seconds, five minutes over two.
- Sound that has been played can stay in memory until the system uses that memory again.

## Measured in a prototype

A spoken sample, on a Mac with an M-series processor:

| Length | File | Chunks | Encoding | Decoding |
|---|---|---|---|---|
| 10 s | 31 KB | 2 | 0.1 s | 0.4 s |
| 1 min | 185 KB | 12 | 0.4 s | 2.7 s |
| 5 min | 923 KB | 58 | 2.2 s | 13.3 s |

`ffmpeg` decodes the files without a warning, with the right length and loudness, and macOS recognises them. Not measured: phones, other players, how it sounds to a person.

## Built in stage 1

- `crates/engine/src/voice_file.rs` writes the file and reads it. The layout follows entirely from the number of packets, so reading is: take the voice out, build the file again, compare every byte. There is no parser to trick.
- **Play** is offered by the start and the size of the file, which is cheap. The full comparison comes on the tap, so a damaged file can show **Play** and then refuse.
- Sound is dropped only if that is enough for the new document. Pieces of a document that was refused earlier cost nothing.
- Fuzz target `voice_file`, run every night with the others.

Checked: lengths from 60 ms to 5 minutes through `ffmpeg` without a warning, and one through macOS; by carried file and in groups. There is no interface yet.

## Built in stage 2

- `crates/desktop/src/sound.rs` opens the microphone and the speaker apart: recording never opens the speaker, playing never opens the microphone. Each runs in a thread of its own, so a broken codec or card ends the sound, not the app.
- The sound is decoded packet by packet as it is played. Moving along the bar starts the decoder anew from that place.
- `crates/desktop/src/voice_message.rs` holds the rules. The microphone closes as soon as its buttons are not on the screen: another chat, another row in place of the message box, a window that is minimized, in the tray or covered by others. What was said waits in its own chat.
- One recording at a time. It goes only to the chat, or the group and channel, it was begun in. It is gone if that chat is deleted or recording is turned off.
- Only macOS tells for certain that a window is covered by others. On Windows and Linux the microphone therefore closes as soon as another window is in use, even beside this one.

Checked: the rules in a window without a screen, the look of it on macOS, and the real speaker with silence. Not checked: a real voice through a real microphone, Linux, Windows.

## Built in stage 3

- `crates/ffi/src/voice.rs` holds the codec, the recorder and the player. What was said stays on the Rust side, compressed, and is wiped there. Android gets only 60 ms of sound at a time, and never the bytes of the file.
- `VoiceMessage.kt` holds the rules, the same as on the desktop. The microphone and the speaker are the ones of the calls, taken out of `CallSound.kt`. Android's own player, recorder and codecs are not used.
- Recording needs no background service: it stops when the app leaves the screen. The screen stays on while somebody records or listens, or it would go dark and stop them.
- Another app that takes the sound, such as a phone call, stops the recording and pauses the playing.
- On both: pressing **Play** on a received message stops a recording, so that it does not record the speaker.
- Playing goes to the loudspeaker or the headset, not to the ear.

On 2026-12-26 the owner checked voice messages between two real Android phones, and they are no longer marked experimental.

## Built in stage 4

- The terminal line says how long a received voice message is, also with `--plain`. **Ctrl+G** saves it like any document.
- Guide, threat model, privacy page, site and rule 9 in the wording above.
- A review of all stages found five faults, fixed here. On the desktop the microphone closed in the very frame it was pressed. A message counted as heard before the speaker had any of it, so one that failed to play could lose its sound; now it counts from the first sound taken. Room was made for pieces that were then refused. A recording was out of reach in a group where one may no longer write; it can still be heard and deleted there. Hearing a message again saved the state again.
- An audit on 2026-12-25 found four more, fixed before the release: see [the report](../security/review-2026-12-25b.md). The microphone stayed open under another window on Windows. A recording that could not be sent left a compressed copy in memory, and so did a discarded document and one put together from pieces. Delete and a lock did not wait for the microphone to close; now they do, for up to two seconds on the desktop and one on Android, so that a driver that hangs cannot keep the app from locking.

## Rejected

- **A message type of its own:** older versions would show "a message could not be decrypted", and every rule for documents would have to be built again. It would gain only a tidier line in the chat.
- **Hold to talk:** quick, but a slip of the finger sends or loses a message, and it is hard for people who cannot hold a press.
- **A waveform:** it needs decoding on arrival, before anyone tapped.
- **Android's or the desktop's own player and recorder:** native decoders on a contact's bytes, which is what ADR-044 avoids.
- **Longer than 5 minutes:** above 1 MiB a document has to be offered and asked for (ADR-043), and groups do not take it.
- **Speech to text:** a model in the app or a third party.

## Stages

Each one starts after the owner's yes to the one before.

1. **Engine and codec crate:** writer, strict reader, room, tests, fuzz.
2. **Desktop.**
3. **Android.**
4. **Terminal line, guide, threat model, site, rule 9, review of the code**, then a release.

## Questions for the owner

1. A voice message as an ordinary document, without a protocol change? *Proposed: yes.*
2. Recording off by default, **Play** always there on a received one? *Proposed: yes.*
3. A limit of 5 minutes? *Proposed: yes.*
4. When there is no room, the oldest ones already listened to lose their sound? *Proposed: yes.*
5. The new wording of rule 9? *Proposed: yes.*
