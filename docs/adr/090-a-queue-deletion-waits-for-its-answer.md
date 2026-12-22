# ADR-090: a queue deletion waits for the relay's answer

Status: **implemented** in 0.90.1 (accepted by the owner, 2026-12-22, as proposed). Русская версия: [090-a-queue-deletion-waits-for-its-answer.ru.md](090-a-queue-deletion-waits-for-its-answer.ru.md). Amends [ADR-023](023-anonymous-queues.md) (blocking is deleting the queue). For finding X-db92 of the [review of 2026-12-21](../security/review-2026-12-21c.md).

## Context

Blocking or deleting a contact deletes our queue for them, so they can no longer put a byte in it (ADR-023). The app forgets the queue at once and sends `DeleteQueue` one time. It waits for the answer for up to 60 seconds, in memory only.

If the app closes in that time, or the relay cannot be reached, the deletion is lost and nobody holds the queue's token any more. The queue stays on the relay with its push endpoint until the relay drops unused queues after 90 days. Until then the blocked person can write to it, and each message can wake the phone: a locked Android app shows "New message", and there is none.

The same holds for the queue of a deleted incognito identity and for the reply queue of a group join.

## Decision

1. **The state remembers a deletion until it is done.** With the queue's removal it saves the relay's addresses, the queue's id and token, and the time. No contact, no name and no key of theirs.
2. **The first attempt stays as it is:** at once, on the connection that is already open, after a report or a goodbye that still needs the queue.
3. **If no answer came within 60 seconds, the app tries again:** after an unlock and then at most once an hour, one deletion at a time, for up to 60 seconds each.
4. **Each retry has a connection of its own**, tied to the queue and to no identity or contact. With Tor that is a circuit of its own, as every queue has today.
5. **It ends** when the relay says the queue is deleted or unknown, or after 90 days, when the relay has dropped an unused queue by itself.
6. **At most 100 deletions are kept;** the oldest goes first.
7. **Backups do not carry them,** and a wipe erases them like everything else. A duress wipe still sends nothing.

## What it costs

- For as long as a deletion waits, the encrypted state says that some queue was deleted on that date. It does not say whose it was.
- The relay sees a short connection that deletes one queue. Without Tor it sees the same IP address as for our other queues, as it does today.
- If the old relay is gone for good, the app tries it once an hour for 90 days.
- A queue lost before this change stays until its 90 days are over: its token is gone.

## Rejected

- **Turn the push endpoint off instead of deleting the queue:** that message can be lost in the same way, and the queue would still take messages.
- **Keep the contact until the relay answers:** the person asked for them to be gone, and offline that could take days.
- **Let the relay drop unused queues sooner:** that would also hit people who are offline for a few weeks.
- **Retry on the main connection:** with Tor the relay would learn that the deleted queue and our main queue belong to one person.

## What changes

- `engine`: a list in the state, retries, clean-up in backups. An older app version ignores the list and loses it.
- Docs: threat model (EN/RU), review report, changelog.
- `core`, `proto` and `relay`: no change. `DeleteQueue` and its answers exist already.

## Acceptance

Tests, each failing without its fix:

- a contact blocked while the relay is away: after a restart of the app and the relay's return the queue is gone, and the contact's message is refused;
- "deleted" and "unknown" both end the retries; no answer does not;
- a retry uses a connection of its own, also with one shared connection for all contacts;
- a report sent before a block still arrives;
- a backup holds no pending deletion, and an entry older than 90 days goes.
