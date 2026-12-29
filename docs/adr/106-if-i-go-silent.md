# ADR-106: a message that goes out if I go silent

Status: **accepted** 2026-12-29 (owner: all five questions as proposed). Русская версия: [106-if-i-go-silent.ru.md](106-if-i-go-silent.ru.md). PLAN.md H7. Builds on [ADR-028](028-second-device.md) (devices), [ADR-029](029-daemon.md) (daemon), [ADR-031](031-watch.md) (the same idea for servers) and [ADR-083](083-stay-connected-resume.md) (Android, "stay connected"). No new cryptography. Two new messages between a person's own devices.

## Context

Someone travels alone, lives alone or works where people disappear. They want chosen contacts to get a message they wrote in advance if they have not opened termchat.app for N days.

The hard part is who sends it. A phone that is broken, flat, switched off or locked sends nothing, and that is the very case this is for. A locked termchat.app has no keys in memory (ADR-021), and every app locks after 5 idle minutes by default. So with the default settings on a single phone the message would never go.

## Decision

### 1. One device keeps the message: the keeper

- The text, the contacts and the number of days live on **one** device, which the person picks by setting it up there. That device sends. The others hold nothing.
- The keeper must be on, online and unlocked when the time comes. The best one is a linked terminal at home running `termchat daemon`. A desktop with **Lock after: Never** and a phone with **Stay connected** work too, less surely.
- A device whose settings would lock it does not take the setup and says what to change. If the setting is changed later, the app warns first.
- One keeper per person. Setting up a second one asks, then turns the first one off once it hears of it.

### 2. What counts as a sign of life

- A password typed to unlock, or a key press, click or touch in an unlocked app. Reading is enough.
- **Not** a sign: the app starting by itself, reopening without the password (ADR-083), a message arriving, anything a script does through the daemon, or the duress password.
- `termchat alive` is an explicit sign, for a person at a terminal. It asks for the password even when the daemon runs, so a forgotten cron job cannot vouch for someone.

Each of the person's devices tells the keeper, at most once in 12 hours, that it was used. An own device too old to say so does not count, and the setup lists such devices by name. While the warning stands, a device that is used says so at once, and again each minute until the keeper answers.

### 3. Warn first, send later

1. At N days without a sign the keeper starts a **warning of 24 hours**. It shows on every device of the person, also on a locked one. The notification says "Open termchat.app" and nothing about the reason.
2. Any sign of life ends the warning and starts the count again.
3. After 24 hours the message goes to each contact, at a random moment within a minute of the others.
4. **Never without a warning that has stood for 24 hours while the keeper was running.** A keeper switched on after a month away warns first. The 24 hours are measured on the monotonic clock, so a wrong wall clock cannot send anything at once.

Every device also knows the date the keeper last confirmed. If the keeper cannot be reached, the phone warns by itself when that date comes near.

### 4. What the contacts get

- An ordinary message in the one-to-one chat, so every version reads it.
- The first line is fixed: "Sent automatically: I have not opened termchat.app for 7 days." The person's own text follows.
- Up to 5 accepted contacts. No groups: a mistake there reaches people who cannot place it.
- It goes once, then the feature is off on the keeper. When the person is back, the app shows who got it and when, and offers a button **I am back** that sends one line to the same contacts. Nothing goes by itself.
- Contacts are not told in advance. The setup advises telling them, so that they know what to do.

### 5. The settings

- **Settings → Features → If I go silent**, off by default (rule 18). Off, it leaves no trace anywhere else.
- Days: 2, 3, 7, 14 or 30. Default 7.
- The setup shows the message as the contact will see it and says plainly: **"This is not an emergency service. It sends only if this device is on, online and unlocked."**
- While it is on, the settings of every own device show the keeper, the last sign of life and the date.
- The keeper can be set up in the terminal, on the desktop and on Android. `termchat daemon` then runs it.

### 6. On the wire

Two bodies, only between a person's own devices over the existing Olm sessions, with a new `Understands` level:

- `SilenceWatch { seq, device, due }`: the keeper says it is on and when the warning would start; `due` empty means off. It is said again at each start of the keeper: a device that never heard of it would give no signs.
- `SignOfLife { at }`: another own device was used.

Taken only from a confirmed device on the person's own list; from anyone else they are dropped. `at` later than the keeper's clock counts as the moment of receipt, so a wrong clock cannot buy extra weeks. An older `at` never moves the count back. The relay protocol does not change.

### 7. Erasing and backups

- Wiping the keeper, by the duress password, the panic wipe or `WIPE`, erases the text and the plan. Nothing is sent.
- Wiping or losing another device looks like silence, so the message goes out in time. The guide says so.
- Removing the keeper from the device list turns the feature off, and the other devices say so.
- The plan is not in backups: a restored copy would send a second time, or from a stranger's hands.
- A contact that was blocked or deleted is taken off the list, and the app says when nobody is left. A chat without history cannot be chosen, as with **Send later**.

## Threat model

- **False alarm.** The likeliest failure: a holiday without a network, a dead phone. The warning and the first line of the message soften it; they do not remove it.
- **No alarm.** The keeper is off, offline, locked, broken or taken. Then nothing goes, and nobody learns of it. A person who needs certainty needs a person, not this.
- **The relay** can hold back signs of life and cause a false alarm, or hold back the message itself. It does not see what these messages are. It could guess from a small daily message between own queues, and from up to 5 messages within a minute.
- **Someone who has the unlocked device** can keep the count going, read the text or change it. Someone who forces the person to open the app gets a sign of life too. The duress password on the keeper erases the plan, so it raises no alarm.
- **The contacts** learn that the person has been silent for N days, once. Otherwise nobody learns when the person was last active (ADR-068 stands).
- **The text** lies in the encrypted state of one device, like a draft.
- **Location** is never added (rule 14). A person can write where they are going in the text.

## Android as the keeper

An alarm (as for reminders) wakes the app near the time; days are long enough for Android's inexact alarms. After a restart of the phone the app must be opened once. "Force stop" and some makers' battery savers cancel alarms. Whether the network answers in deep sleep has to be tried on a real phone before release; if it does not, the message goes when the phone next wakes. The setup recommends a computer when the person has one linked.

### Amendment 1 (found while building stage 4): a phone that sleeps

Status: **accepted** 2026-12-29 (owner).

A phone in a pocket sleeps nearly all the time and wakes for moments. Its monotonic clock stops meanwhile, so 24 hours of warning would take weeks. And after a sleep the connection looks alive when it may be dead: a sign of life from another device could wait at the relay while the message leaves.

1. **On Android the sleep counts** towards the 24 hours, by the system's clock that runs on in sleep (`CLOCK_BOOTTIME`; setting the time does not move it). It counts only if the warning had begun before that sleep and the relay is in reach after it. Between two contacts with the relay at most two hours of sleep count, so a phone that was away from a network for days does not send at once on its return.
2. **After a sleep or a jump of the clock nothing goes at first**, on any system: the app checks its connections, and must have been awake with the relay for 10 seconds.
3. **While the warning stands the phone wakes each hour**, warns again and tries. Android may put this off in deep sleep.
4. **The date of the warning lies unencrypted in the app's settings**, as the times of reminders do, so that a locked app can warn. Only the date: no text and no contacts. A wipe erases it. Whoever can read the app's files learns that the feature is on and when the phone was last used, to about ten minutes.
5. The setup asks for **Stay connected** and for permission to notify, and does not go on without them.

A computer that sleeps showed the warning to nobody, so there the sleep does not count, as before.

### Amendment 2 (from the audit of 2026-12-29): clocks that disagree

Status: **accepted** 2026-12-29 (owner).

**The problem.** `SignOfLife { at }` carries the time by the sender's clock. If the keeper's clock is ahead of the phone's by N days or more, every sign is too old for the keeper when it arrives. The warning stands, and a day later the message goes, though the person uses the phone. The phone cannot notice: the date the keeper answers with is counted from the phone's own time, so there it lies in the future.

**The decision.**

1. `SignOfLife { at, ago }`: `ago` is how many seconds before sending the person was last here, by the sender's own clock.
2. If the keeper had already read everything that waited at the relay from that device, the sign has just been sent. The keeper then counts from its own clock: the moment of receipt minus `ago`. The two clocks need not agree.
3. If the sign may have waited at the relay, the keeper takes `at` as before, never later than its own clock. The next sign that arrives directly puts the count right.

**The price.** The relay can hold a sign back and deliver it later as a fresh one, which delays the message by that time. It can hold back the message itself already. A connection that broke while a sign was leaving does the same: the sign goes out when it is back. Neither type has been released, so there is no older version to care for.

**What remains.** A phone whose clock is ahead by N days warns although the keeper is content, and tells the keeper each minute that it is used. Nothing goes out.

**Not chosen.** Showing "the clocks are wrong" on the phone, from the keeper's answer: as said above, the phone sees nothing wrong.

## Rejected

- **The contact's app keeps watch** and raises the alarm when our signs stop. It is the only way that survives the loss of all our devices. But a contact's modified app would see every day whether we were active, which ADR-068 refused, and the text would have to lie with them in advance.
- **The relay holds the message** and releases it unless told otherwise. The relay would learn who uses this and when they go silent; ADR-031 refused a timer there for the same reason. Messages also live there for 14 days at most.
- **Sending without unlocking**, from a separate file with its own key. It would put a key that can write as the person beside the locked state.
- **Every device keeps the message and the first one sends.** Two devices cut off from each other would both send, and the text would lie on more disks.
- **Location, calls, SMS, email:** rule 14, or outside the app.

## Stages

1. Engine: the plan, signs of life, the warning, the two bodies; tests with three devices.
2. Terminal and daemon, `termchat alive`.
3. Desktop.
4. Android, with a trial on a real phone.
5. Guide in English and Russian, threat model, site.

One release, 0.103.0. Tests that must exist: a keeper that was off for a month warns and does not send; a clock moved forward sends nothing within 24 hours; a sign that arrives during the warning stops it; a crash between two contacts sends to nobody twice; a sign from a removed device or a contact is dropped; a script through the daemon is no sign; nothing of the plan is in a backup.

## Questions for the owner

1. **One keeper that must stay unlocked**, with the limits said in the setup. Proposed: yes.
2. **A daemon on a linked device.** ADR-029 says a daemon is for a server identity, never for the main one, because the password file lies next to the state. The keeper would be the first use of a daemon with a person's own identity. Proposed: allow it on a linked device only, never on the main one, and say what it costs: whoever takes that computer reads the chats on it.
3. **The fixed first line** "Sent automatically". Proposed: always, it cannot be turned off.
4. **24 hours of warning**, the same for every number of days. Proposed: yes.
5. **The name** "If I go silent". Proposed: this one; "I'm fine" reads as the opposite of what is sent.
