//! Decides how a file reaches a given client, and plans it. From the cheapest way to the dearest: the file
//! untouched (direct play); its picture untouched in another wrapping, when only the container or the sound is
//! in the way (a copy, cut into HLS segments at the film's own keyframes); or everything converted to H.264 and
//! AAC.

use super::keyframes::Keyframes;
use super::tools::{Converts, Tools};
use crate::scan::probe::{AudioTrack, Probe, VideoInfo};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::RwLock;

/// What this server converts as things stand, where every menu of qualities can read it: the machine's own and
/// Settings' word on it, put here by `App::apply_converts` at start and when the setting changes.
static CONVERTS: RwLock<Converts> = RwLock::new(Converts::Any);

pub fn converts() -> Converts {
    *CONVERTS.read().unwrap_or_else(|e| e.into_inner())
}

pub fn set_converts(converts: Converts) {
    *CONVERTS.write().unwrap_or_else(|e| e.into_inner()) = converts;
}

/// What the client can play natively. Sent by the client with each request;
/// anything not listed is transcoded.
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct Caps {
    #[serde(default)]
    pub containers: Vec<String>,
    #[serde(default)]
    pub video: Vec<String>,
    #[serde(default)]
    pub audio: Vec<String>,
    /// Client can show HDR (PQ/HLG) video as-is.
    #[serde(default)]
    pub hdr: bool,
    /// Client decodes 10-bit video.
    #[serde(default)]
    pub ten_bit: bool,
    #[serde(default)]
    pub max_height: Option<u32>,
}

impl Caps {
    /// Conservative profile for a browser that told us nothing.
    pub fn baseline() -> Caps {
        Caps {
            containers: vec!["mp4".into(), "webm".into()],
            video: vec!["h264".into(), "vp8".into(), "vp9".into()],
            audio: vec!["aac".into(), "mp3".into(), "opus".into(), "vorbis".into()],
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct PlayRequest {
    #[serde(default)]
    pub caps: Option<Caps>,
    /// Position among the file's audio tracks.
    #[serde(default)]
    pub audio: Option<u32>,
    /// "auto" (default) or a target height such as "720".
    #[serde(default)]
    pub quality: Option<String>,
    #[serde(default)]
    pub force_transcode: bool,
    #[serde(default)]
    pub start: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct TranscodeSpec {
    pub path: PathBuf,
    pub video_index: u32,
    pub audio_ord: Option<u32>,
    pub width: u32,
    pub height: u32,
    pub video_kbps: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    /// Frames per segment; every segment is exactly one GOP. Nothing when the picture is copied.
    pub gop: u32,
    /// How long a segment is; the longest one when the picture is copied, as those follow the film's keyframes.
    pub seg_dur: f64,
    pub seg_count: u32,
    pub duration: f64,
    pub deinterlace: bool,
    pub tonemap: bool,
    pub vaapi: Option<String>,
    /// Nothing about the picture needs converting for this device, and it is of a kind that can be passed on
    /// untouched: all that is missing for that is where its keyframes are (`copy_at`).
    pub may_copy: bool,
    /// The same for the chosen sound track.
    pub may_copy_sound: bool,
    /// The film as it is takes no more of a connection than the conversion planned here may. Passed on to a device
    /// away from home, such a film sends no more than converting it could have; a larger one is converted there.
    pub no_bigger: bool,
    /// Set when the picture is passed on untouched.
    pub copy: Option<CopyPlan>,
    /// Options for reading the input, which go before it: for a stream fetched from the web (a provider's film)
    /// rather than a file. Such an input's address is kept out of logs and of what a player is told.
    #[serde(skip)]
    pub input: Vec<String>,
}

/// How a picture is passed on untouched: where the film is cut, which can only be at its own keyframes.
#[derive(Debug, Clone, Default, Serialize)]
pub struct CopyPlan {
    /// Where each segment starts on the file's own clock, in microseconds: keyframes, the first one first.
    #[serde(skip)]
    pub cuts: Vec<i64>,
    /// The moment on that clock that is the start of the stream: where the file starts, which can be a little
    /// before its first keyframe (sound that comes before the picture belongs to the first segment).
    #[serde(skip)]
    pub origin: i64,
    /// Where the last segment ends on that clock.
    #[serde(skip)]
    pub end: i64,
    /// The sound is passed on as it is too.
    pub sound: bool,
    /// What the stream is made of, for the master playlist.
    pub codecs: String,
    pub bits_per_second: u64,
}

#[derive(Debug, Clone)]
pub enum Method {
    Direct,
    Transcode(Box<TranscodeSpec>),
}

#[derive(Debug, Clone)]
pub struct Decision {
    pub method: Method,
    /// Why direct play was not possible (empty when it is).
    pub reasons: Vec<String>,
    pub audio_ord: Option<u32>,
}

pub const QUALITIES: &[(u32, u32)] = &[(2160, 25000), (1440, 16000), (1080, 8000), (720, 4000), (480, 1800), (360, 900)];
/// The word for a file that goes as it is, where a conversion has one of its own (`TranscodeSpec::variant`).
pub const ORIGINAL: &str = "original";
/// The sound of every conversion: stereo AAC.
pub(crate) const AUDIO_KBPS: u32 = 160;

/// What a conversion sends in a second at most, in kilobits, for a picture and sound at these rates together: their
/// own, and what packing them into a transport stream adds. That is about a fiftieth of them and some sixty
/// kilobits whatever they are (the stream's own tables, and the room left over in each frame's last packet), as
/// measured on conversions held at their rate.
fn packed(kbps: u32) -> u32 {
    (kbps as f64 * 1.02).round() as u32 + 60
}

pub(crate) fn kbps_for(height: u32) -> u32 {
    QUALITIES.iter().rev().find(|(h, _)| *h >= height).map(|(_, k)| *k).unwrap_or(25000)
}

/// A segment of a copied picture is at least this long (in microseconds), where the film's keyframes allow.
const COPY_SEGMENT: i64 = 3_000_000;
/// Keyframes further apart than this make segments too long to seek by: such a film is converted instead.
const COPY_LONGEST: i64 = 20_000_000;
/// A first keyframe later than this is taken for a clock that does not start at zero, not for a film whose
/// picture starts late.
const COPY_LEAD: i64 = 10_000_000;
/// Added to every timestamp of a copied stream, as the encoder's runs add it: nothing is ever below zero.
const COPY_BASE: i64 = 10_000_000;
/// One step back on the file's clock, to land in front of a keyframe.
const COPY_STEP: i64 = 1_000;
/// The cut times given to ffmpeg take one argument, which has a limit (128 KiB on Linux).
const COPY_CUT_LIST: usize = 100_000;
/// Where ffmpeg writes down the segments a copying run has finished.
pub const COPY_LIST: &str = "segments.csv";

/// Microseconds as ffmpeg reads a time: seconds with six decimals.
fn seconds(micros: i64) -> String {
    format!("{}{}.{:06}", if micros < 0 { "-" } else { "" }, micros.unsigned_abs() / 1_000_000, micros.unsigned_abs() % 1_000_000)
}

/// Whether a picture can go into the stream untouched: 8-bit H.264 as every device that plays H.264 plays it.
fn passes_on(v: &VideoInfo) -> bool {
    v.codec == "h264"
        && v.bit_depth <= 8
        && matches!(v.pix_fmt.as_deref(), Some("yuv420p" | "yuvj420p"))
        && !v.interlaced
        && !v.hdr
        && v.rotation == 0
        && v.level.is_none_or(|l| l <= 52)
}

/// Whether a sound track can: AAC of the plain kind with one or two channels, which is what converting would
/// make of it anyway.
pub(crate) fn sound_passes_on(a: &AudioTrack) -> bool {
    a.codec == "aac" && a.channels <= 2 && a.profile.as_deref() == Some("LC")
}

/// `avc1.PPCCLL` of a picture as it is, when its profile and level are known.
fn h264_codec_of(v: &VideoInfo) -> Option<String> {
    let profile = match v.profile.as_deref()? {
        "Constrained Baseline" => "42e0",
        "Baseline" => "4200",
        "Main" => "4d40",
        "High" => "6400",
        _ => return None,
    };
    let level = v.level.filter(|l| (10..=62).contains(l))?;
    Some(format!("avc1.{profile}{level:02x}"))
}

/// Where to cut: at the first keyframe, and then at each one that is at least `least` after the last cut.
fn cuts_of(keyframes: &[i64], least: i64) -> Vec<i64> {
    let mut cuts: Vec<i64> = keyframes.first().copied().into_iter().collect();
    for &k in keyframes.iter().skip(1) {
        if k - cuts[cuts.len() - 1] >= least {
            cuts.push(k);
        }
    }
    cuts
}

/// Snaps a measured frame rate to a standard one so segments are frame-exact.
pub fn pick_fps(fps: f64) -> (u32, u32) {
    const STD: &[(u32, u32)] = &[(24000, 1001), (24, 1), (25, 1), (30000, 1001), (30, 1), (50, 1), (60000, 1001), (60, 1)];
    let f = if fps > 61.0 { fps / 2.0 } else { fps };
    let f = if f > 61.0 { 60.0 } else { f };
    let best = STD.iter().min_by(|a, b| {
        let (da, db) = ((a.0 as f64 / a.1 as f64 - f).abs(), (b.0 as f64 / b.1 as f64 - f).abs());
        da.partial_cmp(&db).unwrap()
    });
    match best {
        Some(&(n, d)) if (n as f64 / d as f64 - f).abs() < 0.3 => (n, d),
        _ => ((f.round() as u32).clamp(1, 60), 1),
    }
}

pub(crate) fn even(v: f64) -> u32 {
    (((v / 2.0).round() as u32) * 2).max(2)
}

/// `avc1.PPCCLL` for the master playlist.
pub fn h264_codec_string(height: u32, fps: f64) -> &'static str {
    match (height, fps > 31.0) {
        (0..=720, false) => "avc1.64001f",
        (0..=720, true) => "avc1.640020",
        (721..=1080, false) => "avc1.640028",
        (721..=1080, true) => "avc1.64002a",
        (1081..=1440, _) => "avc1.640032",
        _ => "avc1.640033",
    }
}

pub fn decide(probe: &Probe, path: &Path, req: &PlayRequest, tools: &Tools, hw_allowed: bool) -> Decision {
    let baseline = Caps::baseline();
    let caps = req.caps.as_ref().unwrap_or(&baseline);
    let has = |list: &[String], v: &str| list.iter().any(|x| x.eq_ignore_ascii_case(v));
    let mut reasons = Vec::new();

    let default_audio = probe.audio.iter().find(|a| a.default).or(probe.audio.first()).map(|a| a.ord);
    let audio_ord = match req.audio {
        Some(o) if probe.audio.iter().any(|a| a.ord == o) => Some(o),
        _ => default_audio,
    };

    let Some(video) = &probe.video else {
        // Audio-only or broken file: nothing to transcode to video.
        return Decision { method: Method::Direct, reasons, audio_ord };
    };

    // A quality above what the device shows is the most it shows: asking for more is no way round its limit.
    let wanted_height: Option<u32> = asked_height(req.quality.as_deref()).map(|h| caps.max_height.map_or(h, |max| h.min(max)));
    // Stays true while nothing asks for the picture itself to be made anew: then only its wrapping is in the way.
    let mut picture_fits = true;
    let mut sound_fits = true;
    if req.force_transcode {
        reasons.push("transcoding was requested".into());
        picture_fits = false;
    }
    if let Some(h) = wanted_height {
        if h < video.height {
            reasons.push(format!("quality limited to {h}p"));
        }
        // A quality asked for by name is asked for with its rate (`quality_rates`), which only a conversion keeps
        // to, at the film's own size too. More than the film has is the server's own choice again.
        if h <= video.height {
            picture_fits = false;
        }
    }
    if !has(&caps.containers, &probe.container) {
        reasons.push(format!("container {} is not supported by this device", probe.container));
    }
    if !has(&caps.video, &video.codec) {
        reasons.push(format!("video codec {} is not supported by this device", video.codec));
        picture_fits = false;
    } else {
        if video.bit_depth > 8 && !caps.ten_bit {
            reasons.push(format!("{}-bit video is not supported by this device", video.bit_depth));
            picture_fits = false;
        }
        if video.hdr && !caps.hdr {
            reasons.push("HDR needs tone mapping for this device".into());
            picture_fits = false;
        }
    }
    if let Some(max) = caps.max_height {
        if video.height > max && wanted_height.is_none() {
            reasons.push(format!("resolution above {max}p"));
            picture_fits = false;
        }
    }
    if let Some(ord) = audio_ord {
        let track = &probe.audio[probe.audio.iter().position(|a| a.ord == ord).unwrap_or(0)];
        if !has(&caps.audio, &track.codec) {
            reasons.push(format!("audio codec {} is not supported by this device", track.codec));
            sound_fits = false;
        }
        sound_fits = sound_fits && sound_passes_on(track);
        // Browsers play the first audio track of a file and cannot switch.
        if Some(ord) != probe.audio.first().map(|a| a.ord) {
            reasons.push("a different audio track was selected".into());
        }
    }
    if reasons.is_empty() {
        return Decision { method: Method::Direct, reasons, audio_ord };
    }

    // Plan the transcode, no taller than this server converts in time. Where it converts nothing at all, the plan
    // is still made: its picture may be passed on untouched, which costs nothing (`refused` says when not).
    let most = match tools.converts {
        Converts::Upto(h) => h,
        Converts::Any | Converts::Nothing => u32::MAX,
    };
    let cap_height = caps.max_height.unwrap_or(2160).min(most);
    let auto_height = video.height.min(1080).min(cap_height);
    let height = even(wanted_height.map(|h| h.min(video.height).min(most)).unwrap_or(auto_height).max(144) as f64);
    let width = even(height as f64 * video.width as f64 / video.height.max(1) as f64);
    let (fps_num, fps_den) = pick_fps(video.fps);
    let fps = fps_num as f64 / fps_den as f64;
    let gop = (fps * 4.0).round().max(1.0) as u32;
    let seg_dur = gop as f64 * fps_den as f64 / fps_num as f64;
    let duration = match video.duration {
        Some(d) if d > 0.0 && (probe.duration <= 0.0 || d < probe.duration + 1.0) => d,
        _ => probe.duration,
    };
    let seg_count = (((duration - 0.02) / seg_dur).ceil() as u32).max(1);
    let spec = TranscodeSpec {
        path: path.to_path_buf(),
        video_index: video.index,
        audio_ord,
        width,
        height,
        video_kbps: kbps_for(height),
        fps_num,
        fps_den,
        gop,
        seg_dur,
        seg_count,
        duration,
        deinterlace: video.interlaced,
        tonemap: video.hdr && tools.tonemap,
        vaapi: if hw_allowed { tools.vaapi_device.clone() } else { None },
        may_copy: picture_fits && passes_on(video),
        may_copy_sound: sound_fits,
        no_bigger: probe.bitrate > 0
            && probe.bitrate <= (kbps_for(height) + if audio_ord.is_some() { AUDIO_KBPS } else { 0 }) as i64 * 1000,
        copy: None,
        input: Vec::new(),
    };
    Decision { method: Method::Transcode(Box::new(spec)), reasons, audio_ord }
}

/// Heights offered in the quality menu for a source of the given height: those this server converts in time.
pub fn quality_options(src_height: u32) -> Vec<u32> {
    qualities_with(src_height, converts())
}

/// Heights offered for a source of the given height by a server that converts what `converts` says.
pub fn qualities_with(src_height: u32, converts: Converts) -> Vec<u32> {
    QUALITIES.iter().map(|(h, _)| *h).filter(|h| *h <= src_height.max(360) && converts.allows(*h)).collect()
}

/// Why a film cannot be had as planned, where its picture would have to be made anew and this server makes no
/// pictures (a small machine, or Settings say so): its picture was not passed on untouched, and nothing else is
/// sent instead of a film the device has said it cannot play.
pub fn refused(tools: &Tools, decision: &Decision) -> Option<String> {
    let Method::Transcode(spec) = &decision.method else { return None };
    refuses(tools, spec, &decision.reasons)
}

/// [`refused`], for a plan already taken out of its decision.
pub fn refuses(tools: &Tools, spec: &TranscodeSpec, reasons: &[String]) -> Option<String> {
    (spec.copy.is_none() && tools.converts == Converts::Nothing).then(|| {
        let why = if reasons.is_empty() { String::new() } else { format!(" ({})", reasons.join("; ")) };
        format!(
            "this server does not convert video, and this film does not play here as it is{why}. Play it on a device that \
             plays it as it is, or switch conversion on in Settings, Playback"
        )
    })
}

/// What a conversion to each of these heights sends in a second at most, picture and sound as they travel, in
/// kilobits: what a player on a narrow line weighs a quality against.
pub fn quality_rates(heights: &[u32]) -> Vec<u32> {
    heights.iter().map(|h| packed(kbps_for(*h) + AUDIO_KBPS)).collect()
}

/// A film's own picture, as a player is told of it: its size and codec, and the whole file's bit rate and bytes.
pub fn source_told(probe: &Probe, bytes: i64) -> Option<serde_json::Value> {
    probe.video.as_ref().map(|v| {
        serde_json::json!({
            "width": v.width, "height": v.height, "codec": v.codec, "hdr": v.hdr,
            "kbps": (probe.bitrate / 1000).max(0), "bytes": bytes.max(0),
        })
    })
}

/// The height a quality asks for: `720` or `720p`. Nothing for `auto`, or for anything else.
pub fn asked_height(quality: Option<&str>) -> Option<u32> {
    quality.and_then(|q| q.trim().trim_end_matches('p').parse().ok()).filter(|h| *h > 0)
}

impl TranscodeSpec {
    /// What the conversion sends in a second at most, picture and sound as they travel, in kilobits. For a picture
    /// passed on untouched it is the whole file's rate, which is what such a stream comes to at most over the film.
    pub fn kbps(&self) -> u32 {
        packed(self.video_kbps + if self.audio_ord.is_some() { AUDIO_KBPS } else { 0 })
    }

    /// The most the whole conversion comes to, in bytes: what it may send in a second, for the film's length.
    pub fn most_bytes(&self) -> u64 {
        (self.kbps() as f64 * 125.0 * self.duration.max(0.0)) as u64
    }

    /// The conversion as a player is told of it. `copy` says that its picture is the film's own, passed on untouched
    /// (the size and the rate are then the film's, and the segments differ in length, `segment_seconds` being the
    /// longest); `audio_copy` says the same of its sound.
    pub fn describe(&self) -> serde_json::Value {
        serde_json::json!({
            "width": self.width, "height": self.height, "video_kbps": self.video_kbps,
            "hardware": self.vaapi.is_some(), "tonemap": self.tonemap, "segment_seconds": self.seg_dur,
            "segments": self.seg_count,
            "copy": self.copy.is_some(), "audio_copy": self.copy.as_ref().is_some_and(|c| c.sound),
        })
    }

    /// What tells this conversion of a file (its `file` id and `size`) from any other: the same word for the same
    /// picture and sound cut into the same pieces, whoever asks and whenever. A piece of one conversion, by its
    /// number, is as good as that piece of another under the same word, so an app that keeps pieces of a film may
    /// answer with them. Which encoder made a piece is no part of it: a conversion may change encoders on the way.
    ///
    /// A picture passed on untouched has a word of its own, apart from every conversion's: its pieces are cut where
    /// the film's keyframes are, and match only pieces cut at the same places, with sound that came the same way.
    pub fn variant(&self, file: i64, size: i64) -> String {
        let mut words = format!(
            "{file} {size} v{} a{:?} {}x{} {}k {}/{} gop{} n{} d{} t{}",
            self.video_index,
            self.audio_ord,
            self.width,
            self.height,
            self.video_kbps,
            self.fps_num,
            self.fps_den,
            self.gop,
            self.seg_count,
            self.deinterlace,
            self.tonemap
        );
        if let Some(plan) = &self.copy {
            words.push_str(&format!(" copy s{} o{} e{} {:?}", plan.sound, plan.origin, plan.end, plan.cuts));
        }
        crate::util::sha256_hex(words.as_bytes())[..16].to_string()
    }

    /// Turns the plan into one that passes the picture on untouched, cut into segments at the film's own
    /// keyframes. Says whether it did: it does not when the plan calls for a new picture, when a decoder cannot
    /// start at every keyframe (a segment has to be playable by itself), or when the keyframes are too far apart
    /// to seek by.
    pub fn copy_at(&mut self, probe: &Probe, keyframes: &Keyframes) -> bool {
        let Some(video) = probe.video.as_ref().filter(|_| self.may_copy && keyframes.clean != Some(false)) else { return false };
        let keyframes = &keyframes.times[..];
        let (Some(&first), true) = (keyframes.first(), keyframes.windows(2).all(|w| w[0] < w[1])) else { return false };
        if first < 0 || self.duration <= 0.0 {
            return false;
        }
        // Longer segments for a film with so many keyframes that the list of cuts would not fit in a command.
        let mut least = COPY_SEGMENT;
        let cuts = loop {
            let cuts = cuts_of(keyframes, least);
            if cuts.len() * 14 <= COPY_CUT_LIST {
                break cuts;
            }
            least *= 2;
        };
        let last = cuts[cuts.len() - 1];
        let origin = if first > COPY_LEAD { first } else { 0 };
        let end = (origin + (self.duration * 1e6) as i64).max(last + 50_000);
        let lengths = (0..cuts.len()).map(|n| cuts.get(n + 1).copied().unwrap_or(end) - if n == 0 { origin } else { cuts[n] });
        let longest = lengths.max().unwrap_or(0);
        if longest > COPY_LONGEST {
            return false;
        }

        let sound = self.audio_ord.and_then(|ord| probe.audio.iter().find(|a| a.ord == ord));
        let fps = self.fps_num as f64 / self.fps_den.max(1) as f64;
        let mut codecs = h264_codec_of(video).unwrap_or_else(|| h264_codec_string(video.height, fps).to_string());
        if sound.is_some() {
            // Passed on or converted, the sound is plain AAC.
            codecs.push_str(",mp4a.40.2");
        }
        let bits_per_second = if probe.bitrate > 0 { probe.bitrate as u64 } else { kbps_for(video.height) as u64 * 1000 };
        (self.width, self.height) = (video.width, video.height);
        self.video_kbps = (bits_per_second / 1000) as u32;
        (self.gop, self.deinterlace, self.tonemap, self.vaapi) = (0, false, false, None);
        self.seg_count = cuts.len() as u32;
        self.seg_dur = longest as f64 / 1e6;
        self.copy = Some(CopyPlan { cuts, origin, end, sound: sound.is_some() && self.may_copy_sound, codecs, bits_per_second });
        true
    }

    /// Where segment `n` starts, in seconds from the start of the stream.
    pub fn segment_start(&self, n: u32) -> f64 {
        match &self.copy {
            // The first segment starts where the file does, which can be before its first keyframe.
            Some(_) if n == 0 => 0.0,
            Some(plan) => (plan.cuts.get(n as usize).copied().unwrap_or(plan.end) - plan.origin) as f64 / 1e6,
            None => n as f64 * self.seg_dur,
        }
    }

    /// The segment that holds a moment of the stream.
    pub fn segment_at(&self, seconds: f64) -> u32 {
        let last = self.seg_count.saturating_sub(1);
        let seconds = if seconds.is_finite() { seconds.max(0.0) } else { 0.0 };
        match &self.copy {
            Some(plan) => {
                let at = plan.origin + (seconds * 1e6) as i64;
                (plan.cuts.partition_point(|cut| *cut <= at).saturating_sub(1) as u32).min(last)
            }
            None => ((seconds / self.seg_dur).floor() as u32).min(last),
        }
    }

    /// Full ffmpeg argument list for a run that starts at segment `start_seg`.
    pub fn ffmpeg_args(&self, start_seg: u32, out_dir: &Path, use_hw: bool) -> Vec<String> {
        if let Some(plan) = &self.copy {
            return self.copy_args(plan, start_seg, out_dir);
        }
        let start = start_seg as f64 * self.seg_dur;
        let mut a = self.encode_args(start, use_hw);
        // A constant positive offset keeps timestamps identical across runs:
        // without it the muxer shifts the first run to avoid negative DTS.
        a.extend(
            [
                "-max_muxing_queue_size",
                "4096",
                "-output_ts_offset",
                &format!("{:.6}", start + 10.0),
                "-f",
                "segment",
                "-segment_time",
                &format!("{:.6}", self.seg_dur),
                "-segment_format",
                "mpegts",
                "-segment_start_number",
                &start_seg.to_string(),
                &crate::util::path_str(&out_dir.join("seg-%d.ts")),
            ]
            .map(String::from),
        );
        a
    }

    /// For a television that plays a stream as it comes (DLNA): one MPEG transport stream on standard output,
    /// from `start` seconds into the film.
    pub fn stream_args(&self, start: f64, use_hw: bool) -> Vec<String> {
        let mut a = self.encode_args(start, use_hw);
        a.extend(["-max_muxing_queue_size", "4096", "-f", "mpegts", "-muxdelay", "0", "pipe:1"].map(String::from));
        a
    }

    /// A run that passes the picture on untouched, from segment `start_seg`.
    ///
    /// The picture cannot be cut anywhere but at a keyframe, so the cuts are named one by one, and three things
    /// make every run cut and stamp the film alike, wherever it starts and whichever ffmpeg does it:
    ///
    /// - The run's first keyframe is given time zero before the segmenter sees it. ffmpeg 5 counts the cut times
    ///   from zero and later versions from the first frame; with the first frame at zero the two are the same.
    /// - The shift that gives every frame the same timestamp in every run is added inside each segment file,
    ///   after the cut is decided (`output_ts_offset` of the segment's own format), and ffmpeg is told to leave
    ///   times below zero alone, where it would otherwise shift a run by its first frame.
    /// - A run from the middle lands one keyframe early and drops what comes before its own (`-copypriorss 0`):
    ///   the sound is then already flowing when the picture starts, and it does not matter that ffmpeg aims
    ///   a little early in files with B-frames. A run from the top of the file skips nothing, so sound that the
    ///   file has before its first picture is kept, as it is when the file is played as it is.
    fn copy_args(&self, plan: &CopyPlan, start_seg: u32, out_dir: &Path) -> Vec<String> {
        let n = (start_seg as usize).min(plan.cuts.len() - 1);
        let here = plan.cuts[n];
        let from_the_top = n == 0 && plan.origin == 0;
        let mut a: Vec<String> =
            ["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-seek_timestamp", "1"].map(String::from).to_vec();
        let mut push = |items: &[&str]| a.extend(items.iter().map(|s| s.to_string()));
        if !from_the_top {
            push(&["-itsoffset", &seconds(-COPY_STEP), "-ss", &seconds(here - COPY_STEP)]);
        } else if here > 0 {
            push(&["-itsoffset", &seconds(-here)]);
        }
        push(&["-i", &crate::util::path_str(&self.path)]);
        push(&["-map", &format!("0:{}", self.video_index)]);
        if let Some(ord) = self.audio_ord {
            push(&["-map", &format!("0:a:{ord}")]);
        }
        push(&["-sn", "-dn", "-map_metadata", "-1", "-map_chapters", "-1", "-c:v", "copy"]);
        if !from_the_top {
            push(&["-copypriorss", "0"]);
        }
        if self.audio_ord.is_some() {
            if plan.sound {
                push(&["-c:a", "copy"]);
            } else {
                push(&["-c:a", "aac", "-ac", "2", "-ar", "48000", "-b:a", &format!("{AUDIO_KBPS}k")]);
            }
        }
        push(&["-avoid_negative_ts", "disabled", "-max_muxing_queue_size", "4096", "-f", "segment"]);
        let times: Vec<String> = plan.cuts[n + 1..].iter().map(|cut| seconds(cut - here)).collect();
        if times.is_empty() {
            // The last segment: no cut at all, where ffmpeg would otherwise make one every two seconds.
            push(&["-segment_time", "1000000"]);
        } else {
            push(&["-segment_times", &times.join(","), "-segment_time_delta", "0.0002"]);
        }
        push(&[
            "-segment_format",
            "mpegts",
            "-segment_format_options",
            &format!("output_ts_offset={}", seconds(here - plan.origin + COPY_BASE)),
            "-segment_list",
            &crate::util::path_str(&out_dir.join(COPY_LIST)),
            "-segment_list_type",
            "csv",
            "-segment_start_number",
            &n.to_string(),
            &crate::util::path_str(&out_dir.join("seg-%d.ts")),
        ]);
        a
    }

    /// Whether the input is a stream from the web, whose address is nobody's to see.
    pub fn remote(&self) -> bool {
        !self.input.is_empty()
    }

    /// What ffmpeg said, as it may be logged or told: without the input's address when that is a stream's.
    pub fn told_safely(&self, said: &str) -> String {
        if self.remote() {
            crate::live::addresses_as(said, "the stream's address")
        } else {
            said.to_string()
        }
    }

    /// The input, the picture and the sound of a run from `start` seconds in: everything but where it goes.
    fn encode_args(&self, start: f64, use_hw: bool) -> Vec<String> {
        let hw = if use_hw { self.vaapi.as_deref() } else { None };
        let mut a: Vec<String> = ["-hide_banner", "-loglevel", "error", "-nostdin", "-y"].iter().map(|s| s.to_string()).collect();
        if let Some(dev) = hw {
            a.extend(["-vaapi_device".to_string(), dev.to_string()]);
        }
        a.extend(self.input.iter().cloned());
        let mut push = |items: &[&str]| a.extend(items.iter().map(|s| s.to_string()));
        if start > 0.0 {
            push(&["-ss", &format!("{start:.6}")]);
        }
        push(&["-i", &crate::util::path_str(&self.path)]);
        push(&["-map", &format!("0:{}", self.video_index)]);
        if let Some(ord) = self.audio_ord {
            push(&["-map", &format!("0:a:{ord}")]);
        }
        push(&["-sn", "-dn", "-map_metadata", "-1", "-map_chapters", "-1"]);
        a.extend(self.convert_args(use_hw));
        a
    }

    /// How the picture and the sound are made anew: the filters, the encoder and its rate, and stereo AAC. Where
    /// they come from and where they go is the caller's to say: a film's file, or a television channel.
    pub fn convert_args(&self, use_hw: bool) -> Vec<String> {
        let hw = if use_hw { self.vaapi.as_deref() } else { None };
        let mut a: Vec<String> = Vec::new();
        let mut push = |items: &[&str]| a.extend(items.iter().map(|s| s.to_string()));

        let mut vf: Vec<String> = Vec::new();
        if self.deinterlace {
            vf.push("bwdif=mode=send_frame".into());
        }
        vf.push(format!("scale={}:{}:flags=bicubic", self.width, self.height));
        vf.push("setsar=1".into());
        if self.tonemap {
            vf.push(
                "zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,tonemap=tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv".into(),
            );
        }
        vf.push(format!("fps={}/{}", self.fps_num, self.fps_den));
        vf.push(if hw.is_some() { "format=nv12,hwupload".into() } else { "format=yuv420p".into() });
        push(&["-vf", &vf.join(",")]);

        let (rate, buf) = (format!("{}k", self.video_kbps), format!("{}k", self.video_kbps * 2));
        let gop = self.gop.to_string();
        if hw.is_some() {
            push(&[
                "-c:v",
                "h264_vaapi",
                "-profile:v",
                "high",
                "-rc_mode",
                "VBR",
                "-b:v",
                &rate,
                "-maxrate",
                &rate,
                "-bufsize",
                &buf,
                "-g",
                &gop,
            ]);
        } else {
            push(&[
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-crf",
                "21",
                "-maxrate",
                &rate,
                "-bufsize",
                &buf,
                "-profile:v",
                "high",
                "-g",
                &gop,
                "-keyint_min",
                &gop,
                "-sc_threshold",
                "0",
            ]);
        }
        if self.audio_ord.is_some() {
            push(&["-c:a", "aac", "-ac", "2", "-ar", "48000", "-b:a", &format!("{AUDIO_KBPS}k")]);
        }
        a
    }

    pub fn master_playlist(&self) -> String {
        let fps = self.fps_num as f64 / self.fps_den as f64;
        if let Some(plan) = &self.copy {
            return format!(
                "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-INDEPENDENT-SEGMENTS\n#EXT-X-STREAM-INF:BANDWIDTH={},AVERAGE-BANDWIDTH={},RESOLUTION={}x{},FRAME-RATE={:.3},CODECS=\"{}\"\nindex.m3u8\n",
                plan.bits_per_second * 3 / 2,
                plan.bits_per_second,
                self.width,
                self.height,
                fps,
                plan.codecs
            );
        }
        let audio_bps = if self.audio_ord.is_some() { AUDIO_KBPS as u64 * 1000 } else { 0 };
        let codecs = if self.audio_ord.is_some() {
            format!("{},mp4a.40.2", h264_codec_string(self.height, fps))
        } else {
            h264_codec_string(self.height, fps).to_string()
        };
        format!(
            "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-INDEPENDENT-SEGMENTS\n#EXT-X-STREAM-INF:BANDWIDTH={},AVERAGE-BANDWIDTH={},RESOLUTION={}x{},FRAME-RATE={:.3},CODECS=\"{}\"\nindex.m3u8\n",
            self.video_kbps as u64 * 1100 + audio_bps,
            self.video_kbps as u64 * 700 + audio_bps,
            self.width,
            self.height,
            fps,
            codecs
        )
    }

    pub fn media_playlist(&self) -> String {
        let mut s = String::with_capacity(64 + self.seg_count as usize * 28);
        s.push_str("#EXTM3U\n#EXT-X-VERSION:3\n");
        s.push_str(&format!("#EXT-X-TARGETDURATION:{}\n", self.seg_dur.ceil() as u32));
        // True of a copied picture too: a segment that does not start with a picture that begins anew is not sent.
        s.push_str("#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-INDEPENDENT-SEGMENTS\n");
        for n in 0..self.seg_count {
            let dur = if self.copy.is_some() {
                self.segment_start(n + 1) - self.segment_start(n)
            } else if n + 1 == self.seg_count {
                (self.duration - n as f64 * self.seg_dur).clamp(0.05, self.seg_dur)
            } else {
                self.seg_dur
            };
            s.push_str(&format!("#EXTINF:{dur:.6},\nseg-{n}.ts\n"));
        }
        s.push_str("#EXT-X-ENDLIST\n");
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::probe::{AudioTrack, VideoInfo};

    fn probe(container: &str, vcodec: &str, acodec: &str, w: u32, h: u32, fps: f64) -> Probe {
        Probe {
            container: container.into(),
            duration: 100.0,
            video: Some(VideoInfo { index: 0, codec: vcodec.into(), width: w, height: h, bit_depth: 8, fps, ..Default::default() }),
            audio: vec![AudioTrack { index: 1, ord: 0, codec: acodec.into(), channels: 2, default: true, ..Default::default() }],
            ..Default::default()
        }
    }

    fn spec(d: &Decision) -> &TranscodeSpec {
        match &d.method {
            Method::Transcode(s) => s,
            Method::Direct => panic!("expected a transcode: {:?}", d.reasons),
        }
    }

    #[test]
    fn frame_rates() {
        assert_eq!(pick_fps(23.976), (24000, 1001));
        assert_eq!(pick_fps(25.0), (25, 1));
        assert_eq!(pick_fps(29.97), (30000, 1001));
        assert_eq!(pick_fps(59.94), (60000, 1001));
        assert_eq!(pick_fps(120.0), (60, 1));
        assert_eq!(pick_fps(15.0), (15, 1));
        assert_eq!(pick_fps(29.83), (30000, 1001));
    }

    #[test]
    fn a_small_server_converts_no_picture_and_a_middling_one_none_above_what_it_makes_in_time() {
        let film = probe("mkv", "hevc", "ac3", 3840, 2160, 23.976);
        let ask = PlayRequest::default();
        // Where nothing is converted, the plan is still made (its picture might be passed on), and refused unless it is.
        let small = Tools { converts: Converts::Nothing, ..Default::default() };
        let d = decide(&film, Path::new("/x.mkv"), &ask, &small, true);
        let why = refused(&small, &d).expect("a picture that would be made anew is refused");
        assert!(why.starts_with("this server does not convert video"), "{why}");
        assert!(why.contains("video codec hevc is not supported by this device"), "{why}");
        assert_eq!(qualities_with(2160, Converts::Nothing), Vec::<u32>::new());
        // A film that plays as it is plays on a small server too.
        let d = decide(&probe("mp4", "h264", "aac", 1920, 1080, 25.0), Path::new("/x.mp4"), &ask, &small, true);
        assert!(matches!(d.method, Method::Direct) && refused(&small, &d).is_none());

        let middling = Tools { converts: Converts::Upto(720), ..Default::default() };
        let d = decide(&film, Path::new("/x.mkv"), &ask, &middling, true);
        assert_eq!((spec(&d).width, spec(&d).height), (1280, 720));
        assert!(refused(&middling, &d).is_none());
        let d = decide(&film, Path::new("/x.mkv"), &PlayRequest { quality: Some("1080".into()), ..Default::default() }, &middling, true);
        assert_eq!(spec(&d).height, 720);
        assert_eq!(qualities_with(2160, Converts::Upto(720)), vec![720, 480, 360]);
        assert_eq!(qualities_with(1080, Converts::Any), vec![1080, 720, 480, 360]);
    }

    #[test]
    fn direct_play_when_everything_fits() {
        let tools = Tools::default();
        let d = decide(&probe("mp4", "h264", "aac", 1920, 1080, 25.0), Path::new("/x.mp4"), &PlayRequest::default(), &tools, true);
        assert!(matches!(d.method, Method::Direct), "{:?}", d.reasons);
    }

    #[test]
    fn transcodes_unsupported_and_plans_exact_segments() {
        let tools = Tools::default();
        let d = decide(&probe("mkv", "hevc", "ac3", 3840, 2160, 23.976), Path::new("/x.mkv"), &PlayRequest::default(), &tools, true);
        let s = spec(&d);
        assert_eq!((s.width, s.height), (1920, 1080));
        assert_eq!((s.fps_num, s.fps_den, s.gop), (24000, 1001, 96));
        assert!((s.seg_dur - 4.004).abs() < 1e-9);
        assert_eq!(s.seg_count, 25);
        assert_eq!(d.reasons.len(), 3);

        let playlist = s.media_playlist();
        assert_eq!(playlist.matches("#EXTINF").count(), 25);
        assert!(playlist.contains("#EXTINF:4.004000,\nseg-0.ts"));
        assert!(playlist.ends_with("#EXT-X-ENDLIST\n"));
        let total: f64 =
            playlist.lines().filter_map(|l| l.strip_prefix("#EXTINF:")).map(|l| l.trim_end_matches(',').parse::<f64>().unwrap()).sum();
        assert!((total - 100.0).abs() < 1e-3);

        let args = s.ffmpeg_args(5, Path::new("/tmp/s"), false);
        let joined = args.join(" ");
        assert!(joined.contains("-ss 20.020000 -i /x.mkv"));
        assert!(joined.contains("-output_ts_offset 30.020000"));
        assert!(joined.contains("-segment_start_number 5 /tmp/s/seg-%d.ts"));
        assert!(joined.contains("-g 96 -keyint_min 96 -sc_threshold 0"));
        assert!(!s.ffmpeg_args(0, Path::new("/tmp/s"), false).contains(&"-ss".to_string()));
    }

    #[test]
    fn quality_and_audio_selection_force_transcode() {
        let tools = Tools::default();
        let mut p = probe("mp4", "h264", "aac", 1920, 1080, 30.0);
        let req = PlayRequest { quality: Some("720".into()), ..Default::default() };
        let d = decide(&p, Path::new("/x.mp4"), &req, &tools, true);
        assert_eq!((spec(&d).width, spec(&d).height, spec(&d).video_kbps), (1280, 720, 4000));

        p.audio.push(AudioTrack { index: 2, ord: 1, codec: "aac".into(), channels: 2, ..Default::default() });
        let req = PlayRequest { audio: Some(1), ..Default::default() };
        let d = decide(&p, Path::new("/x.mp4"), &req, &tools, true);
        assert_eq!(spec(&d).audio_ord, Some(1));
        assert!(spec(&d).ffmpeg_args(0, Path::new("/t"), false).join(" ").contains("-map 0:0 -map 0:a:1"));

        // Asking for more than the source has is not a reason to transcode.
        let req = PlayRequest { quality: Some("2160".into()), ..Default::default() };
        let d = decide(&probe("mp4", "h264", "aac", 1920, 1080, 30.0), Path::new("/x.mp4"), &req, &tools, true);
        assert!(matches!(d.method, Method::Direct));
    }

    #[test]
    fn a_quality_above_what_the_device_shows_is_the_most_it_shows() {
        let tools = Tools::default();
        let tv = Caps { max_height: Some(1080), ..Caps::baseline() };
        let ask = |quality: &str| PlayRequest { caps: Some(tv.clone()), quality: Some(quality.into()), ..Default::default() };
        // 2160p asked of a 1080p screen: converted down, not sent as it is.
        let d = decide(&probe("mp4", "h264", "aac", 3840, 2160, 24.0), Path::new("/x.mp4"), &ask("2160"), &tools, true);
        assert_eq!((spec(&d).width, spec(&d).height, spec(&d).video_kbps), (1920, 1080, 8000));
        let d = decide(&probe("mp4", "h264", "aac", 3840, 2160, 24.0), Path::new("/x.mp4"), &ask("720p"), &tools, true);
        assert_eq!((spec(&d).height, spec(&d).video_kbps), (720, 4000));
        // What fits the screen as it is still goes as it is.
        let d = decide(&probe("mp4", "h264", "aac", 1920, 1080, 24.0), Path::new("/x.mp4"), &ask("2160"), &tools, true);
        assert!(matches!(d.method, Method::Direct), "{:?}", d.reasons);
        assert_eq!(quality_rates(&quality_options(1080)), vec![8383, 4303, 2059, 1141]);
        assert_eq!(asked_height(Some("auto")), None);
        assert_eq!((asked_height(Some(" 480p ")), asked_height(Some("0")), asked_height(None)), (Some(480), None, None));
        let d = decide(&probe("mkv", "hevc", "aac", 1920, 1080, 24.0), Path::new("/x.mkv"), &ask("auto"), &tools, true);
        let told = spec(&d).describe();
        assert_eq!(
            (told["height"].as_u64(), told["video_kbps"].as_u64(), told["hardware"].as_bool()),
            (Some(1080), Some(8000), Some(false))
        );
        // Picture and sound at 8160 kilobits a second travel as 8383: a hundred seconds of that, at most.
        assert_eq!((spec(&d).kbps(), spec(&d).most_bytes()), (8383, 104_787_500));
    }

    #[test]
    fn a_conversion_is_known_by_what_it_makes() {
        let tools = Tools::default();
        let film = probe("mkv", "hevc", "aac", 1920, 1080, 24.0);
        let made = |quality: &str, start: f64, audio: Option<u32>| {
            let ask = PlayRequest { quality: Some(quality.into()), start: Some(start), audio, ..Default::default() };
            let d = decide(&film, Path::new("/x.mkv"), &ask, &tools, true);
            (spec(&d).variant(7, 1000), spec(&d).describe()["segments"].as_u64())
        };
        let (word, pieces) = made("720", 0.0, None);
        // Sixteen hex digits, and as many pieces as the playlist lists: a hundred seconds in pieces of four.
        assert!(word.len() == 16 && word.chars().all(|c| c.is_ascii_hexdigit()), "{word}");
        assert_eq!(pieces, Some(25));
        // Asked again from further on, or with hardware allowed or not: the same pieces under the same word.
        assert_eq!(made("720", 60.0, None).0, word);
        let ask = PlayRequest { quality: Some("720".into()), ..Default::default() };
        assert_eq!(spec(&decide(&film, Path::new("/x.mkv"), &ask, &tools, false)).variant(7, 1000), word);
        // Another quality, another file, or the same file changed: another word.
        assert_ne!(made("480", 0.0, None).0, word);
        let d = decide(&film, Path::new("/x.mkv"), &ask, &tools, true);
        assert_ne!(spec(&d).variant(8, 1000), word);
        assert_ne!(spec(&d).variant(7, 1001), word);
    }

    #[test]
    fn portrait_video_keeps_aspect() {
        let tools = Tools::default();
        let d = decide(&probe("mkv", "h264", "aac", 1080, 1920, 30.0), Path::new("/x.mkv"), &PlayRequest::default(), &tools, true);
        assert_eq!((spec(&d).width, spec(&d).height), (608, 1080));
    }

    /// A film as most are kept: H.264 in Matroska with AC-3 sound, 23.976 frames a second.
    fn film() -> Probe {
        let mut p = probe("mkv", "h264", "ac3", 1920, 1080, 23.976);
        let v = p.video.as_mut().unwrap();
        (v.pix_fmt, v.profile, v.level) = (Some("yuv420p".into()), Some("High".into()), Some(41));
        p.bitrate = 9_000_000;
        p
    }

    /// A device that plays H.264 and AAC, in MP4 only.
    fn phone() -> PlayRequest {
        let list = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
        PlayRequest {
            caps: Some(Caps { containers: list(&["mp4"]), video: list(&["h264"]), audio: list(&["aac"]), ..Default::default() }),
            ..Default::default()
        }
    }

    /// Keyframes as an encoder leaves them: at every change of scene, and at the latest every ten seconds.
    const KEYFRAMES: [i64; 13] = [
        0, 5_214_000, 12_513_000, 14_348_000, 24_775_000, 31_156_000, 41_583_000, 51_260_000, 59_476_000, 69_903_000, 75_284_000,
        85_711_000, 95_000_000,
    ];

    fn planned(p: &Probe, req: &PlayRequest) -> TranscodeSpec {
        match decide(p, Path::new("/f/x.mkv"), req, &Tools::default(), true).method {
            Method::Transcode(s) => *s,
            Method::Direct => panic!("expected a stream to be planned"),
        }
    }

    #[test]
    fn a_picture_passed_on_has_a_word_of_its_own() {
        let p = film();
        let converted = planned(&p, &phone());
        let passed_on = copied(&p, &phone(), &KEYFRAMES);
        let word = passed_on.variant(7, 1000);
        // Never a conversion's word: its pieces are cut where the film's keyframes are, not every four seconds.
        assert!(word.len() == 16 && word != converted.variant(7, 1000), "{word}");
        let told = passed_on.describe();
        assert_eq!((told["copy"].as_bool(), told["audio_copy"].as_bool(), told["segments"].as_u64()), (Some(true), Some(false), Some(12)));
        assert_eq!(converted.describe()["copy"].as_bool(), Some(false));
        // Asked for again from further on: the same pieces under the same word.
        assert_eq!(copied(&p, &PlayRequest { start: Some(60.0), ..phone() }, &KEYFRAMES).variant(7, 1000), word);
        // Another file, or the same film cut elsewhere: other pieces.
        assert_ne!(passed_on.variant(8, 1000), word);
        assert_ne!(copied(&p, &phone(), &KEYFRAMES[..12]).variant(7, 1000), word);
        // Sound that is the film's own and sound made anew do not mix under one word either.
        let mut aac = film();
        (aac.audio[0].codec, aac.audio[0].profile) = ("aac".into(), Some("LC".into()));
        let mut without_aac = phone();
        without_aac.caps.as_mut().unwrap().audio.clear();
        let (its_own, made_anew) = (copied(&aac, &phone(), &KEYFRAMES), copied(&aac, &without_aac, &KEYFRAMES));
        assert!(its_own.copy.as_ref().unwrap().sound && !made_anew.copy.as_ref().unwrap().sound);
        assert_eq!(its_own.describe()["audio_copy"].as_bool(), Some(true));
        assert_ne!(its_own.variant(7, 1000), made_anew.variant(7, 1000));
    }

    #[test]
    fn a_film_is_no_bigger_than_a_conversion_when_its_whole_file_fits_under_the_conversions_limit() {
        // 1080p is converted at up to 8000 kbit/s, with 160 of sound: a film of 9 Mbit/s is larger than that.
        let mut p = film();
        let s = planned(&p, &phone());
        assert!(s.may_copy && !s.no_bigger && s.video_kbps == 8000);
        p.bitrate = 8_160_000;
        assert!(planned(&p, &phone()).no_bigger);
        p.bitrate = 8_160_001;
        assert!(!planned(&p, &phone()).no_bigger);
        // A file that does not say how large it is cannot be known to be small.
        p.bitrate = 0;
        assert!(!planned(&p, &phone()).no_bigger);
        // Without sound there is none to count.
        p.bitrate = 8_100_000;
        p.audio.clear();
        assert!(!planned(&p, &phone()).no_bigger);
        p.bitrate = 8_000_000;
        assert!(planned(&p, &phone()).no_bigger);
        // The limit is that of the picture's own size: 720p is converted at up to 4000.
        let mut small = probe("mkv", "h264", "ac3", 1280, 720, 25.0);
        small.bitrate = 4_160_000;
        assert!(planned(&small, &phone()).no_bigger);
        small.bitrate = 4_600_000;
        assert!(!planned(&small, &phone()).no_bigger);
        // A picture larger than 1080p would be converted down to it, so that is what it is held against.
        let mut large = probe("mkv", "h264", "ac3", 3840, 2160, 25.0);
        large.bitrate = 8_160_000;
        assert!(planned(&large, &phone()).no_bigger);
        large.bitrate = 20_000_000;
        assert!(!planned(&large, &phone()).no_bigger);
    }

    /// What a film's index says, with every keyframe that was looked at one a decoder can start at.
    fn index(times: &[i64]) -> Keyframes {
        Keyframes { times: times.to_vec(), clean: Some(true) }
    }

    fn copied(p: &Probe, req: &PlayRequest, keyframes: &[i64]) -> TranscodeSpec {
        let mut s = planned(p, req);
        assert!(s.copy_at(p, &index(keyframes)), "expected the picture to be passed on");
        s
    }

    #[test]
    fn a_picture_the_device_plays_is_passed_on_when_only_its_wrapping_is_in_the_way() {
        let s = planned(&film(), &phone());
        assert!(s.may_copy && !s.may_copy_sound && s.copy.is_none(), "AC-3 is converted, the picture is not");
        // Stereo AAC goes along as it is; with more channels it is mixed down, as converting would do.
        let mut p = film();
        (p.audio[0].codec, p.audio[0].profile) = ("aac".into(), Some("LC".into()));
        assert!(planned(&p, &phone()).may_copy_sound);
        p.audio[0].channels = 6;
        assert!(!planned(&p, &phone()).may_copy_sound);
        // Another sound track than the first is no reason for a new picture.
        p.audio.push(AudioTrack { index: 2, ord: 1, codec: "aac".into(), profile: Some("LC".into()), channels: 1, ..Default::default() });
        let s = planned(&p, &PlayRequest { audio: Some(1), ..phone() });
        assert!(s.may_copy && s.may_copy_sound && s.audio_ord == Some(1));
        // The rarer kinds of AAC are made plain, as before.
        p.audio[1].profile = Some("HE-AAC".into());
        let s = planned(&p, &PlayRequest { audio: Some(1), ..phone() });
        assert!(s.may_copy && !s.may_copy_sound);

        // A quality above the film's own is no quality asked for: the picture is passed on as for `auto`.
        assert!(planned(&film(), &PlayRequest { quality: Some("2160".into()), ..phone() }).may_copy);
        assert!(planned(&film(), &PlayRequest { quality: Some("auto".into()), ..phone() }).may_copy);

        // Anything that calls for a new picture rules it out.
        let not = |change: &dyn Fn(&mut Probe, &mut PlayRequest)| {
            let (mut p, mut req) = (film(), phone());
            change(&mut p, &mut req);
            let mut s = planned(&p, &req);
            assert!(!s.may_copy);
            assert!(!s.copy_at(&p, &index(&KEYFRAMES)) && s.copy.is_none() && s.gop > 0);
        };
        not(&|_, req| req.force_transcode = true);
        not(&|_, req| req.quality = Some("720".into()));
        // The film's own size asked for by name is asked for at that quality's rate: a conversion as well.
        not(&|_, req| req.quality = Some("1080p".into()));
        not(&|_, req| req.caps.as_mut().unwrap().max_height = Some(720));
        not(&|p, _| p.video.as_mut().unwrap().codec = "hevc".into());
        not(&|p, _| p.video.as_mut().unwrap().codec = "mpeg4".into());
        not(&|p, req| {
            // 10-bit H.264: a device that takes 10-bit HEVC still cannot play it.
            let v = p.video.as_mut().unwrap();
            (v.bit_depth, v.pix_fmt) = (10, Some("yuv420p10le".into()));
            req.caps.as_mut().unwrap().ten_bit = true;
        });
        not(&|p, _| p.video.as_mut().unwrap().pix_fmt = Some("yuv444p".into()));
        not(&|p, _| p.video.as_mut().unwrap().pix_fmt = None);
        not(&|p, _| p.video.as_mut().unwrap().interlaced = true);
        not(&|p, _| p.video.as_mut().unwrap().rotation = 90);
        not(&|p, _| p.video.as_mut().unwrap().level = Some(60));
    }

    #[test]
    fn a_copied_picture_is_cut_at_the_films_own_keyframes() {
        let p = film();
        let s = copied(&p, &phone(), &KEYFRAMES);
        let plan = s.copy.as_ref().unwrap();
        // The keyframe at 14.3 s comes too soon after the one before it to start a segment of its own.
        assert_eq!(plan.cuts.len(), 12);
        assert!(!plan.cuts.contains(&14_348_000) && plan.cuts[3] == 24_775_000);
        assert_eq!((plan.origin, plan.end, plan.sound), (0, 100_000_000, false));
        assert_eq!((s.seg_count, s.width, s.height, s.video_kbps, s.gop), (12, 1920, 1080, 9000, 0));
        assert!((s.seg_dur - 12.262).abs() < 1e-9, "the longest segment: {}", s.seg_dur);
        assert!(s.vaapi.is_none() && !s.tonemap && !s.deinterlace);

        let playlist = s.media_playlist();
        assert!(playlist.contains("#EXT-X-TARGETDURATION:13\n") && playlist.contains("#EXT-X-INDEPENDENT-SEGMENTS\n"));
        assert!(playlist.contains("#EXTINF:5.214000,\nseg-0.ts\n#EXTINF:7.299000,\nseg-1.ts\n#EXTINF:12.262000,\nseg-2.ts\n"));
        assert!(playlist.ends_with("#EXTINF:5.000000,\nseg-11.ts\n#EXT-X-ENDLIST\n"));
        let total: f64 =
            playlist.lines().filter_map(|l| l.strip_prefix("#EXTINF:")).map(|l| l.trim_end_matches(',').parse::<f64>().unwrap()).sum();
        assert!((total - 100.0).abs() < 1e-6);
        let master = s.master_playlist();
        assert!(master.contains(
            "BANDWIDTH=13500000,AVERAGE-BANDWIDTH=9000000,RESOLUTION=1920x1080,FRAME-RATE=23.976,CODECS=\"avc1.640029,mp4a.40.2\""
        ));

        assert_eq!([0.0, 5.2, 5.214, 14.0, 24.775, 99.0, 1e9, -3.0, f64::NAN].map(|t| s.segment_at(t)), [0, 0, 1, 2, 3, 11, 11, 0, 0]);
        assert_eq!([0, 1, 2, 11, 12, 99].map(|n| s.segment_start(n)), [0.0, 5.214, 12.513, 95.0, 100.0, 100.0]);
    }

    #[test]
    fn every_run_of_a_copied_picture_cuts_and_stamps_it_alike() {
        let p = film();
        let s = copied(&p, &phone(), &KEYFRAMES);
        let out = Path::new("/tmp/s");
        // From the top of the file: nothing is skipped, and the first keyframe is at time zero as it is.
        assert_eq!(
            s.ffmpeg_args(0, out, true).join(" "),
            "-hide_banner -loglevel error -nostdin -y -seek_timestamp 1 -i /f/x.mkv -map 0:0 -map 0:a:0 -sn -dn -map_metadata -1 -map_chapters -1 \
             -c:v copy -c:a aac -ac 2 -ar 48000 -b:a 160k -avoid_negative_ts disabled -max_muxing_queue_size 4096 -f segment \
             -segment_times 5.214000,12.513000,24.775000,31.156000,41.583000,51.260000,59.476000,69.903000,75.284000,85.711000,95.000000 \
             -segment_time_delta 0.0002 -segment_format mpegts -segment_format_options output_ts_offset=10.000000 \
             -segment_list /tmp/s/segments.csv -segment_list_type csv -segment_start_number 0 /tmp/s/seg-%d.ts"
        );
        // From the middle: it lands in front of its keyframe, drops what comes before it, and counts from it;
        // the shift inside the segments puts every frame where the run from the top has it.
        let from_3 = s.ffmpeg_args(3, out, false).join(" ");
        assert!(from_3.contains("-seek_timestamp 1 -itsoffset -0.001000 -ss 24.774000 -i /f/x.mkv"), "{from_3}");
        assert!(from_3.contains("-c:v copy -copypriorss 0 -c:a aac"), "{from_3}");
        assert!(from_3
            .contains("-segment_times 6.381000,16.808000,26.485000,34.701000,45.128000,50.509000,60.936000,70.225000 -segment_time_delta"));
        assert!(from_3.contains("output_ts_offset=34.775000") && from_3.contains("-segment_start_number 3 /tmp/s/seg-%d.ts"));
        // The last segment is not cut at all, and a segment past the end is the last one.
        let last = s.ffmpeg_args(11, out, false).join(" ");
        assert!(
            last.contains("-ss 94.999000")
                && last.contains("-f segment -segment_time 1000000 -segment_format")
                && !last.contains("segment_times")
        );
        assert_eq!(s.ffmpeg_args(40, out, false), s.ffmpeg_args(11, out, false));
        // The picture goes through as it is: nothing is put into it or taken out.
        assert!(!from_3.contains("-bsf") && !from_3.contains("-vf") && !from_3.contains("libx264"));

        // Sound that is passed on as well, and a film without any.
        let mut q = film();
        (q.audio[0].codec, q.audio[0].profile) = ("aac".into(), Some("LC".into()));
        let with_sound = copied(&q, &phone(), &KEYFRAMES);
        assert!(
            with_sound.copy.as_ref().unwrap().sound
                && with_sound.ffmpeg_args(0, out, false).join(" ").contains("-c:v copy -c:a copy -avoid_negative_ts")
        );
        assert!(with_sound.master_playlist().contains("CODECS=\"avc1.640029,mp4a.40.2\""));
        q.audio.clear();
        let silent = copied(&q, &phone(), &KEYFRAMES);
        let args = silent.ffmpeg_args(0, out, false).join(" ");
        assert!(
            args.contains("-map 0:0 -sn")
                && args.contains("-c:v copy -avoid_negative_ts")
                && silent.master_playlist().contains("CODECS=\"avc1.640029\"")
        );
    }

    #[test]
    fn a_picture_that_starts_late_or_on_another_clock_keeps_the_films_own_time() {
        let p = film();
        // The sound starts with the file and the picture 0.7 s later: the first segment starts with the file, so
        // that a moment of the stream is the same moment as when the file is played as it is.
        let late: Vec<i64> = KEYFRAMES.iter().map(|k| k + 700_000).collect();
        let s = copied(&p, &phone(), &late);
        assert_eq!(s.copy.as_ref().unwrap().origin, 0);
        assert!(s.media_playlist().contains("#EXTINF:5.914000,\nseg-0.ts\n#EXTINF:7.299000,\nseg-1.ts\n"));
        assert_eq!([0.0, 0.3, 5.9, 5.914].map(|t| s.segment_at(t)), [0, 0, 0, 1]);
        assert_eq!((s.segment_start(0), s.segment_start(1)), (0.0, 5.914));
        let top = s.ffmpeg_args(0, Path::new("/t"), false).join(" ");
        assert!(
            top.contains("-seek_timestamp 1 -itsoffset -0.700000 -i /f/x.mkv") && !top.contains("-ss ") && !top.contains("copypriorss"),
            "{top}"
        );
        assert!(top.contains("-segment_times 5.214000,12.513000,") && top.contains("output_ts_offset=10.700000"), "{top}");
        assert!(s.ffmpeg_args(1, Path::new("/t"), false).join(" ").contains("output_ts_offset=15.914000"));

        // A clock that starts at ten minutes: the stream starts at the first keyframe, and even the first run seeks.
        let shifted: Vec<i64> = KEYFRAMES.iter().map(|k| k + 600_000_000).collect();
        let s = copied(&p, &phone(), &shifted);
        assert_eq!((s.copy.as_ref().unwrap().origin, s.copy.as_ref().unwrap().end), (600_000_000, 700_000_000));
        assert!(s.media_playlist().contains("#EXTINF:5.214000,\nseg-0.ts\n"));
        let top = s.ffmpeg_args(0, Path::new("/t"), false).join(" ");
        assert!(
            top.contains("-itsoffset -0.001000 -ss 599.999000 -i")
                && top.contains("-copypriorss 0")
                && top.contains("output_ts_offset=10.000000"),
            "{top}"
        );
    }

    #[test]
    fn keyframes_that_do_not_make_a_plan_leave_the_film_to_be_converted() {
        let p = film();
        let refused = |keyframes: &[i64]| {
            let mut s = planned(&p, &phone());
            let before = (s.seg_count, s.seg_dur, s.width, s.video_kbps);
            assert!(!s.copy_at(&p, &index(keyframes)) && s.copy.is_none());
            assert_eq!(before, (s.seg_count, s.seg_dur, s.width, s.video_kbps), "a plan that is refused changes nothing");
        };
        // A film with keyframes that a decoder cannot start at is not cut at any of them; one whose keyframes
        // could not be looked at is, and each segment is looked at before it is sent.
        let mut s = planned(&p, &phone());
        assert!(!s.copy_at(&p, &Keyframes { times: KEYFRAMES.to_vec(), clean: Some(false) }) && s.copy.is_none());
        assert!(s.copy_at(&p, &Keyframes { times: KEYFRAMES.to_vec(), clean: None }) && s.copy.is_some());
        refused(&[]);
        refused(&[0, 5_000_000, 5_000_000, 9_000_000]);
        refused(&[0, 9_000_000, 5_000_000]);
        refused(&[-40_000, 5_000_000]);
        // Half a minute between two keyframes is too long to wait at every seek.
        refused(&[0, 5_000_000, 35_000_000, 40_000_000, 95_000_000]);
        // An index that stops halfway through the film leaves one endless last segment.
        refused(&[0, 5_000_000, 10_000_000, 15_000_000, 20_000_000]);

        // A film of eleven hours with a keyframe every second: the list of cuts has to fit in one argument of a
        // command, so its segments are made longer.
        let mut long = film();
        long.duration = 40_000.0;
        long.video.as_mut().unwrap().duration = None;
        let many: Vec<i64> = (0..40_000).map(|n| n * 1_000_000).collect();
        let s = copied(&long, &phone(), &many);
        let cuts = &s.copy.as_ref().unwrap().cuts;
        assert!(cuts.windows(2).all(|w| w[1] - w[0] == 6_000_000) && cuts.len() == 6667, "{}", cuts.len());
        let longest = s.ffmpeg_args(0, Path::new("/t"), false).iter().map(String::len).max().unwrap();
        assert!(longest < 128 * 1024 - 1024, "one argument of {longest} bytes");
        assert_eq!(seconds(-1_000), "-0.001000");
        assert_eq!(seconds(86_400_123_456), "86400.123456");
        assert_eq!(
            h264_codec_of(&VideoInfo { profile: Some("Constrained Baseline".into()), level: Some(31), ..Default::default() }).as_deref(),
            Some("avc1.42e01f")
        );
        assert_eq!(h264_codec_of(&VideoInfo { profile: Some("High 10".into()), level: Some(51), ..Default::default() }), None);
    }
}
