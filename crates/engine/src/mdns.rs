//! ADR-094: finds the phones and computers nearby, on a computer. Android has
//! `NsdManager` for this. It says only that termchat.app is here, under a
//! random name, and learns only names, ports and addresses.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use if_addrs::{IfAddr, Interface};
use mdns_sd::{IfKind, IfPredicate, RecvTimeoutError, ServiceDaemon, ServiceEvent, ServiceInfo};

use crate::nearby::{MAX_ADDRS, NearEvent, Out, local};

const TYPE: &str = "_termchat._tcp.local.";
/// Records the library may hold, and how often we look. It keeps all it hears,
/// so a stranger could fill the memory.
const MAX_RECORDS: i64 = 2000;
const LOOK: Duration = Duration::from_secs(5);
/// A search that ended, by such a stranger or an error, starts again after this.
const REST: Duration = Duration::from_secs(600);

/// Interfaces of virtual machines, containers and VPNs, by the start of their
/// names: whoever is there is not nearby.
const VIRTUAL: [&str; 27] = [
    "docker",
    "podman",
    "cni",
    "flannel",
    "veth", // `vEthernet` on Windows too
    "br-",
    "virbr",
    "lxc",
    "lxd",
    "vmnet",
    "vmware",
    "vboxnet",
    "virtualbox",
    "utun",
    "tun",
    "tap",
    "ppp",
    "ipsec",
    "wg",
    "wireguard",
    "tailscale",
    "zt",
    "zerotier",
    "openvpn",
    "nordlynx",
    "proton",
    "mullvad",
];

fn port() -> u16 {
    // Tests do not talk to the network this machine is on.
    match cfg!(test) {
        true => 20_000 + (std::process::id() % 20_000) as u16,
        false => mdns_sd::MDNS_PORT,
    }
}

/// An IPv4 local network that is up; the engine listens on IPv4 only.
fn usable(i: &Interface) -> bool {
    let name = i.name.to_lowercase();
    matches!(i.addr, IfAddr::V4(_))
        && i.is_oper_up()
        && !i.is_p2p()
        && (!i.is_loopback() || cfg!(test))
        && local(i.ip())
        && !VIRTUAL.iter().any(|v| name.starts_with(v))
}

fn networks() -> Vec<Interface> {
    let mut all = if_addrs::get_if_addrs().unwrap_or_default();
    all.retain(usable);
    all
}

/// Whether a connection that came to `ip`, an address of ours, came from a
/// network we announce ourselves on.
pub fn ours(ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    networks().iter().any(|i| i.ip() == ip)
}

/// Our address on a network that holds some of `them`, and those. Any other
/// address could be called over a VPN, or anywhere.
fn on_link(nets: &[Interface], them: &[Ipv4Addr]) -> Option<(IpAddr, Vec<IpAddr>)> {
    nets.iter().find_map(|i| {
        let IfAddr::V4(net) = &i.addr else {
            return None;
        };
        let near = |ip: &&Ipv4Addr| {
            net.prefixlen > 0 && (ip.to_bits() ^ net.ip.to_bits()) & net.netmask.to_bits() == 0
        };
        let near: Vec<IpAddr> = them.iter().filter(near).map(|ip| (*ip).into()).collect();
        (!near.is_empty()).then(|| (net.ip.into(), near))
    })
}

/// Announces us and looks for others until dropped.
pub struct Finder {
    daemon: ServiceDaemon,
    thread: JoinHandle<()>,
    since: Instant,
}

impl Finder {
    pub fn start(name: &str, port_here: u16, out: Out) -> Result<Self, String> {
        Self::start_on(port(), name, port_here, out)
    }

    fn start_on(mdns: u16, name: &str, port_here: u16, out: Out) -> Result<Self, String> {
        let failed = |e: mdns_sd::Error| format!("cannot look around on the local network: {e}");
        let daemon = ServiceDaemon::new_with_port(mdns).map_err(failed)?;
        let begin = || {
            // First, or it would speak on every interface.
            daemon.disable_interface(IfKind::All)?;
            daemon.enable_interface(IfKind::Predicate(IfPredicate::new(usable)))?;
            let host = format!("{name}.local.");
            let none = None::<std::collections::HashMap<String, String>>;
            let mut me =
                ServiceInfo::new(TYPE, name, &host, (), port_here, none)?.enable_addr_auto();
            // 64 random bits: nobody else has the name.
            me.set_requires_probe(false);
            daemon.register(me)?;
            daemon.browse(TYPE)
        };
        let heard = begin().map_err(|e| {
            end(&daemon);
            failed(e)
        })?;
        let library = daemon.clone();
        let run = move || {
            let mut looked = Instant::now();
            loop {
                let go_on = match heard.recv_timeout(LOOK) {
                    Ok(ServiceEvent::ServiceResolved(s)) => {
                        let addrs: Vec<Ipv4Addr> = s.get_addresses_v4().into_iter().collect();
                        match (called(&s.fullname), on_link(&networks(), &addrs)) {
                            (Some(name), Some((from, addrs))) => {
                                let at = |ip| SocketAddr::new(ip, s.port);
                                let addrs = addrs.into_iter().map(at).take(MAX_ADDRS).collect();
                                out.send_from_thread(NearEvent::Found { name, addrs, from })
                            }
                            _ => true,
                        }
                    }
                    Ok(ServiceEvent::ServiceRemoved(_, full)) => match called(&full) {
                        Some(name) => out.send_from_thread(NearEvent::Gone { name }),
                        None => true,
                    },
                    Ok(_) | Err(RecvTimeoutError::Timeout) => true,
                    Err(RecvTimeoutError::Disconnected) => false,
                };
                if !go_on || (looked.elapsed() >= LOOK && flooded(&library)) {
                    break;
                }
                if looked.elapsed() >= LOOK {
                    looked = Instant::now();
                }
            }
            end(&library);
        };
        let thread = std::thread::Builder::new().name("nearby".into()).spawn(run);
        Ok(Self {
            thread: thread.map_err(|e| e.to_string())?,
            daemon,
            since: Instant::now(),
        })
    }

    /// It ended by itself, long enough ago to try again.
    pub fn worn_out(&self) -> bool {
        self.thread.is_finished() && self.since.elapsed() > REST
    }
}

impl Drop for Finder {
    fn drop(&mut self) {
        end(&self.daemon);
    }
}

/// Says goodbye to the network and stops; the thread ends with it. Its queue
/// can be full for a moment, and it must not go on after nearby is off.
fn end(library: &ServiceDaemon) {
    for _ in 0..100 {
        match library.shutdown() {
            Err(mdns_sd::Error::Again) => std::thread::sleep(Duration::from_millis(10)),
            _ => return,
        }
    }
}

fn flooded(library: &ServiceDaemon) -> bool {
    let held = library.get_metrics().ok();
    let held = held.and_then(|m| m.recv_timeout(LOOK).ok());
    held.is_none_or(|m| {
        let records = m.iter().filter(|(k, _)| k.starts_with("cached-"));
        records.map(|(_, n)| *n).sum::<i64>() > MAX_RECORDS
    })
}

/// The name in `name._termchat._tcp.local.`; ours are plain letters and digits.
fn called(full: &str) -> Option<String> {
    let name = full.strip_suffix(TYPE)?.strip_suffix('.')?;
    let plain = (1..=63).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric());
    plain.then(|| name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nearby::Pace;
    use if_addrs::{IfOperStatus, Ifv4Addr};
    use tokio::sync::mpsc;

    fn net(name: &str, ip: [u8; 4], prefixlen: u8) -> Interface {
        let mask = u32::MAX.checked_shl(32 - u32::from(prefixlen)).unwrap_or(0);
        Interface {
            name: name.into(),
            addr: IfAddr::V4(Ifv4Addr {
                ip: ip.into(),
                netmask: Ipv4Addr::from_bits(mask),
                prefixlen,
                broadcast: None,
            }),
            index: Some(1),
            oper_status: IfOperStatus::Up,
            is_p2p: false,
            #[cfg(windows)]
            adapter_name: String::new(),
        }
    }

    #[test]
    fn only_real_local_networks_are_used() {
        for name in [
            "en0",
            "eth0",
            "wlan0",
            "wlp3s0",
            "bridge100",
            "Wi-Fi",
            "Ethernet 2",
        ] {
            assert!(usable(&net(name, [192, 168, 1, 7], 24)), "{name}");
        }
        for name in [
            "docker0",
            "vethb1c2",
            "vEthernet (WSL)",
            "br-9f3a",
            "virbr0",
            "VMware Network Adapter VMnet8",
            "utun4",
            "tun0",
            "wg0",
            "Tailscale",
        ] {
            assert!(!usable(&net(name, [192, 168, 1, 7], 24)), "{name}");
        }
        assert!(!usable(&net("en0", [8, 8, 8, 8], 24)), "public");
        assert!(!usable(&net("en0", [100, 64, 0, 1], 10)), "carrier");
        let mut i = net("en0", [192, 168, 1, 7], 24);
        i.is_p2p = true;
        assert!(!usable(&i), "a tunnel by another name");
        i.is_p2p = false;
        i.oper_status = IfOperStatus::Down;
        assert!(!usable(&i), "unplugged");
    }

    #[test]
    fn only_addresses_of_our_networks_are_called() {
        let nets = [
            net("en0", [192, 168, 1, 7], 24),
            net("en1", [10, 1, 2, 3], 16),
        ];
        let on = |them: &[[u8; 4]]| {
            let them: Vec<Ipv4Addr> = them.iter().map(|ip| (*ip).into()).collect();
            on_link(&nets, &them)
        };
        let ip = |ip: [u8; 4]| IpAddr::from(ip);
        // Its other addresses are not on this network, and are left out.
        assert_eq!(
            on(&[[10, 9, 0, 1], [8, 8, 8, 8], [192, 168, 1, 20]]),
            Some((ip([192, 168, 1, 7]), vec![ip([192, 168, 1, 20])]))
        );
        assert_eq!(
            on(&[[10, 1, 99, 1]]),
            Some((ip([10, 1, 2, 3]), vec![ip([10, 1, 99, 1])]))
        );
        assert_eq!(on(&[[192, 168, 2, 20], [172, 16, 0, 1]]), None);
        // An interface without a mask holds nobody, not everybody.
        let open = [net("en0", [192, 168, 1, 7], 0)];
        assert_eq!(on_link(&open, &[[192, 168, 1, 20].into()]), None);
    }

    #[test]
    fn names_from_strangers_are_checked() {
        let full = |name: &str| format!("{name}.{TYPE}");
        assert_eq!(called(&full("0a1b")), Some("0a1b".into()));
        for bad in ["", "a b", "a\\.b", "../x", "é", &"a".repeat(64)] {
            assert_eq!(called(&full(bad)), None, "{bad:?}");
        }
        assert_eq!(called("0a1b._http._tcp.local."), None);
    }

    fn out() -> (Out, mpsc::Receiver<NearEvent>) {
        let (events, heard) = mpsc::channel(4096);
        let (wake, mut woken) = mpsc::channel(64);
        std::thread::spawn(move || while woken.blocking_recv().is_some() {});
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
        (out, heard)
    }

    fn wait<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
        let until = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(got) = look() {
                return got;
            }
            assert!(Instant::now() < until, "{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The real thing, over multicast on this machine: what is announced holds
    /// a random name and nothing else, and leaving is heard.
    #[test]
    fn two_find_each_other_and_say_nothing_more() {
        let name = |c: char| format!("{c}{:015x}", std::process::id());
        let (alice, bob) = (name('a'), name('b'));
        let ((out_a, mut heard), (out_b, _bob_hears)) = (out(), out());
        let a = Finder::start(&alice, 4711, out_a).unwrap();
        let b = Finder::start(&bob, 4712, out_b).unwrap();
        let (addrs, from) = wait("alice did not find bob", || match heard.try_recv() {
            Ok(NearEvent::Found { name, addrs, from }) if name == bob => Some((addrs, from)),
            _ => None,
        });
        assert!(addrs.iter().all(|a| a.port() == 4712), "{addrs:?}");
        assert!(ours(from));

        let ear = ServiceDaemon::new_with_port(port()).unwrap();
        let heard_all = ear.browse(TYPE).unwrap();
        let said = wait("nothing announced", || match heard_all.try_recv() {
            Ok(ServiceEvent::ServiceResolved(s)) if s.fullname.starts_with(&bob) => Some(s),
            _ => None,
        });
        assert_eq!(said.fullname, format!("{bob}.{TYPE}"));
        assert_eq!(said.host, format!("{bob}.local."));
        assert_eq!(said.txt_properties.len(), 0);
        let _ = ear.shutdown();

        drop(b);
        wait("alice did not hear bob leave", || match heard.try_recv() {
            Ok(NearEvent::Gone { name }) if name == bob => Some(()),
            _ => None,
        });
        drop(a);
    }

    /// Someone who announces without end does not fill our memory.
    #[test]
    fn a_flood_ends_the_search() {
        let (out, _heard) = out();
        let name = format!("c{:015x}", std::process::id());
        // Apart from the other tests.
        let f = Finder::start_on(port() + 1, &name, 4713, out).unwrap();
        let loud = ServiceDaemon::new_with_port(port() + 1).unwrap();
        for n in 0..MAX_RECORDS {
            let name = format!("f{:05x}{n:05x}", std::process::id());
            let none = None::<std::collections::HashMap<String, String>>;
            let mut s = ServiceInfo::new(TYPE, &name, &format!("{name}.local."), (), 1, none)
                .unwrap()
                .enable_addr_auto();
            s.set_requires_probe(false);
            while let Err(mdns_sd::Error::Again) = loud.register(s.clone()) {
                std::thread::sleep(Duration::from_millis(5));
            }
            if f.thread.is_finished() {
                break;
            }
        }
        wait("the search goes on", || {
            f.thread.is_finished().then_some(())
        });
        assert!(!f.worn_out(), "it rests first");
        let _ = loud.shutdown();
    }
}
