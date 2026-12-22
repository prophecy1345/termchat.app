# ADR-092: a second password opens other chats (Android)

Status: **postponed**: the owner chose option B, "travel mode" (2026-12-22, question 1); option A is neither accepted nor rejected. No code. Option B: the [guide](../guide/travel.md) and [ADR-093](093-moved-asks-about-the-backup.md). Русская версия: [092-a-second-password-opens-other-chats.ru.md](092-a-second-password-opens-other-chats.ru.md). PLAN H4. Builds on [ADR-003](003-duress-password.md) (two slots; it left this option for later), [ADR-070](070-android-keystore.md) and [ADR-088](088-an-old-copy-of-the-state-does-not-open.md) (state bound to the phone), [ADR-083](083-stay-connected-resume.md) ("stay connected"), [ADR-086](086-push-endpoints-stay-on-the-device.md) (push).

## Context

Someone is made to open the app: at a border, at home, under arrest. The duress password (ADR-003) erases everything, but an empty app looks like a trap in itself, and erasing may be a crime. What is needed is a password that opens ordinary, harmless chats, with no way to prove from the phone that there are others.

Below, the **real profile** is the one being hidden and the **spare** one is the one being shown.

Two ciphertexts in a file are easy. What surrounds them is hard: the size of the file, the number of push subscriptions, the times of reminders, extra files. One such detail that the spare profile does not explain gives the real one away. So most of this ADR is about details.

## What we promise and what we do not

We promise: whoever gets the phone or a copy of it **once**, along with the spare profile's password, cannot prove from the app's files that there is a real one.

We do not promise anything against:

- **Two copies of the phone taken at different times.** If the real profile was used in between, the second area of the file has changed. In an ordinary install it never changes. That is proof. Example: a phone copied on entering a country and again on leaving.
- **Knowledge from elsewhere.** A contact whose phone has already been read shows your real chat and fingerprint. So does your second device, or a backup that was found and opened.
- **Behaviour.** Android remembers that the app was opened every day, while the last message in the spare profile is from spring. The spare one has to be used.
- **An unlocked real profile**, root or malware on the phone, a recording of the password being typed.
- **Pressure.** The code is open. Whoever makes the demand knows a second password is possible and may not believe you. Nobody can prove that they have **no** second password, including people who never set one. Every Android user pays this price; see question 1.

We write "impossible to detect" nowhere (rule 10).

## Decision

### 1. A file with two equal areas, for everyone

State on Android gets version 4:

```
state:         header | seal 0 | seal 1 | area 0 | area 1
area:          nonce 24 | ciphertext, padded to the bucket size
state.device:  slot 0 | slot 1 | seal 0 | seal 1   (under the Keystore key)
```

- Slot `i` opens area `i`. Chance decides which is whose.
- **Every install has the second area.** If it is not needed, it holds random bytes. So its presence means nothing. Without this the feature is pointless.
- Both areas always have the same size: 1, 2, 4, 8 MiB and so on. 1 MiB holds about 2,700 short messages (measured: about 380 bytes per message in our JSON). The size grows when either area runs out and never shrinks, in any install. A large file with short chats can therefore be explained: deleted history, or a document received once.
- The padding is inside the ciphertext, as spaces after the JSON. When the neighbour grows, our area gets a random tail. Opening tries the bucket sizes from the largest down.
- A save rewrites the whole file in one operation, as now. The other area is copied byte for byte. Two separate files will not do: their write times would show which was used yesterday.

### 2. The cryptography stays

No new primitives: Argon2id for both slots, XChaCha20-Poly1305 for an area, the Keystore's AES-GCM for `state.device`. The AAD of an area is the header, its seal and its number. The spare profile's slot holds an ordinary DEK, like the main one.

The password check does not change: both slots are always computed, one area is decrypted, and the areas are equal in size. The time does not say which profile opened.

The seal of ADR-088 becomes separate for each area. The open profile changes its own and carries the other over. An old copy of the files still does not open.

This is a new storage format, not a new protocol, but since it touches rule 1 it needs an explicit yes (question 2).

### 3. The profiles do not know of each other, as far as possible

- **The spare one knows nothing of the real one.** It holds no flag and no warning: anyone who opened it would read them.
- **The real one knows** that the second password opens other chats. That flag is inside it and turns on the limits of section 5.

This has a dangerous consequence. Setting a second password in the spare profile destroys the real one, and the app cannot warn only its owner. So the warning is the same for everyone, always: "Replaces the previous second password and everything it opened".

### 4. The second password erases or opens

There are two slots, so it is one or the other. `Duress password` in Settings becomes `Second password`:

- `Erases everything`: as now;
- `Opens other chats`: makes a new, empty identity in the other area.

It is available once the state is bound to the phone, that is, after the first backup. Until then the row asks for a backup first. The rules are those of the duress password: a distance of at least 4 from the main one, and the strength check.

Everything can still be erased from the spare profile: `WIPE` or the panic wipe (ADR-079). Both areas go. The real profile's contacts are not told.

### 5. Limits of the real profile

Each closes a trace that exists in the code today:

| Trace | Why it gives the profile away | What the real profile does |
|---|---|---|
| Push | every queue has its own subscription in the distributor app: 30 subscriptions with two contacts | push is off; setting this up removes every subscription |
| Resume file | with "stay connected" it opens the profile without a password | not written; a restart asks for the password |
| Large documents (over 1 MiB) | they are separate files, and the spare profile would take them for leftovers and erase them | off; those already here must be saved or deleted first |
| Reminders | their times are in the settings in plain sight | off |
| List of backups | the `backups` file shows the path of a backup | a new backup is not listed, so a wipe will not erase it; the screen says so and asks to keep it off the phone |

"Stay connected" stays: while the profile is open, messages arrive. While it is locked, or the spare one is open, nothing arrives and messages wait on the relay for up to 14 days.

The spare profile has no limits. It is marked as backed up from the start: a version 4 file that says "No backup yet" would be evidence in itself, because an ordinary install never has that. It has no working backup, though.

Shared by both: theme, disguise, lock time, Tor and the other settings. The Tor folder is shared too.

### 6. Moving over

Android moves to version 4 at the first unlock after the update, if the state is already bound to the phone. Nothing changes on screen (rule 18). The order of writes is that of ADR-088: `state.device` first, then `state`, then the old key is deleted. An older app does not open version 4.

The desktop app and the terminal are not part of this ADR. Disk snapshots there (Time Machine, btrfs) give exactly the second copy we have no protection from, and the state is not bound to the device.

## Cost

- **For everyone on Android:** a file of at least 2 MiB instead of tens or hundreds of KiB, written whole at every save, up to once a second in a busy chat. Battery and write time must be measured before the format is fixed: if a save takes over 100 ms on a slow phone, the buckets start at 512 KiB.
- **For everyone on Android:** no way to prove that there is no second profile.
- **For those who turn it on:** section 5. The main inconvenience is no push.
- It is a lot of work: the format in `core`, the engine, Android, the threat model, a security review.

## Options considered

- **B. "Travel mode": the real profile is not on the phone.** Before the trip a backup goes elsewhere and the phone is wiped; a new identity on the trip; a restore at home. It works against any copy of the phone, two included: there is nothing to find. Almost all of it exists. Downsides: a backup holds no message history, your contacts are out of reach on the trip, and the backup must be kept somewhere safe. It needs only a wizard and an article. **Against forensics it is stronger than option A.**
- **C. Simply a second file with another password.** Cheap. It hides from someone looking at the screen, but anyone who sees the files sees the second profile too. It looks like protection that is not there.
- **A third slot**, to have both the wipe and the spare profile. Every unlock takes half as long again, for everyone. Possible later.
- **A random second area only for those who turned it on.** Its presence would be the proof.
- **Changing the second area at every save**, so that two copies say nothing. The spare profile cannot re-encrypt the other area without its key, and with the key it would know of it. Our libraries have no ready answer, and we may not build our own (rule 1).

## Order, if accepted

1. Measure writing 2 and 4 MiB on a real, slow phone.
2. `core`: format version 4, negative tests, fuzzing.
3. Engine: moving over, the second profile, the limits of section 5.
4. Android, documentation in both languages, the threat model.
5. A security review before release. The format and the feature ship in one release.

## Acceptance

- The file of an ordinary install and one with two profiles match in size and layout; from the spare profile only random bytes are visible.
- Any sequence of saves, growth and password changes in one profile leaves the other able to open.
- A failure at any step of a write leaves both profiles able to open.
- An old copy of the files opens with neither password.
- After the real profile was used and locked, the app's folder, settings, alarms and push subscriptions hold nothing the spare one does not explain.
- The main, second and wrong password take the same time until the decision.
- A wipe from either profile destroys both.

## Questions for the owner

1. **Do we build option A at all**, given its price for everyone: a file of 2 MiB or more, and no way to prove there is no second profile? Or option B, or B first and A later? **I propose B first:** it is cheaper, more honest against forensics and changes nothing for anyone else. A is for another case: a phone taken without warning.
2. If A: do you accept a new storage format from the existing primitives under rule 1? I propose yes.
3. If A: the second password either erases or opens, without a third slot? I propose yes.
4. If A: are the limits of section 5 (no push, large documents or reminders) acceptable? Without them the promise is false.
5. If A: Android only? I propose yes.
