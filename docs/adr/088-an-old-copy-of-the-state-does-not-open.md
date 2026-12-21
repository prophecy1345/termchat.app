# ADR-088: an old copy of the state does not open on Android

Status: **implemented in 0.89.0** (accepted by the owner 2026-12-21: with ADR-087; desktop and terminal stay a stated limit). Русская версия: [088-an-old-copy-of-the-state-does-not-open.ru.md](088-an-old-copy-of-the-state-does-not-open.ru.md). Amends [ADR-070](070-android-keystore.md) (device-bound state) and [ADR-083](083-stay-connected-resume.md) (the resume blob). Closes findings X-446c and X-888f of the [review of 2026-12-21](../security/review-2026-12-21c.md).

## Context

Someone who copies the app's private files at one moment and can write them back later can put the account back to that moment. The copy needs root, an exploit or a forensic tool on the phone; the write-back needs the same access again. ADR-087 covers the same kind of rollback through a backup. This ADR covers the files themselves.

1. **State body (X-446c).** In version 2 the DEK stays the same for the life of the file (ADR-070 §7), and the body's AAD is the public header, which does not change either. An older `state` therefore opens with today's `state.device`. An older `state.device` holds the password slots of its time, so it also brings an old password back after a change. A rolled-back body brings back removed devices, contacts, blocks and older Olm and Megolm state.
2. **Resume blob (X-888f).** The resume file is encrypted under one Keystore key that lives for as long as "stay connected" is on, with a fixed AAD. It holds the DEK. An old resume file together with an old `state` opens without the password, which is worse than point 1.

A Keystore key does not leave the secure hardware, and a deleted one does not come back from a copy of the files. A key that changes is the anchor this ADR builds on. A counter kept in the files alone is not enough: the old copy holds the old counter too.

## Decision

1. **A seal.** Version-2 state gets 16 random bytes, the seal. They are stored in the plaintext of `state.device`, next to the slots, and the body is sealed with `header || seal` as AAD. A body opens only with the `state.device` of its own seal. No new primitive: the same XChaCha20-Poly1305 and the same AES-GCM wrapper, with 16 more bytes in each.
2. **A new seal means a new Keystore key.** On each new seal the wrapper key is replaced: the new `state.device` is written under a new alias, and the old alias is deleted once the new state is on disk. The order is the same as in the migration: the new side file first, then the state rename, then the old alias is deleted. If the app crashes in between, the next start tries both side files and finishes the step. A copy from before then has a `state.device` that no key opens, and its body does not open with the new one.
3. **When the seal changes.**
   - At every unlock, by password or by resume.
   - At every change that a rollback would undo: a password or duress password change, `remove_device`, a block, a refused request, a deleted contact, a member removed from a group (the same list that sets `changed_since_backup` in ADR-087), and a restore.
   - Ordinary saves (messages, reads) keep the seal. A rollback inside one seal can only undo what has happened since the last unlock or the last such change, and it never brings back a removed device, a blocked person or an old password.
4. **Resume.** A resume opens the state through `state.device` like a password does, so it gets the same check: the device file's seal must be the state's. An old resume file with an old state needs the old `state.device`, whose key is gone. Each `ResumeStore.save` makes a new Keystore key and deletes the old one, so an old resume file opens nothing either. The blob itself stays `real | dek`, 33 bytes (implementation note, 2026-12-21: a seal in the blob adds no check the device file does not already make).
5. **Version and migration.** The state header version becomes 3, so a file says which AAD it uses; the seal follows the header in the file. `state.device` goes to version 2: `version | alias | payload`, 222 bytes, where the alias (0 or 1) names which of the two Keystore keys wrapped it, and the plaintext is the slots and the seal, 192 bytes. A version-2 state with a version-1 side file (key 0) takes its first seal at the next unlock, and older apps do not open version 3, as with version 2.
6. **Not changed.** Version-1 files (desktop, terminal, Android before the first backup), backups, the relay and the protocol.

## What it does not do

- **Desktop and terminal.** A version-1 file has nothing outside the file to anchor a seal to. Someone who can write the user's home folder can also replace the program. The threat model says so. An OS keychain anchor is not done yet.
- **Root on a running phone.** Whoever runs code as the app can ask Keystore to unwrap, as ADR-070 already says. The seal stops copies from being put back later, not an attacker who is present at the time.
- **Inside one seal.** Messages and ratchet state between two seal changes can still be rolled back by someone who copied and restored the files in that window, without an unlock or a security change in between.

## What it costs

- One Keystore key generation per unlock and per security change. On StrongBox phones that can take up to about a second, once per such event, not per save.
- One more Keystore alias for a short time, and a new state file version.
- About 16 bytes per file; no new dependency.

## Rejected

- **A save counter in the body and the side file.** Both are copied together, so an old pair agrees with itself. A counter needs an anchor that a copy does not bring back.
- **A new seal on every save.** A Keystore key generation per message is too slow on StrongBox and wears it.
- **A counter held by the relay.** The relay would learn when the app writes, and an offline start could not check it.
- **A fresh DEK instead of a seal.** A new DEK needs the password to wrap it into the slots, and a block or a removal happens without the password.
- **Keystore rollback resistance.** It is not in the public Android API.

## Questions for the owner

1. Accept the plan?
2. In 0.89.0 together with ADR-087, or in a later release?
3. Desktop and terminal stay a stated limit for now?
