# ADR-087: a restore starts from what it can prove

Status: **implemented in 0.89.0** (accepted by the owner 2026-12-21: linked devices link again after a restore). Русская версия: [087-a-restore-starts-from-what-it-can-prove.ru.md](087-a-restore-starts-from-what-it-can-prove.ru.md). Amends the backup and restore (ADR-003, amendment 2; ADR-070) and the device list of [ADR-028](028-second-device.md). Closes the restore findings of the [review of 2026-12-21 (c)](../security/review-2026-12-21c.md): X-2e63 (high), X-5783, X-934f, X-248b.

## Context

A backup is the state at one moment. It is restored when the main device is lost, so nothing written after the backup survives on our side. Whatever was taken away after the backup comes back with it:

1. **Removed devices.** The restored device list still names a device removed later, for example a stolen laptop. The restored primary signs copies of every new message for it, hands it new contacts and its notes. Contacts do not help: they hold the newer list (higher `no`) and refuse ours as older, but our own device still writes to the stolen one.
2. **Removed group members.** An admin restores a roster that still lists a member removed later, and the group's old queue, which that member still knows. New group keys go to the old roster over the old queue.
3. **Spent codes.** One-time invite codes, group join codes, link codes and introductions given after or used since the backup are valid again.
4. **Blocks, refusals and deleted contacts** made after the backup are undone.

Nothing in the engine can tell what happened after the backup. Peers hold some of it (our newer device list, a newer roster), the relay holds nothing we could trust, and blocks are known to us alone.

## Decision

A restore keeps only what it can prove, and the rest starts over.

1. **Devices start over.** A restore drops every linked device: our device list is the primary alone, signed with `no` = max(restored `no` + 2³², Unix seconds × 2¹⁶), so it is newer than any list contacts saw from us, also when the same backup is restored twice (the clock part). A backup made before the first link has no list; the restore signs one all the same, or a device linked later would stay with contacts. Own-device rows, their sessions and the addresses contacts gave for them go. Contacts take the new list as usual (ADR-028) and stop writing to every other device of ours. Devices still in use link again, as a new device does. A restored primary writes to no device it has not linked since.
2. **Codes start over.** A restore clears one-time invite codes, group join codes and admissions in progress, the link code and given introductions. New ones are made as usual.
3. **Groups wait for proof.** After a restore each group is *held* on this device: it reads, but sends nothing into the group (posts, keys, rosters, admin actions) until one of:
   - a roster signed by an admin other than us arrives in the group with a `no` higher than the restored one: the group lives on this queue, and the roster is current;
   - the user opens the group, checks the member list and chooses **Resume**. The group shows one line until then: "Restored from a backup: check the members, then resume". An admin removes there whoever they removed since the backup.

   A group that moved after the backup never gets a roster on the old queue; it stays held, and a member invites us again.
4. **Blocks cannot be proved.** No one else holds them, by design. The backup screen says when blocks, refusals, deleted contacts, removed devices or removed members happened since the last backup: "Changed since this backup: blocks or removals. Make a new backup." The guide says that a restore brings back the state of the backup.

## What it costs

- After a restore, linked devices are linked again. A restore follows a lost main device, so this is rare, and it is what makes a stolen device harmless.
- A held group needs one look and a click, or an admin's next roster.
- No wire change: a list with a higher `no` and a local hold only.

## Rejected

- **Ask contacts for our latest signed list.** It is self-proving (our signature), but needs a new kind, and a removal that reached no contact before the loss would still come back.
- **Keep tombstones on the relay.** The relay would learn who was removed or blocked (rule 14, ADR-006).
- **Keep linked devices and trust the restored list.** That is the finding.

## Amendment 1 (2026-12-27, accepted by the owner): contacts hear it on the first connection

Section 1 says that contacts take the new list as usual. In fact it went out only with the user's first message if the backup already held a device list (a second restore, or devices linked before). Until then contacts wrote to the dropped devices, and into sessions that were gone, so their messages were lost. The restore now marks every contact as not told, and the first connection writes to each one. No wire change. Messages sent before that connection still do not open.

**What it shows.** The first connection writes to all contacts at once, with no delay between them, so the relay can link their queues by time. The same happens after an update that adds message kinds, and after a restore of a backup without a device list. A delay would hide it, but until each contact heard, their messages would be lost and would go on to the dropped devices. The loss is judged worse.

## Amendment 2 (2026-12-27, accepted by the owner): the number of the list after a restore

The formula of section 1 did not keep its promise. A backup made after a restore already holds a clock number, so for about 18 hours "restored `no` + 2³²" was the larger part, and it does not grow with time. The same backup restored twice then gave the same number twice. If a device was linked in between, contacts held a higher one, refused the new list and went on writing to that device.

Now `no` = max(restored `no` + 2¹⁶, Unix seconds × 2¹⁶ + 2³²). A later restore always gets a higher number, also after one made by 0.89.0 to 0.98.0. No wire change.

**Limit.** With a clock behind the time of the backup, the same backup restored twice still gives one number twice.

## Questions for the owner

1. Accept the plan, in 0.89.0?
2. Linked devices link again after a restore: acceptable, or worth the "ask contacts" kind to keep them?
3. The wording of the group line and of the backup screen line.
