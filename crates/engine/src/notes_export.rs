//! ADR-101: Notes as a folder of Markdown files, one for each note.

#![forbid(unsafe_code)]

use std::collections::HashSet;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::data::{Msg, Status, open_new};
use crate::engine::{Engine, now, safe_name, utc_minute};

/// What an export writes: the caller picks where.
pub struct NotesExport {
    pub folder: String,
    /// Name and text; no two names differ only in case.
    pub files: Vec<(String, String)>,
    /// Notes with a timer, left out: a file would outlive them.
    pub timed: usize,
}

impl NotesExport {
    /// "2 notes with a timer are left out", or nothing.
    pub fn left_out(&self) -> String {
        match self.timed {
            0 => String::new(),
            1 => "1 note with a timer is left out: a file would outlive it.".into(),
            n => format!("{n} notes with a timer are left out: a file would outlive them."),
        }
    }

    /// Writes it all into a new folder in `dir`, only for this user to read.
    /// Never overwrites; on an error nothing of it stays.
    pub fn save(&self, dir: &Path) -> io::Result<PathBuf> {
        let folder = (0..100)
            .find_map(|n| {
                let path = dir.join(numbered(&self.folder, "", n));
                match new_dir(&path) {
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => None,
                    made => Some(made.map(|()| path)),
                }
            })
            .unwrap_or_else(|| Err(io::ErrorKind::AlreadyExists.into()))?;
        let mut made = Vec::new();
        for (name, text) in &self.files {
            let path = folder.join(name);
            let done = open_new(&path).and_then(|mut file| {
                made.push(path);
                file.write_all(text.as_bytes())
            });
            if let Err(e) = done {
                for path in made {
                    let _ = std::fs::remove_file(path);
                }
                let _ = std::fs::remove_dir(&folder);
                return Err(e);
            }
        }
        Ok(folder)
    }
}

fn new_dir(path: &Path) -> io::Result<()> {
    #[allow(unused_mut)]
    let mut dir = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut dir, 0o700);
    dir.create(path)
}

fn numbered(stem: &str, ext: &str, n: usize) -> String {
    match n {
        0 => format!("{stem}{ext}"),
        n => format!("{stem} ({n}){ext}"),
    }
}

/// The date and the first line of the note, without what Obsidian cannot
/// link to, short enough for any file system.
fn stem(date: &str, text: &str) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty());
    let line = line.unwrap_or_default();
    let line = ["- [ ] ", "- [x] ", "- [X] "]
        .iter()
        .find_map(|p| line.strip_prefix(p))
        .unwrap_or(line);
    let mut title = String::new();
    for c in line.chars().filter(|c| !matches!(c, '#' | '^' | '[' | ']')) {
        if title.len() + c.len_utf8() > 120 {
            break;
        }
        title.push(c);
    }
    let title = title.trim_start_matches(|c: char| !c.is_alphanumeric());
    safe_name(&format!("{date} {title}"))
}

fn export<'a>(notes: impl Iterator<Item = &'a Msg>, today: u64, offset: i64) -> NotesExport {
    let date = |at: u64| utc_minute(at.saturating_add_signed(offset))[..10].to_string();
    let (mut files, mut timed, mut taken) = (Vec::new(), 0, HashSet::new());
    for m in notes {
        if m.status == Status::System || m.deleted || m.file.is_some() || m.once.is_some() {
            continue;
        }
        if m.expires_at.is_some() {
            timed += 1;
            continue;
        }
        let day = date(m.at);
        let stem = stem(&day, &m.text);
        let mut n = 0;
        // Most file systems here take `A.md` and `a.md` for one file.
        while !taken.insert(numbered(&stem, "", n).to_lowercase()) {
            n += 1;
        }
        let text: String = (m.text.chars())
            .filter(|&c| matches!(c, '\n' | '\t') || !termchat_proto::is_unsafe_char(c))
            .collect();
        files.push((
            numbered(&stem, ".md", n),
            format!("---\ncreated: {day}\n---\n\n{text}\n"),
        ));
    }
    NotesExport {
        folder: format!("termchat-notes-{}", date(today)),
        files,
        timed,
    }
}

impl Engine {
    /// The notes for an export the person asked for; `None`: no Notes here.
    pub fn export_notes(&self) -> Option<NotesExport> {
        let notes = &self.data.contacts.get(self.notes()?)?.messages;
        let t = now();
        // shortcut: today's offset for every note, so one written within an
        // hour of midnight across a clock change may get the next day's date.
        let offset = crate::engine::event_time::utc_offset_at(t).unwrap_or(0);
        Some(export(notes.iter(), t, i64::from(offset) * 60))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(text: &str) -> Msg {
        let mut m = Msg::default();
        m.text = text.into();
        m.at = 1_798_243_200 + 86_400 - 60; // 2026-12-26 23:59 UTC
        m
    }

    #[test]
    fn names_are_safe_and_differ() {
        let long = "я".repeat(5000);
        let notes = [
            "Shopping\n- [ ] milk",
            "shopping",
            "Shopping (1)",
            "../../etc/passwd",
            "a\u{202e}b: c?",
            "\n\n- [x] #work done",
            "...",
            &long,
        ]
        .map(note);
        let e = export(notes.iter(), notes[0].at, 0);
        let names: Vec<_> = e.files.iter().map(|f| f.0.as_str()).collect();
        assert_eq!(
            names[..7],
            [
                "2026-12-26 Shopping.md",
                "2026-12-26 shopping (1).md",
                "2026-12-26 Shopping (1) (1).md",
                "2026-12-26 etc_passwd.md",
                "2026-12-26 ab_ c_.md",
                "2026-12-26 work done.md",
                "2026-12-26.md",
            ]
        );
        assert!(names[7].len() < 160);
        assert_eq!(e.folder, "termchat-notes-2026-12-26");
        assert_eq!(
            e.files[0].1,
            "---\ncreated: 2026-12-26\n---\n\nShopping\n- [ ] milk\n"
        );
        // Two minutes on by the local clock it is the next day.
        assert_eq!(
            export(notes.iter(), 0, 120).files[0].0,
            "2026-12-27 Shopping.md"
        );
    }

    #[test]
    fn timed_deleted_and_system_rows_stay_out() {
        let mut notes = ["kept\ttab", "timed", "gone", "line", "file"].map(note);
        notes[1].expires_at = Some(u64::MAX);
        notes[2].deleted = true;
        notes[3].status = Status::System;
        notes[4].once = Some(crate::data::Once::Gone);
        let e = export(notes.iter(), 0, 0);
        assert_eq!((e.files.len(), e.timed), (1, 1));
        assert!(e.files[0].1.ends_with("kept\ttab\n"));
    }

    #[test]
    fn a_folder_is_never_reused_and_a_failure_leaves_nothing() {
        let dir = std::env::temp_dir().join(format!("termchat-notes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut e = export([note("a")].iter(), 0, 0);
        let first = e.save(&dir).unwrap();
        let second = e.save(&dir).unwrap();
        assert_ne!(first, second);
        assert_eq!(
            std::fs::read_to_string(second.join(&e.files[0].0)).unwrap(),
            e.files[0].1
        );
        e.files.push(("no/such.md".into(), String::new()));
        assert!(e.save(&dir).is_err());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
