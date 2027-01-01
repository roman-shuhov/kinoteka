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
    /// How many moments of a video are looked at at once, each by an ffmpeg that decodes a whole picture.
    looks_at_once: usize,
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

/// How wide the small copies are that candidate stills are judged on.
const LOOK_WIDTH: usize = 96;

/// The moments of a video a still may be taken from: spread over its first
/// half, past studio logos and opening titles and well short of the ending,
/// which the picture on a card should not give away. A long film gets more
/// of them than a short clip. None where the length is not known.
fn moments(duration: f64) -> Vec<f64> {
    if duration.is_nan() || duration <= 0.0 {
        return Vec::new();
    }
    let n: u32 = if duration < 120.0 {
        5
    } else if duration < 1200.0 {
        8
    } else {
        12
    };
    let (from, to) = (duration * 0.06, duration * 0.5);
    (0..n).map(|i| from + (to - from) * f64::from(i) / f64::from(n - 1)).collect()
}

/// How good a still a small picture would make, from nought to one. `rgb` is
/// the picture row by row, three bytes to a pixel, `width` pixels to a row.
///
/// A good still is lit well enough to see, has light and dark in it, has
/// detail (which a wall, a blur and a fade lack) and some colour, and little
/// of it is black. The middle of a wide picture counts twice: it is all that
/// a card of a poster's shape shows.
fn looks(rgb: &[u8], width: usize) -> f64 {
    let height = if width == 0 { 0 } else { rgb.len() / (width * 3) };
    if width < 8 || height < 8 {
        return 0.0;
    }
    // Each pixel's brightness, and how far its colour is from grey.
    let (mut luma, mut tint) = (Vec::with_capacity(width * height), Vec::with_capacity(width * height));
    for [r, g, b] in rgb[..width * height * 3].as_chunks::<3>().0 {
        let (r, g, b) = (i32::from(*r), i32::from(*g), i32::from(*b));
        luma.push((77 * r + 150 * g + 29 * b) >> 8);
        tint.push(r.max(g).max(b) - r.min(g).min(b));
    }
    let part = |from: usize, to: usize| -> f64 {
        let n = ((to - from) * height) as f64;
        let (mut sum, mut squares, mut colour, mut edges, mut black) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for y in 0..height {
            for x in from..to {
                let v = luma[y * width + x];
                sum += f64::from(v);
                squares += f64::from(v * v);
                colour += f64::from(tint[y * width + x]);
                if v < 28 {
                    black += 1.0;
                }
                if x + 1 < to {
                    edges += f64::from((v - luma[y * width + x + 1]).abs());
                }
                if y + 1 < height {
                    edges += f64::from((v - luma[(y + 1) * width + x]).abs());
                }
            }
        }
        let mean = sum / n;
        let lit = 1.0 - ((mean - 118.0).abs() / 118.0).min(1.0);
        let contrast = ((squares / n - mean * mean).max(0.0).sqrt() / 64.0).min(1.0);
        let detail = (edges / n / 18.0).min(1.0);
        let colourful = (colour / n / 70.0).min(1.0);
        (0.3 * lit + 0.25 * contrast + 0.3 * detail + 0.15 * colourful) * (0.15 + 0.85 * (1.0 - black / n))
    };
    // A card two wide and three high shows this much of the picture's width, from its middle.
    let shown = (2.0 / 3.0 * height as f64 / width as f64).min(1.0);
    let margin = (((1.0 - shown) / 2.0 * width as f64).round() as usize).min(width / 2 - 4);
    0.5 * part(0, width) + 0.5 * part(margin, width - margin)
}

/// Looks at what a video shows at one moment, or rather at the key frame
/// before it, which costs a fraction of decoding up to the moment itself.
/// Says how good a still it would make; nothing where no picture could be had.
async fn look_at(ffmpeg: &Path, before: &[String], video: &str, at: f64) -> Option<f64> {
    let vf = format!("scale={LOOK_WIDTH}:-2:flags=area");
    let mut cmd = tokio::process::Command::new(ffmpeg);
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-noaccurate_seek"])
        .args(before)
        .args(["-ss", &format!("{at:.2}"), "-i", video])
        .args(["-frames:v", "1", "-an", "-sn", "-dn", "-vf", &vf, "-pix_fmt", "rgb24", "-f", "rawvideo", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(12), crate::os::output(&mut cmd)).await.ok()?.ok()?;
    (out.status.success() && out.stdout.len() >= LOOK_WIDTH * 8 * 3).then(|| looks(&out.stdout, LOOK_WIDTH))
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
        // A board with half a gigabyte decodes one picture at a time: a few ffmpegs at once, each with a whole
        // 1080p picture, would not fit beside the server and the system.
        let memory = crate::util::memory_mb();
        let at_once = crate::util::decoders_at_once(memory, cpus);
        Images {
            cfg,
            resize_slots: Arc::new(Semaphore::new(if at_once == 1 { 1 } else { cpus.clamp(2, 8) })),
            frame_slots: Arc::new(Semaphore::new(at_once.min(2))),
            looks_at_once: at_once,
        }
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
                self.run_ffmpeg(&["-i", &crate::util::path_str(src), "-frames:v", "1", "-vf", &vf, "-q:v", "3"], &dst).await?;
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
        let out = tokio::time::timeout(Duration::from_secs(45), crate::os::output(&mut cmd))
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

    /// The moment of a video that would make the best still, of a handful
    /// looked at several at a time. Nothing where its length is not known or
    /// no moment could be looked at.
    async fn best_moment(&self, before: &[String], video: &str, duration: f64) -> Option<f64> {
        let slots = Arc::new(Semaphore::new(self.looks_at_once));
        let mut looking = tokio::task::JoinSet::new();
        let mut candidates = moments(duration);
        if crate::media::decide::converts() == crate::media::tools::Converts::Nothing {
            // A computer too small to convert video looks at a third as many, still spread over the first half.
            candidates = candidates.into_iter().step_by(3).collect();
        }
        for at in candidates {
            let (ffmpeg, before, video, slots) = (self.cfg.ffmpeg.clone(), before.to_vec(), video.to_string(), slots.clone());
            looking.spawn(async move {
                let _slot = slots.acquire_owned().await.ok()?;
                look_at(&ffmpeg, &before, &video, at).await.map(|score| (at, score))
            });
        }
        let mut best: Option<(f64, f64)> = None;
        while let Some(seen) = looking.join_next().await {
            if let Ok(Some((at, score))) = seen {
                // Of two that look as good, the earlier: the choice must not hang on which answer came first.
                if best.is_none_or(|(best_at, best_score)| score > best_score || (score == best_score && at < best_at)) {
                    best = Some((at, score));
                }
            }
        }
        best.map(|(at, _)| at)
    }

    /// A still from a video: the best-looking of a handful of moments from
    /// its first half, so that it is not black, a blur or a bare wall.
    pub async fn frame(&self, video: &Path, duration: f64, hdr: bool, width: u32) -> Result<Rendered> {
        // A film kept with a storage service is looked at through the server, a few small reads a moment.
        let stored = crate::cloud::input(video);
        let of_file = match &stored {
            Some(_) => format!("{}|stored", video.display()),
            None => {
                let meta = tokio::fs::metadata(video).await.map_err(|_| AppError::not_found("video file is gone"))?;
                format!("{}|{}|{}", video.display(), crate::util::mtime_of(&meta), meta.len())
            }
        };
        let (before, src) = stored.unwrap_or_else(|| (Vec::new(), crate::util::path_str(video)));
        // What goes before the input, then the rest.
        let with = |rest: &[&str]| -> Vec<String> { before.iter().cloned().chain(rest.iter().map(|s| s.to_string())).collect() };
        // "|2": the second way of choosing the moment. Stills made the first way, one fixed moment, are made again.
        let master = self.cache_base("frames", &key(&format!("{of_file}|2")), 0).with_extension("jpg");
        if !tokio::fs::try_exists(&master).await.unwrap_or(false) {
            if let Some(parent) = master.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            let _slot = self.frame_slots.acquire().await;
            if !tokio::fs::try_exists(&master).await.unwrap_or(false) {
                let plain = String::from("scale='min(1280,iw)':-2");
                let mut vf = plain.clone();
                if hdr {
                    vf.push_str(",zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,tonemap=tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv,format=yuv420p");
                }
                let mut made = false;
                if let Some(at) = self.best_moment(&before, &src, duration).await {
                    // The key frame that was looked at, by the same quick seek.
                    let at_s = format!("{at:.2}");
                    for vf in [&vf, &plain] {
                        let args = with(&["-noaccurate_seek", "-ss", &at_s, "-i", &src, "-frames:v", "1", "-vf", vf, "-q:v", "3"]);
                        made = made || self.run_ffmpeg(&args.iter().map(String::as_str).collect::<Vec<_>>(), &master).await.is_ok();
                    }
                }
                if !made {
                    // No moment could be looked at: one a little way in, as stills were first made.
                    let at = if duration > 0.0 { (duration * 0.12).clamp(0.0, 600.0) } else { 0.0 };
                    let args = with(&["-ss", &format!("{at:.2}"), "-i", &src, "-frames:v", "1", "-vf", &vf, "-q:v", "3"]);
                    let first = self.run_ffmpeg(&args.iter().map(String::as_str).collect::<Vec<_>>(), &master).await;
                    if first.is_err() {
                        // Seeking failed or the tone-map filters are missing: take the first frame, plainly.
                        let args = with(&["-i", &src, "-frames:v", "1", "-vf", &plain, "-q:v", "3"]);
                        self.run_ffmpeg(&args.iter().map(String::as_str).collect::<Vec<_>>(), &master).await?;
                    }
                }
                // The still made the first way is of no more use.
                let _ = tokio::fs::remove_file(self.cache_base("frames", &key(&of_file), 0).with_extension("jpg")).await;
            }
        }
        if width == 0 || width >= 1280 {
            return Ok(Rendered { path: master, mime: "image/jpeg" });
        }
        self.resized(&master, width).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture 96 wide and 54 high, each pixel coloured by where it is.
    fn picture(colour: impl Fn(usize, usize) -> [u8; 3]) -> Vec<u8> {
        (0..54).flat_map(|y| (0..LOOK_WIDTH).map(move |x| (x, y))).flat_map(|(x, y)| colour(x, y)).collect()
    }

    /// A lit scene with shapes and colour in it, where `there` says so, and a dark wall elsewhere.
    fn scene(there: impl Fn(usize) -> bool) -> Vec<u8> {
        picture(|x, y| {
            if !there(x) {
                return [24, 25, 27];
            }
            let block = (x / 6 + y / 6) % 3;
            [[70, 110, 150][block], [120, 90, 60][(block + 1) % 3], [60 + (y as u8) * 2, 150, 90][block]]
        })
    }

    #[test]
    fn moments_to_look_at() {
        assert!(moments(0.0).is_empty() && moments(-3.0).is_empty() && moments(f64::NAN).is_empty());
        for (duration, n) in [(20.0, 5), (119.0, 5), (600.0, 8), (1300.0, 12), (8520.0, 12)] {
            let at = moments(duration);
            assert_eq!(at.len(), n, "{duration}");
            // Past the opening, within the first half, and one after another.
            assert!((at[0] - duration * 0.06).abs() < 1e-9 && (at[n - 1] - duration * 0.5).abs() < 1e-9, "{at:?}");
            assert!(at.windows(2).all(|w| w[0] < w[1]), "{at:?}");
        }
    }

    #[test]
    fn what_makes_a_good_still() {
        let black = looks(&picture(|_, _| [0, 0, 0]), LOOK_WIDTH);
        let wall = looks(&scene(|_| false), LOOK_WIDTH);
        let white = looks(&picture(|_, _| [255, 255, 255]), LOOK_WIDTH);
        // The titles of a film: a few white letters on black.
        let titles = looks(&picture(|x, y| if (20..34).contains(&y) && x % 7 < 2 { [240, 240, 240] } else { [0, 0, 0] }), LOOK_WIDTH);
        let lit = looks(&scene(|_| true), LOOK_WIDTH);
        // The same scene with nothing but the wall in the middle, as a card of a poster's shape would show it; and the reverse.
        let at_the_sides = looks(&scene(|x| !(30..66).contains(&x)), LOOK_WIDTH);
        let in_the_middle = looks(&scene(|x| (30..66).contains(&x)), LOOK_WIDTH);

        assert!(black < 0.02 && white < 0.2, "{black} {white}");
        assert!(wall < 0.15 && titles < 0.2, "{wall} {titles}");
        assert!(lit > 0.5 && lit <= 1.0, "{lit}");
        assert!(lit > in_the_middle && in_the_middle > at_the_sides && at_the_sides > wall, "{lit} {in_the_middle} {at_the_sides} {wall}");
        // Too small to judge, or no picture at all.
        assert_eq!(looks(&[], LOOK_WIDTH), 0.0);
        assert_eq!(looks(&[9; 96 * 3 * 4], LOOK_WIDTH), 0.0);
        assert_eq!(looks(&[9; 300], 0), 0.0);
        // A picture higher than it is wide is judged whole.
        let upright: Vec<u8> = (0..96 * 170).flat_map(|i| [(i % 251) as u8, (i % 113) as u8, 90]).collect();
        assert!(looks(&upright, LOOK_WIDTH) > 0.3);
    }
}
