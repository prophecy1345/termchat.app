---
title: "Voice and video calls in termchat.app: turning them on, answering, what the relay sees"
description: "End-to-end encrypted voice and video calls between two contacts in termchat.app: how to turn them on, call and answer on the desktop and Android, the camera, Tor, and what a call reveals."
---

# Voice and video calls

Русская версия: [calls.ru.md](calls.ru.md).

From 0.96.0 two contacts can talk by voice. Calls are off by default: until you turn them on, nothing about them shows and nobody can call you. From 0.104.0 each side can also turn a camera on during a call: [Video](#video). There are no group calls. To leave a message instead: [Voice messages](messages.md#voice-messages).

## Turn them on, both of you

- **Desktop:** settings, **Features**, **Voice calls**.
- **Android:** ⋮ → **Settings → Features → Voice calls**. Android asks for the microphone and for notifications, which is how the phone rings.
- **Terminal:** **Ctrl+P**, **s**, the **features** tab, **voice calls**. The terminal app has no sound: it shows who calls and lets you decline. Talk in the desktop app or on Android.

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

## Video

Off by default, with a switch of its own, which shows once calls are on.

- **Desktop:** settings, **Features**, **Video in calls**.
- **Android:** ⋮ → **Settings → Features → Video in calls**.
- **Terminal:** no video. If the terminal app is your main device and you talk on another one, turn on **video in calls** there too (**Ctrl+P**, **s**, **features**): the main device is the one that tells your contacts.

A call always starts as voice. Then:

- **Camera** turns yours on, **Camera off** turns it off. "Your camera is on" and your own picture show for as long as it is on. If there is no **Camera** button, one of you has not turned video on, has Tor on, or has an older version.
- When the other side turns theirs on, you read "Name turned the camera on". Nothing is shown or decoded before you press **Show**. **Hide** stops it.
- The video fills the window, with the buttons at the bottom. **Chat** gives the chat back, with the video small above it. **Full window** (on Android **Full screen**) makes it large again.
- **Android** uses the front camera, only while the call is on the screen: leaving the app or locking the phone turns it off, and the voice goes on. There is no video over the lock screen.
- **Desktop:** the camera goes off when the window is minimised or hidden in the tray, not when another window covers it. On Linux with Wayland a program is not told that its window is minimised, so there the camera stays on. The app does not notice the lock screen of the computer either: press **Camera off** before you walk away. It is the system's default camera; there is no choice between several yet.
- Nothing is recorded.

A camera takes up to 180 MB an hour, sent by one side and received by the other: with both on, up to 360 MB an hour for each of you.

## If it does not work

- **No sound on macOS:** the system asks for the microphone at the first call. Allow it, or turn it on later under **Privacy & Security → Microphone**.
- **Linux:** the desktop app needs `libasound.so.2` to start, with calls off too. Nearly every desktop has it; the package is `libasound2` (`libasound2t64` on newer Debian and Ubuntu) or `alsa-lib`.
- **The voice stutters:** it goes over TCP, so a poor mobile connection is heard at once. About 3% of lost packets is audible, at 8% a call is no use.
- **Over Tor** a call works, about half a second late. With Tor on, a call never goes around it. Now and then a Tor circuit gets stuck and the call ends with **no connection**: call again. Turning Tor on or off during a call ends the call.
- **"no connection":** the relay of the one who calls has to carry calls. Your own relay needs 0.96.0 or later, and its operator can [turn calls off](../self-host.md).
- **Only missed calls, never a ring:** check the clocks of both devices. If they differ by over a minute, a call does not ring.

- **The camera went off by itself:** the network could not carry it. The picture first gets smaller, then the camera goes off and the voice goes on. Video needs a better connection than voice: at 3% of lost packets about a fifth of the pictures come late, at 8% it is of no use.
- **"the video ended" soon after Camera:** the device the other side answered on may have video off, or the relay of the one who called does not carry video. Your own relay needs 0.104.0 or later.
- **The camera does not open on a computer:** the app says why. On macOS allow it under **Privacy & Security → Camera**, on Windows under **Privacy & security → Camera**. On Linux your user may have to be in the group `video`, and a camera that gives only JPEG pictures is not supported yet. The camera has not been tried on a real Windows or Linux computer yet: if it fails on yours, [tell us](https://github.com/prophecy1345/termchat.app/issues).

A call takes about 21 MB an hour each way, without video.

## What a call reveals

The voice and the video are end-to-end encrypted with keys made for that one call, which exist only in memory. They always go through the relay, never directly, so your contact does not learn your IP address.

The relay learns more from a call than from messages: that two addresses had a call, when, and for how long. It does not learn who you are, what you say, or who speaks when. Turn Tor on to hide your address from it; there is no video then.

With video it also learns that there is video, when each camera goes on and off, and which of two picture sizes is in use. It does not see the picture, or whether anything moves in it: every packet has the same size, whatever the camera sees. The other person can always record you with another device. All of it is in the [threat model](../threat-model.md).
