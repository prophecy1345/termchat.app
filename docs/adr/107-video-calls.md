# ADR-107: video in a call between two people

Status: **accepted** 2026-12-30 (owner: all five questions as proposed). Stages 1 and 2 are done; stage 3 (Android) works in the emulator and is measured on a phone, below; stage 4 (desktop) works on macOS, with Windows and Linux only compiled so far; stage 5: [three audits](../security/review-2026-12-30.md), the guide, the threat model and the site are done. Русская версия: [107-video-calls.ru.md](107-video-calls.ru.md). PLAN.md V1.3. Builds on [ADR-098](098-voice-calls.md) (voice calls) and [ADR-044](044-viewing-images.md) (decoding what a contact sent). Group calls and screen sharing are not decided here.

## Context

Voice calls work between two contacts. People expect a camera button next to them. Three things made video uncertain: a decoder that reads a contact's bytes without C or `unsafe`, a connection over TCP, and the load on the relay. A prototype measured the first two.

## Decision

### 1. A camera inside a voice call

- A call starts as voice. During it each side has a **Camera** button. The camera opens only after a press, and a mark shows for as long as it is on.
- Seeing the other side's video is a press too: "Name turned the camera on", **Show**. Nothing is decoded before it.
- Video has its own switch in the settings, off by default and separate from calls (rule 18). Off, it leaves no button. The button shows only when both have video on.
- Nothing is recorded.
- Desktop and Android. The terminal shows no video. As a main device it has the switch, since that device tells the contacts.

### 2. Video has its own connection

- Voice stays exactly as in ADR-098. The first press on **Camera** sends a new random room number and a key in the encrypted chat, and both apps open a **second connection** to the same relay for video only.
- On one shared connection, lost packets of video hold up the voice. With 3% loss the share of late voice grew from 10–15% to 23–31%; on two connections it stayed at 10–11%.
- When the network cannot carry the video, it goes down one step, then off, and the voice goes on. The app says so.
- An app set to Tor has no video in the first version. The delay and the load on Tor's volunteers are both too high.

### 3. Encryption: Megolm again

- A new outbound Megolm session for the video of each side, with its key sent over Olm, as for voice. One picture is one message. No new cryptographic dependency (rule 1).

### 4. Every packet is the same size

- The size of an encrypted video frame gives away movement: someone enters, sits still, leaves. So while a camera is on, its side sends **one packet of one size 15 times a second**, whatever it shows. A large picture is spread over several packets, a small one is padded.
- Two steps: 640×360 at 400 kbit/s and 352×288 at 200 kbit/s. The relay sees which step is in use.
- The price: about 180 MB an hour for each camera at the higher step, 90 MB at the lower. The app names it beside the switch.

### 5. Codec: H.264 Constrained Baseline, Rust only

- `rusty_h264` 1.0.0, BSD-2. Its encoder and decoder forbid `unsafe`. Its hand-written SIMD sits in a separate crate with `unsafe`, which we leave out (`--no-default-features`) for the decoder.
- We accept only the two picture sizes above and only Baseline. The header is checked before the decoder allocates anything.
- Decoding happens only for packets that Megolm has verified. On Android it runs in the isolated process that already decodes pictures. On the desktop it has its own thread, as voice does: a crash ends the video, not the app.
- A fuzz target runs before every release.
- The crate is young, and nobody outside its project has audited it to our knowledge.

### 6. The relay

- A new kind of room for video, apart from voice rooms, with its own limits: 20 rooms, 2 per address, 16 packets of at most 4 KiB a second for each side. `--video 0` turns it off. A relay without video keeps voice calls as they are.
- When a reader falls behind, the relay cannot drop one picture: the next ones are built on it. It drops all that wait and tells the sender, who starts with a complete picture.
- Twenty full rooms are about 16 Mbit/s in and as much out.

## What the relay learns

What it learns from a voice call, and also: that there is video, when each side turned its camera on and off, and which of the two steps it uses. Not the picture, nor whether anything moves in it.

## Other limits

- Over TCP video is good up to about 1% loss. At 3% about a fifth of the pictures come late, and at 8% video is of no use.
- The other side can always record the screen.
- The first picture appears after about 0.3–0.7 seconds.

## Patents on H.264

This is not legal advice. The codec is covered by a patent pool. A [public list on Wikimedia](https://meta.wikimedia.org/wiki/Have_the_patents_for_H.264_MPEG-4_AVC_expired_yet%3F) puts the last known patents in most countries at 2024–2025, in the United States at 2027–2028 and in Brazil at 2030. That list is about the High profile. Baseline is the oldest and smallest part, but no source we found confirms that it is free everywhere today. The pool's current terms for a small free program were not established either.

AV1 has a royalty-free licence from its makers, but the prototype ruled out its encoder for now.

## Measured in the prototype

Apple M4, one thread, 15 frames a second, H.264 with the SIMD crate on in both the encoder and the decoder (an earlier text here said without it, which was wrong). Two public test clips of 10 seconds: a calm speaker (*akiyo*) and a moving one with a shaking camera (*foreman*). The 640×360 clips are scaled up from 352×288, so real cameras will be harder.

| 640×360, aim 300 kbit/s | Encode, half / 95% | Decode, half | Real bitrate | Frames held back |
|---|---|---|---|---|
| H.264 Main, calm | 4.2 / 4.8 ms | 0.4 ms | 301 | 0 |
| H.264 Main, moving | 7.4 / 21 ms | 0.8 ms | 302 | 0 |
| AV1 (`rav1e`, fastest, without its assembly), calm | 37 / 44 ms | 1.2 ms | 298 | 4 (267 ms) |
| AV1, moving | 78 / 102 ms | 1.9 ms | **586** | 4 |

H.264 Constrained Baseline, the choice, at 400 kbit/s: 2.3–2.8 ms to encode, 0.4–0.7 ms to decode. On the efficiency cores of the same processor, moving clip: 18 / 24 ms to encode and 4 ms to decode, with 67 ms available for a frame. At the real pace of a call, 15 frames a second with rests between them, the same Mac takes 14 / 20 ms and 3 ms: the processor does not speed up for so little work.

Damaged streams: 1,054,890 broken H.264 units, no panic, 21 ms at most for one. A header that claims 16,384×16,384 is refused at once; one that claims 4096×4096 takes 15 MB of memory.

One packet of one size: a picture waits 67 ms, 133 ms in 95% of cases and 333 ms at most. The first one takes 333–733 ms.

Network, simulated with `tc netem` in both directions between each side and a small test relay, 45 seconds each, not our relay. "Late" is the share of packets more than 150 ms behind the median. Two values are the two directions.

| Network | Voice alone, late | Voice beside video on one connection | Voice, video on its own | Video 300 kbit/s, late | Video 500 kbit/s, late |
|---|---|---|---|---|---|
| 25 ms | 0% | 0% | 0% | 0% | 0% |
| 50 ± 10 ms, 1% lost | 2 / 2% | 2 / 0% | 1 / 2% | 6 / 2% | 9 / 14% |
| 75 ± 20 ms, 3% lost | 10 / 15% | 31 / 23% | 10 / 11% | 19 / 18% | 38 / 42% |
| 100 ± 30 ms, 8% lost | 28 / 27% | 29 / 23%, and 38 / 49% never came | 27 / 27% | 23 / 27%, and 47 / 36% never came | 18 / 20%, and 61 / 55% never came |
| 40 ms, 600 kbit/s wide | 0% | 0% | 0% | 0% | 0% |

The same over UDP: nothing late, but at 3% loss 17–18% of the pictures are incomplete. QUIC would need repair of its own to be better.

**Not measured** (for phones see stage 1 below): how fast a call drains the battery, a real camera, a real mobile network, x86 processors, our relay, voice and video in one app.

Without SIMD the picture is the same and the time longer: 6.9–8.7 ms to encode (3.0–4.4 ms with the fast preset) and 0.4–0.8 ms to decode. So the encoder, which sees only our camera, keeps its SIMD. The damaged streams above went through a decoder with SIMD; for one without it see amendment 2.

## Measured in stage 1

Xiaomi Mi MIX 2S (2018, Android 10), the moving clip at the pace of a call, each picture encoded and decoded once on one thread, with SIMD in both. "Late" is the share of pictures not finished before the next one was due.

| Run | Encode, half / 95% | Decode, half | Late |
|---|---|---|---|
| 640×360, 10 minutes, cores chosen by the system | 17–35 / 35–65 ms | 4–8 ms | 0–15% in each 30 seconds, 6% in all |
| 640×360, strong cores | 25 / 42 ms | 6 ms | under 1% |
| 640×360, strong cores, the encoder's fast preset | 26–29 / 33 ms | 3–4 ms | 0% |
| 640×360, weak cores, fast preset | 35–37 / 60 ms | 7–8 ms | 7–14% |
| 352×288, weak cores | 28 / 50 ms | 5 ms | about 1% |

- The Rust encoder is fast enough even here, so the phone's own encoder is not needed. The lower step fits the weak cores.
- Over 10 minutes the speed went down and came back, and the battery went from 35 to 38 °C, partly on a charger. That points to the choice of cores, not to heat.
- So on Android encoding and decoding get a thread each, at a priority that keeps them on strong cores, and pictures that come late move the video one step down.
- This is one phone, without camera, screen drawing or voice. Stage 3 measures the whole call.

## Rejected

- **AV1:** 9 to 10 times slower to encode here, holds frames back and overshoots the bitrate on movement. Its decoder `rav1d-safe` did well (279,635 damaged units, no panic), so AV1 can return once there is a faster encoder.
- **The phone's own decoder:** C and C++ code that would read a contact's bytes. The phone's own **encoder** sees only our camera and may help if phones turn out too slow.
- **QUIC now:** a new open port for every self-hosted relay and a second transport, for a gain only on bad networks.
- **WebRTC (`str0m`):** ADR-098 left it open for its bandwidth control. Two fixed steps do that job here.
- **A variable bitrate:** cheaper, but shows movement to the relay.

## Stages

Each starts after the owner's yes to the one before.

1. **A real phone first:** encoder speed, heat and battery for 10 minutes. If it is too slow, the phone's own encoder comes back for a decision.
2. **Relay, protocol, engine**, with a recorded clip for a camera. Fuzz targets. The VPS measured.
3. **Android**, whose camera needs no new dependency. A new permission, asked at the first press on **Camera**.
4. **Desktop.** Camera access needs a new dependency on each system; it is chosen and shown to the owner then.
5. **Guide, threat model, site, audit.**

## Questions for the owner

1. H.264 Constrained Baseline in Rust, with the patent question as described? *I propose: yes.*
2. A second TCP connection and no QUIC, knowing that video turns itself off on a bad network? *I propose: yes.*
3. Packets of one size, at the price of 180 MB an hour for each camera? *I propose: yes.*
4. No video over Tor in the first version? *I propose: yes.*
5. Rule 9 gets: "The video of a call is decoded only after a press, only from packets accepted by Megolm, only by a Rust codec, and is never recorded. The camera opens only on a press." *I propose: yes.*

## Amendment 1: the watcher says how far they are

Status: **accepted** 2026-12-30.

Section 6 lets the relay tell the sender that the contact is behind. The relay notices too late: the operating systems on the way hold seconds of video before the relay's own queue fills. In the prototype with 8% loss the median delay reached 2–4 seconds. So:

- Every packet in the video room also carries, inside the encryption, the number of the last packet that came from the other side and whether a complete picture is needed. The sender knows how much is on its way.
- With more than about 1.5 seconds on its way the sender pauses. Then the video goes one step down, and if that does not help, off. The relay sees the pause.
- A side whose camera is off sends small packets of one size, 5 a second. That also keeps the connection alive, as voice does. A camera that is turned off says so inside the encryption.
- The relay still drops what waits when a reader is far behind, as a limit on its memory. It has no message for the sender.

The relay learns nothing it did not in section "What the relay learns", except the moments of a bad network, which it sees anyway.

## Amendment 2: what stage 2 settled

Status: carries out what was accepted; the copy of the decoder was the owner's yes of 2026-12-30.

- **The decoder is a copy in `vendor/`.** The encoder's SIMD would also switch on `unsafe` code in the crate it shares with the decoder. The copy is unchanged source under names of its own, with neither SIMD nor `std`.
- **The encoder is built without `std`.** With it, environment variables can make it write files of statistics.
- **The headers of the stream are never sent.** Each side has the two that exist, so a contact chooses neither the size nor the tools of the codec. A picture is one slice, and nothing may follow it.
- **A side is behind** when a packet of ours has not been seen for 1.5 seconds. Pictures that do not fit the packets are left out before encoding, so nothing piles up.

Measured with the engine, the codec and our relay's code on one Mac, in a Linux container with `tc netem` on the loopback (MTU 1500), the moving clip, 50 seconds each, voice beside it. "Late" counts from the camera's moment to the decoded picture. All voice packets but one or two of 832 came each time; how late they were was not measured here.

| Network, each way between a side and the relay | Pictures late, half / 95% | Shown of 750 | What the video did |
|---|---|---|---|
| 25 ms | 115 / 181 ms | 737 | stayed |
| 25 ± 5 ms, 1% lost | 133 / 230 ms | 728 | stayed |
| 38 ± 10 ms, 3% lost | 208 / 411 ms | 718 | stayed |
| 50 ± 15 ms, 8% lost | 442 / 1060 ms | 677 | went one step down |
| 20 ms, 700 kbit/s for everything | 174 / 269 ms | 696 | went one step down |
| 20 ms, 350 kbit/s for everything | 134 ms / 5.4 s | 127 | turned itself off, the voice went on |

The first picture came 0.45–0.53 seconds after **Camera**. Damaged pictures through the decoder without SIMD: 375,360, no panic, 12 ms at most for one.

**Not measured:** our relay on its server, a real camera, x86 processors.

## Amendment 3: the camera of a phone

Status: **accepted** 2026-12-30.

- **Pictures say which way is up.** A phone is held upright, and its camera gives a picture lying on its side. The two sizes stay as they are; bits 2 and 3 of a picture's `kind`, inside the encryption, say by how many quarter turns clockwise the other side turns it before showing. Black bars at the sides would waste two thirds of the picture. No released version sends video yet, so nothing old breaks.
- **The camera works only while the call is on the screen.** When the app goes to the background or the phone locks, our camera goes off and the voice goes on. So Android gets no permission to film in the background.
- **Over the lock screen there is no video:** neither **Camera** nor **Show**, as the name of the caller is not shown there either.
- **A contact's pictures are decoded in the isolated process** of ADR-044, which hands back only pixels of a checked size.
- **The video takes the whole screen**, the buttons are at the bottom (owner, 2026-12-30). **Chat** gives the chat back, with the video small above it. Under a full-screen video no chat is open, so nothing in it counts as read.

Measured 2026-12-30 on a Mi MIX 2S (2018, Android 10): six minutes of a call with both cameras on, over USB to a relay on a Mac, the phone charging, pictures of 640 × 360 both ways.

| | first minute | sixth minute |
|---|---|---|
| Coding one picture, median / 95% / max | 33 / 40 / 49 ms | 35 / 44 / 55 ms |
| Decoding one picture, with the hop to its process | 14 / 19 / 27 ms | 19 / 25 / 35 ms |
| Pictures sent / shown a second | 12.8 / 15.0 | 13.1 / 15.0 |
| Battery temperature | 37 °C | 39 °C, steady from the second minute |

- **The voice does not suffer:** its packets left 59–60 ms apart, at most 71 ms, the same as without video.
- **In a dim room the camera itself went down to 9 pictures a second**, so the app now asks it for a steady 15. Of those about 13 go out: when a picture does not fit the fixed stream, the next is skipped, so that no delay builds up.
- Processor, averaged over the call: about 90% of one core for the app, 33% for the decoder; with voice alone 16%.
- Not measured: battery use, a phone on a mobile network, weaker phones.

## Amendment 4: the camera of a computer

Status: **accepted** 2026-12-30.

**What opens the camera.** Each system's own camera service, called by a small module of ours in the desktop app:

| System | Service | New in the dependency tree |
|---|---|---|
| macOS | AVFoundation | `objc2-av-foundation`, `objc2-core-media`, `objc2-core-video`: the same family as the `objc2` crates already used for the Dock and notifications |
| Windows | Media Foundation | nothing: the `windows` crate is already there for sound, one more feature of it. Loaded only when the camera opens: Windows N has no Media Foundation, and the app must still start there |
| Linux | V4L2 | `linuxvideo` and `uoctl`: Rust only, no C, no build script |

- **The module needs `unsafe`**: these are calls into the system. It is allowed in the camera's files only, as for the tray; `core` and `proto` stay without it. It sees only our own camera, never a byte from a contact.
- **Rejected: `nokhwa`**, the usual crate for this. About 30 new crates, among them `mozjpeg` in C and `bindgen`, which needs clang for every build, and an old generation of macOS bindings.
- **On Linux only cameras that give plain pictures (YUYV)**, which nearly all USB cameras do at 640 × 480. One that gives only JPEG says "this camera is not supported yet": it would need a JPEG decoder here.
- **The system's default camera**, no choice between several yet.
- **When it goes off.** On a computer people look at other windows during a call, so another window in front does not turn the camera off. It goes off when the window is minimised, hidden in the tray or hidden with the whole app (Cmd+H), and when the call ends. Wayland does not tell a program that its window is minimised, and the app does not notice the computer's lock screen: there it stays on, and the guide says so. The mark "Your camera is on" and our own picture show for as long as it is on.
- **The screen** is as on Android: the video fills the window, the buttons are at the bottom, **Chat** gives the chat back. A contact's pictures are decoded in a thread of their own (section 5), not in another process.
- macOS asks for the camera at the first press on **Camera**; the app's `Info.plist` gets the reason.

Checked 2026-12-30 on a Mac in a real call through a local relay, with a virtual camera (Camo): about 15 pictures a second both ways, the voice as without video, the camera off when the window is minimised. **Not checked:** a camera of glass on a Mac, and any camera on Windows or Linux, where the code is only compiled. Both need a live check before a release promises them.

Measured 2026-12-30 through our relay on its server (x86-64, 4 cores): two engines on one Mac with a home connection, a drawn clip of 640 × 360 both ways, 45 seconds.

| | Voice alone (10 s) | With video both ways |
|---|---|---|
| Voice late, half / 95% / worst | 163–179 / 166–183 / 207 ms | 164–180 / 170–186 / 279 ms |
| Voice packets lost | 0 | 0 |
| Pictures shown | | 14.5 a second, 1307 of 1313 |
| Pictures late, half / 95% / worst | | 75–109 / 141–176 / 377 ms |

"Late" is from the moment before packing to the unpacked sound or picture, with one clock; voice also waits for its next 60 ms turn. The relay used about 1% of one core and 1 Mbit/s each way in all, so 20 calls with video would take about 20 Mbit/s each way. Not measured: a mobile network, two sides in different networks, 20 calls at once.

## Amendment 5: each camera has a number

Status: **accepted** 2026-12-30.

Section 1 makes seeing a camera a press for each time it is turned on. An audit found a way around it: if the relay drops the small packets that say "the camera is off", the watcher never hears that it was off, and the next camera shows without **Show**.

- The five free bits of `flags`, inside the encryption, count how often this side turned its camera on during this video, modulo 32. A new number means a new press on **Show**, also when no packet between the two came.
- A step down in quality keeps the number, so it asks for nothing.
- The packets keep their sizes, and the relay learns nothing new. No released version sends video yet, so nothing old breaks.
