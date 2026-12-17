//! Where does a connection come from: the home network, or outside it?
//!
//! Everything the server decides about trust starts here, so the rules are
//! deliberately conservative. A connection counts as "home" only when
//!
//! * its address is in a home range (loopback, the private IPv4 ranges,
//!   link-local, IPv6 unique-local, and the IPv6 prefixes this machine's own
//!   interfaces are on), **and**
//! * it did not arrive through the network's gateway — a router or container
//!   bridge that rewrites source addresses makes every connection look local,
//!   **and**
//! * it carries no sign of having passed through a proxy, unless that proxy
//!   is listed as trusted, in which case the address it reports is judged
//!   instead.
//!
//! Anything else is "outside". The web interface cannot widen these rules:
//! home ranges and trusted proxies are start-up options only.

use anyhow::{bail, Context, Result};
use axum::http::HeaderMap;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// An address range in CIDR form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Net {
    addr: IpAddr,
    len: u8,
}

impl Net {
    pub fn parse(text: &str) -> Result<Net> {
        let text = text.trim();
        let (addr, len) = match text.split_once('/') {
            Some((a, l)) => (a, Some(l)),
            None => (text, None),
        };
        let addr: IpAddr = addr.parse().with_context(|| format!("\"{text}\" is not an address or CIDR range"))?;
        let max = if addr.is_ipv4() { 32 } else { 128 };
        let len = match len {
            Some(l) => l.parse::<u8>().ok().filter(|l| *l <= max).with_context(|| format!("\"{text}\" has an invalid prefix length"))?,
            None => max,
        };
        Ok(Net::new(addr, len))
    }

    pub fn new(addr: IpAddr, len: u8) -> Net {
        let addr = match addr {
            IpAddr::V4(a) => IpAddr::V4(Ipv4Addr::from(u32::from(a) & mask32(len))),
            IpAddr::V6(a) => IpAddr::V6(Ipv6Addr::from(u128::from(a) & mask128(len))),
        };
        Net { addr, len }
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.addr, ip) {
            (IpAddr::V4(n), IpAddr::V4(i)) => u32::from(i) & mask32(self.len) == u32::from(n),
            (IpAddr::V6(n), IpAddr::V6(i)) => u128::from(i) & mask128(self.len) == u128::from(n),
            _ => false,
        }
    }
}

fn mask32(len: u8) -> u32 {
    if len == 0 {
        0
    } else {
        u32::MAX << (32 - len.min(32))
    }
}
fn mask128(len: u8) -> u128 {
    if len == 0 {
        0
    } else {
        u128::MAX << (128 - len.min(128))
    }
}

impl fmt::Display for Net {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.addr, self.len)
    }
}

/// Ranges that are home unless the operator says otherwise.
pub const DEFAULT_HOME: &[&str] =
    &["127.0.0.0/8", "10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "169.254.0.0/16", "::1/128", "fe80::/10", "fc00::/7"];

/// Start-up options that define "home". Never changed while running.
#[derive(Clone, Debug)]
pub struct NetPolicy {
    pub home: Vec<Net>,
    /// Ranges the operator listed by hand. They win over the gateway rule.
    pub explicit: Vec<Net>,
    /// Add the IPv6 prefixes this machine is directly connected to.
    pub auto_v6: bool,
    pub trusted_proxies: Vec<Net>,
}

impl NetPolicy {
    /// `home`: empty keeps the built-in list; entries replace it (loopback
    /// always stays); a list that starts with `+` is added to it instead.
    pub fn from_args(home: &[String], proxies: &[String]) -> Result<NetPolicy> {
        let entries: Vec<&str> = home.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
        let additive = entries.first().is_none_or(|e| e.starts_with('+'));
        let explicit = entries.iter().map(|e| Net::parse(e.trim_start_matches('+'))).collect::<Result<Vec<_>>>().context("--home-nets")?;
        let mut home: Vec<Net> = if additive {
            DEFAULT_HOME.iter().map(|n| Net::parse(n).expect("built-in range")).collect()
        } else {
            vec![Net::parse("127.0.0.0/8")?, Net::parse("::1/128")?]
        };
        for n in &explicit {
            if n.len == 0 {
                bail!("--home-nets: {n} would make the whole internet count as home");
            }
            if !home.contains(n) {
                home.push(*n);
            }
        }
        let trusted_proxies = proxies
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(Net::parse)
            .collect::<Result<Vec<_>>>()
            .context("--trusted-proxies")?;
        Ok(NetPolicy { home, explicit, auto_v6: additive, trusted_proxies })
    }
}

/// What this machine's own network setup says, re-read once a minute.
#[derive(Clone, Debug, Default)]
pub struct LocalNet {
    /// IPv6 prefixes of the networks this machine is directly attached to.
    pub onlink_v6: Vec<Net>,
    /// Default gateways (the router, or a container bridge).
    pub gateways: Vec<IpAddr>,
}

fn is_global_v6(a: &Ipv6Addr) -> bool {
    a.segments()[0] & 0xe000 == 0x2000
}

/// `/proc/net/route`: the IPv4 default gateways.
#[cfg_attr(windows, allow(dead_code))]
fn parse_v4_routes(text: &str) -> Vec<IpAddr> {
    let mut out = Vec::new();
    for line in text.lines().skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 4 || f[1] != "00000000" {
            continue;
        }
        let flags = u32::from_str_radix(f[3], 16).unwrap_or(0);
        if flags & 0x2 == 0 {
            continue; // not via a gateway
        }
        if let Ok(raw) = u32::from_str_radix(f[2], 16) {
            let ip = IpAddr::V4(Ipv4Addr::from(raw.to_ne_bytes()));
            if raw != 0 && !out.contains(&ip) {
                out.push(ip);
            }
        }
    }
    out
}

/// `/proc/net/ipv6_route`: default gateways and directly connected global prefixes.
#[cfg_attr(windows, allow(dead_code))]
fn parse_v6_routes(text: &str) -> (Vec<IpAddr>, Vec<Net>) {
    let (mut gateways, mut onlink) = (Vec::new(), Vec::new());
    for line in text.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 10 {
            continue;
        }
        let (Ok(dest), Ok(len), Ok(hop), Ok(flags)) =
            (u128::from_str_radix(f[0], 16), u8::from_str_radix(f[1], 16), u128::from_str_radix(f[4], 16), u32::from_str_radix(f[8], 16))
        else {
            continue;
        };
        if flags & 0x1 == 0 || flags & 0x200 != 0 || f[9] == "lo" {
            continue; // down, unreachable, or the machine's own addresses
        }
        if dest == 0 && len == 0 && flags & 0x2 != 0 && hop != 0 {
            let ip = IpAddr::V6(Ipv6Addr::from(hop));
            if !gateways.contains(&ip) {
                gateways.push(ip);
            }
        } else if hop == 0 && flags & 0x2 == 0 && (48..=64).contains(&len) && is_global_v6(&Ipv6Addr::from(dest)) {
            let net = Net::new(IpAddr::V6(Ipv6Addr::from(dest)), len);
            if !onlink.contains(&net) {
                onlink.push(net);
            }
        }
    }
    (gateways, onlink)
}

/// What Windows says of its routes: the gateways, and the public IPv6 networks an adapter is on.
#[cfg(windows)]
fn discover() -> LocalNet {
    let (gateways, networks) = crate::os::routes();
    LocalNet {
        gateways,
        onlink_v6: networks
            .into_iter()
            .filter(|(net, len)| (48..=64).contains(len) && is_global_v6(net))
            .map(|(net, len)| Net::new(IpAddr::V6(net), len))
            .collect(),
    }
}

#[cfg(not(windows))]
fn discover() -> LocalNet {
    let mut local = LocalNet::default();
    if let Ok(text) = std::fs::read_to_string("/proc/net/route") {
        local.gateways = parse_v4_routes(&text);
    }
    if let Ok(text) = std::fs::read_to_string("/proc/net/ipv6_route") {
        let (gateways, onlink) = parse_v6_routes(&text);
        local.gateways.extend(gateways);
        local.onlink_v6 = onlink;
    }
    local
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    HomeRange,
    Listed,
    OutsideAddress,
    Gateway,
    UnknownProxy,
    ProxyGaveNoAddress,
    ForeignHost,
}

impl Reason {
    /// One plain sentence for the person looking at a refusal.
    pub fn explain(self) -> &'static str {
        match self {
            Reason::HomeRange | Reason::Listed => "This address is on the home network.",
            Reason::OutsideAddress => "This address is not on the home network.",
            Reason::Gateway => {
                "This connection arrives through the network's gateway, so the server cannot tell whether it started inside the home network."
            }
            Reason::UnknownProxy => "This connection came through a proxy that the server has not been told to trust.",
            Reason::ProxyGaveNoAddress => "The proxy in front of the server did not say who is connecting.",
            Reason::ForeignHost => "The server was reached under a name it does not know as a home-network name.",
        }
    }
}

/// The verdict on one request.
#[derive(Clone, Debug)]
pub struct Seen {
    /// The client, as far as it can be established.
    pub ip: IpAddr,
    pub home: bool,
    pub reason: Reason,
    /// The client reached a trusted proxy over HTTPS.
    pub https: bool,
    /// The request came through a trusted proxy, which vouched for `ip`.
    pub via_proxy: bool,
}

/// Headers a proxy, tunnel or CDN adds. A home browser never sends them.
const PROXY_HEADERS: &[&str] = &[
    "x-forwarded-for",
    "forwarded",
    "x-real-ip",
    "x-forwarded-host",
    "x-forwarded-proto",
    "x-forwarded-server",
    "via",
    "cf-connecting-ip",
    "true-client-ip",
    "x-client-ip",
];

/// `203.0.113.7`, `203.0.113.7:4711`, `[2001:db8::1]:4711`.
fn parse_forwarded_ip(text: &str) -> Option<IpAddr> {
    let t = text.trim();
    if let Ok(ip) = t.parse::<IpAddr>() {
        return Some(ip.to_canonical());
    }
    if let Ok(sa) = t.parse::<std::net::SocketAddr>() {
        return Some(sa.ip().to_canonical());
    }
    None
}

pub fn classify(peer: IpAddr, headers: &HeaderMap, policy: &NetPolicy, local: &LocalNet) -> Seen {
    let peer = peer.to_canonical();
    let judge = |ip: IpAddr, https: bool| -> Seen {
        let (home, reason) = if policy.explicit.iter().any(|n| n.contains(ip)) {
            (true, Reason::Listed)
        } else if local.gateways.contains(&ip) {
            (false, Reason::Gateway)
        } else if policy.home.iter().any(|n| n.contains(ip)) || (policy.auto_v6 && local.onlink_v6.iter().any(|n| n.contains(ip))) {
            (true, Reason::HomeRange)
        } else {
            (false, Reason::OutsideAddress)
        };
        Seen { ip, home, reason, https, via_proxy: false }
    };

    if policy.trusted_proxies.iter().any(|n| n.contains(peer)) {
        // The right-most address that is not itself a trusted proxy is the
        // one our proxy saw; anything further left was supplied by the client.
        let mut client = None;
        for value in headers.get_all("x-forwarded-for") {
            for part in value.to_str().unwrap_or("").split(',') {
                match parse_forwarded_ip(part) {
                    Some(ip) => client = Some(ip).filter(|ip| !policy.trusted_proxies.iter().any(|n| n.contains(*ip))).or(client),
                    None => client = None, // an unreadable hop: do not trust what came before it
                }
            }
        }
        let https = headers.get("x-forwarded-proto").and_then(|v| v.to_str().ok()).is_some_and(|v| v.trim().eq_ignore_ascii_case("https"));
        return match client {
            Some(ip) => Seen { via_proxy: true, ..judge(ip, https) },
            None => Seen { ip: peer, home: false, reason: Reason::ProxyGaveNoAddress, https, via_proxy: true },
        };
    }
    if has_proxy_headers(headers) {
        return Seen { ip: peer, home: false, reason: Reason::UnknownProxy, https: false, via_proxy: false };
    }
    judge(peer, false)
}

/// True when a request carries any header that proxies, tunnels and CDNs add.
pub fn has_proxy_headers(headers: &HeaderMap) -> bool {
    PROXY_HEADERS.iter().any(|h| headers.contains_key(*h))
}

/// Holds the policy and the periodically refreshed view of the local network.
pub struct Access {
    pub policy: NetPolicy,
    local: Mutex<(Instant, Arc<LocalNet>)>,
    refused: Mutex<std::collections::HashMap<IpAddr, Instant>>,
}

impl Access {
    pub fn new(policy: NetPolicy) -> Access {
        Access { policy, local: Mutex::new((Instant::now(), Arc::new(discover()))), refused: Mutex::new(Default::default()) }
    }

    /// True when a refusal of this address should be logged: once an hour
    /// each, so a scanner cannot fill the log.
    pub fn note_refusal(&self, ip: IpAddr) -> bool {
        let mut seen = self.refused.lock().unwrap();
        if seen.len() > 2000 {
            seen.clear();
        }
        match seen.get(&ip) {
            Some(at) if at.elapsed() < Duration::from_secs(3600) => false,
            _ => {
                seen.insert(ip, Instant::now());
                true
            }
        }
    }

    pub fn local(&self) -> Arc<LocalNet> {
        let mut guard = self.local.lock().unwrap();
        if guard.0.elapsed() > Duration::from_secs(60) {
            *guard = (Instant::now(), Arc::new(discover()));
        }
        guard.1.clone()
    }

    pub fn classify(&self, peer: IpAddr, headers: &HeaderMap) -> Seen {
        classify(peer, headers, &self.policy, &self.local())
    }

    /// Every range that currently counts as home, for display.
    pub fn home_ranges(&self) -> Vec<String> {
        let mut out: Vec<String> = self.policy.home.iter().map(Net::to_string).collect();
        if self.policy.auto_v6 {
            out.extend(self.local().onlink_v6.iter().map(Net::to_string));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }
    fn headers(list: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in list {
            h.append(*k, HeaderValue::from_str(v).unwrap());
        }
        h
    }
    fn policy(home: &[&str], proxies: &[&str]) -> NetPolicy {
        let home: Vec<String> = home.iter().map(|s| s.to_string()).collect();
        let proxies: Vec<String> = proxies.iter().map(|s| s.to_string()).collect();
        NetPolicy::from_args(&home, &proxies).unwrap()
    }
    fn local() -> LocalNet {
        LocalNet { onlink_v6: vec![Net::parse("2001:db8:8a00:1c::/64").unwrap()], gateways: vec![ip("192.168.2.1")] }
    }

    #[test]
    fn ranges() {
        let n = Net::parse("192.168.2.77/24").unwrap();
        assert_eq!(n.to_string(), "192.168.2.0/24");
        assert!(n.contains(ip("192.168.2.255")) && !n.contains(ip("192.168.3.0")) && !n.contains(ip("::1")));
        assert!(Net::parse("0.0.0.0/0").unwrap().contains(ip("8.8.8.8")));
        assert!(Net::parse("fc00::/7").unwrap().contains(ip("fd12:3456::1")) && !Net::parse("fc00::/7").unwrap().contains(ip("fe80::1")));
        assert!(Net::parse("10.1.2.3").unwrap().contains(ip("10.1.2.3")) && !Net::parse("10.1.2.3").unwrap().contains(ip("10.1.2.4")));
        for bad in ["", "10.0.0.0/33", "banana", "10.0.0.0/x", "::1/129"] {
            assert!(Net::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn home_and_outside_addresses() {
        let (p, l) = (policy(&[], &[]), local());
        let none = HeaderMap::new();
        for home in ["127.0.0.1", "192.168.2.34", "10.9.8.7", "172.16.0.5", "172.31.255.1", "169.254.3.4", "::1", "fe80::1234", "fd00::5"] {
            assert!(classify(ip(home), &none, &p, &l).home, "{home} should be home");
        }
        // The machine's own IPv6 network is home even though the addresses are public.
        assert!(classify(ip("2001:db8:8a00:1c:1234::9"), &none, &p, &l).home);
        for outside in ["8.8.8.8", "203.0.113.9", "172.32.0.1", "100.64.1.2", "192.169.0.1", "2001:4860:4860::8888", "2001:db8:8a00:1d::1"]
        {
            let s = classify(ip(outside), &none, &p, &l);
            assert!(!s.home && s.reason == Reason::OutsideAddress, "{outside} should be outside");
        }
        // An IPv4 client on a dual-stack socket shows up as ::ffff:a.b.c.d.
        assert!(classify(ip("::ffff:192.168.2.34"), &none, &p, &l).home);
        assert!(!classify(ip("::ffff:8.8.8.8"), &none, &p, &l).home);
    }

    #[test]
    fn the_gateway_is_not_a_home_client() {
        let (p, l) = (policy(&[], &[]), local());
        let s = classify(ip("192.168.2.1"), &HeaderMap::new(), &p, &l);
        assert!(!s.home && s.reason == Reason::Gateway);
        // …unless the operator lists it by hand.
        let p = policy(&["+192.168.2.1"], &[]);
        let s = classify(ip("192.168.2.1"), &HeaderMap::new(), &p, &l);
        assert!(s.home && s.reason == Reason::Listed);
    }

    #[test]
    fn replacing_the_home_list() {
        let l = local();
        let p = policy(&["192.168.2.0/24"], &[]);
        let none = HeaderMap::new();
        assert!(classify(ip("192.168.2.34"), &none, &p, &l).home);
        assert!(classify(ip("127.0.0.1"), &none, &p, &l).home, "loopback always stays");
        assert!(!classify(ip("192.168.3.34"), &none, &p, &l).home, "a guest network is outside once the list is replaced");
        assert!(!classify(ip("2001:db8:8a00:1c::9"), &none, &p, &l).home, "no automatic IPv6 either");
        let p = policy(&["+100.64.0.0/10"], &[]);
        assert!(classify(ip("100.101.102.103"), &none, &p, &l).home && classify(ip("192.168.3.34"), &none, &p, &l).home);
        assert!(NetPolicy::from_args(&["0.0.0.0/0".to_string()], &[]).is_err());
    }

    #[test]
    fn proxies_fail_closed() {
        let (p, l) = (policy(&[], &[]), local());
        // A reverse proxy on the same machine makes everything arrive from 127.0.0.1.
        for h in ["x-forwarded-for", "forwarded", "x-real-ip", "via", "cf-connecting-ip", "x-forwarded-proto"] {
            let s = classify(ip("127.0.0.1"), &headers(&[(h, "192.168.2.34")]), &p, &l);
            assert!(!s.home && s.reason == Reason::UnknownProxy, "{h}");
        }
    }

    #[test]
    fn trusted_proxy_reports_the_client() {
        let l = local();
        let p = policy(&[], &["127.0.0.1", "10.0.0.2"]);
        let via = |xff: &str| classify(ip("127.0.0.1"), &headers(&[("x-forwarded-for", xff), ("x-forwarded-proto", "https")]), &p, &l);
        assert!(via("192.168.2.34").home && via("192.168.2.34").https);
        assert!(!via("203.0.113.9").home);
        assert_eq!(via("203.0.113.9").ip, ip("203.0.113.9"));
        // A client cannot talk its way in by sending its own X-Forwarded-For.
        assert!(!via("192.168.2.34, 203.0.113.9").home);
        assert!(!via("127.0.0.1, 203.0.113.9").home);
        // Chains of our own proxies are skipped from the right.
        assert!(via("192.168.2.34, 10.0.0.2").home);
        assert_eq!(via("203.0.113.9, 10.0.0.2").ip, ip("203.0.113.9"));
        assert_eq!(via("203.0.113.9:51234").ip, ip("203.0.113.9"));
        assert_eq!(via("[2001:db8::7]:443").ip, ip("2001:db8::7"));
        // No usable address: outside.
        assert!(!via("unknown").home && via("unknown").reason == Reason::ProxyGaveNoAddress);
        assert!(!via("192.168.2.34, garbage").home);
        let s = classify(ip("127.0.0.1"), &HeaderMap::new(), &p, &l);
        assert!(!s.home && s.reason == Reason::ProxyGaveNoAddress);
        // Two X-Forwarded-For header lines are read in order.
        let two = headers(&[("x-forwarded-for", "192.168.2.34"), ("x-forwarded-for", "203.0.113.9")]);
        assert!(!classify(ip("127.0.0.1"), &two, &p, &l).home);
        // A peer that is not the trusted proxy gets no say.
        let s = classify(ip("192.168.2.50"), &headers(&[("x-forwarded-for", "192.168.2.34")]), &p, &l);
        assert!(!s.home && s.reason == Reason::UnknownProxy);
    }

    #[test]
    fn route_tables() {
        let v4 = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
                  eth0\t00000000\t0102A8C0\t0003\t0\t0\t100\t00000000\t0\t0\t0\n\
                  eth0\t0002A8C0\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\t0\t0\n";
        assert_eq!(parse_v4_routes(v4), vec![ip("192.168.2.1")]);
        let v6 = "20010db88a00001c0000000000000000 40 00000000000000000000000000000000 00 00000000000000000000000000000000 00000100 00000001 00000000 00000001     eth0\n\
                  fe800000000000000000000000000000 40 00000000000000000000000000000000 00 00000000000000000000000000000000 00000100 00000001 00000000 00000001     eth0\n\
                  00000000000000000000000000000000 00 00000000000000000000000000000000 00 fe80000000000000021122fffe334455 00000400 00000001 00000000 00000003     eth0\n\
                  20010db88a00001c021122fffe334455 80 00000000000000000000000000000000 00 00000000000000000000000000000000 00000000 00000002 00000000 80200001       lo\n\
                  20010db88a0000000000000000000000 38 00000000000000000000000000000000 00 00000000000000000000000000000000 00000400 00000001 00000000 00000201       lo\n";
        let (gw, onlink) = parse_v6_routes(v6);
        assert_eq!(gw, vec![ip("fe80::211:22ff:fe33:4455")]);
        assert_eq!(onlink.iter().map(Net::to_string).collect::<Vec<_>>(), vec!["2001:db8:8a00:1c::/64"]);
    }
}
