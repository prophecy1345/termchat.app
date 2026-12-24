---
title: "The USB stick that arrives before the server"
description: "termchat.app 0.94 can put your waiting messages into an encrypted file and send them by pocket. Writing the file was easy. The trouble starts when the stick overtakes messages that are still on the relay."
date: 2026-12-23T21:42:00Z
lang: en
---

You and a friend are in two places with no network between them. No internet, no common Wi-Fi, too far for a phone's hotspot. But somebody is going there this afternoon, and that somebody has pockets.

In 0.94 this is a way to send messages. You open the chat, choose **Save messages to a file** and pick the USB stick. Your friend opens the file in their termchat.app, and the messages appear in the chat as if they had come over the network. The answer comes back the same way, whenever somebody is coming back.

I expected this to be a small job. The app already keeps every message encrypted until the other side confirms it, because [nearby](/docs/android/#nearby-without-the-internet) needs that. So take those messages, put them in a file, done. Then I thought about what happens when the stick is faster than the server.

## Forty keys

Say on Monday you send your friend 45 messages. The relay takes them and holds them, since your friend is offline. On Tuesday your own internet goes down. You remember there was something about USB sticks, turn it on, write three more messages and send those by stick. Your friend opens the file. Message 46 is here, and messages 1 to 45 are still on the relay.

Every message in a chat has a key of its own. The receiving app works them out in order, one from another, and forgets each after use, so that a stolen phone does not open old messages. To read number 46 it has to step over 45 keys and put them aside for later. The library we use for encryption puts aside 40. The oldest ones are dropped, and when the relay finally delivers those messages, there is nothing left to open them with.

Over a network this almost never comes up, because messages arrive more or less in order. A stick is a very slow network with one enormous packet, and it can easily come first.

## Try it on a copy

So the app does not read the file right away. It makes a copy of the chat's keys, opens the messages on the copy and looks at what was skipped. If nothing is missing, it reads the file for real. If something is, the copy goes in the bin, nothing has changed, and you get a question:

> 45 earlier messages have not come from Anna yet. Opening this file now may lose them.

**Wait** is the default. Go online once, let the relay hand over what it has, then open the same file: nothing is lost. **Open anyway** is there for the person whose relay is blocked and will stay blocked. For them three messages today are worth more than a few old ones that may never come.

Asking the sender would not help, by the way. The sender does not know what the relay has delivered. Only the person holding the stick can tell.

## A lost stick loses nothing

Saving a file does not mark anything as sent. A stick can fall out of a pocket, so your messages keep waiting until your friend's app says it has them. That word comes back in the file they send you, encrypted like everything else, or over the network if it returns first.

Until then every new file holds everything that is still unconfirmed. Lost the stick? Save another. Found the old one a week later? Open it, nothing doubles. And when the internet is back, what was confirmed by file and had not gone to the relay yet does not go there at all. It never learns those messages existed. (Copies for your linked devices still go through it.)

They are small, too. The shortest message takes 580 bytes, and the app refuses a file above 1 MiB. The biggest one allowed would still fit on a floppy disk, if you have kept the drive.

## If somebody else picks it up

The file has a random name, something like `3f9a1c07.pack`, and no name or key of a person in it. The messages are the same end-to-end encrypted ones that go through the relay, so the finder cannot read them, and the person carrying them cannot either, or change them, or add one.

What the finder does see: that it is a file from termchat.app, how many messages are in it, about how long they are, and when it was written. Whoever takes the stick from somebody's hands also knows whose hands they were. And a file deleted from a USB stick can often be brought back, so on a bad day destroy the stick.

There is no password on the file. The content is encrypted already, and a password would be one more thing to agree on in advance, with somebody you cannot reach.

## Before you need it

It is off until you turn on **Carry messages by hand** in the settings, both of you. Do it while you still have a network: from then on the app keeps a copy of what it sends until it is confirmed, and what the relay took earlier is not in the file. You also need to have written to each other before, so a stick cannot introduce two strangers.

It works in the terminal, the desktop app and on Android, in any combination, and carries texts between two people. Documents are the obvious next thing, a stick suits them well. (Added on 24 December: from 0.95.0 they go along, up to 25 MiB each.)

The steps are in the [guide](/docs/settings/#messages-carried-by-hand), and the design with the options I turned down is in [ADR-097](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/097-messages-carried-by-hand.md).
