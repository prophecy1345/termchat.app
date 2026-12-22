# ADR-084: roster members prove their Curve25519 key

Status: **implemented in 0.88.0** (accepted by the owner 2026-12-21: level 24 in 0.88.0; "waiting for <name>'s key" in the member list only). Русская версия: [084-roster-members-prove-their-key.ru.md](084-roster-members-prove-their-key.ru.md). Builds on [ADR-027](027-small-private-groups.md) (groups), [ADR-030](030-keys-by-someones-word.md) (keys known by someone's word) and [ADR-078](078-group-join-code.md) (join codes). Closes finding F-571f of the [2026-12-21 review](../security/review-2026-12-21.md).

## Context

ADR-030 §1 made every `Device` in a device list carry the device's own signature over its Curve25519 key. A `RosterMember` still carries none: the admin alone says which Curve25519 key belongs to a member's Ed25519 key.

The core keeps one key per Ed25519 identity for all groups (`Client::add_member`, first key wins; ADR-030 §2: "what someone else says never changes a key we hold"). So the first roster that names a member we do not know yet fixes that member's key everywhere:

1. Mallory makes a group and invites the victim. Her roster lists Bob's Ed25519 key with a Curve25519 key that Mallory holds.
2. The victim's core stores that pair. Bob's real key, from a later roster of another group, is refused as a mismatch.
3. In any group where the victim and Bob both are, and where Mallory can write to the victim's reader (she is a member, or she runs the relay), Mallory's Olm messages read as Bob's. She can send a `GroupKey` as Bob, then post as Bob, act with Bob's admin rank (pin, moderate, `GroupLeave` the victim if Bob is the main admin). Bob's real messages to the victim never decrypt.

Safety numbers do not show it: they are built from the Ed25519 key alone. The attack needs the victim to accept Mallory's invite before meeting Bob's key elsewhere. Bob as a direct contact of the victim is safe: a signed `Identity` replaces a member entry (ADR-030 §2).

## Decision

### 1. A roster entry carries the member's own proof

`RosterMember` gains `proof`: the member's Ed25519 signature over `"termchat-id-v1" || curve25519`. These are exactly the bytes of `Identity.signature`, which every client already makes for invites and contact requests. No new context, no new primitive (rule 1): an Ed25519 signature checked with the library's verify, as `Identity` and `Device.proof` are today.

### 2. Where the admin gets it

- **Join code** (ADR-078): `GroupJoinRequest` already carries a signed `Identity`; the admin copies its signature.
- **Invite to a contact**: `GroupJoin` gains `proof`, the joiner's own signature. Ed25519 signatures are deterministic, so the client makes it again at any time from its account; nothing new is stored on the joining side.
- **Members already listed**: the admin keeps each member's proof with the roster entry and copies it into every later roster and every handover to a new main admin (ADR-042).
- **Members listed before this change**: a member that sees itself in a roster without a valid proof sends `GroupJoin { group, proof }` to the admin once. The admin adds the proof at the next roster.

### 3. Readers check before they store

(Since 0.90.1 an envelope to our reader from a member still waiting for a proof is kept, up to 32 per group, and read once the proof comes. Until then it was dropped, and that member's messages stayed unread until their next key.)

`know_members` checks each entry's proof before `add_member`. An entry without a valid proof is not stored in the core: its messages do not read, as with a mismatched key today, and the group shows "waiting for <name>'s key". A roster is not refused as a whole for one missing proof, so groups keep working while old members update.

### 4. A conflicting key is shown, not swallowed

When a roster entry with a **valid** proof names a Curve25519 key that differs from the one the core holds for a member entry (not a peer), the core takes the proven key and the group notes "<name>'s key changed". Today the result of `add_member` is dropped (`let _`). A proven key for a peer (a direct contact) still never replaces the contact's key; the mismatch is shown in that group.

### 5. Wire

`Understands` goes to 24. `RosterMember.proof` and `GroupJoin.proof` are `#[serde(default)]` zero signatures for older senders. A zero proof fails the check, so entries from clients below level 24 wait for their owner to update. Groups of updated clients are fully protected; mixed groups degrade to "waiting for key" for old members, never to a planted key.

## What it costs

- Members on older versions are not readable in a group until they update and their proof arrives. One release cycle; groups are small (ADR-027).
- 64 bytes more per roster entry (32 members: 2 KiB in a roster that is already signed and sent over Olm).
- One more message kind use (`GroupJoin` with `proof`) on upgrade.

## Rejected

- **Keys per group instead of per identity.** The core would hold several Curve25519 keys per Ed25519 identity and pick one per group. It stops the cross-group step but still lets an admin plant a fake key for a real person inside her own group. Larger change in `core`.
- **Trust the first roster but alert on a mismatch.** The victim still reads Mallory as Bob until Bob's real key arrives, and may never see it.
- **Include the Curve25519 key in the safety number.** Every contact would need to verify again (ADR-030, rejected for the same reason).

## Questions for the owner

1. Accept the plan, with level 24 in the next minor release (0.88.0)?
2. "Waiting for <name>'s key" for a member without a proof: is that wording right, in the group's member list only (no banner, rule 18)?

## Amendment 1 (2026-12-21, accepted by the owner): proofs in a kind of their own

Section 5 does not work on the wire. Bodies are postcard, which has no optional fields: an old `GroupJoin` or roster fails to decode in the new reader (`DeserializeUnexpectedEnd`), and a roster with `proof` in each entry breaks old readers the same way. So `RosterMember` and `GroupJoin` stay as they are, and proofs travel in one new kind:

- `GroupProofs { group, proofs: Vec<Identity> }`. Each entry is a signed `Identity` (`"termchat-id-v1" || curve25519`, section 1), at most `MAX_GROUP_MEMBERS`, one per Ed25519 key. It needs no admin signature: each entry proves itself.
- **Admin.** An admin follows every roster it sends into the group with `GroupProofs` for the members whose proofs it holds. An admin that gets a valid proof it did not hold sends `GroupProofs` into the group again.
- **Join code.** The admin keeps the signed `Identity` of `GroupJoinRequest` (unchanged from section 2).
- **Invite to a contact.** The joiner sends `GroupProofs` with its own `Identity` to the inviter over the chat, next to `GroupJoin`. The admin keeps it only for the sender, for a group it administers, when the sender is invited, joining or listed, and only with the key the admin holds for the sender.
- **Members listed before this change.** A member listed without a valid proof sends `GroupProofs` with its own `Identity` into the group once per group per run, when the group's link comes up. Every reader that can read it keeps it; an admin passes it on to the rest.
- **A code joiner's linked device** (ADR-078, amendment 1) gets the group's proofs from its primary, next to the forwarded grant: it knows no member otherwise.
- **Readers** keep a proof only when it verifies and matches a current roster entry exactly, wherever it came from: in the group or one to one. Every member keeps them, so a new main admin (ADR-042) already holds every proof; a handover carries nothing new.
- **Levels.** Clients below 24 skip the unknown kind, in a group and in a chat (ADR-025, ADR-030 amendment 1). Groups with an admin below 24 get no proofs: their members wait for that admin to update, never take a planted key.
- **Cost.** 96 bytes per member in each `GroupProofs` (32 members: 3 KiB, well inside one group message), one extra group message per roster.

Sections 1 to 4 stand, with "`RosterMember.proof`" read as "the roster entry's proof in `GroupProofs`" and "`GroupJoin.proof`" as "the joiner's `GroupProofs`".
