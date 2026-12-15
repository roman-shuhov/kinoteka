//! Where a film's keyframes are, read from the file's own index.
//!
//! A picture that is passed on untouched can only be cut where it has a keyframe, and a playlist has to say where
//! every segment starts before any of them exists. A Matroska file lists its keyframes in its cues: a few
//! kilobytes at a place its header points to. Reading them takes two or three small reads, wherever the file
//! lives and however large it is.
//!
//! A cut also has to be a place where a decoder can start with nothing before it: a keyframe that begins anew
//! (an IDR picture). Most films have no other kind, but an encoder may mark as keyframes pictures whose
//! neighbours still lean on the frames before them (open GOPs), and a browser that jumps to one of those stops
//! with an error. So the beginnings of a dozen keyframes spread over the film are read as well, two small reads
//! each. That is all of the film itself that is read here.
//!
//! What is read here is only a claim. The run that cuts the film checks it against what ffmpeg really made
//! (see `hls`), so a file whose index is wrong is converted instead, never played wrong.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};

const EBML: u32 = 0x1A45_DFA3;
const SEGMENT: u32 = 0x1853_8067;
const SEEK_HEAD: u32 = 0x114D_9B74;
const SEEK: u32 = 0x4DBB;
const SEEK_ID: u32 = 0x53AB;
const SEEK_POSITION: u32 = 0x53AC;
const INFO: u32 = 0x1549_A966;
const TIMESTAMP_SCALE: u32 = 0x2A_D7B1;
const TRACKS: u32 = 0x1654_AE6B;
const TRACK_ENTRY: u32 = 0xAE;
const TRACK_NUMBER: u32 = 0xD7;
const TRACK_TYPE: u32 = 0x83;
const TRACK_TIMESTAMP_SCALE: u32 = 0x23_314F;
const CUES: u32 = 0x1C53_BB6B;
const CUE_POINT: u32 = 0xBB;
const CUE_TIME: u32 = 0xB3;
const CUE_TRACK_POSITIONS: u32 = 0xB7;
const CUE_TRACK: u32 = 0xF7;
const CUE_CLUSTER_POSITION: u32 = 0xF1;
const CUE_RELATIVE_POSITION: u32 = 0xF0;
const CLUSTER: u32 = 0x1F43_B675;
const SIMPLE_BLOCK: u32 = 0xA3;
const BLOCK_GROUP: u32 = 0xA0;
const BLOCK: u32 = 0xA1;
const CODEC_ID: u32 = 0x86;
const CODEC_PRIVATE: u32 = 0x63A2;
const CONTENT_ENCODINGS: u32 = 0x6D80;

/// A track of pictures, as a track's type says it.
const VIDEO: u64 = 1;
/// Read with the first read: the header, and with it nearly always the tracks.
const HEAD: usize = 64 * 1024;
/// Elements looked at in front of the film itself before giving up.
const TOP_ELEMENTS: usize = 64;
/// Nothing read whole is larger than this. The cues of a ten-hour film with one for every frame are smaller.
const LARGEST: u64 = 64 * 1024 * 1024;
/// Films whose keyframes are remembered.
const REMEMBERED: usize = 64;
/// Keyframes of a film that are looked at, to see what kind they are.
const LOOKED_AT: usize = 12;
/// How much of such a keyframe is read: what comes before the picture itself is seldom more than a few hundred bytes.
const LOOK: usize = 2048;

/// What a film's index says of its keyframes.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Keyframes {
    /// When they are, in microseconds on the file's own clock, earliest first.
    pub times: Vec<i64>,
    /// Whether a decoder can start at them with nothing before it, as far as the ones looked at tell: `false`
    /// when one of those cannot be started at (or is no keyframe at all), `None` when the file did not let any
    /// be looked at.
    pub clean: Option<bool>,
}

/// The file, and its beginning kept at hand.
struct Source {
    file: File,
    len: u64,
    head: Vec<u8>,
}

impl Source {
    fn open(path: &Path) -> std::io::Result<Source> {
        let mut file = File::open(path)?;
        let len = file.metadata()?.len();
        let mut head = vec![0u8; HEAD.min(len as usize)];
        file.read_exact(&mut head)?;
        Ok(Source { file, len, head })
    }

    /// Up to `len` bytes at `at`: fewer where the file ends, none past its end.
    fn upto(&mut self, at: u64, len: usize) -> Vec<u8> {
        let len = (len as u64).min(self.len.saturating_sub(at)) as usize;
        if len == 0 {
            return Vec::new();
        }
        if let Some(end) = at.checked_add(len as u64).filter(|end| *end <= self.head.len() as u64) {
            return self.head[at as usize..end as usize].to_vec();
        }
        let mut buf = vec![0u8; len];
        match self.file.seek(SeekFrom::Start(at)).and_then(|_| self.file.read_exact(&mut buf)) {
            Ok(()) => buf,
            Err(_) => Vec::new(),
        }
    }

    /// Exactly `len` bytes at `at`, or nothing.
    fn exactly(&mut self, at: u64, len: u64) -> Option<Vec<u8>> {
        if len > LARGEST || at.checked_add(len)? > self.len {
            return None;
        }
        let buf = self.upto(at, len as usize);
        (buf.len() as u64 == len).then_some(buf)
    }
}

/// The element that starts a buffer: its id, the size of what it holds (`None` when the file does not say) and
/// how long this heading itself is.
fn heading(buf: &[u8]) -> Option<(u32, Option<u64>, usize)> {
    let first = *buf.first()?;
    let id_len = first.leading_zeros() as usize + 1;
    if id_len > 4 {
        return None;
    }
    let id = buf.get(..id_len)?.iter().fold(0u32, |id, b| (id << 8) | *b as u32);
    let first = *buf.get(id_len)?;
    let size_len = first.leading_zeros() as usize + 1;
    if size_len > 8 {
        return None;
    }
    let rest = buf.get(id_len + 1..id_len + size_len)?;
    let size = rest.iter().fold((first as u64) & (0xFF >> size_len), |size, b| (size << 8) | *b as u64);
    // All ones: the size was not known when the file was written.
    let unknown = size == (1u64 << (7 * size_len)) - 1;
    Some((id, (!unknown).then_some(size), id_len + size_len))
}

/// The elements inside an element, one after another. Stops at the first that does not fit.
struct Children<'a>(&'a [u8]);

impl<'a> Iterator for Children<'a> {
    type Item = (u32, &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        let (id, size, head) = heading(self.0)?;
        let end = head.checked_add(usize::try_from(size?).ok()?)?;
        let body = self.0.get(head..end)?;
        self.0 = &self.0[end..];
        Some((id, body))
    }
}

fn children(buf: &[u8]) -> Children<'_> {
    Children(buf)
}

fn unsigned(body: &[u8]) -> Option<u64> {
    (body.len() <= 8).then(|| body.iter().fold(0u64, |v, b| (v << 8) | *b as u64))
}

/// A number that says its own length, as sizes and track numbers are written: the number, and how many bytes.
fn counted(buf: &[u8]) -> Option<(u64, usize)> {
    let first = *buf.first()?;
    let len = first.leading_zeros() as usize + 1;
    if len > 8 {
        return None;
    }
    let rest = buf.get(1..len)?;
    Some((rest.iter().fold((first as u64) & (0xFF >> len), |v, b| (v << 8) | *b as u64), len))
}

/// How a keyframe of an H.264 picture begins, where the index points for it: `Some(true)` with a picture that
/// starts anew (IDR), `Some(false)` with one that does not, or where there is no keyframe of this track at all,
/// `None` when it cannot be told. `nal_len` is how many bytes say the length of each unit of the stream.
fn starts_anew(src: &mut Source, cluster: u64, relative: u64, track: u64, nal_len: usize) -> Option<bool> {
    let (id, _, head) = heading(&src.upto(cluster, 12))?;
    (id == CLUSTER).then_some(())?;
    let buf = src.upto(cluster.checked_add(head as u64)?.checked_add(relative)?, LOOK + 32);
    let (id, _, head) = heading(&buf)?;
    let (block, simple) = match id {
        SIMPLE_BLOCK => (buf.get(head..)?, true),
        BLOCK_GROUP => {
            let inner = buf.get(head..)?;
            let (id, _, head) = heading(inner)?;
            (id == BLOCK).then_some(())?;
            (inner.get(head..)?, false)
        }
        _ => return None,
    };
    // A block: whose it is, when (two bytes), and a byte of flags; then the frame.
    let (number, len) = counted(block)?;
    let flags = *block.get(len + 2)?;
    if number != track || (simple && flags & 0x80 == 0) {
        return Some(false);
    }
    if flags & 0x06 != 0 {
        return None;
    }
    let frame = block.get(len + 3..)?;
    let mut at = 0;
    while let (Some(size), Some(kind)) = (frame.get(at..at + nal_len), frame.get(at + nal_len)) {
        match kind & 0x1F {
            5 => return Some(true),
            1 | 2 => return Some(false),
            _ => {}
        }
        let size = size.iter().fold(0usize, |v, b| (v << 8) | *b as usize);
        if size == 0 {
            break;
        }
        at = at.checked_add(nal_len)?.checked_add(size)?;
    }
    None
}

fn float(body: &[u8]) -> Option<f64> {
    match body.len() {
        0 => Some(0.0),
        4 => Some(f32::from_be_bytes(body.try_into().ok()?) as f64),
        8 => Some(f64::from_be_bytes(body.try_into().ok()?)),
        _ => None,
    }
}

/// Where the film's parts are in the file: what was met in front of the film itself, and what the seek head says
/// about the rest.
#[derive(Default)]
struct Places {
    /// Where an element's content starts, and its size.
    met: HashMap<u32, (u64, u64)>,
    /// Where an element starts, as the seek head has it.
    told: HashMap<u32, u64>,
}

impl Places {
    fn body(&self, src: &mut Source, id: u32) -> Option<Vec<u8>> {
        let (at, size) = match self.met.get(&id) {
            Some(place) => *place,
            None => {
                let at = *self.told.get(&id)?;
                let (found, size, head) = heading(&src.upto(at, 12))?;
                (found == id).then_some(())?;
                (at.checked_add(head as u64)?, size?)
            }
        };
        src.exactly(at, size)
    }
}

/// The keyframes of a Matroska file's picture. `stream` is the picture's place among the file's streams, as
/// ffprobe counts them. An error says in a few words why the file has none to offer.
pub fn read(path: &Path, stream: u32) -> Result<Keyframes, &'static str> {
    let mut src = Source::open(path).map_err(|_| "the file cannot be read")?;
    let (id, size, head) = heading(&src.head).ok_or("not a Matroska file")?;
    let segment = match (id, size) {
        (EBML, Some(size)) => (head as u64).checked_add(size).ok_or("not a Matroska file")?,
        _ => return Err("not a Matroska file"),
    };
    let (id, size, head) = heading(&src.upto(segment, 12)).ok_or("not a Matroska file")?;
    if id != SEGMENT {
        return Err("not a Matroska file");
    }
    // Every place in the file is counted from here.
    let start = segment + head as u64;
    let end = size.and_then(|s| start.checked_add(s)).unwrap_or(src.len).min(src.len);

    let mut places = Places::default();
    let mut at = start;
    for _ in 0..TOP_ELEMENTS {
        let Some((id, Some(size), head)) = heading(&src.upto(at, 12)) else { break };
        if id == CLUSTER {
            break;
        }
        let body = at + head as u64;
        if matches!(id, SEEK_HEAD | INFO | TRACKS | CUES) && !places.met.contains_key(&id) {
            places.met.insert(id, (body, size));
            if id == SEEK_HEAD {
                for (_, seek) in src.exactly(body, size).iter().flat_map(|b| children(b)).filter(|(id, _)| *id == SEEK) {
                    let field = |id: u32| children(seek).find(|(i, _)| *i == id).and_then(|(_, b)| unsigned(b));
                    if let (Some(id), Some(position)) = (field(SEEK_ID), field(SEEK_POSITION)) {
                        if let (Ok(id), Some(at)) = (u32::try_from(id), start.checked_add(position)) {
                            places.told.entry(id).or_insert(at);
                        }
                    }
                }
            }
        }
        at = match body.checked_add(size) {
            Some(next) if next < end => next,
            _ => break,
        };
    }

    let tracks = places.body(&mut src, TRACKS).ok_or("the file does not list its tracks")?;
    let cues = places.body(&mut src, CUES).ok_or("the file has no index of its keyframes")?;
    // Nanoseconds in one tick of the file's clock.
    let scale = match places.body(&mut src, INFO) {
        Some(info) => children(&info).find(|(id, _)| *id == TIMESTAMP_SCALE).and_then(|(_, b)| unsigned(b)).unwrap_or(1_000_000),
        None => 1_000_000,
    };
    if scale == 0 || scale % 1000 != 0 {
        // ffmpeg counts in microseconds: a finer clock could not be told to it exactly.
        return Err("the file's clock is finer than a microsecond");
    }
    let micros = (scale / 1000) as i64;

    // (number, type, own scale, how its frames can be looked at) of every track, in the order of the file, which
    // is the order of ffprobe's streams. Frames can be looked at when they are H.264 as Matroska keeps it, stored
    // as they are: the number is how many bytes say the length of each unit.
    let listed: Vec<(u64, u64, f64, Option<usize>)> = children(&tracks)
        .filter(|(id, _)| *id == TRACK_ENTRY)
        .filter_map(|(_, entry)| {
            let field = |id: u32| children(entry).find(|(i, _)| *i == id).map(|(_, b)| b);
            let scale = field(TRACK_TIMESTAMP_SCALE).map_or(Some(1.0), float)?;
            let plain_h264 = field(CODEC_ID) == Some(b"V_MPEG4/ISO/AVC") && field(CONTENT_ENCODINGS).is_none();
            let nal_len = field(CODEC_PRIVATE).and_then(|avcc| avcc.get(4)).filter(|_| plain_h264).map(|b| (b & 3) as usize + 1);
            Some((unsigned(field(TRACK_NUMBER)?)?, unsigned(field(TRACK_TYPE)?)?, scale, nal_len))
        })
        .collect();
    let pictures: Vec<&(u64, u64, f64, Option<usize>)> = listed.iter().filter(|t| t.1 == VIDEO).collect();
    let &(number, _, own_scale, nal_len) = match listed.get(stream as usize) {
        Some(track) if track.1 == VIDEO => track,
        // The streams were counted differently (a track ffprobe does not show): with one picture there is no doubt.
        _ if pictures.len() == 1 => pictures[0],
        _ => return Err("the picture's track was not found in the file"),
    };
    if own_scale != 1.0 {
        return Err("the picture's track has a clock of its own");
    }

    // When each keyframe is, and where: its cluster, and how far into the cluster.
    let mut found: Vec<(i64, Option<(u64, u64)>)> = children(&cues)
        .filter(|(id, _)| *id == CUE_POINT)
        .filter_map(|(_, point)| {
            let ours = children(point)
                .filter(|(id, _)| *id == CUE_TRACK_POSITIONS)
                .find(|(_, p)| children(p).any(|(id, b)| id == CUE_TRACK && unsigned(b) == Some(number)))?
                .1;
            let field = |id: u32| children(ours).find(|(i, _)| *i == id).and_then(|(_, b)| unsigned(b));
            let place = field(CUE_CLUSTER_POSITION).and_then(|c| start.checked_add(c)).zip(field(CUE_RELATIVE_POSITION));
            let time = children(point).find(|(id, _)| *id == CUE_TIME).and_then(|(_, b)| unsigned(b))?;
            Some((i64::try_from(time).ok()?.checked_mul(micros)?, place))
        })
        .collect();
    found.sort_unstable_by_key(|(time, _)| *time);
    found.dedup_by_key(|(time, _)| *time);
    if found.is_empty() {
        return Err("the file's index does not cover the picture");
    }

    let mut clean = None;
    if let Some(nal_len) = nal_len {
        // A dozen of them, spread over the film from its first to its last.
        let looks = LOOKED_AT.min(found.len());
        for n in 0..looks {
            let Some((cluster, relative)) = found[n * (found.len() - 1) / (looks - 1).max(1)].1 else { continue };
            match starts_anew(&mut src, cluster, relative, number, nal_len) {
                Some(true) => clean = Some(true),
                Some(false) => {
                    clean = Some(false);
                    break;
                }
                None => {}
            }
        }
    }
    Ok(Keyframes { times: found.into_iter().map(|(time, _)| time).collect(), clean })
}

struct Known {
    len: u64,
    changed: Option<SystemTime>,
    stream: u32,
    found: Option<Arc<Keyframes>>,
    used: Instant,
}

/// The keyframes of the films played lately, so that asking again for another sound track, or seeking, reads
/// nothing. A file that changed is read again.
#[derive(Default)]
pub struct Index {
    known: Mutex<HashMap<PathBuf, Known>>,
}

impl Index {
    /// The keyframes of a film's picture, or `None` when its file has no index of them. Reads the file the first
    /// time: call it where a wait is allowed.
    pub fn of(&self, path: &Path, stream: u32) -> Option<Arc<Keyframes>> {
        let meta = std::fs::metadata(path).ok()?;
        let (len, changed) = (meta.len(), meta.modified().ok());
        if let Some(k) = self.known.lock().unwrap().get_mut(path) {
            if k.len == len && k.changed == changed && k.stream == stream {
                k.used = Instant::now();
                return k.found.clone();
            }
        }
        let found = match read(path, stream) {
            Ok(keyframes) => Some(Arc::new(keyframes)),
            Err(why) => {
                tracing::debug!("{}: {why}; its picture cannot be passed on untouched", path.display());
                None
            }
        };
        let mut known = self.known.lock().unwrap();
        if known.len() >= REMEMBERED {
            if let Some(oldest) = known.iter().min_by_key(|(_, k)| k.used).map(|(p, _)| p.clone()) {
                known.remove(&oldest);
            }
        }
        known.insert(path.to_path_buf(), Known { len, changed, stream, found: found.clone(), used: Instant::now() });
        found
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    /// An element: its id, a size of the given width, and what it holds.
    fn element(id: u32, body: &[u8], size_len: usize) -> Vec<u8> {
        let mut out: Vec<u8> = id.to_be_bytes().iter().copied().skip_while(|b| *b == 0).collect();
        let marked = (body.len() as u64) | (1u64 << (7 * size_len));
        out.extend_from_slice(&marked.to_be_bytes()[8 - size_len..]);
        out.extend_from_slice(body);
        out
    }
    fn el(id: u32, body: &[u8]) -> Vec<u8> {
        element(id, body, if body.len() < 127 { 1 } else { 4 })
    }
    fn number(id: u32, v: u64) -> Vec<u8> {
        let bytes: Vec<u8> = v.to_be_bytes().iter().copied().skip_while(|b| *b == 0).collect();
        el(id, if bytes.is_empty() { &[0] } else { &bytes })
    }
    fn track(number_: u64, kind: u64) -> Vec<u8> {
        el(TRACK_ENTRY, &[number(TRACK_NUMBER, number_), number(TRACK_TYPE, kind)].concat())
    }
    fn cue(time: u64, tracks: &[u64]) -> Vec<u8> {
        let positions: Vec<u8> =
            tracks.iter().flat_map(|t| el(CUE_TRACK_POSITIONS, &[number(CUE_TRACK, *t), number(0xF1, 4096)].concat())).collect();
        el(CUE_POINT, &[number(CUE_TIME, time), positions].concat())
    }

    /// A small Matroska file as the usual tools lay it out: a seek head, the film's details and tracks, the film
    /// itself, and the cues behind it. `scale` is the clock, `cues` the index; `front` puts the cues in front of
    /// the film instead, and `told` decides whether the seek head says where they are.
    pub(crate) fn matroska(scale: u64, tracks: &[u8], cues: &[u8], front: bool, told: bool) -> Vec<u8> {
        let info = el(INFO, &number(TIMESTAMP_SCALE, scale));
        let tracks = el(TRACKS, tracks);
        let cues = el(CUES, cues);
        // The film: two clusters of filler, large enough that the cues behind them are not in the first read.
        let film = [element(CLUSTER, &vec![0x55; 70_000], 4), element(CLUSTER, &vec![0x66; 5_000], 4)].concat();
        let seek = |id: u32, at: usize| {
            el(SEEK, &[el(SEEK_ID, &id.to_be_bytes()), element(SEEK_POSITION, &(at as u32).to_be_bytes(), 1)].concat())
        };
        // The seek head has a fixed size, so the places it names can be worked out before it is written.
        let head_len = el(SEEK_HEAD, &[seek(INFO, 0), seek(TRACKS, 0), seek(CUES, 0)].concat()).len();
        let void = el(0xEC, &[0; 20]);
        let info_at = head_len + void.len();
        let tracks_at = info_at + info.len();
        let cues_at = if front { tracks_at + tracks.len() } else { tracks_at + tracks.len() + film.len() };
        let mut entries = [seek(INFO, info_at), seek(TRACKS, tracks_at)].concat();
        entries.extend(if told { seek(CUES, cues_at) } else { seek(0x1254_C367, cues_at) });
        let mut body = [el(SEEK_HEAD, &entries), void, info, tracks].concat();
        if front {
            body.extend(&cues);
        }
        body.extend(&film);
        if !front {
            body.extend(&cues);
        }
        let header = el(EBML, &el(0x4282, b"matroska"));
        [header, element(SEGMENT, &body, 8)].concat()
    }

    pub(crate) fn file_of(bytes: &[u8]) -> tempfile::NamedTempFile {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(bytes).unwrap();
        f.flush().unwrap();
        f
    }

    fn usual_tracks() -> Vec<u8> {
        [track(1, 1), track(2, 2), track(3, 17)].concat()
    }

    /// Only when the keyframes are.
    fn times(path: &Path, stream: u32) -> Result<Vec<i64>, &'static str> {
        read(path, stream).map(|found| found.times)
    }

    #[test]
    fn keyframes_are_read_from_the_cues_behind_the_film() {
        let cues = [cue(0, &[1]), cue(5214, &[1]), cue(5300, &[3]), cue(12513, &[1, 3]), cue(12513, &[1])].concat();
        let f = file_of(&matroska(1_000_000, &usual_tracks(), &cues, false, true));
        // Only the picture's cues count, once each, in microseconds.
        assert_eq!(times(f.path(), 0), Ok(vec![0, 5_214_000, 12_513_000]));
        // In front of the film they are found without being told where.
        let f = file_of(&matroska(1_000_000, &usual_tracks(), &cues, true, false));
        assert_eq!(times(f.path(), 0), Ok(vec![0, 5_214_000, 12_513_000]));
    }

    #[test]
    fn the_clock_of_the_file_is_honoured() {
        let cues = [cue(0, &[1]), cue(52_140, &[1])].concat();
        let f = file_of(&matroska(100_000, &usual_tracks(), &cues, false, true));
        assert_eq!(times(f.path(), 0), Ok(vec![0, 5_214_000]));
        let f = file_of(&matroska(1_000_500, &usual_tracks(), &cues, false, true));
        assert_eq!(times(f.path(), 0), Err("the file's clock is finer than a microsecond"));
    }

    #[test]
    fn the_picture_is_found_among_the_tracks() {
        let cues = [cue(0, &[2]), cue(1000, &[2]), cue(1500, &[1])].concat();
        // The sound comes first in this file: ffprobe's second stream is the picture.
        let tracks = [track(1, 2), track(2, 1)].concat();
        let f = file_of(&matroska(1_000_000, &tracks, &cues, false, true));
        assert_eq!(times(f.path(), 1), Ok(vec![0, 1_000_000]));
        // Counted wrongly, the only picture there is still is the one.
        assert_eq!(times(f.path(), 0), Ok(vec![0, 1_000_000]));
        // With two pictures, a wrong count is not guessed at.
        let tracks = [track(1, 2), track(2, 1), track(3, 1)].concat();
        let f = file_of(&matroska(1_000_000, &tracks, &cues, false, true));
        assert_eq!(times(f.path(), 0), Err("the picture's track was not found in the file"));
        assert_eq!(times(f.path(), 1), Ok(vec![0, 1_000_000]));
        // A track with a clock of its own is left alone.
        let scaled =
            el(TRACK_ENTRY, &[number(TRACK_NUMBER, 2), number(TRACK_TYPE, 1), el(TRACK_TIMESTAMP_SCALE, &1.5f32.to_be_bytes())].concat());
        let f = file_of(&matroska(1_000_000, &[track(1, 2), scaled].concat(), &cues, false, true));
        assert_eq!(times(f.path(), 1), Err("the picture's track has a clock of its own"));
    }

    #[test]
    fn files_without_a_usable_index_say_so() {
        let f = file_of(&matroska(1_000_000, &usual_tracks(), &cue(0, &[1]), false, false));
        assert_eq!(times(f.path(), 0), Err("the file has no index of its keyframes"));
        let f = file_of(&matroska(1_000_000, &usual_tracks(), &cue(0, &[2]), false, true));
        assert_eq!(times(f.path(), 0), Err("the file's index does not cover the picture"));
        let f = file_of(b"\x00\x00\x00\x20ftypisom\x00\x00\x02\x00isomiso2avc1mp41");
        assert_eq!(times(f.path(), 0), Err("not a Matroska file"));
        let f = file_of(b"");
        assert_eq!(times(f.path(), 0), Err("not a Matroska file"));
        assert_eq!(times(Path::new("/no/such/film.mkv"), 0), Err("the file cannot be read"));
    }

    #[test]
    fn a_damaged_file_is_never_a_reason_to_stop() {
        let cues = [cue(0, &[1]), cue(5214, &[1]), cue(12513, &[1])].concat();
        let whole = matroska(1_000_000, &usual_tracks(), &cues, false, true);
        // Cut short anywhere, or with any one byte changed, it gives an answer or a reason, and comes back.
        for cut in (0..whole.len()).step_by(997).chain([1, 5, 40, 41, 52, 60, 100, 200]) {
            let _ = read(file_of(&whole[..cut.min(whole.len())]).path(), 0);
        }
        for at in (0..400).chain((whole.len() - 120)..whole.len()) {
            for with in [0x00, 0xFF, 0x80, 0x01] {
                let mut bent = whole.clone();
                bent[at] = with;
                let _ = read(file_of(&bent).path(), 0);
            }
        }
        // Sizes that reach past the end of everything.
        assert_eq!(heading(&[0x1A, 0x45, 0xDF, 0xA3, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]), Some((EBML, None, 12)));
        assert_eq!(heading(&[0xEC, 0x82]), Some((0xEC, Some(2), 2)));
        assert_eq!(heading(&[0xEC]), None);
        assert_eq!(heading(&[0x00, 0x00]), None);
        assert_eq!(children(&[0xEC, 0x85, 1, 2]).count(), 0);
    }

    #[test]
    fn the_index_is_read_once_and_again_when_the_file_changes() {
        let cues = [cue(0, &[1]), cue(5214, &[1])].concat();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("film.mkv");
        std::fs::write(&path, matroska(1_000_000, &usual_tracks(), &cues, false, true)).unwrap();
        let index = Index::default();
        let first = index.of(&path, 0).unwrap();
        assert_eq!((&first.times[..], first.clean), (&[0, 5_214_000][..], None), "cues that do not say where the frames are");
        assert!(Arc::ptr_eq(&first, &index.of(&path, 0).unwrap()), "the second answer is the remembered one");
        let longer = [cues, cue(9000, &[1])].concat();
        std::fs::write(&path, matroska(1_000_000, &usual_tracks(), &longer, false, true)).unwrap();
        assert_eq!(index.of(&path, 0).unwrap().times, [0, 5_214_000, 9_000_000]);
        // A file without an index is remembered as one too.
        let bare = dir.path().join("bare.mkv");
        std::fs::write(&bare, matroska(1_000_000, &usual_tracks(), &cue(0, &[1]), false, false)).unwrap();
        assert!(index.of(&bare, 0).is_none() && index.of(&bare, 0).is_none());
        assert!(index.of(Path::new("/no/such/film.mkv"), 0).is_none());
    }

    const AUD: &[u8] = &[0x09, 0xF0];
    const SEI: &[u8] = &[0x06, 0x06, 0x01, 0xA4, 0x80];
    const SPS: &[u8] = &[0x67, 0x64, 0x00, 0x29, 0xAC, 0xD9];
    const PPS: &[u8] = &[0x68, 0xEB, 0xE3, 0xCB];
    const IDR: &[u8] = &[0x65, 0x88, 0x84, 0x00, 0x33, 0xFF];
    const SLICE: &[u8] = &[0x41, 0x9A, 0x24, 0x6C, 0x41, 0x7F];

    /// A frame of H.264 as Matroska keeps it: each unit with its length in front, in `len` bytes.
    fn frame(units: &[&[u8]], len: usize) -> Vec<u8> {
        units.iter().flat_map(|u| [&(u.len() as u32).to_be_bytes()[4 - len..], u].concat()).collect()
    }

    /// What a keyframe of the film is made of, for `film`.
    struct Shot {
        ms: u64,
        frame: Vec<u8>,
        /// Marked as a keyframe in its block, as the index says it is.
        key: bool,
        /// Written the long way, as a group with one block in it.
        group: bool,
        /// The index says how far into the cluster it is.
        placed: bool,
    }

    fn shot(ms: u64, units: &[&[u8]]) -> Shot {
        Shot { ms, frame: frame(units, 4), key: true, group: false, placed: true }
    }

    /// A Matroska file with a real film in it: a cluster for every keyframe, with sound in front of the picture
    /// as muxers write it, and cues that say where each keyframe is. `private` is the picture's codec id and
    /// what else its track says.
    fn film(shots: &[Shot], private: &[u8]) -> Vec<u8> {
        let info = el(INFO, &number(TIMESTAMP_SCALE, 1_000_000));
        let picture = el(TRACK_ENTRY, &[number(TRACK_NUMBER, 1), number(TRACK_TYPE, 1), private.to_vec()].concat());
        let tracks = el(TRACKS, &[picture, track(2, 2)].concat());
        let seek = |id: u32, at: usize| {
            el(SEEK, &[el(SEEK_ID, &id.to_be_bytes()), element(SEEK_POSITION, &(at as u32).to_be_bytes(), 1)].concat())
        };
        let head_len = el(SEEK_HEAD, &[seek(INFO, 0), seek(TRACKS, 0), seek(CUES, 0)].concat()).len();
        let front = head_len + info.len() + tracks.len();
        let (mut clusters, mut cues) = (Vec::new(), Vec::new());
        for s in shots {
            let sound = element(SIMPLE_BLOCK, &[&[0x82, 0, 0, 0x80][..], &[0xAA; 300]].concat(), 2);
            let block = [&[0x81, 0, 0, if s.key { 0x80 } else { 0 }][..], &s.frame].concat();
            let picture = if s.group { el(BLOCK_GROUP, &element(BLOCK, &block, 2)) } else { element(SIMPLE_BLOCK, &block, 2) };
            let time = number(0xE7, s.ms);
            let mut place = number(CUE_CLUSTER_POSITION, (front + clusters.len()) as u64);
            if s.placed {
                place.extend(number(CUE_RELATIVE_POSITION, (time.len() + sound.len()) as u64));
            }
            cues.extend(el(
                CUE_POINT,
                &[number(CUE_TIME, s.ms), el(CUE_TRACK_POSITIONS, &[number(CUE_TRACK, 1), place].concat())].concat(),
            ));
            clusters.extend(element(
                CLUSTER,
                &[time, sound, picture, element(SIMPLE_BLOCK, &[&[0x81, 0, 40, 0][..], &frame(&[SLICE], 4)].concat(), 2)].concat(),
                4,
            ));
        }
        let entries = [seek(INFO, head_len), seek(TRACKS, head_len + info.len()), seek(CUES, front + clusters.len())].concat();
        let body = [el(SEEK_HEAD, &entries), info, tracks, clusters, el(CUES, &cues)].concat();
        [el(EBML, &el(0x4282, b"matroska")), element(SEGMENT, &body, 8)].concat()
    }

    /// The picture's track says it is H.264, with units whose length takes `len` bytes.
    fn h264(len: u8) -> Vec<u8> {
        [el(CODEC_ID, b"V_MPEG4/ISO/AVC"), el(CODEC_PRIVATE, &[1, 0x64, 0x00, 0x29, 0xFC | (len - 1), 0xE1])].concat()
    }

    fn clean(shots: &[Shot], private: &[u8]) -> Option<bool> {
        let found = read(file_of(&film(shots, private)).path(), 0).unwrap();
        assert_eq!(found.times, shots.iter().map(|s| s.ms as i64 * 1000).collect::<Vec<_>>());
        found.clean
    }

    #[test]
    fn keyframes_are_looked_at_to_see_whether_a_decoder_can_start_there() {
        // As encoders usually write them, and as a disc has them, with everything a decoder needs in front.
        let usual = || vec![shot(0, &[SEI, IDR]), shot(5214, &[IDR]), shot(12513, &[AUD, SPS, PPS, SEI, IDR]), shot(14348, &[IDR])];
        assert_eq!(clean(&usual(), &h264(4)), Some(true));
        // One keyframe whose neighbours lean on what came before it is enough to say no.
        let mut open = usual();
        open[2] = shot(12513, &[AUD, SPS, PPS, SEI, SLICE]);
        assert_eq!(clean(&open, &h264(4)), Some(false));
        open[2] = shot(12513, &[SEI, SLICE]);
        assert_eq!(clean(&open, &h264(4)), Some(false));
        // So is an index that names a frame that is no keyframe at all.
        let mut lying = usual();
        lying[1].key = false;
        assert_eq!(clean(&lying, &h264(4)), Some(false));
        // The long way of writing a block is read as well.
        let mut grouped = usual();
        grouped[3].group = true;
        assert_eq!(clean(&grouped, &h264(4)), Some(true));
        grouped[3].frame = frame(&[SLICE], 4);
        assert_eq!(clean(&grouped, &h264(4)), Some(false));
        // Lengths of two bytes, as the track says.
        let short: Vec<Shot> = [0, 4000, 8000].iter().map(|ms| Shot { frame: frame(&[SEI, IDR], 2), ..shot(*ms, &[]) }).collect();
        assert_eq!(clean(&short, &h264(2)), Some(true));
        // Of a long film a dozen are looked at, the first and the last among them.
        let mut long: Vec<Shot> = (0..500).map(|n| shot(n * 4000, &[IDR])).collect();
        assert_eq!(clean(&long, &h264(4)), Some(true));
        long[499] = shot(499 * 4000, &[SLICE]);
        assert_eq!(clean(&long, &h264(4)), Some(false));
    }

    #[test]
    fn what_cannot_be_looked_at_is_left_open() {
        let usual = || vec![shot(0, &[SEI, IDR]), shot(5214, &[SLICE]), shot(12513, &[IDR])];
        // Another kind of picture, a track stored packed, or one that does not say how long its units are.
        assert_eq!(clean(&usual(), &el(CODEC_ID, b"V_MPEGH/ISO/HEVC")), None);
        assert_eq!(clean(&usual(), &[h264(4), el(CONTENT_ENCODINGS, &[0; 8])].concat()), None);
        assert_eq!(clean(&usual(), &el(CODEC_ID, b"V_MPEG4/ISO/AVC")), None);
        // An index that does not say where in its cluster a keyframe is.
        let mut unplaced = usual();
        unplaced.iter_mut().for_each(|s| s.placed = false);
        assert_eq!(clean(&unplaced, &h264(4)), None);
        // A note from the encoder so long that the picture behind it is not reached.
        let note = [&[0x06, 0x05][..], &[0x20; 3000]].concat();
        assert_eq!(clean(&[shot(0, &[&note, SLICE]), shot(4000, &[&note, SLICE])], &h264(4)), None);
        // Frames that are not what the track says they are.
        assert_eq!(
            clean(&[Shot { frame: vec![0xFF; 64], ..shot(0, &[]) }, Shot { frame: vec![0; 64], ..shot(4000, &[]) }], &h264(4)),
            None
        );
    }
}
