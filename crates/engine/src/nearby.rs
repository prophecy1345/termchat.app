//! ADR-091: a connection between two contacts' phones on one local network:
//! tags that name nobody, then TLS 1.3 with the keys both sides gave each
//! other inside Olm, then frames. Knows nothing about what the frames carry.

use std::collections::BTreeMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ring::signature::KeyPair;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::{AlwaysResolvesClientRawPublicKeys, Resumption};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms, ring as tls_ring};
use rustls::pki_types::{
    CertificateDer, PrivatePkcs8KeyDer, ServerName, SubjectPublicKeyInfoDer, UnixTime,
};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::server::{AlwaysResolvesServerRawPublicKeys, NoServerSessionStorage};
use rustls::sign::CertifiedKey;
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, DistinguishedName, ServerConfig,
    SignatureScheme,
};
use termchat_core::proto::{
    Ed25519Key, MAX_FRAME_BYTES, NEAR_HELLO_BYTES, NEAR_HELLO_TAGS, NearFrame, NearTag, near_hello,
    read_near_hello,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::timeout;
use tokio_rustls::{TlsAcceptor, TlsConnector, TlsStream};
use zeroize::Zeroizing;

/// Everything before the first frame: connect, tags, TLS.
const HANDSHAKE: Duration = Duration::from_secs(5);
/// Strangers' connections at once, and from one address.
const MAX_STRANGERS: usize = 8;
const MAX_PER_ADDRESS: usize = 2;
const PING_EVERY: Duration = Duration::from_secs(20);
/// Silence this long means the phone left.
const IDLE: Duration = Duration::from_secs(60);
/// What a contact may send at once, and then in a second, over all their
/// connections: the relay would pace them too. An envelope counts one, any
/// other frame a quarter, so all that waited for us fits in one burst.
const BURST: f64 = 300.0;
const PER_SECOND: f64 = 5.0;
/// Addresses tried for one phone.
pub const MAX_ADDRS: usize = 4;

/// Ties a socket, by its number, to the network a phone was found on. Without
/// it Android would call a phone on a Wi-Fi with no internet over mobile data.
/// `false`: it could not, and nothing may be sent.
pub type Bind = Arc<dyn Fn(i32) -> bool + Send + Sync>;

/// What the handshake needs to know of one contact.
#[derive(Clone)]
pub struct Peer {
    pub who: Ed25519Key,
    /// Our TLS key for them, PKCS#8.
    pub secret: Zeroizing<Vec<u8>>,
    /// Their TLS key, the only one accepted.
    pub pin: [u8; 32],
    /// The tag we show them today.
    pub show: NearTag,
    /// The tags they may show: yesterday's, today's, tomorrow's.
    pub expect: Vec<NearTag>,
}

/// Contacts that may connect now, and the day's filler for the free places.
#[derive(Default)]
pub struct Book {
    pub peers: Vec<Peer>,
    pub filler: Vec<NearTag>,
}

pub type SharedBook = Arc<Mutex<Book>>;

fn look<T>(book: &SharedBook, f: impl FnOnce(&Book) -> T) -> T {
    f(&book.lock().unwrap_or_else(PoisonError::into_inner))
}

pub enum NearEvent {
    Up {
        who: Ed25519Key,
        id: u64,
        tx: mpsc::UnboundedSender<NearFrame>,
    },
    Frame {
        who: Ed25519Key,
        id: u64,
        frame: NearFrame,
    },
    Down {
        who: Ed25519Key,
        id: u64,
    },
    /// ADR-094: a computer's own search saw a device; `from` is our address on
    /// the network it is on.
    #[cfg(not(target_os = "android"))]
    Found {
        name: String,
        addrs: Vec<SocketAddr>,
        from: IpAddr,
    },
    /// It is not announced any more.
    #[cfg(not(target_os = "android"))]
    Gone {
        name: String,
    },
    /// Our try to reach the phone called `name` is over; `known`: it was a
    /// contact, and the link is gone again.
    Over {
        name: String,
        known: bool,
    },
}

/// What each contact may still send now, and when that was counted.
pub type Pace = Arc<Mutex<BTreeMap<Ed25519Key, (f64, Instant)>>>;

/// How long to wait after `frame` from `who`.
fn pace(all: &Pace, who: Ed25519Key, frame: &NearFrame) -> Duration {
    let mut all = all.lock().unwrap_or_else(PoisonError::into_inner);
    let (left, counted) = all.entry(who).or_insert((BURST, Instant::now()));
    *left = (*left + counted.elapsed().as_secs_f64() * PER_SECOND).min(BURST);
    *counted = Instant::now();
    *left -= match frame {
        NearFrame::Envelope(_) => 1.0,
        _ => 0.25,
    };
    Duration::from_secs_f64((-*left / PER_SECOND).clamp(0.0, 30.0))
}

/// Where a link's events go; `wake` says so on the engine's own channel.
#[derive(Clone)]
pub struct Out {
    pub pace: Pace,
    pub events: mpsc::Sender<NearEvent>,
    pub wake: mpsc::Sender<crate::RelayEvent>,
    pub wake_with: crate::RelayEvent,
}

impl Out {
    async fn send(&self, ev: NearEvent) -> bool {
        self.events.send(ev).await.is_ok() && self.wake.send(self.wake_with.clone()).await.is_ok()
    }

    #[cfg(not(target_os = "android"))]
    pub fn send_from_thread(&self, ev: NearEvent) -> bool {
        self.events.blocking_send(ev).is_ok()
            && self.wake.blocking_send(self.wake_with.clone()).is_ok()
    }
}

/// A new TLS key for one contact: its PKCS#8 and public half.
pub fn new_key() -> Option<(Zeroizing<Vec<u8>>, [u8; 32])> {
    let doc = ring::signature::Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new());
    let doc = doc.ok()?;
    let pair = ring::signature::Ed25519KeyPair::from_pkcs8(doc.as_ref()).ok()?;
    let public = pair.public_key().as_ref().try_into().ok()?;
    Some((Zeroizing::new(doc.as_ref().to_vec()), public))
}

/// Only the local network: a forged announcement must not send the phone
/// out to the internet, past Tor (ADR-091, section 10).
pub fn local(ip: IpAddr) -> bool {
    // Tests have no other machine to talk to.
    if cfg!(test) && ip.is_loopback() {
        return true;
    }
    match ip {
        IpAddr::V4(v4) => v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => local(v4.into()),
            None => v6.is_unique_local() || v6.is_unicast_link_local(),
        },
    }
}

/// Accepts exactly one raw Ed25519 key (RFC 7250), on either side.
#[derive(Debug)]
struct Pin {
    spki: Vec<u8>,
    algorithms: WebPkiSupportedAlgorithms,
}

impl Pin {
    fn new(key: &[u8; 32], provider: &CryptoProvider) -> Arc<Self> {
        // SubjectPublicKeyInfo of an Ed25519 key (RFC 8410): a fixed head, then the key.
        const HEAD: [u8; 12] = [
            0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
        ];
        Arc::new(Self {
            spki: [&HEAD[..], key].concat(),
            algorithms: provider.signature_verification_algorithms,
        })
    }

    fn check(&self, shown: &CertificateDer<'_>) -> Result<(), rustls::Error> {
        match shown.as_ref() == self.spki {
            true => Ok(()),
            false => Err(CertificateError::ApplicationVerificationFailure.into()),
        }
    }

    fn signed(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let key = SubjectPublicKeyInfoDer::from(cert.as_ref());
        rustls::crypto::verify_tls13_signature_with_raw_key(message, &key, dss, &self.algorithms)
    }
}

/// Never reached: only TLS 1.3 is on.
fn no_tls12() -> rustls::Error {
    rustls::Error::General("TLS 1.2 is off".into())
}

impl ServerCertVerifier for Pin {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        self.check(end_entity)
            .map(|()| ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(no_tls12())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.signed(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }

    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

impl ClientCertVerifier for Pin {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        self.check(end_entity)
            .map(|()| ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(no_tls12())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.signed(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }

    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

/// Our key for `peer`, as TLS shows it.
fn our_key(peer: &Peer) -> Result<Arc<CertifiedKey>, rustls::Error> {
    let key = tls_ring::sign::any_eddsa_type(&PrivatePkcs8KeyDer::from(&peer.secret[..]))?;
    let public = key
        .public_key()
        .ok_or(rustls::Error::NoCertificatesPresented)?;
    let shown = CertificateDer::from(public.as_ref().to_vec());
    Ok(Arc::new(CertifiedKey::new(vec![shown], key)))
}

fn server_config(peer: &Peer) -> Result<Arc<ServerConfig>, rustls::Error> {
    let provider = Arc::new(tls_ring::default_provider());
    let pin = Pin::new(&peer.pin, &provider);
    let mut config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_client_cert_verifier(pin)
        .with_cert_resolver(Arc::new(AlwaysResolvesServerRawPublicKeys::new(our_key(
            peer,
        )?)));
    // Every connection proves both keys anew.
    config.session_storage = Arc::new(NoServerSessionStorage {});
    config.send_tls13_tickets = 0;
    Ok(Arc::new(config))
}

fn client_config(peer: &Peer) -> Result<Arc<ClientConfig>, rustls::Error> {
    let provider = Arc::new(tls_ring::default_provider());
    let pin = Pin::new(&peer.pin, &provider);
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(pin)
        .with_client_cert_resolver(Arc::new(AlwaysResolvesClientRawPublicKeys::new(our_key(
            peer,
        )?)));
    config.resumption = Resumption::disabled();
    config.enable_sni = false;
    Ok(Arc::new(config))
}

fn no() -> io::Error {
    io::ErrorKind::ConnectionRefused.into()
}

/// The other phone came to us: which contact shows a tag, then TLS as theirs.
async fn answer(
    mut stream: TcpStream,
    book: &SharedBook,
) -> io::Result<(Ed25519Key, TlsStream<TcpStream>)> {
    let mut hello = [0; NEAR_HELLO_BYTES];
    stream.read_exact(&mut hello).await?;
    let tags = read_near_hello(&hello).map_err(|_| no())?;
    let found = look(book, |b| {
        tags.iter().enumerate().find_map(|(n, tag)| {
            let peer = b.peers.iter().find(|p| p.expect.contains(tag))?;
            Some((u8::try_from(n).ok()?, peer.clone()))
        })
    });
    let (n, peer) = found.ok_or_else(no)?;
    stream.write_all(&[n]).await?;
    let config = server_config(&peer).map_err(io::Error::other)?;
    let tls = TlsAcceptor::from(config).accept(stream).await?;
    Ok((peer.who, tls.into()))
}

/// Keys of no one: nobody holds the other half of the pin.
fn nobody() -> Option<Peer> {
    let ((secret, _), (_, pin)) = (new_key()?, new_key()?);
    Some(Peer {
        who: [0; 32],
        secret,
        pin,
        show: [0; 16],
        expect: Vec::new(),
    })
}

/// We come to the phone at `addr`, showing `peers` (at most a hello's worth).
async fn call(
    addr: SocketAddr,
    bind: Option<&Bind>,
    from: Option<IpAddr>,
    peers: &[Peer],
    filler: &[NearTag],
) -> io::Result<(Ed25519Key, TlsStream<TcpStream>)> {
    let socket = match addr {
        SocketAddr::V4(_) => TcpSocket::new_v4()?,
        SocketAddr::V6(_) => TcpSocket::new_v6()?,
    };
    #[cfg(unix)]
    if bind.is_some_and(|bind| !bind(std::os::fd::AsRawFd::as_raw_fd(&socket))) {
        return Err(no());
    }
    #[cfg(not(unix))]
    let _ = bind;
    // ADR-094: not from the address of a VPN.
    if let Some(ip) = from {
        socket.bind((ip, 0).into())?;
    }
    let mut stream = socket.connect(addr).await?;
    let mut places: Vec<(NearTag, Option<&Peer>)> = (peers.iter().map(|p| (p.show, Some(p))))
        .chain(filler.iter().map(|t| (*t, None)))
        .take(NEAR_HELLO_TAGS)
        .collect();
    // A fresh order each time, so a place says nothing.
    for i in (1..places.len()).rev() {
        let other = getrandom::u32().map_err(io::Error::other)? as usize % (i + 1);
        places.swap(i, other);
    }
    let mut tags = [[0; 16]; NEAR_HELLO_TAGS];
    if places.len() != tags.len() {
        return Err(no());
    }
    (tags.iter_mut().zip(&places)).for_each(|(to, (tag, _))| *to = *tag);
    let nobody = nobody().ok_or_else(no)?;
    stream.write_all(&near_hello(&tags)).await?;
    let n = usize::from(stream.read_u8().await?);
    let (_, known) = places.get(n).ok_or_else(no)?;
    // A stranger who picks filler gets the same TLS as one who picks a
    // contact's tag, or picking each would count the contacts.
    let config = client_config(known.unwrap_or(&nobody)).map_err(io::Error::other)?;
    let name = ServerName::IpAddress(addr.ip().into());
    let tls = TlsConnector::from(config).connect(name, stream).await?;
    let peer = known.ok_or_else(no)?;
    Ok((peer.who, tls.into()))
}

/// Frames both ways until either side stops.
async fn talk(who: Ed25519Key, stream: TlsStream<TcpStream>, out: &Out) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let (tx, mut frames) = mpsc::unbounded_channel();
    if !out.send(NearEvent::Up { who, id, tx }).await {
        return;
    }
    let (mut from, mut to) = tokio::io::split(stream);
    let read = async {
        while let Ok(Ok(frame)) = timeout(IDLE, read_frame(&mut from)).await {
            // Even an empty sleep waits for the timer: 15 ms on Windows.
            let wait = pace(&out.pace, who, &frame);
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
            if frame != NearFrame::Ping && !out.send(NearEvent::Frame { who, id, frame }).await {
                return;
            }
        }
    };
    let write = async {
        loop {
            let frame = match timeout(PING_EVERY, frames.recv()).await {
                Ok(Some(frame)) => frame,
                // The engine let go of the link.
                Ok(None) => return,
                Err(_) => NearFrame::Ping,
            };
            // A phone that left takes no bytes: do not wait for TCP to notice.
            let sent = timeout(IDLE, write_frame(&mut to, &frame)).await;
            if !matches!(sent, Ok(Ok(()))) {
                return;
            }
        }
    };
    tokio::select! {
        () = read => {}
        () = write => {}
    }
    out.send(NearEvent::Down { who, id }).await;
}

async fn read_frame(from: &mut (impl AsyncRead + Unpin)) -> io::Result<NearFrame> {
    let len = from.read_u32().await? as usize;
    if len > MAX_FRAME_BYTES {
        return Err(no());
    }
    let mut bytes = vec![0; len];
    from.read_exact(&mut bytes).await?;
    NearFrame::decode(&bytes).map_err(|_| no())
}

async fn write_frame(to: &mut (impl AsyncWrite + Unpin), frame: &NearFrame) -> io::Result<()> {
    let bytes = frame.encode();
    let len = u32::try_from(bytes.len()).map_err(io::Error::other)?;
    to.write_all(&[&len.to_be_bytes()[..], &bytes].concat())
        .await?;
    to.flush().await
}

/// Strangers' connections in progress, by address.
type Strangers = Arc<Mutex<BTreeMap<IpAddr, usize>>>;

struct Place(Strangers, IpAddr);

impl Place {
    fn take(all: &Strangers, ip: IpAddr) -> Option<Self> {
        let mut map = all.lock().unwrap_or_else(PoisonError::into_inner);
        let from = map.get(&ip).copied().unwrap_or(0);
        if map.values().sum::<usize>() >= MAX_STRANGERS || from >= MAX_PER_ADDRESS {
            return None;
        }
        map.insert(ip, from + 1);
        Some(Self(Arc::clone(all), ip))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut map = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(n) = map.get_mut(&self.1) {
            *n -= 1;
            if *n == 0 {
                map.remove(&self.1);
            }
        }
    }
}

/// Takes connections until aborted, and its connections end with it.
pub async fn listen(listener: TcpListener, book: SharedBook, out: Out) {
    let strangers = Strangers::default();
    let mut tasks = JoinSet::new();
    loop {
        while tasks.try_join_next().is_some() {}
        let Ok((stream, from)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_millis(200)).await;
            continue;
        };
        let place = Place::take(&strangers, from.ip()).filter(|_| local(from.ip()));
        // ADR-094: a computer is on networks where it did not announce itself.
        #[cfg(not(target_os = "android"))]
        let place = place.filter(|_| {
            let here = stream.local_addr();
            here.is_ok_and(|a| crate::mdns::ours(a.ip()))
        });
        let Some(place) = place else { continue };
        let (book, out) = (Arc::clone(&book), out.clone());
        tasks.spawn(async move {
            let known = timeout(HANDSHAKE, answer(stream, &book)).await;
            drop(place);
            if let Ok(Ok((who, stream))) = known {
                talk(who, stream, &out).await;
            }
        });
    }
}

/// Where a phone was found.
#[derive(Clone)]
pub struct Spot {
    pub addrs: Vec<SocketAddr>,
    pub bind: Option<Bind>,
    /// Our own address to call from.
    pub from: Option<IpAddr>,
}

/// One try to reach the phone `name`; the peers shown start at `turn`, without
/// those in `skip`. With none left it does not call.
pub async fn dial(
    name: String,
    spot: Spot,
    book: SharedBook,
    turn: usize,
    skip: Vec<Ed25519Key>,
    out: Out,
) {
    let (peers, filler) = look(&book, |b| {
        let all: Vec<&Peer> = b.peers.iter().filter(|p| !skip.contains(&p.who)).collect();
        let shown = all.iter().cycle().skip(turn % all.len().max(1));
        let shown: Vec<Peer> = shown
            .take(all.len().min(NEAR_HELLO_TAGS))
            .map(|p| (*p).clone())
            .collect();
        (shown, b.filler.clone())
    });
    let mut known = false;
    let addrs = if peers.is_empty() {
        Vec::new()
    } else {
        spot.addrs
    };
    for addr in addrs {
        let call = call(addr, spot.bind.as_ref(), spot.from, &peers, &filler);
        if let Ok(Ok((who, stream))) = timeout(HANDSHAKE, call).await {
            known = true;
            talk(who, stream, &out).await;
            break;
        }
    }
    out.send(NearEvent::Over { name, known }).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two() -> (Peer, Peer) {
        let (a, b) = (new_key().unwrap(), new_key().unwrap());
        let peer = |who, secret, pin, show, expect| Peer {
            who: [who; 32],
            secret,
            pin,
            show: [show; 16],
            expect: vec![[expect; 16]],
        };
        // What alice knows of bob, and bob of alice.
        (peer(2, a.0, b.1, 10, 20), peer(1, b.0, a.1, 20, 10))
    }

    fn filler() -> Vec<NearTag> {
        (100..100 + NEAR_HELLO_TAGS as u8)
            .map(|n| [n; 16])
            .collect()
    }

    async fn meet(alice: Peer, bob: Peer) -> (io::Result<Ed25519Key>, io::Result<Ed25519Key>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let book = Arc::new(Mutex::new(Book {
            peers: vec![bob],
            filler: filler(),
        }));
        let server = async {
            let (stream, _) = listener.accept().await.unwrap();
            let (who, mut tls) = answer(stream, &book).await?;
            tls.write_all(b"!").await?;
            tls.flush().await?;
            Ok(who)
        };
        let client = async {
            let (who, mut tls) = call(addr, None, None, &[alice], &filler()).await?;
            // Under TLS 1.3 the client hears only here that it was refused.
            tls.read_u8().await?;
            Ok(who)
        };
        let both = async { tokio::join!(client, server) };
        timeout(HANDSHAKE, both).await.unwrap()
    }

    #[tokio::test]
    async fn contacts_meet_and_strangers_do_not() {
        let (alice, bob) = two();
        let (a, b) = meet(alice.clone(), bob.clone()).await;
        assert_eq!((a.unwrap(), b.unwrap()), ([2; 32], [1; 32]));

        // An overheard tag without the key behind it: nobody gets through.
        let mut thief = alice.clone();
        thief.secret = new_key().unwrap().0;
        let (a, b) = meet(thief, bob.clone()).await;
        assert!(a.is_err() && b.is_err());
        // Someone answers in bob's place.
        let mut fake = bob.clone();
        fake.secret = new_key().unwrap().0;
        let (a, b) = meet(alice.clone(), fake).await;
        assert!(a.is_err() && b.is_err());
        // The right key and a tag of another day.
        let mut late = alice.clone();
        late.show = [11; 16];
        let (a, b) = meet(late, bob).await;
        assert!(a.is_err() && b.is_err());
    }

    /// What goes before TLS: always as long, the day's filler in every free
    /// place, and one byte back at most.
    #[tokio::test]
    async fn the_hello_hides_how_many_contacts_there_are() {
        let (alice, _) = two();
        let mut seen = Vec::new();
        for peers in [vec![], vec![alice.clone()], vec![alice.clone(); 70]] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let server = async {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut hello = vec![0; NEAR_HELLO_BYTES];
                stream.read_exact(&mut hello).await.unwrap();
                drop(stream);
                hello
            };
            let filler = filler();
            let (refused, hello) = tokio::join!(call(addr, None, None, &peers, &filler), server);
            assert!(refused.is_err());
            let tags = read_near_hello(&hello).unwrap();
            let filled = tags.iter().filter(|t| filler.contains(t)).count();
            assert_eq!(filled, NEAR_HELLO_TAGS.saturating_sub(peers.len()));
            seen.push(hello.len());
        }
        assert_eq!(seen, [NEAR_HELLO_BYTES; 3]);
    }

    /// A contact who sends without end is held to the pace, also with a new
    /// connection for every burst.
    #[tokio::test]
    async fn frames_are_paced_over_all_connections() {
        let (alice, bob) = two();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let book = Arc::new(Mutex::new(Book {
            peers: vec![bob],
            filler: filler(),
        }));
        let (events, mut heard) = mpsc::channel(4096);
        let (wake, _woken) = mpsc::channel(4096);
        let nowhere = crate::engine::Link {
            who: [0; 32],
            relay: String::new(),
        };
        let out = Out {
            pace: Pace::default(),
            events,
            wake,
            wake_with: (nowhere, crate::Event::Nearby),
        };
        tokio::spawn(listen(listener, book, out));
        let start = Instant::now();
        let have = NearFrame::Have(Vec::new());
        for _ in 0..4 {
            let alone = std::slice::from_ref(&alice);
            let (_, mut tls) = call(addr, None, None, alone, &filler()).await.unwrap();
            for _ in 0..600 {
                write_frame(&mut tls, &have).await.unwrap();
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        let mut frames = 0;
        while let Ok(ev) = heard.try_recv() {
            frames += u32::from(matches!(ev, NearEvent::Frame { .. }));
        }
        let most = (BURST + PER_SECOND * (start.elapsed().as_secs_f64() + 1.0)) * 4.0;
        assert!(
            (1200.0..=most).contains(&f64::from(frames)),
            "{frames} of {most}"
        );
        // An envelope costs more than a word about them.
        let all = Pace::default();
        let envelope = NearFrame::Envelope(termchat_core::proto::Envelope {
            version: 2,
            olm_type: 1,
            body: Vec::new(),
        });
        for _ in 0..BURST as u32 {
            assert_eq!(pace(&all, [1; 32], &envelope), Duration::ZERO);
        }
        assert!(pace(&all, [1; 32], &envelope) > Duration::ZERO);
        assert_eq!(pace(&all, [2; 32], &envelope), Duration::ZERO);
    }

    /// A stranger answers with place `n` of our sorted tags; whether TLS begins.
    async fn tls_begins_at(n: usize, contact: Peer) -> bool {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let stranger = async {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut hello = [0; NEAR_HELLO_BYTES];
            stream.read_exact(&mut hello).await.unwrap();
            let tags = read_near_hello(&hello).unwrap();
            let mut sorted = tags;
            sorted.sort_unstable();
            let place = tags.iter().position(|t| *t == sorted[n]).unwrap();
            stream.write_all(&[place as u8]).await.unwrap();
            stream.read_u8().await.is_ok()
        };
        let (contact, filler) = ([contact], filler());
        let (refused, begins) = tokio::join!(call(addr, None, None, &contact, &filler), stranger);
        assert!(refused.is_err());
        begins
    }

    #[tokio::test]
    async fn filler_and_contacts_look_alike_to_a_stranger() {
        let (alice, _) = two();
        for n in 0..NEAR_HELLO_TAGS {
            assert!(tls_begins_at(n, alice.clone()).await, "place {n}");
        }
    }

    /// Android could not tie the socket to the network: nothing is sent.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_unbound_socket_does_not_connect() {
        let (alice, _) = two();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let bind: Bind = Arc::new(|_| false);
        let called = call(addr, Some(&bind), None, &[alice], &filler()).await;
        assert!(called.is_err());
        let came = timeout(Duration::from_millis(200), listener.accept()).await;
        assert!(came.is_err(), "it connected anyway");
    }

    #[test]
    fn only_local_addresses_and_few_strangers() {
        for ip in [
            "192.168.43.1",
            "10.0.0.7",
            "172.16.3.4",
            "169.254.1.1",
            "fe80::1",
            "fd00::7",
            "::ffff:192.168.1.2",
        ] {
            assert!(local(ip.parse().unwrap()), "{ip}");
        }
        for ip in [
            "8.8.8.8",
            "172.32.0.1",
            "100.64.0.1",
            "0.0.0.0",
            "224.0.0.251",
            "2001:4860::1",
            "ff02::fb",
            "::",
            "::ffff:8.8.8.8",
        ] {
            assert!(!local(ip.parse().unwrap()), "{ip}");
        }
        let all = Strangers::default();
        let ip = |n: u8| IpAddr::from([10, 0, 0, n]);
        let mut held: Vec<_> = (0..MAX_PER_ADDRESS)
            .map(|_| Place::take(&all, ip(0)).unwrap())
            .collect();
        assert!(Place::take(&all, ip(0)).is_none());
        held.pop();
        assert!(Place::take(&all, ip(0)).is_some(), "a place comes back");
        held.extend((1..MAX_STRANGERS as u8).map(|n| Place::take(&all, ip(n)).unwrap()));
        assert!(Place::take(&all, ip(99)).is_none());
        drop(held);
        assert!(all.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn frames_are_bounded() {
        let mut wire = Vec::new();
        write_frame(&mut wire, &NearFrame::Ping).await.unwrap();
        assert_eq!(read_frame(&mut &wire[..]).await.unwrap(), NearFrame::Ping);
        let huge = u32::MAX.to_be_bytes();
        assert!(read_frame(&mut &huge[..]).await.is_err());
        assert!(read_frame(&mut &[0, 0, 0, 1, 9][..]).await.is_err());
        assert!(read_frame(&mut &wire[..3]).await.is_err());
    }
}
