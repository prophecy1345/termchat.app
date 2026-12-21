//! ADR-070: device-bound state migration, wrapper failures, duress and restore.
//! The test wrapper is deliberately not cryptography: it only models the
//! platform boundary and accepts/refuses blobs by their device id.
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only file

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use termchat_engine::{DeviceWrapper, Engine, Setup, Unlocked};

const PASSWORD: &str = "correct horse battery staple violin";
const NEW_PASSWORD: &str = "orange notebook river lantern cloud";
const DURESS: &str = "yellow mountain coffee stone bridge";

/// Two platform keys, each a number that changes when it is made again
/// (ADR-088): a payload opens only under the key it names, while it lives.
struct TestDevice {
    id: u8,
    deleted: AtomicBool,
    keys: Mutex<([Option<u8>; 2], u8)>,
    /// Tests: `forget` keeps the key, as a platform that failed to delete it.
    keep_old: AtomicBool,
}

impl TestDevice {
    fn new(id: u8) -> Arc<Self> {
        Arc::new(Self {
            id,
            deleted: AtomicBool::new(false),
            keys: Mutex::new(([None; 2], 0)),
            keep_old: AtomicBool::new(false),
        })
    }
}

impl DeviceWrapper for TestDevice {
    fn wrap(&self, alias: u8, _: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, String> {
        use termchat_core::store::{DEVICE_PLAIN, DEVICE_SLOTS};
        if ![DEVICE_SLOTS, DEVICE_PLAIN].contains(&plaintext.len()) {
            return Err("bad test plaintext".into());
        }
        let mut keys = self.keys.lock().unwrap();
        let (slots, made) = &mut *keys;
        let key = *slots[usize::from(alias)].get_or_insert_with(|| {
            *made += 1;
            *made
        });
        let mut payload = vec![0; 12 + plaintext.len() + 16];
        payload[0] = self.id;
        payload[1] = key;
        payload[2..2 + plaintext.len()].copy_from_slice(plaintext);
        Ok(payload)
    }

    fn unwrap(&self, alias: u8, _: &[u8], payload: &[u8]) -> Result<Vec<u8>, String> {
        let key = self.keys.lock().unwrap().0[usize::from(alias)];
        if payload.len() < 28 || payload[0] != self.id || key != Some(payload[1]) {
            return Err("foreign test device".into());
        }
        Ok(payload[2..2 + payload.len() - 28].to_vec())
    }

    fn fresh(&self, alias: u8) -> Result<(), String> {
        let mut keys = self.keys.lock().unwrap();
        keys.1 += 1;
        keys.0[usize::from(alias)] = Some(keys.1);
        Ok(())
    }

    fn forget(&self, alias: u8) {
        if !self.keep_old.load(Ordering::SeqCst) {
            self.keys.lock().unwrap().0[usize::from(alias)] = None;
        }
    }

    fn delete(&self) {
        self.keys.lock().unwrap().0 = [None; 2];
        self.deleted.store(true, Ordering::SeqCst);
    }
}

fn state(dir: &Path) -> PathBuf {
    dir.join("state")
}

fn device_file(dir: &Path) -> PathBuf {
    dir.join("state.device")
}

fn version(dir: &Path) -> u16 {
    termchat_core::store::state_version(&std::fs::read(state(dir)).unwrap()).unwrap()
}

fn setup(dir: &Path, device: Arc<TestDevice>) -> Box<Engine> {
    std::fs::create_dir_all(dir).unwrap();
    let setup = Setup {
        relay_url: "ws://127.0.0.1:9/",
        onion_url: None,
        tor: false,
        nickname: "alice",
        password: PASSWORD,
    };
    Engine::setup_with_device(&state(dir), &setup, Some(device)).unwrap()
}

fn unlock(dir: &Path, password: &str, device: Arc<TestDevice>) -> Result<Unlocked, String> {
    Engine::unlock_with_device(&state(dir), password.as_bytes(), Some(device))
}

fn open(unlocked: Unlocked) -> Box<Engine> {
    match unlocked {
        Unlocked::Open(e) => e,
        Unlocked::Wiped => panic!("wiped"),
    }
}

fn unlock_error(d: &Path, password: &str, device: Arc<TestDevice>) -> String {
    match unlock(d, password, device) {
        Err(e) => e,
        Ok(_) => panic!("unexpectedly unlocked"),
    }
}

/// Set up, back up, and unlock again: ADR-070 amendment 1 migrates at the
/// unlock after the first backup, when the password is in hand.
fn backed_up(d: &Path, device: Arc<TestDevice>) -> Box<Engine> {
    let mut e = setup(d, device.clone());
    e.backup(&d.join("backup"), PASSWORD, None).unwrap();
    assert_eq!(
        version(d),
        1,
        "no password at backup time: no migration yet"
    );
    drop(e);
    let e = open(unlock(d, PASSWORD, device).unwrap());
    assert_eq!(version(d), 3);
    e
}

fn dir(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "termchat-state-device-{name}-{}",
        std::process::id()
    ))
}

#[tokio::test]
async fn v1_stays_without_a_backup_and_migrates_after_one() {
    let d = dir("backup");
    let device = TestDevice::new(1);
    let e = setup(&d, device.clone());
    assert_eq!(version(&d), 1);
    assert!(!device_file(&d).exists());
    drop(e);

    // Legacy v1 opens, but unlock alone does not make migration eligible.
    let mut e = open(unlock(&d, PASSWORD, device.clone()).unwrap());
    assert_eq!(version(&d), 1);
    e.backup(&d.join("backup"), PASSWORD, None).unwrap();
    assert_eq!(version(&d), 1);
    drop(e);
    let e = open(unlock(&d, PASSWORD, device.clone()).unwrap());
    assert_eq!(version(&d), 3);
    assert_eq!(
        std::fs::read(device_file(&d)).unwrap().len(),
        termchat_core::store::DEVICE_FILE_V2
    );
    drop(e);

    // The same device opens v2. A copy without the side file, or with the
    // side file but another device wrapper, is not a password oracle.
    open(unlock(&d, PASSWORD, device.clone()).unwrap());
    let copy = dir("backup-copy");
    std::fs::create_dir_all(&copy).unwrap();
    std::fs::copy(state(&d), state(&copy)).unwrap();
    let missing = unlock_error(&copy, PASSWORD, device.clone());
    assert_ne!(missing, "wrong password");
    std::fs::copy(device_file(&d), device_file(&copy)).unwrap();
    let foreign = unlock_error(&copy, PASSWORD, TestDevice::new(2));
    assert_ne!(foreign, "wrong password");
    open(unlock(&copy, PASSWORD, device).unwrap());
    let _ = std::fs::remove_dir_all(d);
    let _ = std::fs::remove_dir_all(copy);
}

/// Copies of `state` and `state.device` of `d` into `to`, as someone with
/// write access later would put them back.
fn copy_files(d: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    std::fs::copy(state(d), state(to)).unwrap();
    std::fs::copy(device_file(d), device_file(to)).unwrap();
}

fn put_back(copy: &Path, d: &Path) {
    std::fs::copy(state(copy), state(d)).unwrap();
    std::fs::copy(device_file(copy), device_file(d)).unwrap();
}

/// ADR-088: a password or duress change takes a new seal; the files from
/// before, put back, open with neither the old password nor the new one.
#[tokio::test]
async fn password_and_duress_changes_take_a_new_seal() {
    let d = dir("rekey");
    let copy = dir("rekey-copy");
    let device = TestDevice::new(1);
    let mut e = backed_up(&d, device.clone());
    copy_files(&d, &copy);

    e.change_password(PASSWORD, NEW_PASSWORD).unwrap();
    e.set_duress(NEW_PASSWORD, Some(DURESS)).unwrap();
    drop(e);
    open(unlock(&d, NEW_PASSWORD, device.clone()).unwrap());
    let now = dir("rekey-now");
    copy_files(&d, &now);
    put_back(&copy, &d);
    for password in [PASSWORD, NEW_PASSWORD] {
        assert!(unlock(&d, password, device.clone()).is_err(), "{password}");
    }
    assert!(state(&d).exists(), "a refused copy wipes nothing");
    put_back(&now, &d);

    assert!(matches!(
        unlock(&d, DURESS, device.clone()).unwrap(),
        Unlocked::Wiped
    ));
    assert!(!state(&d).exists());
    assert!(!device_file(&d).exists());
    assert!(device.deleted.load(Ordering::SeqCst));
    for x in [d, copy, now] {
        let _ = std::fs::remove_dir_all(x);
    }
}

/// ADR-088: a block takes a new seal at the next save; the files from before
/// it open neither by password nor by resume. If the platform kept the old
/// key (the control), the copy would open: that key is what protects.
#[tokio::test]
async fn a_copy_from_before_a_block_opens_nothing() {
    for keep_old in [false, true] {
        let d = dir(&format!("block-{keep_old}"));
        let copy = dir(&format!("block-copy-{keep_old}"));
        let device = TestDevice::new(1);
        device.keep_old.store(keep_old, Ordering::SeqCst);
        let mut e = backed_up(&d, device.clone());
        copy_files(&d, &copy);
        let blob = e.resume_blob();
        e.block_in_group([9; 32], true);
        assert!(e.persist());
        drop(e);
        put_back(&copy, &d);
        let by_password = unlock(&d, PASSWORD, device.clone()).is_ok();
        let by_resume = Engine::unlock_with_resume(&state(&d), &blob, Some(device.clone())).is_ok();
        assert_eq!(
            (by_password, by_resume),
            (keep_old, keep_old),
            "keep_old {keep_old}"
        );
        for x in [d, copy] {
            let _ = std::fs::remove_dir_all(x);
        }
    }
}

/// ADR-088: a crash after the staged device file, before or after the state:
/// the next start opens the one that fits and settles the files.
#[tokio::test]
async fn a_crash_between_the_device_file_and_the_state_opens() {
    let d = dir("crash");
    let device = TestDevice::new(1);
    drop(backed_up(&d, device.clone()));
    let staged = d.join("state.device.new");
    let mut e = open(unlock(&d, PASSWORD, device.clone()).unwrap());
    let old_device = std::fs::read(device_file(&d)).unwrap();
    e.block_in_group([9; 32], true);
    assert!(e.persist());
    drop(e);
    let after = std::fs::read(state(&d)).unwrap();
    let new_device = std::fs::read(device_file(&d)).unwrap();
    // After the state, before the rename: the old name still holds the old file.
    device.keep_old.store(true, Ordering::SeqCst);
    std::fs::write(&staged, &new_device).unwrap();
    std::fs::write(device_file(&d), &old_device).unwrap();
    std::fs::write(state(&d), &after).unwrap();
    drop(open(unlock(&d, PASSWORD, device.clone()).unwrap()));
    assert!(!staged.exists(), "the staged file took the usual name");
    // Before the state write: the state and its device file as they were,
    // a staged file of a seal the state never took.
    std::fs::write(&staged, &new_device).unwrap();
    drop(open(unlock(&d, PASSWORD, device.clone()).unwrap()));
    assert!(!staged.exists(), "the stale staged file went");
    let _ = std::fs::remove_dir_all(d);
}

#[tokio::test]
async fn restore_migrates_immediately_on_the_new_device() {
    let source = dir("restore-source");
    let target = dir("restore-target");
    let first = TestDevice::new(1);
    let second = TestDevice::new(2);
    let mut e = setup(&source, first);
    e.backup(&source.join("backup"), PASSWORD, None).unwrap();
    drop(e);

    let unlocked = termchat_engine::engine::restore_with_device(
        &state(&target),
        &source.join("backup"),
        PASSWORD.as_bytes(),
        Some(second.clone()),
    )
    .unwrap();
    open(unlocked);
    assert_eq!(version(&target), 3);
    assert_eq!(
        termchat_core::store::state_version(&std::fs::read(source.join("backup")).unwrap())
            .unwrap(),
        1,
        "the portable backup itself stays v1"
    );
    open(unlock(&target, PASSWORD, second).unwrap());
    let _ = std::fs::remove_dir_all(source);
    let _ = std::fs::remove_dir_all(target);
}

#[tokio::test]
async fn a_malformed_side_file_is_an_error_and_wipes_nothing() {
    let d = dir("malformed");
    let device = TestDevice::new(1);
    drop(backed_up(&d, device.clone()));

    let truncated = std::fs::read(device_file(&d)).unwrap()[..20].to_vec();
    std::fs::write(device_file(&d), truncated).unwrap();
    let err = unlock_error(&d, PASSWORD, device);
    assert_ne!(err, "wrong password");
    assert!(state(&d).exists(), "a corrupt wrapper is never duress");
    let _ = std::fs::remove_dir_all(d);
}

#[tokio::test]
async fn a_linked_device_needs_no_backup_to_migrate() {
    let d = dir("linked");
    let device = TestDevice::new(1);
    let mut e = setup(&d, device.clone());
    assert_eq!(version(&d), 1);
    // Migration depends only on the ADR-028 fact `primary.is_some()`. The
    // cryptographic identity is irrelevant to this storage rule, so the test
    // does not need a relay round trip.
    let identity = e.core().identity();
    e.data.primary = Some(identity);
    assert!(e.persist());
    drop(e);
    open(unlock(&d, PASSWORD, device).unwrap());
    assert_eq!(version(&d), 3);
    assert!(device_file(&d).exists());
    let _ = std::fs::remove_dir_all(d);
}

#[tokio::test]
async fn a_staged_android_backup_does_not_migrate_until_confirmed() {
    let d = dir("staged");
    let device = TestDevice::new(1);
    let mut e = setup(&d, device.clone());
    e.backup_staged(&d.join("backup.tmp"), PASSWORD, None)
        .unwrap();
    drop(e);
    let mut e = open(unlock(&d, PASSWORD, device.clone()).unwrap());
    assert_eq!(version(&d), 1);
    e.data.backed_up = true;
    assert!(e.persist());
    drop(e);
    open(unlock(&d, PASSWORD, device).unwrap());
    assert_eq!(version(&d), 3);
    let _ = std::fs::remove_dir_all(d);
}

/// A Keystore that refuses everything, counting the attempts.
struct BrokenDevice(AtomicUsize);

impl DeviceWrapper for BrokenDevice {
    fn wrap(&self, _: u8, _: &[u8], _: &[u8]) -> Result<Vec<u8>, String> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err("broken".into())
    }

    fn unwrap(&self, _: u8, _: &[u8], _: &[u8]) -> Result<Vec<u8>, String> {
        Err("broken".into())
    }

    fn fresh(&self, _: u8) -> Result<(), String> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err("broken".into())
    }

    fn forget(&self, _: u8) {}

    fn delete(&self) {}
}

#[tokio::test]
async fn a_broken_keystore_is_tried_once_per_unlock() {
    let d = dir("broken");
    let device = Arc::new(BrokenDevice(AtomicUsize::new(0)));
    std::fs::create_dir_all(&d).unwrap();
    let setup = Setup {
        relay_url: "ws://127.0.0.1:9/",
        onion_url: None,
        tor: false,
        nickname: "alice",
        password: PASSWORD,
    };
    let mut e = Engine::setup_with_device(&state(&d), &setup, Some(device.clone())).unwrap();
    e.backup(&d.join("backup"), PASSWORD, None).unwrap();
    drop(e);
    let mut e = open(
        Engine::unlock_with_device(&state(&d), PASSWORD.as_bytes(), Some(device.clone())).unwrap(),
    );
    for _ in 0..5 {
        assert!(e.persist());
    }
    assert_eq!(device.0.load(Ordering::SeqCst), 1);
    assert_eq!(version(&d), 1, "failed migration leaves portable v1");
    let _ = std::fs::remove_dir_all(d);
}

#[tokio::test]
async fn a_lost_device_key_offers_restore_but_a_wrong_password_does_not() {
    let d = dir("lost");
    let first = TestDevice::new(1);
    let mut e = setup(&d, first.clone());
    let first_dyn: Arc<dyn DeviceWrapper> = first.clone();
    assert!(
        !termchat_engine::device_state_lost(&state(&d), &first_dyn),
        "v1 is never lost"
    );
    e.backup(&d.join("backup"), PASSWORD, None).unwrap();
    drop(e);
    drop(open(unlock(&d, PASSWORD, first.clone()).unwrap()));
    assert_eq!(version(&d), 3);
    assert_eq!(unlock_error(&d, "wrong", first.clone()), "wrong password");
    assert!(!termchat_engine::device_state_lost(&state(&d), &first_dyn));

    // The platform key is gone: another device id stands for a fresh Keystore.
    let fresh = TestDevice::new(2);
    let fresh_dyn: Arc<dyn DeviceWrapper> = fresh.clone();
    assert_ne!(unlock_error(&d, PASSWORD, fresh.clone()), "wrong password");
    assert!(termchat_engine::device_state_lost(&state(&d), &fresh_dyn));
    assert!(state(&d).exists(), "a lost key erases nothing by itself");

    open(
        termchat_engine::engine::restore_with_device(
            &state(&d),
            &d.join("backup"),
            PASSWORD.as_bytes(),
            Some(fresh.clone()),
        )
        .unwrap(),
    );
    assert!(
        fresh.deleted.load(Ordering::SeqCst),
        "restore starts a fresh key"
    );
    assert_eq!(version(&d), 3);
    assert!(!termchat_engine::device_state_lost(&state(&d), &fresh_dyn));
    open(unlock(&d, PASSWORD, fresh).unwrap());
    let _ = std::fs::remove_dir_all(d);
}

/// Audit 2026-12-11, finding 3: the platform key goes only after the restored
/// file is written. A key that was only out of reach for a moment still opens
/// the old state when the write fails.
#[tokio::test]
async fn a_failed_restore_write_keeps_the_platform_key() {
    let source = dir("restore-fail-source");
    let target = dir("restore-fail-target");
    let mut e = setup(&source, TestDevice::new(1));
    e.backup(&source.join("backup"), PASSWORD, None).unwrap();
    drop(e);
    // A directory where the state file should be: the final rename fails.
    std::fs::create_dir_all(state(&target).join("in-the-way")).unwrap();
    let device = TestDevice::new(2);
    assert!(
        termchat_engine::engine::restore_with_device(
            &state(&target),
            &source.join("backup"),
            PASSWORD.as_bytes(),
            Some(device.clone()),
        )
        .is_err()
    );
    assert!(!device.deleted.load(Ordering::SeqCst));
    let _ = std::fs::remove_dir_all(source);
    let _ = std::fs::remove_dir_all(target);
}

// ADR-070 amendment 1: where a copy could know the old DEK, the state gets a
// fresh one. "Knows" below: a spool record sealed under one key opens with
// the other, which holds exactly when that key has the DEK (current or kept).

/// The file key of the state in `d`, as a copy with `password` would open it.
fn key_of(d: &Path, password: &str) -> termchat_core::FileKey {
    let file = std::fs::read(state(d)).unwrap();
    if termchat_core::store::state_version(&file).unwrap() == 1 {
        return termchat_core::Client::load(password.as_bytes(), &file)
            .unwrap()
            .1;
    }
    let side = std::fs::read(device_file(d)).unwrap();
    let (_, payload) = termchat_core::store::parse_device_file(&side).unwrap();
    let plain = &payload[2..2 + termchat_core::store::DEVICE_PLAIN];
    termchat_core::Client::load_device(password.as_bytes(), &file, plain)
        .unwrap()
        .1
}

/// Whether `reader` opens a record sealed under `writer`'s current DEK.
fn knows(reader: &termchat_core::FileKey, writer: &termchat_core::FileKey) -> bool {
    let record = termchat_core::seal_record(writer, b"t", b"x").unwrap();
    termchat_core::open_record(reader, b"t", &record).is_ok()
}

#[tokio::test]
async fn a_restore_does_not_keep_the_backups_dek() {
    let source = dir("dek-restore-source");
    let target = dir("dek-restore-target");
    let mut e = setup(&source, TestDevice::new(1));
    e.backup(&source.join("backup"), PASSWORD, Some(DURESS))
        .unwrap();
    drop(e);
    let backup = std::fs::read(source.join("backup")).unwrap();
    let backup_key = termchat_core::Client::load(PASSWORD.as_bytes(), &backup)
        .unwrap()
        .1;

    let device = TestDevice::new(2);
    open(
        termchat_engine::engine::restore_with_device(
            &state(&target),
            &source.join("backup"),
            PASSWORD.as_bytes(),
            Some(device.clone()),
        )
        .unwrap(),
    );
    assert_eq!(version(&target), 3);
    let restored = key_of(&target, PASSWORD);
    assert!(
        !knows(&backup_key, &restored),
        "the backup cannot read the new state"
    );
    assert!(!knows(&restored, &backup_key), "nor is its DEK kept");
    // The backup's duress password still wipes the restored state.
    assert!(matches!(
        unlock(&target, DURESS, device).unwrap(),
        Unlocked::Wiped
    ));
    let _ = std::fs::remove_dir_all(source);
    let _ = std::fs::remove_dir_all(target);
}

#[tokio::test]
async fn migration_takes_a_fresh_dek_and_keeps_the_old_for_records() {
    let d = dir("dek-migrate");
    let device = TestDevice::new(1);
    let mut e = setup(&d, device.clone());
    e.backup(&d.join("backup"), PASSWORD, None).unwrap();
    drop(e);
    let v1 = key_of(&d, PASSWORD);
    drop(open(unlock(&d, PASSWORD, device.clone()).unwrap()));
    assert_eq!(version(&d), 3);
    let v2 = key_of(&d, PASSWORD);
    assert!(!knows(&v1, &v2), "a copy from before cannot read version 2");
    assert!(knows(&v2, &v1), "older records still open");
    // Still after another unlock and save.
    let mut e = open(unlock(&d, PASSWORD, device).unwrap());
    assert!(e.persist());
    drop(e);
    assert!(knows(&key_of(&d, PASSWORD), &v1));
    let _ = std::fs::remove_dir_all(d);
}

#[tokio::test]
async fn a_version_1_password_change_takes_a_fresh_dek() {
    let d = dir("dek-rekey");
    std::fs::create_dir_all(&d).unwrap();
    let setup = Setup {
        relay_url: "ws://127.0.0.1:9/",
        onion_url: None,
        tor: false,
        nickname: "alice",
        password: PASSWORD,
    };
    let mut e = Engine::setup(&state(&d), &setup).unwrap();
    e.set_duress(PASSWORD, Some(DURESS)).unwrap();
    let old = key_of(&d, PASSWORD);
    e.change_password(PASSWORD, NEW_PASSWORD).unwrap();
    drop(e);
    let new = key_of(&d, NEW_PASSWORD);
    assert!(!knows(&old, &new), "the old password's copy cannot read on");
    assert!(knows(&new, &old), "older records still open");
    assert!(matches!(
        Engine::unlock(&state(&d), DURESS.as_bytes()).unwrap(),
        Unlocked::Wiped
    ));
    let _ = std::fs::remove_dir_all(d);
}

#[tokio::test]
async fn adr_083_resume_blob_reopens_without_the_password() {
    let d = dir("resume");
    let device = TestDevice::new(7);
    let resume = |blob: &[u8], device: Arc<TestDevice>| {
        Engine::unlock_with_resume(&state(&d), blob, Some(device))
    };

    // Version 1: the slots come from the file itself.
    let e = setup(&d, device.clone());
    let blob = e.resume_blob();
    drop(e);
    assert_eq!(version(&d), 1);
    assert!(resume(&blob, device.clone()).is_ok());

    // Version 2: the slots come from the wrapper; a password change keeps
    // the DEK there, so the blob written before it still opens.
    let mut e = backed_up(&d, device.clone());
    assert!(
        resume(&blob, device.clone()).is_err(),
        "migration's fresh DEK"
    );
    let blob = e.resume_blob();
    e.change_password(PASSWORD, NEW_PASSWORD).unwrap();
    drop(e);
    let mut e = resume(&blob, device.clone()).unwrap();
    assert_eq!(e.data.nickname, "alice");
    // A key opened this way still saves and keeps the new password.
    e.persist();
    drop(e);
    open(unlock(&d, NEW_PASSWORD, device.clone()).unwrap());

    // Another phone's key, a damaged or empty blob: an error, never a panic.
    assert!(resume(&blob, TestDevice::new(8)).is_err());
    let mut bad = blob.to_vec();
    bad[9] ^= 1;
    assert!(resume(&bad, device.clone()).is_err());
    assert!(resume(&[], device.clone()).is_err());
    let _ = std::fs::remove_dir_all(&d);
}
