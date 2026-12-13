//! How apps at home find the server: it announces itself on the network
//! (mDNS, `_kinoteka._tcp`), it answers a broadcast question on its port for
//! apps that cannot browse mDNS (a Roku), and where neither reaches, a few
//! letters typed on a television's remote say where it is.
//!
//! The letters are the address itself, written with 24 lowercase letters (no
//! `l` and no `o`, which look like digits): an address in 192.168.x.x takes at
//! most four of them, one in 172.16–31.x.x exactly five, one in 10.x.x.x
//! exactly six, so the count of letters tells the three apart. A port other
//! than Kinoteka's own follows in digits. The server at 192.168.2.10:8321 is
//! `xu`; at port 9000 it would be `xu9000`.

use std::net::{IpAddr, SocketAddr};
use std::sync::OnceLock;

/// The letters of a code, in the order of their value.
const LETTERS: &[u8; 24] = b"abcdefghijkmnpqrstuvwxyz";
/// The port a code leaves out.
pub const PORT: u16 = 8321;
pub const SERVICE: &str = "_kinoteka._tcp.local.";

fn letters(mut value: u32, at_least: usize) -> String {
    let mut out = Vec::new();
    loop {
        out.push(LETTERS[(value % 24) as usize]);
        value /= 24;
        if value == 0 && out.len() >= at_least {
            break;
        }
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

/// The code for an address, where it is a home network's: `None` for any other.
pub fn code(addr: SocketAddr) -> Option<String> {
    let IpAddr::V4(ip) = addr.ip().to_canonical() else { return None };
    let [a, b, c, d] = ip.octets();
    let (value, width) = match (a, b) {
        (192, 168) => (u32::from(c) << 8 | u32::from(d), 1),
        (172, 16..=31) => (u32::from(b - 16) << 16 | u32::from(c) << 8 | u32::from(d), 5),
        (10, _) => (u32::from(b) << 16 | u32::from(c) << 8 | u32::from(d), 6),
        _ => return None,
    };
    let mut out = letters(value, width);
    if addr.port() != PORT {
        out.push_str(&addr.port().to_string());
    }
    Some(out)
}

/// The address a code stands for. Upper case is read as lower; spaces and dashes are ignored. The server
/// only writes codes; this is how an app reads one, kept here to prove the two agree.
#[cfg(test)]
pub fn parse(code: &str) -> Option<SocketAddr> {
    use std::net::Ipv4Addr;
    let clean: String = code.chars().filter(|c| !c.is_whitespace() && *c != '-').collect::<String>().to_lowercase();
    let split = clean.find(|c: char| c.is_ascii_digit()).unwrap_or(clean.len());
    let (word, digits) = clean.split_at(split);
    let port = if digits.is_empty() { PORT } else { digits.parse().ok().filter(|p| *p > 0)? };
    let mut value: u32 = 0;
    for b in word.bytes() {
        let digit = LETTERS.iter().position(|l| *l == b)? as u32;
        value = value.checked_mul(24)?.checked_add(digit)?;
    }
    let ip = match word.len() {
        1..=4 if value <= 0xFFFF => Ipv4Addr::new(192, 168, (value >> 8) as u8, value as u8),
        5 if value <= 0xF_FFFF => Ipv4Addr::new(172, 16 + (value >> 16) as u8, (value >> 8) as u8, value as u8),
        6 if value <= 0xFF_FFFF => Ipv4Addr::new(10, (value >> 16) as u8, (value >> 8) as u8, value as u8),
        _ => return None,
    };
    Some(SocketAddr::new(IpAddr::V4(ip), port))
}

/// The one mDNS daemon of the server, shared by the announcement and the search for televisions.
/// `None` where multicast cannot be used, with the reason.
pub fn daemon() -> Result<&'static mdns_sd::ServiceDaemon, String> {
    static DAEMON: OnceLock<Result<mdns_sd::ServiceDaemon, String>> = OnceLock::new();
    DAEMON.get_or_init(|| mdns_sd::ServiceDaemon::new().map_err(|e| e.to_string())).as_ref().map_err(Clone::clone)
}

/// This machine's name, as an mDNS host name may have it.
fn host_name() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: the buffer is valid for its whole length, and gethostname writes no more than that.
    let ok = unsafe { libc::gethostname(buf.as_mut_ptr().cast::<libc::c_char>(), buf.len()) } == 0;
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    let name = if ok { String::from_utf8_lossy(&buf[..end]).into_owned() } else { String::new() };
    let clean: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' }).collect();
    clean.trim_matches('-').to_string()
}

/// Announces the server on the home network under its name: the port apps should use, its id, the code
/// for the address they would type (`lan` is the one other devices reach it at) and where its API is.
pub fn announce(name: &str, id: &str, bind: SocketAddr, lan: IpAddr) {
    let daemon = match daemon() {
        Ok(d) => d,
        Err(why) => {
            tracing::warn!("cannot announce the server on the network: {why}");
            return;
        }
    };
    let mut props = std::collections::HashMap::from([
        ("version".to_string(), crate::config::VERSION.to_string()),
        ("api".to_string(), "/api/v1".to_string()),
        // The same as /ping says: one server, whichever address it is found at.
        ("id".to_string(), id.to_string()),
    ]);
    if let Some(code) = code(SocketAddr::new(lan, bind.port())) {
        props.insert("code".into(), code);
    }
    let instance: String = name.chars().filter(|c| *c != '.').take(60).collect();
    let instance = if instance.trim().is_empty() { "Kinoteka".to_string() } else { instance };
    // A host name of its own, so as not to answer for the machine's: that is the system's to do.
    let host = match host_name() {
        h if h.is_empty() => "kinoteka.local.".to_string(),
        h => format!("kinoteka-{h}.local."),
    };
    let info = if bind.ip().is_unspecified() {
        mdns_sd::ServiceInfo::new(SERVICE, &instance, &host, (), bind.port(), props).map(|i| i.enable_addr_auto())
    } else {
        mdns_sd::ServiceInfo::new(SERVICE, &instance, &host, bind.ip(), bind.port(), props)
    };
    match info.map(|info| daemon.register(info)) {
        Ok(Ok(())) => tracing::info!("announced on the network as \"{instance}\" ({SERVICE})"),
        Ok(Err(e)) | Err(e) => tracing::warn!("cannot announce the server on the network: {e}"),
    }
}

/// What an app broadcasts on the local network to find servers: UDP to port 8321 (or the server's), these bytes.
/// Every server that hears it answers the asker with a line of JSON saying where it is.
pub const QUESTION: &[u8] = b"kinoteka?";

/// The answer to the broadcast question: the same as the mDNS announcement, as JSON.
fn answer(name: &str, id: &str, at: SocketAddr) -> String {
    serde_json::json!({
        "product": "kinoteka",
        "name": name,
        "id": id,
        "address": format!("http://{at}/"),
        "code": code(at),
        "api": "/api/v1",
        "version": crate::config::VERSION,
    })
    .to_string()
}

/// Answers the broadcast question for as long as the server runs, on UDP at the server's port.
pub fn answer_broadcasts(name: &str, id: &str, bind: SocketAddr, lan: IpAddr) {
    // Broadcasts reach only a socket bound to every address, whatever the server listens on for HTTP.
    let socket = match std::net::UdpSocket::bind(SocketAddr::new(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), bind.port())) {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!("cannot answer apps that look for servers by broadcast (UDP port {}): {e}", bind.port());
            return;
        }
    };
    tracing::info!("answering apps that look for servers by broadcast on UDP port {}", bind.port());
    serve_questions(&socket, &answer(name, id, SocketAddr::new(lan, bind.port())));
}

fn serve_questions(socket: &std::net::UdpSocket, reply: &str) {
    let mut buf = [0u8; 512];
    loop {
        let Ok((n, from)) = socket.recv_from(&mut buf) else { continue };
        if buf[..n].trim_ascii() == QUESTION {
            let _ = socket.send_to(reply.as_bytes(), from);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broadcast_question_is_answered_with_where_the_server_is() {
        let server = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let reply = answer("Living room", "410a40a2ce760f8c", at("192.168.2.10:8321"));
        std::thread::spawn(move || serve_questions(&server, &reply));
        let app = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        app.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        app.send_to(b"something else", ("127.0.0.1", port)).unwrap();
        app.send_to(b"kinoteka?\n", ("127.0.0.1", port)).unwrap();
        let mut buf = [0u8; 512];
        let n = app.recv(&mut buf).unwrap();
        let got: serde_json::Value = serde_json::from_slice(&buf[..n]).unwrap();
        assert_eq!(got["address"], "http://192.168.2.10:8321/");
        assert_eq!(got["code"], "xu");
        assert_eq!(got["name"], "Living room");
        assert_eq!(got["id"], "410a40a2ce760f8c");
    }

    fn at(text: &str) -> SocketAddr {
        text.parse().unwrap()
    }

    #[test]
    fn the_code_is_the_address_in_a_few_letters() {
        assert_eq!(code(at("192.168.2.10:8321")).as_deref(), Some("xu"));
        assert_eq!(code(at("192.168.2.10:9000")).as_deref(), Some("xu9000"));
        assert_eq!(code(at("192.168.0.0:8321")).as_deref(), Some("a"));
        assert_eq!(code(at("192.168.255.255:8321")).map(|c| c.len()), Some(4));
        assert_eq!(code(at("172.16.0.1:8321")).map(|c| c.len()), Some(5));
        assert_eq!(code(at("172.31.255.255:8321")).map(|c| c.len()), Some(5));
        assert_eq!(code(at("10.0.0.1:8321")).map(|c| c.len()), Some(6));
        assert_eq!(code(at("10.255.255.255:8321")).map(|c| c.len()), Some(6));
        // Not a home network's address, or not IPv4: no code.
        assert_eq!(code(at("8.8.8.8:8321")), None);
        assert_eq!(code(at("172.32.0.1:8321")), None);
        assert_eq!(code(at("[fd00::1]:8321")), None);
        // An IPv4 address that came in over IPv6.
        assert_eq!(code(at("[::ffff:192.168.2.10]:8321")).as_deref(), Some("xu"));
        for c in ["xu", "a", "zzzz", "aaaaa", "aaaaaa"] {
            assert!(!c.contains(['l', 'o']));
        }
    }

    #[test]
    fn a_code_reads_back_as_the_address() {
        for text in [
            "192.168.2.10:8321",
            "192.168.1.1:8321",
            "192.168.255.255:9000",
            "172.16.0.1:8321",
            "172.31.200.7:80",
            "10.0.0.1:8321",
            "10.1.2.3:32400",
        ] {
            let addr = at(text);
            assert_eq!(parse(&code(addr).unwrap()), Some(addr), "{text}");
        }
        assert_eq!(parse("XU"), Some(at("192.168.2.10:8321")));
        assert_eq!(parse(" x-u "), Some(at("192.168.2.10:8321")));
        // Letters a code never has, numbers that are no port, and words too long.
        assert_eq!(parse("xl"), None);
        assert_eq!(parse("xo"), None);
        assert_eq!(parse("xu0"), None);
        assert_eq!(parse("xu99999"), None);
        assert_eq!(parse("abcdefg"), None);
        assert_eq!(parse(""), None);
        // Four letters can hold more than 192.168.x.x has: such a code is no address.
        assert_eq!(parse("zzzz"), None);
    }
}
