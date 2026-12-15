//! What the server has been doing, for its owner: how many requests it
//! answered, how much it sent, how long answers took, and how much room the
//! disks have.
//!
//! Every answer is counted as it is given and its bytes as they leave, by the
//! minute over the last hour and in all since the start. Nothing is written
//! down: the count begins again with the server.

use axum::body::{Body, Bytes};
use axum::response::Response;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

/// The minutes kept apart: the last hour.
const MINUTES: usize = 60;
/// How many of the latest answers of each kind have their waiting time kept, for the usual wait and the long one.
const WAITS: usize = 600;

/// What was asked for, as far as it makes a difference to what an answer costs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The web client's and the television pages' own files.
    Pages,
    /// Lists, details, settings: everything a page or an app asks the API that is no picture and no film.
    Data,
    /// Posters, backgrounds, photos.
    Pictures,
    /// Films, episodes, music: as files, as converted streams, and to televisions.
    Media,
}

const KINDS: [Kind; 4] = [Kind::Pages, Kind::Data, Kind::Pictures, Kind::Media];

impl Kind {
    pub fn of(path: &str) -> Kind {
        if path.starts_with("/dlna/media/") {
            return Kind::Media;
        }
        if path.starts_with("/dlna/art/") || path.starts_with("/dlna/icon/") {
            return Kind::Pictures;
        }
        let Some(rest) = path.strip_prefix("/api/v1/") else {
            return if path.starts_with("/dlna/") || path == "/api" || path.starts_with("/api/") { Kind::Data } else { Kind::Pages };
        };
        let parts: Vec<&str> = rest.split('/').collect();
        match parts.as_slice() {
            ["files", _, "stream"]
            | ["hls", _, _]
            | ["live", "play", _, _]
            | ["portal", "relay", _, _]
            | ["cast", "media", ..]
            | ["collections", _, "theme"]
            | ["collections", _, "media", _] => Kind::Media,
            ["images", _]
            | ["items", _, "thumb"]
            | ["items", _, "photo"]
            | ["people", _, "image"]
            | ["collections", _, "art", _]
            | ["calendar", "picture"]
            | ["live", "channels", _, "logo"]
            | ["portal", "picture", _]
            | ["connect", "qr.svg"] => Kind::Pictures,
            _ => Kind::Data,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Kind::Pages => "pages",
            Kind::Data => "data",
            Kind::Pictures => "pictures",
            Kind::Media => "media",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Count {
    requests: u64,
    sent: u64,
    /// Answers that said the server itself failed (500 and up).
    failed: u64,
}

impl Count {
    fn add(&mut self, other: &Count) {
        self.requests += other.requests;
        self.sent += other.sent;
        self.failed += other.failed;
    }
}

#[derive(Debug)]
struct Sort {
    total: Count,
    minutes: [Count; MINUTES],
    /// The minute each of the latest answers was given in, and how long it was waited for, in milliseconds.
    waits: VecDeque<(u64, u32)>,
}

impl Default for Sort {
    fn default() -> Self {
        Sort { total: Count::default(), minutes: [Count::default(); MINUTES], waits: VecDeque::new() }
    }
}

#[derive(Debug, Default)]
struct State {
    /// The newest minute (since the start) the buckets hold.
    minute: u64,
    sorts: [Sort; 4],
}

impl State {
    /// Moves on to `minute`, emptying the buckets of the minutes nothing was counted in.
    fn turn(&mut self, minute: u64) {
        if minute <= self.minute {
            return;
        }
        let from = if minute - self.minute >= MINUTES as u64 { minute + 1 - MINUTES as u64 } else { self.minute + 1 };
        for m in from..=minute {
            for sort in &mut self.sorts {
                sort.minutes[(m % MINUTES as u64) as usize] = Count::default();
            }
        }
        self.minute = minute;
    }

    fn sort(&mut self, kind: Kind) -> &mut Sort {
        &mut self.sorts[KINDS.iter().position(|k| *k == kind).unwrap_or(0)]
    }
}

/// The wait half of the answers stayed under, and the wait nineteen in twenty did: `None` with no answers.
fn usual_and_long(mut waits: Vec<u32>) -> (Option<u32>, Option<u32>) {
    if waits.is_empty() {
        return (None, None);
    }
    waits.sort_unstable();
    let at = |share: f64| waits[(((waits.len() as f64) * share).ceil() as usize).clamp(1, waits.len()) - 1];
    (Some(at(0.5)), Some(at(0.95)))
}

/// What the server keeps on disk itself: the bytes of each part, by its name.
type Kept = Vec<(&'static str, u64)>;

pub struct Ops {
    since: Instant,
    state: Mutex<State>,
    /// What the server keeps on disk itself, and when that was last added up.
    kept: Mutex<Option<(Instant, Kept)>>,
}

impl Default for Ops {
    fn default() -> Self {
        Ops { since: Instant::now(), state: Mutex::new(State::default()), kept: Mutex::new(None) }
    }
}

impl Ops {
    fn second(&self) -> u64 {
        self.since.elapsed().as_secs()
    }

    /// An answer was given: one more of its kind, after this long a wait.
    pub fn answered(&self, kind: Kind, status: u16, waited: Duration) {
        self.answered_at(kind, status, waited.as_millis().min(u128::from(u32::MAX)) as u32, self.second());
    }

    fn answered_at(&self, kind: Kind, status: u16, waited_ms: u32, second: u64) {
        let minute = second / 60;
        let mut state = self.state.lock().unwrap();
        state.turn(minute);
        let minute = state.minute;
        let sort = state.sort(kind);
        let one = Count { requests: 1, sent: 0, failed: u64::from(status >= 500) };
        sort.total.add(&one);
        sort.minutes[(minute % MINUTES as u64) as usize].add(&one);
        if sort.waits.len() >= WAITS {
            sort.waits.pop_front();
        }
        sort.waits.push_back((minute, waited_ms));
    }

    /// Bytes of an answer of this kind have left.
    pub fn sent(&self, kind: Kind, bytes: usize) {
        self.sent_at(kind, bytes as u64, self.second());
    }

    fn sent_at(&self, kind: Kind, bytes: u64, second: u64) {
        let mut state = self.state.lock().unwrap();
        state.turn(second / 60);
        let minute = state.minute;
        let sort = state.sort(kind);
        sort.total.sent += bytes;
        sort.minutes[(minute % MINUTES as u64) as usize].sent += bytes;
    }

    /// The counts: the last hour and all since the start, each kind by itself, and the hour minute by minute.
    pub fn told(&self) -> Value {
        self.told_at(self.second())
    }

    fn told_at(&self, second: u64) -> Value {
        let mut state = self.state.lock().unwrap();
        state.turn(second / 60);
        let now = state.minute;
        // A minute is of the last hour when it is one of the sixty the buckets hold.
        let recent = |minute: u64| minute + MINUTES as u64 > now;
        let (mut hour, mut total, mut all_waits) = (Count::default(), Count::default(), Vec::new());
        let mut kinds = Vec::new();
        for (kind, sort) in KINDS.iter().zip(&state.sorts) {
            let mut of_hour = Count::default();
            for c in &sort.minutes {
                of_hour.add(c);
            }
            let waits: Vec<u32> = sort.waits.iter().filter(|(m, _)| recent(*m)).map(|(_, ms)| *ms).collect();
            all_waits.extend(&waits);
            let (usual, long) = usual_and_long(waits);
            hour.add(&of_hour);
            total.add(&sort.total);
            kinds.push(json!({
                "kind": kind.name(),
                "requests": of_hour.requests, "sent": of_hour.sent, "failed": of_hour.failed, "usual_ms": usual, "long_ms": long,
                "total": { "requests": sort.total.requests, "sent": sort.total.sent, "failed": sort.total.failed },
            }));
        }
        let (usual, long) = usual_and_long(all_waits);
        // The whole hour, oldest first; the last is the minute still running. A minute from before the start is
        // there too, with nothing in it, so that whoever draws the hour has sixty of them to draw.
        let minutes: Vec<Value> = (0..MINUTES as u64)
            .rev()
            .map(|ago| {
                let mut c = Count::default();
                if ago <= now {
                    for sort in &state.sorts {
                        c.add(&sort.minutes[((now - ago) % MINUTES as u64) as usize]);
                    }
                }
                json!({ "ago": ago, "requests": c.requests, "sent": c.sent })
            })
            .collect();
        json!({
            "uptime": second,
            "hour": { "requests": hour.requests, "sent": hour.sent, "failed": hour.failed, "usual_ms": usual, "long_ms": long },
            "total": { "requests": total.requests, "sent": total.sent, "failed": total.failed },
            "kinds": kinds,
            "minutes": minutes,
        })
    }

    /// How much the server keeps on disk itself, by what it is. Adding it up means walking its folders, so it is
    /// done once a minute at most.
    pub fn kept(&self, cfg: &crate::config::Config) -> Kept {
        let mut kept = self.kept.lock().unwrap();
        if let Some((at, sizes)) = kept.as_ref() {
            if at.elapsed() < Duration::from_secs(60) {
                return sizes.clone();
            }
        }
        let db = cfg.db_path();
        let database: u64 = ["", "-wal", "-shm"]
            .iter()
            .filter_map(|tail| std::fs::metadata(PathBuf::from(format!("{}{tail}", db.display()))).ok())
            .map(|m| m.len())
            .sum();
        let conversions = folder_size(&cfg.transcode_dir());
        let sizes = vec![
            ("database", database),
            // Fetched and uploaded artwork, and the trailers, extras and music pulled for titles.
            ("artwork", folder_size(&cfg.meta_dir())),
            // Pictures at the sizes pages ask for, stills of home videos, converted subtitles.
            ("cache", folder_size(&cfg.cache_dir()).saturating_sub(conversions)),
            // Films as they are being converted for a player: gone when the player is done.
            ("conversions", conversions),
        ];
        *kept = Some((Instant::now(), sizes.clone()));
        sizes
    }
}

/// The bytes of the files under a folder, as far as a look of a second or two and a few hundred thousand files tells.
fn folder_size(dir: &Path) -> u64 {
    let (started, mut bytes) = (Instant::now(), 0u64);
    for (n, entry) in walkdir::WalkDir::new(dir).into_iter().flatten().enumerate() {
        if n > 300_000 || (n % 1000 == 999 && started.elapsed() > Duration::from_millis(1500)) {
            break;
        }
        if entry.file_type().is_file() {
            bytes += entry.metadata().map(|m| m.len()).unwrap_or(0);
        }
    }
    bytes
}

/// A disk, or a share, with what of the server's is kept on it.
#[derive(Debug, Clone, PartialEq)]
pub struct Disk {
    /// The first of the folders on it that was asked about.
    pub path: String,
    /// What is on it: `data` for the server's own folder, and the names of libraries.
    pub holds: Vec<String>,
    /// Its size and what can still be written to it, in bytes; neither where the folder cannot be reached.
    pub total: Option<u64>,
    pub free: Option<u64>,
}

/// The disks a list of folders is on, each once: folders on the same disk are told together.
pub fn disks(places: &[(String, PathBuf)]) -> Vec<Disk> {
    use std::os::unix::fs::MetadataExt;
    let mut out: Vec<(Option<u64>, Disk)> = Vec::new();
    for (what, path) in places {
        let device = std::fs::metadata(path).ok().map(|m| m.dev());
        if let Some((_, disk)) = out.iter_mut().find(|(d, _)| device.is_some() && *d == device) {
            if !disk.holds.contains(what) {
                disk.holds.push(what.clone());
            }
            continue;
        }
        let space = device.and_then(|_| crate::util::disk_space(path));
        out.push((
            device,
            Disk {
                path: path.to_string_lossy().into_owned(),
                holds: vec![what.clone()],
                total: space.map(|s| s.0),
                free: space.map(|s| s.1),
            },
        ));
    }
    out.into_iter().map(|(_, d)| d).collect()
}

/// How busy the machine is and how much memory the server holds, where the system tells.
pub fn machine() -> Value {
    let load: Option<Vec<f64>> = std::fs::read_to_string("/proc/loadavg")
        .ok()
        .map(|s| s.split_whitespace().take(3).filter_map(|n| n.parse().ok()).collect())
        .filter(|l: &Vec<f64>| l.len() == 3);
    // SAFETY: no arguments but a constant, no failure mode but a negative answer.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    let memory: Option<u64> = std::fs::read_to_string("/proc/self/statm")
        .ok()
        .and_then(|s| s.split_whitespace().nth(1).and_then(|pages| pages.parse::<u64>().ok()))
        .filter(|_| page > 0)
        .map(|pages| pages * page as u64);
    json!({ "load": load, "cores": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1), "memory": memory })
}

/// An answer's body, counted as it is sent.
struct Counted {
    inner: Body,
    ops: Arc<Ops>,
    kind: Kind,
}

impl http_body::Body for Counted {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<http_body::Frame<Bytes>, axum::Error>>> {
        let polled = Pin::new(&mut self.inner).poll_frame(cx);
        if let Poll::Ready(Some(Ok(frame))) = &polled {
            if let Some(data) = frame.data_ref() {
                self.ops.sent(self.kind, data.len());
            }
        }
        polled
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> http_body::SizeHint {
        self.inner.size_hint()
    }
}

/// The same answer, with every byte of its body counted as it leaves.
pub fn counted(res: Response, ops: &Arc<Ops>, kind: Kind) -> Response {
    let (parts, body) = res.into_parts();
    Response::from_parts(parts, Body::new(Counted { inner: body, ops: ops.clone(), kind }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_asked_for_is_told_apart_by_its_address() {
        for (path, kind) in [
            ("/", Kind::Pages),
            ("/js/app.js", Kind::Pages),
            ("/tv/js/base.js", Kind::Pages),
            ("/api/v1/items", Kind::Data),
            ("/api/v1/items/7", Kind::Data),
            ("/api/v1/files/7/subtitles/s0", Kind::Data),
            ("/api/v1/files/7/playback", Kind::Data),
            ("/api/nothing", Kind::Data),
            ("/dlna/control/ContentDirectory", Kind::Data),
            ("/api/v1/images/12", Kind::Pictures),
            ("/api/v1/items/7/thumb", Kind::Pictures),
            ("/api/v1/items/7/photo", Kind::Pictures),
            ("/api/v1/people/3/image", Kind::Pictures),
            ("/api/v1/collections/4/art/poster", Kind::Pictures),
            ("/dlna/art/7/poster.jpg", Kind::Pictures),
            ("/api/v1/files/7/stream", Kind::Media),
            ("/api/v1/hls/abc/seg-00004.ts", Kind::Media),
            ("/api/v1/cast/media/key/film.mp4", Kind::Media),
            ("/api/v1/collections/4/media/9", Kind::Media),
            ("/dlna/media/7/film.mkv", Kind::Media),
            ("/api/v1/live/play/abc/seg-12.ts", Kind::Media),
            ("/api/v1/live/channels/3/logo", Kind::Pictures),
            ("/api/v1/live/channels", Kind::Data),
            ("/api/v1/portal/relay/abc/0", Kind::Media),
            ("/api/v1/portal/picture/12", Kind::Pictures),
            ("/api/v1/portal/list", Kind::Data),
        ] {
            assert_eq!(Kind::of(path), kind, "{path}");
        }
    }

    #[test]
    fn answers_are_counted_by_the_minute_over_the_last_hour_and_in_all() {
        let ops = Ops::default();
        // Minute 0: two lists and a picture; one list failed. A film's megabyte leaves in minute 1.
        ops.answered_at(Kind::Data, 200, 10, 5);
        ops.answered_at(Kind::Data, 500, 30, 20);
        ops.answered_at(Kind::Pictures, 200, 400, 30);
        ops.sent_at(Kind::Data, 2_000, 21);
        ops.sent_at(Kind::Pictures, 50_000, 31);
        ops.answered_at(Kind::Media, 206, 1500, 70);
        ops.sent_at(Kind::Media, 1_000_000, 75);
        let told = ops.told_at(90);
        assert_eq!(told["hour"], json!({ "requests": 4, "sent": 1_052_000, "failed": 1, "usual_ms": 30, "long_ms": 1500 }));
        assert_eq!(told["total"], json!({ "requests": 4, "sent": 1_052_000, "failed": 1 }));
        let kinds = told["kinds"].as_array().unwrap();
        assert_eq!(kinds.iter().map(|k| k["kind"].as_str().unwrap()).collect::<Vec<_>>(), ["pages", "data", "pictures", "media"]);
        assert_eq!((&kinds[0]["requests"], &kinds[0]["usual_ms"]), (&json!(0), &Value::Null));
        assert_eq!(
            (&kinds[1]["requests"], &kinds[1]["sent"], &kinds[1]["failed"], &kinds[1]["usual_ms"], &kinds[1]["long_ms"]),
            (&json!(2), &json!(2_000), &json!(1), &json!(10), &json!(30))
        );
        // The hour has its sixty minutes from the first: two there have been, the one before and the one that is
        // running, and the rest are empty.
        let minutes = told["minutes"].as_array().unwrap();
        assert_eq!(minutes.len(), 60);
        assert_eq!(
            minutes[58..],
            [json!({ "ago": 1, "requests": 3, "sent": 52_000 }), json!({ "ago": 0, "requests": 1, "sent": 1_000_000 })]
        );
        assert!(minutes[..58].iter().enumerate().all(|(i, m)| *m == json!({ "ago": 59 - i, "requests": 0, "sent": 0 })));

        // An hour on, the last hour holds only what happened in it: the first minute has left it, the second is its
        // oldest. All of it is still in the total.
        ops.answered_at(Kind::Data, 200, 7, 60 * 60 + 10);
        let told = ops.told_at(60 * 60 + 30);
        assert_eq!(told["hour"], json!({ "requests": 2, "sent": 1_000_000, "failed": 0, "usual_ms": 7, "long_ms": 1500 }));
        assert_eq!(told["total"]["requests"], json!(5));
        assert_eq!(told["minutes"].as_array().unwrap().len(), 60);
        assert_eq!(told["minutes"][0], json!({ "ago": 59, "requests": 1, "sent": 1_000_000 }));
        assert_eq!(told["minutes"][59], json!({ "ago": 0, "requests": 1, "sent": 0 }));
        // A minute later that one has left it too.
        assert_eq!(ops.told_at(61 * 60 + 5)["hour"], json!({ "requests": 1, "sent": 0, "failed": 0, "usual_ms": 7, "long_ms": 7 }));
        // A day of nothing: the hour is empty, and the buckets were emptied without going round them a thousand times.
        let told = ops.told_at(86_400 + 61 * 60);
        assert_eq!(told["hour"], json!({ "requests": 0, "sent": 0, "failed": 0, "usual_ms": null, "long_ms": null }));
        assert_eq!((told["total"]["requests"].clone(), told["total"]["sent"].clone()), (json!(5), json!(1_052_000)));
    }

    #[test]
    fn the_usual_wait_and_the_long_one() {
        assert_eq!(usual_and_long(vec![]), (None, None));
        assert_eq!(usual_and_long(vec![40]), (Some(40), Some(40)));
        assert_eq!(usual_and_long((1..=100).rev().collect()), (Some(50), Some(95)));
        assert_eq!(usual_and_long(vec![5, 1, 900, 3]), (Some(3), Some(900)));
    }

    #[test]
    fn only_the_latest_waits_are_kept() {
        let ops = Ops::default();
        for n in 0..(WAITS as u32 + 50) {
            ops.answered_at(Kind::Data, 200, n, 1);
        }
        let state = ops.state.lock().unwrap();
        assert_eq!((state.sorts[1].waits.len(), state.sorts[1].waits.front().map(|w| w.1)), (WAITS, Some(50)));
        assert_eq!(state.sorts[1].total.requests, WAITS as u64 + 50);
    }

    #[test]
    fn folders_on_one_disk_are_told_together() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = (tmp.path().join("a"), tmp.path().join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("f"), vec![0u8; 5000]).unwrap();
        let told = disks(&[("data".into(), a.clone()), ("Movies".into(), b), ("Gone".into(), tmp.path().join("nowhere"))]);
        assert_eq!(told.len(), 2);
        assert_eq!((told[0].path.as_str(), told[0].holds.clone()), (a.to_str().unwrap(), vec!["data".to_string(), "Movies".to_string()]));
        assert!(told[0].total.is_some_and(|t| t > 0) && told[0].free.is_some_and(|f| f <= told[0].total.unwrap()));
        // A folder that cannot be reached is told too, without numbers: a share that is offline is worth a line.
        assert_eq!((told[1].holds.clone(), told[1].total, told[1].free), (vec!["Gone".to_string()], None, None));
        assert_eq!(folder_size(&a), 5000);
        assert_eq!(folder_size(&tmp.path().join("nowhere")), 0);
    }
}
