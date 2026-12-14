//! SSDP: how televisions on the home network find the library. The server
//! answers their searches (an `M-SEARCH` sent to everyone on the network) and
//! says now and then that it is there (`NOTIFY`), the way every UPnP media
//! server does.
//!
//! An announcement to everyone only reaches the network the server is on. A
//! television on another part of the home network, such as a separate network
//! for smart devices, never hears it, so the same announcement also goes to the
//! address of each television the owner named, every half a minute.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Where every SSDP message to everyone goes.
pub const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);
pub const PORT: u16 = 1900;
/// How long an announcement holds, in seconds. It is repeated well before then.
const MAX_AGE: u32 = 1800;
/// Between announcements to the whole network.
const EVERY: Duration = Duration::from_secs(300);
/// Between announcements to each television named by its address.
const EVERY_NAMED: Duration = Duration::from_secs(30);

pub const DEVICE: &str = "urn:schemas-upnp-org:device:MediaServer:1";
pub const CONTENT_DIRECTORY: &str = "urn:schemas-upnp-org:service:ContentDirectory:1";
pub const CONNECTION_MANAGER: &str = "urn:schemas-upnp-org:service:ConnectionManager:1";
pub const REGISTRAR: &str = "urn:microsoft.com:service:X_MS_MediaReceiverRegistrar:1";

/// What the server says about itself in every message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Me {
    /// `uuid:…`, the same in every message and in the description.
    pub udn: String,
    /// The address of the description: `http://192.168.2.10:8321/dlna/description.xml`.
    pub location: String,
    /// The SERVER header: the system, UPnP's version and the server's own.
    pub server: String,
}

/// A search as a television sends it: what it looks for.
#[derive(Debug, PartialEq, Eq)]
pub struct Search {
    pub st: String,
}

/// Reads an `M-SEARCH`; anything else (another server's `NOTIFY`, noise) is `None`.
pub fn parse_search(packet: &[u8]) -> Option<Search> {
    let text = std::str::from_utf8(packet).ok()?;
    let mut lines = text.lines();
    let first = lines.next()?.trim();
    if !first.to_ascii_uppercase().starts_with("M-SEARCH * HTTP/1.") {
        return None;
    }
    let (mut st, mut man) = (None, None);
    for line in lines {
        let Some((name, value)) = line.split_once(':') else { continue };
        match name.trim().to_ascii_lowercase().as_str() {
            "st" => st = Some(value.trim().to_string()),
            "man" => man = Some(value.trim().trim_matches('"').to_ascii_lowercase()),
            _ => {}
        }
    }
    (man.as_deref() == Some("ssdp:discover")).then_some(())?;
    Some(Search { st: st.filter(|s| !s.is_empty())? })
}

impl Me {
    /// Every kind of notice the server gives, as (NT, USN): the root device, the device itself, its type, and
    /// each of its services.
    fn kinds(&self) -> Vec<(String, String)> {
        let mut out = vec![("upnp:rootdevice".to_string(), format!("{}::upnp:rootdevice", self.udn)), (self.udn.clone(), self.udn.clone())];
        for t in [DEVICE, CONTENT_DIRECTORY, CONNECTION_MANAGER, REGISTRAR] {
            out.push((t.to_string(), format!("{}::{t}", self.udn)));
        }
        out
    }

    /// The answers to a search for `st`, one for each thing of the server's it matches: none when the server
    /// is not what is looked for.
    pub fn answers(&self, st: &str, date: &str) -> Vec<String> {
        let all = st.eq_ignore_ascii_case("ssdp:all");
        self.kinds()
            .into_iter()
            .filter(|(nt, _)| all || nt.eq_ignore_ascii_case(st))
            .map(|(nt, usn)| {
                format!(
                    "HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age={MAX_AGE}\r\nDATE: {date}\r\nEXT:\r\nLOCATION: {}\r\nSERVER: {}\r\n\
                     ST: {nt}\r\nUSN: {usn}\r\nContent-Length: 0\r\n\r\n",
                    self.location, self.server
                )
            })
            .collect()
    }

    /// The notices that say the server is there (`alive`), or that it is going (`byebye`).
    pub fn notices(&self, alive: bool) -> Vec<String> {
        self.kinds()
            .into_iter()
            .map(|(nt, usn)| {
                if alive {
                    format!(
                        "NOTIFY * HTTP/1.1\r\nHOST: {GROUP}:{PORT}\r\nCACHE-CONTROL: max-age={MAX_AGE}\r\nLOCATION: {}\r\n\
                         NT: {nt}\r\nNTS: ssdp:alive\r\nSERVER: {}\r\nUSN: {usn}\r\n\r\n",
                        self.location, self.server
                    )
                } else {
                    format!("NOTIFY * HTTP/1.1\r\nHOST: {GROUP}:{PORT}\r\nNT: {nt}\r\nNTS: ssdp:byebye\r\nUSN: {usn}\r\n\r\n")
                }
            })
            .collect()
    }
}

/// Whether a search may be answered: only from the home network, so the server never answers the internet's
/// questions (a forged sender would aim the answers at someone else).
fn may_answer(from: IpAddr) -> bool {
    match from {
        IpAddr::V4(ip) => ip.is_private() || ip.is_loopback() || ip.is_link_local(),
        IpAddr::V6(ip) => ip.is_loopback() || (ip.segments()[0] & 0xfe00) == 0xfc00 || (ip.segments()[0] & 0xffc0) == 0xfe80,
    }
}

/// The announcer while it runs; dropping it says goodbye and stops it.
pub struct Announcer {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Announcer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Opens the SSDP port, shared with any other listener on this machine (another media server, a home
/// automation hub), and joins the group on the network `lan` is on.
fn open(lan: Ipv4Addr, port: u16) -> std::io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    #[cfg(unix)]
    socket.set_reuse_port(true)?;
    socket.bind(&std::net::SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)).into())?;
    let interface = if lan.is_unspecified() || lan.is_loopback() { Ipv4Addr::UNSPECIFIED } else { lan };
    if let Err(e) = socket.join_multicast_v4(&GROUP, &interface) {
        // Unicast searches and the announcements to named televisions still work.
        tracing::warn!("DLNA: cannot listen for searches on the network ({e}); televisions named by address still hear the server");
    }
    if !interface.is_unspecified() {
        let _ = socket.set_multicast_if_v4(&interface);
    }
    let _ = socket.set_multicast_ttl_v4(4);
    socket.set_read_timeout(Some(Duration::from_millis(500)))?;
    Ok(socket.into())
}

/// Starts answering searches and announcing the server: to everyone on the network now and every few minutes,
/// and to each of `named` every half a minute. `error` keeps what went wrong, for the settings page.
pub fn start(me: Me, lan: Ipv4Addr, port: u16, named: Vec<Ipv4Addr>, error: Arc<Mutex<Option<String>>>) -> std::io::Result<Announcer> {
    let socket = open(lan, port)?;
    let stop = Arc::new(AtomicBool::new(false));
    let stopping = stop.clone();
    let thread = std::thread::Builder::new().name("dlna-ssdp".into()).spawn(move || run(socket, me, port, named, stopping, error))?;
    Ok(Announcer { stop, thread: Some(thread) })
}

fn send_all(socket: &UdpSocket, messages: &[String], to: SocketAddr) -> std::io::Result<()> {
    for m in messages {
        socket.send_to(m.as_bytes(), to)?;
    }
    Ok(())
}

fn run(socket: UdpSocket, me: Me, port: u16, named: Vec<Ipv4Addr>, stop: Arc<AtomicBool>, error: Arc<Mutex<Option<String>>>) {
    let everyone = SocketAddr::from((GROUP, port));
    let named: Vec<SocketAddr> = named.into_iter().map(|ip| SocketAddr::from((ip, port))).collect();
    let (alive, bye) = (me.notices(true), me.notices(false));
    let (mut next_all, mut next_named) = (Instant::now(), Instant::now());
    let mut buf = [0u8; 2048];
    let mut quiet_until = Instant::now();
    while !stop.load(Ordering::Acquire) {
        let now = Instant::now();
        if now >= next_all {
            // Sent twice: a notice is one packet, and a packet can be lost.
            let sent = send_all(&socket, &alive, everyone).and_then(|_| send_all(&socket, &alive, everyone));
            match sent {
                Ok(()) => *error.lock().unwrap() = None,
                Err(e) if now >= quiet_until => {
                    tracing::warn!("DLNA: cannot announce the server on the network: {e}");
                    *error.lock().unwrap() = Some(format!("cannot announce the server on the network: {e}"));
                    quiet_until = now + Duration::from_secs(3600);
                }
                Err(_) => {}
            }
            next_all = now + EVERY;
        }
        if now >= next_named {
            for to in &named {
                let _ = send_all(&socket, &alive, *to);
            }
            next_named = now + EVERY_NAMED;
        }
        match socket.recv_from(&mut buf) {
            Ok((n, from)) => {
                let Some(search) = parse_search(&buf[..n]) else { continue };
                if !may_answer(from.ip()) {
                    continue;
                }
                let answers = me.answers(&search.st, &crate::util::http_date(crate::util::now()));
                if !answers.is_empty() {
                    tracing::debug!("DLNA: {} looked for {}", from, search.st);
                }
                let _ = send_all(&socket, &answers, from);
            }
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(e) => {
                tracing::debug!("DLNA: SSDP read failed: {e}");
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    }
    let _ = send_all(&socket, &bye, everyone);
    for to in &named {
        let _ = send_all(&socket, &bye, *to);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn me() -> Me {
        Me {
            udn: "uuid:4b1a2c3d-0000-5000-8000-0123456789ab".into(),
            location: "http://192.168.2.10:8321/dlna/description.xml".into(),
            server: "Linux UPnP/1.0 Kinoteka/0.3.0 DLNADOC/1.50".into(),
        }
    }

    #[test]
    fn a_search_is_read_and_anything_else_is_not() {
        let samsung = b"M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: urn:schemas-upnp-org:device:MediaServer:1\r\n\r\n";
        assert_eq!(parse_search(samsung), Some(Search { st: "urn:schemas-upnp-org:device:MediaServer:1".into() }));
        // Header names in any case, lines ended by a bare newline.
        assert_eq!(parse_search(b"m-search * HTTP/1.1\nst: ssdp:all\nman: \"ssdp:discover\"\n\n"), Some(Search { st: "ssdp:all".into() }));
        assert_eq!(parse_search(b"NOTIFY * HTTP/1.1\r\nNT: upnp:rootdevice\r\nNTS: ssdp:alive\r\n\r\n"), None);
        assert_eq!(parse_search(b"M-SEARCH * HTTP/1.1\r\nST: ssdp:all\r\n\r\n"), None, "no MAN: not a discovery");
        assert_eq!(parse_search(&[0xff, 0xfe, 0x00]), None);
    }

    #[test]
    fn a_search_is_answered_for_what_the_server_is_and_only_that() {
        let me = me();
        let date = "Mon, 14 Dec 2026 10:00:00 GMT";
        let all = me.answers("ssdp:all", date);
        assert_eq!(all.len(), 6, "the root, the device, its type and three services");
        let server = &me.answers("urn:schemas-upnp-org:device:MediaServer:1", date);
        assert_eq!(server.len(), 1);
        let a = &server[0];
        assert!(a.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(a.contains("\r\nST: urn:schemas-upnp-org:device:MediaServer:1\r\n"));
        assert!(a.contains("\r\nUSN: uuid:4b1a2c3d-0000-5000-8000-0123456789ab::urn:schemas-upnp-org:device:MediaServer:1\r\n"));
        assert!(a.contains("\r\nLOCATION: http://192.168.2.10:8321/dlna/description.xml\r\n"));
        assert!(a.contains("\r\nEXT:\r\n") && a.ends_with("\r\n\r\n"));
        assert_eq!(me.answers("upnp:rootdevice", date).len(), 1);
        assert_eq!(me.answers("uuid:4b1a2c3d-0000-5000-8000-0123456789ab", date).len(), 1);
        assert!(me.answers("urn:schemas-upnp-org:device:MediaRenderer:1", date).is_empty(), "a server is no player");
        assert!(me.answers("urn:schemas-upnp-org:device:MediaServer:2", date).is_empty());
    }

    #[test]
    fn the_server_says_it_is_there_and_that_it_goes() {
        let alive = me().notices(true);
        assert_eq!(alive.len(), 6);
        assert!(alive
            .iter()
            .all(|n| n.starts_with("NOTIFY * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\n") && n.contains("NTS: ssdp:alive")));
        assert!(alive[1].contains("\r\nNT: uuid:4b1a2c3d-0000-5000-8000-0123456789ab\r\nNTS"));
        assert!(alive[1].contains("\r\nUSN: uuid:4b1a2c3d-0000-5000-8000-0123456789ab\r\n"));
        let bye = me().notices(false);
        assert!(bye.iter().all(|n| n.contains("NTS: ssdp:byebye") && !n.contains("LOCATION")));
    }

    #[test]
    fn only_the_home_network_is_answered() {
        for home in ["192.168.6.154", "10.0.0.7", "172.20.1.2", "127.0.0.1", "169.254.3.4", "fd00::5", "fe80::1"] {
            assert!(may_answer(home.parse().unwrap()), "{home}");
        }
        for away in ["8.8.8.8", "100.64.0.1", "2001:db8::1"] {
            assert!(!may_answer(away.parse().unwrap()), "{away}");
        }
    }

    #[test]
    fn a_search_on_the_port_is_answered() {
        // A television asks on the port; the answer comes back to where it asked from.
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        socket.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let (stopping, error) = (stop.clone(), Arc::new(Mutex::new(None)));
        let server = std::thread::spawn(move || run(socket, me(), port, vec![], stopping, error));
        let tv = UdpSocket::bind("127.0.0.1:0").unwrap();
        tv.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        tv.send_to(b"M-SEARCH * HTTP/1.1\r\nMAN: \"ssdp:discover\"\r\nMX: 1\r\nST: upnp:rootdevice\r\n\r\n", ("127.0.0.1", port)).unwrap();
        let mut buf = [0u8; 1024];
        let (n, _) = tv.recv_from(&mut buf).unwrap();
        let answer = String::from_utf8_lossy(&buf[..n]).to_string();
        assert!(answer.contains("ST: upnp:rootdevice"), "{answer}");
        stop.store(true, Ordering::Release);
        server.join().unwrap();
    }
}
