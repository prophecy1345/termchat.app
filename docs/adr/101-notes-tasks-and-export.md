# ADR-101: tasks in notes, and notes as Markdown files

Status: **accepted** 2026-12-26 (owner: all three questions as proposed), built; amendment 1 accepted 2026-12-29. Русская версия: [101-notes-tasks-and-export.ru.md](101-notes-tasks-and-export.ru.md). PLAN.md I6. Refines [ADR-048](048-markdown.md) (the Markdown subset) and [ADR-046](046-notes-to-self.md) (Notes). The protocol, the relay and the encryption do not change.

## Context

People keep lists in Notes. A list cannot be ticked, and notes leave the app only as one text file, which Obsidian and similar programs do not read as notes.

## Decision

### 1. Tasks

- A line `- [ ] text` or `- [x] text` (also with `*`, also `X`) shows as a task with a box, everywhere Markdown shows. The box is our own pixel sprite; in the terminal it stays `[ ]` and `[x]`. Only the engine parses it. Inside a code block it stays text.
- **In Notes a click on the box switches it.** In the terminal: pick the note, Enter opens the list of its tasks, Space switches.
- In chats and groups the box only shows. A click there would send an edit to other people.
- A switch changes one character of the note and goes the way of any edit (ADR-046), so the other devices of the person get it. The engine finds the task by its place and its text: if the note changed meanwhile, nothing is switched.
- "Show formatting" off: the source text, no box to click.
- A formatting button for a task beside the one for a list.

### 2. Export to a folder

- **Export as Markdown** in the menu of Notes, in all three apps. The person picks a folder. The app makes a new folder in it, `termchat-notes-2026-12-26`, with one `.md` file for each note. Obsidian opens it as it is.
- A file is named by the date and the first line of the note: `2026-12-26 Shopping.md`. The name goes through the checks for document names; a taken name gets a number. Nothing is ever overwritten.
- In the file is the source text of the note, so `#tags` and tasks work there. Above it the date, as Obsidian's `created` property. Nothing about the account or the device.
- Before the export the app says that **the files are not encrypted** and that a wipe does not reach them.
- Notes with a timer are left out, and the app says how many: a file would outlive them.

## Limits

- Two devices that switch tasks of one note at the same moment: the later edit wins, for the whole note. As with any edit today.
- A switched note is marked as edited.
- An older version shows `[ ]` as text.
- If the folder is synchronised (iCloud, Google Drive), the notes go there unencrypted. The warning says so.

## Rejected

- **Links between notes:** separate work, later.
- **Import from Obsidian and keeping both in step:** reading other people's files, and plain text on the disk all the time.
- **A zip file:** one more dependency, and Obsidian wants a folder.
- **Tasks that switch in chats:** a click would change a message for everybody.

## Checks

Tests of the parser with broken boxes and its fuzz target; a switch on two devices; a note that changed meanwhile; file names with `/`, `..`, bidi characters, very long ones and equal ones; notes with a timer. The three apps looked at live.

## Questions for the owner

1. Boxes show everywhere, and switch only in Notes? *Proposed: yes.*
2. One file for each note, in a new folder? *Proposed: yes.*
3. Notes with a timer stay out of the export? *Proposed: yes.*

## Amendment 1: tasks switch in your own messages

Status: **accepted** 2026-12-29 (owner). Changes section 1 and the last item of "Rejected".

**The problem.** A box in a chat looks like a control, and a click on it did nothing.

**Decision.** On the desktop and Android a click on a box switches the task in your own message, in chats and groups as in Notes.

- It is an ordinary edit (ADR-025): the others get the new text, and the message is marked as edited. It works where **Edit** works. The protocol does not change.
- An edit no longer counts as unread and gives no alert in a chat, as it never did in a group: five ticks are not five new messages.
- In a group an edit now reaches our own other devices too. Without it a tick made on one was undone by a tick on the other.
- **Limit:** when two of our own devices switch tasks of one message in a chat or group before they hear of each other (one of them was offline, say), the others keep only the ticks of the edit that comes last, and our devices can show different ticks until the next edit. Unlike in Notes, an edit there carries no version; that needs a change of the protocol.
- Who is muted in a group cannot switch: the edit would wait for the end of the mute while the box already showed it.
- In a message of someone else the box still only shows: only the author can change a message.
- In the terminal Enter answers a message in a chat, so tasks there are changed with `e`, as any text.

**Not chosen.** A list that everybody in the chat can tick: a new kind of message, and a separate ADR.
