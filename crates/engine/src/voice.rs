//! The connection of one call (ADR-098): a room on the caller's relay, one
//! packet every 60 ms for as long as it lasts, whatever is said.

use std::time::Duration;

use futures_util::StreamExt;
use termchat_core::{CALL_VOICE, CallOpener, CallSealer};
use termchat_proto::{CallRoom, ClientFrame, ServerFrame, VERSION};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc::{self, error::TryRecvError};
use tokio::time::{Instant, MissedTickBehavior, sleep, timeout, timeout_at};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use zeroize::Zeroizing;

use crate::relay::{Dialer, Ws, write};

/// Three Opus frames of 20 ms.
pub type Voice = Zeroizing<[u8; CALL_VOICE]>;

pub const PACKET_TIME: Duration = Duration::from_millis(60);
/// What goes out while the microphone has nothing. No Opus frame is all zeros.
const NOTHING: [u8; CALL_VOICE] = [0; CALL_VOICE];
/// Both have to be in the room by then; the relay waits as long.
pub(crate) const JOIN: Duration = Duration::from_secs(60);
/// Between two tries to reach the relay.
const AGAIN: Duration = Duration::from_secs(1);
/// Voice never pauses: a line silent this long is dead.
pub(crate) const SILENCE: Duration = Duration::from_secs(20);
/// Packets of ours that wait at most; more would only add delay.
const MIC_WAITS: usize = 3;

/// The two ends for the sound of a call. Dropping `mic` ends the call.
pub struct CallAudio {
    pub mic: mpsc::Sender<Voice>,
    /// Each with its number, so that a gap shows. What nobody takes is lost.
    pub speaker: mpsc::Receiver<(u32, Voice)>,
}

/// The same, for the connection.
pub(crate) struct Sound {
    mic: mpsc::Receiver<Voice>,
    speaker: mpsc::Sender<(u32, Voice)>,
}

pub(crate) fn sound() -> (CallAudio, Sound) {
    let (mic, mic_out) = mpsc::channel(16);
    let (speaker_in, speaker) = mpsc::channel(64);
    let sound = Sound {
        mic: mic_out,
        speaker: speaker_in,
    };
    (CallAudio { mic, speaker }, sound)
}

/// Runs the call until either side leaves. `ready` is called once, when both
/// are in the room.
pub(crate) async fn run(
    to: Dialer,
    room: CallRoom,
    keys: (CallSealer, CallOpener),
    sound: Sound,
    ready: impl FnOnce(),
) {
    let by = Instant::now() + JOIN;
    match reach(to, by).await {
        Some(Ws::Direct(ws)) => talk(*ws, room, keys, sound, ready, by).await,
        #[cfg(feature = "tor")]
        Some(Ws::Tor(ws)) => talk(*ws, room, keys, sound, ready, by).await,
        None => None,
    };
}

/// One failed try is no reason to end a call: the chats try again too.
pub(crate) async fn reach(mut to: Dialer, by: Instant) -> Option<Ws> {
    let connect = async {
        loop {
            if let Some((ws, _)) = to.connect().await {
                return ws;
            }
            sleep(AGAIN).await;
        }
    };
    timeout_at(by, connect).await.ok()
}

async fn talk<S: AsyncRead + AsyncWrite + Unpin>(
    mut ws: WebSocketStream<S>,
    room: CallRoom,
    (mut ours, mut theirs): (CallSealer, CallOpener),
    mut sound: Sound,
    ready: impl FnOnce(),
    by: Instant,
) -> Option<()> {
    write(&mut ws, &ClientFrame::Hello { version: VERSION }).await?;
    write(&mut ws, &ClientFrame::JoinCall { room }).await?;
    loop {
        match next(&mut ws, by).await? {
            Some(ServerFrame::CallReady) => break,
            Some(_) => return None,
            None => {}
        }
    }
    ready();
    let mut tick = tokio::time::interval(PACKET_TIME);
    // After a stall the old moments are gone: no burst.
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut heard = Instant::now();
    loop {
        tokio::select! {
            frame = next(&mut ws, heard + SILENCE) => {
                heard = Instant::now();
                match frame? {
                    // One that does not open is as good as lost.
                    Some(ServerFrame::CallPacket(p)) => if let Ok((n, voice)) = theirs.open(&p)
                        && *voice != NOTHING
                    {
                        let _ = sound.speaker.try_send((n, voice));
                    },
                    Some(_) => return None,
                    None => {}
                }
            }
            _ = tick.tick() => {
                while sound.mic.len() > MIC_WAITS {
                    let _ = sound.mic.try_recv();
                }
                let packet = match sound.mic.try_recv() {
                    Ok(voice) => ours.seal(&voice),
                    Err(TryRecvError::Empty) => ours.seal(&NOTHING),
                    Err(TryRecvError::Disconnected) => return None,
                };
                timeout(SILENCE, write(&mut ws, &ClientFrame::CallPacket(packet))).await.ok()??;
            }
        }
    }
}

/// The next frame, `Some(None)` for a ping; `None` once the line is dead.
pub(crate) async fn next<S: AsyncRead + AsyncWrite + Unpin>(
    ws: &mut WebSocketStream<S>,
    by: Instant,
) -> Option<Option<ServerFrame>> {
    match timeout_at(by, ws.next()).await.ok()??.ok()? {
        Message::Binary(bytes) => Some(Some(ServerFrame::decode(&bytes).ok()?)),
        Message::Ping(_) | Message::Pong(_) => Some(None),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // tests only
    use super::*;
    use crate::relay::Dial;
    use tokio::net::TcpListener;

    /// One failed try to reach the relay does not end the call.
    #[tokio::test]
    async fn a_relay_that_answers_late_is_reached() {
        let at = {
            let taken = TcpListener::bind("127.0.0.1:0").await.unwrap();
            taken.local_addr().unwrap()
        };
        let to = Dialer::new(&format!("ws://{at}/"), Dial::Direct).unwrap();
        let ours = CallSealer::new();
        let theirs = CallOpener::new(&ours.key()).unwrap();
        let (_audio, sound) = sound();
        let call = tokio::spawn(run(to, [1; 32], (ours, theirs), sound, || {}));
        sleep(Duration::from_millis(300)).await;
        assert!(!call.is_finished());
        let relay = TcpListener::bind(at).await.unwrap();
        timeout(Duration::from_secs(10), relay.accept())
            .await
            .unwrap()
            .unwrap();
        call.abort();
    }
}
