//! ADR-103, through a real relay: the list of books, places and bookmarks
//! follow on our own devices, and only there.

use std::sync::atomic::AtomicBool;

use crate::common::{befriend, engine, pump, settle, start_roomy_relay};
use crate::restore::link;
use termchat_engine::Engine;
use termchat_engine::books;
use termchat_engine::engine::{BookId, BookInfo, Place};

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
    assert!(!e[1].books_sync().unwrap() && e[1].books_elsewhere().is_empty());

    // Bob syncs his own, and never heard of ours.
    assert!(e[2].books().unwrap().is_empty() && e[2].books_elsewhere().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}
