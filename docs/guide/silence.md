---
title: "If I go silent: a message termchat.app sends when you stop opening it"
description: "Write a message in advance for people you choose. termchat.app sends it, end-to-end encrypted, if you use none of your devices for 2 to 30 days. How to set it up, the day of warning, and when it cannot send."
---

# If I go silent

Русская версия: [silence.ru.md](silence.ru.md).

From 0.103.0 you can leave a message for people you choose. If you use termchat.app on none of your devices for a number of days, it goes to them. For someone who travels alone, lives alone or works where people disappear. It is off until you turn it on, and nothing about it shows.

**This is not an emergency service.** It sends only if the device that keeps the message is on, online and unlocked. A phone that is broken, flat or locked sends nothing, and nobody learns of that. If your safety depends on it, agree with a person who expects to hear from you.

## Which device keeps the message

One device keeps the text, the contacts and the days, and that device sends. You pick it by setting the message up there. Your other devices only tell it that you were there. From the surest to the least sure:

1. **A computer at home that is always on**, linked as one of your [devices](devices.md) and running `termchat daemon`: [below](#on-a-computer-that-is-always-on).
2. **The desktop or terminal app** left open, with the automatic lock on **never**. A computer that is asleep sends nothing until it wakes.
3. **An Android phone** with **Stay connected in the background** on. After a restart of the phone, open the app once. **Force stop** and the battery savers of some makers can hold it back.

A device that locks by itself does not take the setup and says what to change. Setting it up on another device moves it there; the first one erases its copy once it hears of that.

## Turn it on

- **Desktop:** **Settings → Features → If I go silent**.
- **Android:** ⋮ → **Settings → Features → If I go silent**. It needs permission to show notifications.
- **Terminal:** **Ctrl+P**, **s**, the **features** tab, **if I go silent**.

Choose one to five contacts who have accepted your request, then 2, 3, 7, 14 or 30 days, and write your words. Before it is on you see the message as they will get it. The first line is always there:

> Sent automatically: I have not opened termchat.app for 7 days.

Say in it what you want them to do: whom to call, where you were going, after how long to worry. **Your contacts are not told now**, so tell them yourself. A contact you block or delete later is taken off the list.

The same place shows which device keeps the message, when the warning starts, and lets you change it or turn it off. Turning it off works on the device that keeps it.

## What shows that you are here

A password you type to unlock, a key, a click, a scroll or a touch in the unlocked app, on any of your devices. Reading is enough. Not a sign: the app starting by itself, opening the app without touching anything, a mouse that only moves, a key held down, a message that arrives, or a script.

At a terminal with nothing else at hand:

```sh
termchat alive
```

It asks for your password each time, also while a daemon runs, and takes no password file: a forgotten cron job cannot speak for you. "noted: you are here" means that the relay has your sign; without a connection the command ends with an error after a minute (`--timeout` changes that).

A device of yours with an app older than 0.103.0 gives no signs. The setup names such devices: update them first.

## A day of warning, then the message

1. When the days are over, your devices warn: a notification "Open termchat.app", again each hour, also on a locked app. It does not say why. If the Android icon is disguised, the notification says only "Updated". A daemon shows no notification, it writes a line to its log.
2. Touch the app on any device and the count starts again. The device that keeps the message has to hear of it, so that device of yours must be online.
3. After 24 hours of warning the message goes to each contact, within about a minute. Without a warning of 24 hours nothing ever goes: a computer switched on after a month away warns first.
4. It goes once, and then it is off. When you are back, the app shows who got it and when, or that it still waits for the relay. **I am back** sends them one line saying so; nothing goes by itself.

On a sleeping phone or with a poor connection the warning can take longer than a day, so the message comes later, not sooner.

## False alarms

The likeliest failure is a holiday without a network: your phone cannot say that you are well, and the computer at home sends. Choose more days than your longest trip out of reach, or turn it off before you go. Wiping or losing a device looks like silence too, unless you still use another one.

## On a computer that is always on

On Linux or macOS, for example a Raspberry Pi at home:

1. Install termchat.app there and link it to your main device: [Devices](devices.md#link-a-new-device).
2. Open `termchat`, set **lock after** to **never** in the **security** tab, and set the message up as above.
3. Quit the app and start `termchat daemon` under the same user, as a service if you like: [a unit to copy](scripts.md#a-daemon-for-a-bot-that-answers).

**What it costs:** the daemon keeps your keys in memory, and as a service it has the password in a file beside them. Whoever takes that computer can read the chats on it, and any process of that user can send messages as you. So it works only on a linked device, which you can remove: on your main one the daemon does not start while the message is kept there.

## What others learn

- **The relay** holds no message and no date, and does not know that you use this. It sees a small message now and then between queues of yours, and up to five within a minute when it goes out. It can hold them back, and so cause a false alarm or stop the message.
- **Your contacts** learn that you were away for that many days, once. A location is never added: write where you are going yourself.
- **Someone with your unlocked device** can read the text, change it or keep the count going. The duress password or a wipe on the device that keeps it erases it, and nothing is sent.
- **A backup** does not contain it. Set it up again after a restore.

The rest is in the [threat model](../threat-model.md).
