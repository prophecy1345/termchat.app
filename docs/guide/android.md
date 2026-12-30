---
title: "termchat.app on Android: install, notifications, battery, privacy"
description: "The termchat.app Android app without Google services: installing the APK, UnifiedPush wake-ups or staying connected, locking, screenshots, and updates."
---

# Android

Русская версия: [android.ru.md](android.ru.md).

The Android app needs Android 8.1 or newer and no Google services. [Install](install.md) it from Google Play or the APK from the releases; an F-Droid build is on its way with the same signature.

## The screens

- **Chats:** archived chats first, then your contacts (pinned on top, then the newest), then your groups; tap a heading to fold its section. ⋮ holds **Search all chats**, **Your invite**, **Add contact**, **New group**, **Devices** (see [Devices](devices.md)), **Settings**, **What's new** and **Lock**, and on a new device **Link to my main device**; **+** also adds a contact.
- **A chat:** ⋮ holds **Search**, **Send once**, **Mute**, **Safety number** and three sections that unfold with a tap: **History** (**Disappearing**, **No history**, **Export**, **Clear history**), **Contact** (**Rename**, **Icon**, **Pin**, **Archive**, **Introduce**) and **Block or delete** (**Block**, **Report to the relay operator**, **Delete**). Below are the disappearing timer (a crumbling envelope: a tap moves to the next time and says it), the paperclip for a file, the field and **Send**.
- **Share from another app:** pick termchat.app in the system's share sheet, then a chat or group. Text goes into the message field for you to send. Wait for the app to read a shared file (up to 25 MiB in a chat, 1 MiB in a group), then tap the chat once to send it. Sharing another file replaces the previous selection. termchat.app never opens files.
- **Long press** a chat or group in the list for its menu without opening it: **Rename**, **Mute**, **Icon**, **Pin**, **Archive**, **Block** and **Delete** for a contact, **Mute**, **Icon** and **Leave** for a group.
- **Long press** a message to answer, react, copy it, and edit or delete your own; see [Messages](messages.md). Where the conversation takes pins, the menu also holds **Pin**; the pinned message's own menu holds **Unpin** instead. The pinned message shows as a bar over the messages; a tap scrolls to it, opening its thread for a thread reply, and a long press opens the message's menu.
- **Your invite** shows a QR code for another phone or the desktop app to scan; **Add contact** has **Scan QR code**. See [Contacts](contacts.md).
- **Statuses:** with **Status** on in Settings, ⋮ holds **Set status**; yours shows under your nickname, a contact's in the list and the chat header, with a moon when they ask quiet. See [Messages](messages.md#your-status).

## Groups

A small private group of up to 32 devices (32 people with one each; fewer when members use several), by invitation only. Nobody can find it.

- **Create:** ⋮ → **New group**, then a name. You are its main admin.
- **Invite:** ⋮ → **Group** → **Invite** in the group. Any admin invites, only their own contacts, on a version that knows groups; an invited one shows **Invited** with a check mark.
- **Join:** the contact shows **GROUP INVITE** in the list; their chat has **Join** and **Decline**.
- **In the group:** each message shows who wrote it, each name in a colour of its own; edits, deletes and reactions work as in a chat, and an answer opens the message's [thread](messages.md#threads). Only the main admin sets the timer (⋮ → **History** → **Disappearing**). **New poll** and **New event** are in the group menu under **Create**; see [Messages](messages.md#group-events).
- **Join code:** in **Members** the main admin presses **Group code**: a one-time code anyone can paste in their usual add-contact screen to join without being the admin's contact, with no confirmation asked. One join per code, at most one live code per group; it dies in a day, when the group moves and when the admin leaves or loses the role. The code's dialog copies (**Copy**) and revokes (**Revoke**) it. The one who joined is an ordinary member; only the issuer and the joiner know a code was used. The joiner's linked devices follow their primary in through the main admin, still without a contact, once the admin's app is 0.85 or newer; a device they remove leaves the group with its next move.
- **Joining with a code:** paste the code on the add-contact screen and press **Add**. The consent screen shows the issuer's fingerprint; the group's name appears only once you are in. Pick the nickname members will see and press **Join group**. Needs a version that knows join codes on both sides.
- **Block a member:** in **Members**, ⋮ beside their name → **Block in groups**. Their new posts stay hidden in every group of yours and their private contact requests are refused; the group itself, key exchange and moderation keep working, and they are not told. **Unblock in groups** lifts it. Blocking is this device's, like contact blocks.
- **Report a member:** in **Members**, ⋮ beside their name → **Report and block**. Type in your own words what they did: exactly that text goes to the operator of the relay hosting the group, who reads it. Nothing else is attached: no history, no keys, no names. The member gets blocked in your groups either way, even if the report cannot be sent.
- **Members:** tap the group's name, or ⋮ → **Members**. The main admin removes people there (⋮ beside a member → **Remove**): the group moves to a new queue, and they read nothing from then on.
- **Moderation log:** ⋮ → **Group** → **Moderation log** shows the verified member, admin, moderator, pin, mention label and channel actions this device knows, newest first. It starts when this device joins and starts anew after Clear history or a rejoin; rows whose signer cannot be verified after a catch-up gap are marked.
- **Admins:** up to 4, marked MAIN ADMIN and ADMIN. In **Members**, ⋮ beside a member gives the main admin **Make admin** or **Remove admin**, **Hand over** and **Hand over and leave**. Another admin can only invite their own contacts, and has **Step down** beside their own name. Only the main admin removes people, sets the timer and makes admins. If the main admin leaves, the admin made first takes over. Every member's app must be updated first. Make admins only of people you trust: an admin can cut a member off at the relay ([ADR-042](https://github.com/prophecy1345/termchat.app/blob/main/docs/adr/042-group-admins.md)).
- **Your group profile:** the group menu picks your own nickname and icon in this group; see [Messages](messages.md#your-group-profile).
- **Group emoji pack:** the group menu shows it only to the main admin (to attach or remove one of their packs) and in a group that has one (to add it to your own packs); see [Emoji and packs](https://github.com/prophecy1345/termchat.app/blob/main/docs/emoji-packs.md#a-pack-for-a-group).
- **Moderators:** the main admin makes an ordinary member one with **Make moderator** in **Members**, and takes the role back there. A moderator or admin has **Delete for everyone** on ordinary members' text messages and **Mute** beside ordinary members; the choices are exactly **1 hour**, **1 day** and **7 days**. A removed message shows "Message removed by" and the moderator's name. A muted member's input is replaced by the local end time. The timeout is cooperative: a modified client can still write, so it is not a ban.
- **Leave:** ⋮ → **Leave**. The others are told; the chat stays, read-only.

A new member does not see what was said before they joined. Documents go to the group as in a chat (up to 1 MiB, saved only by hand).

## Messages while the app is closed

Messages arrive while the app is open. For new messages while it is closed, pick one way in **Settings → Notifications**:

- **Wake-ups through UnifiedPush** (lighter on battery). Install a distributor such as [ntfy](https://ntfy.sh) from F-Droid or Google Play, turn its battery optimisation off, then turn wake-ups on in termchat.app. When a message waits, the relay pings your push server, and the phone shows "New message". The relay keeps your push address; the push server sees when you get messages, not from whom.
- **Stay connected in the background.** No extra app, but it costs battery, shows a permanent "termchat.app is connected" notice and keeps your keys in memory: the app then no longer locks itself in the background. While the app is unlocked, a restart (an update, a reboot) does not ask for the password; after Lock it does.

**New messages** turns the notification on or off. It always says just "termchat.app: New message", with no name and no text, because Android keeps a history of notifications outside the app. **Notification sound** opens Android's settings for the messages channel, where you choose the sound; the app stores no path, so there is nothing to put in a backup. Android keeps the choice when the channel is created again at startup.

## Nearby, without the internet

Two contacts on the same Wi-Fi can write to each other from phone to phone, with no relay and no internet. It is off by default: **Settings → Features → Nearby**, on both phones.

- You must be contacts already, and both apps must have had internet once after Nearby was turned on, to give each other the keys for it. That takes about a minute.
- **NEARBY** under the name in a chat means the two phones talk directly now. What you write goes that way first; the relay hears nothing of a message the other phone has confirmed.
- A small icon of two phones beside the time marks a message that went from phone to phone. The icons are not saved: once you lock or restart the app, older messages have none, like those that went through the relay.
- With no Wi-Fi around, turn on the hotspot of one phone and join it with the other. It needs no mobile data. Whether a hotspot works in airplane mode depends on the phone.
- Texts, edits, deletes and reactions in a chat between two people go nearby. Documents, groups, incognito contacts and linked devices wait for the relay.
- If you sent a document that may still be waiting on the relay, newer messages to that contact wait for the internet too, so that nothing is lost.
- It works while the app is open and unlocked, or with **Stay connected in the background**.

Everyone on that Wi-Fi can see that your phone has termchat.app, and whoever runs or listens to the network can see that your two phones talk. They cannot read or change anything. Nearby goes directly, not through Tor. Leave it off where being found is a danger.

Android 17 asks for access to nearby devices when you turn it on. termchat.app never asks for your location.

No Wi-Fi in reach at all? [Messages carried by hand](settings.md#messages-carried-by-hand), in a file on a USB stick.

## Voice and video calls

Off by default: [Voice and video calls](calls.md). The phone rings only while termchat.app is unlocked and connected.

Recording [voice messages](messages.md#voice-messages) has a switch of its own next to it. Leaving the app or an incoming call stops a recording and keeps it.

## Books

Off by default: [Books](books.md), a reader for FB2 and EPUB. Locking closes the book and stops adding one.

## If I go silent

Off by default: [a message for people you choose](silence.md), sent if you use none of your devices for days. Where the phone keeps it, **Stay connected in the background** has to stay on.

## Privacy on the phone

- The app's screen cannot be captured: screenshots and the recent-apps preview stay blank.
- It locks after 1, 5, 15 or 30 minutes without a touch (**Settings → Notifications → Lock after**), and at once with ⋮ → **Lock**.
- **Settings → Security → App icon** shows the app on the home screen as `Calculator` or `Notes`, and **Panic wipe** erases the phone when you hold the chat list title for 3 seconds. Both are off by default; what they do and do not hide is in [Backups, locking, wiping](safety.md#panic-wipe-android).
- Messages stay in the app. Copy (from the long press) marks the clip as sensitive, so keyboards and the clipboard preview keep it out of sight.
- From the first unlock after your first backup, the saved state is also bound to this phone's hardware key store (Android Keystore): a copy of the app's files does not open anywhere else. If the phone ever loses that key (rare: a system fault or update), your password alone no longer opens the state, and the lock screen offers **Restore** from your backup. The backup itself still opens on any phone with its password.

## Updates

When a newer version is out, **What's new** in the menu gets a dot and its window has a button to where you installed the app from: **Open Google Play**, **Open F-Droid** or **Open releases page** (GitHub). The button opens that store or page outside termchat.app; nothing is downloaded by the app itself. If you installed from Google Play, the chat list shows no note: Play updates the app by itself, sometimes hours after the release. Otherwise the chat list shows a note too. An APK installs over the old one; your data stays.
