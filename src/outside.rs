//! Where apps find the server from outside the home network.
//!
//! Apps learn it while pairing at home, and again each time they are home. Two sources, in this order: the name or
//! address the owner typed (a dynamic-DNS name keeps working when the home's address changes), and the public
//! address the home router reports for itself. The router is asked with NAT-PMP, which UniFi, OpenWrt, pfSense and
//! most routers with UPnP turned on answer on the network's gateway: a question on the home network, nothing on the
//! internet. When the owner chooses, the router is also asked to forward the port, and asked again every half hour.
//! Only where the owner allows it, and the router does not say, the address is looked up on the internet instead
//! (Cloudflare, then ipify): the one question this module ever sends out.
//!
//! Settings: `outside.address` (typed, may be empty), `outside.port` (the port as seen from outside; empty: the
//! server's own), `outside.router` (`ask`: learn the public address, the default; `map`: also forward the port;
//! `off`: leave the router alone), `outside.lookup` (look the address up on the internet when the router does not
//! say; off unless switched on).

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
    /// Where the public address came from: `router`, or `internet` when it was looked up there.
    source: Option<&'static str>,
    /// The port the router forwards to this server, when it was asked to.
    mapped: Option<u16>,
    /// What went wrong asking the router.
    error: Option<String>,
    /// What went wrong looking the address up on the internet.
    lookup_error: Option<String>,
    checked_at: Option<i64>,
}

#[derive(Default)]
pub struct Outside {
    found: Mutex<Found>,
    /// One look at a time.
    busy: tokio::sync::Mutex<()>,
}

/// What the owner chose about the router.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Router {
    Off,
    Ask,
    Map,
}

/// Whether the owner allows the address to be looked up on the internet when the router does not say.
pub fn lookup_allowed(db: &Db) -> bool {
    db.setting_bool("outside.lookup", false)
}

pub fn router_setting(db: &Db) -> Router {
    match db.setting("outside.router").as_deref() {
        Some("off") => Router::Off,
        Some("map") => Router::Map,
        _ => Router::Ask,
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
        // What the router reports as its own address when that is not one the internet can reach.
        let mut router_said: Option<Ipv4Addr> = None;
        let listens_here = app.cfg.bind.ip().is_loopback();
        match (choice, gateway) {
            (Router::Off, _) => {}
            _ if listens_here => {
                found.error = Some("the server listens only on this machine, so nothing outside it can reach the server".into())
            }
            (_, None) => found.error = Some("the server sees no IPv4 gateway to ask".into()),
            (choice, Some(gateway)) => {
                let router = SocketAddr::from((gateway, NAT_PMP_PORT));
                match public_address(router).await {
                    Ok(ip) => {
                        found.public = Some(ip);
                        found.source = Some("router");
                    }
                    Err((e, said)) => {
                        found.error = Some(e);
                        router_said = said;
                    }
                }
                if choice == Router::Map && found.error.is_none() {
                    match map_port(router, port, external, MAPPING_SECONDS).await {
                        Ok(mapped) => found.mapped = Some(mapped),
                        Err(e) => found.error = Some(format!("the router did not forward the port: {e}")),
                    }
                }
            }
        }
        // The router did not say: where the owner allows it, the internet is asked. Not behind a provider's shared
        // address, which nothing outside can reach whatever it is called.
        if found.public.is_none() && !listens_here && !router_said.is_some_and(is_shared) && crate::api::blocking(|| lookup_allowed(db)) {
            if app.cfg.offline {
                found.lookup_error = Some("the server runs in offline mode, so nothing is fetched from the internet".into());
            } else {
                let services = app.cfg.ip_lookup.clone();
                match tokio::task::spawn_blocking(move || look_up(&services)).await {
                    Ok(Ok(ip)) => {
                        found.public = Some(ip);
                        found.source = Some("internet");
                    }
                    Ok(Err(e)) => found.lookup_error = Some(e),
                    Err(e) => found.lookup_error = Some(e.to_string()),
                }
            }
        }
        if let Some(e) = &found.error {
            tracing::debug!("outside address: {e}");
        }
        if let Some(e) = &found.lookup_error {
            tracing::warn!("looking up the home's address on the internet: {e}");
        }
        *self.found.lock().unwrap() = found;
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
            "source": found.source,
            "mapped": found.mapped,
            "error": found.error,
            "lookup": crate::api::blocking(|| lookup_allowed(&app.db)),
            "lookup_error": found.lookup_error,
            "checked_at": found.checked_at,
        });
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

/// The router's public address. When the router answers with one the internet cannot reach, that one comes with the
/// reason.
async fn public_address(router: SocketAddr) -> Result<Ipv4Addr, (String, Option<Ipv4Addr>)> {
    let answer = ask(router, &[0, 0], 12).await.map_err(|e| (e, None))?;
    let ip = Ipv4Addr::new(answer[8], answer[9], answer[10], answer[11]);
    if !reachable(ip) {
        return Err((
            format!("the router's own address on the internet is {ip}, which is not reachable from outside (another router or the provider is in front of it)"),
            Some(ip),
        ));
    }
    Ok(ip)
}

/// The address an answer from a "what is my address" service names: Cloudflare's `ip=…` line, or the bare address.
pub fn address_in(answer: &str) -> Option<Ipv4Addr> {
    let text = answer.lines().find_map(|l| l.strip_prefix("ip=")).unwrap_or(answer);
    text.trim().parse::<Ipv4Addr>().ok().filter(|ip| reachable(*ip))
}

/// Asks the services, one after another, which address the home's connection has.
fn look_up(services: &[String]) -> Result<Ipv4Addr, String> {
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
        assert!(public_address(at).await.unwrap_err().0.contains("not reachable from outside"));
        let at = router([192, 168, 0, 10]);
        assert!(public_address(at).await.is_err());
    }

    #[tokio::test]
    async fn silence_is_reported_in_words() {
        let quiet = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let error = public_address(quiet.local_addr().unwrap()).await.unwrap_err();
        assert!(error.0.contains("did not answer"), "{}", error.0);
    }
}
