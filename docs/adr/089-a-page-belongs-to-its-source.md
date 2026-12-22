# ADR-089: a page belongs to the source that opened it

Status: **implemented**, not released yet (accepted by the owner, 2026-12-22: the plan as proposed; a second `termchat hook` separates sources, no token per route). Русская версия: [089-a-page-belongs-to-its-source.ru.md](089-a-page-belongs-to-its-source.ru.md). Amends [ADR-039](039-alert-webhooks.md) §3 (limits, answers) and [ADR-040](040-paging.md) §2 and §3 (keys, the 64-page cap). For findings X-84e4, X-d09e and X-e6fb of the [review of 2026-12-21](../security/review-2026-12-21c.md).

## Context

The daemon keeps all open pages in one list and finds them by key alone. The keys of webhook pages are easy to guess: `am:` and the alert's fingerprint, `kuma:` and the monitor's name, `hook:` and the route. `termchat page --key` uses the same list. ADR-039 calls the hook token a send-only key, but whoever holds one can, if a route pages:

1. **Close any page** (X-84e4, medium): a "resolved" alert with the right key ends a page opened by a script or by another hook. The people on call read "Resolved after 14m" while the problem goes on.
2. **Join any page** (X-e6fb, low): a firing alert with that key sends "Still firing" to people its route does not name.
3. **Fill the list** (X-d09e, medium): a request counts once toward the 30 a minute but carries up to 10 alerts. Seven requests open 64 pages, and every other page is refused for up to 2 hours.

One fault needs no attacker. The same alert sent to two paging routes has the same key, so it joins the first page, and the second route's people are never paged.

## Decision

### 1. A page is known by its source and its key

- The source is the hook and the route, for example `127.0.0.1:9099` and `oncall`. The hook takes both from its own command line and sends them to the daemon with every `page` and `resolve`. Nothing in a web request can set them.
- A page from `termchat page` has no source. That is a source of its own.
- "Still firing" and "resolved" find a page only when source and key both match. An `ack CODE` ends the one page that gave out the code, also when another source has a page with the same key.

### 2. Each hook has its own 64 pages

The cap counts the open pages of one hook over all its routes, and separately those opened with `termchat page`. A full hook refuses only its own new pages.

### 3. A request that pages costs as many slots as it has firing alerts

A request to a paging route takes one of the route's 30 slots a minute for each firing alert, and at least one. If there is no room for all of them, none is processed. Resolved alerts cost nothing more: they send a message only when they end a page that was paid for.

### 4. Over the limit the answer is `503`, not `429`

ADR-039 says that Alertmanager retries after a `429`. It does not: its webhook sender retries only `5xx` (`notify/util.go`, checked 2026-12-22). With point 3 this limit is reached more often, so all routes answer `503`.

## What a token holder can still do

- Post any text to the hook's routes, and open and resolve pages **of this hook**. A monitoring system must be able to say "resolved", and the hook cannot tell it from someone who stole its token.
- Fill this hook's 64 pages. Their reminders go on every 5 minutes for up to 2 hours, also after the token is changed; restarting the daemon drops all pages.

One hook has one token for all its routes. Sources that must not touch each other's pages need a `termchat hook` each, with its own token and port. The guide and the threat model will say so, and will stop saying "send-only" about routes that page.

## What it costs

- The same alert on two paging routes opens two pages. Someone in both chains gets both.
- `termchat resolve --key` no longer ends a page opened by a webhook. This was never documented. Such a page ends by `ack`, by the resolved alert, or after 2 hours.
- After a hook restarts with another `--listen` or route name, it cannot resolve the pages it opened before. They end by `ack` or after 2 hours.
- Two hooks in separate containers that use the same listen address and one daemon count as one hook. They need different ports.

## Rejected

- **The route name in front of the key**, with no new field: the daemon could not count pages per hook, and a long monitor name would pass the 200-byte key limit sooner.
- **The route alone as the source:** two hooks with a route of the same name would share pages.
- **A cap per route:** one token opens every route of its hook, so the cap would only grow with the number of routes.
- **A token per route:** a new option for what a second `hook` already does.
- **A code to resolve a page:** Alertmanager, Grafana and Kuma cannot send one back.

## What changes

- `client`: `hook.rs` (source, slots, `503`), `daemon/paging.rs` (match by source and key, cap per hook, `ack` by code). The daemon and the hook may be updated in any order: a request without a source is treated as one from `termchat page`.
- Docs: scripting guide and threat model (EN/RU), review report, changelog.
- `core`, `proto`, `relay`, `engine`, and what the relay sees: no change.

## Acceptance

Tests, each failing without its fix:

- another route, another hook and `termchat page` neither resolve nor join a page with the same key; the same source does both;
- an `ack` ends only the page whose code it carries, when two pages share a key;
- a hook with 64 open pages is refused, while another hook and `termchat page` still open one;
- a request with 10 firing alerts takes 10 slots, one that does not fit pages nobody and gets `503`, and resolved alerts take one slot in all.
