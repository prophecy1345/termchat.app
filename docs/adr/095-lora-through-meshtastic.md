# ADR-095: LoRa, through a Meshtastic board

Status: **accepted and implemented** 2026-12-23, for 0.93.0 (all five questions as proposed; what came out differently is in [Changed while building](#changed-while-building)). Never tried on a real board. Русская версия: [095-lora-through-meshtastic.ru.md](095-lora-through-meshtastic.ru.md). PLAN H9. Follows part 2 of [ADR-094](094-nearby-on-computers.md): the owner wants it built without waiting for boards, with tests for what must work. Builds on [ADR-091](091-nearby-without-internet.md) (the store of kept envelopes) and [ADR-030](030-keys-by-someones-word.md) (a repeated envelope).

## Context

Two contacts are kilometres apart, without internet. Each has a computer or a cyberdeck with a [Meshtastic](https://meshtastic.org) board. They want to write short texts to each other.

The numbers that decide the design:

- Our shortest envelope is **580 bytes** (a text of up to 400 Latin or 200 Cyrillic letters). A board carries about 230 bytes in a packet, so three packets, over **5 seconds on the air** in the default mode.
- In Europe a node may transmit 10% of an hour.
- Packets get lost, repeated and reordered. That is normal there.

We have no boards. But the makers publish [`meshtasticd`](https://hub.docker.com/r/meshtastic/meshtasticd), the same firmware for Linux, and it runs **without a radio** (`--sim`). Tried on 2026-12-23 with version 2.7.26: two such nodes passed our packets to each other. Packets of up to 227 bytes arrived whole, and the firmware refused 232 and 233, although its documentation allows 233. A full packet took 2.1 seconds, as the formula says. So everything except the radio waves can be tested, by us and in CI.

## Decision

### 1. The same envelopes, a third path

A message is encrypted once, by Olm, as today. Nearby goes first, then the relay. LoRa is used only when neither can be reached, for 30 seconds or more.

Goes over LoRa: texts that fit the smallest envelope, edits, deletes and reactions in a chat of two. Does not: longer texts, documents, groups, incognito contacts, linked devices, receipts. They wait for the relay, and the message box says when a text is too long for the radio.

**Only ordinary Olm messages, never the first ones of a session.** Those carry the sender's permanent key in the open, and it would be heard kilometres away. So both must have written to each other before over the relay or nearby.

What was sent by radio stays in the store of ADR-091 and also goes to the relay once it can be reached. The reader drops the repeat, as today. An unproven word "it arrived" can therefore never lose a message (section 4).

### 2. The packet

One frame in one Meshtastic packet, port 256 ("private applications"):

```
Part { id: u32, index: u8, count: u8, data }   // up to 200 bytes of the envelope
Want { id: u32, missing: u8 }                  // these parts did not come
Got  { id: u32 }                               // all parts are here
```

A version byte goes first. `id` is random for every message. A frame has no name, key or tag of a person.

**To everyone, not to a number.** Meshtastic writes the sender's and the receiver's numbers on every packet, unencrypted. We send to "everyone", so a listener sees who transmits, not to whom.

**Whom is it from?** The reader puts the parts together and tries the Olm sessions of its LoRa contacts, one by one. The right one opens it; the rest fail and change nothing. Radio is slow enough for this to cost nothing. No tags are needed.

### 3. Agreed beforehand, inside Olm

A new body of level 26, between primary devices of two accepted contacts:

```
Lora { on: bool, have: Vec<NearHave> }
```

`on` tells the contact that the setting is on. It goes over the relay or nearby, when the setting changes. `have` is the list from ADR-091: what this side has read.

### 4. Two kinds of "it arrived"

`Got` and `Want` are plain, and anyone can forge them. So they decide little:

- `Want`: the parts are sent again, at most 3 times for one message;
- `Got`: we stop repeating on the radio. The message is shown as "sent by radio", **not** as delivered, and still waits for the relay.

The real confirmation is `have`, inside Olm. It costs 5 seconds of air, so it goes after every 10 messages, or 10 minutes after the last one. Only then does a message leave the store and need no relay.

vodozemac keeps 40 keys of skipped messages. So at most **20** messages go out without a real confirmation, and the rest wait. Otherwise someone who jams the radio and forges `Got` could make old messages unreadable for good.

No answer at all: the message is sent again after 2, 5 and 15 minutes, then waits until something is heard from that contact.

### 5. The air

- One message at a time; the next one starts after `Got` or after giving up.
- At most 6 minutes of air an hour by our own count, also where the law allows more. The board itself keeps to the law of the region set in it.
- Random pauses before each `Got` and `Want`, or everyone answers at once.

### 6. The board

- **Two ways to connect:** by USB, and over TCP, port 4403: a board on Wi-Fi, or a radio module on a Raspberry Pi with `meshtasticd`. TCP only to this computer and to local addresses.
- **Dependencies.** The messages of the board are protobuf: `prost`, which vodozemac already brings, with the few fields we need written out. USB needs `serialport` (MPL-2.0) and three small crates with it: `unescaper`, and on macOS `io-kit-sys` and `mach2`. Computers only.
- **We never change its settings.** Region, channel, name and power are set in the Meshtastic app.
- **Not on the public channel.** Boards come with a channel whose key everybody knows. There everyone would see "termchat.app is here" and would have to repeat our packets. The board tells us its channels; we use the first one with a key of its own, and if there is none, we say how to make one and send nothing. Two contacts set the same channel once, for example by its QR code in the Meshtastic app.
- **It gives away the place.** A board with GPS sends its position to the network by default. If ours reports one, the settings show a warning. We do not read or keep it for anything else (rule 14).

### 7. What a person sees

`LoRa radio` in the settings of the terminal and desktop apps, off by default (rule 18), marked **experimental**: "Not tried on real boards by us. Tell us how it went." When turned on, it asks for the USB port or the address and shows what section "Metadata" says.

In the chat: "radio" in the header while the board is connected and the contact has the setting on; "radio" beside a message that went or came that way, in memory only, as with nearby; and how long the next message still waits for the air.

Android needs Bluetooth to a board. That is a separate slice.

## Metadata, honestly

LoRa shows more than nearby and more than the relay. Within kilometres anyone with a receiver learns:

- **that this board transmits, when and how much.** Its number stays the same and belongs to the board;
- **where it is.** A transmitter can be located by direction finding; that takes equipment, not access to our app;
- **who may be talking to whom,** by the timing: one transmits, another answers. The number of the receiver is not there, but on a quiet channel that is a small help;
- **with the key of the channel:** also that this is termchat.app, and which packets belong to one stretch of a conversation, by the open part of Olm messages. Not the text, the names or the keys of people.

Anyone can jam the radio, send forged `Got`, or fill the air. That delays messages. It does not read, forge or lose them.

Whoever fears being found must not transmit. The setting, the guide and the threat model will all say so.

## How it is tested without boards

| What must work | How it is checked |
|---|---|
| Nothing is lost, doubled or out of order | two engines and a made-up radio that loses, repeats, reorders and cuts packets: 30% loss, hundreds of messages, fixed seeds, on every `cargo test` |
| Forged and jammed: no loss | the same radio with an attacker who forges `Got` and `Want` and replays everything; the relay comes back, all messages are there |
| No permanent key on the air | every packet of every test is searched for the keys and names of both |
| The air limit | the test radio counts seconds; more than 6 minutes an hour fails |
| We speak the board's language | two real firmwares, `meshtasticd --sim` 2.7.26 pinned by digest, between two engines, in CI on Linux; their restart in the middle of a message |
| Strangers' bytes | fuzzing of our frame, of the serial stream and of the board's messages (rule 4) |
| USB framing | the same bytes through a pseudo-terminal, on Linux and macOS |

**What we cannot check:** range, real interference, boards of different makes, and USB on Windows. This is what users will tell us, and why it is called experimental.

## Changed while building

The tests of the table above found three mistakes in this plan:

- **Two sides that gave up waited for each other for ever.** After 2, 5 and 15 minutes a message now goes again every hour for a day, and only then waits until the contact is heard.
- **The confirmation stood in its own queue.** `have` was behind the messages that waited for the other side's `have`. It now goes first, and while the radio is the only way at most 16 messages are encrypted ahead; the rest waits as written. Otherwise what overtook them could have cost Olm their keys.
- **A gap looked like a loss.** What comes over the air no longer brings the line "message(s) missing": `have` overtakes texts, and long texts wait for the relay.

Also:

- `Want` is sent only to a board a contact wrote from before. Nobody else can know whether a message is for them until all of it is there.
- The settings also warn when the board passes the channel on to the internet (MQTT uplink).
- `serialport` brings one crate more than was said: `nix` 0.26.4, on Linux and macOS.

## Rejected

- **Writing to the contact's number:** the board would confirm and repeat by itself, but every packet would say who writes to whom.
- **Daily tags as in nearby:** 16 bytes in every packet, for what trying the sessions gives free.
- **A secret word inside the message, returned in the open as proof:** short and cheap, but a confirmation scheme of our own (rule 1). A repeated message on the relay costs less.
- **Shorter padding:** a short text would take two packets instead of three, and its length would be heard kilometres away. Not now.
- **Reticulum (RNode) and MeshCore:** a second set of keys and addresses, and fewer boards.
- **Driving a radio module ourselves:** the laws of each region would be ours to keep. The board does that.

## Order

(1) `proto`: the frame and level 26, with fuzzing; (2) the engine against the made-up radio; (3) the board: TCP, then USB, with `meshtasticd` in CI; (4) terminal, desktop; (5) guides, threat model, security review; (6) a release marked experimental, and a request for testers.

## Questions for the owner — all answered yes, 2026-12-23

1. **The plain `Got`** (section 4): anyone can forge it, so it only stops repeating, and every message still goes to the relay later. In exchange the relay learns of messages the radio already carried, until a real confirmation comes. I propose yes.
2. **No public channel** (section 6): people must first make their own channel in the Meshtastic app. One more step, but nobody else sees that termchat.app is here. I propose yes.
3. **`serialport` and three crates with it**, for computers? Without them only boards on Wi-Fi and modules on a Raspberry Pi work, and most boards are on USB. I propose yes.
4. **Marked "experimental"** until someone with boards says it works? I propose yes.
5. **Computers first, Android later?** I propose yes.

## Amendment 1 (2026-12-23, accepted by the owner): the reader keeps five chains

Status: **accepted and implemented** for 0.94.0, all three questions as proposed.

### What is wrong

Section 4 reckons with the 40 skipped keys of a chain. vodozemac has a second limit: a session keeps **5 receiving chains** and drops the oldest. A side starts a new chain whenever it writes after it has read something, so each change of turns costs one. A message left more than four chains behind cannot be opened any more, by whatever way it comes.

By radio messages are left behind all the time: long texts and receipts wait for the relay, a text whose packets were lost waits its 2, 5 or 15 minutes, and `have` overtakes both.

Seen in the engine's tests on 2026-12-23, code of 0.93.0:

- A long text waits for the relay, eight short ones go each way by radio, the relay comes back. The long text never opens. The sender sees "Sent", the reader "4 message(s) missing". After three and after five turns it still opens.
- `a_bad_air_keeps_every_message_and_their_order` stops for good in 6 of about 85 simulated chats. One side has free places in its window of 20 and still gets nothing through. A lost chain explains this, but it was not proved for these runs.

This contradicts "delays messages, does not lose them" above. It concerns contacts who both turned LoRa on.

### Decision

**1. What the radio cannot carry is not encrypted ahead.** While the radio is the only way to a contact, long texts, receipts and service messages stay in the queue as written, as those behind the 16 do today. Short texts may pass them. They are encrypted when the relay or nearby can be reached, so they have a fresh key. `Lora` itself is not held.

The queue is in the encrypted state file. A waiting long text shows as waiting, and can be deleted before it goes.

**2. No message may push an earlier one out.** `core` counts the chains it starts in a session, and each kept envelope remembers its number. Before a new message is encrypted, the engine looks at the oldest envelope the contact has not confirmed:

- a text may start at most the **third** chain after it;
- `Lora { have }` may start the **fourth**, the last one that is safe.

If there is no room, the message stays in the queue and what is missing is sent again first. The one chain kept for `have` is there so that two sides with full windows can still confirm each other.

"Not confirmed" means by `have`, inside Olm. "The relay took it" is not enough: it may still lie there for a contact who is offline. The plain `Got` is not enough either.

The rule is only about chains, so it holds together with the limits of 20 and 40.

**3. What a person sees.** If a text waits for this reason, the message box says: "Waiting for your contact to confirm earlier messages". If what is missing is on the relay and the radio cannot carry it, the radio stops there until the relay is back. That is worse than today for whoever has the relay blocked for good, and better than losing the text without a word.

### What it costs

- No change to the format, no new level, no new dependency, no change to the relay. Two numbers are added to the state; an older state reads as "unknown", which counts as chain 0 of its session.
- Slower on bad air: when a text is lost, at most three turns go by before it has to arrive.
- Both sides need the new version to be safe: each protects only what it sends itself.
- A message already lost this way in 0.93.0 does not come back.

### Rejected

- **A larger number of chains:** it is a constant inside vodozemac. A changed copy of the crypto library would be ours to maintain (rule 1).
- **Encrypting a lost message again:** the first copy may still come, and both would be shown or one would have to be recognised. The rule above does not let it come to that.
- **Strict order, nothing passes anything:** one long text would stop the radio until the relay is back.

### Tests, each failing without its safeguard

- a long text waits, eight and then thirty turns go by radio, the relay comes back: it opens, nothing is missing, nothing twice;
- the same with a message that already lay on the relay when the radio took over;
- 30% loss with many random seeds: every chat ends with every message, and both windows full at once do not stop for ever;
- a state from 0.93.0 opens, with envelopes waiting;
- the same long exchange over nearby and by files (ADR-097), with something left on the relay. This was not tried yet. If it loses messages too, the rule covers those ways as well.

Then the protocol, the threat model and the guide are corrected, and the changelog of 0.94.0 says that LoRa in 0.93.0 could lose a text.

### Changed while building

- **The limit is on what goes on the air, not on what is encrypted.** An envelope that was not sent pushes nothing out, so it may be encrypted and wait. That covers every kind of message in one place.
- **`have` is not the only proof.** Before the radio takes over, `have` comes only every ten messages, so an ordinary chat over the relay would have looked unconfirmed, and the radio would have stopped at once. When the contact starts a new chain, they have read something of our newest one. If the radio carried nothing of that chain, it came by the relay, which keeps the order, so everything the relay took before has come too.
- **What fell two chains behind goes by radio itself**, if it fits: a receipt encrypted just before the relay was lost, or a short text that lies on the relay. Otherwise it would stop the radio for nothing.
- **A message the contact is known to lack** no longer counts against the window of 20: it does not take them any further.
- Nearby needed no change: it already stops at the first message that is only on the relay. A file carries everything that is kept and asks about gaps (ADR-097).
- The state holds, for each contact, the number of our newest chain, eight bytes of the open key of it and of their last six.

### Questions for the owner — all answered yes, 2026-12-23

1. **Stop instead of lose** (point 3)? I propose yes.
2. **Long texts let short ones pass** (point 1), so the contact may read them in another order? I propose yes; today they arrive late as well.
3. **0.94.0 with this fix**, instead of a separate 0.93.1 for LoRa? I propose 0.94.0: main already announces level 27, so 0.93.1 would need a branch of its own.
