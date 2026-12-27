# ADR-100: not taking voice messages

Status: **accepted** 2026-12-26 (owner: question 1 decided his way, 2–4 as proposed). Русская версия: [100-no-voice-messages.ru.md](100-no-voice-messages.ru.md). PLAN.md W15. Builds on [ADR-099](099-voice-messages.md) and on how contacts learn about calls ([ADR-098](098-voice-calls.md)).

## Context

The switch of ADR-099 is about recording. Who leaves it off can still be sent voice messages. Some people do not want them at all, and the sender should know before talking for four minutes.

## Decision

### 1. The setting

- **Do not send me voice messages**, off by default, beside **Record voice messages**. In all three apps: the terminal has no sound, so it is of use there above all.
- It holds for all contacts. With several devices it is set on the main one, which tells the contacts, as for calls.
- It does not depend on recording: one can record and not want to receive.

### 2. What the contact sees

- The microphone stays where it is. A press on it does not start a recording and does not open the microphone; it shows a short hint: **This contact does not take voice messages** (owner, 2026-12-26).
- The engine refuses too, not only the button: a recording that waits, a voice message forwarded or attached as a file. The same strict check as for **Play** decides (`voice_file`). The recording is not lost: it can be heard and deleted.
- Other sound files stay ordinary documents and go through.

### 3. The protocol

- A new message `NoVoice { on }` in the encrypted chat, behind a new level, 30. To the relay it looks like any other short message. No change to the relay, no new cryptography.
- It goes to accepted contacts only, and only once the setting has been turned on. Who never touches it sends nothing. Turning it off is told as well.
- The code that remembers who has heard about calls is used for this too, not copied.

### 4. When one comes anyway

An older version does not know the setting, a changed one can ignore it, and a message can already be on its way. It is then kept as an ordinary document **without Play**: it can be saved or discarded. It is not thrown away in silence, because the sender would see it as delivered. The mark is set on arrival: what came before the setting keeps **Play**.

### 5. Groups

Not in this step. One member cannot forbid the others to talk, and the sender would have to know the setting of all 32. In groups **Play** stays.

## Limits

- It is a request that our apps keep, not a lock on the other side.
- Contacts learn one more thing about you: that you do not take voice messages.

## Rejected

- **Hiding the microphone in this chat:** the missing button looks like a fault, and a line in its place takes room all the time.
- **Only telling the sender after sending:** they have already recorded it.
- **Dropping what comes:** a message lost without a word to either side.
- **A setting for each contact:** more to set and explain. Later, if someone asks.

## Checks

Tests with two engines: told once, told again after a new device, turned off again, an older version, forwarding, a recording that waited. A round trip and the fuzz targets for the new message. Desktop and Android looked at live.

## Questions for the owner

1. For the sender: the microphone stays and a press shows the hint. **Decided by the owner 2026-12-26.**
2. A voice message that comes anyway: a document without **Play**, not dropped? *Proposed: yes.*
3. Groups left as they are? *Proposed: yes.*
4. One setting for all contacts? *Proposed: yes.*

## Amendment 1 (2026-12-26, accepted by the owner; after an audit): the other devices follow

**Context.** The setting is on the main device, but the mark "no Play" is set on each device by its own copy of the setting, and a linked device has none. A voice message that comes anyway has no **Play** on the phone and has it on the laptop.

**Decision.** The main device tells its own linked devices too, with the same `NoVoice { on }` and the same code that tells the contacts, from level 30. A linked device takes it only from the main one, and then marks what comes as the main one does. The switch stays on the main device. A device linked later hears it as well. Our own devices hear it at once, without the 10 to 60 seconds that contacts wait (owner, 2026-12-26).

**Limit.** What reaches a linked device before the word does keeps **Play**.

**Rejected.** A switch on each device: the person would set one thing several times, and only the main one would tell the contacts.

## Amendment 2 (2026-12-27, accepted by the owner): one that comes anyway is not taken

**Context.** The owner: with the setting on, voice messages still arrive, only without **Play**, and that makes no sense. They come from versions before 0.98.0, in groups, and in the first minute, before a contact has heard.

**Decision.** Replaces sections 4 and 5 for the receiving side.

1. With the setting on, a voice message that arrives is not kept: its bytes are erased, and nothing can be played or saved. The same strict check decides (`voice_file`); other sound files stay documents.
2. The chat shows one line in its place: "Voice message not taken". Nothing is lost without a trace.
3. In groups too, on this device alone. The other members are not told and may go on recording.
4. A contact who sent one is told the setting again (`NoVoice`, as today), and from 0.98.0 their app then refuses to record.

No wire change. The setting covers what comes after it is turned on.

**Limit.** The sender of an older version, or in a group, does not learn that it was not taken: their app shows it as delivered.
