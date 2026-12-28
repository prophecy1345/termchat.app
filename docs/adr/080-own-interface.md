# ADR-080: your own interface over the daemon socket

Status: **postponed** by the owner (2026-12-15). No code; the questions below stay open. [Русская версия](080-own-interface.ru.md). PLAN H12, from a Lemmy comment of 2026-12-15 ("people bring their own interface").

## Context

People who live in a terminal or a tiling desktop want to bring their own front end: an Emacs mode, a Neovim plugin, a waybar module, a Python script with its own layout. Today they have:

- `docs/protocol.md`: the wire protocol. Writing a second implementation of it is out: rule 1 keeps all cryptography inside the engine (vodozemac), and a second implementation would drift from ours.
- The daemon socket (ADR-029): one JSON object per line, `send`, `send_file`, `recv`, `contacts`, `invite`, `add`, `groups`, `group_send`, `unread`, `sign`, and the commands of `watch`, `ask`, `page`. It was made for scripts on a **server identity**. ADR-029 says a daemon is "never for the main one".
- `ffi` (UniFFI): the Android app's binding to the engine. Its API follows the Android screens and changes with them.

What a front end needs and the socket does not give:

1. **A version handshake.** Nothing tells a client which commands and fields this daemon has.
2. **History.** `recv` gives only unread messages and marks them read. A chat window needs the last N messages, read or not, and older pages on scroll.
3. **Reading without marking read.** A front end marks a chat read when the person looks at it, not when the line arrives.
4. **Receipts and contact changes** (delivered, read, a contact's state) as events.
5. **Contact requests and group invitations:** list, accept, decline. ADR-024 and ADR-029 left these out on purpose (rule 15: a script must not accept strangers).

## Decision

### 1. The daemon socket is the public interface (path A)

A third-party front end talks to `termchat daemon` over the existing Unix socket. The front end never holds keys, never parses the wire protocol, never touches the state file. The engine stays in one process, ours.

Not chosen:

- **B. The `termchat-engine` crate as a library.** Rust only, and its API changes every release; a library user also takes the state file, the lock and the relay links on itself. Kept for later if someone asks.
- **C. UniFFI bindings for Python/Swift from `ffi`.** Same objection: it follows our screens. Puts the keys inside the third-party process.

### 2. `hello` and the API level

```
→ {"cmd":"hello"}
← {"ok":true,"api":1,"app":"0.86.0","cmds":["hello","send",...],"client":false}
```

- `api` is one integer, separate from `proto::UNDERSTANDS` (that one is between peers, this one is between a front end and its daemon).
- Inside one level changes are **additive only**: new commands, new fields in answers, new event kinds. A client ignores what it does not know; the daemon ignores unknown request fields, as now.
- Removing or changing a field raises `api`. The previous level stays served for at least two minor releases and the changelog says so.
- `client` says whether this daemon was started with `--client` (section 4).

### 3. New commands, all levels

- `chats` → contacts and groups in one list: `id`, `kind` (`contact`/`group`/`channel`/`notes`), name, unread count, muted, last activity. Muted and hidden follow the same rules as the apps (rule 18: nothing that is switched off shows up).
- `history {"chat", "before", "limit"}` → messages oldest to newest, at most 200 a call, the same records as `recv --json` plus `id`, `mine`, `status` (`sending`/`sent`/`delivered`/`read`/`failed`). Documents come as metadata; the bytes only through `recv`'s existing file path.
- `recv {"follow": true, "mark": false}` → the existing stream, with `mark: false` leaving messages unread. New record kinds: `receipt`, `contact` (state change). A client that does not know them skips them.
- `read {"chat", "upto"}` → marks read up to an id and sends the read receipt, as opening the chat does.

Text from contacts stays cleaned by `clean_text` (ADR-024). Markdown is passed as written; parsing it is the front end's job (section 6).

### 4. `termchat daemon --client`: the main identity

New commands that read the whole history or accept people work **only** when the daemon was started with `--client`:

- `history`, `requests` (pending contact requests and group invitations), `accept`, `decline`.

Without `--client` the daemon behaves as today: a server identity, no history, no accepting (rule 15 for scripts stays). With `--client` it is meant for the person's own identity, as an open TUI.

`--client` adds a **session token**: the daemon writes 32 random bytes to `$TERMCHAT_HOME/daemon.token` (`0600`) at start and removes it at stop; every connection's first line must be `{"cmd":"hello","token":"..."}`. This does not stop a process of the same user (it can read the file). It stops a process that only reaches the socket path (for example a sandbox with a bind-mounted folder), and it makes the boundary explicit in the code.

### 5. What a third-party front end can do

The same as the person: read every chat, send, accept contacts, leave groups. It cannot: get keys, the password, the state file, the safety-number secrets beyond the displayed number; open paths through the daemon (ADR-029, the command reads files).

The guide (`docs/guide/own-interface.md`, EN/RU) says plainly: a front end you install is code you trust with all your chats, as a terminal emulator that shows them.

### 6. Rules 9 and 16 for third-party front ends

Rules 9 and 16 bind our apps. We cannot bind someone else's. The guide asks front ends to keep them (no HTML, no remote images, no link previews, no auto-open; documents are bytes) and explains why, and our own example client follows them. A front end that breaks them is outside our threat model, and the guide says that too.

### 7. A small example, not a second app

`docs/guide/own-interface.md` carries one example in under 100 lines of Python (standard library only): `hello`, `chats`, `history`, a `recv` stream, `send`. No new crate, no new binary.

## Threat model

- **Without `--client`: nothing changes.**
- **With `--client`: any process of the user reads all chats without the password while the daemon runs.** The TUI and the desktop app hold the same keys in memory, but they do not offer them to other processes. This is the real new risk. It is the same as giving that user's processes a password file today (ADR-024), and the guide says not to run `--client` on a shared or untrusted account.
- **Accepting through the socket:** a local process can accept a stranger's request. It already can read the password from the terminal or the file; the guide says so. Rule 15 still holds on the wire: no search, no directory; only requests that already came.
- **Relay:** nothing new. Same queues, same traffic.
- **Panic wipe (ADR-079) and duress (ADR-024 §2):** a duress password opens the decoy profile in the daemon too; the socket serves whatever profile is open.

## Not a new cryptographic protocol (rule 1)

No new message types, no wire change, `UNDERSTANDS` unchanged. Only how a local process reaches the engine. No new dependency: the token uses the `getrandom` the client already has.

## Questions for the owner

1. Path A (the socket) and not B/C?
2. `--client` mode with the main identity, as in section 4: yes, or keep "never the main identity" and give front ends only what scripts have?
3. Accepting contact requests and invitations through the socket in `--client` mode: yes, or the person accepts in our apps only?
4. The session token: worth it, or drop it as theatre (same user reads the file)?
5. The Python example in the docs: yes, or only a description of the commands?

## Slices (after approval)

1. `hello`, `api`, `chats`, `history`, `read`, `recv mark:false` (`history` behind `--client`), negative tests for each, guide.
2. `receipt`/`contact` events, `requests`/`accept`/`decline`, the example client, site FAQ line.
