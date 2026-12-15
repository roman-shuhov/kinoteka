//! Decides how a file reaches a given client: untouched (direct play) or
//! transcoded to H.264/AAC HLS, and plans the transcode.

use super::tools::Tools;
use crate::scan::probe::Probe;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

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

#[derive(Debug, Clone, Serialize)]
pub struct TranscodeSpec {
    pub path: PathBuf,
    pub video_index: u32,
    pub audio_ord: Option<u32>,
    pub width: u32,
    pub height: u32,
    pub video_kbps: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    /// Frames per segment; every segment is exactly one GOP.
    pub gop: u32,
    pub seg_dur: f64,
    pub seg_count: u32,
    pub duration: f64,
    pub deinterlace: bool,
    pub tonemap: bool,
    pub vaapi: Option<String>,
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
const AUDIO_KBPS: u32 = 160;

/// What a conversion sends in a second at most, in kilobits, for a picture and sound at these rates together: their
/// own, and what packing them into a transport stream adds. That is about a fiftieth of them and some sixty
/// kilobits whatever they are (the stream's own tables, and the room left over in each frame's last packet), as
/// measured on conversions held at their rate.
fn packed(kbps: u32) -> u32 {
    (kbps as f64 * 1.02).round() as u32 + 60
}

fn kbps_for(height: u32) -> u32 {
    QUALITIES.iter().rev().find(|(h, _)| *h >= height).map(|(_, k)| *k).unwrap_or(25000)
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

fn even(v: f64) -> u32 {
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
    if req.force_transcode {
        reasons.push("transcoding was requested".into());
    }
    if let Some(h) = wanted_height {
        if h < video.height {
            reasons.push(format!("quality limited to {h}p"));
        }
    }
    if !has(&caps.containers, &probe.container) {
        reasons.push(format!("container {} is not supported by this device", probe.container));
    }
    if !has(&caps.video, &video.codec) {
        reasons.push(format!("video codec {} is not supported by this device", video.codec));
    } else {
        if video.bit_depth > 8 && !caps.ten_bit {
            reasons.push(format!("{}-bit video is not supported by this device", video.bit_depth));
        }
        if video.hdr && !caps.hdr {
            reasons.push("HDR needs tone mapping for this device".into());
        }
    }
    if let Some(max) = caps.max_height {
        if video.height > max && wanted_height.is_none() {
            reasons.push(format!("resolution above {max}p"));
        }
    }
    if let Some(ord) = audio_ord {
        let track = &probe.audio[probe.audio.iter().position(|a| a.ord == ord).unwrap_or(0)];
        if !has(&caps.audio, &track.codec) {
            reasons.push(format!("audio codec {} is not supported by this device", track.codec));
        }
        // Browsers play the first audio track of a file and cannot switch.
        if Some(ord) != probe.audio.first().map(|a| a.ord) {
            reasons.push("a different audio track was selected".into());
        }
    }
    if reasons.is_empty() {
        return Decision { method: Method::Direct, reasons, audio_ord };
    }

    // Plan the transcode.
    let cap_height = caps.max_height.unwrap_or(2160);
    let auto_height = video.height.min(1080).min(cap_height);
    let height = even(wanted_height.map(|h| h.min(video.height)).unwrap_or(auto_height).max(144) as f64);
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
    };
    Decision { method: Method::Transcode(Box::new(spec)), reasons, audio_ord }
}

/// Heights offered in the quality menu for a source of the given height.
pub fn quality_options(src_height: u32) -> Vec<u32> {
    QUALITIES.iter().map(|(h, _)| *h).filter(|h| *h <= src_height.max(360)).collect()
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
    /// What the conversion sends in a second at most, picture and sound as they travel, in kilobits.
    pub fn kbps(&self) -> u32 {
        packed(self.video_kbps + if self.audio_ord.is_some() { AUDIO_KBPS } else { 0 })
    }

    /// The most the whole conversion comes to, in bytes: what it may send in a second, for the film's length.
    pub fn most_bytes(&self) -> u64 {
        (self.kbps() as f64 * 125.0 * self.duration.max(0.0)) as u64
    }

    /// The conversion as a player is told of it.
    pub fn describe(&self) -> serde_json::Value {
        serde_json::json!({
            "width": self.width, "height": self.height, "video_kbps": self.video_kbps,
            "hardware": self.vaapi.is_some(), "tonemap": self.tonemap, "segment_seconds": self.seg_dur,
            "segments": self.seg_count,
        })
    }

    /// What tells this conversion of a file (its `file` id and `size`) from any other: the same word for the same
    /// picture and sound cut into the same pieces, whoever asks and whenever. A piece of one conversion, by its
    /// number, is as good as that piece of another under the same word, so an app that keeps pieces of a film may
    /// answer with them. Which encoder made a piece is no part of it: a conversion may change encoders on the way.
    pub fn variant(&self, file: i64, size: i64) -> String {
        let words = format!(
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
        crate::util::sha256_hex(words.as_bytes())[..16].to_string()
    }

    /// Full ffmpeg argument list for a run that starts at segment `start_seg`.
    pub fn ffmpeg_args(&self, start_seg: u32, out_dir: &Path, use_hw: bool) -> Vec<String> {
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
                &out_dir.join("seg-%d.ts").to_string_lossy(),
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

    /// The input, the picture and the sound of a run from `start` seconds in: everything but where it goes.
    fn encode_args(&self, start: f64, use_hw: bool) -> Vec<String> {
        let hw = if use_hw { self.vaapi.as_deref() } else { None };
        let mut a: Vec<String> = ["-hide_banner", "-loglevel", "error", "-nostdin", "-y"].iter().map(|s| s.to_string()).collect();
        let mut push = |items: &[&str]| a.extend(items.iter().map(|s| s.to_string()));
        if let Some(dev) = hw {
            push(&["-vaapi_device", dev]);
        }
        if start > 0.0 {
            push(&["-ss", &format!("{start:.6}")]);
        }
        push(&["-i", &self.path.to_string_lossy()]);
        push(&["-map", &format!("0:{}", self.video_index)]);
        if let Some(ord) = self.audio_ord {
            push(&["-map", &format!("0:a:{ord}")]);
        }
        push(&["-sn", "-dn", "-map_metadata", "-1", "-map_chapters", "-1"]);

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
        s.push_str("#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-INDEPENDENT-SEGMENTS\n");
        for n in 0..self.seg_count {
            let dur =
                if n + 1 == self.seg_count { (self.duration - n as f64 * self.seg_dur).clamp(0.05, self.seg_dur) } else { self.seg_dur };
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
}
