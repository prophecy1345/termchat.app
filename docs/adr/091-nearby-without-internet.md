# ADR-091: nearby, without the internet (Android, first slice)

Status: **implemented** in 0.91.0 (accepted by the owner 2026-12-22, questions 1–4 as proposed). Checked on two Android 17 emulators; battery and real routers are still to be measured. Review: [2026-12-22](../security/review-2026-12-22.md). Русская версия: [091-nearby-without-internet.ru.md](091-nearby-without-internet.ru.md). PLAN H1. Builds on [ADR-023](023-anonymous-queues.md) (queues), [ADR-020](020-send-retry.md) (resending), [ADR-030](030-keys-by-someones-word.md) (a repeated envelope), [ADR-012](012-push.md) ("stay connected").

## Context

Today every message goes through the relay. With no internet, or with the relay blocked, two phones on one table cannot talk.

Goal of the first slice: two Android phones on one Wi-Fi network without internet exchange text. The network may be a router with no uplink or the hotspot of one of the phones.

What others have shown:

- **Bridgefy.** A [2021 analysis](https://eprint.iacr.org/2021/214) could track its users, read and forge their messages and draw their social graph. It then adopted the Signal protocol, and a [second analysis](https://www.usenix.org/conference/usenixsecurity22/presentation/albrecht) found holes again: strong message encryption is not enough when the transport, the discovery and the check of the peer are weak.
- **Briar** connects phones directly over Wi-Fi and Bluetooth. It has a transport protocol of its own for that, [BTP](https://code.briarproject.org/briar/briar-spec/-/blob/master/protocols/BTP.md). We may not do the same (rule 1).

What our code sets as limits:

- The app already drops an exact repeat of an envelope: it keeps digests of the last 256 it read (`read_envelopes`). One envelope may arrive by two paths.
- vodozemac keeps at most 40 skipped message keys per chain and 5 receiving chains. If only new messages went nearby while older ones still sat on the relay, the older ones' keys could be lost. Nearby would then lose messages the relay would have delivered.
- An unconfirmed send lives in memory only. After a restart without a network the message becomes "not confirmed before exit".

## Decision

### 1. The same envelopes, another path

The local network carries the same Olm envelopes between the primary devices of two accepted contacts. Encryption, `Inner`, `seq` and the sender check do not change. The relay learns nothing new and needs no update.

In the first slice: text, edits, deletes, reactions, receipts and the service messages of a one-to-one chat. Not in it: groups, documents, linked devices, incognito contacts. All of those still go through the relay when it can be reached.

Incognito contacts are left out on purpose: one device on the network would link two identities.

### 2. The setting

`Nearby` in Settings on Android, off by default (rule 18). While off it opens no port, announces nothing and does not show in chats. It works only with a contact who has it on too.

When turned on, the screen says:

- "Devices on the same Wi-Fi network will see that this phone has termchat.app";
- with Tor on: "Nearby goes directly, not through Tor";
- with a disguise on (ADR-079): "This gives the disguise away on that network".

### 3. Introduced beforehand, inside Olm

While the setting is on, the app sends each eligible contact a new message of level 25:

```
Near { tls_key: [u8; 32], first_day: u32, tags: Vec<[u8; 16]> }
```

- `tls_key`: an Ed25519 public key for this contact and for nearby links only. It is not the identity key. It is random, made by the `ring` library.
- `tags`: 33 random tags, one per UTC day: yesterday, today and 31 days ahead. With a tag we present ourselves to this contact. They are plain random bytes, not derived from a shared secret (ADR-023 turned such a derivation down).
- When fewer than 14 days are left, a new set goes out, over the relay or nearby. The days left are the same in it, so the old set works until the new one arrives. The TLS key stays. After a month without any contact, nearby with that person waits for the next message through the relay.
- Turning the setting off sends `Near` with an empty list. Blocking or deleting a contact deletes their key and tags on our side at once, and our phone no longer answers them.

So nobody can meet for the first time without internet in this slice: it takes an accepted contact with whom `Near` has already been exchanged.

### 4. How the phones find each other

1. A phone listens on a random TCP port and announces it with the system `NsdManager` (mDNS): type `_termchat._tcp`, a random name for every run. No nickname, no fingerprint, no tags.
2. Of two phones, the one with the smaller name opens the connection.
3. It sends exactly 64 tags: today's tags for its contacts, mixed with random filler. The filler stays the same all day, or repeats would show the number of contacts. With more than 64 contacts, recent chats go first and the rest on the next try.
4. The other phone looks for a tag it knows (today, yesterday or tomorrow). None: it closes without a word. One found: it answers with its number. If a stranger names a filler, we begin the same TLS with keys of no one, so trying each place does not count the contacts.
5. Then TLS 1.3 with both sides checked. Each accepts **only** this contact's `tls_key`. The tag merely says which key to expect; TLS proves who it is.

An overheard tag therefore opens nothing: TLS fails without the private key.

### 5. TLS and rule 1

This is ordinary TLS 1.3 from `rustls`, which we already use, with raw keys instead of certificates (RFC 7250), compared with the key received inside Olm. There is no handshake and no combination of primitives of our own. The content stays encrypted by Olm inside TLS too.

TLS is here for two things: a stranger cannot collect the waiting envelopes, and cannot confirm them in the contact's place. Rule 1 says "crypto protocols through vodozemac only". We already use TLS to the relay, but between contacts it is a new use, so it needs an explicit yes (question 1).

No new crate enters the tree: `ring` becomes a direct dependency (it comes with `rustls` today). mDNS is Android's own.

### 6. Exchange and confirmation

- For contacts with `Near` on, the engine keeps sent envelopes in the encrypted state until the contact confirms them or 14 days pass (as long as the relay keeps them). At most 200 per contact, making room from those the relay already took. When 200 wait for both paths, newer messages stay queued behind them.
- Each side says what it has: for each Olm session the highest `seq` and the list of missing ones. `core` already counts them. What is lacking goes from oldest to newest. This settles the skipped keys, those of group keys too, which travel by another queue. (The proposal had digests of envelopes: they would not have seen group keys.)
- The receiver confirms an envelope only after saving it to disk, as with the relay today.
- **An envelope confirmed nearby does not go to the relay.** The relay never learns of that message. Copies for linked devices go through the relay as today.
- If the confirmation is lost, the same envelope also arrives through the relay and the receiver drops the repeat.
- If even one envelope before a new message is neither with the contact nor kept (say, a piece of a document still on the relay), the message waits for the relay. Waiting beats losing the document. (The proposal allowed 30, but a few answers back and forth would push the keys out even with one.) What the relay lost for good holds nobody up: it keeps the order, so any later message through it shows that.
- While the relay cannot be reached a new document is not encrypted and waits, and texts go on.
- With the phones side by side and the internet on, a message goes nearby first. Not confirmed within 3 seconds, it goes through the relay too.
- After a restart without a network the kept envelopes go out again byte for byte. For such contacts "not confirmed before exit" no longer happens.

### 7. What a person sees

- In the chat header, while the link is up: "nearby".
- A message taken by the contact's phone nearby gets the usual "sent" mark; "delivered" comes with ADR-041.
- A message that went from phone to phone has a small mark of two phones, on both of them (H2). One that came by the relay has none. The mark lives in memory only and is gone once the app is locked or restarted: the state on disk does not say when two people were in one place. It does not say that the relay never had the message: one that waited there and then came nearby has the mark too.

### 8. When it works

The app is unlocked and open, or "stay connected" is on. A locked app does not listen: it has no tags or keys in memory. No new kind of foreground service is needed. How mDNS behaves in Doze on real phones is measured before release.

### 9. Android permissions

The app targets SDK 37. Android 17 requires [`ACCESS_LOCAL_NETWORK`](https://developer.android.com/privacy-and-security/local-network-permission): the system asks for access to "nearby devices". We ask only when the setting is turned on. On Android 8.1 to 16 `INTERNET` is enough. **We never ask for location** (rule 14).

### 10. Limits

- We connect to and accept only local network addresses (private, link-local, ULA). Otherwise a forged mDNS announcement could send the phone out to the internet past Tor. On Android the socket is also tied to the Wi-Fi the phone was found on; if that fails, nothing is sent.
- Before TLS: 5 seconds, at most 8 connections at once, at most 2 from one address. Frames have a size limit, as at the relay, and a contact's envelopes are taken at 5 a second after a burst of 300, however often they reconnect.
- Every frame parser gets negative tests and fuzzing (rule 4).

## Wi-Fi Direct: the second slice

It is needed where there is no shared network. Since Android 10 an app can set the name and password of a group itself. They can be handed over in `Near` beforehand, so the phones need not search for each other on the air.

I propose a separate amendment after the first slice:

- before Android 13 Wi-Fi Direct requires the **precise location** permission, so Android 13+ only (`NEARBY_WIFI_DEVICES` with `neverForLocation`);
- an emulator is not enough, it takes two real phones of different makes;
- we must check whether the system shows the phone's name on the air.

Until then the hotspot of one phone helps where there is no router: to the app it is an ordinary local network.

## Metadata, honestly

Without internet the relay sees nothing. Whoever is near does see:

- **anyone on that network:** that the phone has termchat.app with Nearby on, its address on the network and the time;
- **whoever listens to the traffic** (open Wi-Fi, the router's owner): that two phones know each other, when they talk and how much;
- **whoever listens in two places on one day:** can recognise the same phone by the day's tags. Tomorrow's tags differ;
- **whoever overhears a tag and connects with it:** sees that pair's public `tls_key` before being refused. The key is random and names nobody, but it stays the same, so doing this again on another day recognises the pair;
- **whoever gets in the middle:** learns that the two know each other and can cut the link. They cannot read, forge or confirm anything;
- **the contact:** that you turned Nearby on and that you are near right now.

Whoever fears being found in this very room should not turn Nearby on. The screen and the threat model will both say so.

The state of an unlocked phone additionally gives away the `Near` keys, the tags and up to 200 envelopes per contact. The envelopes cannot be read without the Olm keys. Keys, tags and envelopes stay out of backups (ADR-087).

## Rejected

- **Plain TCP with tags, no TLS:** simpler, but an overheard tag would let a stranger collect ciphertext and confirm other people's messages.
- **A protocol of our own, like Briar's BTP, or tags derived from a shared secret:** home-made cryptography (rule 1).
- **A small relay inside the phone:** queues and tokens are too much for two devices side by side, and they do not prove who the contact is.
- **A separate Olm session for nearby:** it settles the skipped keys, but every message is encrypted twice, and `seq` and repeats would need new handling.
- **Announcing a nickname or fingerprint to find each other faster:** gives the identity away to the whole network.
- **Google Nearby Connections:** a closed Google library, impossible on F-Droid.
- **Bluetooth, LoRa, passing messages through other people's phones:** later, each with its own ADR.

## What changes

- `proto`: `Body::Near`, level 25. Older apps skip it.
- `engine`: the envelope store, the exchange of numbers, TLS over a given socket, the choice of path.
- `ffi` and Android: the setting, the permission, `NsdManager`, the "nearby" line.
- `relay`, desktop, terminal: no change.
- Documents: threat model, protocol, Android guide (EN/RU).

Order: (1) `proto` and the engine, tested with two engines and no Android; (2) Android and emulators; (3) two real phones, battery and Doze measured; (4) security review and release.

## Acceptance

Tests, each failing without its safeguard:

- the relay is off: two engines exchange messages, an edit and a reaction; the relay comes back, there are no repeats and no "missing", and what was confirmed nearby never went to it;
- 60 messages wait on the relay and the phones meet without internet: all arrive, in order;
- a document still on the relay arrives whole after a nearby meeting;
- a restart without a network neither loses nor repeats messages;
- a stranger with an overheard tag gets no envelope and can confirm nothing; the same with a wrong TLS key;
- a blocked, a deleted and an incognito contact get no link;
- a public address in an mDNS announcement is not dialled;
- with the setting off the port is closed, nothing is announced and no `Near` is sent.

Live check: two phones in airplane mode with Wi-Fi on and a hotspot on one of them. Whether a hotspot works in airplane mode depends on the phone.

## Questions for the owner

1. **TLS 1.3 with keys handed over inside Olm** (section 5): do you agree to this use of TLS under rule 1? I propose yes. Without it we do not build this slice.
2. **What is confirmed nearby does not go to the relay** (section 6)? I propose yes: less metadata.
3. **Wi-Fi Direct as the second slice**, with the local network and hotspot first? I propose yes.
4. **Never ask for location**, even if that leaves Android 12 and older without Wi-Fi Direct? I propose yes.
5. Do you have **two real Android phones** for the check, and which versions?
