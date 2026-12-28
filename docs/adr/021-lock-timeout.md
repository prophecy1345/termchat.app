# ADR-021: choosing when the app locks itself

Status: **accepted** (maintainer, 2026-11-14). Русская версия: [021-lock-timeout.ru.md](021-lock-timeout.ru.md).

## Context

ADR-011 locks the Android app after 5 minutes without a touch, on screen or in
the background; ADR-012 lifts the background part while "stay connected" is on.
A phone whose screen stays on for long (a screen timeout of 30 minutes is a
system choice) locks the app in front of its user every 5 minutes, and the
password has to be typed again. Five minutes is a fixed guess; it fits a phone
on a desk in an office worse than one in a pocket.

## Decision

- Settings gets **Lock after**: 1, 5, 15 or 30 minutes without a touch.
  The default stays 5 minutes, as in ADR-011.
- **No "never"** (on computers there is one since amendment 1). A phone left unlocked with the app open must lock at some
  point; 30 minutes is the ceiling.
- The time applies on screen and in the background. "Stay connected" still
  keeps a backgrounded app unlocked (ADR-012); the on-screen lock is not
  affected by it.
- The choice is kept in the plain settings, beside "stay connected" and the
  theme (ADR-008): the lock screen needs it before the password. It says
  nothing beyond what those settings already say: that termchat is in use.
  A wipe deletes it with them.
- Locking by hand and the duress password are unchanged.
- All three clients. Android keeps it in its plain settings; the terminal and
  desktop clients in `settings.json` beside the state (ADR-008), which they
  share. A value edited by hand outside the choices is held to 1-30 minutes.

## Consequences

- A longer time gives whoever picks up an unlocked phone more time to read the
  chats. The settings screen says so next to the choice.
- The user decides the trade-off; the default does not change for anyone who
  does not look.

## Amendment 1: "Never" on computers

Status: **accepted** (maintainer, 2026-12-28).

**Context.** On a computer the system already locks the screen when its owner
walks away, by hand or by its own timer. termchat.app then asks for a second
password, often in the middle of work. 30 minutes as the ceiling fits a phone
that is left lying about, not a desk.

**Decision.**

- **Lock after** in the terminal and on the desktop gets a fifth choice,
  **Never**. The default stays 5 minutes; an update changes nothing for anyone.
- It is `lock_minutes: 0` in `settings.json`. The two clients share that file,
  so the choice holds for both. Any other value outside the choices is still
  held to 1-30 minutes. A version before this one reads 0 as 1 minute.
- With **Never** nothing locks by time: not on screen, not in the tray, not
  after the computer slept. Locking by hand (**Ctrl+K**, **Lock**), the
  duress password and the password at start are unchanged.
- The line next to the choice says what it means: "Never: lock the computer
  when you leave. Until you lock or quit, the keys stay in memory."
- Android keeps 1 to 30 minutes, and "Stay connected" as it is (ADR-012).

**Consequences.**

- The system's screen lock keeps people away from the window. It does not take
  the keys and texts out of memory, as our lock does. With **Never** they stay
  there until a lock by hand or the end of the app: whoever can read the memory
  of a running or sleeping computer finds them.
- Whoever can write to `settings.json` can turn the lock off; before, they could
  only make it 30 minutes. They act as the user of this computer already.
- The threat model, the guide and the site say "1 to 30 minutes, or never on
  computers".

**Checks.** 0 never locks, after a sleep either; 31 and more is 30; the choices
go round through **Never**; the default is 5; a lock by hand works with
**Never**.
