# ADR-086: push endpoints stay on the device, and "off" reaches the relay

Status: **accepted** (owner, 2026-12-21: in 0.87.4). Русская версия: [086-push-endpoints-stay-on-the-device.ru.md](086-push-endpoints-stay-on-the-device.ru.md). Amends [ADR-012](012-push.md) (push) and the backup of [audit 2026-11-25, finding 1](../security/review-2026-11-25.md). Closes findings 1 and 2 of the [Codex review of 2026-12-21](../security/review-2026-12-21-codex.ru.md).

## Context

Every queue has its own UnifiedPush endpoint (ADR-012, ADR-023): the main identity, each incognito identity, each contact, each group reader. The relay keeps the endpoint of a queue and sends an empty request to it when an envelope arrives. The endpoint belongs to the phone's distributor: it is a property of this device, not of the account.

Two gaps, both reproduced by Codex on a local relay:

1. **A backup carries the endpoints.** `strip_conversations` keeps `Data.push`, `Profile.push`, `Contact.push` and `Group.push`. After a restore, on any device, every connect publishes them again (`tell_push` on subscribe, `subscribe_group`). If the old endpoint still works, the old distributor learns again when messages arrive, without a new consent. The same happens when push was turned off after the backup was made.
2. **"Off" is lost offline.** `set_push(None)` stores `None` and sends `SetPush { endpoint: None }` only if the link is up. On connect, only queues with an endpoint are told. A relay that missed the "off" keeps the endpoint for good.

Both are metadata leaks to the push distributor (when messages arrive), not to message contents.

## Decision

1. **Backups hold no endpoints.** `strip_conversations` clears all four kinds. A restore clears them as well before the state is written and before any connection, so backups made before this change are covered too.
2. **The device's value is the truth, on every connect.** When the relay confirms a subscription to a queue (identity, contact, group reader), the engine sends `SetPush` with the value it holds, `None` included. Not before the confirmation: for a queue the relay lost, a second refusal would be taken for the next pending subscribe's. A relay that kept an endpoint from a missed "off", a restored backup or an earlier device drops it at the next connect.
3. **After a restore, push starts off for every queue.** On Android the app registers new endpoints as it does after a fresh setup when push is on; each queue gets a new one (ADR-023), and the old ones are never sent again.
4. **The duress wipe stays offline.** Nothing here sends anything at a wipe; point 2 runs only at a normal connect.

## What it costs

- One `SetPush` frame per queue per connect, also when push is off. The relay learns nothing new: it already knows the queue and whether it has an endpoint. The frame budget (2000 burst) covers hundreds of queues.
- After a restore, notifications start only once the app has registered again. On Android that is automatic when push is on.

## Rejected

- **A "not yet sent" flag per queue, cleared on the relay's answer.** `PushSet` carries no queue id, so pairing answers needs more state for the same result.
- **Keep endpoints in backups for convenience.** A backup moves between devices; an endpoint does not.

## Questions for the owner

1. Accept the plan, in 0.87.4 (no wire change, no new frame)?
