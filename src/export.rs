#[cfg(not(target_os = "windows"))]
use std::borrow::Cow;
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
#[cfg(not(target_os = "windows"))]
use std::time::Duration;

#[cfg(not(target_os = "windows"))]
use arboard::{Clipboard, ImageData};
use crate::diagnostics;
#[cfg(target_os = "windows")]
use crate::platform;
use crate::platform::LocalDateTime;

static PENDING_SAVES: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());
static PENDING_PATHS: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);
static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    #[default]
    Png,
    Jpeg,
    Webp,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::Webp => "WebP",
        }
    }
}

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::codecs::webp::WebPEncoder;
use image::{ImageEncoder, RgbaImage};
use serde::{Deserialize, Serialize};

/// Render a user filename template (`{date}`, `{time}`, `{timestamp}`) and sanitize illegal path chars.
pub fn format_filename_stem(template: &str, now: LocalDateTime) -> String {
    let raw = if template.trim().is_empty() {
        "ShotCraft_{date}_{time}"
    } else {
        template.trim()
    };
    let date_str = format!("{:04}-{:02}-{:02}", now.year, now.month, now.day);
    let time_str = format!("{:02}-{:02}-{:02}", now.hour, now.minute, now.second);
    let ts_str = now.unix_timestamp.to_string();
    let expanded = raw
        .replace("{date}", &date_str)
        .replace("{time}", &time_str)
        .replace("{timestamp}", &ts_str);

    let mut clean: String = expanded
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    while clean.contains("..") {
        clean = clean.replace("..", "_");
    }
    let trimmed = clean.trim_matches(|c: char| c == ' ' || c == '.');
    if trimmed.is_empty() {
        format!("ShotCraft_{date_str}_{time_str}")
    } else {
        trimmed.to_string()
    }
}

fn reserve_staged_screenshot_paths(
    dir: &Path,
    stem: &str,
    ext: &str,
) -> Result<(PathBuf, PathBuf, File), String> {
    fs::create_dir_all(dir)
        .map_err(|e| format!("Failed to create folder {}: {e}", dir.display()))?;

    let seq = SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
    let part_path = dir.join(format!(".shotcraft_tmp_{}_{}.part", std::process::id(), seq));
    let part_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part_path)
        .map_err(|e| format!("Failed to create temp file in {}: {e}", dir.display()))?;

    let mut guard = PENDING_PATHS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let set = guard.get_or_insert_with(HashSet::new);
    for idx in 0..10_000u32 {
        let filename = if idx == 0 {
            format!("{stem}.{ext}")
        } else {
            format!("{stem}_{idx}.{ext}")
        };
        let candidate = dir.join(filename);
        if !candidate.exists() && !set.contains(&candidate) {
            set.insert(candidate.clone());
            return Ok((candidate, part_path, part_file));
        }
    }

    drop(part_file);
    let _ = fs::remove_file(&part_path);
    Err("Could not allocate a unique screenshot filename".to_string())
}

fn release_pending_path(path: &Path) {
    let mut guard = PENDING_PATHS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(set) = guard.as_mut() {
        set.remove(path);
    }
}

/// Encode an RGBA image to an open file handle using fast PNG compression.
pub fn encode_png_fast(img: &RgbaImage, file: File) -> Result<(), String> {
    encode_image(img, ExportFormat::Png, 92, file)
}

/// Strip alpha channel from opaque `RGBA8` pixels into tightly-packed `RGB8` bytes.
pub fn rgba_to_rgb(rgba: &[u8]) -> Vec<u8> {
    let n = rgba.len() / 4;
    let mut rgb = vec![0u8; n * 3];
    for (src, dst) in rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(rgb.as_chunks_mut::<3>().0.iter_mut())
    {
        dst[0] = src[0];
        dst[1] = src[1];
        dst[2] = src[2];
    }
    rgb
}

/// Encode an RGBA image to an open file handle in PNG, JPEG, or WebP format.
pub fn encode_image(
    img: &RgbaImage,
    format: ExportFormat,
    jpeg_quality: u8,
    file: File,
) -> Result<(), String> {
    let mut writer = BufWriter::with_capacity(64 * 1024, file);
    match format {
        ExportFormat::Png => {
            let rgb = rgba_to_rgb(img.as_raw());
            let encoder = PngEncoder::new_with_quality(
                &mut writer,
                CompressionType::Fast,
                FilterType::Adaptive,
            );
            encoder
                .write_image(&rgb, img.width(), img.height(), image::ExtendedColorType::Rgb8)
                .map_err(|e| format!("Failed to encode PNG: {e}"))?;
        }
        ExportFormat::Jpeg => {
            let mut encoder =
                JpegEncoder::new_with_quality(&mut writer, jpeg_quality.clamp(50, 100));
            encoder
                .encode_image(img)
                .map_err(|e| format!("Failed to encode JPEG: {e}"))?;
        }
        ExportFormat::Webp => {
            let rgb = rgba_to_rgb(img.as_raw());
            let encoder = WebPEncoder::new_lossless(&mut writer);
            encoder
                .write_image(&rgb, img.width(), img.height(), image::ExtendedColorType::Rgb8)
                .map_err(|e| format!("Failed to encode WebP: {e}"))?;
        }
    }
    use std::io::Write;
    writer
        .flush()
        .map_err(|e| format!("Failed to flush output file: {e}"))
}

/// Pre-reserved atomic `.part` save slot so UI can validate paths synchronously and encode off-thread.
pub struct StagedSave {
    final_path: PathBuf,
    part_path: PathBuf,
    part_file: Option<File>,
    format: ExportFormat,
    jpeg_quality: u8,
    committed: bool,
}

impl StagedSave {
    pub fn final_path(&self) -> &Path {
        &self.final_path
    }

    pub fn finish_with_image(mut self, img: &RgbaImage) -> Result<PathBuf, String> {
        let Some(part_file) = self.part_file.take() else {
            return Err("Missing staged temp file".to_string());
        };
        let res = encode_image(img, self.format, self.jpeg_quality, part_file).and_then(|()| {
            fs::rename(&self.part_path, &self.final_path)
                .map_err(|e| format!("Failed to finalize {}: {e}", self.final_path.display()))
        });
        if res.is_err() {
            let _ = fs::remove_file(&self.part_path);
        } else {
            self.committed = true;
        }
        let final_path = self.final_path.clone();
        res.map(|()| final_path)
    }
}

impl Drop for StagedSave {
    fn drop(&mut self) {
        drop(self.part_file.take());
        if !self.committed && self.part_path.exists() {
            let _ = fs::remove_file(&self.part_path);
        }
        release_pending_path(&self.final_path);
    }
}

/// Reserve a unique output path and `.part` file synchronously before spawning background encoding.
pub fn reserve_save_slot(
    dir: &Path,
    format: ExportFormat,
    jpeg_quality: u8,
    filename_template: &str,
) -> Result<StagedSave, String> {
    let stem = format_filename_stem(filename_template, LocalDateTime::now());
    let (final_path, part_path, part_file) =
        reserve_staged_screenshot_paths(dir, &stem, format.extension())?;
    Ok(StagedSave {
        final_path,
        part_path,
        part_file: Some(part_file),
        format,
        jpeg_quality,
        committed: false,
    })
}

/// Spawn a tracked background export/clipboard worker drained on shutdown and Windows self-update.
pub fn spawn_background_export(f: impl FnOnce() + Send + 'static) {
    let handle = std::thread::spawn(f);
    let mut pending = PENDING_SAVES.lock().unwrap_or_else(|e| e.into_inner());
    pending.retain(|h| !h.is_finished());
    pending.push(handle);
}

/// Reserve a unique target path, encode into a `.part` file in a background thread, and atomically rename on completion.
pub fn save_to_dir_async(
    img: impl Into<Arc<RgbaImage>>,
    dir: &Path,
    format: ExportFormat,
    jpeg_quality: u8,
    filename_template: &str,
) -> Result<PathBuf, String> {
    let img = img.into();
    let staged = reserve_save_slot(dir, format, jpeg_quality, filename_template)?;
    let final_path = staged.final_path().to_path_buf();
    spawn_background_export(move || {
        if let Err(e) = staged.finish_with_image(&img) {
            diagnostics::notify_error("ShotCraft Save Failed", &e);
        }
    });
    Ok(final_path)
}

/// Copy an image to the system clipboard on a tracked background thread without blocking UI exit.
pub fn copy_to_clipboard_async(img: Arc<RgbaImage>, err_prefix: &'static str) {
    spawn_background_export(move || {
        if let Err(e) = copy_to_clipboard(&img) {
            diagnostics::notify_error("ShotCraft", &format!("{err_prefix}: {e}"));
        }
    });
}

/// Wait for any in-flight background saves before exiting the process.
pub fn wait_pending_saves() {
    let handles = {
        let mut pending = PENDING_SAVES.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *pending)
    };
    for h in handles {
        let _ = h.join();
    }
}

/// Copy an RGBA image to the system clipboard with busy-clipboard retries and multi-format support on Windows.
pub fn copy_to_clipboard(img: &RgbaImage) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        platform::copy_image_windows_multi_format(img)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let mut last_err = String::new();
        for attempt in 0..5 {
            match Clipboard::new() {
                Ok(mut clipboard) => {
                    let data = ImageData {
                        width: img.width() as usize,
                        height: img.height() as usize,
                        bytes: Cow::Borrowed(img.as_raw()),
                    };
                    match clipboard.set_image(data) {
                        Ok(()) => return Ok(()),
                        Err(e) => last_err = format!("Failed to copy image: {e}"),
                    }
                }
                Err(e) => last_err = format!("Clipboard error: {e}"),
            }
            if attempt < 4 {
                std::thread::sleep(Duration::from_millis(15));
            }
        }
        Err(last_err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filename_template_expands_tokens_and_sanitizes_unsafe_chars() {
        let dt = LocalDateTime {
            year: 2026,
            month: 7,
            day: 15,
            hour: 14,
            minute: 30,
            second: 5,
            unix_timestamp: 1_784_115_005,
        };
        assert_eq!(
            format_filename_stem("Cap_{date}_{time}", dt),
            "Cap_2026-07-15_14-30-05"
        );
        let sanitized = format_filename_stem("../evil:name*?\"<>|", dt);
        assert!(!sanitized.contains(".."));
        assert!(!sanitized.contains(':'));
        assert!(!sanitized.contains('/'));
        assert!(!sanitized.is_empty());
    }

    #[test]
    fn encode_image_supports_png_jpeg_and_webp() {
        let dir =
            std::env::temp_dir().join(format!("shotcraft_fmt_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let img = RgbaImage::from_pixel(16, 16, image::Rgba([20, 120, 220, 255]));

        let png_p = dir.join("out.png");
        encode_image(&img, ExportFormat::Png, 92, File::create(&png_p).unwrap()).unwrap();
        assert!(fs::read(&png_p).unwrap().starts_with(b"\x89PNG\r\n\x1a\n"));

        let jpg_p = dir.join("out.jpg");
        encode_image(&img, ExportFormat::Jpeg, 90, File::create(&jpg_p).unwrap()).unwrap();
        assert_eq!(&fs::read(&jpg_p).unwrap()[..3], &[0xFF, 0xD8, 0xFF]);

        let webp_p = dir.join("out.webp");
        encode_image(&img, ExportFormat::Webp, 92, File::create(&webp_p).unwrap()).unwrap();
        let wb = fs::read(&webp_p).unwrap();
        assert_eq!(&wb[..4], b"RIFF");
        assert_eq!(&wb[8..12], b"WEBP");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_save_cleans_part_files_and_writes_valid_png() {
        let dir =
            std::env::temp_dir().join(format!("shotcraft_atomic_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let img = RgbaImage::from_pixel(24, 24, image::Rgba([50, 150, 200, 255]));
        let path = save_to_dir_async(
            img,
            &dir,
            ExportFormat::Png,
            92,
            "ShotCraft_{date}_{time}",
        )
        .unwrap();
        wait_pending_saves();

        assert!(path.exists());
        assert!(fs::read(&path).unwrap().starts_with(b"\x89PNG\r\n\x1a\n"));
        let left_parts: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".part"))
            .collect();
        assert!(left_parts.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rgba_to_rgb_strips_alpha_and_save_accepts_arc() {
        let rgba = [10u8, 20, 30, 255, 40, 50, 60, 128];
        assert_eq!(rgba_to_rgb(&rgba), vec![10, 20, 30, 40, 50, 60]);

        let dir =
            std::env::temp_dir().join(format!("shotcraft_arc_save_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let img = Arc::new(RgbaImage::from_pixel(12, 12, image::Rgba([90, 180, 240, 255])));
        let path = save_to_dir_async(img, &dir, ExportFormat::Png, 92, "Arc_{date}_{time}").unwrap();
        wait_pending_saves();
        assert!(path.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
