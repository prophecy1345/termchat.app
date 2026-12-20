# ADR-083: Android, an unlocked app reopens without the password after a restart in "stay connected"

Status: **accepted** (owner, 2026-12-20: a lock always locks; the setting gets the line of question 2). Русская версия: [083-stay-connected-resume.ru.md](083-stay-connected-resume.ru.md). Builds on [ADR-011](011-android-client.md) (Android), [ADR-012](012-push.md) ("stay connected"), [ADR-021](021-lock-timeout.md) (lock timeout), [ADR-003](003-duress-password.md) (duress password), [ADR-070](070-android-keystore.md) (the state key in Android Keystore) and [ADR-079](079-android-disguise-and-panic-wipe.md) (panic wipe). Amends ADR-070 for "stay connected" only.

## Context

The owner reports: after an update the Android app asks for the password again, even when the person turned the lock off. On Android "the lock off" means **stay connected** (ADR-012): the app keeps its connection in the background and time in the background does not count towards the idle lock. The unlocked state lives only in process memory. An update, a reboot or Android killing the process ends that memory, and the next start shows the lock screen.

The owner's choice (2026-12-20): with "stay connected" on, **any** restart of an unlocked app reopens it without the password: an update from any store, a reboot, a killed process. With "stay connected" off nothing changes: the lock screen asks for the password at every start, as today.

ADR-070 rejected keeping the raw DEK under a Keystore key, because one platform decryption then opens the state without the password. This ADR takes exactly that step, on purpose and only while the person has chosen "stay connected" and the app is unlocked.

## Decision

1. **The resume blob.** While the account is open and "stay connected" is on, the engine hands the app the secret part of the unlocked file key it keeps in memory today for saving without Argon2: the index of the real slot and the DEK, 33 bytes, as one opaque byte string in `Zeroizing` memory. The rest of the file key comes back at start from where it already lives: the header, the KDF parameters and the previous DEKs of ADR-070 amendment 1 from the state file, the two slots from the state file (version 1) or the device wrapper (version 2). A blob whose DEK does not open the body is an error.
2. **Stored under Keystore only.** The app encrypts the blob with a second Android Keystore key (AES-256-GCM, its own alias `termchat-resume`, StrongBox when available, as ADR-070) and writes it to `filesDir/resume`. Where the platform allows (API 28+), the key is created with `setUnlockedDeviceRequired(true)`: it works only while the phone itself is unlocked. The plaintext blob never touches the disk.
3. **When it exists.** Written at unlock while "stay connected" is on, when "stay connected" is turned on in an open account, and after every change of the file key (password change, a fresh DEK). It exists only while the account is open.
4. **When it goes.** Deleted, together with its Keystore alias where the key is not needed again, when: "stay connected" is turned off; the app locks (idle lock in the foreground, the Lock button); the account is closed or removed; a duress password, panic wipe (ADR-079) or any wipe runs; it fails to decrypt or to open the state. A lock always locks: after a lock the next start asks for the password, whatever the setting.
5. **At start.** If "stay connected" is on and `resume` exists, the app decrypts it and the engine opens the state file with that file key directly, without Argon2 and without asking. If anything fails, the blob is deleted and the lock screen asks for the password, as today. If "stay connected" is off, `resume` is not read, and is deleted if found.
6. **Desktop and terminal are untouched.** This is Android only.

## What it costs

- **Who holds the unlocked phone opens termchat.app.** With "stay connected" on, the app password no longer protects against someone who has the phone unlocked after a reboot or a killed process. Before, it did. This is the price of the choice, stated in the "stay connected" setting text.
- **The duress password is not asked** at such a start, so it cannot be used then. It still works at the next real lock screen.
- **Root, a compromised OS or TEE, or malware in the app's process** can use the Keystore key and open the state without the password. Under ADR-070 such an attacker still needed the password (or an offline search of it); here they do not while the blob exists.
- **A copy of `filesDir`** without the phone's Keystore opens nothing: the blob is useless off the device, as in ADR-070.
- **Before the first unlock of the phone after a reboot** the key does not work on API 28+ (point 2), so the app waits for the phone to be unlocked; on API 27 it does not wait.

## Not a new cryptographic protocol (rule 1)

Android Keystore is used, as in ADR-070, only as the platform's AES-256-GCM AEAD over an opaque byte string. No new KDF, no key splitting, no change to the state format, Olm, Megolm, the relay protocol or backups. The engine only learns to serialize the file key it already holds and to open the state with it.

## Rejected

- **Keep the password under Keystore.** The password may be reused elsewhere; the file key is worth less outside termchat.app.
- **Only the app's own Update button.** Updates from Play or F-Droid and reboots would still ask; the owner wants any restart.
- **Biometric or device credential on each start** (`setUserAuthenticationRequired`). A second lock screen the person turned off on purpose.

## Questions for the owner

1. Is "a lock always locks" (point 4) right: after the idle lock in the foreground or the Lock button, the next start asks for the password even with "stay connected"?
2. Setting text: add one line under "stay connected": "A restart does not ask for the password while the app is unlocked."
