# ADR-073: group keys after a restored backup

Status: **accepted on 2026-12-11**, amendments 1 and 2 on 2026-12-29, amendment 3 on 2026-12-30. Date: 2026-12-11. Русская версия: [073-group-keys-after-restore.ru.md](073-group-keys-after-restore.ru.md). Builds on [ADR-003](003-duress-password.md) (backups and the duress password), [ADR-027](027-small-private-groups.md) (groups), [ADR-028](028-second-device.md) (devices), [ADR-042](042-group-admins.md) amendment 2 (keys through readers).

## Context

A backup holds the identity, contacts and groups, but no sessions: `Client::without_sessions` drops every Olm session and every Megolm group session. The comment there says members share keys anew. Until 0.71.1 nothing started that again:

1. **Our own sending.** The restored device had no outbound Megolm session for its groups. Every group message failed with "could not encrypt the group message" ("group: no session with this contact"). Found by the owner on Android after a restore on 2026-12-11. Fixed in 0.71.1 without a protocol change: `flush_group` starts a session for a joined group that has none, as the weekly rotation does, hands the key to every member, and requeues the messages that failed for that reason. Test: `the_admin_writes_to_the_group_after_restoring_a_backup`.
2. **What the others send.** The restored device also lost every member's inbound session. Members do not know that: they listed it in `shared` long ago and never send their key again. Their messages stay unreadable on the restored device until each member rotates (100 messages or 7 days after their session started, and only when they next write). In a quiet group that can be never.

This ADR is about point 2.

## Decision

### 1. The signal: a known peer starts a new Olm session

A restored device has no Olm sessions, so the first thing it sends to any member, over a chat or through a reader, starts a new one from a prekey. The receiving core already sees this (`Received::new_session`). The chat view already reads it as "they restarted the conversation (restored a backup?)".

The core gains one flag, `Received::restarted`: a new session from a sender with whom we already held one. No new message on the wire, no new `Understands` level.

### 2. The answer: hand our current key again

When `restarted` is set for a sender `k`, the engine, for every group that is joined, not moving, and has `k` among its device rows:

- removes `k` from that group's `shared`, `profiles_sent` and `packs_sent`;
- calls `share_key(g)`, which sends our key over the new session, or claims a key through `k`'s reader when we have no chat with them (ADR-042 amendment 2).

The key is the one `key_for` gives today: from the index `k` was given when they joined or at the last rotation. The restored device gets nothing it could not read before the restore.

### 3. Bounds

- Only devices that are in the group's signed roster get a key. A new session from anyone else changes nothing.
- At most one re-share per sender and group per hour (in memory, not saved). A peer that keeps starting sessions costs us one `GroupKey` per group per hour.
- A first session with a new peer is not a restart and sends nothing new.
- A new session whose message only hands us a group key we already hold is not a restart either. Every key share through a reader starts a new Olm session, so without this rule a rotation through a reader, and every answer to a restart, would bounce keys between two members once an hour. A rotation through a reader still costs one extra `GroupKey` back, and that answer counts toward the hour: a real restore by the same device within that hour waits for our next rotation.
- A device that only lost its Olm session, not its group keys, gets a key it already has. `group_member_key` keeps the existing session, so that is a no-op.

## Threat model

- **A stolen backup.** Someone with the backup file and its password can restore it on their own device. With this change, members hand that device their current keys, so it reads the group from then on. Without the change, it reads every one-to-one chat from then on anyway, and its own group messages already reach the group after 0.71.1. The backup and its password are the identity. ADR-003 says so, and the threat model will say it for groups too. The real device sees "they restarted the conversation" in each chat, and members see the same for that person.
- **The relay** sees one more Olm message per member and group after a restore: the same size and timing as an ordinary key share at a rotation.
- **No new cryptography (rule 1).** Keys travel as `Body::GroupKey` over vodozemac Olm sessions, exactly as at a rotation.

## Old clients

A peer on 0.71.0 or older does not answer a restart. Their messages stay unreadable on the restored device until they rotate, as before. Nothing breaks.

## Consequences

- Core: `Received::restarted`, set in the inbound-session branch when the contact already had sessions. About 5 lines.
- Engine: one function called after `receive` when `restarted` is set, plus the hourly bound. About 40 lines.
- Test: `a_member_reads_the_group_again_after_restoring_a_backup`. A member restores a backup and writes; the others read it. Then the admin, a contact, and a third member who is not a contact of the restored device write, and the restored member reads both: one key over the chat, one through its reader.
- Docs: `docs/guide/safety*.md` and `trouble.md`, where restoring is described: after a restore, group messages from others become readable once each member's app has answered. `docs/threat-model*.md`: the stolen-backup paragraph names groups.

## Amendment 1 (2026-12-29, accepted by the owner): three times an hour, not once

**The problem.** The bound in section 3 also counts answers that no restore asked for: when two members exchange their first keys, or after a rotation through a reader. If the device then restores a backup within the same hour, it gets no key and does not read that member's new messages until the member rotates: 100 messages or 7 days. In a quiet group that can be never. A test hit it once in 73 runs on 2026-12-28.

**The decision.** At most three re-shares per device and group in an hour. The rest of section 3 stays: only devices in the signed roster, in memory, and no answer to a message that only hands us a key we hold, so keys do not bounce.

**The price.** A device that keeps starting sessions costs each member up to three `GroupKey` an hour per group, not one. It gets nothing it could not get before: the key is the same. The relay sees them as ordinary key shares. The protocol does not change, and old clients keep their own bound of one.

**What remains.** After three re-shares in an hour, the next restore waits for the hour to pass and a new session, or for the rotation.

**Not chosen.** Counting answers to a restore apart from the others: an Olm message does not say why its sender started a new session.

## Amendment 2 (2026-12-29, accepted by the owner): a restored device burns its old one-time keys

**The problem.** The relay keeps a few one-time public keys for each of our queues, so that others can start a session with us, and hands out the oldest first. A backup holds the secrets of the keys made before it. Keys published after the backup was made stay on the relay after a restore, and the restored device cannot read what is sealed with them.

In a group this hits members who are not our contacts, because their key comes through our reader. We write, they answer with their group key as section 2 says, and seal it with such an old key. We cannot open it. They believe we have it (`shared`), so their messages stay unreadable until our next restart signal or their rotation.

**How it was found.** `a_member_reads_the_group_again_after_restoring_a_backup` failed in about 1 run of 25, on 0.102.1 too. A trace showed the unreadable key: published by the first restored copy, used after the second restore. The bound of amendment 1 was not reached: the answer was sent, but could not be opened.

**The decision.**

1. A restore marks every group reader. The mark is saved with the state.
2. When a marked reader comes online and the relay reports how many one-time keys it holds, the device takes that many itself with the ordinary `ClaimKey` on its own reader, throws them away, and publishes new ones. The mark goes once the relay has answered, so a broken connection starts it again.
3. Until then the device hands nobody its group key and sends nothing to that group. The order matters: in a trial that wrote first and burned after, members still got old keys.
4. The invite queue holds up to 50 keys, too many to take one by one. There a restore publishes two full stocks, 100 new keys. The relay keeps the newest 100, so the old ones fall out.

A group held after a restore (ADR-087) burns its old keys while it is held: this writes nothing to the members.

**The trial.** 100 runs with this order, points 1 to 3: no failure, against 1 in 44 before it with the same build. That alone could be luck. In 17 of these runs a member's app still received an old key around the burning. Two of them were read step by step: the member's request had reached the relay just before the burning, and the next one got a new key that could be read. Point 4 comes from reading the code and is not tried yet.

**Found while building.** The core takes a member's group key only once we have a session of our own in that group. Waiting for the burning moved the start of that session, and a key that came over a chat meanwhile was lost: the first version failed in 16 runs of 24. The session now starts in the restore itself, before any connection. It is handed to nobody until the burning is done.

**Found in the audit of 2026-12-29.** A relay that refused a claim for a while (`RateLimited`, `NoKeys`) ended the wait although the old keys were still there. Now the mark stays until the relay reports none left; the device tries again after 15 seconds, one key at a time. If the limit is used up, that group waits longer.

**The price.** One more round trip per key and group after a restore. Usually two or three claims of the 30 an hour the relay allows a connection, and each group has its own. The relay can tell from a reader that claims its own keys that this device was restored. It does not learn which groups belong together. Nothing changes in the protocol or on the relay, so it works with older relays and older members.

**What remains.**

- A message sealed with an old key before the burning stays unreadable, as today. The next answer of that member repairs it, within the bound of amendment 1.
- With several groups in common, a restart seen in one group makes the member answer in all of them, also in one whose old keys are not burned yet.
- A contact's queue keeps its old keys, at most two. They matter only when the contact has lost their session too, as when both sides restore.

**Not chosen.**

- Raising the bound of amendment 1: the answer was sent, it could not be read.
- A new frame that deletes our keys on the relay: cleaner, but every relay would need the update first.
- Asking the member again after an unreadable message: the relay could forge such messages and make us write.

**Tests.** Old keys left on the relay by a later copy of the same device are gone before the first group key leaves, also after the connection breaks in between; a request sent to the invite of a restored device arrives; and the test above.

## Amendment 3 (2026-12-30, accepted by the owner): the fallback key too

**The problem.** The invite queue has one more key on the relay: the fallback key, handed out when no one-time key is left or a stranger asked for too many. A device replaces it once it was used, and after 7 days. If that happened after the backup was made, the restored device cannot read what is sealed with it: a contact request is lost without a word, until the key is replaced again, up to 7 days later. Amendment 2 replaced only the one-time keys.

**The decision.** A restore counts the fallback key of every identity as too old. The ordinary replacement (ADR-019) then runs once, right after the device is online.

**The price.** vodozemac keeps the current fallback key and the one before it. The key in the backup becomes the one before and stays readable for the usual time. If the backup held an even older one, that one goes: a request sealed with it that still waits on the relay is lost. The relay sees one more key change. The protocol does not change.

**Test.** A later copy of the device replaces its fallback key, then the backup is restored: the relay no longer hands out that key, and a request sealed with the fallback key arrives. Without the change the test fails.
