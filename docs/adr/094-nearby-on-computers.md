# ADR-094: nearby on computers, and what LoRa would take

Status: part 1 **accepted and implemented** 2026-12-23, for 0.93.0 (questions 1 and 3 as proposed; question 2 amended: Windows too). Part 2, LoRa: the owner does not want to wait; its design is for ADR-095. Checked with two Linux containers on one network, the relay stopped; a Mac with a real phone and router is still to be done, and on Windows only the tests of CI run. Русская версия: [094-nearby-on-computers.ru.md](094-nearby-on-computers.ru.md). PLAN H9. Extends [ADR-091](091-nearby-without-internet.md) (nearby between Android phones); [ADR-023](023-anonymous-queues.md) (queues) and [ADR-028](028-second-device.md) (devices) stay as they are.

## Context

Since 0.91.0 two Android phones on one Wi-Fi write to each other without the relay. A cyberdeck, a Raspberry Pi or a laptop cannot: without internet its messages wait.

The owner asked for two things: the local network, and LoRa. They are far apart in cost, so this ADR **decides the first** and **says what the second runs into**.

What the code already gives:

- All of nearby except finding each other lives in the engine: tags, TLS, exchange, resending, limits. The terminal and desktop apps contain that code today and never call it.
- Android finds phones with the system's `NsdManager`. A computer needs something of its own for that. This is the only missing part.
- Nearby works on the **primary** device only (ADR-091, section 1).

## Decision, part 1: the local network

### 1. The same nearby, no change to the protocol

`termchat` and `termchat-gui` get the same setting, `Nearby`, off by default (rule 18). Tags, TLS keys, frames and the service type `_termchat._tcp` stay as in ADR-091. No new message level: a computer talks to a phone that has 0.91.0 or later, and to another computer.

The limits are the same: texts, edits, deletes and reactions in a chat of two; contacts must have met over the relay once with the setting on; no groups, documents or incognito contacts.

If your computer is a linked device and the phone is the main one, the setting is not shown there: nearby reaches the phone. See question 3.

`termchat daemon` and the other commands do not use nearby in this slice.

### 2. Finding each other: the `mdns-sd` crate

A pure Rust mDNS library, Apache-2.0 or MIT, `forbid(unsafe_code)`, no async runtime. It brings four new crates into the tree: `mdns-sd`, `flume`, `if-addrs`, `socket-pktinfo`. The last two call the system and do contain `unsafe`, 1,600 and 800 lines in all; we read both before adding them. Android does not get them: the dependency is only for other systems.

- It is started when the setting is on and the account is open, and stopped by locking, quitting or turning the setting off. While off, nothing listens and nothing is sent.
- The announced instance and host names are random for every run. The computer's own name is never used.
- The library keeps every record it hears. A stranger could fill the memory that way, so past 2,000 records the search ends and starts again ten minutes later.
- It parses packets from strangers on the network. We take from it only a name, a port and addresses, and the engine checks those as it does Android's: local addresses only, at most 64 phones and 4 addresses each.

### 3. Which networks

A laptop is on more kinds of networks than a phone: a company VPN, virtual machines, Docker. So:

- we announce and look only on interfaces that are up, not loopback and not point-to-point, and skip the usual virtual ones by name (`docker*`, `veth*`, `br-*`, `virbr*`, `vmnet*`, `utun*`, `tun*`, `tap*`, `wg*`, `tailscale*`, `zt*`);
- a call that comes in on any other interface is dropped before a word;
- we call an address only if it is inside the subnet of such an interface, and from that interface's own address. Otherwise a VPN could carry the call elsewhere;
- a VPN with an unusual interface name can slip through. The guide says so.

### 4. A blocked port

In ADR-091 the phone with the smaller name makes the call. A computer's firewall often drops incoming calls, so half of the pairs would never meet. Addition: if the smaller name has not reached us within 20 seconds, we call too. The second call names only contacts we have no link with, so it never replaces a working one. If the two calls cross, the newer link stays, as after a reconnect today. Phones on 0.91.0 accept this already, because the called side does not compare names.

When both sides block incoming calls, there is no link. The guide names what to open: the program itself, and UDP 5353.

### 5. What each system asks

| System | What happens |
|---|---|
| Linux | nothing; with a strict firewall the ports have to be opened |
| macOS 15 and later | asks once for access to the local network. For the desktop app it is asked in the app's name; programs started from Terminal are [allowed](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy). macOS recognises a program by its signature, and ours is not from Apple, so it may ask again after an update: to be checked |
| Windows | the firewall asks at the first start; on a "public" network it blocks incoming calls by default. Nobody here has a Windows computer: CI runs the search and the calls there, the rest comes from users |

### 6. What a person sees

The same as on Android: when turned on, the screen says that devices on the same network will see that this computer has termchat.app, and with Tor on, that nearby goes past Tor. In the chat header there is "nearby" while the link is up. A message that went nearby has a mark, kept in memory only.

### 7. Two cyberdecks in a field

No router is needed: one Pi makes a Wi-Fi access point (`nmcli device wifi hotspot`), the other joins it. To the app it is an ordinary local network. The guide gets this recipe.

### Metadata

Everything in ADR-091 holds. A computer adds:

- **It often names itself.** macOS and many Linux systems announce the computer's own name by mDNS already, "Anna's MacBook". From the same address comes "termchat.app is here", so the network can tie the two together. We cannot prevent that; the setting and the guide say it.
- **Company and school networks** log such announcements more often than a home router does.
- **A computer stays put.** With the setting on at home or at work every day, whoever watches that network sees when the app is open.

### Rejected

- **The system's own services** (Avahi over D-Bus, Bonjour, the Windows API): no new crates, but three implementations, `unsafe` for two of them, and Avahi is not everywhere.
- **Our own broadcast instead of mDNS:** phones on Android would not hear it.
- **Typing in an address by hand:** where mDNS is blocked, calls between devices usually are too.
- **A relay in the local network** (a Pi as a "box" for everyone): it would carry groups and documents too, but the queues have to live on it beforehand, and apps accept only `wss://` with a valid certificate. To let a local address in means weakening that rule or adding a new kind of relay address. A separate ADR if anyone asks for it.
- **Asking again on each new network:** safer for a laptop in cafés, but one more window at each step. The setting is off by default and says what it shows. Can be added later without changing the protocol.

## Part 2: LoRa — what stands in the way

LoRa radios reach kilometres without any network. [Meshtastic](https://meshtastic.org) boards are what people have in cyberdecks. What stands in the way, measured or taken from its documentation:

- **A message is big for this radio.** Our shortest envelope, a text of up to 400 Latin or 200 Cyrillic letters, is **580 bytes**: padding hides the length on purpose. Meshtastic carries at most 233 bytes in a packet, so it takes three. In the default mode (LongFast) a full packet is 2.1 seconds on the air, by the LoRa formula: **over 5 seconds for "ok"**. A text a little longer is 4,164 bytes: 18 packets, 38 seconds.
- **The law limits the air.** In Europe a node may transmit [10% of an hour](https://meshtastic.org/docs/configuration/radio/lora/). That is about 65 short texts an hour from one node, without a single confirmation. Every node on the way repeats each packet and spends its own share.
- **The link of ADR-091 does not fit.** Its greeting alone is 1 KB, then TLS both ways. Over LoRa we would need another transport, without a connection: how to address a packet, put pieces together, confirm. No new encryption, since the envelope is already Olm, but every such part is a place for the mistakes Bridgefy made.
- **It is worse for privacy.** The header of a Meshtastic packet is [never encrypted](https://meshtastic.org/docs/overview/encryption/): the sender's and the receiver's node numbers, for anyone within kilometres. A number stays with the board. A radio can also be located by direction finding. Nearby in a room is seen by the room; LoRa is heard by the district.
- **Shorter padding would help the speed** and would show the length of each message. That is a trade the owner would have to approve separately.
- **We have nothing to test with.** It takes two boards, better three. Without them we would release something nobody has seen work.

The proposal was to wait for real boards. The owner's answer, 2026-12-23: there will be no boards; build it, cover with tests the critical parts that must work, and let users with boards check the rest. The design needs its own yes (rule 2): ADR-095.

## What changes, if accepted

- `engine`: a file for finding computers (not built for Android), the interface rules, the second call after 20 seconds.
- Terminal and desktop: the setting, "nearby" in the header, the mark. The macOS app also needs a line in `Info.plist` saying why it wants the local network.
- Android: only the second call, from the engine.
- `proto`, `relay`: nothing.
- Documents: threat model, protocol, terminal, desktop and Raspberry Pi guides (EN/RU).

Order: (1) read the new crates; (2) engine; (3) terminal; (4) desktop; (5) security review and release.

## Acceptance

Tests, each failing without its safeguard:

- with the setting off no socket is open and nothing is announced; the same after locking;
- the announcement holds only random names, never the computer's;
- an address outside our interfaces' subnets, a public one, and one on a skipped interface are not called;
- the side with the larger name calls after 20 seconds and not before; two links at once lose and repeat nothing;
- broken and oversized announcements change nothing in the engine;
- a linked device does not offer the setting.

Live checks we can do ourselves: two Linux containers on one Docker network with the relay stopped; a Mac and a Linux container or virtual machine. With the owner: the Mac and his Android phone on one home Wi-Fi with the internet unplugged. That is also the first check of ADR-091 on a real phone and router.

## Questions for the owner — answered 2026-12-23

1. **`mdns-sd` and its three companions** as new dependencies, for computers only? **Yes.**
2. **Windows:** we cannot check it live. Release Linux and macOS first, and leave the setting out on Windows until someone tests it? **Amended:** Windows too; what tests can cover is tested, the rest comes as issues.
3. **Main device only**, as on Android? If your phone is the main one, nearby stays with the phone. Linked devices would need a change to the protocol and an ADR of their own. **Yes.**
4. **LoRa waits** for part 1 and two real boards? **No:** see part 2.
