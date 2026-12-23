//! ADR-095: what a board says, byte for byte as Meshtastic's own library
//! writes it (protobufs of 2.7), and a port that breaks in every way.

use super::*;
use std::net::TcpListener;

fn bytes(hex: &str) -> Vec<u8> {
    let digit = |n: usize| u8::from_str_radix(&hex[n..n + 2], 16).unwrap();
    (0..hex.len()).step_by(2).map(digit).collect()
}

fn frame(hex: &str) -> Vec<u8> {
    let b = bytes(hex);
    [&HEAD[..], &(b.len() as u16).to_be_bytes(), &b].concat()
}

const MY_INFO: &str = "1a0c08d487cb8d0a400358f8eb01";
const NODE_HERE: &str =
    "222408d487cb8d0a120b120954657374206e6f64651a0a0d0092fe1e15805203f8250000f040";
const NODE_OTHER: &str = "220d08c4e68889011a050d01000000";
const LORA: &str = "2a0e320c0801380340034801501b6801";
const LORA_CUSTOM: &str = "2a0e320c183e20092806380140054801";
const GPS: &str = "2a0712050884076801";
const CH_PUBLIC: &str = "520b12071201011a0263301801";
const CH_WELL_KNOWN: &str = "521a12161210d4f1bb3a20290759f0bcffabcf4e69021a0263301801";
const CH_OWN: &str =
    "522c0801122612200102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f201a0263311802";
const CH_UPLINK: &str = "521e0801121812100102030405060708090a0b0c0d0e0f101a02633128011802";
const CH_OFF: &str =
    "522a080212261220090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f2021222324252627281a026332";
const REBOOTED: &str = "4001";
const PACKET: &str = "12360d4433221115ffffffff1801220c088002120568656c6c6f480135665500003d804d2b6b450000c8404802609fffffffffffffffff01";
const PACKET_TEXT: &str = "12350d4433221115ffffffff1801220b0801120568656c6c6f480135665500003d804d2b6b450000c8404802609fffffffffffffffff01";
const PACKET_CH0: &str = "12340d4433221115ffffffff220c088002120568656c6c6f480135665500003d804d2b6b450000c8404802609fffffffffffffffff01";
const PACKET_OWN: &str = "12360dd4c3b2a115ffffffff1801220c088002120568656c6c6f480135665500003d804d2b6b450000c8404802609fffffffffffffffff01";
const QUEUE_BAD: &str = "5a06080710102009";
const LOG: &str = "32060a04626f6f74";
const TO_PACKET: &str = "0a1a15ffffffff1801220a088002120568656c6c6f35040302014803";
const TO_WANT: &str = "184d";
const TO_BEAT: &str = "3a00";

/// A talk that asked with number 77, and what the board said so far.
fn talk(said: &[&str]) -> (Talk, Vec<BoardEvent>) {
    let mut t = Talk::new();
    t.hello();
    t.asked = 77;
    let mut events = Vec::new();
    for hex in said.iter().chain(&["384d"]) {
        events.extend(t.hear(&frame(hex)).0);
    }
    (t, events)
}

fn about(said: &[&str]) -> About {
    match talk(said).1.pop() {
        Some(BoardEvent::Up(a)) => a,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_place_is_a_port_or_an_address() {
    let usb = |s: &str| Ok(Place::Usb(s.into()));
    let tcp = |s: &str, port| Ok(Place::Tcp(s.into(), port));
    assert_eq!(Place::parse(" /dev/ttyUSB0 "), usb("/dev/ttyUSB0"));
    assert_eq!(Place::parse("COM3"), usb("COM3"));
    assert_eq!(Place::parse("com12"), usb("com12"));
    assert_eq!(Place::parse("192.168.1.7"), tcp("192.168.1.7", 4403));
    assert_eq!(Place::parse("127.0.0.1:5000"), tcp("127.0.0.1", 5000));
    assert_eq!(
        Place::parse("meshtastic.local"),
        tcp("meshtastic.local", 4403)
    );
    assert_eq!(Place::parse("com"), tcp("com", 4403));
    assert_eq!(Place::parse("::1"), tcp("::1", 4403));
    // Audit 2026-12-23, finding 9: a letter across the third byte.
    for bad in [
        "",
        " ",
        "плата.local",
        "aé",
        "a b",
        "host:99999",
        "host:",
        "日本",
        "a/b",
    ] {
        assert!(Place::parse(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn the_board_is_asked_and_told_in_its_own_words() {
    let (t, _) = talk(&[MY_INFO, LORA, CH_PUBLIC, CH_OWN]);
    let ours = t.packet(b"hello".to_vec()).unwrap();
    // All but the number, which is random.
    let (want, id) = (frame(TO_PACKET), "3504030201");
    let at = TO_PACKET.find(id).unwrap() / 2 + 4;
    assert_eq!(ours.len(), want.len());
    assert_eq!(ours[..=at], want[..=at]);
    assert_eq!(ours[at + 5..], want[at + 5..]);
    let mut t = Talk::new();
    let hello = t.hello();
    let asked = wire::ToRadio {
        want_config_id: Some(77),
        ..Default::default()
    };
    assert_eq!(framed(&asked), frame(TO_WANT));
    assert_eq!(
        hello[..5],
        frame(TO_WANT)[..5]
            .iter()
            .copied()
            .enumerate()
            .map(|(n, b)| if n == 3 { hello[3] } else { b })
            .collect::<Vec<_>>()[..]
    );
    let beat = wire::ToRadio {
        heartbeat: Some(wire::Heartbeat {}),
        ..Default::default()
    };
    assert_eq!(framed(&beat), frame(TO_BEAT));
}

#[test]
fn only_a_channel_with_a_key_of_its_own_is_used() {
    let a = about(&[MY_INFO, LORA, CH_PUBLIC, CH_OWN, CH_OFF]);
    assert_eq!(
        (a.node, a.channel, a.problem()),
        (0xa1b2_c3d4, Some(1), None)
    );
    assert!(!a.uplink && !a.place_known);
    assert_eq!((a.modem.spread, a.modem.coding, a.hops), (11, 5, 3));
    let a = about(&[MY_INFO, LORA, CH_PUBLIC, CH_UPLINK]);
    assert!(a.uplink && a.problem().is_none());
    for public in [
        &[MY_INFO, LORA, CH_PUBLIC][..],
        &[MY_INFO, LORA, CH_WELL_KNOWN],
        &[MY_INFO, LORA, CH_PUBLIC, CH_OFF],
        &[MY_INFO, LORA],
    ] {
        let (t, events) = talk(public);
        let Some(BoardEvent::Up(a)) = events.last() else {
            panic!("{events:?}");
        };
        assert!(a.problem().unwrap().contains("public"), "{a:?}");
        assert_eq!(t.packet(vec![1]), None, "it would go out in public");
    }
    // Nothing without a region: the law is not known.
    let a = about(&[MY_INFO, CH_OWN]);
    assert!(a.problem().unwrap().contains("region"));
    let a = about(&[MY_INFO, LORA_CUSTOM, CH_OWN]);
    assert_eq!((a.modem.spread, a.modem.coding), (9, 6));
    assert_eq!(a.modem.bandwidth, 62_500.0);
}

#[test]
fn a_board_that_knows_its_place_is_noticed() {
    assert!(about(&[MY_INFO, NODE_HERE, LORA, CH_OWN]).place_known);
    assert!(about(&[MY_INFO, GPS, LORA, CH_OWN]).place_known);
    assert!(!about(&[MY_INFO, NODE_OTHER, LORA, CH_OWN]).place_known);
}

#[test]
fn only_our_packets_on_our_channel_come_through() {
    let (mut t, _) = talk(&[MY_INFO, LORA, CH_PUBLIC, CH_OWN]);
    let packet = BoardEvent::Packet {
        node: 0x1122_3344,
        payload: b"hello".to_vec(),
    };
    assert_eq!(t.hear(&frame(PACKET)).0, [packet]);
    for other in [PACKET_TEXT, PACKET_CH0, PACKET_OWN, LOG] {
        assert_eq!(t.hear(&frame(other)).0, [], "{other}");
    }
    assert_eq!(t.hear(&frame(QUEUE_BAD)).0, [BoardEvent::Refused(7)]);
    // After a restart it is asked again, and nothing goes before it answers.
    let (events, answer) = t.hear(&frame(REBOOTED));
    assert!(events.is_empty() && !answer.is_empty());
    assert_eq!(t.packet(vec![1]), None);
    assert_eq!(t.hear(&frame(PACKET)).0, []);
}

/// Bytes one by one, log lines and junk in between, a cut message.
#[test]
fn the_stream_finds_its_way_back() {
    let junk = [
        &b"INFO | boot\r\n"[..],
        &[0x94],
        &[0x94, 0xC3, 0xFF, 0xFF],
        &[0x94, 0x94],
    ];
    for junk in junk {
        let (mut t, _) = talk(&[MY_INFO, LORA, CH_PUBLIC, CH_OWN]);
        let stream = [junk, &frame(PACKET), junk, &frame(PACKET)].concat();
        let mut events = Vec::new();
        for b in stream {
            events.extend(t.hear(&[b]).0);
        }
        assert_eq!(events.len(), 2, "{junk:?}");
    }
    // Endless junk is not kept.
    let mut cut = Cutter::default();
    for _ in 0..1000 {
        cut.push(&[0x94; 1000]);
        assert_eq!(cut.next(), None);
        assert!(cut.0.len() <= MAX_MESSAGE + 4);
    }
    for n in 0..2000u32 {
        let noise: Vec<u8> = (0..n % 700)
            .map(|k| (n.wrapping_mul(k * k + 7) >> 3) as u8)
            .collect();
        fuzz_board(&noise);
        fuzz_board(&[&frame(MY_INFO)[..], &noise, &frame(CH_OWN)].concat());
    }
}

fn out() -> (Out, tokio::sync::mpsc::Receiver<BoardEvent>) {
    let (events, heard) = tokio::sync::mpsc::channel(256);
    let (wake, mut woken) = tokio::sync::mpsc::channel(256);
    std::thread::spawn(move || while woken.blocking_recv().is_some() {});
    let nowhere = crate::engine::Link {
        who: [0; 32],
        relay: String::new(),
    };
    let wake_with = (nowhere, crate::Event::Nearby);
    (
        Out {
            events,
            wake,
            wake_with,
        },
        heard,
    )
}

/// A board over any port: says hello, brings one packet, takes one.
fn play(port: &mut dyn Port, seen: &mut Vec<u8>) {
    let mut buf = [0; 1024];
    let mut asked = None;
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until {
        match port.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => seen.extend(&buf[..n]),
            Err(_) => {}
        }
        let mut cut = Cutter(seen.clone());
        while let Some(m) = cut.next() {
            let m = wire::ToRadio::decode(&m[..]).unwrap();
            if m.packet.is_some() {
                return;
            }
            if m.want_config_id.is_some() && asked.is_none() {
                asked = m.want_config_id;
                for hex in [MY_INFO, LORA, CH_OWN] {
                    port.write_all(&frame(hex)).unwrap();
                }
                let done = wire::FromRadio {
                    complete: asked,
                    ..Default::default()
                };
                let b = done.encode_to_vec();
                let len = (b.len() as u16).to_be_bytes();
                port.write_all(&[&HEAD[..], &len, &b].concat()).unwrap();
                port.write_all(&frame(PACKET)).unwrap();
            }
        }
    }
    panic!("nothing came to the board");
}

fn meets(place: Place, mut port: Box<dyn Port>) {
    let (out, mut heard) = out();
    let board = Board::start(place, out).unwrap();
    let playing = std::thread::spawn(move || play(&mut *port, &mut Vec::new()));
    assert!(matches!(heard.blocking_recv(), Some(BoardEvent::Up(a)) if a.problem().is_none()));
    assert!(
        matches!(heard.blocking_recv(), Some(BoardEvent::Packet { payload, .. }) if payload == b"hello")
    );
    board.send(b"answer".to_vec());
    playing.join().unwrap();
    // The board is gone: we say so, and try again.
    assert!(matches!(heard.blocking_recv(), Some(BoardEvent::Down(_))));
    drop(board);
}

#[test]
fn a_board_over_tcp() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let accepted = std::thread::spawn(move || {
        let (s, _) = listener.accept().unwrap();
        s.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        s
    });
    struct Late(
        Option<std::thread::JoinHandle<TcpStream>>,
        Option<TcpStream>,
    );
    impl Late {
        fn get(&mut self) -> &mut TcpStream {
            if let Some(t) = self.0.take() {
                self.1 = Some(t.join().unwrap());
            }
            self.1.as_mut().unwrap()
        }
    }
    impl Read for Late {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.get().read(buf)
        }
    }
    impl Write for Late {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.get().write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let place = Place::parse(&format!("127.0.0.1:{port}")).unwrap();
    meets(place, Box::new(Late(Some(accepted), None)));
}

/// The USB path, over a pseudo-terminal.
#[cfg(unix)]
#[test]
fn a_board_over_a_serial_port() {
    use serialport::SerialPort;
    let (mut here, there) = serialport::TTYPort::pair().unwrap();
    here.set_timeout(Duration::from_millis(50)).unwrap();
    let path = there.name().unwrap();
    drop(there);
    meets(Place::Usb(path), Box::new(here));
}

#[test]
fn no_board_and_no_public_address() {
    let (out, mut heard) = out();
    let _board = Board::start(Place::Usb("/dev/no-such-port".into()), out).unwrap();
    assert!(matches!(heard.blocking_recv(), Some(BoardEvent::Down(_))));
    for ip in ["8.8.8.8", "100.64.0.1", "2001:4860::1"] {
        let e = open(&Place::Tcp(ip.into(), 4403)).err().unwrap();
        assert!(e.to_string().contains("local network"), "{ip}: {e}");
    }
}

/// `AdminMessage` with a region, and with a channel of its own, as
/// Meshtastic's library writes them. The app itself never sends one.
const ADMIN_LORA: &str = "92020a32080801380340034801";
const ADMIN_CHANNEL: &str = "8a022c122812200102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f201a046465636b1801";

/// Gives two simulated boards a region and a channel, and stands between
/// each and the app: what one puts on the air goes to the other. The
/// addresses for the app.
pub(crate) fn mesh(at: &[String]) -> Vec<String> {
    const ADMIN: u32 = 6;
    const SIMULATOR: u32 = 69;
    let connect = |at: &String| {
        for _ in 0..60 {
            if let Ok(s) = TcpStream::connect(at) {
                return s;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        panic!("no meshtasticd at {at}");
    };
    let to = |port, node, payload: Vec<u8>| {
        framed(&wire::ToRadio {
            packet: Some(wire::MeshPacket {
                to: node,
                decoded: Some(wire::Data { port, payload }),
                id: random().max(1),
                ..Default::default()
            }),
            ..Default::default()
        })
    };
    for at in at {
        for admin in [ADMIN_LORA, ADMIN_CHANNEL] {
            let mut s = connect(at);
            let mut t = Talk::new();
            s.write_all(&t.hello()).unwrap();
            let mut buf = [0; 1024];
            while !t.ready {
                let n = s.read(&mut buf).unwrap();
                t.hear(&buf[..n]);
            }
            s.write_all(&to(ADMIN, t.about.node, bytes(admin))).unwrap();
            // It may restart for it.
            std::thread::sleep(Duration::from_secs(12));
        }
    }
    let boards: Vec<TcpStream> = at.iter().map(connect).collect();
    let listeners: Vec<TcpListener> = (0..at.len())
        .map(|_| TcpListener::bind("127.0.0.1:0").unwrap())
        .collect();
    let places = listeners
        .iter()
        .map(|l| l.local_addr().unwrap().to_string());
    let places = places.collect();
    for (n, listener) in listeners.into_iter().enumerate() {
        let mut from = boards[n].try_clone().unwrap();
        let mut board = boards[n].try_clone().unwrap();
        let mut other = boards[1 - n].try_clone().unwrap();
        std::thread::spawn(move || {
            let (mut app, _) = listener.accept().unwrap();
            let mut app_in = app.try_clone().unwrap();
            std::thread::spawn(move || io::copy(&mut app_in, &mut board));
            let mut cut = Cutter::default();
            let mut buf = [0; 4096];
            loop {
                let len = from.read(&mut buf).unwrap_or(0);
                if len == 0 {
                    return;
                }
                cut.push(&buf[..len]);
                while let Some(m) = cut.next() {
                    let message = wire::FromRadio::decode(&m[..]).unwrap();
                    let air = message.packet.as_ref().and_then(|p| p.decoded.as_ref());
                    if air.is_some_and(|d| d.port == SIMULATOR) {
                        // `FromRadio.packet` is field 2, `ToRadio.packet` 1:
                        // the packet itself, with fields we do not know.
                        let packet = field(&m, 2);
                        let mut bytes = vec![0x0a];
                        prost::encoding::encode_varint(packet.len() as u64, &mut bytes);
                        bytes.extend(packet);
                        let head = (bytes.len() as u16).to_be_bytes();
                        let _ = other.write_all(&[&HEAD[..], &head, &bytes].concat());
                    } else {
                        let head = (m.len() as u16).to_be_bytes();
                        let _ = app.write_all(&[&HEAD[..], &head, &m].concat());
                    }
                }
            }
        });
    }
    places
}

/// The bytes of length-delimited field `tag` of a message.
fn field(message: &[u8], tag: u32) -> Vec<u8> {
    use prost::encoding::{DecodeContext, WireType, decode_key, decode_varint, skip_field};
    let mut b = message;
    while !b.is_empty() {
        let (t, w) = decode_key(&mut b).unwrap();
        if t == tag && w == WireType::LengthDelimited {
            let len = decode_varint(&mut b).unwrap() as usize;
            return b[..len].to_vec();
        }
        skip_field(w, t, &mut b, DecodeContext::default()).unwrap();
    }
    panic!("no field {tag}");
}
