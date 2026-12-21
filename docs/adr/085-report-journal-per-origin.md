# ADR-085: the report journal is charged to the origin

Status: **accepted** (owner, 2026-12-21: the budget as proposed; a warning at 80 %, no rotation). Русская версия: [085-report-journal-per-origin.ru.md](085-report-journal-per-origin.ru.md). Amends [ADR-022](022-review-hardening.md) §2 (report journal) and [ADR-030](030-keys-by-someones-word.md) §7 (reports per queue). Builds on [ADR-006](006-abuse-and-reports.md) (reports) and [ADR-005](005-relay-storage.md) (what the relay keeps). Closes finding F-8931 of the [2026-12-21 review](../security/review-2026-12-21.md).

## Context

A `Report` is limited to 3 a day per queue and 10 per connection. Neither limit holds against one person: a new queue costs one `CreateQueue` (20 an hour per IP, 200 an hour over Tor), and a new connection refills the per-connection count. The journal stops at 10 MiB (ADR-022), and past that every new report text is dropped, while the client still gets `Reported`.

About 650 reports of the largest size (16,000 bytes) fill the journal: some 11 hours from one IP, about an hour over Tor. After that the operator gets no new reports until they empty the file. Counting toward bans (ADR-006) is not affected; only the texts the operator reads are lost.

## Decision

1. **A report budget per origin.** The relay keeps, in memory only, a report bucket per origin, next to the queue-creation buckets it already has (`Relay::creations`): **10 reports a day per IP address**, and **100 a day for all onion clients together** (Tor clients share one origin, as for queue creation). A report past the budget is answered `Reported`, as on every other path, and not written. Nothing about the origin goes to disk (ADR-005, rule 14).
2. **Texts are charged by size.** The bucket counts bytes as well: at most 64 KiB of report text a day per IP, 640 KiB for onion. Short honest reports are not affected.
3. **The cap stays, the operator is told earlier.** The journal still stops at 10 MiB. The relay logs a warning at 80 % and when it is full, as today at 100 %.
4. **Per-queue and per-connection limits stay** as they are; they stop a single client from looping.

With these numbers one IP fills at most 64 KiB a day; filling 10 MiB takes some 160 IP-days, or about 16 days of Tor at the full onion budget.

## What it costs

- A Tor user who floods the onion budget blocks other onion reporters for the rest of the day. The same holds today for onion queue creation. Reports over a direct connection are unaffected.
- A few more bytes of memory per active origin; buckets are dropped when full again, as `creations` are.

## Rejected

- **Rotate the journal** (move a full file to `.1`, start a new one). Keeps the newest reports, but a flood then pushes out older reports the operator has not read yet. Moving the loss from new to old does not fix it.
- **A per-origin record on disk.** The relay keeps no IP addresses (ADR-005).
- **A proof of work per report.** The relay has a puzzle for onion clients already (`puzzle_effort`); a budget is simpler and enough.

## Questions for the owner

1. Accept the budget: 10 reports and 64 KiB a day per IP, 100 and 640 KiB for all onion clients?
2. Is the warning at 80 % enough, or should a full journal also rotate (see Rejected)?
