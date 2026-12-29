//! ADR-106: "If I go silent" for the Android app.

use termchat_core::fingerprint;
use termchat_engine::engine::{clean_text, silence};

use crate::{Account, Result, runtime};

/// Somebody who can get the message. By fingerprint: rows move.
#[derive(uniffi::Record)]
pub struct SilencePerson {
    pub fingerprint: String,
    pub name: String,
    pub chosen: bool,
}

/// What this device keeps, or an empty start.
#[derive(uniffi::Record)]
pub struct SilenceDraft {
    pub people: Vec<SilencePerson>,
    pub text: String,
    pub days: u16,
}

#[uniffi::export]
pub fn silence_days() -> Vec<u16> {
    silence::SILENCE_DAYS.into()
}

#[uniffi::export]
pub fn silence_most() -> u32 {
    silence::MAX_SILENCE_CONTACTS as u32
}

/// When the phone looks again: at `due`, then each hour.
#[uniffi::export]
pub fn silence_alarm(due: u64, now: u64) -> u64 {
    silence::silence_alarm(due, now)
}

/// Why a phone without "stay connected" cannot keep the message.
#[uniffi::export]
pub fn silence_needs_stay() -> String {
    silence::SILENCE_STAY.into()
}

/// Asked before "stay connected" goes off where the message is kept.
#[uniffi::export]
pub fn silence_lock() -> String {
    silence::SILENCE_LOCK.into()
}

#[uniffi::export]
impl Account {
    /// A touch, a key, a password: never for what the app does by itself.
    pub fn person_here(&self) {
        self.lock().person_here();
    }

    /// When the warning starts or started; `None`: off.
    pub fn silence_due(&self) -> Option<u64> {
        self.lock().silence().map(|s| s.due)
    }

    /// This device keeps the message.
    pub fn silence_keeps(&self) -> bool {
        self.lock().silence_plan().is_some()
    }

    /// What is on, in words; empty: off.
    pub fn silence_says(&self) -> String {
        self.lock().silence_says()
    }

    /// Who got the message, until it is answered; `None`: nobody did.
    pub fn silence_went(&self) -> Option<String> {
        let e = self.lock();
        (!e.silence_sent().is_empty()).then(|| e.silence_went())
    }

    pub fn silence_draft(&self) -> SilenceDraft {
        let e = self.lock();
        let plan = e.silence_plan();
        let people = (0..e.data.people())
            .filter(|&i| e.silence_takes(i).is_ok())
            .map(|i| {
                let c = &e.data.contacts[i];
                SilencePerson {
                    fingerprint: fingerprint(&c.key),
                    name: e.name(c),
                    chosen: plan.is_some_and(|p| p.to.contains(&c.key)),
                }
            })
            .collect();
        SilenceDraft {
            people,
            text: plan.map_or(String::new(), |p| p.text.clone()),
            days: plan.map_or(7, |p| p.days),
        }
    }

    /// The question before it is on, with the message as they get it.
    pub fn silence_asks(&self, to: Vec<String>, text: String, days: u16) -> Result<String> {
        let e = self.lock();
        let rows = rows(&e, &to)?;
        let keys: Vec<_> = rows.iter().map(|&i| e.data.contacts[i].key).collect();
        let message = clean_text(&silence::silence_message(days, &text));
        Ok(format!("{}\n\n{message}", e.silence_asks(&keys, days)))
    }

    pub fn keep_silence(&self, to: Vec<String>, text: String, days: u16) -> Result<()> {
        let _rt = runtime().enter();
        let mut e = self.lock();
        let rows = rows(&e, &to)?;
        Ok(e.keep_silence(&rows, &text, days)?)
    }

    pub fn stop_silence(&self) -> Result<()> {
        let _rt = runtime().enter();
        Ok(self.lock().stop_silence()?)
    }

    /// "I am back", to those who got the message.
    pub fn silence_back(&self) -> Result<()> {
        let _rt = runtime().enter();
        Ok(self.lock().silence_back()?)
    }

    pub fn silence_seen(&self) {
        self.lock().silence_seen();
    }
}

/// The contacts with these fingerprints. One that is gone is an error: the
/// person chose them.
fn rows(e: &termchat_engine::Engine, to: &[String]) -> Result<Vec<usize>> {
    let row = |f: &String| {
        (0..e.data.people())
            .find(|&i| fingerprint(&e.data.contacts[i].key) == *f)
            .ok_or_else(|| String::from("a chosen contact is gone: choose again"))
    };
    Ok(to.iter().map(row).collect::<std::result::Result<_, _>>()?)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // tests only
    use termchat_engine::data::{Addr, Contact};

    #[test]
    fn the_phone_sets_it_up_by_fingerprint() {
        let dir = std::env::temp_dir().join(format!("termchat-ffi-silence-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let a = crate::tests::account(&dir);
        for (n, name) in [(1u8, "Alice"), (2, "Bob")] {
            a.lock().data.contacts.push(Contact {
                key: [n; 32],
                petname: Some(name.into()),
                verified: true,
                theirs: Some(Addr {
                    relay_url: "ws://127.0.0.1:9/".into(),
                    onion_url: None,
                    send_id: [n; 16],
                }),
                ..Contact::default()
            });
        }
        assert!(a.silence_due().is_none() && a.silence_says().is_empty());
        let draft = a.silence_draft();
        assert_eq!((draft.people.len(), draft.days), (2, 7));
        let bob = draft.people[1].fingerprint.clone();
        // The rows move between the choice and the button.
        a.lock().data.contacts.retain(|c| c.key != [1; 32]);
        let asked = a.silence_asks(vec![bob.clone()], "Call my sister.".into(), 7);
        assert!(asked.unwrap().ends_with("7 days.\n\nCall my sister."));
        a.keep_silence(vec![bob], "Call my sister.".into(), 7)
            .unwrap();
        assert_eq!(a.lock().silence_plan().unwrap().to, [[2; 32]]);
        assert!(a.silence_keeps() && a.silence_due().is_some());
        assert!(a.silence_draft().people[0].chosen);
        // One that is gone is not dropped without a word.
        assert!(
            a.keep_silence(vec![draft.people[0].fingerprint.clone()], "".into(), 7)
                .is_err()
        );
        a.stop_silence().unwrap();
        assert!(a.silence_due().is_none() && a.silence_went().is_none());
        a.wipe_now();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
