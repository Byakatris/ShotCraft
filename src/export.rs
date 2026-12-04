use std::borrow::Cow;
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use arboard::{Clipboard, ImageData};
use chrono::{DateTime, Local};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::codecs::webp::WebPEncoder;
use image::{DynamicImage, ImageEncoder, RgbaImage};
use serde::{Deserialize, Serialize};

use crate::{diagnostics, platform};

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
    pub const ALL: [Self; 3] = [Self::Png, Self::Jpeg, Self::Webp];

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

/// Render a user filename template (`{date}`, `{time}`, `{timestamp}`) and sanitize illegal path chars.
pub fn format_filename_stem(template: &str, now: DateTime<Local>) -> String {
    let raw = if template.trim().is_empty() {
        "ShotCraft_{date}_{time}"
    } else {
        template.trim()
    };
    let expanded = raw
        .replace("{date}", &now.format("%Y-%m-%d").to_string())
        .replace("{time}", &now.format("%H-%M-%S").to_string())
        .replace("{timestamp}", &now.timestamp().to_string());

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
        format!("ShotCraft_{}", now.format("%Y-%m-%d_%H-%M-%S"))
    } else {
        trimmed.to_string()
    }
}

/// Atomically create a unique PNG file (`<stem>.png`, `<stem>_1.png`, ...) in `dir`.
#[cfg_attr(not(test), allow(dead_code))]
pub fn reserve_unique_screenshot_file(dir: &Path, stem: &str) -> Result<(PathBuf, File), String> {
    fs::create_dir_all(dir)
        .map_err(|e| format!("Failed to create folder {}: {e}", dir.display()))?;

    for idx in 0..10_000u32 {
        let filename = if idx == 0 {
            format!("{stem}.png")
        } else {
            format!("{stem}_{idx}.png")
        };
        let path = dir.join(filename);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Failed to create {}: {e}", path.display())),
        }
    }

    Err("Could not allocate a unique screenshot filename".to_string())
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

    let mut guard = PENDING_PATHS.lock().unwrap_or_else(|e| e.into_inner());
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
    let mut guard = PENDING_PATHS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(set) = guard.as_mut() {
        set.remove(path);
    }
}

/// Encode an RGBA image to an open file handle using fast PNG compression.
pub fn encode_png_fast(img: &RgbaImage, file: File) -> Result<(), String> {
    encode_image(img, ExportFormat::Png, 92, file)
}

/// Encode an RGBA image to an open file handle in PNG, JPEG, or WebP format.
pub fn encode_image(
    img: &RgbaImage,
    format: ExportFormat,
    jpeg_quality: u8,
    file: File,
) -> Result<(), String> {
    let mut writer = BufWriter::new(file);
    match format {
        ExportFormat::Png => {
            let encoder =
                PngEncoder::new_with_quality(&mut writer, CompressionType::Fast, FilterType::Sub);
            encoder
                .write_image(
                    img.as_raw(),
                    img.width(),
                    img.height(),
                    image::ExtendedColorType::Rgba8,
                )
                .map_err(|e| format!("Failed to encode PNG: {e}"))?;
        }
        ExportFormat::Jpeg => {
            let rgb = DynamicImage::ImageRgba8(img.clone()).to_rgb8();
            let encoder = JpegEncoder::new_with_quality(&mut writer, jpeg_quality.clamp(50, 100));
            encoder
                .write_image(
                    rgb.as_raw(),
                    rgb.width(),
                    rgb.height(),
                    image::ExtendedColorType::Rgb8,
                )
                .map_err(|e| format!("Failed to encode JPEG: {e}"))?;
        }
        ExportFormat::Webp => {
            let encoder = WebPEncoder::new_lossless(&mut writer);
            encoder
                .write_image(
                    img.as_raw(),
                    img.width(),
                    img.height(),
                    image::ExtendedColorType::Rgba8,
                )
                .map_err(|e| format!("Failed to encode WebP: {e}"))?;
        }
    }
    use std::io::Write;
    writer
        .flush()
        .map_err(|e| format!("Failed to flush output file: {e}"))
}

/// Reserve a unique target path, encode into a `.part` file in a background thread, and atomically rename on completion.
pub fn save_to_dir_async(
    img: RgbaImage,
    dir: &Path,
    format: ExportFormat,
    jpeg_quality: u8,
    filename_template: &str,
) -> Result<PathBuf, String> {
    let stem = format_filename_stem(filename_template, Local::now());
    let (final_path, part_path, part_file) =
        reserve_staged_screenshot_paths(dir, &stem, format.extension())?;
    let final_for_thread = final_path.clone();

    let handle = std::thread::spawn(move || {
        let res = encode_image(&img, format, jpeg_quality, part_file).and_then(|()| {
            fs::rename(&part_path, &final_for_thread)
                .map_err(|e| format!("Failed to finalize {}: {e}", final_for_thread.display()))
        });
        if let Err(e) = res {
            let _ = fs::remove_file(&part_path);
            diagnostics::notify_error("ShotCraft Save Failed", &e);
        }
        release_pending_path(&final_for_thread);
    });

    if let Ok(mut pending) = PENDING_SAVES.lock() {
        pending.retain(|h| !h.is_finished());
        pending.push(handle);
    }

    Ok(final_path)
}

/// Wait for any in-flight background saves before exiting the process.
pub fn wait_pending_saves() {
    let handles = if let Ok(mut pending) = PENDING_SAVES.lock() {
        std::mem::take(&mut *pending)
    } else {
        Vec::new()
    };
    for h in handles {
        let _ = h.join();
    }
}

/// Copy an RGBA image to the system clipboard with busy-clipboard retries and multi-format support on Windows.
pub fn copy_to_clipboard(img: &RgbaImage) -> Result<(), String> {
    if let Some(win_res) = platform::copy_image_windows_multi_format(img) {
        return win_res;
    }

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

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn unique_filename_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("shotcraft_exp_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (p0, f0) = reserve_unique_screenshot_file(&dir, "ShotCraft_2026").unwrap();
        drop(f0);
        let (p1, f1) = reserve_unique_screenshot_file(&dir, "ShotCraft_2026").unwrap();
        drop(f1);
        let (p2, f2) = reserve_unique_screenshot_file(&dir, "ShotCraft_2026").unwrap();
        drop(f2);

        assert!(p0.ends_with("ShotCraft_2026.png"));
        assert!(p1.ends_with("ShotCraft_2026_1.png"));
        assert!(p2.ends_with("ShotCraft_2026_2.png"));
        assert_ne!(p0, p1);
        assert_ne!(p1, p2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn filename_template_expands_tokens_and_sanitizes_unsafe_chars() {
        let dt = Local.with_ymd_and_hms(2026, 7, 15, 14, 30, 5).unwrap();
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
}
