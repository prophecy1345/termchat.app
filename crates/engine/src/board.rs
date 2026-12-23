//! ADR-095: a Meshtastic board, on USB or over TCP. We read from it who it
//! is and how it sends, and pass packets of one port both ways. Its settings
//! are never changed. Everything it says is checked: it repeats strangers.

use std::io::{self, Read, Write};
use std::net::{IpAddr, TcpStream, ToSocketAddrs};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

use prost::Message;

use crate::RelayEvent;
use crate::lora::Modem;

/// "Private applications" in Meshtastic's list.
const PORT: u32 = 256;
const EVERYONE: u32 = u32::MAX;
const TCP_PORT: u16 = 4403;
const BAUD: u32 = 115_200;
/// The longest message a board sends or takes.
const MAX_MESSAGE: usize = 512;
const HEAD: [u8; 2] = [0x94, 0xC3];
/// The board drops a silent program after 15 minutes.
const BEAT: Duration = Duration::from_secs(300);
/// It says all about itself within this, or it is not a Meshtastic board.
const HELLO: Duration = Duration::from_secs(20);
const RETRY: Duration = Duration::from_secs(10);
/// The key every new board has; its last byte counts the public variants.
const PUBLIC_KEY: [u8; 15] = [
    0xd4, 0xf1, 0xbb, 0x3a, 0x20, 0x29, 0x07, 0x59, 0xf0, 0xbc, 0xff, 0xab, 0xcf, 0x4e, 0x69,
];

/// The few fields we use of meshtastic/mesh.proto, channel.proto and
/// config.proto; the rest is skipped.
mod wire {
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Data {
        #[prost(uint32, tag = "1")]
        pub port: u32,
        #[prost(bytes = "vec", tag = "2")]
        pub payload: Vec<u8>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct MeshPacket {
        #[prost(fixed32, tag = "1")]
        pub from: u32,
        #[prost(fixed32, tag = "2")]
        pub to: u32,
        #[prost(uint32, tag = "3")]
        pub channel: u32,
        #[prost(message, optional, tag = "4")]
        pub decoded: Option<Data>,
        #[prost(fixed32, tag = "6")]
        pub id: u32,
        #[prost(uint32, tag = "9")]
        pub hop_limit: u32,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Heartbeat {}

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ToRadio {
        #[prost(message, optional, tag = "1")]
        pub packet: Option<MeshPacket>,
        #[prost(uint32, optional, tag = "3")]
        pub want_config_id: Option<u32>,
        #[prost(message, optional, tag = "7")]
        pub heartbeat: Option<Heartbeat>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct MyInfo {
        #[prost(uint32, tag = "1")]
        pub node: u32,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Position {
        #[prost(sfixed32, optional, tag = "1")]
        pub latitude: Option<i32>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct NodeInfo {
        #[prost(uint32, tag = "1")]
        pub node: u32,
        #[prost(message, optional, tag = "3")]
        pub position: Option<Position>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct PositionConfig {
        #[prost(bool, tag = "3")]
        pub fixed: bool,
        #[prost(uint32, tag = "13")]
        pub gps_mode: u32,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct LoraConfig {
        #[prost(bool, tag = "1")]
        pub use_preset: bool,
        #[prost(uint32, tag = "2")]
        pub preset: u32,
        #[prost(uint32, tag = "3")]
        pub bandwidth: u32,
        #[prost(uint32, tag = "4")]
        pub spread: u32,
        #[prost(uint32, tag = "5")]
        pub coding: u32,
        #[prost(uint32, tag = "7")]
        pub region: u32,
        #[prost(uint32, tag = "8")]
        pub hop_limit: u32,
        #[prost(bool, tag = "9")]
        pub tx_enabled: bool,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Config {
        #[prost(message, optional, tag = "2")]
        pub position: Option<PositionConfig>,
        #[prost(message, optional, tag = "6")]
        pub lora: Option<LoraConfig>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ChannelSettings {
        #[prost(bytes = "vec", tag = "2")]
        pub key: Vec<u8>,
        #[prost(bool, tag = "5")]
        pub uplink: bool,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Channel {
        #[prost(int32, tag = "1")]
        pub index: i32,
        #[prost(message, optional, tag = "2")]
        pub settings: Option<ChannelSettings>,
        #[prost(uint32, tag = "3")]
        pub role: u32,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct QueueStatus {
        #[prost(int32, tag = "1")]
        pub result: i32,
        #[prost(uint32, tag = "4")]
        pub packet: u32,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct FromRadio {
        #[prost(message, optional, tag = "2")]
        pub packet: Option<MeshPacket>,
        #[prost(message, optional, tag = "3")]
        pub my_info: Option<MyInfo>,
        #[prost(message, optional, tag = "4")]
        pub node_info: Option<NodeInfo>,
        #[prost(message, optional, tag = "5")]
        pub config: Option<Config>,
        #[prost(uint32, optional, tag = "7")]
        pub complete: Option<u32>,
        #[prost(bool, optional, tag = "8")]
        pub rebooted: Option<bool>,
        #[prost(message, optional, tag = "10")]
        pub channel: Option<Channel>,
        #[prost(message, optional, tag = "11")]
        pub queue: Option<QueueStatus>,
    }
}

/// Where the board is, as typed: a USB port or an address.
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    Usb(String),
    Tcp(String, u16),
}

impl Place {
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        // By bytes: a letter that is not ASCII may lie across the third.
        let com = (text.split_at_checked(3)).is_some_and(|(com, n)| {
            let digits = !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
            com.eq_ignore_ascii_case("com") && digits
        });
        if text.starts_with('/') || com {
            return Ok(Self::Usb(text.into()));
        }
        let (host, port) = match text.rsplit_once(':') {
            Some((host, port)) if !host.contains(':') => {
                (host, port.parse().map_err(|_| "not a port number")?)
            }
            _ => (text, TCP_PORT),
        };
        let plain = |b: u8| b.is_ascii_alphanumeric() || b"-.:".contains(&b);
        if host.is_empty() || host.len() > 253 || !host.bytes().all(plain) {
            return Err("a USB port like /dev/ttyUSB0 or COM3, or an address".into());
        }
        Ok(Self::Tcp(host.into(), port))
    }
}

/// USB ports a board may be on.
pub fn ports() -> Vec<String> {
    let all = serialport::available_ports().unwrap_or_default();
    all.into_iter()
        .filter(|p| matches!(p.port_type, serialport::SerialPortType::UsbPort(_)))
        // A Mac shows each port twice; `tty.` waits for a modem's carrier.
        .filter(|p| !p.port_name.starts_with("/dev/tty."))
        .map(|p| p.port_name)
        .collect()
}

trait Port: Read + Write + Send {}
impl<T: Read + Write + Send> Port for T {}

/// How long one read waits; packets to send are looked for in between.
const TURN: Duration = Duration::from_millis(200);

fn open(place: &Place) -> io::Result<Box<dyn Port>> {
    match place {
        Place::Usb(path) => {
            // A Mac's pseudo-terminal, in the tests, has no speed to set.
            let baud = if cfg!(all(test, target_os = "macos")) {
                0
            } else {
                BAUD
            };
            let port = serialport::new(path, baud).timeout(TURN).open()?;
            Ok(Box::new(port))
        }
        Place::Tcp(host, port) => {
            let mut last = io::Error::other("the address is not on the local network");
            for at in (host.as_str(), *port).to_socket_addrs()? {
                // The link to the board is not encrypted.
                if !here(at.ip()) {
                    continue;
                }
                match TcpStream::connect_timeout(&at, Duration::from_secs(5)) {
                    Ok(s) => {
                        s.set_read_timeout(Some(TURN))?;
                        s.set_write_timeout(Some(Duration::from_secs(5)))?;
                        return Ok(Box::new(s));
                    }
                    Err(e) => last = e,
                }
            }
            Err(last)
        }
    }
}

fn here(ip: IpAddr) -> bool {
    ip.to_canonical().is_loopback() || crate::nearby::local(ip)
}

/// What the board says of itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct About {
    pub node: u32,
    pub modem: Modem,
    region: u32,
    silent: bool,
    hops: u32,
    /// The first channel with a key of its own.
    channel: Option<u32>,
    /// It knows where it is, and tells the network.
    pub place_known: bool,
    /// A board on this channel is set to pass it on to the internet.
    pub uplink: bool,
}

impl About {
    /// Why nothing can be sent, in words for the person.
    pub fn problem(&self) -> Option<&'static str> {
        if self.region == 0 {
            return Some("set the region of the board in the Meshtastic app first");
        }
        if self.silent {
            return Some("transmitting is turned off in the board's LoRa settings");
        }
        if self.channel.is_none() {
            return Some(
                "the board has only the public channel: add one with a key of its own in the Meshtastic app, the same on both boards",
            );
        }
        None
    }

    fn channel(&mut self, c: &wire::Channel) {
        let Some(s) = &c.settings else { return };
        let Ok(index) = u32::try_from(c.index) else {
            return;
        };
        // A short key stands for a public one.
        let own = matches!(s.key.len(), 16 | 32) && s.key[..15] != PUBLIC_KEY;
        if c.role != 0 && own && self.channel.is_none_or(|i| index < i) {
            (self.channel, self.uplink) = (Some(index), s.uplink);
        }
    }

    fn lora(&mut self, l: &wire::LoraConfig) {
        (self.region, self.silent) = (l.region, !l.tx_enabled);
        self.hops = l.hop_limit.clamp(1, 7);
        self.modem = match l.use_preset {
            true => preset(l.preset),
            false => Modem {
                spread: l.spread.clamp(5, 12),
                bandwidth: match l.bandwidth {
                    31 => 31_250.0,
                    62 => 62_500.0,
                    200 => 203_125.0,
                    400 => 406_250.0,
                    800 => 812_500.0,
                    1600 => 1_625_000.0,
                    n => f64::from(n.clamp(7, 1_625)) * 1000.0,
                },
                coding: l.coding.clamp(5, 8),
            },
        };
    }
}

/// Meshtastic's `ModemPreset`; one we do not know counts as the slowest.
fn preset(n: u32) -> Modem {
    let (spread, bandwidth, coding) = match n {
        0 => (11, 250_000.0, 5),
        3 => (10, 250_000.0, 5),
        4 => (9, 250_000.0, 5),
        5 => (8, 250_000.0, 5),
        6 => (7, 250_000.0, 5),
        7 => (11, 125_000.0, 8),
        8 => (7, 500_000.0, 5),
        9 => (11, 500_000.0, 8),
        _ => return Modem::default(),
    };
    Modem {
        spread,
        bandwidth,
        coding,
    }
}

#[derive(Debug, PartialEq)]
pub enum BoardEvent {
    Up(About),
    Down(String),
    Packet {
        node: u32,
        payload: Vec<u8>,
    },
    /// The board did not take a packet, by its own number for the reason.
    Refused(i32),
}

/// Cuts the stream into messages; what is not one is skipped, so it finds
/// its way back after lost bytes and the board's own log lines.
#[derive(Default)]
struct Cutter(Vec<u8>);

impl Cutter {
    fn push(&mut self, bytes: &[u8]) {
        self.0.extend(bytes);
    }

    fn next(&mut self) -> Option<Vec<u8>> {
        loop {
            let Some(at) = self.0.windows(2).position(|w| w == HEAD) else {
                // Its last byte may begin the next head.
                let keep = self.0.last() == Some(&HEAD[0]);
                self.0.clear();
                if keep {
                    self.0.push(HEAD[0]);
                }
                return None;
            };
            self.0.drain(..at);
            let len = match self.0.get(2..4) {
                Some(&[a, b]) => usize::from(u16::from_be_bytes([a, b])),
                _ => return None,
            };
            if len > MAX_MESSAGE {
                self.0.drain(..2);
                continue;
            }
            if self.0.len() < 4 + len {
                return None;
            }
            let message = self.0[4..4 + len].to_vec();
            self.0.drain(..4 + len);
            return Some(message);
        }
    }
}

fn framed(m: &wire::ToRadio) -> Vec<u8> {
    let bytes = m.encode_to_vec();
    let len = u16::try_from(bytes.len()).unwrap_or(0);
    [&HEAD[..], &len.to_be_bytes(), &bytes].concat()
}

/// The conversation with a board, without the board.
struct Talk {
    cut: Cutter,
    asked: u32,
    about: About,
    ready: bool,
}

impl Talk {
    /// Starts over; the bytes ask the board about itself.
    fn hello(&mut self) -> Vec<u8> {
        self.asked = random().max(1);
        (self.about, self.ready) = (About::default(), false);
        framed(&wire::ToRadio {
            want_config_id: Some(self.asked),
            ..Default::default()
        })
    }

    fn new() -> Self {
        Self {
            cut: Cutter::default(),
            asked: 0,
            about: About::default(),
            ready: false,
        }
    }

    /// Bytes from the board: what they mean, and what to answer.
    fn hear(&mut self, bytes: &[u8]) -> (Vec<BoardEvent>, Vec<u8>) {
        let (mut events, mut answer) = (Vec::new(), Vec::new());
        self.cut.push(bytes);
        while let Some(message) = self.cut.next() {
            let Ok(m) = wire::FromRadio::decode(&message[..]) else {
                continue;
            };
            if m.rebooted == Some(true) {
                answer = self.hello();
                continue;
            }
            if let Some(i) = m.my_info {
                self.about.node = i.node;
            }
            if let Some(n) = m.node_info.filter(|n| n.node == self.about.node) {
                let known = n.position.and_then(|p| p.latitude).unwrap_or(0) != 0;
                self.about.place_known |= known;
            }
            if let Some(c) = m.config {
                if let Some(l) = &c.lora {
                    self.about.lora(l);
                }
                // On: it finds its place later, if not yet.
                self.about.place_known |= c.position.is_some_and(|p| p.fixed || p.gps_mode == 1);
            }
            if let Some(c) = &m.channel {
                self.about.channel(c);
            }
            if m.complete == Some(self.asked) {
                self.ready = true;
                events.push(BoardEvent::Up(self.about.clone()));
            }
            if let Some(q) = m.queue.filter(|q| q.result != 0 && q.packet != 0) {
                events.push(BoardEvent::Refused(q.result));
            }
            if let Some(p) = m.packet.filter(|_| self.ready)
                && let Some(d) = p.decoded.filter(|d| d.port == PORT)
                && Some(p.channel) == self.about.channel
                && p.from != self.about.node
            {
                events.push(BoardEvent::Packet {
                    node: p.from,
                    payload: d.payload,
                });
            }
        }
        (events, answer)
    }

    fn packet(&self, payload: Vec<u8>) -> Option<Vec<u8>> {
        let channel = self.about.channel.filter(|_| self.ready)?;
        Some(framed(&wire::ToRadio {
            packet: Some(wire::MeshPacket {
                to: EVERYONE,
                channel,
                decoded: Some(wire::Data {
                    port: PORT,
                    payload,
                }),
                id: random().max(1),
                hop_limit: self.about.hops,
                ..Default::default()
            }),
            ..Default::default()
        }))
    }
}

fn random() -> u32 {
    getrandom::u32().unwrap_or(1)
}

/// Where the board's events go; `wake` says so on the engine's own channel.
#[derive(Clone)]
pub struct Out {
    pub events: tokio::sync::mpsc::Sender<BoardEvent>,
    pub wake: tokio::sync::mpsc::Sender<RelayEvent>,
    pub wake_with: RelayEvent,
}

impl Out {
    fn send(&self, e: BoardEvent) -> bool {
        self.events.blocking_send(e).is_ok()
            && self.wake.blocking_send(self.wake_with.clone()).is_ok()
    }
}

/// A board in use. Dropped, its thread lets go of the port.
pub struct Board(Sender<Vec<u8>>);

impl Board {
    pub fn start(place: Place, out: Out) -> Result<Self, String> {
        let (tx, rx) = channel();
        let run = move || {
            loop {
                let why = match open(&place) {
                    Ok(mut port) => match serve(&mut *port, &rx, &out) {
                        Ok(()) => return,
                        Err(e) => e,
                    },
                    Err(e) => e,
                };
                if !out.send(BoardEvent::Down(why.to_string())) {
                    return;
                }
                // What was to be sent meanwhile is offered again later.
                let again = Instant::now() + RETRY;
                while let Some(left) = again.checked_duration_since(Instant::now()) {
                    if let Err(RecvTimeoutError::Disconnected) = rx.recv_timeout(left) {
                        return;
                    }
                }
            }
        };
        std::thread::Builder::new()
            .name("lora".into())
            .spawn(run)
            .map_err(|e| e.to_string())?;
        Ok(Self(tx))
    }

    pub fn send(&self, payload: Vec<u8>) {
        let _ = self.0.send(payload);
    }
}

/// Until the board fails, or `Ok` once nobody needs it.
fn serve(port: &mut dyn Port, rx: &Receiver<Vec<u8>>, out: &Out) -> io::Result<()> {
    let mut talk = Talk::new();
    // Wakes a sleeping board and ends whatever it was in the middle of.
    port.write_all(&[HEAD[1]; 32])?;
    std::thread::sleep(Duration::from_millis(100));
    port.write_all(&talk.hello())?;
    port.flush()?;
    let (mut asked, mut beat) = (Instant::now(), Instant::now());
    let mut buf = [0; 1024];
    loop {
        loop {
            match rx.try_recv() {
                Ok(payload) => {
                    if let Some(bytes) = talk.packet(payload) {
                        port.write_all(&bytes)?;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
        }
        if beat.elapsed() > BEAT {
            beat = Instant::now();
            port.write_all(&framed(&wire::ToRadio {
                heartbeat: Some(wire::Heartbeat {}),
                ..Default::default()
            }))?;
        }
        let n = match port.read(&mut buf) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => n,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::TimedOut
                        | io::ErrorKind::WouldBlock
                        | io::ErrorKind::Interrupted
                ) =>
            {
                0
            }
            Err(e) => return Err(e),
        };
        let was = talk.ready;
        let (events, answer) = talk.hear(&buf[..n]);
        if !answer.is_empty() {
            port.write_all(&answer)?;
        }
        if was && !talk.ready {
            asked = Instant::now();
        }
        for e in events {
            if !out.send(e) {
                return Ok(());
            }
        }
        if !talk.ready && asked.elapsed() > HELLO {
            return Err(io::Error::other("no answer from a Meshtastic board there"));
        }
    }
}

/// For the fuzzer: whatever comes from a board.
#[doc(hidden)]
pub fn fuzz_board(data: &[u8]) {
    let mut talk = Talk::new();
    talk.hello();
    for chunk in data.chunks(97) {
        for e in talk.hear(chunk).0 {
            if let BoardEvent::Up(about) = e {
                let _ = about.problem();
                assert!(about.modem.air(227) > Duration::ZERO);
            }
        }
        assert!(talk.cut.0.len() <= MAX_MESSAGE + 4 + 97);
    }
}

#[cfg(test)]
#[path = "board_tests.rs"]
pub(crate) mod tests;
