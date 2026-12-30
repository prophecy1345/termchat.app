//! Rooms of calls over a real WebSocket (ADR-098, ADR-107).
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only file

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use termchat_proto::{CallRoom, ClientFrame, ErrorCode, ServerFrame, VERSION};
use termchat_relay::{Config, Limits};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

const ROOM: CallRoom = [7; 32];

struct Relay {
    direct: String,
    onion: String,
}

async fn start(limits: Limits) -> Relay {
    let bind = || TcpListener::bind("127.0.0.1:0");
    let (direct, onion) = (bind().await.unwrap(), bind().await.unwrap());
    let url = |l: &TcpListener| format!("ws://{}/", l.local_addr().unwrap());
    let relay = Relay {
        direct: url(&direct),
        onion: url(&onion),
    };
    let config = Config {
        trust_proxy: false,
        trusted_proxies: Vec::new(),
        db: None,
        reports: None,
        limits,
    };
    tokio::spawn(termchat_relay::serve(direct, Some(onion), config));
    relay
}

struct Ws(WebSocketStream<MaybeTlsStream<TcpStream>>);

impl Ws {
    async fn new(url: &str) -> Self {
        let mut ws = Self(tokio_tungstenite::connect_async(url).await.unwrap().0);
        ws.send(ClientFrame::Hello { version: VERSION }).await;
        ws
    }

    async fn join(url: &str, room: CallRoom) -> Self {
        let mut ws = Self::new(url).await;
        ws.send(ClientFrame::JoinCall { room }).await;
        ws
    }

    async fn send(&mut self, f: ClientFrame) {
        let _ = self.0.send(Message::Binary(f.encode().into())).await;
    }

    /// The next frame; `None` once the relay closed the connection.
    async fn recv(&mut self) -> Option<ServerFrame> {
        loop {
            let next = tokio::time::timeout(Duration::from_secs(5), self.0.next());
            match next.await.expect("nothing came") {
                Some(Ok(Message::Binary(b))) => return Some(ServerFrame::decode(&b).unwrap()),
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                _ => return None,
            }
        }
    }

    async fn refused(&mut self, code: ErrorCode) {
        let client_id = None;
        assert_eq!(
            self.recv().await,
            Some(ServerFrame::Error { client_id, code })
        );
        assert_eq!(self.recv().await, None);
    }
}

async fn pair(url: &str) -> [Ws; 2] {
    let (mut a, mut b) = (Ws::join(url, ROOM).await, Ws::join(url, ROOM).await);
    assert_eq!(a.recv().await, Some(ServerFrame::CallReady));
    assert_eq!(b.recv().await, Some(ServerFrame::CallReady));
    [a, b]
}

#[tokio::test]
async fn two_hear_each_other_and_nobody_else() {
    let relay = start(Limits::default()).await;
    let [mut a, mut b] = pair(&relay.direct).await;
    let mut third = Ws::join(&relay.direct, ROOM).await;
    third.refused(ErrorCode::UnknownQueue).await;
    for n in 0..20u8 {
        a.send(ClientFrame::CallPacket(vec![n; 270])).await;
        b.send(ClientFrame::CallPacket(vec![100 + n; 270])).await;
    }
    for n in 0..20u8 {
        let (to_a, to_b) = (a.recv().await, b.recv().await);
        assert_eq!(to_a, Some(ServerFrame::CallPacket(vec![100 + n; 270])));
        assert_eq!(to_b, Some(ServerFrame::CallPacket(vec![n; 270])));
    }
    drop(a);
    assert_eq!(b.recv().await, Some(ServerFrame::CallEnded));
    assert_eq!(b.recv().await, None);
    // The room is gone: the same name opens a new one.
    pair(&relay.direct).await;
}

/// A direct caller and one on Tor meet in one room.
#[tokio::test]
async fn a_room_joins_tor_and_direct() {
    let relay = start(Limits::default()).await;
    let mut a = Ws::join(&relay.onion, ROOM).await;
    let mut b = Ws::join(&relay.direct, ROOM).await;
    assert_eq!(a.recv().await, Some(ServerFrame::CallReady));
    assert_eq!(b.recv().await, Some(ServerFrame::CallReady));
}

#[tokio::test]
async fn rooms_are_counted_and_given_back() {
    let limits = Limits {
        calls: 4,
        calls_per_ip: 1,
        ..Limits::default()
    };
    let relay = start(limits).await;
    let first = Ws::join(&relay.direct, [1; 32]).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut more = Ws::join(&relay.direct, [2; 32]).await;
    more.refused(ErrorCode::RateLimited).await;
    // Tor has half of all, together.
    let (_x, _y) = (
        Ws::join(&relay.onion, [3; 32]).await,
        Ws::join(&relay.onion, [4; 32]).await,
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut more = Ws::join(&relay.onion, [5; 32]).await;
    more.refused(ErrorCode::RateLimited).await;
    drop(first);
    tokio::time::sleep(Duration::from_millis(100)).await;
    pair(&relay.direct).await;
}

#[tokio::test]
async fn a_relay_without_calls_refuses() {
    let limits = Limits {
        calls: 0,
        ..Limits::default()
    };
    let relay = start(limits).await;
    for url in [&relay.direct, &relay.onion] {
        let mut a = Ws::join(url, ROOM).await;
        a.refused(ErrorCode::RateLimited).await;
    }
}

#[tokio::test]
async fn a_room_does_not_wait_or_last_for_ever() {
    let ms = Duration::from_millis;
    let limits = |alone, time, silence| Limits {
        call_alone: ms(alone),
        call_time: ms(time),
        call_silence: ms(silence),
        ..Limits::default()
    };
    let relay = start(limits(200, 60_000, 60_000)).await;
    let mut a = Ws::join(&relay.direct, ROOM).await;
    assert_eq!(a.recv().await, Some(ServerFrame::CallEnded));
    // Over in time, or when one side went silent without a word.
    for limits in [limits(5000, 200, 60_000), limits(5000, 60_000, 200)] {
        let relay = start(limits).await;
        let [mut a, mut b] = pair(&relay.direct).await;
        assert_eq!(a.recv().await, Some(ServerFrame::CallEnded));
        assert_eq!(b.recv().await, Some(ServerFrame::CallEnded));
    }
}

/// Only voice in a room, no voice outside one, and no room on a connection
/// that reads a queue.
#[tokio::test]
async fn a_room_has_a_connection_of_its_own() {
    let relay = start(Limits::default()).await;
    let mut a = Ws::new(&relay.direct).await;
    a.send(ClientFrame::CallPacket(vec![1])).await;
    a.refused(ErrorCode::Malformed).await;
    let mut a = Ws::join(&relay.direct, ROOM).await;
    a.send(ClientFrame::CreateQueue).await;
    a.refused(ErrorCode::Malformed).await;
    let mut a = Ws::new(&relay.direct).await;
    a.send(ClientFrame::CreateQueue).await;
    let Some(ServerFrame::QueueCreated { recv_id, token, .. }) = a.recv().await else {
        panic!("no queue");
    };
    a.send(ClientFrame::Subscribe { recv_id, token }).await;
    a.send(ClientFrame::JoinCall { room: ROOM }).await;
    assert_eq!(a.recv().await, Some(ServerFrame::Subscribed { recv_id }));
    assert!(matches!(a.recv().await, Some(ServerFrame::KeyCount { .. })));
    a.refused(ErrorCode::Malformed).await;
}

/// More than a voice needs is dropped, and the call goes on.
#[tokio::test]
async fn a_flood_is_thinned_out() {
    let relay = start(Limits::default()).await;
    let [mut a, mut b] = pair(&relay.direct).await;
    for n in 0..400u16 {
        a.send(ClientFrame::CallPacket(n.to_be_bytes().to_vec()))
            .await;
    }
    drop(a);
    let mut came = Vec::new();
    while let Some(ServerFrame::CallPacket(p)) = b.recv().await {
        came.push(u16::from_be_bytes([p[0], p[1]]));
    }
    assert!((1..=80).contains(&came.len()), "{}", came.len());
    assert!(came.is_sorted());
}

/// ADR-107: video has rooms, packets and limits of its own.
#[tokio::test]
async fn video_goes_through_rooms_of_its_own() {
    let limits = Limits {
        calls_per_ip: 1,
        videos_per_ip: 1,
        ..Limits::default()
    };
    let relay = start(limits).await;
    let video = async |url: &str, room| {
        let mut ws = Ws::new(url).await;
        ws.send(ClientFrame::JoinVideo { room }).await;
        ws
    };
    // A call does not take the place of its video.
    let _voice = pair(&relay.direct).await;
    let mut a = video(&relay.direct, [8; 32]).await;
    let mut b = video(&relay.direct, [8; 32]).await;
    assert_eq!(a.recv().await, Some(ServerFrame::CallReady));
    assert_eq!(b.recv().await, Some(ServerFrame::CallReady));
    let packet = vec![3; termchat_proto::MAX_VIDEO_PACKET];
    a.send(ClientFrame::VideoPacket(packet.clone())).await;
    assert_eq!(b.recv().await, Some(ServerFrame::VideoPacket(packet)));
    let mut more = video(&relay.direct, [9; 32]).await;
    more.refused(ErrorCode::RateLimited).await;
    // None over Tor, not even into a room that is open.
    for room in [[8; 32], [9; 32]] {
        let mut tor = video(&relay.onion, room).await;
        tor.refused(ErrorCode::RateLimited).await;
    }
    // Voice does not go where video does.
    b.send(ClientFrame::CallPacket(vec![1])).await;
    b.refused(ErrorCode::Malformed).await;
    assert_eq!(a.recv().await, Some(ServerFrame::CallEnded));
}

#[tokio::test]
async fn a_room_is_of_one_kind() {
    let relay = start(Limits::default()).await;
    let _a = Ws::join(&relay.direct, ROOM).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut b = Ws::new(&relay.direct).await;
    b.send(ClientFrame::JoinVideo { room: ROOM }).await;
    b.refused(ErrorCode::UnknownQueue).await;
}

/// `--video 0` leaves voice alone.
#[tokio::test]
async fn a_relay_without_video_carries_voice() {
    let limits = Limits {
        videos: 0,
        ..Limits::default()
    };
    let relay = start(limits).await;
    let mut a = Ws::new(&relay.direct).await;
    a.send(ClientFrame::JoinVideo { room: ROOM }).await;
    a.refused(ErrorCode::RateLimited).await;
    pair(&relay.direct).await;
}
