//! Subtitles as WebVTT: sidecar files (any common text encoding) and text
//! tracks embedded in the video. Results are cached on disk.

use crate::config::Config;
use crate::error::{AppError, Result};
use crate::util::sha256_hex;
use std::path::{Path, PathBuf};
use std::process::Stdio;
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
    let out = tokio::time::timeout(timeout, cmd.output()).await.map_err(|_| AppError::unavailable("subtitle conversion timed out"))??;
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

/// A subtitle file next to the video, converted to WebVTT.
pub async fn sidecar_vtt(cfg: &Config, path: &Path) -> Result<Vec<u8>> {
    let meta = tokio::fs::metadata(path).await.map_err(|_| AppError::not_found("subtitle file is gone"))?;
    if meta.len() > 32 * 1024 * 1024 {
        return Err(AppError::bad("subtitle file is too large"));
    }
    let mtime = crate::util::mtime_of(&meta);
    let out = cache_path(cfg, &format!("side|{}|{mtime}|{}", path.display(), meta.len()), "vtt");
    if let Some(bytes) = cached(&out).await {
        return Ok(bytes);
    }
    let text = decode_text(&tokio::fs::read(path).await?);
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
        let result = ffmpeg_to_vtt(cfg, &["-i", &utf8.to_string_lossy()], Duration::from_secs(60)).await;
        let _ = tokio::fs::remove_file(&utf8).await;
        result?
    };
    store(&out, &vtt).await;
    Ok(vtt)
}

/// A text subtitle stream inside the video container, converted to WebVTT.
pub async fn embedded_vtt(cfg: &Config, video: &Path, stream_index: u32) -> Result<Vec<u8>> {
    let meta = tokio::fs::metadata(video).await.map_err(|_| AppError::not_found("video file is gone"))?;
    let mtime = crate::util::mtime_of(&meta);
    let out = cache_path(cfg, &format!("emb|{}|{mtime}|{}|{stream_index}", video.display(), meta.len()), "vtt");
    if let Some(bytes) = cached(&out).await {
        return Ok(bytes);
    }
    let map = format!("0:{stream_index}");
    // Reading a subtitle track means demuxing the whole file; allow for slow disks.
    let vtt = ffmpeg_to_vtt(cfg, &["-i", &video.to_string_lossy(), "-map", &map], Duration::from_secs(600)).await?;
    store(&out, &vtt).await;
    Ok(vtt)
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
}
