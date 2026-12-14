//! On-demand HLS transcoding sessions.
//!
//! The playlist a client receives lists every segment of the whole file up
//! front, so any player can seek anywhere. Segments are produced lazily: one
//! ffmpeg process per session walks forward from wherever the client is, is
//! paused when it gets far ahead, and is restarted at the right segment when
//! the client jumps. Every segment is exactly one GOP, which makes the plan
//! independent of where a run started.

use super::decide::TranscodeSpec;
use crate::error::{AppError, Result};
use crate::util::{now, random_hex};
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::process::Child;

/// A request this many segments past the encoder's position waits for it.
const WAIT_AHEAD: u32 = 3;
/// Pause the encoder when it is this far ahead of the client…
const AHEAD_MAX: i64 = 24;
/// …and wake it again when the lead shrinks to this.
const AHEAD_MIN: i64 = 12;
/// Segments kept behind the playhead for short rewinds.
const KEEP_BEHIND: u32 = 150;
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
}

#[derive(Serialize)]
pub struct SessionInfo {
    pub id: String,
    pub item_id: i64,
    pub file_id: i64,
    pub height: u32,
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

fn signal(child: &Child, sig: libc::c_int) {
    if let Some(pid) = child.id() {
        // SAFETY: plain kill(2) on a child process we own and have not reaped.
        unsafe {
            libc::kill(pid as libc::pid_t, sig);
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
        let at = |segments: u32| (segments.min(self.spec.seg_count) as f64 * self.spec.seg_dur).min(self.spec.duration);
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
                let log = run.stderr.lock().unwrap().trim().to_string();
                if run.used_hw && run.head.is_none() {
                    // Hardware encoding did not even start: use software from now on.
                    tracing::warn!("hardware transcode failed, falling back to software: {log}");
                    self.hw_disabled.store(true, Ordering::Relaxed);
                }
                run.error = Some(if log.is_empty() { format!("ffmpeg exited with {status}") } else { log });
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
            let _ = child.start_kill();
            let _ = child.wait().await;
        }
        run.paused = false;
    }

    async fn wipe(&self) {
        let _ = tokio::fs::remove_dir_all(&self.dir).await;
    }

    async fn restart(&self, run: &mut Run, mgr: &HlsManager, n: u32) -> Result<()> {
        self.stop(run).await;
        self.wipe().await;
        tokio::fs::create_dir_all(&self.dir).await?;
        let use_hw = self.spec.vaapi.is_some() && !self.hw_disabled.load(Ordering::Relaxed);
        let args = self.spec.ffmpeg_args(n, &self.dir, use_hw);
        tracing::debug!("ffmpeg {}", args.join(" "));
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
        let mut child = cmd.spawn().map_err(|e| AppError::unavailable(format!("cannot start ffmpeg: {e}")))?;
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
        };
        self.note_ready(run);
        Ok(())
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
                if self.ready(&run, n) {
                    return Ok(self.seg_path(n));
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
                        signal(child, libc::SIGCONT);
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

    /// Housekeeping, called about once a second. Returns false when the
    /// session should be forgotten.
    async fn tick(&self) -> bool {
        let idle = now() - self.last_access.load(Ordering::Relaxed);
        let Ok(mut run) = self.run.try_lock() else { return true };
        self.refresh(&mut run);
        let last = self.last_seg.load(Ordering::Relaxed);
        if run.child.is_some() {
            if idle > IDLE_STOP {
                self.stop(&mut run).await;
            } else if let Some(head) = run.head {
                let ahead = head as i64 - last as i64;
                if !run.paused && ahead > AHEAD_MAX {
                    signal(run.child.as_ref().unwrap(), libc::SIGSTOP);
                    run.paused = true;
                } else if run.paused && ahead < AHEAD_MIN {
                    signal(run.child.as_ref().unwrap(), libc::SIGCONT);
                    run.paused = false;
                }
            }
        }
        // Drop segments far behind the playhead.
        let keep_from = last.saturating_sub(KEEP_BEHIND);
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
        let mgr = Arc::new(HlsManager { root, ffmpeg, sessions: Mutex::new(HashMap::new()) });
        let weak = Arc::downgrade(&mgr);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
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
        let first = ((start.max(0.0) / spec.seg_dur).floor() as u32).min(spec.seg_count.saturating_sub(1));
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
            }),
            last_access: AtomicI64::new(now()),
            last_seg: AtomicU32::new(first),
            ready: AtomicU32::new(first),
            made: AtomicU32::new(0),
            made_bytes: AtomicU64::new(0),
            hw_disabled: AtomicBool::new(false),
        });
        self.sessions.lock().unwrap().insert(id, session.clone());
        {
            let mut run = session.run.lock().await;
            if let Err(e) = session.restart(&mut run, self, first).await {
                tracing::warn!("could not pre-start transcoder: {e:?}");
            }
        }
        session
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
                running: run.child.is_some(),
                paused: run.paused,
                hardware: run.used_hw,
                position: s.last_seg.load(Ordering::Relaxed) as f64 * s.spec.seg_dur,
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
