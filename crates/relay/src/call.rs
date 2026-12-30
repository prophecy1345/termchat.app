//! Calls (ADR-098) and their video (ADR-107): two connections name one random
//! room, and each packet of one goes to the other. In memory only; nothing is logged.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use axum::extract::ws::{Message, WebSocket};
use termchat_proto::{CallRoom, ClientFrame, ErrorCode, ServerFrame};
use tokio::sync::Notify;
use tokio::time::sleep_until;

use crate::{Bucket, Conn, ConnLimits, Limits, Origin, Rate, Shared, charge, send};

/// A second and a half for a reader that lags. Older packets are dropped, they
/// are of no use late.
const WAITING_PACKETS: usize = 24;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A packet every 60 ms.
    Voice,
    /// 15 a second.
    Video,
}

impl Kind {
    fn packets(self) -> Rate {
        match self {
            Self::Voice => Rate {
                burst: 50.0,
                per_sec: 25.0,
            },
            Self::Video => Rate {
                burst: 32.0,
                per_sec: 16.0,
            },
        }
    }

    /// Rooms at once: all, and of one origin. Everyone on Tor is one origin.
    fn rooms(self, limits: &Limits, origin: Origin) -> (usize, usize) {
        match (self, origin) {
            (Self::Voice, Origin::Ip(_)) => (limits.calls, limits.calls_per_ip),
            (Self::Voice, Origin::Onion) => (limits.calls, limits.calls / 2),
            (Self::Video, Origin::Ip(_)) => (limits.videos, limits.videos_per_ip),
            (Self::Video, Origin::Onion) => (0, 0),
        }
    }
}

pub(crate) struct Room {
    kind: Kind,
    /// Who opened it; it counts against their share.
    origin: Origin,
    state: Mutex<State>,
    wake: [Notify; 2],
}

#[derive(Default)]
struct State {
    both: bool,
    ended: bool,
    /// What waits for each side.
    waiting: [VecDeque<Vec<u8>>; 2],
}

impl Room {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One side's place in a room. Dropped, it ends the call for the other too.
struct Seat<'a> {
    shared: &'a Shared,
    name: CallRoom,
    room: Arc<Room>,
    side: usize,
}

impl Drop for Seat<'_> {
    fn drop(&mut self) {
        self.room.lock().ended = true;
        self.room.wake[1 - self.side].notify_one();
        // The other one may have left first, and the name be a new room's.
        let rooms = &mut self.shared.lock().rooms;
        if (rooms.get(&self.name)).is_some_and(|r| Arc::ptr_eq(r, &self.room)) {
            rooms.remove(&self.name);
        }
    }
}

fn sit<'a>(
    shared: &'a Shared,
    conn: &Conn,
    origin: Origin,
    (name, kind): (CallRoom, Kind),
) -> Result<Seat<'a>, ErrorCode> {
    let (all, each) = kind.rooms(&shared.config.limits, origin);
    if all == 0 {
        return Err(ErrorCode::RateLimited);
    }
    let mut relay = shared.lock();
    // A connection of its own: one that reads queues would stop reading them.
    if relay.online.values().any(|c| c.id == conn.id) {
        return Err(ErrorCode::Malformed);
    }
    let (room, side) = match relay.rooms.get(&name) {
        Some(room) => {
            let mut state = room.lock();
            if state.both || state.ended || room.kind != kind {
                return Err(ErrorCode::UnknownQueue);
            }
            state.both = true;
            drop(state);
            room.wake.iter().for_each(Notify::notify_one);
            (Arc::clone(room), 1)
        }
        None => {
            let alike = || relay.rooms.values().filter(|r| r.kind == kind);
            let theirs = alike().filter(|r| r.origin == origin).count();
            if alike().count() >= all || theirs >= each {
                return Err(ErrorCode::RateLimited);
            }
            let room = Arc::new(Room {
                kind,
                origin,
                state: Mutex::default(),
                wake: [Notify::new(), Notify::new()],
            });
            relay.rooms.insert(name, Arc::clone(&room));
            (room, 0)
        }
    };
    Ok(Seat {
        shared,
        name,
        room,
        side,
    })
}

/// The rest of a connection after `JoinCall` or `JoinVideo`.
pub(crate) async fn serve(
    shared: &Shared,
    ws: &mut WebSocket,
    conn: &Conn,
    mine: &mut ConnLimits,
    origin: Origin,
    (name, kind): (CallRoom, Kind),
) -> Result<(), ErrorCode> {
    let limits = &shared.config.limits;
    let seat = sit(shared, conn, origin, (name, kind))?;
    let (room, side) = (&seat.room, seat.side);
    let mut packets = Bucket::full(kind.packets(), Instant::now());
    let mut ready = false;
    let mut until = tokio::time::Instant::now() + limits.call_alone;
    let mut heard = tokio::time::Instant::now();
    loop {
        // Neither side ever pauses for long, so a silent connection is a dead one.
        let end = match ready {
            true => until.min(heard + limits.call_silence),
            false => until,
        };
        tokio::select! {
            msg = ws.recv() => match msg {
                Some(Ok(Message::Binary(bytes))) => {
                    charge(shared, mine, origin, bytes.len())?;
                    let packet = match (ClientFrame::decode(&bytes)?, kind) {
                        (ClientFrame::CallPacket(p), Kind::Voice)
                        | (ClientFrame::VideoPacket(p), Kind::Video) => p,
                        _ => return Err(ErrorCode::Malformed),
                    };
                    heard = tokio::time::Instant::now();
                    let mut state = room.lock();
                    // Too many, or nobody there yet: as good as lost.
                    if !packets.take(kind.packets(), Instant::now()) || !state.both {
                        continue;
                    }
                    let waiting = &mut state.waiting[1 - side];
                    if waiting.len() == WAITING_PACKETS {
                        waiting.pop_front();
                    }
                    waiting.push_back(packet);
                    drop(state);
                    room.wake[1 - side].notify_one();
                }
                Some(Ok(Message::Ping(b) | Message::Pong(b))) => {
                    charge(shared, mine, origin, b.len())?;
                }
                Some(Ok(Message::Text(_))) => return Err(ErrorCode::Malformed),
                Some(Ok(Message::Close(_)) | Err(_)) | None => return Ok(()),
            },
            () = room.wake[side].notified() => {
                let (both, ended, waiting) = {
                    let mut state = room.lock();
                    let waiting = std::mem::take(&mut state.waiting[side]);
                    (state.both, state.ended, waiting)
                };
                if both && !ready {
                    ready = true;
                    heard = tokio::time::Instant::now();
                    until = heard + limits.call_time;
                    send(shared, ws, &ServerFrame::CallReady).await?;
                }
                for packet in waiting {
                    let frame = match kind {
                        Kind::Voice => ServerFrame::CallPacket(packet),
                        Kind::Video => ServerFrame::VideoPacket(packet),
                    };
                    send(shared, ws, &frame).await?;
                }
                if ended {
                    return send(shared, ws, &ServerFrame::CallEnded).await;
                }
            }
            () = sleep_until(end) => {
                return send(shared, ws, &ServerFrame::CallEnded).await;
            }
        }
    }
}
