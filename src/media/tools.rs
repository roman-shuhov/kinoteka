//! What the installed ffmpeg can do, probed once at start-up.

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

pub fn detect(ffmpeg: &Path, ffprobe: &Path, ytdlp: &Path) -> Tools {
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
