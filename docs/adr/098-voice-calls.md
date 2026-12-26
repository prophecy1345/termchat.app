# ADR-098: voice calls between two people

Status: **accepted** 2026-12-25 (owner: all five questions as proposed), all four stages built (relay, engine, desktop, Android, terminal). Русская версия: [098-voice-calls.ru.md](098-voice-calls.ru.md). PLAN.md V1. Builds on [ADR-004](004-tor.md), [ADR-023](023-anonymous-queues.md), [ADR-027](027-small-private-groups.md) (Megolm) and [ADR-060](060-relay-ingress-budget.md). Video, group calls and voice messages are not decided here.

## Context

termchat.app carries text and documents. People ask for calls, and voice rooms, voice messages and screen sharing all need the same base.

Our plan of 2026-12-04 was WebRTC with SFrame and a TURN server. WebRTC exists for browsers and for direct connections between two peers. We have no browser client, and a direct connection shows each side the other's IP address. Without those two reasons, most of WebRTC (ICE, SDP, DTLS, SRTP, TURN) would be code that reads network input and does nothing for us.

## Decision

### 1. A call is audio between two accepted contacts

- Off until the person turns calls on in the settings (rule 18). Contacts then see a **Call** button if they have calls on too. Turning it on tells accepted contacts that you take calls, and nobody else.
- A call from someone who is not an accepted contact, or is blocked, never rings.
- Nothing is recorded, by us or by a button. The microphone opens only after **Call** or **Answer**.

### 2. Voice travels through the relay, always

- The caller makes a random 32-byte room number, a separate one for each device of the contact, and sends it in the encrypted chat. Two devices that answer at the same moment never meet in one room. Both apps open a **separate connection** to the caller's home relay and name the room. The relay passes packets between the two and keeps nothing: no database, no log.
- A room takes two connections. A third is refused. It closes when one leaves, after 60 seconds alone, or after 4 hours.
- Neither side learns the other's IP address. There is no direct mode.
- It uses the port and the WebSocket the relay already has. A self-hosted relay needs no TURN server and no new open ports.
- Limits per relay: 200 rooms, 4 per address, 25 packets of at most 1 KiB a second for each side. All Tor users together get half of the rooms. `--calls 0` turns calls off for the relay.
- When a reader falls behind, the relay drops the oldest packets. Late voice is worthless, unlike a late message.

### 3. Encryption: Megolm from vodozemac, as in groups

- Each side makes a **new outbound Megolm session for every call** and sends its key to the other over their Olm session. Every voice packet is one Megolm message. This is ADR-027 with two members, so nothing new is combined (rule 1), and there is no new cryptographic dependency.
- The receiver takes each message index once and drops what is too old. The relay can lose or delay voice, but not forge, repeat or change it, and cannot mix two calls.
- Call keys live in memory only and are wiped when the call ends. Someone who recorded the packets and takes the device later cannot decrypt that call.

### 4. Every packet is the same size, also in silence

- Opus at 24 kbit/s with a **constant bitrate**, three frames of 20 ms in one packet, padded to one size. Packets go at the same pace while someone is silent or muted.
- With a variable bitrate the sizes of encrypted packets give away phrases ([Wright and others, 2008](https://www.cs.unc.edu/~fabian/papers/oakland08.pdf)); [RFC 6562](https://datatracker.ietf.org/doc/rfc6562/) advises against it.
- The price: about 21 MB an hour in each direction.

### 5. Codec: Rust only, no C

- **Decoding**, the part that reads the other side's bytes: `opus-decoder`, which forbids `unsafe` for the whole crate. A malformed packet can make it stop, not corrupt memory.
- **Encoding** our own microphone: `opus-rs`. It has `unsafe` for speed, but never sees data from the network.
- Decoding starts only after **Answer**, and only for packets that Megolm has verified.
- The prototype found a crash: 2 in 97,420 damaged packets (`opus-decoder` 0.1.1, `lib.rs:676`, an index below zero). termchat uses a patched copy in `vendor/opus-decoder`: without this crash, and without a debug log that the original opens as a file for every frame. Whatever the codec does, it runs apart from the engine: a crash ends the call, not the app. A fuzz target runs before every release.

### 6. Ringing

- `CallOffer`, `CallAnswer` and `CallEnd` are ordinary messages in the encrypted chat, behind a new level. They look to the relay like any other short message.
- It rings for 45 seconds on all devices of the contact. The first to answer wins, and the caller's app stops the others.
- An offer that arrives more than 60 seconds late, or names a time more than 60 seconds ahead, does not ring. The chat shows a missed call.
- Do not disturb and the contact's own mute hold for calls too: no sound, only a missed call.
- If both call each other at once, the call of the smaller identity key goes on. On a linked device that is the key of the main one.
- Call signals never go by LoRa or in a carried file. The chat keeps one line, such as "call, 4 min".

### 7. Tor

- Allowed, with the line "Over Tor the voice may lag". A [study of half a million calls](https://petsymposium.org/popets/2020/popets-2020-0063.php) over ordinary Tor circuits found acceptable quality in over 85% of them. Onion services add hops, and we have not measured ours yet: stage 1 does.
- An app set to Tor calls only over Tor. It never falls back to a direct connection.

### 8. Where

- **Desktop:** `cpal` for the sound card, `sonora` (a Rust port of WebRTC's audio processing) against echo.
- **Android:** the system's own recorder, player and echo canceller, from Kotlin, so no new dependency. New permissions: microphone, asked when calls are turned on, and a foreground service for the call. On Android 14 and later a call over the lock screen needs a permission that [Google Play gives to calling apps](https://support.google.com/googleplay/android-developer/answer/13392821), after a declaration in the Play Console.
- **Terminal:** shows who is calling and offers to decline. The Linux build is one static file, and the sound libraries of Linux cannot go into it.

## What the relay learns

This is more than today, and the threat model will say so.

- That two connections share a room, when the call began, how long it lasted, and both IP addresses unless they use Tor. With messages the relay sees two queues and can only guess from timing; a room **links two addresses for certain**.
- Not who they are, not the keys, not a word, not who speaks and when.
- Someone who watches the network of both sides sees two steady streams that start and stop together. We do not hide that.

## Other limits

- The voice goes over TCP. When a packet is lost, everything behind it waits, so a bad mobile connection will stutter. If stage 1 shows this is unusable, a second path over QUIC gets its own ADR.
- The delay we expect without Tor is 200–300 ms. That is an estimate.
- Whoever you call can record you with any other device.
- Megolm does not renew keys inside one call. Someone who takes the call's key from memory reads that call to its end.
- No outside audit yet. Calls were to stay marked experimental until one. Amended 2026-12-26 by the owner: the mark is gone after calls between two real Android phones. Calls stay off by default, and the audit is still to come.

## Measured in a prototype

Mac with an M-series processor, a 10-second spoken sample, vodozemac 0.12:

| | |
|---|---|
| Opus frame, speech and silence alike | 60 bytes |
| Encrypted packet per 60 ms | 270–271 bytes, one size after padding |
| Encrypting / opening a packet | 10 µs / 22 µs |
| Encoding / decoding 20 ms of sound | 0.15 ms / 0.9 ms |

Not measured: phones, a real network, echo, how it sounds to a person.

## Measured in stage 1

`crates/voice/examples/call.rs`: two accounts call each other through a real relay, 45 seconds of recorded speech, on one Mac. "Late" is from the microphone to the other side's buffer, which adds at least 60 ms more. "Lost" is the share of 60 ms moments with nothing to play.

| Network between each side and the relay | Late, half / 95% / most | Lost |
|---|---|---|
| None | 41 / 42 / 44 ms | under 1% |
| 25 ms one way | 97 / 103 / 109 ms | under 1% |
| 50 ± 10 ms, 1% of packets lost | 151 / 197 / 345 ms | 1% |
| 75 ± 20 ms, 3% lost | 223 / 432 / 700 ms | 7% |
| 100 ± 30 ms, 8% lost | 418 / 966 / 1718 ms | 32% |
| Real Tor, onion service, one call | 507 / 595 / 813 ms | 2% |

The networks but Tor are simulated (`tc netem`). TCP is enough up to about 1% of loss, 3% is audible, and at 8% a call is of no use. The relay on the VPS, phones and how it sounds are not measured yet.

## Built in stage 2

- The switch is in the desktop settings, off by default. While it is off nothing about calls shows.
- The sound runs in a thread of its own. If it fails, the call ends and the app stays. When headphones are pulled out, the call goes on with the sound card that is left.
- `sonora` also suppresses noise, evens out the loudness, and converts between the rate of the sound card and the 48 kHz of the codec.
- Muted, the app sends the same packets as in silence.
- While both talk, the app does not lock itself for want of input.
- macOS asks for the microphone at the first call. Until the person answers, the call has no sound.
- **Linux:** `cpal` uses ALSA, so the desktop app does not start without `libasound.so.2`, which almost every desktop has. The release is linked against a list of its function names (`scripts/alsa-stub.sh`), so the build stays reproducible. The terminal client and the relay are static as before.

Not tested yet: a call between two people with real microphones, echo in a real room, Windows and Linux with a sound card.

## Built in stage 3

- The codec and the buffer stay in Rust; Kotlin gives and takes plain sound. Recorder, player, echo canceller and noise suppressor are Android's. No new dependency.
- The microphone is asked for when calls are turned on, together with notifications, which ring. Rule 18 holds for the system's list too: the "Calls" channel exists only while calls are on.
- A call over the lock screen has a screen of its own. It never shows chats, and says "Incoming call" without the name (ADR-008). Under another icon (ADR-079) there is no such screen, only the usual "Updated".
- It rings only while the app is unlocked and connected. A locked app has no keys and cannot know who calls.
- At the ear the screen goes dark. While both talk, the app does not lock itself.
- For Google Play the owner has to declare: the full-screen intent, the microphone foreground service, and the microphone in the data safety form.

Checked on an emulator against a real relay: calls both ways, mute, background, lock screen, declining. Not tested: a real phone, how it sounds, echo, Bluetooth, Android before 12, a push wake-up. On 2026-12-26 the owner checked calls between two real Android phones.

## Built in stage 4

- Terminal: a card with the caller's name; **F12**, a click or `/decline` declines. The command exists only while it rings. With `--plain` a line announces the call. The switch is here too: the main device tells the contacts about calls, and that can be a terminal.
- A page of the guide, the threat model, the privacy policy, the FAQ, the comparison and rule 9.
- [A review of the call code](../security/review-2026-12-25.md).

## Rejected

- **WebRTC (`str0m`):** good and without `unsafe`, but 84,000 lines and about 100 dependencies for functions we do not need. Worth another look for video, which needs its bandwidth control.
- **SFrame (RFC 9605):** a sound standard. It would be a second encryption library beside vodozemac, doing what Megolm already does for us. It is shorter per packet, which matters for video, not for voice.
- **Direct connections:** they show your IP address to whoever you call.
- **libopus in C:** the best tested codec, but a bug in a C decoder is the classic way into a phone through a call.
- **The message queue for voice:** every packet would be written to the relay's disk.

## Stages

Each one starts after the owner's yes to the one before.

1. **Relay, protocol, engine**, with a recorded sample in place of the microphone. Fuzz targets for the new frames, messages and the decoder. Measurements: a bad network, Tor, a relay on the VPS. Here we decide whether TCP is enough.
2. **Desktop**, experimental.
3. **Android.**
4. **Terminal notice, guide, threat model, site, audit.** The words "termchat.app is for text and documents" change in the FAQ, the comparison and rule 9.

## Questions for the owner

1. Megolm through our relay instead of WebRTC with SFrame? *Proposed: yes.*
2. No direct connections at all, even as an option? *Proposed: yes.*
3. The relay learns for certain that two addresses had a call. Is that acceptable, written in the threat model and in the settings beside the switch? *Proposed: yes.*
4. Calls over Tor allowed with a warning? *Proposed: yes.*
5. Two young Rust codec crates instead of the well-tested C library? *Proposed: yes, with our fuzzing.*
