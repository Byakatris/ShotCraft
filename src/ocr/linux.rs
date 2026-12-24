use std::collections::{BTreeMap, HashSet};
use std::io::{Cursor, Write};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder, RgbaImage};

use crate::settings::Language;

use super::icon_filter::filter_icon_hallucinations;
use super::multilingual::{
    merge_engine_results, rotate_gray_buf, score_word, unrotate_lines, EngineRun,
};
use super::preprocess::prepare_grayscale_detail_l8;
use super::{NormalizedLine, NormalizedWord, TextOrientation};

fn lang_to_tesseract(lang: Language) -> &'static str {
    match lang {
        Language::En => "eng",
        Language::Uk => "ukr",
        Language::Es => "spa",
        Language::Fr => "fra",
        Language::De => "deu",
        Language::Pl => "pol",
        Language::It => "ita",
        Language::Pt => "por",
        Language::Tr => "tur",
        Language::Nl => "nld",
    }
}

fn installed_tesseract_langs() -> &'static Vec<String> {
    static LANGS: OnceLock<Vec<String>> = OnceLock::new();
    LANGS.get_or_init(|| {
        let Ok(out) = Command::new("tesseract").arg("--list-langs").output() else {
            return Vec::new();
        };
        if !out.status.success() {
            return Vec::new();
        }
        let text = String::from_utf8_lossy(&out.stdout);
        text.lines()
            .skip(1)
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "osd")
            .map(str::to_string)
            .collect()
    })
}

fn build_tesseract_lang_arg(ui_lang: Language) -> Option<String> {
    let installed = installed_tesseract_langs();
    if installed.is_empty() {
        return None;
    }
    let set: HashSet<&str> = installed.iter().map(String::as_str).collect();
    let mut picked: Vec<&'static str> = Vec::new();
    let mut push_if = |code: &'static str| {
        if set.contains(code) && !picked.contains(&code) && picked.len() < 4 {
            picked.push(code);
        }
    };
    push_if(lang_to_tesseract(ui_lang));
    push_if("eng");
    for code in ["ukr", "pol", "deu", "fra", "spa", "ita", "por", "tur", "nld", "rus"] {
        push_if(code);
    }
    if picked.is_empty() {
        None
    } else {
        Some(picked.join("+"))
    }
}

fn run_tesseract_gray(
    gray: &[u8],
    pw: u32,
    ph: u32,
    lang_arg: Option<&str>,
    pass_bit: u8,
) -> Result<Vec<NormalizedLine>, String> {
    let mut png_bytes = Vec::new();
    PngEncoder::new_with_quality(
        Cursor::new(&mut png_bytes),
        CompressionType::Fast,
        FilterType::NoFilter,
    )
    .write_image(gray, pw, ph, ExtendedColorType::L8)
    .map_err(|e| format!("PNG encode for OCR failed: {e}"))?;

    let mut cmd = Command::new("tesseract");
    cmd.args(["stdin", "stdout", "--psm", "11"]);
    if let Some(langs) = lang_arg {
        cmd.args(["-l", langs]);
    }
    cmd.arg("tsv");
    let mut child = cmd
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
                pass_mask: pass_bit,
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
            orientation: TextOrientation::Deg0,
        });
    }

    Ok(out)
}

pub(super) fn recognize_normalized(
    img: &RgbaImage,
    lang: Language,
) -> Result<Vec<NormalizedLine>, String> {
    let w = img.width();
    let h = img.height();
    if w == 0 || h == 0 {
        return Ok(Vec::new());
    }

    let (pw, ph, gray) = prepare_grayscale_detail_l8(img);
    let lang_arg = build_tesseract_lang_arg(lang);
    let lang_ref = lang_arg.as_deref();
    let score_tag = lang_to_tesseract(lang);

    let raw_deg0 = run_tesseract_gray(&gray, pw, ph, lang_ref, 0b1)?;
    let (filtered_deg0, _) = filter_icon_hallucinations(img, raw_deg0, &[]);

    let deg0_mean_score = {
        let mut total = 0.0_f32;
        let mut cnt = 0usize;
        for l in &filtered_deg0 {
            for w in &l.words {
                total += score_word(&w.text, score_tag, lang);
                cnt += 1;
            }
        }
        if cnt == 0 { -10.0 } else { total / cnt as f32 }
    };

    // If 0° yields empty or very low-plausibility text, probe 180°, 90°, 270° and fuse.
    if filtered_deg0.is_empty() || deg0_mean_score < 0.7 {
        let mut runs = Vec::new();
        if !filtered_deg0.is_empty() {
            runs.push(EngineRun {
                lang_tag: score_tag.to_string(),
                orientation: TextOrientation::Deg0,
                pass_bit: 0b1,
                lines: filtered_deg0,
            });
        }
        for (orient, pass_bit) in [
            (TextOrientation::Deg180, 0b10u8),
            (TextOrientation::Deg90, 0b100u8),
            (TextOrientation::Deg270, 0b1000u8),
        ] {
            let (rw, rh, rbuf) = rotate_gray_buf(&gray, pw as usize, ph as usize, orient);
            if let Ok(raw_rot) = run_tesseract_gray(&rbuf, rw, rh, lang_ref, pass_bit) {
                let unrot = unrotate_lines(raw_rot, orient);
                let (filtered, _) = filter_icon_hallucinations(img, unrot, &[]);
                if !filtered.is_empty() {
                    runs.push(EngineRun {
                        lang_tag: score_tag.to_string(),
                        orientation: orient,
                        pass_bit,
                        lines: filtered,
                    });
                }
            }
        }
        return Ok(merge_engine_results(runs, lang));
    }

    Ok(filtered_deg0)
}
