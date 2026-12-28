//! ADR-103, through a real relay: the list of books, places and bookmarks
//! follow on our own devices, and only there.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::io::copy_bidirectional;
use tokio::net::{TcpListener, TcpStream};

use crate::common::{PASSWORD, befriend, engine, pump, settle, start_roomy_relay};
use crate::restore::link;
use termchat_engine::books;
use termchat_engine::engine::{BookId, BookInfo, Place};
use termchat_engine::{Engine, Unlocked};

fn add(e: &mut Engine, title: &str) -> BookId {
    let text = format!(
        "<?xml version=\"1.0\"?><FictionBook><description><title-info>\
         <book-title>{title}</book-title></title-info></description>\
         <body><section>{}</section></body></FictionBook>",
        "<p>a line</p>".repeat(50)
    );
    let parsed = books::read(text.as_bytes(), &AtomicBool::new(false)).unwrap();
    let written = e.begin_book().unwrap().finish(&parsed.book).unwrap();
    e.add_book(written).unwrap()
}

fn at(paragraph: u32) -> Place {
    Place {
        chapter: 0,
        paragraph,
    }
}

fn elsewhere<'a>(e: &'a Engine, id: &BookId) -> Option<&'a BookInfo> {
    e.books_elsewhere().iter().find(|b| b.id == *id)
}

fn unlock(dir: &Path, name: &str) -> Box<Engine> {
    match Engine::unlock(&dir.join(name), PASSWORD.as_bytes()).unwrap() {
        Unlocked::Open(mut x) => {
            x.books_on = true;
            x.books().unwrap();
            x
        }
        _ => panic!("no state"),
    }
}

fn sync(e: &mut Engine) {
    e.books_on = true;
    e.set_books_sync(true).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn books_places_and_bookmarks_follow_on_our_devices() {
    let url = start_roomy_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-books-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut e: Vec<_> = ["phone", "laptop", "bob", "tablet"]
        .map(|name| engine(&dir, name, &url))
        .into();
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    befriend(&mut e, 0, 2).await;
    link(&mut e, 0, 1).await;

    // All there was before the laptop's switch comes with it.
    sync(&mut e[0]);
    e[2].books_on = true;
    let id = add(&mut e[0], "War");
    e[0].set_place(&id, at(7)).unwrap();
    assert!(e[0].switch_bookmark(&id, at(3), "three").unwrap());
    settle(&mut e, 500).await;
    assert!(e[1].books().unwrap().is_empty() && e[1].books_elsewhere().is_empty());
    sync(&mut e[1]);
    sync(&mut e[2]);
    pump(&mut e, |e| {
        elsewhere(&e[1], &id).is_some_and(|b| b.place == at(7) && b.bookmarks.len() == 1)
    })
    .await;
    let book = elsewhere(&e[1], &id).unwrap();
    assert_eq!((&*book.title, &*book.bookmarks[0].words), ("War", "three"));

    // Then each change by itself; back is a move, too.
    e[0].set_place(&id, at(2)).unwrap();
    e[0].share_places();
    assert!(!e[0].switch_bookmark(&id, at(3), "").unwrap());
    assert!(e[0].switch_bookmark(&id, at(9), "nine").unwrap());
    pump(&mut e, |e| {
        elsewhere(&e[1], &id).is_some_and(|b| {
            b.place == at(2) && b.bookmarks.len() == 1 && b.bookmarks[0].words == "nine"
        })
    })
    .await;
    let mine = add(&mut e[1], "Peace");
    pump(&mut e, |e| elsewhere(&e[0], &mine).is_some()).await;

    // A device linked later hears of both, from both.
    sync(&mut e[3]);
    link(&mut e, 0, 3).await;
    pump(&mut e, |e| e[3].books_elsewhere().len() == 2).await;

    // Off this device, then off all.
    e[1].remove_book(&mine).unwrap();
    pump(&mut e, |e| {
        elsewhere(&e[0], &mine).is_none() && elsewhere(&e[3], &mine).is_none()
    })
    .await;
    e[1].remove_book_everywhere(&id).unwrap();
    pump(&mut e, |e| {
        e[0].books_here().is_empty() && e[3].books_elsewhere().is_empty()
    })
    .await;

    // Erased here, a book is not erased on the others.
    let kept = add(&mut e[0], "Kept");
    let lost = add(&mut e[1], "Lost");
    pump(&mut e, |e| {
        elsewhere(&e[1], &kept).is_some() && elsewhere(&e[0], &lost).is_some()
    })
    .await;
    e[1].erase_books().unwrap();
    pump(&mut e, |e| elsewhere(&e[0], &lost).is_none()).await;
    assert_eq!(e[0].books_here().len(), 1);
    assert!(!e[1].books_sync() && e[1].books_elsewhere().is_empty());

    // Bob syncs his own, and never heard of ours.
    assert!(e[2].books().unwrap().is_empty() && e[2].books_elsewhere().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A book of 60 chapters, about 7 MiB: more than the window of parts.
fn add_big(e: &mut Engine) -> BookId {
    let words = "some words that make a paragraph of a book, and more ".repeat(20);
    let line = format!("<p>{words}</p>");
    let chapters: String = (0..60)
        .map(|n| {
            let body = line.repeat(115);
            format!("<section><title><p>Part {n}</p></title>{body}</section>")
        })
        .collect();
    let text = format!("<?xml version=\"1.0\"?><FictionBook><body>{chapters}</body></FictionBook>");
    let parsed = books::read(text.as_bytes(), &AtomicBool::new(false)).unwrap();
    let written = e.begin_book().unwrap().finish(&parsed.book).unwrap();
    e.add_book(written).unwrap()
}

/// A way to the relay at `url` that can be cut: its address and the switch.
async fn cuttable(url: &str) -> (String, Arc<AtomicBool>) {
    let relay = url.trim_start_matches("ws://").trim_end_matches('/');
    let relay = relay.to_string();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let way = format!("ws://{}/", listener.local_addr().unwrap());
    let up = Arc::new(AtomicBool::new(true));
    let on = up.clone();
    tokio::spawn(async move {
        while let Ok((mut from, _)) = listener.accept().await {
            if on.load(Ordering::Relaxed) {
                let mut to = TcpStream::connect(&relay).await.unwrap();
                tokio::spawn(async move { copy_bidirectional(&mut from, &mut to).await });
            }
        }
    });
    (way, up)
}

/// Read on the way, without a network, and locked: the other device hears of
/// it once this one is on the relay again, not a day later.
#[tokio::test(flavor = "multi_thread")]
async fn what_changed_offline_goes_after_a_restart() {
    let url = start_roomy_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-book-off-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (url, up) = cuttable(&url).await;
    let mut e: Vec<_> = ["phone", "laptop"]
        .map(|name| engine(&dir, name, &url))
        .into();
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    link(&mut e, 0, 1).await;
    e.iter_mut().for_each(|e| sync(e));
    let [id, gone] = ["War", "Peace"].map(|title| add(&mut e[0], title));
    pump(&mut e, |e| e[1].books_elsewhere().len() == 2).await;
    settle(&mut e, 500).await;
    let unlock = || unlock(&dir, "phone");
    drop(e.remove(0));
    up.store(false, Ordering::Relaxed);
    let mut offline = unlock();
    offline.set_place(&id, at(9)).unwrap();
    offline.share_places();
    assert!(offline.switch_bookmark(&id, at(4), "four").unwrap());
    offline.remove_book(&gone).unwrap();
    drop(offline);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    up.store(true, Ordering::Relaxed);
    e.insert(0, unlock());
    pump(&mut e, |e| {
        let all = e[1].books_elsewhere();
        all.len() == 1 && all[0].place == at(9) && all[0].bookmarks.len() == 1
    })
    .await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// ADR-103, stage 2: the book itself comes when asked for, over restarts of
/// both sides, and is the same.
#[tokio::test(flavor = "multi_thread")]
async fn a_book_comes_to_another_device_over_restarts() {
    let url = start_roomy_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-book-get-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut e: Vec<_> = ["phone", "laptop"]
        .map(|name| engine(&dir, name, &url))
        .into();
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    link(&mut e, 0, 1).await;
    e.iter_mut().for_each(|e| sync(e));
    let id = add_big(&mut e[0]);
    e[0].set_place(&id, at(5)).unwrap();
    pump(&mut e, |e| elsewhere(&e[1], &id).is_some()).await;

    e[1].get_book(&id).unwrap();
    let percent = |e: &Engine| e.getting_book().map_or(100, |(_, p)| p);
    pump(&mut e, |e| percent(&e[1]) >= 10).await;
    for (n, name) in [(1, "laptop"), (0, "phone")] {
        e.remove(n);
        let state = dir.join(name);
        let mut x = match Engine::unlock(&state, PASSWORD.as_bytes()).unwrap() {
            Unlocked::Open(x) => x,
            _ => panic!("no state"),
        };
        x.books_on = true;
        x.books().unwrap();
        e.insert(n, x);
        let had = percent(&e[1]);
        assert!(had < 90, "too late for a restart: {had}");
        pump(&mut e, |e| percent(&e[1]) > had + 5).await;
    }
    pump(&mut e, |e| e[1].books_here().len() == 1).await;
    assert!(e[1].getting_book().is_none() && e[1].books_elsewhere().is_empty());
    assert_eq!(e[1].books_here()[0].place, at(5));
    let mut a = e[0].open_book(&id).unwrap();
    let mut b = e[1].open_book(&id).unwrap();
    for n in 0..60 {
        assert_eq!(a.chapter(n).unwrap(), b.chapter(n).unwrap());
    }
    // Now both have it: gone here, it can be had again.
    pump(&mut e, |e| e[0].books_here().len() == 1).await;
    settle(&mut e, 300).await;
    e[1].remove_book(&id).unwrap();
    assert!(elsewhere(&e[1], &id).is_some());
    e[1].get_book(&id).unwrap();
    pump(&mut e, |e| percent(&e[1]) >= 5).await;
    // Removed there meanwhile: nothing more comes.
    e[0].remove_book(&id).unwrap();
    pump(&mut e, |e| e[1].getting_book().is_none()).await;
    assert!(e[1].books_here().is_empty() && e[1].books_elsewhere().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// ADR-104: a book added again takes over from the old copy on every device.
#[tokio::test(flavor = "multi_thread")]
async fn a_replaced_book_is_replaced_on_our_devices() {
    let url = start_roomy_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-book-again-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut e: Vec<_> = ["phone", "laptop"]
        .map(|name| engine(&dir, name, &url))
        .into();
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    link(&mut e, 0, 1).await;
    e.iter_mut().for_each(|e| sync(e));
    let old = add(&mut e[0], "War");
    e[0].set_place(&old, at(9)).unwrap();
    for n in 0..45 {
        assert!(e[0].switch_bookmark(&old, at(n), "here").unwrap());
    }
    pump(&mut e, |e| {
        elsewhere(&e[1], &old).is_some_and(|b| b.bookmarks.len() == 45)
    })
    .await;
    e[1].get_book(&old).unwrap();
    pump(&mut e, |e| e[1].books_here().len() == 1).await;

    // Set on the laptop, and the phone has not heard of it (audit 2026-12-28).
    assert!(e[1].switch_bookmark(&old, at(46), "late").unwrap());
    e[1].set_place(&old, at(12)).unwrap();
    let new = add(&mut e[0], "War");
    assert_eq!(e[0].book_twin(&new), Some(old));
    assert!(e[0].replace_book(&old, &new).unwrap());
    let whole = |b: &BookInfo| b.id == new && b.place == at(12) && b.bookmarks.len() == 46;
    pump(&mut e, |e| {
        e[1].books_here().is_empty()
            && elsewhere(&e[1], &old).is_none()
            && elsewhere(&e[1], &new).is_some_and(whole)
            && e[0].books_here().iter().all(whole)
    })
    .await;
    assert_eq!(e[0].books_here().len(), 1);

    // A laptop with the version before keeps both (amendment 2).
    let laptop = e[0].data.contacts.iter_mut().find(|c| c.own).unwrap();
    let level = std::mem::replace(&mut laptop.understands, 32);
    assert!(level > 32);
    let newest = add(&mut e[0], "War");
    assert!(e[0].replace_book(&new, &newest).unwrap());
    let whole = |b: &BookInfo| b.bookmarks.len() == 46;
    pump(&mut e, |e| elsewhere(&e[1], &newest).is_some_and(whole)).await;
    settle(&mut e, 500).await;
    assert!(elsewhere(&e[1], &new).is_some_and(whole));

    // Updated, it says so and hears which copy took over.
    let phone = e[0].me();
    let phone = e[1].index(&phone).unwrap();
    e[1].data.contacts[phone].told = 0;
    assert!(e[1].persist());
    drop(e.remove(1));
    e.push(unlock(&dir, "laptop"));
    pump(&mut e, |e| elsewhere(&e[1], &new).is_none()).await;
    assert!(elsewhere(&e[1], &newest).is_some_and(whole));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The device that sends a book removes it half-way: another one that has it
/// goes on from there, and the book is whole.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_device_finishes_a_book() {
    let url = start_roomy_relay().await;
    let dir = std::env::temp_dir().join(format!("termchat-book-relay-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut e: Vec<_> = ["phone", "laptop", "tablet"]
        .map(|name| engine(&dir, name, &url))
        .into();
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    link(&mut e, 0, 1).await;
    link(&mut e, 0, 2).await;
    e.iter_mut().for_each(|e| sync(e));
    let id = add_big(&mut e[0]);
    pump(&mut e, |e| elsewhere(&e[1], &id).is_some()).await;
    e[1].get_book(&id).unwrap();
    pump(&mut e, |e| e[1].books_here().len() == 1).await;
    settle(&mut e, 500).await;

    // The laptop was heard last, so it is asked.
    e[2].get_book(&id).unwrap();
    let percent = |e: &Engine| e.getting_book().map_or(100, |(_, p)| p);
    pump(&mut e, |e| percent(&e[2]) >= 10).await;
    e[1].remove_book(&id).unwrap();
    assert!(percent(&e[2]) < 90, "too late");
    pump(&mut e, |e| e[2].books_here().len() == 1).await;
    let mut a = e[0].open_book(&id).unwrap();
    let mut b = e[2].open_book(&id).unwrap();
    for n in 0..60 {
        assert_eq!(a.chapter(n).unwrap(), b.chapter(n).unwrap());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Audit 2026-12-28: what changed here goes to the others, though the book was
/// then removed from this device, and though the relay out of reach is theirs.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_is_not_lost_with_the_book_or_their_relay() {
    let dir = std::env::temp_dir().join(format!("termchat-book-theirs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let home = start_roomy_relay().await;
    let (theirs, up) = cuttable(&start_roomy_relay().await).await;
    let mut e = vec![
        engine(&dir, "phone", &home),
        engine(&dir, "laptop", &theirs),
    ];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    link(&mut e, 0, 1).await;
    e.iter_mut().for_each(|e| sync(e));
    let id = add(&mut e[0], "War");
    pump(&mut e, |e| elsewhere(&e[1], &id).is_some()).await;
    e[1].get_book(&id).unwrap();
    pump(&mut e, |e| e[0].books_here()[0].is_elsewhere()).await;
    settle(&mut e, 500).await;

    for (n, removed) in [(9, false), (15, true)] {
        // Only the relay the laptop reads from is away.
        drop(e.pop());
        drop(e.pop());
        up.store(false, Ordering::Relaxed);
        let mut alone = vec![unlock(&dir, "phone")];
        settle(&mut alone, 1500).await;
        alone[0].set_place(&id, at(n)).unwrap();
        assert!(alone[0].switch_bookmark(&id, at(n), "here").unwrap());
        if removed {
            alone[0].remove_book(&id).unwrap();
        } else {
            alone[0].share_places();
        }
        drop(alone);
        up.store(true, Ordering::Relaxed);
        e = vec![unlock(&dir, "phone"), unlock(&dir, "laptop")];
        pump(&mut e, |e| {
            let b = &e[1].books_here()[0];
            b.place == at(n) && b.bookmarks.iter().any(|m| m.place == at(n))
        })
        .await;
        settle(&mut e, 500).await;
    }
    pump(&mut e, |e| !e[1].books_here()[0].is_elsewhere()).await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// Audit 2026-12-28: the switch, too, may be moved without a network, and a
/// device that was removed offers nothing.
#[tokio::test(flavor = "multi_thread")]
async fn the_switch_moved_offline_is_heard_after_a_restart() {
    let dir = std::env::temp_dir().join(format!("termchat-book-switch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (url, up) = cuttable(&start_roomy_relay().await).await;
    let mut e = vec![engine(&dir, "phone", &url), engine(&dir, "laptop", &url)];
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    link(&mut e, 0, 1).await;
    e.iter_mut().for_each(|e| e.books_on = true);
    let id = add(&mut e[0], "War");
    settle(&mut e, 500).await;
    let offline = |e: &mut Vec<Box<Engine>>, change: &dyn Fn(&mut Engine)| {
        e.clear();
        up.store(false, Ordering::Relaxed);
        for name in ["phone", "laptop"] {
            let mut x = unlock(&dir, name);
            if name == "phone" || !x.books_sync() {
                change(&mut x);
            }
            x.tick();
        }
        up.store(true, Ordering::Relaxed);
        e.extend(["phone", "laptop"].map(|name| unlock(&dir, name)));
    };

    offline(&mut e, &|x| x.set_books_sync(true).unwrap());
    pump(&mut e, |e| elsewhere(&e[1], &id).is_some()).await;
    // Off with the whole section: it is told all the same.
    offline(&mut e, &|x| x.books_off(false).unwrap());
    e[0].books_on = false;
    pump(&mut e, |e| e[1].books_elsewhere().is_empty()).await;

    e[0].books_on = true;
    sync(&mut e[0]);
    pump(&mut e, |e| elsewhere(&e[1], &id).is_some()).await;
    let laptop = e[1].me();
    e[0].remove_device(&laptop).unwrap();
    pump(&mut e, |e| e[1].removed() && !e[1].books_sync()).await;
    assert!(!e[1].has_linked_device() && e[1].books_elsewhere().is_empty());
    assert!(e[1].get_book(&id).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

/// ADR-104: three devices mark the same words, apart and at once; a mark
/// taken away stays away; an old version hears nothing until it is updated.
#[tokio::test(flavor = "multi_thread")]
async fn highlights_end_the_same_on_three_devices() {
    let dir = std::env::temp_dir().join(format!("termchat-book-notes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (url, up) = cuttable(&start_roomy_relay().await).await;
    let names = ["phone", "laptop", "tablet"];
    let mut e: Vec<_> = names.iter().map(|n| engine(&dir, n, &url)).collect();
    pump(&mut e, |e| e.iter().all(|x| x.data.invite_queue.is_some())).await;
    link(&mut e, 0, 1).await;
    link(&mut e, 0, 2).await;
    e.iter_mut().for_each(|e| sync(e));
    let id = add(&mut e[0], "War");
    pump(&mut e, |e| (1..3).all(|n| elsewhere(&e[n], &id).is_some())).await;
    for n in [1, 2] {
        e[n].get_book(&id).unwrap();
        pump(&mut e, |e| e[n].books_here().len() == 1).await;
    }
    settle(&mut e, 500).await;
    let mark = |from: u32, colour, note: &str| {
        let spot = |into| termchat_engine::pages::Spot { paragraph: 1, into };
        termchat_engine::engine::Highlight::new(0, spot(from), spot(from + 3), colour, note)
    };
    let all = |e: &Engine| -> Vec<_> {
        let all = e.books_here()[0].highlights();
        all.map(|h| (h.from.into, h.colour, h.note.clone()))
            .collect()
    };
    e[0].set_highlight(&id, mark(0, 0, "seen by all")).unwrap();
    pump(&mut e, |e| (1..3).all(|n| all(&e[n]).len() == 1)).await;

    // Cut off, each does its own with the same words.
    e.clear();
    up.store(false, Ordering::Relaxed);
    for (n, name) in names.iter().enumerate() {
        let mut x = unlock(&dir, name);
        match n {
            0 => x.set_highlight(&id, mark(0, 1, "phone")).unwrap(),
            1 => x.set_highlight(&id, mark(0, 2, "laptop")).unwrap(),
            _ => {
                x.remove_highlight(&id, &mark(0, 0, "")).unwrap();
                x.set_highlight(&id, mark(1, 3, "tablet")).unwrap();
            }
        }
        x.tick();
    }
    up.store(true, Ordering::Relaxed);
    e.extend(names.map(|name| unlock(&dir, name)));
    // The tablet spoke last of those words: they are marked no more.
    let last = vec![(1, 3, "tablet".to_string())];
    pump(&mut e, |e| e.iter().all(|x| all(x) == last)).await;
    settle(&mut e, 500).await;
    assert!(e.iter().all(|x| all(x) == last));

    // The laptop as an old version: the tablet alone hears of the new one.
    let laptop = e[1].me();
    let at = e[0].index(&laptop).unwrap();
    let level = std::mem::replace(&mut e[0].data.contacts[at].understands, 32);
    e[0].set_highlight(&id, mark(5, 0, "")).unwrap();
    pump(&mut e, |e| all(&e[2]).len() == 2).await;
    settle(&mut e, 500).await;
    assert_eq!(all(&e[1]), last);
    // Updated, it says so, and hears of the mark at once.
    assert!(level > 32);
    let phone = e[0].me();
    let phone = e[1].index(&phone).unwrap();
    e[1].data.contacts[phone].told = 0;
    let place = Place {
        chapter: 0,
        paragraph: 1,
    };
    e[1].set_place(&id, place).unwrap();
    pump(&mut e, |e| e[0].books_here()[0].place == place).await;
    drop(e.remove(1));
    e.insert(1, unlock(&dir, "laptop"));
    pump(&mut e, |e| all(&e[1]).len() == 2).await;
    let _ = std::fs::remove_dir_all(&dir);
}
