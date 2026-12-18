//! On-demand HLS transcoding sessions.
//!
//! The playlist a client receives lists every segment of the whole file up
//! front, so any player can seek anywhere. Segments are produced lazily: one
//! ffmpeg process per session walks forward from wherever the client is, is
//! paused when it gets far ahead, and is restarted at the right segment when
//! the client jumps. Every segment is exactly one GOP, which makes the plan
//! independent of where a run started.
//!
//! A session can also pass the film's picture on untouched, when only its container or its sound is in the way
//! (see `decide`). The segments then start at the film's own keyframes, which were read from the file's index.
//! That index is only a claim, so two things are checked before a copied segment leaves the server: that ffmpeg
//! cut the film where the plan says, and that the segment starts with a picture a decoder can begin with, having
//! seen nothing before it. A film that fails either is converted from then on.

use super::decide::{TranscodeSpec, COPY_LIST};
use super::keyframes::Index;
use crate::error::{AppError, Result};
use crate::scan::probe::Probe;
use crate::util::{now, random_hex};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::process::Child;

/// A request this many segments past the encoder's position waits for it.
const WAIT_AHEAD: u32 = 3;

/// How far a run may get ahead of its viewer, and how much stays behind them, counted in segments.
struct Pace {
    /// Pause the run when it is this far ahead of the client…
    ahead_max: i64,
    /// …and wake it again when the lead shrinks to this.
    ahead_min: i64,
    /// Segments kept behind the playhead for short rewinds.
    keep_behind: u32,
}

const ENCODING: Pace = Pace { ahead_max: 24, ahead_min: 12, keep_behind: 150 };
/// A picture that is only copied is ready many times faster than it plays and costs next to nothing to make
/// again, so little is made ahead and little is kept: what nobody watches is not read from the disk or written.
const COPYING: Pace = Pace { ahead_max: 6, ahead_min: 3, keep_behind: 20 };
/// How often the sessions are looked after. Often enough to stop a copying run a few segments ahead.
const TICK: Duration = Duration::from_millis(250);
/// Stop the encoder after this long without any request.
const IDLE_STOP: i64 = 120;
/// Delete produced segments after this long without any request.
const IDLE_WIPE: i64 = 30 * 60;
/// Forget the session entirely.
const IDLE_FORGET: i64 = 24 * 3600;

struct Run {
    child: Option<Child>,
    /// First segment this run produces.
    start: u32,
    /// Lowest segment still on disk.
    floor: u32,
    /// Highest segment file that exists (still being written while running).
    head: Option<u32>,
    paused: bool,
    /// The process reached the end of the file.
    finished: bool,
    used_hw: bool,
    failures: u32,
    error: Option<String>,
    stderr: Arc<Mutex<String>>,
    /// Segments of a copying run already held against the plan.
    checked: usize,
}

/// What is remembered about films from one session to the next, until the server stops.
#[derive(Default)]
struct Memory {
    /// Where films have their keyframes.
    index: Index,
    /// Films whose picture could not be passed on untouched after all: they are converted.
    unfit: Mutex<HashSet<i64>>,
}

pub struct Session {
    pub id: String,
    pub item_id: i64,
    pub file_id: i64,
    pub spec: TranscodeSpec,
    dir: PathBuf,
    run: tokio::sync::Mutex<Run>,
    last_access: AtomicI64,
    last_seg: AtomicU32,
    /// Every segment below this one is complete, as of the last look.
    ready: AtomicU32,
    /// How many segments have been made so far, over every run, and what they weighed together.
    made: AtomicU32,
    made_bytes: AtomicU64,
    hw_disabled: AtomicBool,
    /// Why nothing more of a copied picture is handed out, once something of it was found not to be as planned.
    given_up: OnceLock<&'static str>,
    memory: Arc<Memory>,
}

#[derive(Serialize)]
pub struct SessionInfo {
    pub id: String,
    pub item_id: i64,
    pub file_id: i64,
    pub height: u32,
    /// The picture is passed on untouched, not converted.
    pub copy: bool,
    pub running: bool,
    pub paused: bool,
    pub hardware: bool,
    pub position: f64,
    pub idle_seconds: i64,
}

pub struct HlsManager {
    root: PathBuf,
    ffmpeg: PathBuf,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    memory: Arc<Memory>,
    /// Told when a session begins: with none, nothing looks after them, and an idle server sleeps.
    begun: Arc<tokio::sync::Notify>,
}

/// One line of the list ffmpeg keeps of the segments a copying run has finished: which segment, and where it
/// began and ended, in seconds from the start of the run.
pub(crate) fn listed(line: &str) -> Option<(u32, f64, f64)> {
    let mut parts = line.trim_end().rsplitn(3, ',');
    let (end, start, name) = (parts.next()?, parts.next()?, parts.next()?);
    let n = name.rsplit('/').next()?.strip_prefix("seg-")?.strip_suffix(".ts")?.parse().ok()?;
    Some((n, start.parse().ok()?, end.parse().ok()?))
}

/// Whether a finished segment is where the plan has it. `start` and `end` are what ffmpeg measured, `planned` the
/// same two from the plan (no end for the film's last segment), `first` whether it is the first segment of its
/// run, whose start ffmpeg does not measure. A segment that ends late was cut at a later keyframe than the one
/// the film's index named; `slack` allows for a last frame that is shown a little longer than its neighbours.
fn as_planned(start: f64, end: f64, planned: (f64, Option<f64>), first: bool, slack: f64) -> bool {
    (first || (start - planned.0).abs() <= 0.002) && planned.1.is_none_or(|planned_end| end <= planned_end + slack)
}

/// Whether an MPEG-TS segment starts with a picture a decoder can begin with, having seen nothing before it: one
/// that starts anew (IDR), with its parameter sets in front of it. A film may mark other pictures as keyframes,
/// whose neighbours lean on frames before them; a browser that jumps to such a segment stops with an error. Only
/// the first picture is looked at, and only its first few kilobytes; where that does not tell, the answer is yes.
fn starts_anew(segment: &[u8]) -> bool {
    let mut picture: Vec<u8> = Vec::new();
    let mut pid = None;
    for packet in segment.as_chunks::<188>().0 {
        if packet[0] != 0x47 {
            return true;
        }
        let (this, starts, field) = (((packet[1] as u16 & 0x1F) << 8) | packet[2] as u16, packet[1] & 0x40 != 0, (packet[3] >> 4) & 3);
        let payload = match field {
            1 => &packet[4..],
            3 => packet.get(5 + packet[4] as usize..).unwrap_or(&[]),
            _ => continue,
        };
        match pid {
            // A packet that starts a stream of pictures (stream ids 0xE0 to 0xEF).
            None if starts && payload.len() > 9 && payload[..3] == [0, 0, 1] && payload[3] & 0xF0 == 0xE0 => {
                pid = Some(this);
                picture.extend_from_slice(payload.get(9 + payload[8] as usize..).unwrap_or(&[]));
            }
            Some(p) if p == this && starts => break,
            Some(p) if p == this => picture.extend_from_slice(payload),
            _ => {}
        }
        if picture.len() >= 4096 {
            break;
        }
    }
    let mut parameters = false;
    for at in 0..picture.len().saturating_sub(3) {
        if picture[at..at + 3] == [0, 0, 1] {
            match picture[at + 3] & 0x1F {
                7 => parameters = true,
                // The picture itself: one that starts anew, or a slice of any other.
                5 => return parameters,
                1 | 2 => return false,
                _ => {}
            }
        }
    }
    true
}

/// How many segments the first reckoning of a conversion's size counts for, against those made since.
const DOUBT: f64 = 8.0;

/// What a whole conversion of `count` segments comes to, in bytes. Before any is made, the most its rate allows
/// (`most`); a film that is easy to encode weighs less, so each segment made (`made` of them, `bytes` together)
/// draws the reckoning toward what they have weighed.
fn reckon(most: u64, count: u32, made: u32, bytes: u64) -> u64 {
    let count = count.max(1) as f64;
    let each = (bytes as f64 + DOUBT * most as f64 / count) / (made as f64 + DOUBT);
    (each * count).round() as u64
}

/// Halts the encoder where it is (`on`), or lets it go on: a child of ours that has not been waited for.
fn pause(child: &Child, on: bool) {
    if let Some(pid) = child.id() {
        if on {
            crate::os::pause(pid);
        } else {
            crate::os::resume(pid);
        }
    }
}

impl Session {
    fn seg_path(&self, n: u32) -> PathBuf {
        self.dir.join(format!("seg-{n}.ts"))
    }

    /// Writes down how far the conversion has got, for whoever asks without waiting for the encoder.
    fn note_ready(&self, run: &Run) {
        let ready = match run.head {
            Some(h) if run.finished => h + 1,
            Some(h) => h,
            None => run.start,
        };
        self.ready.store(ready, Ordering::Relaxed);
    }

    /// The seconds of film asked for so far, and the seconds converted: the second runs ahead of the first while
    /// the encoder keeps up.
    pub fn lead(&self) -> (f64, f64) {
        // Where that many segments end: all of one length in a conversion, the film's own in a copy.
        let at = |segments: u32| self.spec.segment_start(segments.min(self.spec.seg_count)).min(self.spec.duration);
        (at(self.last_seg.load(Ordering::Relaxed) + 1), at(self.ready.load(Ordering::Relaxed)))
    }

    /// A segment is whole: what it weighs goes into what the whole conversion is reckoned to come to.
    fn weigh(&self, n: u32) {
        if let Ok(meta) = std::fs::metadata(self.seg_path(n)) {
            self.made.fetch_add(1, Ordering::Relaxed);
            self.made_bytes.fetch_add(meta.len(), Ordering::Relaxed);
        }
    }

    /// What the whole conversion is reckoned to come to, in bytes: see `reckon`.
    pub fn whole(&self) -> u64 {
        reckon(self.spec.most_bytes(), self.spec.seg_count, self.made.load(Ordering::Relaxed), self.made_bytes.load(Ordering::Relaxed))
    }

    fn pace(&self) -> &'static Pace {
        if self.spec.copy.is_some() {
            &COPYING
        } else {
            &ENCODING
        }
    }

    /// Holds what a copying run has finished against the plan. ffmpeg writes down where each segment began and
    /// ended; one that is not where the plan has it means the film's index named something that is no keyframe,
    /// and nothing after it is where the playlist says. Such a film is not passed on untouched again.
    fn check(&self, run: &mut Run) {
        let Some(plan) = &self.spec.copy else { return };
        if self.given_up.get().is_some() {
            return;
        }
        let Ok(list) = std::fs::read_to_string(self.dir.join(COPY_LIST)) else { return };
        let from = plan.cuts[(run.start as usize).min(plan.cuts.len() - 1)];
        let frame = self.spec.fps_den.max(1) as f64 / self.spec.fps_num.max(1) as f64;
        // A line without its end is still being written: it is read at the next look.
        for line in list.split_inclusive('\n').skip(run.checked).filter(|l| l.ends_with('\n')) {
            run.checked += 1;
            let Some((n, start, end)) = listed(line) else { continue };
            let at = |n: usize| plan.cuts.get(n).map(|cut| (cut - from) as f64 / 1e6);
            let Some(planned_start) = at(n as usize) else { continue };
            if !as_planned(start, end, (planned_start, at(n as usize + 1)), n == run.start, (frame * 1.5).max(0.01)) {
                tracing::warn!(
                    "{}: segment {n} runs from {start:.3} to {end:.3} and was planned from {planned_start:.3} to {:.3}: \
                     the file's index does not say where its keyframes are; the film is converted from now on",
                    self.spec.path.display(),
                    at(n as usize + 1).unwrap_or(end)
                );
                self.give_up(run, "the film's own index of keyframes is wrong");
                return;
            }
        }
    }

    /// Ends the passing on of this film's picture, in this session and in those to come: the film is converted
    /// from now on. What the session has made is not handed out any more; its player is told, and asks again.
    fn give_up(&self, run: &mut Run, why: &'static str) {
        self.memory.unfit.lock().unwrap().insert(self.file_id);
        let _ = self.given_up.set(why);
        if let Some(child) = run.child.as_mut() {
            // Reaped at the next look.
            crate::os::stop(child);
        }
    }

    /// Reaps the process if it exited and advances `head` over new files.
    fn refresh(&self, run: &mut Run) {
        let mut next = run.head.map(|h| h + 1).unwrap_or(run.start);
        while self.seg_path(next).exists() {
            // The one before it is whole now that the encoder has moved on.
            if let Some(whole) = run.head {
                self.weigh(whole);
            }
            run.head = Some(next);
            run.failures = 0;
            next += 1;
        }
        self.note_ready(run);
        self.check(run);
        let Some(child) = run.child.as_mut() else { return };
        if let Ok(Some(status)) = child.try_wait() {
            run.child = None;
            run.paused = false;
            if status.success() {
                run.finished = true;
                if let Some(last) = run.head {
                    self.weigh(last);
                }
            } else {
                run.failures += 1;
                let log = self.spec.told_safely(run.stderr.lock().unwrap().trim());
                if run.used_hw && run.head.is_none() {
                    // Hardware encoding did not even start: use software from now on.
                    tracing::warn!("hardware transcode failed, falling back to software: {log}");
                    self.hw_disabled.store(true, Ordering::Relaxed);
                }
                run.error = Some(if log.is_empty() { format!("ffmpeg exited with {status}") } else { log });
                if self.spec.copy.is_some() && run.failures >= 2 && self.given_up.get().is_none() {
                    // Whatever it is about this film that ffmpeg cannot copy, converting it does not depend on it.
                    tracing::warn!("{}: its picture could not be passed on; the film is converted from now on", self.spec.path.display());
                    self.memory.unfit.lock().unwrap().insert(self.file_id);
                }
            }
            self.note_ready(run);
        }
    }

    /// Segments below `head` are complete; `head` itself is complete only
    /// once the process has finished.
    fn ready(&self, run: &Run, n: u32) -> bool {
        match run.head {
            Some(h) => n >= run.floor && (n < h || (n == h && run.finished)),
            None => false,
        }
    }

    async fn stop(&self, run: &mut Run) {
        if let Some(mut child) = run.child.take() {
            crate::os::stop(&mut child);
            let _ = child.wait().await;
        }
        run.paused = false;
    }

    async fn wipe(&self) {
        crate::os::remove_folder(&self.dir).await;
    }

    async fn restart(&self, run: &mut Run, mgr: &HlsManager, n: u32) -> Result<()> {
        self.stop(run).await;
        self.wipe().await;
        tokio::fs::create_dir_all(&self.dir).await?;
        let use_hw = self.spec.vaapi.is_some() && !self.hw_disabled.load(Ordering::Relaxed);
        let args = self.spec.ffmpeg_args(n, &self.dir, use_hw);
        tracing::debug!("ffmpeg {}", self.spec.told_safely(&args.join(" ")));
        let mut cmd = tokio::process::Command::new(&mgr.ffmpeg);
        cmd.args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).kill_on_drop(true);
        #[cfg(target_os = "linux")]
        // SAFETY: prctl is async-signal-safe; it makes the kernel stop the
        // encoder if the server dies without cleaning up.
        unsafe {
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                Ok(())
            });
        }
        let mut child = crate::os::start(&mut cmd).map_err(|e| AppError::unavailable(format!("cannot start ffmpeg: {e}")))?;
        let log = Arc::new(Mutex::new(String::new()));
        if let Some(mut stderr) = child.stderr.take() {
            let log = log.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                while let Ok(n) = stderr.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    let mut l = log.lock().unwrap();
                    l.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if l.len() > 6000 {
                        let cut = l.len() - 4000;
                        let cut = (cut..l.len()).find(|i| l.is_char_boundary(*i)).unwrap_or(0);
                        *l = l[cut..].to_string();
                    }
                }
            });
        }
        let failures = run.failures;
        *run = Run {
            child: Some(child),
            start: n,
            floor: n,
            head: None,
            paused: false,
            finished: false,
            used_hw: use_hw,
            failures,
            error: None,
            stderr: log,
            checked: 0,
        };
        self.note_ready(run);
        Ok(())
    }

    /// Whether a finished segment of a copied picture can be handed out: it has to start with a picture a decoder
    /// can begin with, since any segment may be the first a player asks for. The keyframes looked at when the
    /// film was planned were all of that kind; this is one that is not, and the film is converted from now on.
    async fn fit_to_send(&self, run: &mut Run, n: u32) -> bool {
        if self.spec.copy.is_none() {
            return true;
        }
        let Ok(mut file) = tokio::fs::File::open(self.seg_path(n)).await else { return true };
        let mut first = vec![0u8; 256 * 188];
        let mut filled = 0;
        while filled < first.len() {
            match file.read(&mut first[filled..]).await {
                Ok(0) | Err(_) => break,
                Ok(n) => filled += n,
            }
        }
        if starts_anew(&first[..filled]) {
            return true;
        }
        tracing::warn!(
            "{}: segment {n} starts at a keyframe a decoder cannot begin with (the film has open GOPs); it is converted from now on",
            self.spec.path.display()
        );
        self.give_up(run, "not all of the film's keyframes can be started at");
        false
    }

    /// Returns the path of segment `n`, starting or redirecting the encoder
    /// as needed and waiting until the segment is complete.
    pub async fn segment(&self, mgr: &HlsManager, n: u32) -> Result<PathBuf> {
        if n >= self.spec.seg_count {
            return Err(AppError::not_found("segment out of range"));
        }
        self.last_access.store(now(), Ordering::Relaxed);
        self.last_seg.store(n, Ordering::Relaxed);
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            {
                let mut run = self.run.lock().await;
                self.refresh(&mut run);
                if self.given_up.get().is_none() && self.ready(&run, n) && self.fit_to_send(&mut run, n).await {
                    return Ok(self.seg_path(n));
                }
                if let Some(why) = self.given_up.get() {
                    return Err(AppError::unavailable(format!("the film's picture cannot be passed on as it is: {why}")));
                }
                if run.finished && n >= run.start && run.head.is_none_or(|h| n > h) {
                    // The video ended a little earlier than the container said.
                    return Err(AppError::not_found("past the end of the video"));
                }
                if run.error.is_some() && run.failures >= 2 {
                    return Err(AppError::unavailable(format!(
                        "transcoding failed: {}",
                        run.error.clone().unwrap_or_default().lines().last().unwrap_or("")
                    )));
                }
                // The encoder will get there by itself only if `n` is just ahead of it.
                let position = run.head.unwrap_or(run.start);
                let reachable = run.child.is_some() && n >= position && n <= position + WAIT_AHEAD;
                if !reachable {
                    self.restart(&mut run, mgr, n).await?;
                } else if run.paused {
                    if let Some(child) = &run.child {
                        pause(child, false);
                    }
                    run.paused = false;
                }
            }
            if Instant::now() > deadline {
                return Err(AppError::unavailable("the transcoder is not keeping up"));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Housekeeping, called a few times a second. Returns false when the
    /// session should be forgotten.
    async fn tick(&self) -> bool {
        let idle = now() - self.last_access.load(Ordering::Relaxed);
        let Ok(mut run) = self.run.try_lock() else { return true };
        self.refresh(&mut run);
        let last = self.last_seg.load(Ordering::Relaxed);
        let pace = self.pace();
        if run.child.is_some() {
            if idle > IDLE_STOP {
                self.stop(&mut run).await;
            } else if let Some(head) = run.head {
                let ahead = head as i64 - last as i64;
                if !run.paused && ahead > pace.ahead_max {
                    pause(run.child.as_ref().unwrap(), true);
                    run.paused = true;
                } else if run.paused && ahead < pace.ahead_min {
                    pause(run.child.as_ref().unwrap(), false);
                    run.paused = false;
                }
            }
        }
        // Drop segments far behind the playhead.
        let keep_from = last.saturating_sub(pace.keep_behind);
        while run.floor < keep_from && run.head.is_some_and(|h| run.floor < h) {
            let _ = tokio::fs::remove_file(self.seg_path(run.floor)).await;
            run.floor += 1;
        }
        if idle > IDLE_WIPE && run.head.is_some() {
            self.stop(&mut run).await;
            self.wipe().await;
            run.head = None;
            run.finished = false;
            self.note_ready(&run);
        }
        idle <= IDLE_FORGET
    }

    async fn close(&self) {
        let mut run = self.run.lock().await;
        self.stop(&mut run).await;
        self.wipe().await;
    }
}

impl HlsManager {
    pub fn new(root: PathBuf, ffmpeg: PathBuf) -> Arc<HlsManager> {
        // Whatever a previous process left behind is useless now.
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::create_dir_all(&root);
        let begun = Arc::new(tokio::sync::Notify::new());
        let mgr = Arc::new(HlsManager { root, ffmpeg, sessions: Mutex::new(HashMap::new()), memory: Arc::default(), begun: begun.clone() });
        let weak = Arc::downgrade(&mgr);
        tokio::spawn(async move {
            loop {
                let idle = match weak.upgrade() {
                    Some(mgr) => mgr.sessions.lock().unwrap().is_empty(),
                    None => break,
                };
                if idle {
                    // Nothing to look after until a session begins. A minute at most, to notice a manager that is gone.
                    let _ = tokio::time::timeout(Duration::from_secs(60), begun.notified()).await;
                    continue;
                }
                tokio::time::sleep(TICK).await;
                let Some(mgr) = weak.upgrade() else { break };
                let sessions: Vec<Arc<Session>> = mgr.sessions.lock().unwrap().values().cloned().collect();
                for s in sessions {
                    if !s.tick().await {
                        mgr.sessions.lock().unwrap().remove(&s.id);
                        s.close().await;
                    }
                }
            }
        });
        mgr
    }

    /// Registers a session and starts encoding at `start` seconds right away,
    /// so the first segment is on its way before the player asks for it.
    pub async fn create(self: &Arc<Self>, item_id: i64, file_id: i64, spec: TranscodeSpec, start: f64) -> Arc<Session> {
        let id = random_hex(12);
        let first = spec.segment_at(start);
        let session = Arc::new(Session {
            dir: self.root.join(&id),
            id: id.clone(),
            item_id,
            file_id,
            spec,
            run: tokio::sync::Mutex::new(Run {
                child: None,
                start: first,
                floor: first,
                head: None,
                paused: false,
                finished: false,
                used_hw: false,
                failures: 0,
                error: None,
                stderr: Arc::new(Mutex::new(String::new())),
                checked: 0,
            }),
            last_access: AtomicI64::new(now()),
            last_seg: AtomicU32::new(first),
            ready: AtomicU32::new(first),
            made: AtomicU32::new(0),
            made_bytes: AtomicU64::new(0),
            hw_disabled: AtomicBool::new(false),
            given_up: OnceLock::new(),
            memory: self.memory.clone(),
        });
        self.sessions.lock().unwrap().insert(id, session.clone());
        self.begun.notify_one();
        {
            let mut run = session.run.lock().await;
            if let Err(e) = session.restart(&mut run, self, first).await {
                tracing::warn!("could not pre-start transcoder: {e:?}");
            }
        }
        session
    }

    /// Turns a plan into one that passes the picture on untouched, where the film allows it: its keyframes are
    /// read from the file (once: they are remembered) and the plan is cut at them. The plan is left as it was
    /// when it calls for a new picture, when the file has no index of its keyframes, or when the film was found
    /// unfit for this before. Says whether the picture is now passed on. Reads the file: call it where a wait is
    /// allowed.
    pub fn pass_on(&self, spec: &mut TranscodeSpec, probe: &Probe, file_id: i64) -> bool {
        if !spec.may_copy || self.memory.unfit.lock().unwrap().contains(&file_id) {
            return false;
        }
        let Some(keyframes) = self.memory.index.of(&spec.path, spec.video_index) else { return false };
        spec.copy_at(probe, &keyframes)
    }

    pub fn get(&self, id: &str) -> Option<Arc<Session>> {
        let s = self.sessions.lock().unwrap().get(id).cloned();
        if let Some(s) = &s {
            s.last_access.store(now(), Ordering::Relaxed);
        }
        s
    }

    /// A session, for a look at it: unlike `get`, this does not count as the film being fetched.
    pub fn peek(&self, id: &str) -> Option<Arc<Session>> {
        self.sessions.lock().unwrap().get(id).cloned()
    }

    pub async fn close(&self, id: &str) {
        let s = self.sessions.lock().unwrap().remove(id);
        if let Some(s) = s {
            s.close().await;
        }
    }

    pub async fn close_all(&self) {
        let all: Vec<Arc<Session>> = self.sessions.lock().unwrap().drain().map(|(_, s)| s).collect();
        for s in all {
            s.close().await;
        }
    }

    pub async fn list(&self) -> Vec<SessionInfo> {
        let sessions: Vec<Arc<Session>> = self.sessions.lock().unwrap().values().cloned().collect();
        let mut out = Vec::new();
        for s in sessions {
            let run = s.run.lock().await;
            out.push(SessionInfo {
                id: s.id.clone(),
                item_id: s.item_id,
                file_id: s.file_id,
                height: s.spec.height,
                copy: s.spec.copy.is_some(),
                running: run.child.is_some(),
                paused: run.paused,
                hardware: run.used_hw,
                position: s.spec.segment_start(s.last_seg.load(Ordering::Relaxed)),
                idle_seconds: now() - s.last_access.load(Ordering::Relaxed),
            });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_of_finished_segments_is_read_line_by_line() {
        assert_eq!(listed("seg-12.ts,36.175000,42.556000\n"), Some((12, 36.175, 42.556)));
        assert_eq!(listed("/data/cache/transcode/3f9c,x/seg-0.ts,0.000000,5.213000"), Some((0, 0.0, 5.213)));
        assert_eq!(listed("seg-1.ts,7.299000"), None);
        assert_eq!(listed("film.ts,0.000000,5.213000"), None);
        assert_eq!(listed(""), None);
    }

    #[test]
    fn a_segment_that_ends_late_was_cut_at_another_keyframe() {
        let slack = 1.5 / 23.976;
        // Where the plan has it: the last frame ends a millisecond before the next keyframe, or with it.
        assert!(as_planned(7.299, 19.560, (7.299, Some(19.561)), false, slack));
        assert!(as_planned(7.299, 19.561, (7.299, Some(19.561)), false, slack));
        // Frames that lean on the next keyframe are shown before it and belong to the next segment: an early end is fine.
        assert!(as_planned(7.299, 19.436, (7.299, Some(19.561)), false, slack));
        // The index named a frame that was no keyframe: the cut came at the next one, a frame or ten seconds later.
        assert!(!as_planned(7.299, 19.561 + 0.1, (7.299, Some(19.561)), false, slack));
        assert!(!as_planned(7.299, 29.988, (7.299, Some(19.561)), false, slack));
        // So did the one before it: this segment starts late.
        assert!(!as_planned(7.341, 19.560, (7.299, Some(19.561)), false, slack));
        // ffmpeg does not measure where a run's first segment starts, and the film's last one ends where it ends.
        assert!(as_planned(0.0, 5.213, (0.0, Some(5.214)), true, slack));
        assert!(as_planned(25.942, 194.902, (25.942, None), false, slack));
    }

    /// One packet of an MPEG transport stream.
    fn packet(pid: u16, starts: bool, payload: &[u8]) -> Vec<u8> {
        let mut p = vec![0x47, ((starts as u8) << 6) | (pid >> 8) as u8, pid as u8];
        match 184 - payload.len() {
            0 => p.push(0x10),
            pad => {
                p.extend([0x30, (pad - 1) as u8]);
                p.extend(std::iter::once(0).chain(std::iter::repeat(0xFF)).take(pad - 1));
            }
        }
        p.extend_from_slice(payload);
        assert_eq!(p.len(), 188);
        p
    }

    /// The start of a picture or of sound: a heading with its time, then what is given.
    fn pes(stream: u8, units: &[&[u8]]) -> Vec<u8> {
        [&[0, 0, 1, stream, 0, 0, 0x80, 0x80, 5, 0x21, 0, 1, 0, 1][..], &units.concat()].concat()
    }

    const AUD: &[u8] = &[0, 0, 0, 1, 0x09, 0xF0];
    const SEI: &[u8] = &[0, 0, 1, 0x06, 0x05, 0x04, 1, 2, 3, 4, 0x80];
    const SPS: &[u8] = &[0, 0, 0, 1, 0x67, 0x64, 0x00, 0x29, 0xAC];
    const PPS: &[u8] = &[0, 0, 0, 1, 0x68, 0xEB, 0xE3];
    const IDR: &[u8] = &[0, 0, 1, 0x65, 0x88, 0x84, 0x00];
    const SLICE: &[u8] = &[0, 0, 1, 0x41, 0x9A, 0x24, 0x6C];

    #[test]
    fn a_segment_has_to_start_with_a_picture_a_decoder_can_begin_with() {
        let tables = [packet(0, true, &[0; 20]), packet(0x1000, true, &[0; 30])].concat();
        let sound = packet(0x101, true, &pes(0xC0, &[&[0xFF, 0xF1, 0x4C, 0x80, 0x2E, 0x7F, 0xFC]]));
        // A keyframe as encoders write it, with sound in front of it in the file.
        let anew = [
            tables.clone(),
            sound.clone(),
            packet(0x100, true, &pes(0xE0, &[AUD, SPS, PPS, SEI, IDR])),
            packet(0x100, false, &[0x11; 184]),
        ]
        .concat();
        assert!(starts_anew(&anew));
        // A keyframe whose neighbours lean on the frames before it, with or without its parameter sets.
        let open = [tables.clone(), sound.clone(), packet(0x100, true, &pes(0xE0, &[AUD, SEI, SLICE]))].concat();
        assert!(!starts_anew(&open));
        let open_with_sets = [tables.clone(), packet(0x100, true, &pes(0xE0, &[AUD, SPS, PPS, SEI, SLICE]))].concat();
        assert!(!starts_anew(&open_with_sets));
        // Only the first picture counts: a later one that starts anew does not make the first one a place to begin.
        let later = [open.clone(), packet(0x100, true, &pes(0xE0, &[AUD, SPS, PPS, IDR]))].concat();
        assert!(!starts_anew(&later));
        // A picture that starts anew, but without the parameter sets a decoder has to have first.
        let bare = [tables.clone(), packet(0x100, true, &pes(0xE0, &[AUD, IDR]))].concat();
        assert!(!starts_anew(&bare));
        // What it needs may come in the picture's second packet, behind a long note from the encoder.
        let note: Vec<u8> = [&[0, 0, 1, 0x06, 0x05][..], &[0x20; 150]].concat();
        let second = packet(0x100, false, &[SPS, PPS, IDR].concat());
        let split = [tables.clone(), packet(0x100, true, &pes(0xE0, &[AUD, &note])), packet(0x101, false, &[0; 184]), second].concat();
        assert!(starts_anew(&split));
        // Where it cannot be told, nothing is held back.
        assert!(starts_anew(&[]));
        assert!(starts_anew(&tables));
        assert!(starts_anew(&[0x00; 376]));
        assert!(starts_anew(&[tables, sound].concat()));
    }

    #[test]
    fn a_conversion_is_reckoned_at_its_most_and_then_by_what_it_weighs() {
        // A hundred segments, a megabyte each at most: before any is made, the most.
        assert_eq!(reckon(100_000_000, 100, 0, 0), 100_000_000);
        // Eight made at half that draw it half way down; many more, nearly all the way.
        assert_eq!(reckon(100_000_000, 100, 8, 4_000_000), 75_000_000);
        assert_eq!(reckon(100_000_000, 100, 92, 46_000_000), 54_000_000);
        // What weighs as much as allowed stays where it was, and nothing divides by nothing.
        assert_eq!(reckon(100_000_000, 100, 50, 50_000_000), 100_000_000);
        assert_eq!(reckon(0, 0, 0, 0), 0);
    }
}
