---
title: "A call where silence weighs as much as speech"
description: "termchat.app 0.96 has voice calls. The voice was encrypted from the first day. Hiding when you speak, who you call from and what you said while muted took longer."
date: 2026-12-25T13:31:11Z
lang: en
---

Say nothing for a minute in a termchat.app call, and your app sends exactly as much as if you had been talking the whole time. Press **Mute** and it still does. That looks like waste, and it is there on purpose.

In 2008 a group of researchers took encrypted internet calls and looked only at the sizes of the packets. They could not decrypt a thing. But the codecs of the time saved bandwidth by spending more bytes on some sounds than on others, and encryption hides what is in a packet, not how big it is. From the sizes alone they could pick out [phrases they were looking for](https://www.cs.unc.edu/~fabian/papers/oakland08.pdf).

So in 0.96, where two contacts can talk for the first time, every packet is the same size. One leaves every 60 milliseconds, with a word in it or with nothing. The price is about 21 MB an hour each way, whether you chat or both listen to the rain.

## No shortcut between you

Most apps try to connect two callers directly. It is faster, and it also tells each of you the other's IP address, which often means the city and the provider. For an app where you are a nickname and a key, that felt wrong.

Here a call always goes through the relay, and there is no switch for a direct one. Your contact does not learn your address. The relay does learn something, more than it learns from messages: that two addresses are in a call, when it started and how long it lasts. Not who you are, not a word, and not which of you is speaking, because the packets look alike. If that is too much, turn Tor on, and the call goes over Tor.

The price is time. In my tests, with recorded speech on one computer and simulated networks, a decent connection came to about 150 to 200 milliseconds from mouth to ear. Over real Tor it was a little more than half a second. You get used to waiting for the other to finish, like on an old satellite line. On a mobile connection that loses 8% of its packets, a call is no use at all.

## Keys for one conversation

Each call gets new keys, made when it starts and sent through the chat you already have, where you may have compared safety numbers. They stay in memory and are wiped afterwards. Somebody who recorded the encrypted packets and takes your phone a week later finds no key to open them with.

At least that was the plan. A review before the release found that the key itself was wiped, but copies of the message that brought it stayed behind in freed memory. Now those go too, and the same fix covers the keys of groups and documents.

## The word you said on mute

The reviews found one more that I keep thinking about. You mute yourself, say something to a person in the room, and unmute. The app threw away what the microphone heard in between, but sound comes in small pieces, and the last piece was still on its way. Up to 60 milliseconds of what you said on mute could leave with the first packet after it. That is not a sentence. It is still something you thought nobody heard.

Now everything touched by the mute goes in the bin, including what the sound card has not handed over yet. If your first syllable after **Unmute** is missing, that is why.

There were a dozen findings in three rounds, all fixed. The list is in [the review](https://github.com/prophecy1345/termchat.app/blob/main/docs/security/review-2026-12-25.md).

## Off until you both turn it on

Calls are off until you turn them on, both of you: on the desktop under **Contacts and devices**, on Android under **Security**. Until then there is no button, and nobody can ring you. The terminal app has no sound, so it shows who is calling and lets you decline.

It rings only while the app is open, unlocked and connected. A locked app has no keys, so it cannot know that somebody is calling. You find a missed call later.

Before the release I tested with recorded speech and on an Android emulator. Update, December 26: calls now also work between two real Android phones, so they are no longer marked experimental. What I have not tried: a Bluetooth headset, an echoing kitchen. So keep another way to reach each other for anything important, and if a call sounds bad, [tell me](https://github.com/prophecy1345/termchat.app/issues) what you were using. That is the part I cannot find out alone.

How to turn them on is in the [guide](/docs/calls/), and the design with the options I turned down is in [ADR-098](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/098-voice-calls.md).
