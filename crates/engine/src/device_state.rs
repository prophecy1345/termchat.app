//! Device-bound local state (ADR-070). The platform wrapper is outside this
//! crate; here it is only a byte-oriented interface, with no IO in core and
//! no key material in strings, logs or errors.

use super::*;

/// The platform's small AEAD wrapper for the real password slots, with two
/// keys, `alias` 0 and 1 (ADR-088): a new seal takes a new key under the free
/// alias, and the old one goes once the state no longer needs it. `wrap`
/// returns `iv | ciphertext | tag`; `unwrap` reverses it. Implementations must
/// not put plaintext or platform exception text that may contain it into an
/// error. Errors are deliberately undifferentiated: the caller cannot repair
/// a missing or foreign device key.
pub trait DeviceWrapper: Send + Sync {
    /// Under key `alias`, made first if it does not exist.
    fn wrap(&self, alias: u8, aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, String>;
    /// Under key `alias`; never makes one.
    fn unwrap(&self, alias: u8, aad: &[u8], payload: &[u8]) -> Result<Vec<u8>, String>;
    /// Replaces key `alias` with a new one.
    fn fresh(&self, alias: u8) -> Result<(), String>;
    /// Deletes key `alias`, best effort.
    fn forget(&self, alias: u8);
    /// Deletes both keys, best effort, on every wipe.
    fn delete(&self);
}

/// `state.device` beside `state`; for a differently named state file, the
/// same replacement rule as the historical `.tmp` name.
pub(crate) fn device_path(state: &Path) -> PathBuf {
    state.with_extension("device")
}

/// ADR-088: the next device file, written before the state that needs it.
fn staged_path(state: &Path) -> PathBuf {
    state.with_extension("device.new")
}

const UNAVAILABLE: &str = "state cannot be opened on this device; restore a backup";
const WRITE_FAILED: &str = "could not write the device-bound state key";

pub(crate) enum StateOpenError {
    Core(CoreError),
    Message(String),
}

impl StateOpenError {
    pub(crate) fn text(self) -> String {
        match self {
            Self::Core(e) => e.to_string(),
            Self::Message(m) => m,
        }
    }
}

impl From<CoreError> for StateOpenError {
    fn from(e: CoreError) -> Self {
        Self::Core(e)
    }
}

fn device_error() -> StateOpenError {
    StateOpenError::Message(UNAVAILABLE.into())
}

/// An opened state: its client, key, app data and (ADR-088) the platform key
/// alias its device file is under.
pub(crate) type Opened = (Client, FileKey, Zeroizing<String>, u8);

/// Reads and opens any state format. The platform wrapper is used only for
/// versions 2 and 3 and only before the unchanged ADR-003 password logic runs.
pub(crate) fn load_state(
    path: &Path,
    password: &[u8],
    device: Option<&Arc<dyn DeviceWrapper>>,
) -> Result<Opened, StateOpenError> {
    let bytes = std::fs::read(path)
        .map_err(|e| StateOpenError::Message(format!("cannot read state: {e}")))?;
    let (core, key, app) = match store::state_version(&bytes).map_err(StateOpenError::Core)? {
        1 => Client::load(password, &bytes).map_err(StateOpenError::Core)?,
        _ => {
            let (plain, alias) = device_plain(path, &bytes, device).ok_or_else(device_error)?;
            let opened = Client::load_device(password, &bytes, &plain);
            return opened
                .map(|(c, k, a)| (c, k, a, alias))
                .map_err(StateOpenError::Core);
        }
    };
    Ok((core, key, app, 0))
}

/// ADR-083: opens any format with a resume blob, no password.
pub(crate) fn load_resume(
    path: &Path,
    blob: &[u8],
    device: Option<&Arc<dyn DeviceWrapper>>,
) -> Result<Opened, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read state: {e}"))?;
    let plain = match store::state_version(&bytes).map_err(|e| e.to_string())? {
        1 => None,
        _ => Some(device_plain(path, &bytes, device).ok_or(UNAVAILABLE)?),
    };
    let alias = plain.as_ref().map_or(0, |(_, a)| *a);
    let (core, key, app) =
        Client::load_resume(&bytes, plain.as_ref().map(|(p, _)| p.as_slice()), blob)
            .map_err(|e| e.to_string())?;
    Ok((core, key, app, alias))
}

/// What the platform wrapper gives back for `bytes`, and under which key, or
/// `None` when this device cannot (no wrapper, missing or foreign side file,
/// lost key). ADR-088: a crash between the staged device file and the state
/// leaves two; the one of the state's seal wins and takes the usual name, the
/// other goes.
fn device_plain(
    path: &Path,
    bytes: &[u8],
    device: Option<&Arc<dyn DeviceWrapper>>,
) -> Option<(Zeroizing<Vec<u8>>, u8)> {
    let device = device?;
    let aad = store::device_aad(bytes).ok()?;
    let (main, staged) = (device_path(path), staged_path(path));
    let fits = |file: &Path| {
        let blob = std::fs::read(file).ok()?;
        let (alias, payload) = store::parse_device_file(&blob).ok()?;
        let plain = Zeroizing::new(device.unwrap(alias, &aad, payload).ok()?);
        store::device_fits(bytes, &plain).then_some((plain, alias))
    };
    if let Some(found) = fits(&main) {
        let _ = std::fs::remove_file(&staged);
        return Some(found);
    }
    let found = fits(&staged)?;
    let _ = std::fs::rename(&staged, &main);
    Some(found)
}

/// Version-2 state this device can no longer open whatever the password: the
/// side file or the platform key is gone. Only then may Android offer a
/// restore over the existing state (ADR-070 §9); a wrong password never does.
pub fn device_state_lost(path: &Path, device: &Arc<dyn DeviceWrapper>) -> bool {
    std::fs::read(path).is_ok_and(|bytes| {
        matches!(store::state_version(&bytes), Ok(2 | 3))
            && device_plain(path, &bytes, Some(device)).is_none()
    })
}

/// Writes exactly these bytes, treating a rename that landed before a later
/// directory-sync error as success. This is the same commit discipline as
/// `save_under`, needed because the platform write itself is the commit point.
fn write_exact_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    match data::write_atomic(path, bytes) {
        Ok(()) => Ok(()),
        Err(e) => match std::fs::read(path).is_ok_and(|on_disk| on_disk == bytes) {
            true => Ok(()),
            false => Err(e.to_string()),
        },
    }
}

impl Engine {
    /// ADR-070: migration is safe only when losing the phone key cannot lose
    /// the account: a backed-up primary, a restore (which is itself from a
    /// backup), or a linked device that can be linked again.
    fn migration_ready(&self) -> bool {
        !self.is_primary() || self.data.backed_up
    }

    /// Encrypts and writes the real slots of `key`, leaving the public state
    /// untouched. For version 2 this small write is the key-change commit.
    fn write_device_file(&self, key: &FileKey, alias: u8, to: &Path) -> Result<(), String> {
        let wrapper = self.device.as_ref().ok_or(WRITE_FAILED)?;
        let aad = store::device_aad_for_key(key).map_err(|_| WRITE_FAILED)?;
        let payload = wrapper
            .wrap(alias, &aad, &store::device_plaintext(key))
            .map_err(|_| WRITE_FAILED)?;
        let blob = store::device_file(alias, &payload).map_err(|_| WRITE_FAILED)?;
        write_exact_atomic(to, &blob).map_err(|_| WRITE_FAILED.to_string())
    }

    /// ADR-088: `base` (the key, or a changed one) under a new seal and a new
    /// platform key; a copy of the files from before opens nothing after it.
    /// The staged device file first, then the state, then the old key goes.
    /// Until the state is written, nothing the state needs has changed.
    pub(crate) fn reseal(&mut self, base: FileKey) -> Result<(), String> {
        let wrapper = self.device.clone().ok_or(WRITE_FAILED)?;
        let staged = staged_path(&self.path);
        // Left by a rename that failed earlier: it is the live one now.
        if staged.exists() {
            return Err(WRITE_FAILED.into());
        }
        let key = store::new_seal(&base).map_err(|e| e.to_string())?;
        let (old, next) = (self.device_alias, 1 - self.device_alias);
        wrapper.fresh(next).map_err(|_| WRITE_FAILED)?;
        self.write_device_file(&key, next, &staged)?;
        let file = self.sealed(&key)?;
        write_exact_atomic(&self.path, &file)?;
        self.key = key;
        self.device_alias = next;
        if std::fs::rename(&staged, device_path(&self.path)).is_ok() {
            wrapper.forget(old);
        }
        Ok(())
    }

    /// Migrates once when eligible. Failure deliberately does not block the
    /// account: the file remains portable version 1 and the next unlock
    /// tries again, as ADR-070 requires.
    pub(crate) fn migrate_device_if_ready(&mut self, password: &[u8]) {
        // One try per unlock; a failure is retried at the next one.
        let _ = self.try_migrate_device(password);
    }

    fn try_migrate_device(&mut self, password: &[u8]) -> Result<(), String> {
        if self.device.is_none()
            || store::key_version(&self.key) != 1
            || !self.migration_ready()
            || self.gone
        {
            return Ok(());
        }
        // Amendment 1: a fresh DEK, so a version-1 copy from before cannot
        // open the version-2 body; older spool records keep their key.
        let fresh = store::fresh_dek(&self.key, password).map_err(|e| e.to_string())?;
        let device = store::device_key(&fresh).map_err(|e| e.to_string())?;
        let key = store::new_seal(&device).map_err(|e| e.to_string())?;
        let file = self.sealed(&key)?;
        // The side file first: before the state rename the old version-1
        // state still opens and the extra file is harmless; after it, the
        // slots it needs are already there.
        // A new platform key: one left from an earlier state opens nothing new.
        (self.device.as_ref().ok_or(WRITE_FAILED)?)
            .fresh(self.device_alias)
            .map_err(|_| WRITE_FAILED)?;
        self.write_device_file(&key, self.device_alias, &device_path(&self.path))?;
        write_exact_atomic(&self.path, &file)?;
        self.key = key;
        Ok(())
    }

    /// Best-effort platform-key deletion on every wipe. Even if it fails,
    /// `state.device` itself is shredded with the state; if shredding fails,
    /// a deleted alias is still cryptographic erasure for version 2.
    pub(crate) fn delete_device_key(&self) {
        if let Some(device) = &self.device {
            device.delete();
        }
    }
}
