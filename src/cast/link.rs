//! One connection to one television, and the conversation held over it.
//!
//! A Chromecast listens on port 8009 for TLS. Over that the server opens
//! Google's own player on the television (the "Default Media Receiver", which
//! plays whatever address it is handed), hands it the address of the film on
//! this server, and from then on tells it to pause, go on, jump or stop. The
//! television fetches the film by itself; nothing of it passes through here.

use super::wire::{self, Message};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_rustls::client::TlsStream;
use tokio_rustls::TlsConnector;

/// Google's Default Media Receiver: the player every Chromecast has, for media given by address.
const APP: &str = "CC1AD845";
const NS_CONNECTION: &str = "urn:x-cast:com.google.cast.tp.connection";
const NS_HEARTBEAT: &str = "urn:x-cast:com.google.cast.tp.heartbeat";
const NS_RECEIVER: &str = "urn:x-cast:com.google.cast.receiver";
const NS_MEDIA: &str = "urn:x-cast:com.google.cast.media";
const SENDER: &str = "sender-0";
/// What an HLS playlist is, to a television.
pub const HLS: &str = "application/x-mpegURL";
const RECEIVER: &str = "receiver-0";

/// How long a television gets to answer a connection, and each write to be taken.
const CONNECT_WAIT: Duration = Duration::from_secs(6);
/// How long its player gets to start.
const LAUNCH_WAIT: Duration = Duration::from_secs(25);
/// How long it gets to say anything about a film it was handed.
const LOAD_WAIT: Duration = Duration::from_secs(45);
/// A television that has said nothing for this long is gone.
const SILENCE: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Connecting, opening the player, or waiting for the first word about the film.
    Starting,
    Buffering,
    Playing,
    Paused,
    /// The film ran to its end.
    Ended,
    /// Stopped: from here, with the television's own remote, or by something else taking the television over.
    Stopped,
    Failed,
}

impl State {
    /// Nothing more will happen on this connection.
    pub fn over(self) -> bool {
        matches!(self, State::Ended | State::Stopped | State::Failed)
    }
}

#[derive(Debug, Clone)]
pub struct Status {
    pub state: State,
    /// Where the television last said it was, in seconds, and when it said so.
    pub position: f64,
    pub at: Instant,
    pub duration: f64,
    /// Why it failed or stopped, when there is something to say.
    pub error: Option<String>,
}

impl Status {
    pub fn new(start: f64, duration: f64) -> Status {
        Status { state: State::Starting, position: start, at: Instant::now(), duration, error: None }
    }

    /// Where the film is now: a television reports its position about once a second, and plays on in between.
    pub fn position_now(&self) -> f64 {
        let p = if self.state == State::Playing { self.position + self.at.elapsed().as_secs_f64() } else { self.position };
        if self.duration > 0.0 {
            p.min(self.duration)
        } else {
            p
        }
    }
}

/// Subtitles to show: WebVTT by address.
#[derive(Debug, Clone)]
pub struct TextTrack {
    pub url: String,
    pub name: String,
    pub language: String,
}

/// What a television is asked to play.
#[derive(Debug, Clone)]
pub struct Media {
    /// An address the television can reach: an HLS playlist, or the file itself.
    pub url: String,
    pub content_type: &'static str,
    pub title: String,
    /// A second line under the title: the show and episode, or the year.
    pub subtitle: Option<String>,
    pub poster: Option<String>,
    pub start: f64,
    pub duration: f64,
    pub text: Option<TextTrack>,
    /// A channel of live television: it has no beginning to start at and no end.
    pub live: bool,
}

#[derive(Debug)]
pub enum Cmd {
    Load(Box<Media>),
    Play,
    Pause,
    Seek(f64),
    Stop,
    /// Hangs up without touching the television: another connection plays on it now.
    Leave,
    /// Stops the film on the television, which never began, saying why.
    GiveUp(String),
}

/// A television presents a certificate it made itself, which no authority
/// signs: there is nothing to check it against, and every Cast sender accepts
/// it. The connection never leaves the home network.
#[derive(Debug)]
struct AnyCertificate(Arc<CryptoProvider>);

impl ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

fn tls_config() -> Result<Arc<ClientConfig>, String> {
    // ring rather than aws-lc-rs keeps the build free of a C toolchain. What it lacks, post-quantum key
    // exchange, no Cast device offers.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AnyCertificate(provider)))
        .with_no_client_auth();
    Ok(Arc::new(config))
}

type Stream = TlsStream<TcpStream>;

/// The handle the rest of the server holds on a television that is playing.
pub struct Link {
    cmds: mpsc::UnboundedSender<Cmd>,
    /// What the television last said, shared with the conversation that hears it.
    pub status: Arc<Mutex<Status>>,
    /// How long the television takes to answer a sign of life, in milliseconds; 0 until it has answered one.
    trip: Arc<AtomicU32>,
}

impl Link {
    /// Passes an order on. False when the conversation is already over.
    pub fn send(&self, cmd: Cmd) -> bool {
        self.cmds.send(cmd).is_ok()
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    /// A sign of life to the television and its answer, there and back, in milliseconds: how far away it is. The
    /// quickest of the last few, as one slow answer says the television was busy, not that it moved.
    pub fn trip_ms(&self) -> Option<u32> {
        Some(self.trip.load(Ordering::Relaxed)).filter(|ms| *ms > 0)
    }
}

/// A TLS connection to a Cast device, and this server's address on it.
async fn open(addr: SocketAddr) -> Result<(Stream, IpAddr), String> {
    let tcp = match timeout(CONNECT_WAIT, TcpStream::connect(addr)).await {
        Err(_) => return Err(format!("nothing answered at {addr}{}", elsewhere(addr))),
        Ok(Err(e)) => return Err(format!("{addr} could not be reached ({e}){}", elsewhere(addr))),
        Ok(Ok(s)) => s,
    };
    let local = tcp.local_addr().map_err(|e| e.to_string())?.ip().to_canonical();
    let _ = tcp.set_nodelay(true);
    let connector = TlsConnector::from(tls_config()?);
    let name = ServerName::IpAddress(addr.ip().into());
    match timeout(CONNECT_WAIT, connector.connect(name, tcp)).await {
        Err(_) => Err(format!("something answers at {addr}, but not the way a Chromecast does")),
        Ok(Err(e)) => Err(format!("something answers at {addr}, but not the way a Chromecast does ({e})")),
        Ok(Ok(s)) => Ok((s, local)),
    }
}

/// Said when a television that was found does not answer and sits on none of this server's own networks. A router
/// that passes announcements between its networks (as UniFi does) while its firewall drops everything else is the
/// usual reason, and letting the server through is the one thing to do about it.
fn elsewhere(addr: SocketAddr) -> String {
    let IpAddr::V4(there) = addr.ip().to_canonical() else { return String::new() };
    let Ok(interfaces) = if_addrs::get_if_addrs() else { return String::new() };
    let own: Vec<(Ipv4Addr, Ipv4Addr)> = interfaces
        .iter()
        .filter_map(|i| match &i.addr {
            if_addrs::IfAddr::V4(a) => Some((a.ip, a.netmask)),
            if_addrs::IfAddr::V6(_) => None,
        })
        .collect();
    // The address the server would send from toward it: choosing a route sends nothing.
    let toward = std::net::UdpSocket::bind("0.0.0.0:0").and_then(|s| s.connect(addr).and_then(|()| s.local_addr())).ok().and_then(|a| {
        match a.ip() {
            IpAddr::V4(ip) => Some(ip),
            IpAddr::V6(_) => None,
        }
    });
    match apart(there, &own, toward) {
        Some(here) => format!(
            ". The TV is on another network than this server ({here}): the router has to let the server reach it on TCP port {}",
            addr.port()
        ),
        None => String::new(),
    }
}

/// This server's address, when a television's is on none of the networks the server is on itself.
fn apart(there: Ipv4Addr, own: &[(Ipv4Addr, Ipv4Addr)], toward: Option<Ipv4Addr>) -> Option<Ipv4Addr> {
    let holds = |&(ip, mask): &(Ipv4Addr, Ipv4Addr)| u32::from(ip) & u32::from(mask) == u32::from(there) & u32::from(mask);
    if there.is_loopback() || own.is_empty() || own.iter().any(holds) {
        return None;
    }
    let usable = |ip: &Ipv4Addr| !ip.is_unspecified() && !ip.is_loopback();
    toward.filter(usable).or_else(|| own.iter().map(|&(ip, _)| ip).find(usable))
}

/// Reads one message straight off a stream.
async fn read_one(stream: &mut Stream) -> Option<Message> {
    let mut len = [0u8; 4];
    stream.read_exact(&mut len).await.ok()?;
    let len = u32::from_be_bytes(len) as usize;
    if len > wire::MAX_LEN {
        return None;
    }
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body).await.ok()?;
    wire::decode(&body)
}

fn to_receiver(namespace: &str, payload: Value) -> Vec<u8> {
    wire::encode(&Message {
        source: SENDER.into(),
        destination: RECEIVER.into(),
        namespace: namespace.into(),
        payload: payload.to_string(),
    })
}

/// Whether a Cast device listens at `addr`: it is asked what it runs, and
/// nothing is started on it.
pub async fn check(addr: SocketAddr) -> Result<(), String> {
    let (mut stream, _) = open(addr).await?;
    let asked = async {
        stream.write_all(&to_receiver(NS_CONNECTION, json!({ "type": "CONNECT" }))).await?;
        stream.write_all(&to_receiver(NS_RECEIVER, json!({ "type": "GET_STATUS", "requestId": 1 }))).await?;
        stream.flush().await
    };
    if timeout(CONNECT_WAIT, asked).await.map(|r| r.is_ok()) != Ok(true) {
        return Err(format!("{addr} took the connection, then dropped it"));
    }
    let answered = timeout(CONNECT_WAIT, async {
        while let Some(m) = read_one(&mut stream).await {
            if m.namespace == NS_RECEIVER && m.payload.contains("RECEIVER_STATUS") {
                return true;
            }
        }
        false
    })
    .await;
    let _ = stream.write_all(&to_receiver(NS_CONNECTION, json!({ "type": "CLOSE" }))).await;
    let _ = timeout(Duration::from_secs(2), stream.shutdown()).await;
    match answered {
        Ok(true) => Ok(()),
        _ => Err(format!("something at {addr} speaks TLS, but did not answer as a Chromecast")),
    }
}

/// Connects to a television and opens its player. Gives the handle, and the
/// address of this server as the television sees it: the one to put in the
/// address of the film. The error says, in words for the person at the
/// screen, what the television did instead.
pub async fn connect(addr: SocketAddr) -> Result<(Link, IpAddr), String> {
    let (stream, local) = open(addr).await?;
    let (rd, wr) = tokio::io::split(stream);
    let (in_tx, incoming) = mpsc::unbounded_channel();
    let reader = tokio::spawn(read_loop(rd, in_tx));
    let (cmds, cmd_rx) = mpsc::unbounded_channel();
    let status = Arc::new(Mutex::new(Status::new(0.0, 0.0)));
    let trip = Arc::new(AtomicU32::new(0));
    let mut driver = Driver {
        wr,
        shared: status.clone(),
        trip: trip.clone(),
        pinged: None,
        trips: Default::default(),
        request: 0,
        transport: None,
        app_session: None,
        media_session: None,
        old_session: None,
        waiting: None,
        launched: Instant::now(),
        loading: None,
        heard: Instant::now(),
    };
    tokio::spawn(async move {
        let end = driver.run(incoming, cmd_rx).await;
        driver.finish(end).await;
        reader.abort();
    });
    Ok((Link { cmds, status, trip }, local))
}

async fn read_loop(mut rd: ReadHalf<Stream>, tx: mpsc::UnboundedSender<Message>) {
    loop {
        let mut len = [0u8; 4];
        if rd.read_exact(&mut len).await.is_err() {
            break;
        }
        let len = u32::from_be_bytes(len) as usize;
        if len > wire::MAX_LEN {
            break;
        }
        let mut body = vec![0u8; len];
        if rd.read_exact(&mut body).await.is_err() {
            break;
        }
        if let Some(m) = wire::decode(&body) {
            if tx.send(m).is_err() {
                break;
            }
        }
    }
}

/// How a conversation ended.
enum End {
    /// The film ran out.
    Ended,
    /// Stopped, with what to tell the person if they did not ask for it themselves.
    Stopped(Option<String>),
    Failed(String),
    /// Stopped from here, as the film was not going to begin: the television is put back as it was.
    GaveUp(String),
}

struct Driver {
    wr: WriteHalf<Stream>,
    shared: Arc<Mutex<Status>>,
    trip: Arc<AtomicU32>,
    /// When the sign of life still unanswered was sent.
    pinged: Option<Instant>,
    /// How long the last few took to be answered, in milliseconds.
    trips: std::collections::VecDeque<u32>,
    request: u32,
    /// The player's own address on the television, once it runs.
    transport: Option<String>,
    app_session: Option<String>,
    media_session: Option<i64>,
    /// The film before the one handed over last: what is still said about it is old news.
    old_session: Option<i64>,
    /// A film to hand over as soon as the player runs.
    waiting: Option<Box<Media>>,
    launched: Instant,
    /// Since when a film has been handed over without a word about it.
    loading: Option<Instant>,
    heard: Instant,
}

impl Driver {
    async fn say(&mut self, to: &str, namespace: &str, payload: Value) -> Result<(), End> {
        let bytes = wire::encode(&Message {
            source: SENDER.into(),
            destination: to.into(),
            namespace: namespace.into(),
            payload: payload.to_string(),
        });
        let written = timeout(CONNECT_WAIT, async {
            self.wr.write_all(&bytes).await?;
            self.wr.flush().await
        })
        .await;
        match written {
            Ok(Ok(())) => Ok(()),
            _ => Err(End::Failed("the connection to the television broke".into())),
        }
    }

    fn next(&mut self) -> u32 {
        self.request += 1;
        self.request
    }

    fn set(&self, change: impl FnOnce(&mut Status)) {
        change(&mut self.shared.lock().unwrap());
    }

    async fn run(&mut self, mut incoming: mpsc::UnboundedReceiver<Message>, mut cmds: mpsc::UnboundedReceiver<Cmd>) -> End {
        let step = async {
            self.say(RECEIVER, NS_CONNECTION, json!({ "type": "CONNECT" })).await?;
            let id = self.next();
            self.say(RECEIVER, NS_RECEIVER, json!({ "type": "LAUNCH", "appId": APP, "requestId": id })).await
        };
        if let Err(end) = step.await {
            return end;
        }
        let mut beat = tokio::time::interval(Duration::from_secs(5));
        let mut ask = tokio::time::interval(Duration::from_secs(1));
        loop {
            let step = tokio::select! {
                m = incoming.recv() => match m {
                    Some(m) => { self.heard = Instant::now(); self.hear(m).await }
                    None => Err(End::Failed("the television closed the connection".into())),
                },
                c = cmds.recv() => match c {
                    Some(c) => self.obey(c).await,
                    // Nobody holds the handle any more: leave the television as it is.
                    None => Err(End::Stopped(None)),
                },
                _ = beat.tick() => self.beat().await,
                _ = ask.tick() => self.ask().await,
            };
            if let Err(end) = step {
                return end;
            }
        }
    }

    /// Every five seconds: a sign of life, and a look at whether the television still gives any.
    async fn beat(&mut self) -> Result<(), End> {
        if self.heard.elapsed() > SILENCE {
            return Err(End::Failed("the television stopped answering".into()));
        }
        if self.transport.is_none() && self.launched.elapsed() > LAUNCH_WAIT {
            return Err(End::Failed("the television did not open its player".into()));
        }
        if self.loading.is_some_and(|since| since.elapsed() > LOAD_WAIT) {
            return Err(End::Failed("the television said nothing about the film it was handed".into()));
        }
        // While it opens its player a television answers late: that says nothing of how far away it is.
        self.pinged = self.transport.is_some().then(Instant::now);
        self.say(RECEIVER, NS_HEARTBEAT, json!({ "type": "PING" })).await
    }

    /// Every second while a film is on: where is it now?
    async fn ask(&mut self) -> Result<(), End> {
        let (Some(to), Some(id)) = (self.transport.clone(), self.media_session) else { return Ok(()) };
        let request = self.next();
        self.say(&to, NS_MEDIA, json!({ "type": "GET_STATUS", "mediaSessionId": id, "requestId": request })).await
    }

    async fn load(&mut self, media: Box<Media>) -> Result<(), End> {
        let (Some(to), Some(session)) = (self.transport.clone(), self.app_session.clone()) else {
            self.waiting = Some(media);
            return Ok(());
        };
        self.set(|s| *s = Status::new(media.start, media.duration));
        self.old_session = self.media_session.take().or(self.old_session);
        self.loading = Some(Instant::now());
        let mut meta = json!({ "metadataType": 0, "title": media.title });
        if let Some(sub) = &media.subtitle {
            meta["subtitle"] = json!(sub);
        }
        if let Some(poster) = &media.poster {
            meta["images"] = json!([{ "url": poster }]);
        }
        let mut what = json!({
            "contentId": media.url,
            "contentType": media.content_type,
            "streamType": if media.live { "LIVE" } else { "BUFFERED" },
            "metadata": meta,
        });
        if media.content_type == HLS {
            // Video and sound together, in MPEG transport stream segments.
            what["hlsSegmentFormat"] = json!("ts");
            what["hlsVideoSegmentFormat"] = json!("mpeg2_ts");
        }
        if media.live {
            // As Google's player asks of a live stream: how long it is, is the player's own to reckon.
            what["duration"] = json!(-1);
        } else if media.duration > 0.0 {
            what["duration"] = json!(media.duration);
        }
        let mut load = json!({ "type": "LOAD", "requestId": self.next(), "sessionId": session, "autoplay": true });
        if !media.live {
            // (A channel is joined where it is now.)
            load["currentTime"] = json!(media.start);
        }
        if let Some(text) = &media.text {
            what["tracks"] = json!([{
                "trackId": 1, "type": "TEXT", "subtype": "SUBTITLES", "trackContentId": text.url, "trackContentType": "text/vtt",
                "name": text.name, "language": text.language,
            }]);
            load["activeTrackIds"] = json!([1]);
        }
        load["media"] = what;
        self.say(&to, NS_MEDIA, load).await
    }

    async fn obey(&mut self, cmd: Cmd) -> Result<(), End> {
        if let Cmd::Load(media) = cmd {
            return self.load(media).await;
        }
        match cmd {
            Cmd::Stop => return Err(End::Stopped(None)),
            Cmd::Leave => return Err(End::Stopped(Some("another player took the television over".into()))),
            Cmd::GiveUp(why) => return Err(End::GaveUp(why)),
            _ => {}
        }
        let (Some(to), Some(id)) = (self.transport.clone(), self.media_session) else { return Ok(()) };
        let request = self.next();
        let (order, now) = match cmd {
            Cmd::Play => (json!({ "type": "PLAY", "mediaSessionId": id, "requestId": request }), None),
            Cmd::Pause => (json!({ "type": "PAUSE", "mediaSessionId": id, "requestId": request }), None),
            Cmd::Seek(to) => (json!({ "type": "SEEK", "mediaSessionId": id, "requestId": request, "currentTime": to }), Some(to)),
            Cmd::Load(_) | Cmd::Stop | Cmd::Leave | Cmd::GiveUp(_) => unreachable!(),
        };
        // What the person asked for shows at once; the television's own word follows within the second.
        self.set(|s| {
            s.position = now.unwrap_or_else(|| s.position_now());
            s.at = Instant::now();
            match order["type"].as_str() {
                Some("PLAY") if s.state == State::Paused => s.state = State::Playing,
                Some("PAUSE") if s.state == State::Playing => s.state = State::Paused,
                _ => {}
            }
        });
        self.say(&to, NS_MEDIA, order).await
    }

    async fn hear(&mut self, m: Message) -> Result<(), End> {
        let v: Value = serde_json::from_str(&m.payload).unwrap_or(Value::Null);
        let kind = v["type"].as_str().unwrap_or("");
        match (m.namespace.as_str(), kind) {
            (NS_HEARTBEAT, "PING") => self.say(&m.source, NS_HEARTBEAT, json!({ "type": "PONG" })).await,
            (NS_HEARTBEAT, "PONG") => {
                if let Some(sent) = self.pinged.take() {
                    if self.trips.len() == 3 {
                        self.trips.pop_front();
                    }
                    self.trips.push_back(sent.elapsed().as_millis().clamp(1, u32::MAX as u128) as u32);
                    self.trip.store(self.trips.iter().copied().min().unwrap_or(0), Ordering::Relaxed);
                }
                Ok(())
            }
            (NS_CONNECTION, "CLOSE") => {
                // The player was closed on the television, or the television shuts the whole conversation.
                Err(End::Stopped(Some("playing was stopped on the television".into())))
            }
            (NS_RECEIVER, "RECEIVER_STATUS") => self.receiver(&v["status"]).await,
            (NS_RECEIVER, "LAUNCH_ERROR") => {
                let why = v["reason"].as_str().unwrap_or("no reason given");
                Err(End::Failed(format!("the television could not open its player ({why})")))
            }
            (NS_MEDIA, "MEDIA_STATUS") => self.media(&v["status"]),
            (NS_MEDIA, "LOAD_FAILED") => {
                let code = v["detailedErrorCode"].as_i64().map(|c| format!(" (error {c})")).unwrap_or_default();
                Err(End::Failed(format!("the television could not load the film{code}")))
            }
            (NS_MEDIA, "LOAD_CANCELLED") => Err(End::Stopped(Some("the television gave the film up before it began".into()))),
            _ => Ok(()),
        }
    }

    /// What runs on the television. Our player appearing is the moment to hand
    /// the film over; our player gone means something else has the screen now.
    async fn receiver(&mut self, status: &Value) -> Result<(), End> {
        let ours = status["applications"].as_array().and_then(|apps| apps.iter().find(|a| a["appId"].as_str() == Some(APP)));
        match (ours, self.transport.is_some()) {
            (Some(app), false) => {
                let (Some(transport), Some(session)) = (app["transportId"].as_str(), app["sessionId"].as_str()) else { return Ok(()) };
                self.transport = Some(transport.to_string());
                self.app_session = Some(session.to_string());
                self.say(transport, NS_CONNECTION, json!({ "type": "CONNECT" })).await?;
                match self.waiting.take() {
                    Some(media) => self.load(media).await,
                    None => Ok(()),
                }
            }
            (None, true) => Err(End::Stopped(Some("something else started on the television".into()))),
            _ => Ok(()),
        }
    }

    fn media(&mut self, status: &Value) -> Result<(), End> {
        let Some(s) = status.as_array().and_then(|list| list.first()) else { return Ok(()) };
        let id = s["mediaSessionId"].as_i64();
        if id.is_some() && id == self.old_session {
            return Ok(());
        }
        if let Some(id) = id {
            self.media_session = Some(id);
        }
        let position = s["currentTime"].as_f64();
        let duration = s["media"]["duration"].as_f64().filter(|d| d.is_finite() && *d > 0.0);
        let state = match s["playerState"].as_str().unwrap_or("") {
            "PLAYING" => Some(State::Playing),
            "BUFFERING" => Some(State::Buffering),
            "PAUSED" => Some(State::Paused),
            "IDLE" => match s["idleReason"].as_str().unwrap_or("") {
                "FINISHED" => return Err(End::Ended),
                "ERROR" => return Err(End::Failed("the television could not play the film".into())),
                "CANCELLED" => return Err(End::Stopped(Some("playing was stopped on the television".into()))),
                // INTERRUPTED: the film before this one made way for it. No reason: nothing has begun yet.
                _ => None,
            },
            _ => None,
        };
        if state.is_some() {
            self.loading = None;
        }
        self.set(|st| {
            if let Some(state) = state {
                st.state = state;
            }
            if let Some(p) = position {
                st.position = p;
                st.at = Instant::now();
            }
            if let Some(d) = duration {
                st.duration = d;
            }
        });
        Ok(())
    }

    /// Leaves the television tidy and records how it ended.
    async fn finish(&mut self, end: End) {
        let position = self.shared.lock().unwrap().position_now();
        // Stopped from here, or run to its end: close the player, so the television goes back to what it shows
        // when idle. Anything else, and the television is not ours to touch any more.
        if matches!(end, End::Ended | End::Stopped(None) | End::GaveUp(_)) {
            if let (Some(to), Some(id)) = (self.transport.clone(), self.media_session) {
                let request = self.next();
                let _ = self.say(&to, NS_MEDIA, json!({ "type": "STOP", "mediaSessionId": id, "requestId": request })).await;
            }
            if let Some(session) = self.app_session.clone() {
                let request = self.next();
                let _ = self.say(RECEIVER, NS_RECEIVER, json!({ "type": "STOP", "sessionId": session, "requestId": request })).await;
            }
        }
        let _ = timeout(Duration::from_secs(2), self.wr.shutdown()).await;
        self.set(|s| {
            s.position = position;
            s.at = Instant::now();
            match end {
                End::Ended => {
                    s.state = State::Ended;
                    if s.duration > 0.0 {
                        s.position = s.duration;
                    }
                }
                End::Stopped(why) => {
                    s.state = State::Stopped;
                    s.error = why;
                }
                End::Failed(why) | End::GaveUp(why) => {
                    s.state = State::Failed;
                    s.error = Some(why);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_television_on_another_network_is_told_apart() {
        let ip = |s: &str| s.parse::<Ipv4Addr>().unwrap();
        let own = [(ip("192.168.2.10"), ip("255.255.255.0")), (ip("172.17.0.1"), ip("255.255.0.0"))];
        // A router between the server's network and the television's.
        assert_eq!(apart(ip("192.168.1.154"), &own, Some(ip("192.168.2.10"))), Some(ip("192.168.2.10")));
        assert_eq!(apart(ip("192.168.1.154"), &own, None), Some(ip("192.168.2.10")));
        // One network: nothing to say about routers.
        assert_eq!(apart(ip("192.168.2.77"), &own, Some(ip("192.168.2.10"))), None);
        // A wider network than a /24 holds both.
        assert_eq!(apart(ip("10.0.5.3"), &[(ip("10.0.2.10"), ip("255.255.0.0"))], None), None);
        // This machine itself.
        let with_loopback = [(ip("127.0.0.1"), ip("255.0.0.0")), (ip("192.168.2.10"), ip("255.255.255.0"))];
        assert_eq!(apart(ip("127.0.0.1"), &with_loopback, Some(ip("127.0.0.1"))), None);
        assert_eq!(apart(ip("127.0.0.1"), &[], None), None);
        // A route out by the loopback is no address to give: the next one is.
        assert_eq!(apart(ip("192.168.1.154"), &with_loopback, Some(ip("127.0.0.1"))), Some(ip("192.168.2.10")));
        // Nothing known of the server's own addresses, or a mask that holds everything: no guess.
        assert_eq!(apart(ip("192.168.1.154"), &[], Some(ip("192.168.2.10"))), None);
        assert_eq!(apart(ip("192.168.1.154"), &[(ip("192.168.2.10"), ip("0.0.0.0"))], None), None);
    }

    #[test]
    fn a_film_that_plays_moves_on_between_two_reports() {
        let mut s = Status::new(100.0, 105.0);
        assert_eq!(s.position_now(), 100.0);
        s.state = State::Playing;
        s.at = Instant::now() - Duration::from_secs(2);
        assert!((s.position_now() - 102.0).abs() < 0.5);
        // Never past the end, however long ago the last report was.
        s.at = Instant::now() - Duration::from_secs(60);
        assert_eq!(s.position_now(), 105.0);
        s.state = State::Paused;
        assert_eq!(s.position_now(), 100.0);
        assert!(State::Ended.over() && State::Failed.over() && State::Stopped.over() && !State::Paused.over());
    }
}
