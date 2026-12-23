---
title: "termchat.app on a Raspberry Pi and cyberdecks"
description: "An end-to-end encrypted messenger for a Raspberry Pi, a cyberdeck or any small Linux terminal: which build to take, how it works on a 40 by 12 screen, and a relay of your own at home."
---

# Raspberry Pi and cyberdecks

Русская версия: [raspberry-pi.ru.md](raspberry-pi.ru.md).

`termchat` is one static program for the terminal. It needs no desktop, no browser and no libraries, so it suits a Pi with a small screen, a home-made cyberdeck, or an SSH session into either.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/prophecy1345/termchat.app/main/scripts/install.sh | sh
```

The script picks the build:

| Board | System | Build |
|---|---|---|
| Pi 3, 4, 5, Zero 2 W | 64-bit | `aarch64-unknown-linux-musl` |
| Pi 2, 3, 4, Zero 2 W | 32-bit | `armv7-unknown-linux-musleabihf`, from 0.93.0 |
| Pi 1, Zero, Zero W | any | none: their ARMv6 processor is too old |

`uname -m` tells which system you have: `aarch64` or `armv7l`. The [desktop app](desktop.md) needs a 64-bit system.

## A small screen

The terminal client works down to 40 columns by 12 rows, and is still usable at 32 by 10.

- The contact list hides in a narrow window. **↑/↓** switch chats, and the name of the open one is at the top.
- A menu or a form taller than the screen follows the highlighted row or the field you type in. **PgUp/PgDn** or the mouse wheel show the rest; a mark on the lower edge says there is more.
- The QR code of a safety number needs a larger screen. On a smaller one, compare the digits.
- **Ctrl+P**, **s**: the theme `terminal` uses the terminal's own colours.

The bare console, with no desktop running, has no clipboard. To take your invite to another device, quit the app and write it to a file:

```sh
termchat invite > invite.txt
```

## Start with the device

For a cyberdeck that is only a messenger, let the system log in to the console by itself (`sudo raspi-config`, **System Options**), and add this to the end of `~/.profile`:

```sh
if [ "$(tty)" = /dev/tty1 ]; then ~/.local/bin/termchat; fi
```

Your messages stay encrypted until you type the termchat.app password, but anyone who picks the device up gets a shell. Set a short idle lock in the settings, and see [Backups, locking, wiping](safety.md): an SD card is easy to lose and wears out, so make a backup.

## Your own relay on the Pi

A relay is light: it stores ciphertext until it is delivered. Install it into the system folder:

```sh
curl -fsSL https://raw.githubusercontent.com/prophecy1345/termchat.app/main/scripts/install.sh | sudo TERMCHAT_RELAY=1 TERMCHAT_INSTALL_DIR=/usr/local/bin sh
```

Then follow [Run a relay](../self-host.md) from the service file on. At home, note:

- It needs a domain name and ports 80 and 443 open from the internet to the Pi. Apps connect only over `wss://`, so an address like `192.168.1.5` does not work.
- Anyone who knows the relay's domain can look up your home IP address. A rented server does not have that problem.
- On an SD card, limit the queues: `--max-queue-gib 2`.
- While the Pi is off, messages to the people whose queues are on it wait on the senders' devices.

## Without the internet

From 0.93.0 two devices on one local network can write to each other with no relay: turn on [Nearby](settings.md#nearby-without-the-internet-computers) on both while they still have internet, and it works from then on.

In a field without a router, one Pi can be the Wi-Fi network for the other:

```sh
sudo nmcli device wifi hotspot ssid deck password "at least 8 characters"   # on the first
sudo nmcli device wifi connect deck password "at least 8 characters"        # on the second
```

A phone with termchat.app can join it too. Everything else waits until the relay can be reached again.

## LoRa radio (experimental)

From 0.93.0 short texts can go through a [Meshtastic](https://meshtastic.org) board, kilometres away and without any network. **We have no boards.** It was tested with the makers' own firmware running without a radio. If you have two boards, [tell us how it went](https://github.com/prophecy1345/termchat.app/issues).

What you need, on both sides: a board on USB or Wi-Fi, or a radio module on the Pi with `meshtasticd`; and termchat.app on your main device, with the contact already added.

1. In the Meshtastic app set the **region**, and add a **channel with a key of its own**, the same on both boards (share its QR code). termchat.app never uses the public channel and never changes the board's settings.
2. Turn off **position** and **MQTT uplink** there. A board with GPS tells the network where it is.
3. In termchat.app: **Ctrl+P**, **s**, **security**, **LoRa radio**; in the desktop app **Contacts and devices**. Give the USB port (`/dev/ttyUSB0`, `COM3`) or the address.
4. Write to each other once over the internet. Your apps tell each other about the radio, and the keys of the first messages do not belong on the air.

Then:

- The radio is used only when neither the relay nor the contact's device nearby can be reached for half a minute. **radio** in the chat's header says so.
- Texts up to 380 bytes go, about 380 Latin or 190 Cyrillic letters, also edits, deletions and reactions. Longer texts, documents and groups wait for the relay.
- A text takes 5 seconds on the air and may take minutes to arrive. termchat.app transmits at most 6 minutes an hour.
- **sent by radio** means that someone answered that it came. That can be forged, so the message also goes to the relay later. A tick means the contact has confirmed it.
- **Waiting for your contact to confirm earlier messages** under the text field: something you sent earlier may not have reached them, and going on could lose it for good. It goes on by itself once they confirm, by radio or when the relay is back.
- **Update both sides to 0.94.0.** In 0.93.0 a message that waited for the relay could be lost while you two wrote back and forth by radio.

Anyone within kilometres can hear that your board transmits, when and how much, and can find where it is. They do not learn the text, the names or whom you write to. **Do not transmit where being found is a danger.**

On Linux your user needs access to the port: `sudo usermod -aG dialout $USER`, then log in again.
