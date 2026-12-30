//! Daemon mode (ADR-029): `termchat daemon` keeps one identity open and
//! answers the scriptable commands over a Unix socket in the state folder.
//! One JSON object per line each way; only the daemon's own user gets in.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use termchat_core::proto::GroupId;
use termchat_engine::Engine;
use termchat_engine::data::{self, Status};
use termchat_engine::engine::{Fetched, Happened};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, oneshot};
use zeroize::Zeroizing;

use super::{
    Args, Fail, Mark, Saved, can_write, contact_rows, fail, group, has_read, last_mark,
    print_record, record, status_of,
};

mod approval;
mod groups;
pub(super) mod paging;
mod watch;

pub const SOCKET: &str = "daemon.sock";
/// A 1 MB document in base64, with room for the rest of the line.
const MAX_LINE: u64 = 2 << 20;
const MAX_CONNECTIONS: usize = 16;

/// A request and where its answer lines go.
enum Job {
    /// With the count of answers sent and not yet written to the socket.
    Command(Value, mpsc::UnboundedSender<String>, Arc<AtomicUsize>),
    GroupReader(Value, mpsc::Sender<String>, oneshot::Sender<String>),
}

/// Whether `request` writes to a contact whose waiting messages are not read
/// yet, as right after a start or a reconnect: one of them may be a new
/// session, and the old one encrypts for nobody.
fn too_early(e: &Engine, request: &Value) -> bool {
    let cmd = request["cmd"].as_str().unwrap_or_default();
    if !["send", "send_file", "ask", "ask-secret", "page"].contains(&cmd) {
        return false;
    }
    let unread = |i: usize| !e.caught_up(i);
    if request["notes"] == true {
        return e.notes_reach_a_device().is_some_and(unread);
    }
    let to = &request["to"];
    let names = to
        .as_array()
        .map_or(std::slice::from_ref(to), Vec::as_slice);
    let mut names = names.iter().filter_map(Value::as_str);
    names.any(|name| e.find(name).is_ok_and(unread))
}

/// How long `request` may wait for that. A question or a page goes then all
/// the same: nobody answering it does not pass unseen.
fn early_wait(request: &Value) -> Duration {
    if request["cmd"] != "send" && request["cmd"] != "send_file" {
        return Duration::from_secs(10);
    }
    // The clock's range is checked when it is handled.
    Duration::from_secs(request["timeout"].as_u64().unwrap_or(60).min(3600))
}

/// Something waiting on the relay: a sent message, or a request out.
enum Waiting {
    Sent {
        i: usize,
        m: Mark,
    },
    GroupSent {
        group: GroupId,
        id: u64,
    },
    Added {
        i: usize,
    },
    /// ADR-106: our sign of life.
    Sign,
}

struct Pending {
    what: Waiting,
    until: Instant,
    reply: mpsc::UnboundedSender<String>,
}

/// A `recv` that waits or follows.
struct Reader {
    from: Option<usize>,
    files: bool,
    follow: bool,
    until: Option<Instant>,
    got: usize,
    /// It stopped reading: too much waits for its socket, and it goes.
    stalled: bool,
    reply: mpsc::UnboundedSender<String>,
    /// Records sent and not yet written to its socket; or, with `handed`,
    /// not yet confirmed by the client.
    backlog: Arc<AtomicUsize>,
    /// What it has not confirmed, oldest first; `None` in it: another reader
    /// got that one too. Not kept for a client that does not confirm.
    handed: Option<VecDeque<Option<Row>>>,
    /// It got its last answer, and may still confirm.
    ended: bool,
}

type Row = (usize, data::Msg, Fetched);

impl Reader {
    /// Lets go of what the client printed.
    fn confirmed(&mut self) {
        let left = self.backlog.load(Ordering::Relaxed);
        if let Some(rows) = &mut self.handed {
            rows.drain(..rows.len().saturating_sub(left));
        }
    }

    /// It goes: what it did not print is for the next one.
    fn give_back(&mut self, e: &mut Engine) {
        self.confirmed();
        let rows: Vec<Row> = self
            .handed
            .iter_mut()
            .flatten()
            .filter_map(Option::take)
            .collect();
        if !rows.is_empty() {
            e.untake(&rows);
        }
    }
}

/// An answer's `ok` key: the last answer to a request has one. Other
/// fields are skipped, not copied.
#[derive(serde::Deserialize)]
struct Last {
    ok: Option<serde::de::IgnoredAny>,
}

fn ok(more: Value) -> String {
    let mut v = json!({ "ok": true });
    if let (Some(v), Some(more)) = (v.as_object_mut(), more.as_object()) {
        v.extend(more.clone());
    }
    v.to_string()
}

fn err(Fail(code, why): Fail) -> String {
    json!({ "ok": false, "code": code, "error": why }).to_string()
}

const MAIN_KEEPS: &str = "your main device keeps the message of \"If I go silent\": a daemon may do that only on a linked device. Set it up there, or turn it off here";

pub(super) async fn serve(e: &mut Engine, home: &Path, allow_sign: bool) -> Result<(), Fail> {
    // ADR-106, question 2: its password file would open the main identity.
    if e.is_primary() && e.silence_plan().is_some() {
        return fail(1, MAIN_KEEPS);
    }
    let path = home.join(SOCKET);
    // We hold the state lock, so a socket here is a crashed daemon's.
    let _ = std::fs::remove_file(&path);
    // Made under another name and renamed once it is 0600, so the socket
    // never shows at its path with looser rights.
    let fresh = home.join(format!("{SOCKET}.new"));
    let _ = std::fs::remove_file(&fresh);
    let listener =
        UnixListener::bind(&fresh).map_err(|why| Fail(1, format!("cannot listen: {why}")))?;
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fresh, std::fs::Permissions::from_mode(0o600))
            .and_then(|()| std::fs::rename(&fresh, &path))
            .map_err(|why| Fail(1, format!("cannot protect the socket: {why}")))?;
    }
    use tokio::signal::unix::{SignalKind, signal};
    let signals = |k| signal(k).map_err(|why| Fail(1, format!("signals: {why}")));
    let (mut term, mut int) = (
        signals(SignalKind::terminate())?,
        signals(SignalKind::interrupt())?,
    );
    let me = rustix::process::geteuid().as_raw();
    let (tx, mut rx) = mpsc::channel::<Job>(64);
    let open = Arc::new(AtomicUsize::new(0));
    let (mut pending, mut readers) = (Vec::new(), Vec::new());
    let mut group_readers = Vec::new();
    let mut watches = Vec::new();
    let (mut approvals, mut ended) = (Vec::new(), Vec::new());
    let mut pages = Vec::new();
    let mut early: Vec<(Job, Instant)> = Vec::new();
    eprintln!("termchat: daemon ready on {}", path.display());
    loop {
        let (mut answer, mut stray) = (None, None);
        let mut ack = None;
        let mut jobs = Vec::new();
        tokio::select! {
            Ok((stream, _)) = listener.accept() => {
                // Only our own user; anyone else is closed without a word.
                let ours = stream.peer_cred().is_ok_and(|c| c.uid() == me);
                if ours && open.fetch_add(1, Ordering::SeqCst) < MAX_CONNECTIONS {
                    let (tx, open) = (tx.clone(), open.clone());
                    tokio::spawn(async move {
                        connection(stream, tx).await;
                        open.fetch_sub(1, Ordering::SeqCst);
                    });
                } else if ours {
                    open.fetch_sub(1, Ordering::SeqCst);
                }
            }
            Some(job) = rx.recv() => match &job {
                Job::Command(request, ..) if too_early(e, request) => {
                    let until = Instant::now() + early_wait(request);
                    early.push((job, until));
                }
                _ => jobs.push(job),
            },
            Some(ev) = e.events.recv() => {
                e.on_relay_observing_direct_text(ev, &mut |key, text| {
                    answer = approval::matching_reply(&approvals, key, text);
                    if answer.is_none() {
                        stray = approval::stray_secret(key, text);
                    }
                    ack = ack.take().or_else(|| paging::matching_ack(&pages, key, text));
                });
            }
            () = tokio::time::sleep(Duration::from_millis(200)) => {}
            _ = term.recv() => break,
            _ = int.recv() => break,
        }
        let now = Instant::now();
        early.retain(|(job, _)| !matches!(job, Job::Command(_, reply, _) if reply.is_closed()));
        let ready = early.extract_if(.., |(job, until)| match job {
            Job::Command(request, ..) => now >= *until || !too_early(e, request),
            Job::GroupReader(..) => true,
        });
        jobs.extend(ready.map(|(job, _)| job));
        for job in jobs {
            match job {
                Job::GroupReader(request, records, done) => {
                    groups::register(e, request, records, done, &mut group_readers);
                }
                Job::Command(request, reply, _) if watch::is_request(&request) => {
                    watch::register(e, &request, reply, &mut watches);
                }
                Job::Command(request, reply, _)
                    if request["cmd"] == "ask" || request["cmd"] == "ask-secret" =>
                {
                    approval::register(e, &request, reply, &mut approvals, &mut ended);
                }
                Job::Command(request, reply, _) if paging::is_request(&request) => {
                    paging::register(e, &request, reply, &mut pages);
                }
                Job::Command(request, reply, backlog) => {
                    handle(
                        e,
                        request,
                        reply,
                        backlog,
                        allow_sign,
                        &mut pending,
                        &mut readers,
                    );
                }
            }
        }
        approval::progress(e, &mut approvals, &mut ended, answer);
        approval::tell_unused(e, &mut ended, stray);
        paging::progress(e, &mut pages, ack);
        e.tick();
        watch::progress(e, &mut watches);
        super::say_warning(e);
        // The duress password: nothing is left to serve.
        if e.happened.iter().any(|h| matches!(h, Happened::Wiped(_))) {
            // Its answer still has to be written.
            tokio::time::sleep(Duration::from_millis(200)).await;
            break;
        }
        e.happened.clear();
        progress(e, &mut pending, &mut readers);
        groups::progress(e, &mut group_readers);
    }
    drop(approvals);
    drop(pages);
    drop(group_readers);
    readers.iter_mut().for_each(|r: &mut Reader| r.give_back(e));
    // No new commands; what they sent must still reach the relay, as at the
    // end of a one-shot command. systemd waits 90 s before it kills.
    let _ = std::fs::remove_file(&path);
    let until = Instant::now() + STOP_WAIT;
    // The caller says so if this ran out.
    super::pump(e, until, Engine::all_answered).await;
    e.persist();
    Ok(())
}

/// The longest a stop waits for the relay to take what was sent.
const STOP_WAIT: Duration = Duration::from_secs(5);

/// One client: its request lines in, the answers out, until it closes.
async fn connection(stream: UnixStream, jobs: mpsc::Sender<Job>) {
    let (read, mut write) = stream.into_split();
    let mut read = BufReader::new(read);
    loop {
        // A password may be in it (`alive`).
        let mut line = Zeroizing::new(String::new());
        let n = (&mut read).take(MAX_LINE + 1).read_line(&mut line).await;
        match n {
            Ok(0) | Err(_) => return,
            Ok(_) if line.len() as u64 > MAX_LINE => {
                let _ = write
                    .write_all(format!("{}\n", err(Fail(2, "request too long".into()))).as_bytes())
                    .await;
                return;
            }
            Ok(_) => {}
        }
        let request = serde_json::from_str(&line).unwrap_or(Value::Null);
        if request["cmd"] == "group_recv" {
            let (records, mut answers) = mpsc::channel(groups::BUFFER);
            let (done, result) = oneshot::channel();
            if jobs
                .send(Job::GroupReader(request, records, done))
                .await
                .is_err()
            {
                return;
            }
            tokio::select! {
                _ = read.fill_buf() => {}
                _ = async {
                    while let Some(record) = answers.recv().await {
                        write.write_all(format!("{record}\n").as_bytes()).await?;
                    }
                    if let Ok(result) = result.await {
                        write.write_all(format!("{result}\n").as_bytes()).await?;
                    }
                    std::io::Result::Ok(())
                } => {}
            }
            return;
        }
        let (reply, mut answers) = mpsc::unbounded_channel();
        let backlog = Arc::new(AtomicUsize::new(0));
        // One line back for each record printed: only then is it taken.
        let confirms = request["cmd"] == "recv" && request["confirms"] == true;
        let dedicated = watch::is_request(&request)
            || request["cmd"] == "ask"
            || request["cmd"] == "ask-secret"
            || request["cmd"] == "page";
        if jobs
            .send(Job::Command(request, reply, Arc::clone(&backlog)))
            .await
            .is_err()
        {
            return;
        }
        // Until the last answer, or the client goes away. A client that
        // writes again meanwhile is left alone: its bytes wait for us.
        let mut watch = true;
        if confirms {
            let taken = async {
                let mut lines = (&mut read).lines();
                while let Ok(Some(_)) = lines.next_line().await {
                    let _ = backlog
                        .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1));
                }
            };
            tokio::select! {
                () = taken => {}
                () = async {
                    while let Some(answer) = answers.recv().await {
                        if write.write_all(format!("{answer}\n").as_bytes()).await.is_err() {
                            break;
                        }
                    }
                } => {}
            }
            return;
        }
        loop {
            tokio::select! {
                answer = answers.recv() => {
                    let Some(answer) = answer else { return };
                    // Audit 2026-12-14 #8: an ask-secret answer holds the
                    // secret; wiped once sent, and never copied on the way.
                    let answer = Zeroizing::new(answer);
                    let last = serde_json::from_str::<Last>(&answer).is_ok_and(|l| l.ok.is_some());
                    if write.write_all(answer.as_bytes()).await.is_err()
                        || write.write_all(b"\n").await.is_err()
                    {
                        return;
                    }
                    let _ = backlog.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1));
                    if last {
                        break;
                    }
                }
                more = read.fill_buf(), if watch => match more {
                    Ok([]) | Err(_) => return,
                    Ok(_) if dedicated => return,
                    Ok(_) => watch = false,
                },
            }
        }
    }
}

fn handle(
    e: &mut Engine,
    mut request: Value,
    reply: mpsc::UnboundedSender<String>,
    backlog: Arc<AtomicUsize>,
    allow_sign: bool,
    pending: &mut Vec<Pending>,
    readers: &mut Vec<Reader>,
) {
    let s = |k: &str| request[k].as_str().map(str::to_string);
    // Audit 2026-12-14 #2: a deadline past the clock's range is refused,
    // not added into a panic.
    let until = match super::group::deadline(request["timeout"].as_u64().unwrap_or(60)) {
        Ok(until) => until,
        Err(f) => {
            let _ = reply.send(err(f));
            return;
        }
    };
    // ADR-049: Notes instead of a contact, for `send`.
    let notes = request["notes"] == true;
    let find = |e: &Engine, q: Option<String>| -> Result<usize, Fail> {
        if notes {
            return e
                .notes_reach_a_device()
                .ok_or_else(|| Fail(5, "no device of yours takes notes".into()));
        }
        let q = q.ok_or_else(|| Fail(2, "no contact given".into()))?;
        e.find(&q).map_err(|why| Fail(3, why))
    };
    let answer = match request["cmd"].as_str().unwrap_or_default() {
        "sign" | "signature_contact" => super::signatures::answer(e, &request, allow_sign).map(ok),
        "groups" | "group_send" | "group_check" => {
            let result = groups::command(e, request, &reply, pending);
            if let Some(answer) = result {
                let _ = reply.send(answer.unwrap_or_else(err));
            }
            return;
        }
        // ADR-035: `run` checks its recipient before its command starts.
        "check" => find(e, s("to"))
            .and_then(|i| can_write(e, i))
            .map(|_| ok(json!({}))),
        "unread" => Ok(ok(json!({ "unread": e.unread() }))),
        // ADR-106: with the password, which a script has not.
        "alive" => {
            let password = match request["password"].take() {
                Value::String(p) => Zeroizing::new(p),
                _ => Zeroizing::default(),
            };
            match e.alive(password.as_bytes()) {
                Ok(true) if e.silence().is_none() => Ok(ok(json!({ "on": false }))),
                Ok(true) if !e.persist() => Err(Fail(1, "could not save the sign of life".into())),
                Ok(true) => {
                    let what = Waiting::Sign;
                    pending.push(Pending { what, until, reply });
                    return;
                }
                // As at a start: say no more than a wrong password would.
                Ok(false) => Err(Fail(1, "wrong password".into())),
                Err(why) => Err(Fail(1, why)),
            }
        }
        "contacts" => {
            // ADR-039: `hook` routes only to verified contacts.
            let rows: Vec<Value> = contact_rows(e)
                .map(|([name, fingerprint, state], verified)| {
                    json!({ "name": name, "fingerprint": fingerprint, "state": state, "verified": verified })
                })
                .collect();
            Ok(ok(json!({ "contacts": rows })))
        }
        "invite" => match e.data.invite_queue.is_some() && e.data.fallback_published {
            true => e
                .invite()
                .map(|i| ok(json!({ "invite": i })))
                .map_err(|w| Fail(4, w)),
            false => Err(Fail(
                4,
                "the invite queue is not ready yet: try again shortly".into(),
            )),
        },
        "add" => match e.add(&s("invite").unwrap_or_default(), false) {
            Ok(i) => {
                pending.push(Pending {
                    what: Waiting::Added { i },
                    until,
                    reply,
                });
                return;
            }
            Err(why) => Err(Fail(1, why)),
        },
        cmd @ ("send" | "send_file") => {
            let started = find(e, s("to"))
                .and_then(|i| can_write(e, i))
                .and_then(|i| has_read(e, i).map(|()| i))
                .and_then(|i| {
                    let sent = match cmd {
                        "send" => {
                            let text = Zeroizing::new(s("text").unwrap_or_default());
                            if text.trim().is_empty() {
                                return Err(Fail(2, "nothing to send".into()));
                            }
                            match request["expires"].as_u64() {
                                None => e.send(i, &text),
                                Some(s) => e.send_expiring(i, &text, super::expires(s)?),
                            }
                        }
                        _ => {
                            let data = s("data").unwrap_or_default();
                            let bytes = base64::Engine::decode(
                                &base64::engine::general_purpose::STANDARD,
                                data,
                            )
                            .map_err(|_| Fail(2, "the file data is not base64".into()))?;
                            super::fits(&bytes)?;
                            e.send_file(i, &s("name").unwrap_or_default(), bytes)
                        }
                    };
                    sent.map_err(|why| Fail(5, why))?;
                    Ok(i)
                });
            match started {
                Ok(i) => {
                    let m = last_mark(e, i);
                    pending.push(Pending {
                        what: Waiting::Sent { i, m },
                        until,
                        reply,
                    });
                    return;
                }
                Err(f) => Err(f),
            }
        }
        "recv" => {
            let from = match s("from") {
                Some(q) => match find(e, Some(q)) {
                    Ok(i) => Some(i),
                    Err(f) => {
                        let _ = reply.send(err(f));
                        return;
                    }
                },
                None => None,
            };
            // Past the clock's range: no end, as without --wait.
            let until = request["wait"]
                .as_u64()
                .and_then(|w| Instant::now().checked_add(Duration::from_secs(w)));
            e.offer_kept();
            readers.push(Reader {
                from,
                files: request["files"].as_bool().unwrap_or(false),
                follow: request["follow"].as_bool().unwrap_or(false),
                until,
                got: 0,
                stalled: false,
                reply,
                backlog,
                handed: (request["confirms"] == true).then(VecDeque::new),
                ended: false,
            });
            return;
        }
        // Audit 2026-11-25, finding 5: a document goes once `recv` wrote it.
        "forget_file" => find(e, s("from")).map(|i| {
            let id = request["id"].as_u64().and_then(|n| u32::try_from(n).ok());
            if let Some(m) = id.and_then(|id| e.file_row(i, id)) {
                e.discard_file(i, m);
            }
            ok(json!({}))
        }),
        // Not written: offered to the next `recv` again, not to this one.
        "keep_file" => find(e, s("from")).map(|i| {
            let id = request["id"].as_u64().and_then(|n| u32::try_from(n).ok());
            if let Some(id) = id {
                e.keep_file(i, id);
            }
            ok(json!({}))
        }),
        _ => Err(Fail(2, "unknown request".into())),
    };
    let _ = reply.send(answer.unwrap_or_else(err));
}

/// Answers what has come to an end: sends on the relay, new messages.
fn progress(e: &mut Engine, pending: &mut Vec<Pending>, readers: &mut Vec<Reader>) {
    let now = Instant::now();
    pending.retain(|p| {
        let done = match p.what {
            Waiting::GroupSent { group, id } => group::send_result(e, &group, id, p.until)
                .map(|result| result.map(|()| ok(json!({})))),
            Waiting::Sent { i, m } => match status_of(e, i, m) {
                Some(Status::Sent) => Some(Ok(ok(json!({})))),
                Some(Status::Failed(why)) => Some(Err(Fail(5, why))),
                // Audit 2026-11-25, finding 6: gone (it expired) is not sent.
                None => Some(Err(Fail(
                    4,
                    "it disappeared before the relay took it".into(),
                ))),
                _ => None,
            },
            Waiting::Added { i } => {
                let c = &e.data.contacts[i];
                (!c.request_pending && !c.offer_pending && c.mine.is_some())
                    .then(|| Ok(ok(json!({ "name": e.name(c) }))))
            }
            Waiting::Sign => e.sign_given().then(|| Ok(ok(json!({ "on": true })))),
        };
        let done = done.or_else(|| {
            (now >= p.until).then(|| {
                Err(Fail(
                    4,
                    "the relay did not take it in time; it goes later".into(),
                ))
            })
        });
        match done {
            Some(answer) => {
                let _ = p.reply.send(answer.unwrap_or_else(err));
                false
            }
            None => !p.reply.is_closed(),
        }
    });
    readers.retain_mut(|r| {
        r.confirmed();
        let done = r.ended && r.handed.as_ref().is_none_or(VecDeque::is_empty);
        let stays = !r.reply.is_closed() && !done;
        if !stays {
            r.give_back(e);
        }
        stays
    });
    if readers.iter().all(|r| r.ended) {
        return;
    }
    // Everyone gets each new message: take once for all, by contact.
    let mut fresh = Vec::new();
    let live = || readers.iter().filter(|r| !r.ended);
    if live().any(|r| r.from.is_none()) {
        fresh = e.take_new(None);
    } else {
        let mut seen = Vec::new();
        for r in live() {
            if !seen.contains(&r.from) {
                seen.push(r.from);
                fresh.extend(e.take_new(r.from));
            }
        }
    }
    for (i, m, what) in fresh {
        let wanted = |r: &Reader| !r.ended && r.from.is_none_or(|f| f == i);
        let only = readers.iter().filter(|r| wanted(r)).count() == 1;
        let files = readers.iter().any(|r| wanted(r) && r.files);
        let line = record(e, i, &m, what, files);
        let mut bare = line.clone();
        if let Some(f) = bare.get_mut("_file") {
            f["data"] = Value::Null;
        }
        for r in readers.iter_mut().filter(|r| wanted(r) && !r.stalled) {
            let v = if r.files { &line } else { &bare };
            let before = r.got;
            hand(r, v.to_string());
            if let Some(rows) = &mut r.handed
                && r.got > before
            {
                rows.push_back(only.then(|| (i, m.clone(), what)));
            }
        }
    }
    readers.retain_mut(|r| {
        if r.stalled {
            r.give_back(e);
        }
        !r.stalled
    });
    readers.retain_mut(|r| {
        let waiting = r.until.is_some_and(|u| r.got == 0 && now < u);
        if r.follow || waiting || r.ended {
            return true;
        }
        let _ = r.reply.send(ok(json!({})));
        r.ended = true;
        r.handed.as_ref().is_some_and(|rows| !rows.is_empty())
    });
}

/// Records a reader may leave unread before it goes: far more than a queue
/// holds at once, so a burst after a night offline still gets through.
const MAX_BACKLOG: usize = 10_000;

/// One record to reader `r`. A reader that stopped reading is told why and
/// let go, as a group reader is: daemon memory stays bounded.
fn hand(r: &mut Reader, record: String) {
    if r.backlog.load(Ordering::Relaxed) >= MAX_BACKLOG {
        let _ = r.reply.send(err(Fail(1, "recv reader is too slow".into())));
        r.stalled = true;
        return;
    }
    r.backlog.fetch_add(1, Ordering::Relaxed);
    let _ = r.reply.send(record);
    r.got += 1;
}

/// What an `ask` answer line means (ADR-049 reads it as `termchat ask` does).
pub(super) fn approval_result(line: &str) -> Result<(), Fail> {
    approval::result(line)
}

/// One request to the daemon of this identity; its first answer line.
pub(super) async fn call(home: &Path, request: &Value) -> Result<String, String> {
    const NONE: &str = "termchat daemon is not running for this identity";
    let stream = UnixStream::connect(home.join(SOCKET))
        .await
        .map_err(|_| NONE)?;
    exchange(stream, request).await
}

/// `termchat alive` through a running daemon; `None`: there is none. The
/// password is asked for only once the daemon proved to be ours.
pub(super) async fn alive(
    home: &Path,
    timeout: Option<u64>,
    password: impl FnOnce() -> Result<Zeroizing<String>, Fail>,
) -> Option<Result<(), Fail>> {
    let stream = UnixStream::connect(home.join(SOCKET)).await.ok()?;
    if !mine(&stream) {
        return Some(fail(1, NOT_MINE));
    }
    let answer = async {
        let password = password()?;
        let quoted = serde_json::to_string(&*password).map(Zeroizing::new);
        let quoted = quoted.map_err(|_| Fail(1, "unreadable password".into()))?;
        let timeout = timeout.unwrap_or(60);
        let line = Zeroizing::new(format!(
            r#"{{"cmd":"alive","timeout":{timeout},"password":{}}}"#,
            *quoted
        ));
        let answer = exchange_line(stream, &line)
            .await
            .map_err(|why| Fail(1, why))?;
        confirmed(&answer)?;
        let v: Value = serde_json::from_str(&answer).unwrap_or_default();
        println!(
            "{}",
            match v["on"] == true {
                true => super::ALIVE,
                false => super::ALIVE_OFF,
            }
        );
        Ok(())
    };
    Some(answer.await)
}

/// The socket's daemon runs as our user. A socket of another user never
/// gets a request: it could read our text or answer with forged rows.
pub(super) fn mine(stream: &UnixStream) -> bool {
    stream
        .peer_cred()
        .is_ok_and(|cred| cred.uid() == rustix::process::geteuid().as_raw())
}

pub(super) const NOT_MINE: &str = "the daemon socket belongs to another user";

pub(super) async fn exchange(stream: UnixStream, request: &Value) -> Result<String, String> {
    exchange_line(stream, &request.to_string()).await
}

async fn exchange_line(stream: UnixStream, request: &str) -> Result<String, String> {
    if !mine(&stream) {
        return Err(NOT_MINE.into());
    }
    let (read, mut write) = stream.into_split();
    let gone = |_| "the termchat daemon closed the connection".to_string();
    write.write_all(request.as_bytes()).await.map_err(gone)?;
    write.write_all(b"\n").await.map_err(gone)?;
    let mut line = String::new();
    BufReader::new(read)
        .take(64 << 10)
        .read_line(&mut line)
        .await
        .map_err(gone)?;
    if !line.ends_with('\n') {
        return Err("the termchat daemon closed the connection".into());
    }
    Ok(line)
}

/// The command side: through a running daemon, if one answers for this
/// state folder. `None`: there is none, so the command runs by itself.
pub(super) async fn ask(a: &Args, home: &Path) -> Option<Result<(), Fail>> {
    let stream = UnixStream::connect(home.join(SOCKET)).await.ok()?;
    // Audit 2026-12-14 #1: checked before the request is read or sent.
    if !mine(&stream) {
        let approval = a.asks() || a.command == "page";
        return Some(fail(if approval { 6 } else { 1 }, NOT_MINE));
    }
    Some(talk(a, stream, home).await)
}

/// Tells the daemon a document is on disk, so it may let it go; or, with
/// `cmd` "keep_file", that it is not, so the next `recv` offers it again.
/// Audit 2026-12-20 #11: anything but `"ok": true` is reported, not taken
/// as done; `recv` goes on with the rest of the batch either way.
async fn forget(home: &Path, cmd: &str, from: &str, id: u32) {
    if let Err(Fail(_, why)) = tell(home, cmd, from, id).await {
        eprintln!("termchat: the daemon did not confirm {cmd} for document {id}: {why}");
    }
}

async fn tell(home: &Path, cmd: &str, from: &str, id: u32) -> Result<(), Fail> {
    let gone = |why: std::io::Error| Fail(1, format!("daemon: {why}"));
    let stream = UnixStream::connect(home.join(SOCKET)).await.map_err(gone)?;
    if !mine(&stream) {
        return fail(1, NOT_MINE);
    }
    let (read, mut write) = stream.into_split();
    let request = json!({ "cmd": cmd, "from": from, "id": id });
    write
        .write_all(format!("{request}\n").as_bytes())
        .await
        .map_err(gone)?;
    let mut line = String::new();
    BufReader::new(read)
        .take(1024)
        .read_line(&mut line)
        .await
        .map_err(gone)?;
    confirmed(&line)
}

/// One whole answer line with `"ok": true`; else the daemon's error, or why not.
fn confirmed(line: &str) -> Result<(), Fail> {
    let Some(text) = line.strip_suffix('\n') else {
        return fail(1, "no answer (the daemon may be busy with 16 commands)");
    };
    let v: Value = serde_json::from_str(text).map_err(|_| Fail(1, "unreadable answer".into()))?;
    match v["ok"].as_bool() {
        Some(true) => Ok(()),
        _ => fail(
            v["code"].as_u64().map_or(1, |c| c as i32),
            v["error"].as_str().unwrap_or("refused"),
        ),
    }
}

async fn talk(a: &Args, stream: UnixStream, home: &Path) -> Result<(), Fail> {
    let request = request(a)?;
    let approval = a.asks() || a.command == "page";
    let (read, mut write) = stream.into_split();
    // Closed before any answer: the daemon turned us away (ADR-029).
    const REFUSED: &str = "the daemon for this identity closed the connection before \
        answering: it lets in only its own user and at most 16 commands at once, or it stopped";
    let closed = || Fail(if approval { 6 } else { 1 }, REFUSED.into());
    write
        .write_all(format!("{request}\n").as_bytes())
        .await
        .map_err(|_| closed())?;
    if approval {
        // A secret of 1024 bytes, escaped in JSON, fits in 16 KiB.
        let mut line = zeroize::Zeroizing::new(String::new());
        BufReader::new(read)
            .take(16 << 10)
            .read_line(&mut line)
            .await
            .map_err(|_| closed())?;
        if !line.ends_with('\n') {
            return Err(closed());
        }
        if a.command == "page" {
            return paging::result(&line);
        }
        if a.command == "ask-secret" {
            let value = approval::secret_result(&line)?;
            let mut out = std::io::stdout().lock();
            return std::io::Write::write_all(&mut out, value.as_bytes())
                .and_then(|()| std::io::Write::flush(&mut out))
                .map_err(|_| Fail(6, "could not write the secret to stdout".into()));
        }
        return approval::result(&line);
    }
    let mut lines = BufReader::new(read).lines();
    let mut answered = false;
    let mut failed = None;
    loop {
        let line = lines.next_line().await;
        let line = match line {
            Ok(Some(line)) => line,
            Ok(None) | Err(_) if !answered => return fail(1, REFUSED),
            Ok(None) => break,
            Err(why) => return fail(1, format!("daemon: {why}")),
        };
        answered = true;
        let v: Value =
            serde_json::from_str(&line).map_err(|_| Fail(1, "daemon: bad answer".into()))?;
        let Some(done) = v["ok"].as_bool() else {
            if a.command == "watch" && v["ready"] == true {
                println!("watch ready");
            } else if a.group.is_some() || a.command == "groups" {
                group::print(a, &v)?;
            } else {
                let from = v["fingerprint"].as_str().unwrap_or_default().to_string();
                let file = v["_file"]["id"]
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok());
                match print_record(a, v) {
                    Ok(Saved::File(from, id)) => forget(home, "forget_file", &from, id).await,
                    Ok(Saved::None) => {}
                    Ok(Saved::Failed(f)) => {
                        if let Some(id) = file {
                            forget(home, "keep_file", &from, id).await;
                        }
                        failed = failed.or(Some(f));
                    }
                    Err(f) => {
                        if let Some(id) = file {
                            forget(home, "keep_file", &from, id).await;
                        }
                        return Err(f);
                    }
                }
                // Printed: the daemon may take it as read.
                if a.command == "recv" {
                    let _ = write.write_all(b"\n").await;
                }
            }
            continue;
        };
        if !done {
            let code = v["code"]
                .as_i64()
                .and_then(|c| i32::try_from(c).ok())
                .unwrap_or(1);
            return fail(code, v["error"].as_str().unwrap_or("daemon error"));
        }
        match a.command.as_str() {
            "contacts" => {
                for c in v["contacts"].as_array().into_iter().flatten() {
                    let f = |k: &str| c[k].as_str().unwrap_or_default().to_string();
                    println!("{}\t{}\t{}", f("name"), f("fingerprint"), f("state"));
                }
            }
            "groups" => {
                for row in v["groups"].as_array().into_iter().flatten() {
                    group::print(a, row)?;
                }
            }
            "invite" => println!("{}", v["invite"].as_str().unwrap_or_default()),
            "add" => println!(
                "request sent to {}; they accept it on their device",
                v["name"].as_str().unwrap_or_default()
            ),
            _ => {}
        }
        return failed.map_or(Ok(()), Err);
    }
    fail(1, "the daemon stopped")
}

/// The request line for the command in `a`.
fn request(a: &Args) -> Result<Value, Fail> {
    if a.group.is_some() || a.command == "groups" {
        return serde_json::to_value(group::request(a)?)
            .map_err(|why| Fail(1, format!("cannot encode group command: {why}")));
    }
    let timeout = a.timeout.unwrap_or(60);
    Ok(match (a.command.as_str(), a.positional.as_slice()) {
        ("contacts", _) => json!({ "cmd": "contacts" }),
        // ADR-040: the chain, then the same limits the daemon checks.
        ("page", [text]) => json!({
            "cmd": "page",
            "to": a.to.iter().chain(&a.then).collect::<Vec<_>>(),
            "text": text,
            "key": a.key,
            "every": a.every,
            "escalate": a.escalate,
            "give_up": a.give_up,
            "wait": true,
        }),
        ("resolve", []) => json!({ "cmd": "resolve", "key": a.key }),
        ("invite", _) => json!({ "cmd": "invite" }),
        ("add", [invite]) => json!({ "cmd": "add", "invite": invite, "timeout": timeout }),
        ("send", [to, text]) => {
            json!({ "cmd": "send", "to": to, "text": text, "timeout": timeout, "expires": a.expires })
        }
        ("send", [to]) => {
            let mut text = Zeroizing::new(String::new());
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)
                .map_err(|e| Fail(1, format!("cannot read stdin: {e}")))?;
            let text = text.strip_suffix('\n').unwrap_or(&text);
            json!({ "cmd": "send", "to": to, "text": text, "timeout": timeout, "expires": a.expires })
        }
        ("send-file", [to, file]) => {
            // The command reads the file as its own user; the daemon opens no paths.
            let (name, bytes) =
                data::read_document(&data::expand(file)).map_err(|why| Fail(1, why))?;
            super::fits(&bytes)?;
            let data = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bytes);
            json!({ "cmd": "send_file", "to": to, "name": name, "data": data, "timeout": timeout })
        }
        ("recv", _) => {
            // The daemon hands documents over for good: the folder must be there.
            if let Some(dir) = &a.save_dir
                && !dir.is_dir()
            {
                return fail(1, format!("{} is not a folder", dir.display()));
            }
            json!({
                "cmd": "recv", "from": a.from, "wait": a.wait, "follow": a.follow,
                "files": a.save_dir.is_some(), "confirms": true,
            })
        }
        ("watch", [role, peer]) if role == "send" => {
            json!({ "cmd": "watch_send", "peer": peer, "seconds": a.every })
        }
        ("watch", [role, peer]) if role == "monitor" => {
            json!({ "cmd": "watch_monitor", "peer": peer, "owner": a.notify, "seconds": a.after })
        }
        ("run", _) => json!({ "cmd": "check", "to": a.to }),
        ("ask" | "ask-secret", [to, text]) => json!({
            "cmd": a.command, "to": to, "text": text, "timeout": a.timeout.unwrap_or(600)
        }),
        _ => {
            return fail(
                2,
                format!(
                    "wrong arguments for {}\n{}",
                    a.command,
                    super::help::hint(&a.command)
                ),
            );
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_ok_answer_confirms_a_document() {
        assert!(confirmed("{\"ok\":true}\n").is_ok());
        for line in [
            "",
            "{\"ok\":true}",
            "{\"ok\":false,\"code\":2,\"error\":\"unknown contact\"}\n",
            "{}\n",
            "not json\n",
        ] {
            assert!(confirmed(line).is_err(), "{line:?}");
        }
        let Err(Fail(_, why)) = confirmed("{\"ok\":false,\"error\":\"unknown contact\"}\n") else {
            panic!("refusal taken as done");
        };
        assert_eq!(why, "unknown contact");
    }

    /// Audit 2026-12-22, finding 8: a document a follower could not write
    /// waits for the next reader instead of coming to it again at once.
    #[tokio::test]
    async fn a_document_given_back_waits_for_the_next_reader() {
        let dir = std::env::temp_dir().join(format!("termchat-daemon-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_default();
        let setup = termchat_engine::Setup {
            relay_url: "ws://127.0.0.1:9/",
            onion_url: None,
            tor: false,
            nickname: "alice",
            password: "correct horse battery staple violin",
        };
        let Ok(mut e) = Engine::setup(&dir.join("state"), &setup) else {
            panic!("setup");
        };
        let Ok(mut file) = data::FileMsg::new("report", 2, Some(vec![1, 2]), None) else {
            panic!("file");
        };
        file.done = 1;
        let id = file.id;
        let mut m = data::Msg::default();
        (m.file, m.unfetched, m.status) = (Some(file), true, Status::Received);
        let c = data::Contact {
            key: [19; 32],
            messages: vec![m],
            ..Default::default()
        };
        let from = termchat_core::fingerprint(&c.key);
        let i = e.data.push_person(c);
        let (mut pending, mut readers) = (Vec::new(), Vec::new());
        let mut ask = |e: &mut Engine, request: Value, readers: &mut Vec<Reader>| {
            let (tx, rx) = mpsc::unbounded_channel();
            handle(e, request, tx, Arc::default(), false, &mut pending, readers);
            progress(e, &mut pending, readers);
            rx
        };
        let recv = json!({"cmd": "recv", "follow": true, "files": true});
        let back = json!({"cmd": "keep_file", "from": from, "id": id});
        let got = |rx: &mut mpsc::UnboundedReceiver<String>| {
            rx.try_recv().is_ok_and(|line| line.contains("\"_file\""))
        };
        let mut first = ask(&mut e, recv.clone(), &mut readers);
        assert!(got(&mut first));
        ask(&mut e, back, &mut readers);
        assert!(!got(&mut first), "handed over again at once");
        assert!(
            e.data.contacts[i].messages[0].unfetched,
            "lost for the next"
        );
        readers.clear();
        let mut second = ask(&mut e, recv, &mut readers);
        assert!(got(&mut second));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What the daemon handed over and the client could not print.
    #[tokio::test]
    async fn a_message_not_confirmed_is_for_the_next_reader() {
        let dir = std::env::temp_dir().join(format!("termchat-confirm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_default();
        let setup = termchat_engine::Setup {
            relay_url: "ws://127.0.0.1:9/",
            onion_url: None,
            tor: false,
            nickname: "alice",
            password: "correct horse battery staple violin",
        };
        let Ok(mut e) = Engine::setup(&dir.join("state"), &setup) else {
            panic!("setup");
        };
        let mut c = data::Contact {
            key: [19; 32],
            ..Default::default()
        };
        for id in 1..=3 {
            let mut m = data::Msg::default();
            (m.id, m.at, m.unfetched) = (Some(id), id, true);
            c.messages.push(m);
        }
        let i = e.data.push_person(c);
        let (mut pending, mut readers) = (Vec::new(), Vec::new());
        let left = |e: &Engine| {
            let rows = &e.data.contacts[i].messages;
            rows.iter().filter(|m| m.unfetched).count()
        };
        for follow in [false, true] {
            e.data.contacts[i]
                .messages
                .iter_mut()
                .for_each(|m| m.unfetched = true);
            let request = json!({"cmd": "recv", "follow": follow, "confirms": true});
            let (tx, rx) = mpsc::unbounded_channel();
            let backlog = Arc::new(AtomicUsize::new(0));
            let count = Arc::clone(&backlog);
            handle(
                &mut e,
                request,
                tx,
                backlog,
                false,
                &mut pending,
                &mut readers,
            );
            progress(&mut e, &mut pending, &mut readers);
            assert_eq!((count.load(Ordering::Relaxed), left(&e)), (3, 0));
            // One was printed, and the command is gone.
            count.store(2, Ordering::Relaxed);
            progress(&mut e, &mut pending, &mut readers);
            assert_eq!(readers.len(), 1);
            drop(rx);
            progress(&mut e, &mut pending, &mut readers);
            assert_eq!((readers.len(), left(&e)), (0, 2));
            assert!(!e.data.contacts[i].messages[0].unfetched);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_reader_that_stops_reading_is_told_and_let_go() {
        let (reply, mut receive) = mpsc::unbounded_channel();
        let mut r = Reader {
            from: None,
            files: false,
            follow: true,
            until: None,
            got: 0,
            stalled: false,
            reply,
            backlog: Arc::new(AtomicUsize::new(0)),
            handed: None,
            ended: false,
        };
        // A burst far past any channel buffer, read later: all of it gets through.
        for n in 0..500 {
            hand(&mut r, n.to_string());
        }
        assert!(!r.stalled);
        r.backlog.store(0, Ordering::Relaxed);
        for n in 0..MAX_BACKLOG + 10 {
            if !r.stalled {
                hand(&mut r, n.to_string());
            }
        }
        assert!(r.stalled);
        assert_eq!(r.got, 500 + MAX_BACKLOG);
        let mut last = String::new();
        while let Ok(line) = receive.try_recv() {
            last = line;
        }
        assert!(last.contains("too slow"), "{last}");
    }
}
