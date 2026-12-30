use super::*;
use crate::engine::carry::tests::{say, two};
use crate::engine::near::tests::erase;

const SIZE: usize = 3 << 20;

/// What the person is told in the end.
fn done(x: &mut Engine) -> String {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        x.tick();
        for h in std::mem::take(&mut x.happened) {
            if let Happened::Notice(says) = h {
                assert!(x.carry.work.is_none());
                return says;
            }
        }
        assert!(Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn names(dir: &Path) -> Vec<PathBuf> {
    let all = std::fs::read_dir(dir).unwrap();
    all.map(|f| f.unwrap().path()).collect()
}

#[tokio::test]
async fn a_file_goes_over_a_stick() {
    let mut e = two("disk-stick");
    let b = e[1].me();
    let stick = e[0].path.with_file_name("stick");
    std::fs::create_dir_all(&stick).unwrap();
    say(&mut e[0], "with it");
    let bytes: Vec<u8> = (0..SIZE).map(|n| (n % 251) as u8).collect();
    e[0].send_file(0, "plan", bytes.clone()).unwrap();

    assert!(e[0].carry_save(&b, &stick.join("none")).is_err());
    e[0].carry_save(&b, &stick).unwrap();
    let second = e[0].carry_save(&b, &stick).unwrap_err();
    assert!(second.contains("wait until the file"), "{second}");
    let says = done(&mut e[0]);
    assert!(says.starts_with("Saved to "), "{says}");
    let files = names(&stick);
    assert_eq!(files.len(), 1);
    assert!(files[0].extension().is_some_and(|e| e != "part"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&files[0]).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    assert!(e[1].carry_open(&stick, false).is_err());
    assert_eq!(e[1].carry_open(&files[0], false), Ok(None));
    let says = done(&mut e[1]);
    assert!(says.starts_with("1 new message and 1 document"), "{says}");
    let rows = &e[1].data.contacts[0].messages;
    let row = rows.iter().position(|m| m.file.is_some()).unwrap();
    assert!(e[1].file_bytes(0, row).unwrap().1 == bytes);
    // The file stays where it is.
    assert_eq!(names(&stick), files);
    let _ = std::fs::remove_dir_all(stick);
    erase([&e[0], &e[1]]);
}

/// The document's copy is damaged halfway: no part of a file is left behind.
#[tokio::test]
async fn a_failed_file_is_removed() {
    let mut e = two("disk-failed");
    let b = e[1].me();
    let stick = e[0].path.with_file_name("stick");
    std::fs::create_dir_all(&stick).unwrap();
    e[0].send_file(0, "plan", vec![1; SIZE]).unwrap();
    for spool in names(&data::spool_dir(&e[0].path)) {
        std::fs::write(spool, "short").unwrap();
    }
    e[0].carry_save(&b, &stick).unwrap();
    let says = done(&mut e[0]);
    assert!(says.contains("has changed"), "{says}");
    assert!(names(&stick).is_empty());
    let _ = std::fs::remove_dir_all(stick);
    erase([&e[0], &e[1]]);
}
