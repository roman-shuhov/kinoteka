//! How much of a film has gone out, how fast, and how long whoever asked for it had to wait.
//!
//! Whoever watches can be shown these while a film plays: a browser or an app for what it plays itself, a remote
//! for what a television fetches. The server counts what it sends as it leaves; nothing is measured on the far
//! side, and the count goes with the film when it is let go.

use axum::body::{Body, Bytes};
use axum::response::Response;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

/// The seconds the current rate is taken over. A player fetches in bursts, a few seconds of film at a time.
const WINDOW: usize = 10;
/// How long a film nobody fetches or asks about is still counted.
const FORGET_AFTER: i64 = 6 * 3600;
/// The most films counted at once: beyond that, the ones longest untouched go.
const MOST: usize = 500;

/// What has gone out by the second, over the last `WINDOW` seconds.
#[derive(Debug, Default)]
struct Recent {
    /// The second (since the count began) the newest bucket holds.
    second: u64,
    buckets: [u64; WINDOW],
    /// The second the first byte left in.
    first: Option<u64>,
}

impl Recent {
    /// Moves on to `second`, emptying the buckets of the seconds nothing left in.
    fn turn(&mut self, second: u64) {
        let gap = second.saturating_sub(self.second);
        if gap >= WINDOW as u64 {
            self.buckets = [0; WINDOW];
        } else {
            for s in self.second + 1..=second {
                self.buckets[(s % WINDOW as u64) as usize] = 0;
            }
        }
        self.second = self.second.max(second);
    }
}

/// The count for one film on its way to one screen.
#[derive(Debug)]
pub struct Flow {
    since: Instant,
    bytes: AtomicU64,
    requests: AtomicU64,
    /// How long the last piece of the film asked for took to begin, in milliseconds.
    wait_ms: AtomicU64,
    recent: Mutex<Recent>,
}

impl Default for Flow {
    fn default() -> Flow {
        Flow {
            since: Instant::now(),
            bytes: AtomicU64::new(0),
            requests: AtomicU64::new(0),
            wait_ms: AtomicU64::new(0),
            recent: Mutex::new(Recent::default()),
        }
    }
}

impl Flow {
    pub fn new() -> Arc<Flow> {
        Arc::new(Flow::default())
    }

    fn sent_at(&self, n: usize, second: u64) {
        self.bytes.fetch_add(n as u64, Ordering::Relaxed);
        let mut r = self.recent.lock().unwrap();
        r.turn(second);
        r.buckets[(second % WINDOW as u64) as usize] += n as u64;
        r.first.get_or_insert(second);
    }

    /// `n` bytes of the film left for the screen just now.
    pub fn sent(&self, n: usize) {
        self.sent_at(n, self.since.elapsed().as_secs());
    }

    /// A piece of the film was asked for, and took this long to begin.
    pub fn asked(&self, waited: Duration) {
        self.requests.fetch_add(1, Ordering::Relaxed);
        self.wait_ms.store(waited.as_millis().min(u64::MAX as u128) as u64, Ordering::Relaxed);
    }

    pub fn bytes(&self) -> u64 {
        self.bytes.load(Ordering::Relaxed)
    }

    fn kbps_at(&self, second: u64) -> u64 {
        let mut r = self.recent.lock().unwrap();
        r.turn(second);
        let Some(first) = r.first else { return 0 };
        // A film that began a moment ago has not filled the window yet: its rate is over the seconds it has had.
        let over = (second.saturating_sub(first) + 1).min(WINDOW as u64);
        r.buckets.iter().sum::<u64>() * 8 / over / 1000
    }

    /// The rate it goes out at now, in kilobits a second.
    pub fn kbps(&self) -> u64 {
        self.kbps_at(self.since.elapsed().as_secs())
    }

    /// The count as it is told: `bytes` since the film was handed over, `kbps` over the last ten seconds, the
    /// `requests` made for it and the `wait_ms` of the last.
    pub fn describe(&self) -> Value {
        json!({
            "bytes": self.bytes(),
            "kbps": self.kbps(),
            "requests": self.requests.load(Ordering::Relaxed),
            "wait_ms": self.wait_ms.load(Ordering::Relaxed),
        })
    }
}

/// The count of a film, with what the whole film comes to in the picture that goes out (`total`): the file's own
/// bytes (`file_bytes`) when it goes as it is, a reckoning (`estimate`) for a conversion. For a conversion also how
/// many seconds of it are ready beyond what was asked for (`ahead`): none left means whoever watches waits for the
/// encoder.
pub fn told(flow: &Flow, session: Option<&str>, hls: &crate::media::hls::HlsManager, file_bytes: i64) -> Value {
    let mut told = flow.describe();
    match session {
        Some(id) => {
            if let Some(session) = hls.peek(id) {
                let (asked, ready) = session.lead();
                told["ahead"] = json!(((ready - asked).max(0.0) * 10.0).round() / 10.0);
                told["total"] = json!(session.whole());
                told["estimate"] = json!(true);
            }
        }
        None => {
            told["total"] = json!(file_bytes.max(0));
            told["estimate"] = json!(false);
        }
    }
    told
}

/// An answer's body, counted as it is sent: what a player gives up on half way is not counted as fetched.
struct Counted {
    inner: Body,
    flow: Arc<Flow>,
}

impl http_body::Body for Counted {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<http_body::Frame<Bytes>, axum::Error>>> {
        let polled = Pin::new(&mut self.inner).poll_frame(cx);
        if let Poll::Ready(Some(Ok(frame))) = &polled {
            if let Some(data) = frame.data_ref() {
                self.flow.sent(data.len());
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
pub fn counted(res: Response, flow: &Arc<Flow>) -> Response {
    let (parts, body) = res.into_parts();
    Response::from_parts(parts, Body::new(Counted { inner: body, flow: flow.clone() }))
}

/// A film a browser or an app plays itself.
pub struct Play {
    pub flow: Arc<Flow>,
    pub file: i64,
    pub item: i64,
    /// The conversion it plays; `None` for the file as it is.
    pub session: Option<String>,
    /// The file's own size.
    pub bytes: i64,
    touched: AtomicI64,
}

/// The films being played here and there, by the id each was given when it was asked for.
#[derive(Default)]
pub struct Plays {
    map: Mutex<HashMap<String, Arc<Play>>>,
}

impl Plays {
    /// Begins the count for a film. A conversion is counted under its own id, a file under one made for it.
    pub fn begin(&self, id: &str, file: i64, item: i64, session: Option<String>, bytes: i64) -> Arc<Play> {
        let now = crate::util::now();
        let play = Arc::new(Play { flow: Flow::new(), file, item, session, bytes, touched: AtomicI64::new(now) });
        let mut map = self.map.lock().unwrap();
        map.retain(|_, p| now - p.touched.load(Ordering::Relaxed) < FORGET_AFTER);
        if map.len() >= MOST {
            let mut by_age: Vec<(i64, String)> = map.iter().map(|(k, p)| (p.touched.load(Ordering::Relaxed), k.clone())).collect();
            by_age.sort();
            for (_, key) in by_age.into_iter().take(map.len() + 1 - MOST) {
                map.remove(&key);
            }
        }
        map.insert(id.to_string(), play.clone());
        play
    }

    /// The film counted under an id, which is thereby still in use.
    pub fn get(&self, id: &str) -> Option<Arc<Play>> {
        let play = self.map.lock().unwrap().get(id).cloned()?;
        play.touched.store(crate::util::now(), Ordering::Relaxed);
        Some(play)
    }

    pub fn end(&self, id: &str) {
        self.map.lock().unwrap().remove(id);
    }

    /// How many films are going out at this moment: those of which something left in the last seconds.
    pub fn going_out(&self) -> usize {
        self.map.lock().unwrap().values().filter(|p| p.flow.kbps() > 0).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rate_is_what_left_in_the_last_ten_seconds() {
        let flow = Flow::default();
        assert_eq!((flow.bytes(), flow.kbps_at(0)), (0, 0));
        // One megabyte in the first second: the rate over the one second it has had.
        flow.sent_at(1_000_000, 0);
        assert_eq!(flow.kbps_at(0), 8000);
        // A second megabyte four seconds on: two over five seconds.
        flow.sent_at(1_000_000, 4);
        assert_eq!(flow.kbps_at(4), 3200);
        // Ten seconds on, the window is full and holds both; one second more, and the first has left it.
        assert_eq!(flow.kbps_at(9), 1600);
        assert_eq!(flow.kbps_at(10), 800);
        // Long after, nothing goes out any more, and all of it is still counted.
        assert_eq!(flow.kbps_at(500), 0);
        assert_eq!(flow.bytes(), 2_000_000);
        // After a long silence the rate is again what left in the window.
        flow.sent_at(2_500_000, 501);
        assert_eq!(flow.kbps_at(501), 2000);
    }

    #[test]
    fn a_request_leaves_its_wait() {
        let flow = Flow::default();
        flow.asked(Duration::from_millis(40));
        flow.asked(Duration::from_millis(7));
        let told = flow.describe();
        assert_eq!((told["requests"].as_u64(), told["wait_ms"].as_u64()), (Some(2), Some(7)));
    }

    #[test]
    fn films_are_counted_by_id_until_let_go() {
        let plays = Plays::default();
        let play = plays.begin("abc", 12, 3, None, 4096);
        play.flow.sent(100);
        assert_eq!(plays.get("abc").map(|p| (p.file, p.item, p.bytes, p.flow.bytes())), Some((12, 3, 4096, 100)));
        assert!(plays.get("abd").is_none());
        plays.end("abc");
        assert!(plays.get("abc").is_none());
        // Never more than the most at once: the oldest make room.
        for n in 0..(MOST + 20) {
            plays.begin(&format!("p{n}"), 1, 1, None, 0);
        }
        assert_eq!(plays.map.lock().unwrap().len(), MOST);
        assert!(plays.get(&format!("p{}", MOST + 19)).is_some());
    }
}
