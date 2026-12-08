use std::collections::BTreeMap;
use std::io::{Cursor, Write};
use std::process::{Command, Stdio};

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder, RgbaImage};

use crate::settings::Language;

use super::icon_filter::filter_icon_hallucinations;
use super::preprocess::prepare_grayscale_detail_l8;
use super::{NormalizedLine, NormalizedWord};

pub(super) fn recognize_normalized(
    img: &RgbaImage,
    _lang: Language,
) -> Result<Vec<NormalizedLine>, String> {
    let w = img.width();
    let h = img.height();
    if w == 0 || h == 0 {
        return Ok(Vec::new());
    }

    let (pw, ph, gray) = prepare_grayscale_detail_l8(img);
    let mut png_bytes = Vec::new();
    PngEncoder::new_with_quality(
        Cursor::new(&mut png_bytes),
        CompressionType::Fast,
        FilterType::NoFilter,
    )
    .write_image(&gray, pw, ph, ExtendedColorType::L8)
    .map_err(|e| format!("PNG encode for OCR failed: {e}"))?;

    let mut child = Command::new("tesseract")
        .args(["stdin", "stdout", "--psm", "11", "tsv"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| "Install `tesseract-ocr` to recognize text on Linux".to_string())?;

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(&png_bytes);
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("tesseract failed: {e}"))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tesseract error: {}", err.trim()));
    }

    let tsv = String::from_utf8_lossy(&output.stdout);
    let fw = pw.max(1) as f32;
    let fh = ph.max(1) as f32;

    // Group words by (block_num, par_num, line_num)
    let mut grouped: BTreeMap<(i32, i32, i32), Vec<NormalizedWord>> = BTreeMap::new();
    for line in tsv.lines().skip(1) {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 12 {
            continue;
        }
        let level: i32 = cols[0].parse().unwrap_or(0);
        if level != 5 {
            continue;
        }
        let text = cols[11].trim();
        if text.is_empty() {
            continue;
        }
        let block: i32 = cols[2].parse().unwrap_or(0);
        let par: i32 = cols[3].parse().unwrap_or(0);
        let line_no: i32 = cols[4].parse().unwrap_or(0);
        let left: f32 = cols[6].parse().unwrap_or(0.0);
        let top: f32 = cols[7].parse().unwrap_or(0.0);
        let width: f32 = cols[8].parse().unwrap_or(0.0);
        let height: f32 = cols[9].parse().unwrap_or(0.0);
        let conf: f32 = cols[10].parse::<f32>().map_or(0.8, |c| (c / 100.0).clamp(0.0, 1.0));
        if width <= 0.0 || height <= 0.0 {
            continue;
        }

        grouped
            .entry((block, par, line_no))
            .or_default()
            .push(NormalizedWord {
                text: text.to_string(),
                norm_rect: [
                    (left / fw).clamp(0.0, 1.0),
                    (top / fh).clamp(0.0, 1.0),
                    ((left + width) / fw).clamp(0.0, 1.0),
                    ((top + height) / fh).clamp(0.0, 1.0),
                ],
                confidence: conf,
                cand_margin: conf,
                pass_mask: 0b1,
                pass_exact_agree: false,
            });
    }

    let mut out = Vec::with_capacity(grouped.len());
    for (_, words) in grouped {
        if words.is_empty() {
            continue;
        }
        let text = words
            .iter()
            .map(|w| w.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let mut min_x = 1.0_f32;
        let mut min_y = 1.0_f32;
        let mut max_x = 0.0_f32;
        let mut max_y = 0.0_f32;
        for w in &words {
            min_x = min_x.min(w.norm_rect[0]);
            min_y = min_y.min(w.norm_rect[1]);
            max_x = max_x.max(w.norm_rect[2]);
            max_y = max_y.max(w.norm_rect[3]);
        }
        out.push(NormalizedLine {
            text,
            norm_rect: [min_x, min_y, max_x.max(min_x), max_y.max(min_y)],
            words,
        });
    }

    let (filtered, _) = filter_icon_hallucinations(img, out, &[]);
    Ok(filtered)
}
