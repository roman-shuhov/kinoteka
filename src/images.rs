//! Resized artwork, photo renditions and video frame grabs, cached on disk.

use crate::config::Config;
use crate::error::{AppError, Result};
use crate::util::{random_hex, sha256_hex};
use image::{DynamicImage, ImageDecoder, ImageReader};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;

/// Widths the cache keeps; requests are rounded up to the next one.
const WIDTHS: &[u32] = &[160, 320, 480, 780, 1280, 1920, 3840];

pub fn snap_width(w: u32) -> u32 {
    WIDTHS.iter().copied().find(|x| *x >= w).unwrap_or(3840)
}

pub struct Images {
    cfg: Config,
    resize_slots: Arc<Semaphore>,
    frame_slots: Arc<Semaphore>,
}

pub struct Rendered {
    pub path: PathBuf,
    pub mime: &'static str,
}

fn key(parts: &str) -> String {
    sha256_hex(parts.as_bytes())[..32].to_string()
}

/// Decodes, applies EXIF orientation, scales down to `width` and writes a
/// JPEG (or PNG when the image has transparency).
fn resize_blocking(src: &Path, dst_base: &Path, width: u32) -> anyhow::Result<PathBuf> {
    let mut decoder = ImageReader::open(src)?.with_guessed_format()?.into_decoder()?;
    let orientation = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(orientation);
    if img.width() > width {
        let h = ((img.height() as u64 * width as u64) / img.width().max(1) as u64).max(1) as u32;
        img = img.thumbnail_exact(width, h);
    }
    let alpha = img.color().has_alpha();
    let dst = dst_base.with_extension(if alpha { "png" } else { "jpg" });
    let tmp = dst.with_extension(format!("tmp{}", random_hex(4)));
    {
        let mut out = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        if alpha {
            img.write_to(&mut out, image::ImageFormat::Png)?;
        } else {
            let rgb = img.to_rgb8();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 84).encode_image(&rgb)?;
        }
    }
    std::fs::rename(&tmp, &dst)?;
    Ok(dst)
}

fn mime_of(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("svg") => "image/svg+xml",
        _ => "image/jpeg",
    }
}

impl Images {
    pub fn new(cfg: Config) -> Images {
        let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2);
        Images { cfg, resize_slots: Arc::new(Semaphore::new(cpus.clamp(2, 8))), frame_slots: Arc::new(Semaphore::new(2)) }
    }

    fn cache_base(&self, kind: &str, k: &str, width: u32) -> PathBuf {
        self.cfg.cache_dir().join(kind).join(&k[..2]).join(format!("{k}-{width}"))
    }

    async fn find_cached(base: &Path) -> Option<Rendered> {
        for (ext, mime) in [("jpg", "image/jpeg"), ("png", "image/png")] {
            let p = base.with_extension(ext);
            if tokio::fs::try_exists(&p).await.unwrap_or(false) {
                return Some(Rendered { path: p, mime });
            }
        }
        None
    }

    /// An image file scaled to at most `width` pixels wide. `width == 0`
    /// returns the original when a browser can show it as-is.
    pub async fn resized(&self, src: &Path, width: u32) -> Result<Rendered> {
        let meta = tokio::fs::metadata(src).await.map_err(|_| AppError::not_found("image file is gone"))?;
        let ext = src.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        if width == 0 && matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp" | "gif" | "svg") {
            return Ok(Rendered { path: src.to_path_buf(), mime: mime_of(src) });
        }
        if ext == "svg" || ext == "gif" {
            return Ok(Rendered { path: src.to_path_buf(), mime: mime_of(src) });
        }
        let width = if width == 0 { 3840 } else { snap_width(width) };
        let k = key(&format!("{}|{}|{}", src.display(), crate::util::mtime_of(&meta), meta.len()));
        let base = self.cache_base("img", &k, width);
        if let Some(r) = Self::find_cached(&base).await {
            return Ok(r);
        }
        if let Some(parent) = base.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let _slot = self.resize_slots.acquire().await;
        let (s, b) = (src.to_path_buf(), base.clone());
        let native = tokio::task::spawn_blocking(move || resize_blocking(&s, &b, width)).await?;
        let path = match native {
            Ok(p) => p,
            Err(e) => {
                // Formats the built-in decoders do not know (HEIC, AVIF): try ffmpeg.
                tracing::debug!("{}: {e:#}; trying ffmpeg", src.display());
                let dst = base.with_extension("jpg");
                let vf = format!("scale='min({width},iw)':-2");
                self.run_ffmpeg(&["-i", &src.to_string_lossy(), "-frames:v", "1", "-vf", &vf, "-q:v", "3"], &dst).await?;
                dst
            }
        };
        Ok(Rendered { mime: mime_of(&path), path })
    }

    async fn run_ffmpeg(&self, args: &[&str], dst: &Path) -> Result<()> {
        let tmp = dst.with_extension(format!("tmp{}.jpg", random_hex(4)));
        let mut cmd = tokio::process::Command::new(&self.cfg.ffmpeg);
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
            .args(args)
            .arg(&tmp)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let out = tokio::time::timeout(Duration::from_secs(45), cmd.output())
            .await
            .map_err(|_| AppError::unavailable("image generation timed out"))??;
        let produced = tokio::fs::metadata(&tmp).await.map(|m| m.len() > 0).unwrap_or(false);
        if !out.status.success() || !produced {
            let _ = tokio::fs::remove_file(&tmp).await;
            let msg = String::from_utf8_lossy(&out.stderr);
            return Err(AppError::unavailable(format!("could not render image: {}", msg.lines().last().unwrap_or("no output"))));
        }
        tokio::fs::rename(&tmp, dst).await?;
        Ok(())
    }

    /// A still from a video, taken a little way in so it is rarely black.
    pub async fn frame(&self, video: &Path, duration: f64, hdr: bool, width: u32) -> Result<Rendered> {
        let meta = tokio::fs::metadata(video).await.map_err(|_| AppError::not_found("video file is gone"))?;
        let k = key(&format!("{}|{}|{}", video.display(), crate::util::mtime_of(&meta), meta.len()));
        let master = self.cache_base("frames", &k, 0).with_extension("jpg");
        if !tokio::fs::try_exists(&master).await.unwrap_or(false) {
            if let Some(parent) = master.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            let _slot = self.frame_slots.acquire().await;
            if !tokio::fs::try_exists(&master).await.unwrap_or(false) {
                let at = if duration > 0.0 { (duration * 0.12).clamp(0.0, 600.0) } else { 0.0 };
                let mut vf = String::from("scale='min(1280,iw)':-2");
                if hdr {
                    vf.push_str(",zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,tonemap=tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv,format=yuv420p");
                }
                let src = video.to_string_lossy();
                let at_s = format!("{at:.2}");
                let first = self.run_ffmpeg(&["-ss", &at_s, "-i", &src, "-frames:v", "1", "-vf", &vf, "-q:v", "3"], &master).await;
                if first.is_err() {
                    // Seeking failed or the tone-map filters are missing: take the first frame, plainly.
                    self.run_ffmpeg(&["-i", &src, "-frames:v", "1", "-vf", "scale='min(1280,iw)':-2", "-q:v", "3"], &master).await?;
                }
            }
        }
        if width == 0 || width >= 1280 {
            return Ok(Rendered { path: master, mime: "image/jpeg" });
        }
        self.resized(&master, width).await
    }
}
