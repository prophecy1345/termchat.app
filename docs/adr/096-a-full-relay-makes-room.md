# ADR-096: a full relay makes room, and a queue is read at a pace

Status: **accepted** (owner, 2026-12-23), built in 0.93.0. Русская версия: [096-a-full-relay-makes-room.ru.md](096-a-full-relay-makes-room.ru.md). Answers the two findings of the audit of 2026-12-23b. Builds on [ADR-004](004-tor.md), [ADR-056](056-queue-puzzle.md) and [ADR-060](060-relay-ingress-budget.md).

## Context

Both findings are about whether the relay answers. Neither reads a message or learns who talks to whom.

1. **Connections over Tor.** All Tor users share 2000 connections (`onion_connections`), and the relay cannot tell them apart. Someone opens 2000, says `Hello`, answers pings and does nothing else. Every other Tor user is refused for as long as they are held. The puzzle of ADR-056 is asked for a new queue, not for a connection.
2. **`Subscribe`.** The frame is about 50 bytes. For it the relay writes `last_seen` and sends everything the queue holds, up to 1000 envelopes or 10 MiB. A connection may ask 20 times a second, and one address may hold 50 connections. The byte budgets of ADR-060 count what comes in, not what this sends out.

## Decision

No wire change. Old clients behave as they do today after a dropped connection: they reconnect in about a second.

### 1. When the Tor connections run out, the oldest one that reads no queue goes

- A new connection over Tor that finds all 2000 taken closes the oldest one on which no queue is subscribed, and takes its place.
- If all of them read a queue, the new one is refused, as today.
- Below 2000 nothing changes, and nobody is closed for being quiet.
- A queue counts for one connection, the last that subscribed to it, as today. So holding all 2000 places takes 2000 queues, and each new queue over Tor costs a share of the common budget or a puzzle (ADR-056).
- Only over Tor. A direct address has its own 50 connections and shuts out only itself.

An honest client subscribes right after `Hello`. To push it out before that, someone must open 2000 connections within a second or two, against Tor's own proof of work.

### 2. A queue is subscribed to at most 30 times at once, then 6 times a minute

- One more bucket per queue, in memory only, beside those for sends and keys.
- Past it the relay answers `RateLimited` and closes the connection, as every budget of ADR-060 does.
- An honest client subscribes once per connection. Thirty reconnects in a row still pass; after them a queue waits at most 10 seconds, and nothing in it is lost.

## Honest limits

- It raises the price and does not stop anyone. The common budget gives 200 queues an hour without a puzzle, so ten patient hours, or about 2000 seconds of CPU, buy enough queues to hold every place again.
- A connection that only writes to a contact on another relay reads no queue there. Under such an attack it may be closed; it reconnects and sends again what was not answered.
- Someone with many queues can still ask for each of them at the new pace.

## Rejected

- **A puzzle for every connection over Tor:** battery and seconds for every phone at every reconnect, a new frame, and old clients could not connect.
- **A shorter time limit for a connection without a queue:** the attacker reconnects; it frees places one by one while they take them back.
- **More than 2000 connections:** a bigger number to fill, and more memory.
- **Slowing the pages down instead of closing:** the connection's other queues would wait behind one.

## Tests

- With the limit at 2: two silent connections, a third gets in and the oldest is closed; with both reading queues the third is refused.
- A queue taken over by another connection no longer protects the first.
- The subscription past the burst closes the connection; another queue is not affected; after the pause everything is still there.
