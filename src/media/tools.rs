//! What the installed ffmpeg can do, probed once at start-up.

use super::decide::{CopyPlan, TranscodeSpec, COPY_LIST};
use super::{hls, keyframes};
use crate::scan::probe::run_with_timeout;
use serde::{Serialize, Serializer};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How much video a server converts: every picture with a hardware encoder; with the CPU alone, what it makes in
/// real time; nothing on a machine too small for that, where films play as they are or with their picture
/// repackaged. What the machine manages is timed once (`Tools::machine`); Settings may say otherwise
/// (`transcode.video`), and `Tools::converts` is what holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Converts {
    #[default]
    Any,
    /// Pictures up to this height.
    Upto(u32),
    Nothing,
}

impl Converts {
    /// The most a conversion may be of a picture this tall: none at all, or no more than the server makes in time.
    pub fn allows(self, height: u32) -> bool {
        match self {
            Converts::Any => true,
            Converts::Upto(most) => height <= most,
            Converts::Nothing => false,
        }
    }

    /// What holds with Settings' word on it: `off` converts nothing, `on` everything an encoder is there for, and
    /// `auto` (or anything else) what the machine manages.
    pub fn with_setting(self, setting: &str, encoder: bool) -> Converts {
        match setting {
            "off" => Converts::Nothing,
            "on" if encoder => Converts::Any,
            _ => self,
        }
    }
}

/// "any", "720p" or "none", as clients read it.
impl Serialize for Converts {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Converts::Any => s.serialize_str("any"),
            Converts::Upto(h) => s.serialize_str(&format!("{h}p")),
            Converts::Nothing => s.serialize_str("none"),
        }
    }
}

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
    /// Frames of 1280×720 a second the CPU converts with all its cores, where it was timed: on a machine with no
    /// hardware encoder that works.
    pub speed: Option<f64>,
    /// What this machine converts in time by itself.
    pub machine: Converts,
    /// What it converts as things stand: the machine's own, unless Settings say otherwise (`App::probed_tools`).
    pub converts: Converts,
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
    t.machine = if t.vaapi_device.is_some() {
        Converts::Any
    } else if t.libx264 {
        t.speed = scratch.parent().and_then(|kept| software_speed(ffmpeg, t.ffmpeg.as_deref().unwrap_or(""), &kept.join(SPEED_FILE)));
        converts_at(t.speed)
    } else {
        Converts::Nothing
    };
    t.converts = t.machine;
    // Last, because playback waits for everything above and this one is
    // optional and slow to start (a Python program).
    t.ytdlp = ytdlp_version(ytdlp);
    t
}

/// Where the CPU's speed is kept, in the cache folder: timed again for another ffmpeg, another CPU, another test.
const SPEED_FILE: &str = "encoder-speed.json";
/// What is timed: frames of 1280×720 at 30 a second, encoded as a conversion encodes them.
const SPEED_TEST: &str = "1280x720 testsrc2, 60 frames, libx264 veryfast crf 21 high";
const SPEED_FRAMES: f64 = 60.0;
/// A conversion runs at the film's own rate, 30 frames a second or less for nearly every film, and has to stay
/// ahead of the viewer while the server reads the film, decodes it and does its other work.
const REAL_TIME: f64 = 30.0 * 1.5;

/// The tallest picture a CPU of this speed converts in time, the work growing with the picture's area: anything
/// on a CPU that converts 2160p so, else 1440p, 1080p or 720p, and nothing at all on a small machine (or where the
/// test could not run in the time it was given).
pub fn converts_at(speed: Option<f64>) -> Converts {
    let Some(fps) = speed else { return Converts::Nothing };
    let fits = |height: f64| fps * (720.0 / height) * (720.0 / height) >= REAL_TIME;
    if fits(2160.0) {
        return Converts::Any;
    }
    [1440, 1080, 720].into_iter().find(|h| fits(*h as f64)).map_or(Converts::Nothing, Converts::Upto)
}

/// Frames of 1280×720 a second this CPU converts with all its cores, or `None` for one too slow to convert in time:
/// timed once for this machine and this ffmpeg, and kept in `kept`. What counts is the time the encoder spent on the
/// CPU, not how long it took, so that a scan running beside it at start-up does not make the machine look slower
/// than it is; and the test stops as soon as that time shows the CPU cannot keep up, which on a Raspberry Pi Zero is
/// after a second or two of the minute the whole test would take.
fn software_speed(ffmpeg: &Path, version: &str, kept: &Path) -> Option<f64> {
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let key = format!("{SPEED_TEST} | ffmpeg {version} | {} | {cores} cores", cpu_name());
    if let Some(known) =
        std::fs::read(kept).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()).filter(|v| v["key"] == key.as_str())
    {
        // A number, or null for a CPU too slow.
        return known["fps"].as_f64();
    }
    // More CPU than this for the frames, and they could not be converted as fast as a film plays.
    let budget = SPEED_FRAMES * encoder_cores(cores) / REAL_TIME;
    let fps = match time_encoder(ffmpeg, budget) {
        Timed::Took(cpu) => Some(SPEED_FRAMES / cpu.max(0.001) * encoder_cores(cores)),
        Timed::TooSlow => None,
        // Not kept: timed again at the next start.
        Timed::Failed => {
            tracing::warn!("timing this CPU's H.264 encoder failed, so no video is converted until the next start");
            return None;
        }
    };
    tracing::info!(
        "this CPU converts {} frames of 720p a second ({cores} cores){}",
        fps.map_or(format!("fewer than {REAL_TIME:.0}"), |f| format!("{f:.0}")),
        match converts_at(fps) {
            Converts::Nothing => ": too few to convert video in time, so films play as they are".to_string(),
            Converts::Upto(h) => format!(": enough to convert up to {h}p"),
            Converts::Any => ": enough to convert anything".to_string(),
        }
    );
    let kept_fps = fps.map(|f| (f * 10.0).round() / 10.0);
    let _ = std::fs::write(kept, serde_json::json!({ "key": key, "fps": kept_fps }).to_string());
    fps
}

/// How timing the encoder went: the seconds of CPU it took, stopped once it had spent more than a CPU that keeps up
/// would, or failed (ffmpeg broke off, or the machine was too busy to finish in two minutes).
enum Timed {
    Took(f64),
    TooSlow,
    Failed,
}

/// What all the cores give together, where one gives one: x264 spreads a picture's work over the cores with some
/// loss, and over more than eight hardly faster.
fn encoder_cores(cores: usize) -> f64 {
    if cores <= 1 {
        1.0
    } else {
        cores.min(8) as f64 * 0.75
    }
}

/// The CPU, by name: Linux says it differently on Intel, AMD and ARM machines.
fn cpu_name() -> String {
    let info = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let mut names: Vec<&str> = info
        .lines()
        .filter_map(|l| l.split_once(':'))
        .filter(|(k, _)| matches!(k.trim(), "model name" | "Model" | "Hardware" | "CPU part" | "cpu model"))
        .map(|(_, v)| v.trim())
        .collect();
    names.sort_unstable();
    names.dedup();
    names.join(", ")
}

/// Seconds of CPU the encoder spends on the test, stopped once it has spent more than `budget`.
fn time_encoder(ffmpeg: &Path, budget: f64) -> Timed {
    let frames = (SPEED_FRAMES as u32).to_string();
    let spawned = Command::new(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=30"])
        .args(["-frames:v", &frames, "-vf", "format=yuv420p", "-c:v", "libx264", "-preset", "veryfast", "-crf", "21"])
        .args(["-profile:v", "high", "-f", "null", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let Ok(child) = spawned else { return Timed::Failed };
    let pid = child.id() as libc::pid_t;
    let done = Arc::new(AtomicBool::new(false));
    let slow = Arc::new(AtomicBool::new(false));
    let (flag, too_slow) = (done.clone(), slow.clone());
    std::thread::spawn(move || {
        let started = Instant::now();
        while !flag.load(Ordering::SeqCst) {
            let over = cpu_of(pid).is_some_and(|cpu| cpu > budget);
            if over || started.elapsed() > Duration::from_secs(120) {
                too_slow.store(over, Ordering::SeqCst);
                // SAFETY: signalling our own child process, which has not been waited for yet.
                unsafe { libc::kill(pid, libc::SIGKILL) };
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    let mut status = 0;
    // SAFETY: an all-zero rusage is a valid value for wait4 to fill in.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: waiting for our own child, with pointers to the two locals above.
    let waited = unsafe { libc::wait4(pid, &mut status, 0, &mut usage) };
    done.store(true, Ordering::SeqCst);
    // Reaped above: dropping the handle closes it and waits for nothing.
    drop(child);
    if slow.load(Ordering::SeqCst) {
        return Timed::TooSlow;
    }
    if waited != pid || !libc::WIFEXITED(status) || libc::WEXITSTATUS(status) != 0 {
        return Timed::Failed;
    }
    let seconds = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
    Timed::Took(seconds(usage.ru_utime) + seconds(usage.ru_stime))
}

/// Seconds of CPU a process has used so far, all its threads together, as Linux counts them.
fn cpu_of(pid: libc::pid_t) -> Option<f64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // After the program's name, in parentheses that may hold anything: utime and stime, the 12th and 13th fields.
    let fields: Vec<&str> = stat.get(stat.rfind(')')? + 1..)?.split_whitespace().collect();
    let ticks = fields.get(11)?.parse::<f64>().ok()? + fields.get(12)?.parse::<f64>().ok()?;
    // SAFETY: no arguments, no failure mode beyond -1, which is caught below.
    let per_second = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f64;
    (per_second > 0.0).then(|| ticks / per_second)
}

#[cfg(test)]
mod speed_tests {
    use super::*;

    #[test]
    fn what_a_cpu_converts_follows_from_how_fast_it_is() {
        // A Raspberry Pi Zero 2 W makes a handful of frames of 720p a second; a modest desktop makes hundreds.
        assert_eq!(converts_at(None), Converts::Nothing);
        assert_eq!(converts_at(Some(9.0)), Converts::Nothing);
        assert_eq!(converts_at(Some(60.0)), Converts::Upto(720));
        assert_eq!(converts_at(Some(157.0)), Converts::Upto(1080));
        assert_eq!(converts_at(Some(250.0)), Converts::Upto(1440));
        assert_eq!(converts_at(Some(500.0)), Converts::Any);
        assert_eq!(Converts::Upto(720).with_setting("off", true), Converts::Nothing);
        assert_eq!(Converts::Nothing.with_setting("on", true), Converts::Any);
        assert_eq!(Converts::Nothing.with_setting("on", false), Converts::Nothing);
        assert_eq!(Converts::Upto(720).with_setting("auto", true), Converts::Upto(720));
        assert_eq!(serde_json::to_value(Converts::Upto(720)).unwrap(), "720p");
        assert_eq!(encoder_cores(4), 3.0);
    }

    #[test]
    fn the_encoder_test_stops_once_it_has_spent_more_than_a_cpu_that_keeps_up_would() {
        let ffmpeg = Path::new("ffmpeg");
        let has_x264 = Command::new(ffmpeg)
            .args(["-hide_banner", "-encoders"])
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("libx264"));
        if !has_x264 {
            return;
        }
        assert!(matches!(time_encoder(ffmpeg, 0.02), Timed::TooSlow));
        assert!(matches!(time_encoder(ffmpeg, 1000.0), Timed::Took(cpu) if cpu > 0.0));
    }

    #[test]
    fn a_process_s_cpu_time_is_read_from_proc() {
        let mine = cpu_of(std::process::id() as libc::pid_t).expect("this process's own stat");
        assert!(mine >= 0.0);
        assert_eq!(cpu_of(-1), None);
    }
}
