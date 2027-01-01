//! Subtitles as WebVTT: sidecar files (any common text encoding) and text
//! tracks embedded in the video. Results are cached on disk.

use crate::config::Config;
use crate::error::{AppError, Result};
use crate::util::sha256_hex;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

/// Decodes subtitle bytes: BOM first, then UTF-8, then a statistical guess
/// (which is what makes Windows-1251 files work).
pub fn decode_text(bytes: &[u8]) -> String {
    if let Some((enc, bom_len)) = encoding_rs::Encoding::for_bom(bytes) {
        return enc.decode_without_bom_handling(&bytes[bom_len..]).0.into_owned();
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    let mut detector = chardetng::EncodingDetector::new();
    detector.feed(bytes, true);
    detector.guess(None, true).decode(bytes).0.into_owned()
}

/// The language subtitles are written in, as far as their text tells: by the
/// letters (Cyrillic, Greek, kana…), or English by its commonest words. Any
/// other language in Latin letters stays unnamed: a wrong name is worse than none.
pub fn language_of_text(text: &str) -> Option<&'static str> {
    // In an .ass file only what is spoken counts, not the styles and fonts around it.
    let ass = text.contains("\nDialogue:") || text.starts_with("Dialogue:");
    let spoken: String = text
        .lines()
        .filter_map(|line| match (ass, line.strip_prefix("Dialogue:")) {
            (true, Some(rest)) => rest.splitn(10, ',').nth(9),
            (true, None) => None,
            (false, _) => Some(line),
        })
        .collect::<Vec<_>>()
        .join("\n");
    // Markup is not speech: <i>, {\an8}.
    let mut plain = String::with_capacity(spoken.len());
    let mut depth = 0;
    for c in spoken.chars() {
        match c {
            '<' | '{' => depth += 1,
            '>' | '}' => depth = (depth - 1i32).max(0),
            _ if depth == 0 => plain.push(c),
            _ => {}
        }
    }
    let words: Vec<String> =
        plain.split(|c: char| !(c.is_alphabetic() || c == '\'')).filter(|w| !w.is_empty()).map(str::to_lowercase).collect();
    if words.len() < 12 {
        return None;
    }
    let latin = |c: char| (c as u32) < 0x250;
    let letters = words.iter().flat_map(|w| w.chars()).filter(|c| c.is_alphabetic());
    let (in_latin, all) = letters.fold((0usize, 0usize), |(l, n), c| (l + usize::from(latin(c)), n + 1));
    if in_latin * 5 < all * 2 {
        // Mostly not Latin letters: the alphabet says which language.
        return crate::lang::of_script(&plain);
    }
    if in_latin * 5 < all * 4 {
        return None;
    }
    const ENGLISH: &[&str] = &[
        "the", "you", "and", "that", "what", "this", "with", "have", "your", "they", "there", "know", "just", "don't", "i'm", "it's",
        "not", "are", "here", "about",
    ];
    let english = words.iter().filter(|w| ENGLISH.contains(&w.as_str())).count();
    (english * 12 >= words.len()).then_some("en")
}

/// Reads the start of a subtitle file and says which language it is in, if that can be told.
pub fn guess_language(path: &Path) -> Option<&'static str> {
    use std::io::Read;
    const START: usize = 32 * 1024;
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(START as u64).read_to_end(&mut bytes).ok()?;
    if bytes.len() == START {
        // Cut where a line ends, so no letter is cut in half.
        let end = bytes.iter().rposition(|b| *b == b'\n')?;
        bytes.truncate(end);
    }
    language_of_text(&decode_text(&bytes))
}

fn cache_path(cfg: &Config, key: &str, ext: &str) -> PathBuf {
    cfg.cache_dir().join("subs").join(format!("{}.{ext}", &sha256_hex(key.as_bytes())[..32]))
}

async fn ffmpeg_to_vtt(cfg: &Config, input_args: &[&str], timeout: Duration) -> Result<Vec<u8>> {
    let mut cmd = tokio::process::Command::new(&cfg.ffmpeg);
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"])
        .args(input_args)
        .args(["-f", "webvtt", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let out = tokio::time::timeout(timeout, crate::os::output(&mut cmd))
        .await
        .map_err(|_| AppError::unavailable("subtitle conversion timed out"))??;
    if !out.status.success() || out.stdout.is_empty() {
        let msg = String::from_utf8_lossy(&out.stderr);
        return Err(AppError::unavailable(format!("subtitle conversion failed: {}", msg.lines().last().unwrap_or("no output"))));
    }
    Ok(out.stdout)
}

async fn cached(path: &Path) -> Option<Vec<u8>> {
    tokio::fs::read(path).await.ok().filter(|b| !b.is_empty())
}

async fn store(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        let _ = tokio::fs::create_dir_all(parent).await;
    }
    let tmp = path.with_extension(format!("tmp{}", crate::util::random_hex(4)));
    if tokio::fs::write(&tmp, bytes).await.is_ok() {
        let _ = tokio::fs::rename(&tmp, path).await;
    }
}

/// The most a subtitle file beside a film may be.
pub const SIDECAR_MOST: u64 = 32 * 1024 * 1024;

/// A subtitle file next to the video, converted to WebVTT.
pub async fn sidecar_vtt(cfg: &Config, path: &Path) -> Result<Vec<u8>> {
    let meta = tokio::fs::metadata(path).await.map_err(|_| AppError::not_found("subtitle file is gone"))?;
    if meta.len() > SIDECAR_MOST {
        return Err(AppError::bad("subtitle file is too large"));
    }
    let (mtime, len) = (crate::util::mtime_of(&meta), meta.len());
    sidecar_vtt_of(cfg, path, mtime, len, || async { Ok(tokio::fs::read(path).await?) }).await
}

/// The same of a subtitle file whose bytes `read` gives when they are needed: one kept with a storage service,
/// which is `len` bytes and was last changed at `mtime` as the service listed it.
pub async fn sidecar_vtt_of<R, F>(cfg: &Config, path: &Path, mtime: i64, len: u64, read: R) -> Result<Vec<u8>>
where
    R: FnOnce() -> F,
    F: std::future::Future<Output = Result<Vec<u8>>>,
{
    let out = cache_path(cfg, &format!("side|{}|{mtime}|{len}", path.display()), "vtt");
    if let Some(bytes) = cached(&out).await {
        return Ok(bytes);
    }
    let text = decode_text(&read().await?);
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let vtt = if ext == "vtt" && text.trim_start().starts_with("WEBVTT") {
        text.into_bytes()
    } else {
        // Hand ffmpeg a clean UTF-8 copy so it never has to guess the charset.
        let utf8 = out.with_extension(format!("src.{ext}"));
        if let Some(parent) = utf8.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        tokio::fs::write(&utf8, text.as_bytes()).await?;
        let result = ffmpeg_to_vtt(cfg, &["-i", &crate::util::path_str(&utf8)], Duration::from_secs(60)).await;
        let _ = tokio::fs::remove_file(&utf8).await;
        result?
    };
    store(&out, &vtt).await;
    Ok(vtt)
}

/// A text subtitle stream inside the video container, converted to WebVTT.
/// Films whose subtitles are being read out of the whole file now: one pass a film at a time.
static PASSES: LazyLock<std::sync::Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> = LazyLock::new(Default::default);

/// A text subtitle track inside a film, as WebVTT. `text_streams` are all the film's text subtitle tracks: when the
/// whole film has to be read for one of them, the others are read out in the same pass.
///
/// `stored` is what a film kept with a storage service was when last listed (see `cloud`): such a film is read
/// through the server, all of it, since its own index cannot be looked into from here.
pub async fn embedded_vtt(
    cfg: &Config,
    video: &Path,
    stored: Option<crate::cloud::Stamp>,
    stream_index: u32,
    text_streams: &[u32],
) -> Result<Vec<u8>> {
    let (mtime, len) = match stored {
        Some(stamp) => (stamp.mtime, stamp.size),
        None => {
            let meta = tokio::fs::metadata(video).await.map_err(|_| AppError::not_found("video file is gone"))?;
            (crate::util::mtime_of(&meta), meta.len())
        }
    };
    let kept = |index: u32| cache_path(cfg, &format!("emb|{}|{mtime}|{len}|{index}", video.display()), "vtt");
    let out = kept(stream_index);
    if let Some(bytes) = cached(&out).await {
        return Ok(bytes);
    }
    // Where the film's own index says where each line is, as Matroska files made by mkvmerge or ffmpeg do: two
    // small reads a line, seconds in all, where reading them out of the whole file takes minutes for a large film
    // on a network drive.
    let path = video.to_path_buf();
    if stored.is_none() {
        match tokio::task::spawn_blocking(move || crate::media::keyframes::subtitles(&path, stream_index)).await {
            Ok(Ok(vtt)) => {
                let bytes = vtt.into_bytes();
                store(&out, &bytes).await;
                return Ok(bytes);
            }
            Ok(Err(why)) => tracing::info!("{}: subtitles {stream_index} are read out of the whole film ({why})", video.display()),
            Err(_) => {}
        }
    }
    // Reading them out means reading the whole film, which takes minutes for a large one on a network drive: it is
    // done once for every text track the film has, and one pass at a time, so that a second track asked for meanwhile
    // waits for the same pass rather than reading the film again.
    let gate = PASSES.lock().unwrap().entry(video.to_path_buf()).or_default().clone();
    let _pass = gate.lock().await;
    if let Some(bytes) = cached(&out).await {
        return Ok(bytes);
    }
    let mut wanted: Vec<u32> = text_streams.iter().copied().chain([stream_index]).collect();
    wanted.sort_unstable();
    wanted.dedup();
    let mut todo = Vec::new();
    for index in wanted {
        if cached(&kept(index)).await.is_none() {
            todo.push(index);
        }
    }
    // Ten minutes, or longer for a film so large that it cannot be read in ten at 20 MB/s.
    let timeout = Duration::from_secs(600.max(len / (20 * 1024 * 1024)));
    let made = match tracks_to_vtt(cfg, video, &todo, timeout).await {
        Ok(made) => made,
        // A track ffmpeg cannot turn into WebVTT spoils a pass for all of them: the one asked for is read alone.
        Err(_) if todo.len() > 1 => tracks_to_vtt(cfg, video, &[stream_index], timeout).await?,
        Err(e) => return Err(e),
    };
    for (index, bytes) in made {
        store(&kept(index), &bytes).await;
    }
    cached(&out).await.ok_or_else(|| AppError::unavailable("subtitle conversion failed: the track gave no lines"))
}

/// Text subtitle tracks of a film, read out of it in one pass, each as WebVTT.
async fn tracks_to_vtt(cfg: &Config, video: &Path, tracks: &[u32], timeout: Duration) -> Result<Vec<(u32, Vec<u8>)>> {
    let dir = cfg.cache_dir().join("subs").join(format!("pass-{}", crate::util::random_hex(6)));
    tokio::fs::create_dir_all(&dir).await?;
    let mut cmd = tokio::process::Command::new(&cfg.ffmpeg);
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
    // A film kept with a storage service is read through the server.
    match crate::cloud::input(video) {
        Some((before, address)) => cmd.args(before).arg("-i").arg(address),
        None => cmd.arg("-i").arg(video),
    };
    for index in tracks {
        cmd.args(["-map", &format!("0:{index}"), "-f", "webvtt"]).arg(dir.join(format!("{index}.vtt")));
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).kill_on_drop(true);
    let ran = tokio::time::timeout(timeout, crate::os::output(&mut cmd)).await;
    let mut made = Vec::new();
    for index in tracks {
        if let Some(bytes) = cached(&dir.join(format!("{index}.vtt"))).await {
            made.push((*index, bytes));
        }
    }
    let _ = tokio::fs::remove_dir_all(&dir).await;
    let out = ran.map_err(|_| AppError::unavailable("subtitle conversion timed out"))??;
    if !out.status.success() || made.is_empty() {
        let msg = String::from_utf8_lossy(&out.stderr);
        let last = msg.lines().last().unwrap_or("no output");
        // Where the server reads a film kept with a storage service is nobody's to see.
        let last = if crate::cloud::is_cloud(video) { crate::live::addresses_as(last, "the film's address") } else { last.to_string() };
        return Err(AppError::unavailable(format!("subtitle conversion failed: {last}")));
    }
    Ok(made)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_common_encodings() {
        assert_eq!(decode_text("Привет".as_bytes()), "Привет");
        // Windows-1251, as found in most older Russian subtitle files.
        let (cp1251, _, _) = encoding_rs::WINDOWS_1251.encode("Привет, как дела? Это субтитры в старой кодировке.");
        assert_eq!(decode_text(&cp1251), "Привет, как дела? Это субтитры в старой кодировке.");
        // UTF-16 LE with BOM.
        let mut utf16 = vec![0xFF, 0xFE];
        for u in "Hi там".encode_utf16() {
            utf16.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(decode_text(&utf16), "Hi там");
        // UTF-8 with BOM.
        assert_eq!(decode_text(b"\xEF\xBB\xBFhello"), "hello");
    }

    #[test]
    fn the_text_tells_the_language() {
        let ru = "1\n00:00:01,000 --> 00:00:04,000\nВы гангстеры?\n\n2\n00:00:05,000 --> 00:00:08,000\n<i>Нет, мы русские.</i>\n\n3\n\
                  00:00:09,000 --> 00:00:12,000\nВ чём сила, брат? Сила в правде, у кого правда, тот и сильней.\n";
        assert_eq!(language_of_text(ru), Some("ru"));
        let en = "1\n00:00:01,000 --> 00:00:04,000\nWake up, Neo...\n\n2\n00:00:05,000 --> 00:00:08,000\nThe Matrix has you.\n\n3\n\
                  00:00:20,000 --> 00:00:24,000\nFollow the white rabbit. I know what you are thinking, and that is not the answer.\n";
        assert_eq!(language_of_text(en), Some("en"));
        let de = "1\n00:00:01,000 --> 00:00:04,000\nWach auf, Neo. Die Matrix hat dich. Folge dem weißen Kaninchen, und du wirst sehen, was ich meine.\n\
                  Ich weiß nicht, wovon du sprichst, aber es ist mir auch egal.\n";
        assert_eq!(language_of_text(de), None, "Latin letters that are not English stay unnamed");
        let uk =
            "1\n00:00:01,000 --> 00:00:04,000\nЩо ти робиш? Я не знаю, що тобі сказати. Це дуже дивна історія, і її ніхто не зрозуміє.\n";
        assert_eq!(language_of_text(uk), Some("uk"));
        // Russian speech with an English name in it is still Russian.
        let mixed = "Привет, Neo. Это Matrix, и она тебя поймала. Следуй за белым кроликом, он знает дорогу туда, куда тебе нужно.";
        assert_eq!(language_of_text(mixed), Some("ru"));
        // An .ass file: styles and fonts in Latin letters around Russian speech.
        let ass = "[Script Info]\nTitle: Default Aegisub file\n[V4+ Styles]\nStyle: Default,Arial,20,&H00FFFFFF\n[Events]\n\
                   Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n\
                   Dialogue: 0,0:00:01.00,0:00:04.00,Default,,0,0,0,,{\\an8}Вы гангстеры? Нет, мы русские.\n\
                   Dialogue: 0,0:00:05.00,0:00:08.00,Default,,0,0,0,,В чём сила, брат? Сила в правде, у кого правда, тот и сильней.\n";
        assert_eq!(language_of_text(ass), Some("ru"));
        assert_eq!(language_of_text("Да."), None, "too little to tell");
        assert_eq!(language_of_text(""), None);

        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("Брат 2.srt");
        std::fs::write(&file, encoding_rs::WINDOWS_1251.encode(ru).0).unwrap();
        assert_eq!(guess_language(&file), Some("ru"));
        // A long file is cut at a line's end, never inside a letter.
        std::fs::write(&file, ru.repeat(400)).unwrap();
        assert!(std::fs::metadata(&file).unwrap().len() > 64 * 1024);
        assert_eq!(guess_language(&file), Some("ru"));
        assert_eq!(guess_language(&tmp.path().join("no-such-file.srt")), None);
    }
}
