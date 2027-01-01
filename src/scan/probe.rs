//! Technical metadata: ffprobe for video files, EXIF for photos.

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Probe {
    pub container: String,
    pub duration: f64,
    pub bitrate: i64,
    pub video: Option<VideoInfo>,
    pub audio: Vec<AudioTrack>,
    pub subs: Vec<SubTrack>,
    pub chapters: Vec<Chapter>,
    /// Recording time from container tags, when present.
    pub created: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct VideoInfo {
    pub index: u32,
    pub codec: String,
    pub profile: Option<String>,
    pub level: Option<i64>,
    /// Display size: rotation and pixel aspect ratio already applied.
    pub width: u32,
    pub height: u32,
    pub pix_fmt: Option<String>,
    pub bit_depth: u8,
    pub fps: f64,
    pub hdr: bool,
    pub interlaced: bool,
    pub rotation: i32,
    pub duration: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct AudioTrack {
    /// Absolute stream index in the file.
    pub index: u32,
    /// Position among audio streams (what `-map 0:a:N` wants).
    pub ord: u32,
    pub codec: String,
    pub profile: Option<String>,
    pub channels: u32,
    pub layout: Option<String>,
    pub language: Option<String>,
    pub title: Option<String>,
    pub default: bool,
    pub bitrate: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SubTrack {
    pub index: u32,
    pub ord: u32,
    pub codec: String,
    pub language: Option<String>,
    pub title: Option<String>,
    pub default: bool,
    pub forced: bool,
    pub sdh: bool,
    /// Text subtitles can be converted to WebVTT; bitmap ones cannot.
    pub text: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Chapter {
    pub start: f64,
    pub end: f64,
    pub title: Option<String>,
}

/// Runs a command, killing it if it exceeds `timeout`.
pub fn run_with_timeout(cmd: &mut Command, timeout: Duration) -> Result<Output> {
    let mut child = crate::os::start_std(cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()))?;
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let t_out = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = out.read_to_end(&mut buf);
        buf
    });
    let t_err = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = err.read_to_end(&mut buf);
        buf
    });
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if start.elapsed() > timeout {
            // Our own child, not waited for yet.
            crate::os::kill(child.id());
            let _ = child.kill();
            let _ = child.wait();
            return Err(anyhow!("timed out after {}s", timeout.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(8));
    };
    Ok(Output { status, stdout: t_out.join().unwrap_or_default(), stderr: t_err.join().unwrap_or_default() })
}

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}
fn text(v: &Value) -> Option<String> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}
/// Tags are case-insensitive in practice ("language", "LANGUAGE", "DURATION").
fn tag(stream: &Value, key: &str) -> Option<String> {
    let tags = stream.get("tags")?.as_object()?;
    tags.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).and_then(|(_, v)| text(v))
}
fn ratio(s: &str, sep: char) -> Option<(f64, f64)> {
    let (a, b) = s.split_once(sep)?;
    let (a, b) = (a.trim().parse::<f64>().ok()?, b.trim().parse::<f64>().ok()?);
    (a > 0.0 && b > 0.0).then_some((a, b))
}
/// "01:30:05.123000000" -> seconds.
fn hms(s: &str) -> Option<f64> {
    let mut parts = s.split(':');
    let (h, m, sec) = (parts.next()?, parts.next()?, parts.next()?);
    Some(h.trim().parse::<f64>().ok()? * 3600.0 + m.trim().parse::<f64>().ok()? * 60.0 + sec.trim().parse::<f64>().ok()?)
}

const TEXT_SUBS: &[&str] = &["subrip", "srt", "ass", "ssa", "mov_text", "webvtt", "text", "subviewer", "microdvd"];

pub fn probe_file(ffprobe: &Path, path: &Path) -> Result<Probe> {
    let mut cmd = Command::new(ffprobe);
    cmd.args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams", "-show_chapters"]);
    // A file kept with a storage service is read through the server, by the ranges ffprobe asks for: its start,
    // and its end where the file keeps its index there.
    let stored = crate::cloud::input(path);
    match &stored {
        Some((options, address)) => cmd.args(options).arg(address),
        None => cmd.arg(path),
    };
    let out = run_with_timeout(&mut cmd, Duration::from_secs(if stored.is_some() { 120 } else { 60 }))
        .with_context(|| format!("running ffprobe on {}", path.display()))?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr);
        let last = msg.lines().last().unwrap_or("unknown error");
        // Where the server reads such a file is nobody's to see.
        let last = if stored.is_some() { crate::live::addresses_as(last, "the file's address") } else { last.to_string() };
        return Err(anyhow!("ffprobe failed: {last}"));
    }
    let v: Value = serde_json::from_slice(&out.stdout).context("parsing ffprobe output")?;
    Ok(parse_probe(&v))
}

pub fn parse_probe(v: &Value) -> Probe {
    let mut p = Probe::default();
    let format = &v["format"];
    p.duration = num(&format["duration"]).unwrap_or(0.0);
    p.bitrate = num(&format["bit_rate"]).unwrap_or(0.0) as i64;
    p.created = tag(format, "creation_time")
        .or_else(|| tag(format, "com.apple.quicktime.creationdate"))
        .and_then(|s| crate::util::parse_datetime(&s));
    let empty = Vec::new();
    let streams = v["streams"].as_array().unwrap_or(&empty);
    let (mut a_ord, mut s_ord) = (0u32, 0u32);

    for s in streams {
        let index = num(&s["index"]).unwrap_or(0.0) as u32;
        let codec = text(&s["codec_name"]).unwrap_or_default();
        let disp = |k: &str| num(&s["disposition"][k]).unwrap_or(0.0) > 0.0;
        match s["codec_type"].as_str().unwrap_or("") {
            "video" => {
                if disp("attached_pic") || p.video.is_some() {
                    continue;
                }
                let (mut w, mut h) = (num(&s["width"]).unwrap_or(0.0), num(&s["height"]).unwrap_or(0.0));
                if w < 1.0 || h < 1.0 {
                    continue;
                }
                if let Some((sn, sd)) = text(&s["sample_aspect_ratio"]).and_then(|r| ratio(&r, ':')) {
                    w = (w * sn / sd).round();
                }
                let mut rotation = s["side_data_list"]
                    .as_array()
                    .and_then(|l| l.iter().find_map(|d| num(&d["rotation"])))
                    .or_else(|| tag(s, "rotate").and_then(|r| r.parse().ok()))
                    .unwrap_or(0.0) as i32;
                rotation = rotation.rem_euclid(360);
                if rotation == 90 || rotation == 270 {
                    std::mem::swap(&mut w, &mut h);
                }
                let fps = [&s["avg_frame_rate"], &s["r_frame_rate"]]
                    .iter()
                    .filter_map(|f| f.as_str().and_then(|r| ratio(r, '/')))
                    .map(|(n, d)| n / d)
                    .find(|f| (1.0..=240.0).contains(f))
                    .unwrap_or(25.0);
                let pix_fmt = text(&s["pix_fmt"]);
                let bit_depth = match pix_fmt.as_deref() {
                    Some(f) if f.contains("12") => 12,
                    Some(f) if f.contains("10") => 10,
                    _ => num(&s["bits_per_raw_sample"]).map(|b| b as u8).filter(|b| *b >= 8).unwrap_or(8),
                };
                let transfer = text(&s["color_transfer"]).unwrap_or_default();
                p.video = Some(VideoInfo {
                    index,
                    codec,
                    profile: text(&s["profile"]),
                    level: num(&s["level"]).map(|l| l as i64),
                    width: w as u32,
                    height: h as u32,
                    pix_fmt,
                    bit_depth,
                    fps,
                    hdr: transfer == "smpte2084" || transfer == "arib-std-b67",
                    interlaced: matches!(s["field_order"].as_str(), Some("tt" | "bb" | "tb" | "bt")),
                    rotation,
                    duration: num(&s["duration"]).or_else(|| tag(s, "DURATION").and_then(|d| hms(&d))),
                });
            }
            "audio" => {
                p.audio.push(AudioTrack {
                    index,
                    ord: a_ord,
                    codec,
                    profile: text(&s["profile"]),
                    channels: num(&s["channels"]).unwrap_or(2.0) as u32,
                    layout: text(&s["channel_layout"]),
                    language: tag(s, "language").filter(|l| l != "und"),
                    title: tag(s, "title"),
                    default: disp("default"),
                    bitrate: num(&s["bit_rate"]).map(|b| b as i64),
                });
                a_ord += 1;
            }
            "subtitle" => {
                p.subs.push(SubTrack {
                    index,
                    ord: s_ord,
                    text: TEXT_SUBS.contains(&codec.as_str()),
                    codec,
                    language: tag(s, "language").filter(|l| l != "und"),
                    title: tag(s, "title"),
                    default: disp("default"),
                    forced: disp("forced"),
                    sdh: disp("hearing_impaired"),
                });
                s_ord += 1;
            }
            _ => {}
        }
    }

    for c in v["chapters"].as_array().unwrap_or(&empty) {
        if let (Some(start), Some(end)) = (num(&c["start_time"]), num(&c["end_time"])) {
            p.chapters.push(Chapter { start, end, title: tag(c, "title") });
        }
    }

    let names = format["format_name"].as_str().unwrap_or("");
    let has = |n: &str| names.split(',').any(|x| x == n);
    p.container = if has("matroska") || has("webm") {
        let v_ok = p.video.as_ref().map(|v| matches!(v.codec.as_str(), "vp8" | "vp9" | "av1")).unwrap_or(true);
        let a_ok = p.audio.iter().all(|a| matches!(a.codec.as_str(), "opus" | "vorbis"));
        if v_ok && a_ok { "webm" } else { "mkv" }.to_string()
    } else if has("mp4") || has("mov") {
        "mp4".to_string()
    } else if has("mpegts") {
        "ts".to_string()
    } else if has("asf") {
        "wmv".to_string()
    } else {
        names.split(',').next().unwrap_or("").to_string()
    };
    p
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct PhotoInfo {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub taken_at: Option<i64>,
}

/// Dimensions and capture time for a still image. Never fails: unknown
/// formats simply yield empty fields.
pub fn photo_info(path: &Path) -> PhotoInfo {
    let mut info = PhotoInfo::default();
    if let Ok(reader) = image::ImageReader::open(path).and_then(|r| r.with_guessed_format()) {
        if let Ok((w, h)) = reader.into_dimensions() {
            info.width = Some(w);
            info.height = Some(h);
        }
    }
    if let Ok(file) = std::fs::File::open(path) {
        let mut reader = std::io::BufReader::new(file);
        if let Ok(exif) = exif::Reader::new().read_from_container(&mut reader) {
            let ascii = |t: exif::Tag| -> Option<String> {
                match &exif.get_field(t, exif::In::PRIMARY)?.value {
                    exif::Value::Ascii(v) if !v.is_empty() => Some(String::from_utf8_lossy(&v[0]).into_owned()),
                    _ => None,
                }
            };
            info.taken_at = ascii(exif::Tag::DateTimeOriginal)
                .or_else(|| ascii(exif::Tag::DateTimeDigitized))
                .or_else(|| ascii(exif::Tag::DateTime))
                .and_then(|s| crate::util::parse_datetime(&s));
            let orientation = exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY).and_then(|f| f.value.get_uint(0)).unwrap_or(1);
            if (5..=8).contains(&orientation) {
                std::mem::swap(&mut info.width, &mut info.height);
            }
        }
    }
    info
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ffprobe_json() {
        let v: Value = serde_json::from_str(
            r#"{
          "streams": [
            {"index":0,"codec_name":"hevc","profile":"Main 10","codec_type":"video","width":3840,"height":2160,
             "pix_fmt":"yuv420p10le","level":153,"color_transfer":"smpte2084","r_frame_rate":"24000/1001",
             "avg_frame_rate":"24000/1001","sample_aspect_ratio":"1:1","disposition":{"default":1,"attached_pic":0},
             "tags":{"DURATION":"01:30:05.500000000"}},
            {"index":1,"codec_name":"dts","profile":"DTS-HD MA","codec_type":"audio","channels":6,"channel_layout":"5.1(side)",
             "disposition":{"default":1},"tags":{"language":"eng","title":"Surround"}},
            {"index":2,"codec_name":"ac3","codec_type":"audio","channels":2,"disposition":{"default":0},"tags":{"LANGUAGE":"rus"}},
            {"index":3,"codec_name":"subrip","codec_type":"subtitle","disposition":{"default":0,"forced":1},"tags":{"language":"eng"}},
            {"index":4,"codec_name":"hdmv_pgs_subtitle","codec_type":"subtitle","disposition":{},"tags":{"language":"rus"}},
            {"index":5,"codec_name":"mjpeg","codec_type":"video","width":600,"height":900,"disposition":{"attached_pic":1}}
          ],
          "chapters": [{"id":0,"start_time":"0.000000","end_time":"300.500000","tags":{"title":"Opening"}}],
          "format": {"format_name":"matroska,webm","duration":"5405.504000","bit_rate":"45000000",
                     "tags":{"creation_time":"2024-05-17T14:03:22.000000Z"}}
        }"#,
        )
        .unwrap();
        let p = parse_probe(&v);
        assert_eq!(p.container, "mkv");
        assert!((p.duration - 5405.504).abs() < 1e-6);
        let video = p.video.unwrap();
        assert_eq!((video.codec.as_str(), video.width, video.height, video.bit_depth, video.hdr), ("hevc", 3840, 2160, 10, true));
        assert!((video.fps - 23.976).abs() < 0.001);
        assert_eq!(video.duration, Some(5405.5));
        assert_eq!(p.audio.len(), 2);
        assert_eq!((p.audio[1].ord, p.audio[1].language.as_deref(), p.audio[1].index), (1, Some("rus"), 2));
        assert_eq!(p.subs.len(), 2);
        assert!(p.subs[0].text && p.subs[0].forced);
        assert!(!p.subs[1].text);
        assert_eq!(p.chapters[0].title.as_deref(), Some("Opening"));
        assert_eq!(p.created, Some(1715954602));
    }

    #[test]
    fn rotation_swaps_display_size() {
        let v: Value = serde_json::from_str(
            r#"{"streams":[{"index":0,"codec_name":"h264","codec_type":"video","width":1920,"height":1080,"pix_fmt":"yuv420p",
                 "avg_frame_rate":"30/1","side_data_list":[{"side_data_type":"Display Matrix","rotation":-90}]},
                {"index":1,"codec_name":"aac","codec_type":"audio","channels":2}],
                "format":{"format_name":"mov,mp4,m4a,3gp,3g2,mj2","duration":"12.5"}}"#,
        )
        .unwrap();
        let p = parse_probe(&v);
        let video = p.video.unwrap();
        assert_eq!((video.width, video.height, video.rotation), (1080, 1920, 270));
        assert_eq!(p.container, "mp4");
    }
}
