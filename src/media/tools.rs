//! What the installed ffmpeg can do, probed once at start-up.

use super::decide::{CopyPlan, TranscodeSpec, COPY_LIST};
use super::{hls, keyframes};
use crate::scan::probe::run_with_timeout;
use serde::Serialize;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Tools {
    pub ffmpeg: Option<String>,
    pub ffprobe: bool,
    pub libx264: bool,
    pub h264_vaapi: bool,
    /// zscale + tonemap are both present, so HDR can be mapped to SDR.
    pub tonemap: bool,
    /// Render node that passed a real test encode, e.g. `/dev/dri/renderD128`.
    pub vaapi_device: Option<String>,
    /// A picture can be passed on untouched: this ffmpeg cut a small film at its keyframes as the server plans
    /// it, and the same from two different starts.
    pub remux: bool,
    /// Version of yt-dlp, when it is installed. Only needed to pull trailers and theme music.
    pub ytdlp: Option<String>,
}

fn stdout_of(cmd: &mut Command, secs: u64) -> Option<String> {
    let out = run_with_timeout(cmd, Duration::from_secs(secs)).ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn has_word(listing: &str, word: &str) -> bool {
    listing.lines().any(|l| l.split_whitespace().nth(1) == Some(word))
}

/// Asked again whenever the pull dialog opens, so installing it needs no restart.
pub fn ytdlp_version(ytdlp: &Path) -> Option<String> {
    stdout_of(Command::new(ytdlp).arg("--version"), 20).map(|s| s.trim().to_string()).filter(|s| !s.is_empty() && s.len() < 40)
}

/// A small film for trying out how this ffmpeg cuts a copied picture: three seconds of H.264 with B-frames and a
/// keyframe every second, in Matroska. Made with
/// `ffmpeg -f lavfi -t 3 -i testsrc=size=32x32:rate=10 -c:v libx264 -preset veryfast -bf 2 -g 10 -keyint_min 10
/// -sc_threshold 0 -pix_fmt yuv420p -bitexact -fflags +bitexact -an -f matroska probe.mkv`.
const SMALL_FILM: &[u8] = include_bytes!("probe.mkv");

/// Whether this ffmpeg passes a picture on the way the server counts on. The small film is cut twice, with the
/// very commands a film is played with: once from its top and once from its middle. Both runs have to make the
/// segments that were planned, say so in their lists, and make the last segment the same, byte for byte. Only a
/// real run proves it: the options this rests on have changed their meaning from one ffmpeg to the next before.
fn copies_as_planned(ffmpeg: &Path, scratch: &Path) -> bool {
    let dir = scratch.join(format!("try-{}", std::process::id()));
    let tried = (|| -> Option<bool> {
        let film = dir.join("film.mkv");
        for run in ["a", "b"] {
            std::fs::create_dir_all(dir.join(run)).ok()?;
        }
        std::fs::write(&film, SMALL_FILM).ok()?;
        let found = keyframes::read(&film, 0).ok()?;
        if found.times != [0, 1_000_000, 2_000_000] || found.clean != Some(true) {
            return Some(false);
        }
        let plan = CopyPlan { cuts: found.times, end: 3_000_000, ..Default::default() };
        let spec = TranscodeSpec {
            path: film,
            seg_count: 3,
            seg_dur: 1.0,
            duration: 3.0,
            fps_num: 10,
            fps_den: 1,
            copy: Some(plan),
            ..Default::default()
        };
        for (run, from) in [("a", 0), ("b", 1)] {
            let args = spec.ffmpeg_args(from, &dir.join(run), false);
            let done = run_with_timeout(Command::new(ffmpeg).args(&args), Duration::from_secs(20)).ok()?;
            if !done.status.success() {
                return Some(false);
            }
        }
        let made = |run: &str| -> Vec<u32> { (0..5).filter(|n| dir.join(run).join(format!("seg-{n}.ts")).is_file()).collect() };
        // "seg-1.ts,1.000000,2.000000": where each segment began and ended, counted from the start of the run.
        let noted = |run: &str| -> Option<Vec<(u32, f64)>> {
            std::fs::read_to_string(dir.join(run).join(COPY_LIST))
                .ok()?
                .lines()
                .map(|l| hls::listed(l).map(|(n, start, _)| (n, start)))
                .collect()
        };
        let (from_top, from_middle) = (std::fs::read(dir.join("a/seg-2.ts")).ok()?, std::fs::read(dir.join("b/seg-2.ts")).ok()?);
        Some(
            made("a") == [0, 1, 2]
                && made("b") == [1, 2]
                && noted("a")? == [(0, 0.0), (1, 1.0), (2, 2.0)]
                && noted("b")? == [(1, 0.0), (2, 1.0)]
                && !from_top.is_empty()
                && from_top == from_middle,
        )
    })();
    let _ = std::fs::remove_dir_all(&dir);
    tried.unwrap_or(false)
}

/// `scratch` is a folder the server may write to, for trying things out.
pub fn detect(ffmpeg: &Path, ffprobe: &Path, ytdlp: &Path, scratch: &Path) -> Tools {
    let ffmpeg_version = stdout_of(Command::new(ffmpeg).arg("-version"), 10)
        .and_then(|s| s.lines().next().map(|l| l.trim_start_matches("ffmpeg version ").split(' ').next().unwrap_or("").to_string()));
    let mut t = Tools { ffmpeg: ffmpeg_version, ..Default::default() };
    t.ffprobe = stdout_of(Command::new(ffprobe).arg("-version"), 10).is_some();
    if t.ffmpeg.is_none() {
        t.ytdlp = ytdlp_version(ytdlp);
        return t;
    }
    if let Some(enc) = stdout_of(Command::new(ffmpeg).args(["-hide_banner", "-encoders"]), 10) {
        t.libx264 = has_word(&enc, "libx264");
        t.h264_vaapi = has_word(&enc, "h264_vaapi");
    }
    if let Some(f) = stdout_of(Command::new(ffmpeg).args(["-hide_banner", "-filters"]), 10) {
        t.tonemap = has_word(&f, "zscale") && has_word(&f, "tonemap");
    }
    t.remux = copies_as_planned(ffmpeg, scratch);
    if t.h264_vaapi {
        // Having the encoder compiled in says nothing about the hardware:
        // only a real encode proves the device works.
        let mut nodes: Vec<String> = std::fs::read_dir("/dev/dri")
            .map(|rd| rd.flatten().map(|e| e.path().to_string_lossy().into_owned()).filter(|p| p.contains("renderD")).collect())
            .unwrap_or_default();
        nodes.sort();
        for dev in nodes {
            let ok = run_with_timeout(
                Command::new(ffmpeg).args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-nostdin",
                    "-vaapi_device",
                    &dev,
                    "-f",
                    "lavfi",
                    "-i",
                    "color=c=black:s=640x360:r=25",
                    "-frames:v",
                    "10",
                    "-vf",
                    "format=nv12,hwupload",
                    "-c:v",
                    "h264_vaapi",
                    "-f",
                    "null",
                    "-",
                ]),
                Duration::from_secs(15),
            )
            .map(|o| o.status.success())
            .unwrap_or(false);
            if ok {
                t.vaapi_device = Some(dev);
                break;
            }
        }
    }
    // Last, because playback waits for everything above and this one is
    // optional and slow to start (a Python program).
    t.ytdlp = ytdlp_version(ytdlp);
    t
}
