//! Backup files: what restore takes, what `MOVED` erases, and the duress
//! password of a copy (ADR-003, ADR-093).

use crate::common::PASSWORD;
use crate::review_2026_11e::{ALICE, BOB, state, world};
use std::path::Path;

use termchat_engine::{Engine, Unlocked};

fn backup_with_duress(e: &mut Engine, backup: &Path, duress: &str) {
    e.backup(backup, PASSWORD, Some(duress)).unwrap();
}

/// Finding 8: a file that is no backup is not installed as the state;
/// a real backup is, and its main password opens it at once.
#[tokio::test(flavor = "multi_thread")]
async fn only_a_backup_is_restored() {
    let (mut e, dir) = world("restore").await;
    let (state, photo, backup) = (
        state(&dir, "new"),
        dir.join("photo.jpg"),
        dir.join("backup"),
    );
    std::fs::write(&photo, vec![0xff; 4096]).unwrap();
    let err = match termchat_engine::engine::restore(&state, &photo, PASSWORD.as_bytes()) {
        Err(err) => err,
        Ok(_) => panic!("a photo was restored"),
    };
    assert_eq!(err, "not a termchat.app backup");
    assert!(!state.exists());
    e[ALICE].backup(&backup, PASSWORD, None).unwrap();
    match termchat_engine::engine::restore(&state, &backup, PASSWORD.as_bytes()).unwrap() {
        Unlocked::Open(x) => assert_eq!(x.me(), e[ALICE].me()),
        Unlocked::Wiped => panic!("the main password wiped nothing"),
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// ADR-093: `MOVED` asks about a backup it would erase and can spare it; the
/// panic wipe, the same wipe without the question, erases it as before.
#[tokio::test(flavor = "multi_thread")]
async fn moved_asks_about_the_backup() {
    let (mut e, dir) = world("moved").await;
    let (kept, erased) = (dir.join("kept"), dir.join("erased"));
    let (why, found) = e[ALICE].before_moved().unwrap().unwrap();
    assert!(found.is_empty() && why.contains("no backup"), "{why}");
    e[ALICE].backup(&kept, PASSWORD, None).unwrap();
    let (why, found) = e[ALICE].before_moved().unwrap().unwrap();
    assert!(found.len() == 1 && why.contains("kept"), "{why}");
    // Moved away, or another file in its place: nothing to ask.
    let bytes = std::fs::read(&kept).unwrap();
    std::fs::remove_file(&kept).unwrap();
    assert_eq!(e[ALICE].before_moved().unwrap(), None);
    std::fs::write(&kept, vec![7; 4096]).unwrap();
    assert_eq!(e[ALICE].before_moved().unwrap(), None);
    std::fs::write(&kept, &bytes).unwrap();

    let me = e[ALICE].me();
    e[ALICE].moved(&[]).unwrap();
    assert!(!state(&dir, "alice").exists());
    assert_eq!(std::fs::read(&kept).unwrap(), bytes);
    match termchat_engine::engine::restore(&state(&dir, "new"), &kept, PASSWORD.as_bytes()) {
        Ok(Unlocked::Open(x)) => assert_eq!(x.me(), me),
        _ => panic!("the kept backup does not restore"),
    }

    e[BOB].backup(&erased, PASSWORD, None).unwrap();
    assert!(e[BOB].leave(true));
    assert!(!erased.exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Audit 2026-12-22, finding 3: `MOVED` erases what it named, not a backup
/// that turned up after the question.
#[tokio::test(flavor = "multi_thread")]
async fn moved_erases_only_what_it_named() {
    let (mut e, dir) = world("moved-late").await;
    let (named, late) = (dir.join("named"), dir.join("late"));
    for p in [&named, &late] {
        e[ALICE].backup(p, PASSWORD, None).unwrap();
    }
    let bytes = std::fs::read(&late).unwrap();
    std::fs::remove_file(&late).unwrap();
    // Not readable as a file: neither there nor surely gone.
    std::fs::create_dir(&late).unwrap();
    let (why, found) = e[ALICE].before_moved().unwrap().unwrap();
    assert!(why.contains("Could not be checked"), "{why}");
    assert_eq!(found.len(), 1);
    std::fs::remove_dir(&late).unwrap();
    std::fs::write(&late, &bytes).unwrap();
    e[ALICE].moved(&found).unwrap();
    assert!(!named.exists() && !state(&dir, "alice").exists());
    assert_eq!(std::fs::read(&late).unwrap(), bytes);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Audit 2026-12-22, finding 4: a backup among the app's own files would go
/// with them, whatever was promised.
#[tokio::test(flavor = "multi_thread")]
async fn no_backup_among_the_apps_own_files() {
    let (mut e, dir) = world("reserved").await;
    let home = dir.join("alice");
    let names = [
        "state",
        "state.tmp",
        "state.device",
        "state.device.new",
        "settings.json",
        "Settings.JSON",
        "backups",
        "lock",
        "arti",
        "state.spool",
        ".tc-0123456789abcdef.tmp",
    ];
    for name in names {
        let err = e[ALICE].backup(&home.join(name), PASSWORD, None);
        assert!(err.is_err_and(|e| e.contains("app's own data")), "{name}");
    }
    // The same names elsewhere, and other names here, are the user's.
    e[ALICE]
        .backup(&dir.join("settings.json"), PASSWORD, None)
        .unwrap();
    let copy = home.join("travel-copy");
    e[ALICE].backup(&copy, PASSWORD, None).unwrap();
    // One from before this check: MOVED stops instead of promising to keep it.
    std::fs::rename(&copy, home.join("settings.json")).unwrap();
    let list = std::fs::read_to_string(home.join("backups")).unwrap();
    let id = list.lines().last().unwrap().split_once(' ').unwrap().0;
    let old = home.canonicalize().unwrap().join("settings.json");
    std::fs::write(home.join("backups"), format!("{id} {}\n", old.display())).unwrap();
    assert!(
        e[ALICE]
            .before_moved()
            .unwrap_err()
            .contains("move it elsewhere")
    );
    std::fs::write(home.join("backups"), [0xff; 200]).unwrap();
    assert!(
        e[ALICE]
            .before_moved()
            .unwrap_err()
            .contains("cannot be read")
    );
    assert!(state(&dir, "alice").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// ADR-003, amendment 1: a wrong restore password changes no byte on disk,
/// writes no `backups` line and answers exactly as at unlock.
#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_restore_password_writes_nothing() {
    let (mut e, dir) = world("restore-wrong").await;
    let (state, backup) = (state(&dir, "new"), dir.join("backup"));
    e[ALICE].backup(&backup, PASSWORD, None).unwrap();
    std::fs::write(&state, b"previous state").unwrap();
    let before = std::fs::read(&state).unwrap();
    let err = match termchat_engine::engine::restore(&state, &backup, b"not the backup password") {
        Err(err) => err,
        Ok(_) => panic!("a wrong password restored the backup"),
    };
    assert_eq!(err, "wrong password");
    assert_eq!(std::fs::read(&state).unwrap(), before);
    assert!(!state.with_file_name("backups").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Audit 2026-12-08, finding 1: when the list of backups cannot be written,
/// restore fails before the state is replaced.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_backup_list_keeps_the_state() {
    let (mut e, dir) = world("restore-list").await;
    let (state, backup) = (state(&dir, "new"), dir.join("backup"));
    e[ALICE].backup(&backup, PASSWORD, None).unwrap();
    std::fs::write(&state, b"previous state").unwrap();
    // A folder where the list goes: writing it fails.
    std::fs::create_dir_all(state.with_file_name("backups").join("x")).unwrap();
    assert!(termchat_engine::engine::restore(&state, &backup, PASSWORD.as_bytes()).is_err());
    assert_eq!(std::fs::read(&state).unwrap(), b"previous state");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// ADR-003, amendment 2: a backup written with its own duress password still
/// restores with its main password.
#[tokio::test(flavor = "multi_thread")]
async fn a_backup_with_duress_restores_with_its_main_password() {
    let (mut e, dir) = world("backup-duress-main").await;
    let (state, backup) = (state(&dir, "new"), dir.join("backup"));
    let duress = "totally different duress password";
    e[ALICE].backup(&backup, PASSWORD, Some(duress)).unwrap();
    match termchat_engine::engine::restore(&state, &backup, PASSWORD.as_bytes()).unwrap() {
        Unlocked::Open(x) => assert_eq!(x.me(), e[ALICE].me()),
        Unlocked::Wiped => panic!("the main password wiped the state"),
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// ADR-003, amendment 2: the backup's two passwords are rejected when they
/// match, before anything is written.
#[tokio::test(flavor = "multi_thread")]
async fn a_backup_duress_password_cannot_be_its_password() {
    let (mut e, dir) = world("backup-duress-same").await;
    let backup = dir.join("backup");
    assert!(e[ALICE].backup(&backup, PASSWORD, Some(PASSWORD)).is_err());
    assert!(!backup.exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// ADR-003, amendment 2: a duress password too close to the backup password,
/// or too weak, is rejected before anything is written.
#[tokio::test(flavor = "multi_thread")]
async fn a_backup_duress_password_keeps_the_device_rules() {
    let (mut e, dir) = world("backup-duress-rules").await;
    let backup = dir.join("backup");
    for duress in ["correct horse battery staple violi", "password"] {
        assert!(e[ALICE].backup(&backup, PASSWORD, Some(duress)).is_err());
        assert!(!backup.exists());
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// ADR-003, amendment 2: an empty duress password leaves the copy without a
/// duress slot, so another password is merely wrong.
#[tokio::test(flavor = "multi_thread")]
async fn an_empty_backup_duress_password_writes_no_slot() {
    let (mut e, dir) = world("backup-duress-empty").await;
    let (state, backup) = (state(&dir, "new"), dir.join("backup"));
    e[ALICE].backup(&backup, PASSWORD, Some("")).unwrap();
    let err = match termchat_engine::engine::restore(
        &state,
        &backup,
        b"totally different duress password",
    ) {
        Err(err) => err,
        Ok(_) => panic!("a random slot opened as duress"),
    };
    assert_eq!(err, "wrong password");
    assert!(backup.exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// ADR-003, amendment 1: the backup's duress password wipes the old state,
/// registered backups, their list and the selected file itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_duress_restore_password_wipes_the_state_and_the_backup() {
    let (mut e, dir) = world("restore-duress").await;
    let (state, backup, registered) = (
        state(&dir, "new"),
        dir.join("backup"),
        dir.join("registered"),
    );
    let duress = "totally different duress password";
    backup_with_duress(&mut e[ALICE], &backup, duress);
    std::fs::write(&state, b"previous state").unwrap();
    let bytes = std::fs::read(&backup).unwrap();
    std::fs::write(&registered, &bytes).unwrap();
    termchat_engine::data::remember_backup(&state, &registered, &bytes).unwrap();
    match termchat_engine::engine::restore(&state, &backup, duress.as_bytes()).unwrap() {
        Unlocked::Wiped => {}
        Unlocked::Open(_) => panic!("the duress password opened the backup"),
    }
    assert!(!state.exists());
    assert!(!backup.exists());
    assert!(!registered.exists());
    assert!(!state.with_file_name("backups").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}
