//! A channel as it is watched.
//!
//! A channel is fetched once, however many watch it: one ffmpeg reads it from the provider and writes it out as a
//! live HLS stream in the server's cache, a few seconds at a time, and every viewer reads that. The picture goes
//! through untouched wherever a device can play it (H.264, which is what nearly every channel is sent as); only
//! sound that is not plain AAC is converted, which costs next to nothing. A channel in another codec, or one asked
//! for in a lower quality, is converted like a film. What a channel is made of is not known until some of it has
//! arrived, so the first time a channel is watched it is started as it comes and looked at; from then on the
//! server remembers.
//!
//! The moment the last viewer leaves, the fetching stops: a provider counts the connections of a subscription, and
//! nothing is fetched that nobody watches. A channel that drops out is fetched again and carries on in the same
//! stream; one that cannot be had at all says why.

use super::{without_addresses, Channel};
use crate::error::{AppError, Result};
use crate::flow::Flow;
use crate::media::decide::{even, kbps_for, pick_fps, quality_options, quality_rates, sound_passes_on, Caps, TranscodeSpec};
use crate::media::tools::{Converts, Tools};
use crate::scan::probe::Probe;
use crate::util::{now, random_hex};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::process::Child;

/// How long a piece of a live stream is, in seconds, and how many the playlist lists: the last forty seconds.
const PIECE: u32 = 2;
const LISTED: u32 = 20;
/// A viewer who has asked for nothing for this long has gone without saying so.
const SILENT: i64 = 20;
/// How long whoever tunes in waits for a channel's first picture.
const FIRST_PICTURE: Duration = Duration::from_secs(25);
/// A channel that has played is fetched again this many times in `LATELY` before it is given up on; one that never
/// played, once.
const TRIES: usize = 5;
const LATELY: Duration = Duration::from_secs(120);

/// Where a channel is fetched from.
#[derive(Debug, Clone, PartialEq)]
pub struct Input {
    pub url: String,
    pub user_agent: Option<String>,
    pub referrer: Option<String>,
}

impl Input {
    pub fn of(channel: &Channel) -> Input {
        Input { url: channel.url.clone(), user_agent: channel.user_agent.clone(), referrer: channel.referrer.clone() }
    }
}

/// What becomes of a channel's picture on its way through.
#[derive(Debug, Clone, PartialEq)]
pub enum Picture {
    /// Passed on as it comes.
    Untouched,
    /// Made anew, as a film's is.
    Converted { width: u32, height: u32, kbps: u32, fps_num: u32, fps_den: u32, deinterlace: bool, tonemap: bool, vaapi: Option<String> },
    /// There is none: a radio station.
    None,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub picture: Picture,
    /// The sound is passed on as it comes too.
    pub sound_untouched: bool,
}

/// What whoever tunes in asks for.
#[derive(Debug, Clone, Default)]
pub struct Want {
    pub caps: Option<Caps>,
    /// A height asked for by name: always a conversion, as for a film.
    pub quality: Option<u32>,
    /// The picture as it comes did not play on this device: convert it.
    pub force: bool,
    /// A television's own player (a Chromecast) is who watches: it is sent no interlaced picture, which not every one
    /// of them shows, and none above the level the oldest of them decode.
    pub tv: bool,
}

/// The highest H.264 level a channel's picture is passed on at: to a device that plays films, and to a television.
const LEVEL: i64 = 52;
const TV_LEVEL: i64 = 41;

/// How a channel goes out to a device, given what its stream was found to be made of. A channel nobody has looked
/// at yet is started as it comes.
pub fn plan(learned: Option<&Probe>, want: &Want, tools: &Tools, hw_allowed: bool) -> Plan {
    let Some(probe) = learned else { return Plan { picture: Picture::Untouched, sound_untouched: false } };
    let sound_untouched = probe.audio.first().is_some_and(sound_passes_on);
    let Some(video) = probe.video.as_ref().filter(|v| v.height > 0) else { return Plan { picture: Picture::None, sound_untouched } };
    let baseline = Caps::baseline();
    let caps = want.caps.as_ref().unwrap_or(&baseline);
    // Interlaced pictures pass too: that is how half the channels are sent, and what plays films plays them.
    let plays = video.codec == "h264"
        && video.bit_depth <= 8
        && matches!(video.pix_fmt.as_deref(), Some("yuv420p" | "yuvj420p"))
        && video.level.is_none_or(|l| l <= if want.tv { TV_LEVEL } else { LEVEL })
        && !(want.tv && video.interlaced)
        && caps.video.iter().any(|c| c.eq_ignore_ascii_case("h264"));
    let most = caps.max_height.unwrap_or(2160);
    let asked = want.quality.filter(|h| *h <= video.height).map(|h| h.min(most));
    if plays && !want.force && asked.is_none() && video.height <= most {
        return Plan { picture: Picture::Untouched, sound_untouched };
    }
    // No taller than this server converts in time.
    let cap = match tools.converts {
        Converts::Upto(h) => h,
        Converts::Any | Converts::Nothing => u32::MAX,
    };
    let height = even(asked.unwrap_or(video.height.min(1080).min(most)).min(cap).max(144) as f64);
    let width = even(height as f64 * video.width as f64 / video.height.max(1) as f64);
    // Fifty fields a second are twenty-five pictures.
    let (fps_num, fps_den) = pick_fps(if video.interlaced && video.fps > 31.0 { video.fps / 2.0 } else { video.fps });
    Plan {
        picture: Picture::Converted {
            width,
            height,
            kbps: kbps_for(height),
            fps_num,
            fps_den,
            deinterlace: video.interlaced,
            tonemap: video.hdr && tools.tonemap,
            vaapi: if hw_allowed { tools.vaapi_device.clone() } else { None },
        },
        sound_untouched: false,
    }
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

/// How ffmpeg is told to read a channel: from the web and nowhere else (a playlist cannot have it open a file of
/// this machine), giving up on a connection that says nothing for fifteen seconds, and coming back by itself when
/// one breaks. Used for watching and for recording alike.
pub fn input_args(input: &Input) -> Vec<String> {
    let mut a = strings(&["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-protocol_whitelist", "http,https,tcp,tls,crypto"]);
    // What the playlist asks players to call themselves; without it, ffmpeg says what it is.
    for (flag, value) in [("-user_agent", &input.user_agent), ("-referer", &input.referrer)] {
        if let Some(value) = value {
            a.extend([flag.to_string(), value.clone()]);
        }
    }
    a.extend(strings(&[
        "-rw_timeout",
        "15000000",
        "-reconnect",
        "1",
        "-reconnect_streamed",
        "1",
        "-reconnect_on_network_error",
        "1",
        "-reconnect_delay_max",
        "4",
        // Enough to tell what a channel is made of, and no more: this is what tuning in waits for.
        "-analyzeduration",
        "2000000",
        "-probesize",
        "2000000",
        "-fflags",
        "+genpts+discardcorrupt",
        "-i",
        &input.url,
    ]));
    a
}

/// The whole command for a channel that is watched. `again` is a run that takes up a stream an earlier run left:
/// its pieces follow on in the same playlist, marked as a break.
pub fn args(input: &Input, plan: &Plan, dir: &Path, use_hw: bool, again: bool) -> Vec<String> {
    let mut a = input_args(input);
    let mut push = |items: &[&str]| a.extend(items.iter().map(|s| s.to_string()));
    match &plan.picture {
        Picture::None => push(&["-map", "0:a:0", "-vn"]),
        _ => push(&["-map", "0:v:0?", "-map", "0:a:0?"]),
    }
    push(&["-sn", "-dn", "-map_metadata", "-1"]);
    let sound = if plan.sound_untouched {
        strings(&["-c:a", "copy"])
    } else {
        strings(&["-c:a", "aac", "-ac", "2", "-ar", "48000", "-b:a", &format!("{}k", crate::media::decide::AUDIO_KBPS)])
    };
    match &plan.picture {
        Picture::Untouched => {
            push(&["-c:v", "copy"]);
            a.extend(sound);
        }
        Picture::None => a.extend(sound),
        Picture::Converted { width, height, kbps, fps_num, fps_den, deinterlace, tonemap, vaapi } => {
            let spec = TranscodeSpec {
                width: *width,
                height: *height,
                video_kbps: *kbps,
                fps_num: *fps_num,
                fps_den: *fps_den,
                // One piece, one group of pictures: a viewer can start at any piece.
                gop: ((*fps_num as f64 / (*fps_den).max(1) as f64) * PIECE as f64).round().max(1.0) as u32,
                deinterlace: *deinterlace,
                tonemap: *tonemap,
                vaapi: vaapi.clone(),
                audio_ord: Some(0),
                ..Default::default()
            };
            let hw = use_hw && vaapi.is_some();
            if let (true, Some(device)) = (hw, vaapi) {
                // Said before the input, as ffmpeg wants it.
                let at = a.iter().position(|x| x == "-protocol_whitelist").unwrap_or(0);
                a.splice(at..at, ["-vaapi_device".to_string(), device.clone()]);
            }
            a.extend(spec.convert_args(hw));
        }
    }
    let mut flags = String::from("delete_segments+omit_endlist+independent_segments+temp_file");
    if again {
        flags.push_str("+append_list+discont_start");
    }
    a.extend(strings(&[
        "-max_muxing_queue_size",
        "4096",
        "-f",
        "hls",
        "-hls_time",
        &PIECE.to_string(),
        "-hls_list_size",
        &LISTED.to_string(),
        "-hls_delete_threshold",
        "4",
        "-hls_flags",
        &flags,
        "-hls_segment_type",
        "mpegts",
        "-hls_segment_filename",
        &crate::util::path_str(&dir.join("seg-%d.ts")),
        &crate::util::path_str(&dir.join("index.m3u8")),
    ]));
    a
}

/// The command as it may be written to a log: without the channel's address, which holds the subscription's key.
pub fn loggable(args: &[String]) -> String {
    without_addresses(&args.join(" "))
}

/// What ffmpeg said last, as a reason someone can read: its last line, without the brackets it puts in front and
/// without addresses.
pub fn reason(stderr: &str) -> String {
    let line = stderr.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("");
    let line = match (line.starts_with('['), line.find("] ")) {
        (true, Some(end)) => &line[end + 2..],
        _ => line,
    };
    let line = line.trim_start_matches("Error opening input files: ").trim_start_matches("Error opening input: ");
    let said = without_addresses(line);
    match said.as_str() {
        "" => "the channel stopped without saying why".to_string(),
        said if said.contains("403") || said.contains("401") => {
            format!("the provider refused the channel ({said}): the subscription may have run out, or be in use elsewhere")
        }
        said if said.contains("404") => format!("the provider has no such channel any more ({said})"),
        said => format!("the channel could not be fetched: {said}"),
    }
}

/// Whether a name is one of a stream's pieces: `seg-12.ts`, and nothing that could lead out of its folder.
pub fn is_piece(name: &str) -> bool {
    name.strip_prefix("seg-")
        .and_then(|n| n.strip_suffix(".ts"))
        .is_some_and(|n| !n.is_empty() && n.len() <= 10 && n.bytes().all(|b| b.is_ascii_digit()))
}

/// The first piece a live playlist lists, when it lists any.
fn first_piece(playlist: &str) -> Option<&str> {
    playlist.lines().map(str::trim).find(|l| is_piece(l))
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct Key {
    pub channel: i64,
    /// The height it is converted to; `None`: the picture as it comes.
    pub height: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
enum State {
    Starting,
    Playing,
    Failed(String),
}

struct Run {
    child: Option<Child>,
    stderr: Arc<Mutex<String>>,
    /// When each run of late began.
    starts: Vec<Instant>,
    used_hw: bool,
    hw_failed: bool,
}

pub struct Stream {
    pub key: Key,
    pub channel_name: String,
    pub plan: Plan,
    dir: PathBuf,
    input: Input,
    run: tokio::sync::Mutex<Run>,
    state: Mutex<State>,
    /// Some of it has arrived, at some point.
    played: AtomicBool,
    /// What arrives has been looked at since this stream began.
    looked_at: AtomicBool,
    since: i64,
}

pub struct Viewer {
    pub id: String,
    pub channel: i64,
    pub stream: Arc<Stream>,
    pub flow: Arc<Flow>,
    seen: AtomicI64,
}

impl Stream {
    fn state(&self) -> State {
        self.state.lock().unwrap().clone()
    }

    async fn playlist(&self) -> Option<String> {
        let text = tokio::fs::read_to_string(self.dir.join("index.m3u8")).await.ok()?;
        first_piece(&text).is_some().then_some(text)
    }

    async fn spawn(&self, run: &mut Run, mgr: &Streams, again: bool) {
        let use_hw = !run.hw_failed && matches!(&self.plan.picture, Picture::Converted { vaapi: Some(_), .. });
        let args = args(&self.input, &self.plan, &self.dir, use_hw, again);
        tracing::debug!("ffmpeg {}", loggable(&args));
        let mut cmd = tokio::process::Command::new(&mgr.ffmpeg);
        cmd.args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).kill_on_drop(true);
        #[cfg(target_os = "linux")]
        // SAFETY: prctl is async-signal-safe; it has the kernel stop ffmpeg if the server dies without cleaning up.
        unsafe {
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                Ok(())
            });
        }
        run.starts.retain(|t| t.elapsed() < LATELY);
        run.starts.push(Instant::now());
        run.used_hw = use_hw;
        run.stderr = Arc::new(Mutex::new(String::new()));
        match crate::os::start(&mut cmd) {
            Ok(mut child) => {
                if let Some(stderr) = child.stderr.take() {
                    tokio::spawn(keep_tail(stderr, run.stderr.clone()));
                }
                run.child = Some(child);
            }
            Err(e) => *self.state.lock().unwrap() = State::Failed(format!("cannot start ffmpeg: {e}")),
        }
    }

    /// Looks after the stream: notes that it plays, and when ffmpeg has stopped, starts it again or gives up.
    async fn look(&self, mgr: &Streams) {
        let mut run = self.run.lock().await;
        if self.state() == State::Starting && self.playlist().await.is_some() {
            *self.state.lock().unwrap() = State::Playing;
            self.played.store(true, Ordering::Relaxed);
        }
        let Some(child) = run.child.as_mut() else { return };
        let Ok(Some(status)) = child.try_wait() else { return };
        run.child = None;
        let said = run.stderr.lock().unwrap().clone();
        let played = self.played.load(Ordering::Relaxed);
        if run.used_hw && !played {
            // The hardware encoder did not even start: software from now on.
            tracing::warn!("{}: converting with the hardware encoder failed, software is used instead", self.channel_name);
            run.hw_failed = true;
        } else if run.starts.len() >= if played { TRIES } else { 2 } {
            let why = if status.success() && said.trim().is_empty() { "the channel ended".to_string() } else { reason(&said) };
            tracing::warn!("live television: {} was given up on: {why}", self.channel_name);
            *self.state.lock().unwrap() = State::Failed(why);
            return;
        }
        tracing::debug!("live television: {} dropped out ({}); fetching it again", self.channel_name, reason(&said));
        self.spawn(&mut run, mgr, played).await;
    }

    async fn stop(&self) {
        let mut run = self.run.lock().await;
        if let Some(mut child) = run.child.take() {
            crate::os::stop(&mut child);
            let _ = child.wait().await;
        }
        crate::os::remove_folder(&self.dir).await;
    }

    fn told(&self) -> Value {
        match &self.plan.picture {
            Picture::Converted { width, height, kbps, vaapi, tonemap, .. } => json!({
                "width": width, "height": height, "video_kbps": kbps, "hardware": vaapi.is_some(), "tonemap": tonemap,
                "copy": false, "audio_copy": false, "segment_seconds": PIECE,
            }),
            _ => json!({ "copy": true, "audio_copy": self.plan.sound_untouched, "segment_seconds": PIECE }),
        }
    }
}

/// Keeps the last few lines ffmpeg wrote, for saying why it stopped.
async fn keep_tail(mut stderr: tokio::process::ChildStderr, tail: Arc<Mutex<String>>) {
    let mut buf = [0u8; 2048];
    while let Ok(n) = stderr.read(&mut buf).await {
        if n == 0 {
            break;
        }
        let mut t = tail.lock().unwrap();
        t.push_str(&String::from_utf8_lossy(&buf[..n]));
        if t.len() > 6000 {
            let cut = t.len() - 4000;
            let cut = (cut..t.len()).find(|i| t.is_char_boundary(*i)).unwrap_or(0);
            *t = t[cut..].to_string();
        }
    }
}

pub struct Streams {
    root: PathBuf,
    ffmpeg: PathBuf,
    ffprobe: PathBuf,
    streams: Mutex<HashMap<Key, Arc<Stream>>>,
    viewers: Mutex<HashMap<String, Arc<Viewer>>>,
    /// What channels were found to be made of, since the server started. The database remembers for longer.
    learned: Mutex<HashMap<i64, Probe>>,
    /// Told when someone starts watching: with nobody watching, nothing is looked after and an idle server sleeps.
    joined: tokio::sync::Notify,
}

impl Streams {
    pub fn new(root: PathBuf, ffmpeg: PathBuf, ffprobe: PathBuf) -> Arc<Streams> {
        // Whatever an earlier run left behind is of no use now.
        let _ = std::fs::remove_dir_all(&root);
        Arc::new(Streams {
            root,
            ffmpeg,
            ffprobe,
            streams: Mutex::default(),
            viewers: Mutex::default(),
            learned: Mutex::default(),
            joined: tokio::sync::Notify::new(),
        })
    }

    /// Looks after the streams for as long as the server runs: viewers who went quiet are let go, a channel nobody
    /// watches is stopped at once, and one that dropped out is fetched again.
    pub async fn keep(self: Arc<Self>) {
        loop {
            if self.streams.lock().unwrap().is_empty() && self.viewers.lock().unwrap().is_empty() {
                self.joined.notified().await;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
            let at = now();
            let (idle, live): (Vec<Arc<Stream>>, Vec<Arc<Stream>>) = {
                let mut streams = self.streams.lock().unwrap();
                let mut viewers = self.viewers.lock().unwrap();
                viewers.retain(|_, v| at - v.seen.load(Ordering::Relaxed) <= SILENT);
                let watched: Vec<Key> = viewers.values().map(|v| v.stream.key.clone()).collect();
                let idle: Vec<Key> = streams.keys().filter(|k| !watched.contains(k)).cloned().collect();
                (idle.iter().filter_map(|k| streams.remove(k)).collect(), streams.values().cloned().collect())
            };
            for stream in idle {
                stream.stop().await;
            }
            for stream in live {
                stream.look(&self).await;
            }
        }
    }

    /// The stream of a channel made to a plan, begun if nobody watches it yet, and a new viewer of it.
    async fn join(&self, channel: &Channel, plan: Plan) -> Arc<Viewer> {
        let key = Key {
            channel: channel.id,
            height: match &plan.picture {
                Picture::Converted { height, .. } => Some(*height),
                _ => None,
            },
        };
        let (viewer, fresh) = {
            let mut streams = self.streams.lock().unwrap();
            let fresh = !streams.contains_key(&key);
            let stream = streams
                .entry(key.clone())
                .or_insert_with(|| {
                    Arc::new(Stream {
                        key,
                        channel_name: channel.name.clone(),
                        plan,
                        dir: self.root.join(random_hex(8)),
                        input: Input::of(channel),
                        run: tokio::sync::Mutex::new(Run {
                            child: None,
                            stderr: Arc::default(),
                            starts: Vec::new(),
                            used_hw: false,
                            hw_failed: false,
                        }),
                        state: Mutex::new(State::Starting),
                        played: AtomicBool::new(false),
                        looked_at: AtomicBool::new(false),
                        since: now(),
                    })
                })
                .clone();
            let viewer =
                Arc::new(Viewer { id: random_hex(12), channel: channel.id, stream, flow: Flow::new(), seen: AtomicI64::new(now()) });
            self.viewers.lock().unwrap().insert(viewer.id.clone(), viewer.clone());
            self.joined.notify_one();
            (viewer, fresh)
        };
        if fresh {
            let stream = &viewer.stream;
            let mut run = stream.run.lock().await;
            if tokio::fs::create_dir_all(&stream.dir).await.is_err() {
                *stream.state.lock().unwrap() = State::Failed("the server cannot write to its cache folder".into());
            } else {
                stream.spawn(&mut run, self, false).await;
            }
        }
        viewer
    }

    /// Waits until some of a stream has arrived. Says why when none does.
    async fn first_picture(&self, stream: &Stream) -> Result<String> {
        let until = Instant::now() + FIRST_PICTURE;
        loop {
            stream.look(self).await;
            if let State::Failed(why) = stream.state() {
                return Err(AppError::unavailable(why));
            }
            if let Some(playlist) = stream.playlist().await {
                return Ok(playlist);
            }
            if Instant::now() > until {
                return Err(AppError::unavailable("the channel is not answering: nothing of it has arrived"));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Looks at what a channel sends, in the first piece that has arrived of it as it comes.
    async fn learn(&self, stream: &Stream) -> Result<Probe> {
        let playlist = self.first_picture(stream).await?;
        let piece = stream.dir.join(first_piece(&playlist).unwrap_or("seg-0.ts"));
        let ffprobe = self.ffprobe.clone();
        let probe = tokio::task::spawn_blocking(move || crate::scan::probe::probe_file(&ffprobe, &piece))
            .await?
            .map_err(|e| AppError::unavailable(format!("what the channel sends could not be read ({e:#})")))?;
        stream.looked_at.store(true, Ordering::Relaxed);
        self.learned.lock().unwrap().insert(stream.key.channel, probe.clone());
        Ok(probe)
    }

    /// What a channel was found to be made of: since the server started, or as the database remembers it.
    pub fn learned(&self, channel: &Channel) -> Option<Probe> {
        let mut learned = self.learned.lock().unwrap();
        if let (false, Some(probe)) = (learned.contains_key(&channel.id), &channel.probe) {
            // What the database remembers is what a viewer is told of the channel too.
            learned.insert(channel.id, probe.clone());
        }
        learned.get(&channel.id).cloned()
    }

    /// Tunes in: the viewer is handed the stream that fits its device, started if need be. The first time a
    /// channel is watched this takes as long as its first seconds take to arrive, since only they tell what it is
    /// made of; `remember` is given what was found.
    pub async fn watch(
        &self,
        channel: &Channel,
        want: &Want,
        tools: &Tools,
        hw_allowed: bool,
        remember: impl Fn(&Probe),
    ) -> Result<Arc<Viewer>> {
        // Converting takes an encoder; passing a picture on takes none.
        let fit = |plan: Plan| -> Result<Plan> {
            if matches!(plan.picture, Picture::Converted { .. }) && tools.converts == Converts::Nothing {
                return Err(AppError::unavailable(
                    "this server does not convert video, and this channel's picture does not play here as it is. Watch it on a \
                     device that plays it, or switch conversion on in Settings, Playback",
                ));
            }
            if matches!(plan.picture, Picture::Converted { .. }) && !(tools.libx264 || tools.vaapi_device.is_some()) {
                return Err(AppError::unavailable(
                    "this channel needs converting, but ffmpeg with H.264 encoding is not available on the server",
                ));
            }
            Ok(plan)
        };
        if let Some(known) = self.learned(channel) {
            return Ok(self.join(channel, fit(plan(Some(&known), want, tools, hw_allowed))?).await);
        }
        let first = self.join(channel, plan(None, want, tools, hw_allowed)).await;
        let found = match self.learn(&first.stream).await {
            Ok(found) => found,
            Err(e) => {
                self.leave(&first.id).await;
                return Err(e);
            }
        };
        remember(&found);
        match fit(plan(Some(&found), want, tools, hw_allowed)) {
            // What is already running is what this device plays.
            Ok(Plan { picture: Picture::Untouched | Picture::None, .. }) => Ok(first),
            converted => {
                // The channel is let go before it is fetched again to be converted: one connection at a time.
                self.leave(&first.id).await;
                Ok(self.join(channel, converted?).await)
            }
        }
    }

    /// A viewer by its id, who is thereby still watching.
    pub fn viewer(&self, id: &str) -> Option<Arc<Viewer>> {
        let viewer = self.viewers.lock().unwrap().get(id).cloned()?;
        viewer.seen.store(now(), Ordering::Relaxed);
        Some(viewer)
    }

    /// A viewer goes. The channel stops being fetched there and then if nobody else watches it.
    pub async fn leave(&self, id: &str) {
        let orphan = {
            let mut streams = self.streams.lock().unwrap();
            let mut viewers = self.viewers.lock().unwrap();
            let Some(gone) = viewers.remove(id) else { return };
            let key = &gone.stream.key;
            if viewers.values().any(|v| v.stream.key == *key) {
                None
            } else {
                streams.remove(key)
            }
        };
        if let Some(stream) = orphan {
            stream.stop().await;
        }
    }

    /// The playlist of a viewer's stream, as ffmpeg keeps it: waited for when the channel has only just been
    /// tuned to.
    pub async fn playlist(&self, viewer: &Viewer) -> Result<String> {
        let stream = &viewer.stream;
        let playlist = self.first_picture(stream).await?;
        // A copied picture is looked at again every time a channel is started: what it is made of can change.
        if matches!(stream.plan.picture, Picture::Untouched) && !stream.looked_at.swap(true, Ordering::Relaxed) {
            if let Some(piece) = first_piece(&playlist).map(|p| stream.dir.join(p)) {
                let ffprobe = self.ffprobe.clone();
                if let Ok(Ok(probe)) = tokio::task::spawn_blocking(move || crate::scan::probe::probe_file(&ffprobe, &piece)).await {
                    self.learned.lock().unwrap().insert(stream.key.channel, probe);
                }
            }
        }
        Ok(playlist)
    }

    /// The file of one piece of a viewer's stream.
    pub fn piece(&self, viewer: &Viewer, name: &str) -> Result<PathBuf> {
        if !is_piece(name) {
            return Err(AppError::not_found("no such file in this stream"));
        }
        let path = viewer.stream.dir.join(name);
        if !path.is_file() {
            // Too far behind: the stream keeps the last forty seconds.
            return Err(AppError::not_found("this moment of the channel has gone by"));
        }
        Ok(path)
    }

    fn watching(&self, key: &Key) -> usize {
        self.viewers.lock().unwrap().values().filter(|v| v.stream.key == *key).count()
    }

    /// How a viewer's stream is going: whether it plays, what goes out, and how much of it has gone to this viewer.
    pub fn told(&self, viewer: &Viewer) -> Value {
        let stream = &viewer.stream;
        let (state, error) = match stream.state() {
            State::Starting => ("starting", None),
            State::Playing => ("playing", None),
            State::Failed(why) => ("failed", Some(why)),
        };
        let learned = self.learned.lock().unwrap().get(&viewer.channel).cloned();
        let source = learned.as_ref().and_then(|p| p.video.as_ref()).map(
            |v| json!({ "width": v.width, "height": v.height, "codec": v.codec, "hdr": v.hdr, "interlaced": v.interlaced, "fps": v.fps }),
        );
        let qualities = learned.as_ref().and_then(|p| p.video.as_ref()).map(|v| quality_options(v.height)).unwrap_or_default();
        let mut transcode = stream.told();
        if let (true, Some(v)) = (transcode["copy"] == true, learned.as_ref().and_then(|p| p.video.as_ref())) {
            // A picture passed on is as large as it came.
            transcode["width"] = json!(v.width);
            transcode["height"] = json!(v.height);
        }
        json!({
            "state": state,
            "error": error,
            "viewers": self.watching(&stream.key),
            "transcode": transcode,
            "source": source,
            "quality_kbps": quality_rates(&qualities),
            "qualities": qualities,
            "flow": viewer.flow.describe(),
        })
    }

    /// Every channel being fetched to be watched right now, for the owner to see.
    pub fn list(&self) -> Vec<Value> {
        let streams: Vec<Arc<Stream>> = self.streams.lock().unwrap().values().cloned().collect();
        streams
            .iter()
            .map(|s| {
                json!({
                    "channel": s.key.channel,
                    "name": s.channel_name,
                    "height": s.key.height,
                    "copy": s.key.height.is_none(),
                    "viewers": self.watching(&s.key),
                    "since": s.since,
                    "state": match s.state() { State::Starting => "starting", State::Playing => "playing", State::Failed(_) => "failed" },
                })
            })
            .collect()
    }

    pub async fn close_all(&self) {
        let all: Vec<Arc<Stream>> = {
            let mut streams = self.streams.lock().unwrap();
            self.viewers.lock().unwrap().clear();
            streams.drain().map(|(_, s)| s).collect()
        };
        for stream in all {
            stream.stop().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::probe::{AudioTrack, VideoInfo};

    fn input() -> Input {
        Input { url: "http://tv.example/key/1.m3u8".into(), user_agent: None, referrer: None }
    }

    /// A channel as most are sent: H.264 at 1080 lines, interlaced, with MPEG sound.
    fn channel() -> Probe {
        Probe {
            container: "mpegts".into(),
            video: Some(VideoInfo {
                codec: "h264".into(),
                width: 1920,
                height: 1080,
                bit_depth: 8,
                fps: 25.0,
                pix_fmt: Some("yuv420p".into()),
                profile: Some("High".into()),
                level: Some(40),
                interlaced: true,
                ..Default::default()
            }),
            audio: vec![AudioTrack { codec: "mp2".into(), channels: 2, ..Default::default() }],
            ..Default::default()
        }
    }

    fn browser() -> Want {
        Want { caps: Some(Caps::baseline()), ..Default::default() }
    }

    fn tools() -> Tools {
        Tools { tonemap: true, vaapi_device: Some("/dev/dri/renderD128".into()), ..Default::default() }
    }

    #[test]
    fn a_channel_nobody_has_looked_at_is_started_as_it_comes() {
        assert_eq!(plan(None, &browser(), &tools(), true), Plan { picture: Picture::Untouched, sound_untouched: false });
        // Even when a quality is asked for: what it is has to be known first.
        assert_eq!(plan(None, &Want { quality: Some(480), ..browser() }, &tools(), true).picture, Picture::Untouched);
    }

    #[test]
    fn a_television_is_sent_no_interlaced_picture_and_none_above_its_level() {
        let tv = Want { tv: true, ..browser() };
        // As most channels are sent, interlaced: a browser plays that, a television's own player may not.
        assert_eq!(plan(Some(&channel()), &browser(), &tools(), true).picture, Picture::Untouched);
        assert!(matches!(plan(Some(&channel()), &tv, &tools(), true).picture, Picture::Converted { height: 1080, deinterlace: true, .. }));
        // Whole pictures pass to a television as they come…
        let mut whole = channel();
        whole.video.as_mut().unwrap().interlaced = false;
        assert_eq!(plan(Some(&whole), &tv, &tools(), true).picture, Picture::Untouched);
        // …up to the level the oldest of them decode, which is below what plays films.
        whole.video.as_mut().unwrap().level = Some(42);
        assert!(matches!(plan(Some(&whole), &tv, &tools(), true).picture, Picture::Converted { .. }));
        assert_eq!(plan(Some(&whole), &browser(), &tools(), true).picture, Picture::Untouched);
    }

    #[test]
    fn the_picture_is_passed_on_wherever_a_device_plays_it() {
        let p = plan(Some(&channel()), &browser(), &tools(), true);
        assert_eq!(p, Plan { picture: Picture::Untouched, sound_untouched: false }, "interlaced H.264 passes; MPEG sound does not");
        // Plain stereo AAC goes through as it is too.
        let mut aac = channel();
        aac.audio[0] = AudioTrack { codec: "aac".into(), profile: Some("LC".into()), channels: 2, ..Default::default() };
        assert!(plan(Some(&aac), &browser(), &tools(), true).sound_untouched);
        aac.audio[0].profile = Some("HE-AAC".into());
        assert!(!plan(Some(&aac), &browser(), &tools(), true).sound_untouched);
        // A device that says nothing about itself is taken for a browser, which plays H.264.
        assert_eq!(plan(Some(&channel()), &Want::default(), &tools(), true).picture, Picture::Untouched);
        // More lines asked for than the channel has is no quality asked for.
        assert_eq!(plan(Some(&channel()), &Want { quality: Some(2160), ..browser() }, &tools(), true).picture, Picture::Untouched);
        // A radio station has no picture to pass on or convert.
        let mut radio = channel();
        radio.video = None;
        assert_eq!(plan(Some(&radio), &Want { quality: Some(480), force: true, ..browser() }, &tools(), true).picture, Picture::None);
    }

    #[test]
    fn anything_else_is_converted_like_a_film() {
        let converted = |change: &dyn Fn(&mut Probe, &mut Want)| -> Picture {
            let (mut probe, mut want) = (channel(), browser());
            change(&mut probe, &mut want);
            let p = plan(Some(&probe), &want, &tools(), true);
            assert!(!p.sound_untouched && matches!(p.picture, Picture::Converted { .. }), "{:?}", p.picture);
            p.picture
        };
        // A lower quality by name: its lines, its rate, fields made into pictures, on the hardware encoder.
        assert_eq!(
            converted(&|_, want| want.quality = Some(720)),
            Picture::Converted {
                width: 1280,
                height: 720,
                kbps: 4000,
                fps_num: 25,
                fps_den: 1,
                deinterlace: true,
                tonemap: false,
                vaapi: Some("/dev/dri/renderD128".into())
            }
        );
        // The channel's own size by name is a conversion as well, as it is for a film.
        assert!(matches!(converted(&|_, want| want.quality = Some(1080)), Picture::Converted { height: 1080, kbps: 8000, .. }));
        // A picture a browser does not play, the old way of sending television included.
        assert!(matches!(
            converted(&|p, _| p.video.as_mut().unwrap().codec = "mpeg2video".into()),
            Picture::Converted { height: 1080, .. }
        ));
        assert!(matches!(converted(&|p, _| p.video.as_mut().unwrap().codec = "hevc".into()), Picture::Converted { .. }));
        assert!(matches!(converted(&|p, _| p.video.as_mut().unwrap().bit_depth = 10), Picture::Converted { .. }));
        // 4K in HEVC with HDR comes down to what converting a film gives: 1080 lines, tone-mapped.
        let uhd = converted(&|p, _| {
            let v = p.video.as_mut().unwrap();
            (v.codec, v.width, v.height, v.hdr, v.interlaced, v.fps) = ("hevc".into(), 3840, 2160, true, false, 50.0);
        });
        assert!(matches!(uhd, Picture::Converted { width: 1920, height: 1080, tonemap: true, deinterlace: false, fps_num: 50, .. }));
        // The picture did not play as it is on this device, or the device shows fewer lines.
        assert!(matches!(converted(&|_, want| want.force = true), Picture::Converted { height: 1080, .. }));
        assert!(matches!(converted(&|_, want| want.caps.as_mut().unwrap().max_height = Some(720)), Picture::Converted { height: 720, .. }));
        // Fifty fields a second told as fifty are twenty-five pictures; and with hardware switched off, software.
        assert!(matches!(
            converted(&|p, want| {
                p.video.as_mut().unwrap().fps = 50.0;
                want.quality = Some(480)
            }),
            Picture::Converted { fps_num: 25, .. }
        ));
        let soft = plan(Some(&channel()), &Want { quality: Some(480), ..browser() }, &tools(), false);
        assert!(matches!(soft.picture, Picture::Converted { vaapi: None, width: 854, height: 480, .. }));
    }

    #[test]
    fn a_channel_is_read_from_the_web_only_and_written_as_a_live_stream() {
        let dir = Path::new("/cache/live/ab12");
        let untouched = Plan { picture: Picture::Untouched, sound_untouched: false };
        assert_eq!(
            args(&input(), &untouched, dir, true, false).join(" "),
            "-hide_banner -loglevel error -nostdin -y -protocol_whitelist http,https,tcp,tls,crypto -rw_timeout 15000000 -reconnect 1 \
             -reconnect_streamed 1 -reconnect_on_network_error 1 -reconnect_delay_max 4 -analyzeduration 2000000 -probesize 2000000 \
             -fflags +genpts+discardcorrupt -i http://tv.example/key/1.m3u8 -map 0:v:0? -map 0:a:0? -sn -dn -map_metadata -1 -c:v copy \
             -c:a aac -ac 2 -ar 48000 -b:a 160k -max_muxing_queue_size 4096 -f hls -hls_time 2 -hls_list_size 20 -hls_delete_threshold 4 \
             -hls_flags delete_segments+omit_endlist+independent_segments+temp_file -hls_segment_type mpegts \
             -hls_segment_filename /cache/live/ab12/seg-%d.ts /cache/live/ab12/index.m3u8"
        );
        // A run that takes the stream up again carries on in the same playlist, and says there was a break.
        let again = args(&input(), &Plan { picture: Picture::Untouched, sound_untouched: true }, dir, false, true).join(" ");
        assert!(again.contains("-c:v copy -c:a copy -max_muxing_queue_size"), "{again}");
        assert!(
            again.contains("-hls_flags delete_segments+omit_endlist+independent_segments+temp_file+append_list+discont_start "),
            "{again}"
        );
        // What a playlist asks a player to say of itself is said.
        let dressed = Input { user_agent: Some("Player/1.0".into()), referrer: Some("http://tv.example/".into()), ..input() };
        assert!(args(&dressed, &untouched, dir, false, false)
            .join(" ")
            .contains("crypto -user_agent Player/1.0 -referer http://tv.example/ -rw_timeout"));
        // A radio station: its sound, and no picture asked for.
        let radio = args(&input(), &Plan { picture: Picture::None, sound_untouched: true }, dir, false, false).join(" ");
        assert!(
            radio.contains("-map 0:a:0 -vn -sn -dn -map_metadata -1 -c:a copy -max_muxing_queue_size") && !radio.contains("-c:v"),
            "{radio}"
        );
    }

    #[test]
    fn a_converted_channel_is_cut_into_pieces_that_each_start_anew() {
        let dir = Path::new("/cache/live/ab12");
        let p = plan(Some(&channel()), &Want { quality: Some(720), ..browser() }, &tools(), true);
        let soft = args(&input(), &p, dir, false, false).join(" ");
        assert!(
            soft.contains(
                "-map 0:v:0? -map 0:a:0? -sn -dn -map_metadata -1 -vf bwdif=mode=send_frame,scale=1280:720:flags=bicubic,setsar=1,fps=25/1,format=yuv420p \
                 -c:v libx264 -preset veryfast -crf 21 -maxrate 4000k -bufsize 8000k -profile:v high -g 50 -keyint_min 50 -sc_threshold 0 \
                 -c:a aac -ac 2 -ar 48000 -b:a 160k -max_muxing_queue_size"
            ),
            "{soft}"
        );
        assert!(!soft.contains("vaapi"));
        let hard = args(&input(), &p, dir, true, false).join(" ");
        assert!(
            hard.starts_with("-hide_banner -loglevel error -nostdin -y -vaapi_device /dev/dri/renderD128 -protocol_whitelist"),
            "{hard}"
        );
        assert!(hard.contains("format=nv12,hwupload -c:v h264_vaapi") && hard.contains("-g 50 -c:a aac"), "{hard}");
        // What is written to the log never holds the channel's address.
        assert!(
            !loggable(&args(&input(), &p, dir, false, false)).contains("tv.example")
                && loggable(&args(&input(), &p, dir, false, false)).contains("-i the channel's address")
        );
    }

    #[test]
    fn why_a_channel_stopped_is_said_in_plain_words() {
        let not_found = "[http @ 0x5627] HTTP error 404 Not Found\n[in#0 @ 0x5627] Error opening input: Server returned 404 Not Found\n\
                         Error opening input file http://tv.example/key/1.m3u8.\nError opening input files: Server returned 404 Not Found\n";
        assert_eq!(reason(not_found), "the provider has no such channel any more (Server returned 404 Not Found)");
        let refused =
            reason("[https @ 0x1] HTTP error 403 Forbidden\nError opening input files: Server returned 403 Forbidden (access denied)\n\n");
        assert!(refused.starts_with("the provider refused the channel") && refused.contains("in use elsewhere"), "{refused}");
        assert_eq!(reason("[tcp @ 0x55] Connection to tcp://tv.example:80 failed: Connection refused\nError opening input files: Connection refused\n"), "the channel could not be fetched: Connection refused");
        assert_eq!(
            reason("[hls @ 0x1] Failed to open segment 3 of playlist 0 http://tv.example/key/a.ts: timed out"),
            "the channel could not be fetched: Failed to open segment 3 of playlist 0 the channel's address: timed out"
        );
        assert_eq!(reason("  \n"), "the channel stopped without saying why");
    }

    #[test]
    fn only_a_streams_own_pieces_are_handed_out() {
        for piece in ["seg-0.ts", "seg-12.ts", "seg-4294967295.ts"] {
            assert!(is_piece(piece), "{piece}");
        }
        for other in
            ["index.m3u8", "seg-.ts", "seg-1.ts.tmp", "seg--1.ts", "../seg-1.ts", "seg-1/../../x.ts", "seg-12345678901.ts", "seg-1a.ts", ""]
        {
            assert!(!is_piece(other), "{other}");
        }
        let playlist = "#EXTM3U\n#EXT-X-VERSION:6\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:8\n#EXT-X-INDEPENDENT-SEGMENTS\n#EXTINF:2.000000,\nseg-8.ts\n#EXTINF:2.000000,\nseg-9.ts\n";
        assert_eq!(first_piece(playlist), Some("seg-8.ts"));
        assert_eq!(first_piece("#EXTM3U\n#EXT-X-VERSION:6\n#EXT-X-TARGETDURATION:2\n"), None);
    }
}
