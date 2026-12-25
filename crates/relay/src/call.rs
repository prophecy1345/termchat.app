//! Voice calls (ADR-098): two connections name one random room, and each
//! packet of one goes to the other. In memory only; nothing is logged.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use axum::extract::ws::{Message, WebSocket};
use termchat_proto::{CallRoom, ClientFrame, ErrorCode, ServerFrame};
use tokio::sync::Notify;
use tokio::time::sleep_until;

use crate::{Bucket, Conn, ConnLimits, Limits, Origin, Rate, Shared, charge, send};

/// 60 ms of voice each: a second and a half for a reader that lags. Older
/// voice is dropped, it is of no use late.
const WAITING_PACKETS: usize = 24;

const PACKETS: Rate = Rate {
    burst: 50.0,
    per_sec: 25.0,
};

pub(crate) struct Room {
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
    name: CallRoom,
) -> Result<Seat<'a>, ErrorCode> {
    let limits = &shared.config.limits;
    let mut relay = shared.lock();
    // A connection of its own: one that reads queues would stop reading them.
    if relay.online.values().any(|c| c.id == conn.id) {
        return Err(ErrorCode::Malformed);
    }
    let (room, side) = match relay.rooms.get(&name) {
        Some(room) => {
            let mut state = room.lock();
            if state.both || state.ended {
                return Err(ErrorCode::UnknownQueue);
            }
            state.both = true;
            drop(state);
            room.wake.iter().for_each(Notify::notify_one);
            (Arc::clone(room), 1)
        }
        None => {
            let theirs = relay.rooms.values().filter(|r| r.origin == origin).count();
            if relay.rooms.len() >= limits.calls || theirs >= share(limits, origin) {
                return Err(ErrorCode::RateLimited);
            }
            let room = Arc::new(Room {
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

/// Rooms one origin may hold; everyone on Tor is one origin.
fn share(limits: &Limits, origin: Origin) -> usize {
    match origin {
        Origin::Ip(_) => limits.calls_per_ip,
        Origin::Onion => limits.calls / 2,
    }
}

/// The rest of a connection after `JoinCall`.
pub(crate) async fn serve(
    shared: &Shared,
    ws: &mut WebSocket,
    conn: &Conn,
    mine: &mut ConnLimits,
    origin: Origin,
    name: CallRoom,
) -> Result<(), ErrorCode> {
    let limits = &shared.config.limits;
    let seat = sit(shared, conn, origin, name)?;
    let (room, side) = (&seat.room, seat.side);
    let mut packets = Bucket::full(PACKETS, Instant::now());
    let mut ready = false;
    let mut until = tokio::time::Instant::now() + limits.call_alone;
    let mut heard = tokio::time::Instant::now();
    loop {
        // Voice never pauses, so a silent connection is a dead one.
        let end = match ready {
            true => until.min(heard + limits.call_silence),
            false => until,
        };
        tokio::select! {
            msg = ws.recv() => match msg {
                Some(Ok(Message::Binary(bytes))) => {
                    charge(shared, mine, origin, bytes.len())?;
                    let ClientFrame::CallPacket(packet) = ClientFrame::decode(&bytes)? else {
                        return Err(ErrorCode::Malformed);
                    };
                    heard = tokio::time::Instant::now();
                    let mut state = room.lock();
                    // Too many, or nobody there yet: as good as lost.
                    if !packets.take(PACKETS, Instant::now()) || !state.both {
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
                    send(shared, ws, &ServerFrame::CallPacket(packet)).await?;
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
