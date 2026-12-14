//! Where apps find the server from outside the home network.
//!
//! Apps learn it while pairing at home, and again each time they are home. Two sources, in this order: the name or
//! address the owner typed or looked up (a dynamic-DNS name keeps working when the home's address changes), and the
//! public address the home router reports for itself, where the owner asks for that. The router is asked with
//! NAT-PMP, which UniFi, OpenWrt, pfSense and most routers with UPnP turned on answer on the network's gateway: a
//! question on the home network, nothing on the internet. When the owner chooses, the router is also asked to
//! forward the port, and asked again every half hour. The owner's **Look up** button asks the internet once which
//! address the home's connection has (Cloudflare, then ipify): the one question this module ever sends out, and only
//! when pressed.
//!
//! Settings: `outside.address` (typed or looked up, may be empty), `outside.port` (the port as seen from outside;
//! empty: the server's own), `outside.router` (`off`: leave the router alone, the default; `ask`: learn the public
//! address from it; `map`: also have it forward the port).

use crate::api::AppState;
use crate::db::Db;
use crate::util::now;
use serde_json::{json, Value};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Mutex;
use std::time::Duration;
use tokio::net::UdpSocket;

const NAT_PMP_PORT: u16 = 5351;
/// How long a forwarded port is asked for; it is asked again well before.
const MAPPING_SECONDS: u32 = 3600;
/// How often the router is asked again.
pub const REFRESH: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Debug, Default)]
struct Found {
    public: Option<Ipv4Addr>,
    /// The port the router forwards to this server, when it was asked to.
    mapped: Option<u16>,
    /// What went wrong asking the router.
    error: Option<String>,
    checked_at: Option<i64>,
}

#[derive(Default)]
pub struct Outside {
    found: Mutex<Found>,
    /// One look at a time.
    busy: tokio::sync::Mutex<()>,
    /// Whether the router seems to have UPnP: looked at when the owner opens the settings, not more than every few
    /// minutes.
    upnp: Mutex<Upnp>,
}

/// What a look at the router found about UPnP.
#[derive(Clone, Debug, Default)]
struct Upnp {
    /// `on`, `off`, or `unknown` (no gateway to ask); `None` before the first look.
    state: Option<&'static str>,
    checked_at: Option<i64>,
    busy: bool,
}

/// How long one look at the router for UPnP stands.
const UPNP_STALE: i64 = 5 * 60;
const SSDP: (Ipv4Addr, u16) = (Ipv4Addr::new(239, 255, 255, 250), 1900);

/// What the owner chose about the router.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Router {
    Off,
    Ask,
    Map,
}

/// What the owner chose about the router: left alone unless they ask for it, as only a router with UPnP answers.
pub fn router_setting(db: &Db) -> Router {
    match db.setting("outside.router").as_deref() {
        Some("ask") => Router::Ask,
        Some("map") => Router::Map,
        _ => Router::Off,
    }
}

/// The typed name or address, cleaned of what people paste along with it: "https://", a path, a port.
pub fn clean_address(text: &str) -> Option<String> {
    let t = text.trim();
    let t = t.split_once("://").map(|(_, rest)| rest).unwrap_or(t);
    let t = t.split(['/', '?', '#']).next().unwrap_or("").trim();
    let host = if let Some(rest) = t.strip_prefix('[') {
        rest.split(']').next().unwrap_or("").to_string()
    } else if t.matches(':').count() == 1 {
        t.split(':').next().unwrap_or("").to_string()
    } else {
        t.to_string()
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let ok = !host.is_empty()
        && host.len() <= 253
        && (host.parse::<IpAddr>().is_ok() || host.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.'));
    ok.then_some(host)
}

impl Outside {
    /// Asks the router for the public address, and to forward the port when the owner chose that.
    pub async fn refresh(&self, app: &AppState) {
        let _one = self.busy.lock().await;
        let db = &app.db;
        let choice = crate::api::blocking(|| router_setting(db));
        let port = app.cfg.bind.port();
        let external = crate::api::blocking(|| outside_port(db, port));
        let gateway = app.access.local().gateways.iter().find_map(|g| match g {
            IpAddr::V4(v4) => Some(*v4),
            IpAddr::V6(_) => None,
        });
        let mut found = Found { checked_at: Some(now()), ..Found::default() };
        match (choice, gateway) {
            (Router::Off, _) => {}
            _ if app.cfg.bind.ip().is_loopback() => {
                found.error = Some("the server listens only on this machine, so nothing outside it can reach the server".into())
            }
            (_, None) => found.error = Some("the server sees no IPv4 gateway to ask".into()),
            (choice, Some(gateway)) => {
                let router = SocketAddr::from((gateway, NAT_PMP_PORT));
                match public_address(router).await {
                    Ok(ip) => found.public = Some(ip),
                    Err(e) => found.error = Some(e),
                }
                if choice == Router::Map && found.error.is_none() {
                    match map_port(router, port, external, MAPPING_SECONDS).await {
                        Ok(mapped) => found.mapped = Some(mapped),
                        Err(e) => found.error = Some(format!("the router did not forward the port: {e}")),
                    }
                }
            }
        }
        if let Some(e) = &found.error {
            tracing::debug!("outside address: {e}");
        }
        // What the router said is also what the settings show about its UPnP.
        if choice != Router::Off && gateway.is_some() && !app.cfg.bind.ip().is_loopback() {
            let state = if found.public.is_some() || found.error.as_deref().is_some_and(|e| e.contains("not reachable from outside")) {
                "on"
            } else {
                "off"
            };
            let mut upnp = self.upnp.lock().unwrap();
            upnp.state = Some(state);
            upnp.checked_at = Some(now());
        }
        *self.found.lock().unwrap() = found;
    }

    /// Whether the router seems to have UPnP, for the owner's settings: looked at again in the background when the
    /// last look is a few minutes old. Only a question on the home network, never the internet.
    pub fn upnp(&self, app: &AppState) -> Value {
        let (out, start) = {
            let mut u = self.upnp.lock().unwrap();
            let stale = u.checked_at.is_none_or(|at| now() - at >= UPNP_STALE);
            let start = stale && !u.busy;
            if start {
                u.busy = true;
            }
            (
                json!({ "state": if u.busy && u.state.is_none() { Some("checking") } else { u.state }, "checking": u.busy, "checked_at": u.checked_at }),
                start,
            )
        };
        if start {
            let app = app.clone();
            tokio::spawn(async move {
                let gateway = app.access.local().gateways.iter().find_map(|g| match g {
                    IpAddr::V4(v4) => Some(*v4),
                    IpAddr::V6(_) => None,
                });
                let state = match gateway {
                    None => "unknown",
                    Some(gateway) => {
                        if has_upnp(gateway, SocketAddr::from((gateway, NAT_PMP_PORT)), SocketAddr::from(SSDP)).await {
                            "on"
                        } else {
                            "off"
                        }
                    }
                };
                let mut u = app.outside.upnp.lock().unwrap();
                u.state = Some(state);
                u.checked_at = Some(now());
                u.busy = false;
            });
        }
        out
    }

    /// What an app needs to reach the server from outside. `None` while outside access is off.
    pub fn for_apps(&self, app: &AppState) -> Value {
        let modes = app.auth.modes();
        let enabled = modes.outside != crate::auth::Outside::Off;
        let found = self.found.lock().unwrap().clone();
        let (typed, port) = crate::api::blocking(|| {
            (app.db.setting("outside.address").and_then(|a| clean_address(&a)), outside_port(&app.db, app.cfg.bind.port()))
        });
        let mut addresses: Vec<String> = typed.into_iter().collect();
        if let Some(public) = found.public {
            let public = public.to_string();
            if !addresses.contains(&public) {
                addresses.push(public);
            }
        }
        json!({
            "enabled": enabled,
            "addresses": addresses,
            "port": found.mapped.unwrap_or(port),
            "certificate": app.tls.fingerprint,
        })
    }

    /// The same, with what the router said, for the owner's settings page.
    pub fn status(&self, app: &AppState) -> Value {
        let found = self.found.lock().unwrap().clone();
        let mut out = self.for_apps(app);
        out["router"] = json!({
            "choice": match crate::api::blocking(|| router_setting(&app.db)) { Router::Off => "off", Router::Ask => "ask", Router::Map => "map" },
            "public": found.public.map(|p| p.to_string()),
            "mapped": found.mapped,
            "error": found.error,
            "checked_at": found.checked_at,
        });
        out["upnp"] = self.upnp(app);
        out
    }
}

fn outside_port(db: &Db, own: u16) -> u16 {
    db.setting("outside.port").and_then(|p| p.trim().parse::<u16>().ok()).filter(|p| *p > 0).unwrap_or(own)
}

/// A NAT-PMP request to the router, tried a few times with growing waits (RFC 6886, shortened).
async fn ask(router: SocketAddr, request: &[u8], answer_len: usize) -> Result<Vec<u8>, String> {
    let socket = UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))).await.map_err(|e| e.to_string())?;
    socket.connect(router).await.map_err(|e| e.to_string())?;
    let mut wait = Duration::from_millis(250);
    let mut buf = [0u8; 64];
    for _ in 0..4 {
        socket.send(request).await.map_err(|e| e.to_string())?;
        match tokio::time::timeout(wait, socket.recv(&mut buf)).await {
            Ok(Ok(n)) if n >= answer_len && buf[0] == 0 && buf[1] == request[1] | 0x80 => {
                let code = u16::from_be_bytes([buf[2], buf[3]]);
                return if code == 0 { Ok(buf[..n].to_vec()) } else { Err(result_text(code).to_string()) };
            }
            Ok(Ok(_)) => continue,
            Ok(Err(e)) => return Err(format!("the router refused the question ({e}); is NAT-PMP or UPnP turned on?")),
            Err(_) => wait *= 2,
        }
    }
    Err(format!("the router at {} did not answer; turn on UPnP (NAT-PMP) there, or type the address", router.ip()))
}

fn result_text(code: u16) -> &'static str {
    match code {
        1 => "the router does not speak this version of NAT-PMP",
        2 => "the router does not allow this (NAT-PMP is turned off for this device)",
        3 => "the router has no connection to the internet right now",
        4 => "the router is out of room for forwarded ports",
        5 => "the router does not know this question",
        _ => "the router said no",
    }
}

/// Whether an address can be reached from the internet at all.
fn reachable(ip: Ipv4Addr) -> bool {
    !(ip.is_unspecified()
        || ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || is_shared(ip)
        || ip.is_broadcast()
        || ip.is_multicast())
}

/// Whether the router answers as one with UPnP does: to a NAT-PMP question for its address, or to a search for an
/// internet gateway (SSDP, sent to everyone on the network and to the router itself). Nothing is changed on it.
async fn has_upnp(gateway: Ipv4Addr, nat_pmp: SocketAddr, ssdp: SocketAddr) -> bool {
    if ask(nat_pmp, &[0, 0], 12).await.is_ok() {
        return true;
    }
    gateway_answers_search(gateway, ssdp).await
}

/// Searches for an internet gateway with SSDP, the way UPnP devices find one, and waits a moment for the router's
/// answer.
async fn gateway_answers_search(gateway: Ipv4Addr, ssdp: SocketAddr) -> bool {
    let Ok(socket) = UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0))).await else { return false };
    let _ = socket.set_multicast_ttl_v4(2);
    let search = format!(
        "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 1\r\nST: {}\r\n\r\n",
        "urn:schemas-upnp-org:device:InternetGatewayDevice:1"
    );
    let _ = socket.send_to(search.as_bytes(), ssdp).await;
    if ssdp.ip() != IpAddr::V4(gateway) {
        let _ = socket.send_to(search.as_bytes(), SocketAddr::from((gateway, ssdp.port()))).await;
    }
    let mut buf = [0u8; 2048];
    let until = tokio::time::Instant::now() + Duration::from_millis(1800);
    loop {
        let left = until.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return false;
        }
        match tokio::time::timeout(left, socket.recv_from(&mut buf)).await {
            Ok(Ok((n, from))) if from.ip() == IpAddr::V4(gateway) && is_gateway_answer(&buf[..n]) => return true,
            Ok(Ok(_)) => continue,
            _ => return false,
        }
    }
}

/// Whether an SSDP answer comes from an internet gateway: what a router with UPnP sends back.
fn is_gateway_answer(answer: &[u8]) -> bool {
    let text = String::from_utf8_lossy(answer).to_ascii_lowercase();
    text.starts_with("http/1.1 200")
        && (text.contains("internetgatewaydevice") || text.contains("wanipconnection") || text.contains("wanpppconnection"))
}

/// The router's public address.
async fn public_address(router: SocketAddr) -> Result<Ipv4Addr, String> {
    let answer = ask(router, &[0, 0], 12).await?;
    let ip = Ipv4Addr::new(answer[8], answer[9], answer[10], answer[11]);
    if !reachable(ip) {
        return Err(format!("the router's own address on the internet is {ip}, which is not reachable from outside (another router or the provider is in front of it)"));
    }
    Ok(ip)
}

/// The address an answer from a "what is my address" service names: Cloudflare's `ip=…` line, or the bare address.
pub fn address_in(answer: &str) -> Option<Ipv4Addr> {
    let text = answer.lines().find_map(|l| l.strip_prefix("ip=")).unwrap_or(answer);
    text.trim().parse::<Ipv4Addr>().ok().filter(|ip| reachable(*ip))
}

/// Asks the services, one after another, which address the home's connection has: for the owner's Look up button.
pub fn look_up(services: &[String]) -> Result<Ipv4Addr, String> {
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(8)).timeout(Duration::from_secs(12)).build();
    let mut why = String::from("no service to ask");
    for url in services {
        match agent.get(url).call().map_err(|e| e.to_string()).and_then(|r| r.into_string().map_err(|e| e.to_string())) {
            Ok(body) => match address_in(&body) {
                Some(ip) => return Ok(ip),
                None => why = format!("{url} did not name an address the internet can reach"),
            },
            Err(e) => why = format!("{url} did not answer ({e})"),
        }
    }
    Err(why)
}

/// 100.64.0.0/10: carrier-grade NAT, a provider's network, never reachable from outside.
fn is_shared(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 100 && (64..128).contains(&b)
}

/// Asks the router to forward a TCP port to this server. Answers the port it forwards from.
async fn map_port(router: SocketAddr, internal: u16, external: u16, seconds: u32) -> Result<u16, String> {
    let mut request = vec![0, 2, 0, 0];
    request.extend_from_slice(&internal.to_be_bytes());
    request.extend_from_slice(&external.to_be_bytes());
    request.extend_from_slice(&seconds.to_be_bytes());
    let answer = ask(router, &request, 16).await?;
    Ok(u16::from_be_bytes([answer[10], answer[11]]))
}

/// Keeps asking: at start, every half hour, and soon after the owner changes something.
pub fn start(app: AppState) {
    tokio::spawn(async move {
        loop {
            app.outside.refresh(&app).await;
            tokio::select! {
                _ = tokio::time::sleep(REFRESH) => {}
                _ = app.outside_changed.notified() => {}
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_read_from_what_the_services_answer() {
        assert_eq!(address_in("fl=1\nh=1.1.1.1\nip=203.0.113.7\nts=1\n"), Some(Ipv4Addr::new(203, 0, 113, 7)));
        assert_eq!(address_in(" 198.51.100.20\n"), Some(Ipv4Addr::new(198, 51, 100, 20)));
        assert_eq!(address_in("ip=192.168.1.2"), None, "a home address is no use from outside");
        assert_eq!(address_in("ip=100.72.1.9"), None, "nor a provider's shared one");
        assert_eq!(address_in("ip=2001:db8::1"), None);
        assert_eq!(address_in("<html>blocked</html>"), None);
    }

    #[test]
    fn typed_addresses_are_cleaned() {
        assert_eq!(clean_address("https://Kino.Example.com:8443/path").as_deref(), Some("kino.example.com"));
        assert_eq!(clean_address(" 203.0.113.9 ").as_deref(), Some("203.0.113.9"));
        assert_eq!(clean_address("203.0.113.9:8321").as_deref(), Some("203.0.113.9"));
        assert_eq!(clean_address("[2001:db8::1]:8321").as_deref(), Some("2001:db8::1"));
        assert_eq!(clean_address("2001:db8::1").as_deref(), Some("2001:db8::1"));
        assert_eq!(clean_address("home.duckdns.org.").as_deref(), Some("home.duckdns.org"));
        assert_eq!(clean_address(""), None);
        assert_eq!(clean_address("not a name"), None);
    }

    #[test]
    fn addresses_behind_another_nat_are_not_offered() {
        assert!(is_shared("100.64.1.2".parse().unwrap()));
        assert!(is_shared("100.127.255.255".parse().unwrap()));
        assert!(!is_shared("100.128.0.1".parse().unwrap()));
    }

    /// A stand-in router on a local port, answering NAT-PMP as a router does: its address, a forwarded port, and
    /// "not allowed" for anything else.
    fn router(public: [u8; 4]) -> SocketAddr {
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = socket.local_addr().unwrap();
        std::thread::spawn(move || {
            let mut buf = [0u8; 64];
            while let Ok((n, from)) = socket.recv_from(&mut buf) {
                let answer: Vec<u8> = match (n, buf[1]) {
                    (2, 0) => [vec![0, 128, 0, 0, 0, 0, 0, 9], public.to_vec()].concat(),
                    (12, 2) => vec![0, 130, 0, 0, 0, 0, 0, 9, buf[4], buf[5], 0x9c, 0x41, 0, 0, 0x0e, 0x10],
                    _ => vec![0, 128 | buf[1], 0, 2, 0, 0, 0, 9, 0, 0, 0, 0],
                };
                socket.send_to(&answer, from).unwrap();
            }
        });
        addr
    }

    #[tokio::test]
    async fn the_router_is_asked_for_its_address_and_to_forward_the_port() {
        let at = router([203, 0, 113, 9]);
        assert_eq!(public_address(at).await.unwrap(), Ipv4Addr::new(203, 0, 113, 9));
        assert_eq!(map_port(at, 8321, 8321, 3600).await.unwrap(), 40001);
        assert!(ask(at, &[0, 9], 12).await.unwrap_err().contains("does not allow"));
    }

    #[tokio::test]
    async fn a_router_behind_another_one_is_no_help() {
        let at = router([100, 70, 1, 2]);
        assert!(public_address(at).await.unwrap_err().contains("not reachable from outside"));
        let at = router([192, 168, 0, 10]);
        assert!(public_address(at).await.is_err());
    }

    #[tokio::test]
    async fn upnp_is_told_by_an_answer_to_either_question() {
        let local = Ipv4Addr::LOCALHOST;
        // A router answering NAT-PMP has UPnP; one answering nothing, or only the search with something else, has not.
        assert!(has_upnp(local, router([203, 0, 113, 9]), "127.0.0.1:9".parse().unwrap()).await);
        let quiet = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let nothing = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        assert!(!gateway_answers_search(local, nothing.local_addr().unwrap()).await);
        // A router answering the search for a gateway has it too.
        let ssdp = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let at = ssdp.local_addr().unwrap();
        std::thread::spawn(move || {
            let mut buf = [0u8; 1024];
            if let Ok((_, from)) = ssdp.recv_from(&mut buf) {
                let answer = "HTTP/1.1 200 OK\r\nST: urn:schemas-upnp-org:device:InternetGatewayDevice:1\r\nLOCATION: http://127.0.0.1:5000/rootDesc.xml\r\n\r\n";
                ssdp.send_to(answer.as_bytes(), from).unwrap();
            }
        });
        assert!(has_upnp(local, quiet.local_addr().unwrap(), at).await);
        assert!(is_gateway_answer(b"HTTP/1.1 200 OK\r\nST: urn:schemas-upnp-org:service:WANIPConnection:2\r\n\r\n"));
        assert!(!is_gateway_answer(b"HTTP/1.1 200 OK\r\nST: urn:dial-multiscreen-org:service:dial:1\r\n\r\n"));
        assert!(!is_gateway_answer(b"NOTIFY * HTTP/1.1\r\nNT: urn:schemas-upnp-org:device:InternetGatewayDevice:1\r\n\r\n"));
    }

    #[tokio::test]
    async fn silence_is_reported_in_words() {
        let quiet = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let error = public_address(quiet.local_addr().unwrap()).await.unwrap_err();
        assert!(error.contains("did not answer"), "{error}");
    }
}
