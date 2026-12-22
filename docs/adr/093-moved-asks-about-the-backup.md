# ADR-093: `MOVED` asks about the backup it is about to erase

Status: **implemented** for 0.92.0 (accepted by the owner 2026-12-22). Checked on an emulator with a backup in Downloads; a cloud and a USB stick are still to be tried on a real phone. Русская версия: [093-moved-asks-about-the-backup.ru.md](093-moved-asks-about-the-backup.ru.md). Extends [ADR-003](003-duress-password.md) ("Backups on this device") and [ADR-009](009-leaving.md) (`MOVED`). Follows from option B of [ADR-092](092-a-second-password-opens-other-chats.md).

## Context

The owner chose "travel mode": a backup goes elsewhere, the phone is wiped with `MOVED`, a restore follows at home. Checking it turned up a trap that is there today as well, in an ordinary move:

- By ADR-003 any wipe erases the backups that are still where the app wrote them. For the duress password that is right: a backup would give the person away.
- `MOVED` does the same, silently. If the backup was saved to a USB stick that is still plugged in, or straight to a cloud through Android's save dialog, `MOVED` erases it too. There may be no second copy, and then the identity is gone for good.
- Nor does `MOVED` check that there is a backup at all.

## Decision

1. **`MOVED` first looks at what it will erase.** A listed backup counts as found if the file is there and its id matches (the check the wipe already makes).
   - Found: the app shows where it is and asks: `Erase it too`, `Keep the backup` or `Cancel`. Beside it: "Kept on this device, it can be found by whoever searches it".
   - `Keep the backup` takes the backups found off the list, and the wipe leaves them alone. The list itself is erased as before.
   - Only what was named is erased, and only if it is still the same file. A backup that could not be checked is named as such and stays; so does one that turns up after the question (audit 2026-12-22, finding 3).
   - This account never had a backup (`needs_backup`): "You have no backup. Without one this identity is gone for good." Go on or cancel.
   - Not found: as now, no question.
   - Android could not look: nothing is erased, and it says so.
2. **Android reads the backup back** from where it saved it and compares the bytes, up to five times a second apart, as a cloud may take a moment. No match: an error, and the backup reminder stays. The terminal and the desktop app write the file themselves, with `fsync`, and do not need this.
3. **No backup among the app's own files.** A name such as `settings.json` beside the state is refused, as the wipe takes that file whatever was promised. For one saved there earlier `MOVED` stops and asks to move it (audit 2026-12-22, finding 4).
4. **The other wipes do not change.** The duress password, the panic wipe and `WIPE` erase backups silently and at once. A question there would give the person away or cost time.
5. **There is no "travel mode" button.** The path is made of what exists: `Back up`, `MOVED`, `Restore`. The guide has the order, [Travelling](../guide/travel.md). One more row in the settings would add nothing (rule 18).

Android, desktop and terminal. The protocol, file formats and cryptography do not change, and there are no new dependencies.

## Cost

One question for whoever types `MOVED` without having moved the backup. Whoever picks `Keep the backup` and forgets the file on the phone leaves their identity there under the backup's password. That is why the line about it is beside the button.

## Rejected

- **`MOVED` never touches backups.** A file forgotten in the downloads would then stay on the phone silently. That is worse than a question.
- **Not listing a backup made for a trip.** The app does not know what a backup is for, and the duress password would no longer find it.
- **A wizard of several screens.** More code on three platforms for the same three steps.

## Acceptance

- The backup is in place: `MOVED` asks; `Keep` leaves the file byte for byte as it was, and the identity restores from it; `Erase` removes it; `Cancel` changes nothing.
- Another file is at that path: no question, and the file is untouched.
- The duress password, the panic wipe and `WIPE` erase the backup without asking, as before.
- Android: a damaged write to the document gives an error, and the backup does not count as made.

## Question for the owner

Accept, for 0.92.0? I propose yes.
