---
title: "Travelling with termchat.app: leave your account at home"
description: "Before a border or a risky trip: move your termchat.app identity off the phone, take an empty app with you, and get everything back at home. What is lost and what the phone still shows."
---

# Travelling

Русская версия: [travel.ru.md](travel.ru.md).

What is not on the phone cannot be found on it. If your phone may be searched or copied on the way, leave your account at home and take an app without it.

This is stronger than any password: it also holds when the phone is copied twice, going in and coming out. The [duress password](safety.md#duress-password) is for another case, when the account is on the phone and there is no time.

Do this a few days ahead, not at the airport.

## What you lose

- **Your message history on this phone, notes and documents included.** A backup holds your identity and contacts, never messages. Save the documents you need somewhere else first.
- **Linked devices.** A restore drops them: link them again.
- **Messages in between.** What people send between the backup and the first connection of the restored app may never open. Warn those who matter.
- **Your contacts on the trip.** The phone does not have them.
- **[If I go silent](silence.md)**, if you use it: the message is in no backup. Turn it off before you go, or a device of yours that nobody opens at home may send it.

## Way 1: the account stays on a computer at home

The better way: you see that the backup works before anything is erased, and your contacts keep an address that answers.

1. On the phone: **Settings → Security → Back up your identity**. Make it now, even if you have an older one.
2. Copy the file to the computer. Quit termchat.app on the phone and do not open it again until step 5.
3. On the computer, start termchat.app and restore from the backup: **Restore from a backup** on the first screen of the desktop app, **Ctrl+B** in the terminal.
4. Check that your contacts are there and write to each. In each group check the members and press **Resume** (`u` in the member list in the terminal).
5. On the phone: **Settings → Security → Wipe everything from this phone**, and type **`MOVED`**. Not `WIPE`: that deletes the account, on the computer too.
6. Delete every other copy of the backup from the phone, the "recently deleted" folder of the file manager included.

While the computer is off or the app on it is locked, messages wait on the relay for 14 days, then they are gone. On a longer trip someone at home has to unlock it now and then.

**Back home:** either link the phone to the computer ([Devices](devices.md)), and the computer stays the main device; or make a backup on the computer, restore it on the phone, and type `MOVED` on the computer.

## Way 2: only a backup stays at home

For when there is no computer to leave it on. Nothing receives your messages meanwhile: what comes during the trip is most likely lost.

1. On the phone, make a backup and save it to the phone itself.
2. **Copy it to storage that stays at home,** and check that the copy is there and has the same size. Two copies in two places are better: without the file and its password nothing brings your identity back.
3. Unplug the storage. Then wipe with **`MOVED`**, as in step 5 above.

**Back home:** wipe the app again if you used it on the trip, then **Restore** on the first screen.

## Do not lose the backup to the wipe

termchat.app remembers where it wrote a backup, and **a wipe erases the backup that is still there, `MOVED` included**. That holds for a USB stick that is plugged in, and for a cloud folder picked in the save dialog: the file goes from the cloud too. So save to the phone first, copy the file elsewhere yourself, and only then wipe. A copy you made is not touched.

Since 0.92.0 `MOVED` asks first: it says where the backup is and offers **Erase it too** or **Keep the backup**. Before a trip, erase the one on the phone, once you have checked your copy: a kept backup can be found, and with its password it opens your account. Older versions erase it without asking.

## On the trip

- **A new identity.** An app that was just installed and is empty raises questions. Create a new identity, add the few people you need by invite, and compare safety numbers. They see it as a new contact.
- **Or no app at all.** Uninstall termchat.app after the wipe and install it again when you arrive.
- When you leave, wipe the travel identity: **`WIPE`** if you will not need it again.

## What the phone still shows

- That termchat.app is or was installed: Android's own records and the store's list of your apps.
- Files you saved from chats, and screenshots: they live outside termchat.app.
- A backup in a cloud whose account is signed in on the phone.
- What is not on your phone at all: your contacts keep their side of every chat, and their phones can be searched too.
- Old blocks of the phone's storage may survive a wipe for a while. They are encrypted, and on Android the key they need is deleted with the wipe, provided the phone had made a backup before and was unlocked since.

Lying to an official or destroying data after a demand can be a crime where you are. Emptying your own phone before a trip usually is not, but check the rules of the countries you cross.
