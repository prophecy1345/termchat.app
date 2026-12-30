//! ADR-097, amendment 2: files carried by hand, for apps that work with
//! paths. The slow half has a thread of its own: a stick is slow, and a file
//! may hold 64 MiB of documents. `tick` tells how it went.

use std::fs::File;
use std::path::Path;
use std::thread::JoinHandle;

use super::carry_files::{CarryArrived, CarryIn, CarryNews, CarryOut, CarryStep, CarryWrote};
use super::*;

pub(super) enum Work {
    /// What to say at the end.
    Saving(JoinHandle<Result<(String, CarryWrote), String>>),
    Reading(CarryNews, JoinHandle<CarryArrived>),
}

impl CarryOut {
    /// Writes a new file at `path`, for its owner alone; none stays there if
    /// that fails.
    pub fn save_at(self, path: &Path) -> Result<CarryWrote, String> {
        let file = data::open_new(path).map_err(|e| format!("cannot save: {e}"))?;
        self.save(path, file)
    }

    fn save(self, path: &Path, mut file: File) -> Result<CarryWrote, String> {
        let written = (self.write(&mut file)).and_then(|wrote| match file.sync_all() {
            Ok(()) => Ok(wrote),
            Err(e) => Err(format!("cannot save: {e}")),
        });
        if written.is_err() {
            let _ = std::fs::remove_file(path);
        }
        written
    }
}

impl CarryIn<File> {
    pub fn open(path: &Path) -> Result<Self, String> {
        // Before it is opened: a pipe would wait for a writer.
        let meta = std::fs::metadata(path).map_err(data::unreadable)?;
        if !meta.is_file() {
            return Err("pick a file, not a folder".into());
        }
        Self::start(File::open(path).map_err(data::unreadable)?)
    }
}

impl Engine {
    fn carry_free(&self) -> Result<(), String> {
        match self.carry.work {
            Some(_) => Err("wait until the file before it is done".into()),
            None => Ok(()),
        }
    }

    /// Saves what contact `key` has not confirmed to a new file in `dir`. It
    /// is `.part` until it is whole: an app may quit meanwhile.
    pub fn carry_save(&mut self, key: &Ed25519Key, dir: &Path) -> Result<(), String> {
        self.carry_free()?;
        let out = self.carry_out(key)?;
        let (dir, name) = (dir.to_path_buf(), out.name.clone());
        let cannot = |e| format!("cannot save: {e}");
        let (part, file) = data::create_new(&dir, &format!("{name}.part")).map_err(cannot)?;
        let left = out.left.as_ref().map(|l| format!("{l}\n"));
        let work = move || {
            let wrote = out.save(&part, file)?;
            // The name is taken first, so that nothing there is overwritten.
            let named = data::create_new(&dir, &name).and_then(|(path, _)| {
                std::fs::rename(&part, &path).inspect_err(|_| {
                    let _ = std::fs::remove_file(&path);
                })?;
                Ok(path)
            });
            let path = named.map_err(|e| {
                let _ = std::fs::remove_file(&part);
                cannot(e)
            })?;
            let says = format!(
                "Saved to {}.\n{}What is in it counts as waiting until the contact confirms it.",
                path.display(),
                left.unwrap_or_default()
            );
            Ok((says, wrote))
        };
        self.carry.work = Some(Work::Saving(std::thread::spawn(work)));
        self.note("Saving the file…");
        Ok(())
    }

    /// Opens a file someone brought. `Some`: nothing was read yet, as with
    /// `CarryStep::Gap`; ask, and call again with `anyway`.
    pub fn carry_open(&mut self, path: &Path, anyway: bool) -> Result<Option<String>, String> {
        self.carry_free()?;
        self.carry_opens()?;
        let file = CarryIn::open(path)?;
        let news = match self.carry_messages(&file, anyway)? {
            CarryStep::Gap(why) => return Ok(Some(why)),
            CarryStep::Read(news) => news,
        };
        let keys = self.carry_keys();
        let work = std::thread::spawn(move || file.documents(keys));
        self.carry.work = Some(Work::Reading(news, work));
        self.note("Reading the file…");
        Ok(None)
    }

    /// Tells the person when the file is done.
    pub(super) fn carry_work_done(&mut self) {
        let done = match &self.carry.work {
            Some(Work::Saving(work)) => work.is_finished(),
            Some(Work::Reading(_, work)) => work.is_finished(),
            None => false,
        };
        let Some(work) = self.carry.work.take_if(|_| done) else {
            return;
        };
        let broken = |_| "the file could not be finished: try again".to_string();
        let says = match work {
            Work::Saving(work) => work.join().map_err(broken).and_then(|saved| {
                let (says, wrote) = saved?;
                self.carry_wrote(wrote);
                Ok(says)
            }),
            Work::Reading(news, work) => {
                (work.join().map_err(broken)).and_then(|arrived| self.carry_take(news, arrived))
            }
        };
        // The line that it is under way has said its piece.
        self.note("");
        let says = says.unwrap_or_else(|e| e);
        self.happened.push(Happened::Notice(says));
    }
}

#[cfg(test)]
#[path = "carry_disk_tests.rs"]
mod tests;
