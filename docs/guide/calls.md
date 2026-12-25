---
title: "Voice calls in termchat.app: turning them on, answering, what the relay sees"
description: "Experimental end-to-end encrypted voice calls between two contacts in termchat.app: how to turn them on, call and answer on the desktop and Android, Tor, and what a call reveals."
---

# Voice calls

Русская версия: [calls.ru.md](calls.ru.md).

From 0.96.0 two contacts can talk by voice. Calls are experimental and off by default: until you turn them on, nothing about them shows and nobody can call you. There are no group calls and no video. To leave a message instead: [Voice messages](messages.md#voice-messages).

## Turn them on, both of you

- **Desktop:** settings, **Contacts and devices**, **Voice calls**.
- **Android:** ⋮ → **Settings → Security → Voice calls**. Android asks for the microphone and for notifications, which is how the phone rings.
- **Terminal:** **Ctrl+P**, **s**, the **security** tab, **voice calls**. The terminal app has no sound: it shows who calls and lets you decline. Talk in the desktop app or on Android.

Your accepted contacts are told that you take calls, nobody else. This goes along with your next message to them, or by itself a little later. With several devices, turn calls on on your main device too: it is the one that tells your contacts.

## Call and answer

- **Call** is in the chat with a contact who has calls on too. If it is not there, one of you has not turned calls on yet, or has an older version.
- It rings for 45 seconds on all devices where the contact has the app open, unlocked and connected. The first one to answer takes the call. A locked app cannot ring: it has no keys and does not know who calls. You find **missed call** in the chat later.
- **Terminal:** a card in the corner says who is calling. **F12** or a click on it declines, and so does `/decline` in the message box. With `--plain` the call is announced as a line, and `/decline` declines it.
- Declining stops the ringing on all your devices.
- **Mute** turns your microphone off. The app keeps sending packets of the same size, so nobody on the network can tell.
- Do not disturb and a muted chat hold for calls too: no ringing, only **missed call**. A stranger or a blocked contact can never make it ring.
- The app does not lock itself while you talk. Afterwards one line stays in the chat, such as `call, 4 min`. Nothing is recorded.
- On an Android lock screen a call says only **Incoming call**, without the name.

## If it does not work

- **No sound on macOS:** the system asks for the microphone at the first call. Allow it, or turn it on later under **Privacy & Security → Microphone**.
- **Linux:** the desktop app needs `libasound.so.2` to start, with calls off too. Nearly every desktop has it; the package is `libasound2` (`libasound2t64` on newer Debian and Ubuntu) or `alsa-lib`.
- **The voice stutters:** it goes over TCP, so a poor mobile connection is heard at once. About 3% of lost packets is audible, at 8% a call is no use.
- **Over Tor** a call works, about half a second late. With Tor on, a call never goes around it. Now and then a Tor circuit gets stuck and the call ends with **no connection**: call again. Turning Tor on or off during a call ends the call.
- **"no connection":** the relay of the one who calls has to carry calls. Your own relay needs 0.96.0 or later, and its operator can [turn calls off](../self-host.md).
- **Only missed calls, never a ring:** check the clocks of both devices. If they differ by over a minute, a call does not ring.

A call takes about 21 MB an hour each way.

## What a call reveals

The voice is end-to-end encrypted with keys made for that one call, which exist only in memory. It always goes through the relay, never directly, so your contact does not learn your IP address.

The relay learns more from a call than from messages: that two addresses had a call, when, and for how long. It does not learn who you are, what you say, or who speaks when. Turn Tor on to hide your address from it. The other person can always record you with another device. All of it is in the [threat model](../threat-model.md).
