---
title: "What an end-to-end encrypted chat still tells the server"
description: "I run a relay for an encrypted messenger. Here is the whole database row it keeps for a queue, and what I could still work out from it, from connections and from a clock."
date: 2026-12-23T09:46:00Z
lang: en
draft: true
---

I run a server that passes encrypted messages between people. If someone carries it out of the data centre tonight, this is the table they will want to see first. The comments are mine, the columns are [the real ones](https://github.com/prophecy1345/termchat.app/blob/v0.92.0/crates/relay/src/db.rs#L30-L43):

```sql
CREATE TABLE queues (
    recv_id BLOB PRIMARY KEY,      -- 16 random bytes: the owner reads with it
    send_id BLOB NOT NULL UNIQUE,  -- 16 other random bytes: others write with it
    token_hash BLOB NOT NULL,      -- SHA-256 of the owner's secret
    created_at INTEGER NOT NULL,
    last_seen INTEGER NOT NULL,
    push TEXT,                     -- where to send an empty wake-up
    fallback_key BLOB,             -- a public key, to start a session with
    fallback_sig BLOB,
    fallback_used INTEGER NOT NULL DEFAULT 0,
    grp BLOB REFERENCES groups(id) ON DELETE CASCADE,
    envelopes INTEGER NOT NULL DEFAULT 0,
    bytes INTEGER NOT NULL DEFAULT 0
);
```

There is no user column, because the server has no users. Next to it sit the messages nobody has picked up yet, still encrypted, for two weeks at most.

IP addresses and connections stay in memory and are not written down. But that is a promise about my server, and you should not have to rely on it. So let's assume I break it, write everything down and get curious. What could I work out?

## The part encryption leaves out

End-to-end encryption settles who can read a message. It says nothing about who can see that there was one.

Picture a week in which somebody writes to a clinic for the first time, then to their sister at one in the morning, then to a lawyer. You have not read a word, and you already know the story. A server that carries messages from one account to another gets that story as a side effect of doing its job: it has to know where to put each message, and it usually knows who handed it over.

Mine did too. Until November every connection to it signed in with a user's key, and every envelope had the recipient's key written on it. I could not read anything, and I could have drawn everybody's circle of friends.

## An address without a person

A server has to know where to put the bytes. It does not have to know whose place that is. [SimpleX](https://simplex.chat/) showed that a messenger can run on queues alone, with no accounts, and the relay behind termchat.app now works on the same idea.

For every contact your app asks the relay for a new queue and gives its write address to that contact inside an encrypted message. They do the same for you. Nobody signs in. Whoever knows the write address may write; whoever has the secret token may read. What travels between them is this:

```rust
pub struct Envelope {
    pub version: u16,
    /// 0 = pre-key, 1 = normal
    pub olm_type: u8,
    pub body: Vec<u8>,
}
```

No sender, no recipient. Both names are inside `body`, where the receiving app checks them after decrypting. How two people meet and swap addresses is in [an earlier post](/blog/anonymous-queues/). This one is about what is left on my side.

## What one connection gives away

Your app keeps a separate connection for each contact. On it, it reads the queue that contact writes to, and writes to theirs. So if both queues live on my relay, I can see that queue A and queue B are two ends of one conversation. No statistics needed: it is the same socket.

What I do not get is the next step. Your conversation with your sister and your conversation with the lawyer arrive on two connections that do not mention each other. The social graph is still there, but it has been cut into single lines, and a pile of single lines is not a map.

Several things can glue it back together:

- **Your IP address.** Without Tor all your connections come from one place, and the lines meet there again. With Tor on, each contact gets a circuit of its own, and after an unlock your contacts' connections come up scattered over half a minute instead of all at once.
- **One connection for everything.** The app has that setting for people who care more about battery. It is off by default, and with it on I see all your queues side by side.
- **A push server of your own.** The `push` column holds an address for wake-ups, a different one for every queue. If they all point at a domain only you use, the domain gives you away.

If your contact's queue is on somebody else's relay, I lose even the pair. Your app opens one connection to me and another to them, and each of us holds one end. To join them we would have to compare notes.

## The clock

The one thing I cannot stop seeing is time. A packet arrives when it arrives.

Take the two check marks that say "delivered". They are encrypted messages like any other, and I cannot tell one from a short text. But they have a rhythm: something lands in a queue, and up to half a minute later something small goes back. That tells me a device was on, even though its owner did not touch it. The app waits a random 5 to 30 seconds and sends marks for several messages together, which blurs the moment and leaves the rhythm. You can switch delivery marks off. "Read" marks tell more, roughly when you opened the chat, so they start off.

Now give me a month. Two of those single lines that always go quiet at the same hour, wake up at the same hour and miss the same weekend probably belong to one person. Tor does not help here, because I am not looking at addresses, only at a calendar. It is a guess, and it gets better the fewer people use the relay: hiding needs a crowd.

What does break it is a mixnet, a network that holds messages back, shuffles them and sends fakes in between. The price is delay, traffic and battery, and termchat.app does not have one.

## Size, and groups

Every message is padded before encryption to 512, 4,096 or 16,384 bytes, so "ok" and a couple of sentences look the same to me. A document still looks like a document, because it is a long run of the largest ones. Above 1 MiB it goes in 64 KiB pieces, a size nothing else uses, so I know that a big file is on its way and roughly how big.

A group is one address to write to and up to 32 queues to read from. The `grp` column ties them together, so I know how many devices are in the group, when each of them reads and which one just posted. When someone joins or leaves there is a burst of new keys, and I can see that something changed. The group's name, the member list and who runs it are encrypted.

## Not knowing has a price

If I do not know who wrote, I cannot ban them. A report reaches me as text without an author. What works instead is blocking: your app deletes the queue that person was writing to, and their messages have nowhere to go. That turned out better than a ban, because it does not wait for me.

New queues were harder. Over Tor everybody looks like the same visitor, so one person making thousands of queues could use up the allowance for all. I cannot single them out. So past 200 new queues an hour over Tor, the relay asks for a small puzzle for each one, the same [Equi-X](https://gitlab.torproject.org/tpo/core/arti/-/tree/main/crates/equix) that Tor uses to protect onion services. It should take about a second on an ordinary phone, once in a while. For someone who wants a hundred thousand queues it is roughly a day of work for one processor core.

## The message I never see

The best metadata is the kind that never reaches a server. Since 0.91 two Android phones on the same Wi-Fi can pass their texts directly, even with the internet down. When the other phone confirms a message that way, it does not go through me, and I do not know it existed. (Copies for your linked devices still do.)

The price moves to the room you are in: whoever runs that Wi-Fi sees that the two phones talk, and when. It is off until you both turn it on.

## Ask for the row

"End-to-end encrypted" answers one question about a messenger. Here are three more I would put to any of them, mine included. What does the server have to store to deliver a message to me? What does it learn from a single connection? And what could it guess after watching the clock for a month?

For termchat.app the long answer is in the [threat model](/threat-model/), and the design with the options I turned down is in [ADR-023](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/023-anonymous-queues.md). The relay is a single Rust binary, so you can also [run it yourself](/self-host/). Then the one watching the clock is you.
