use std::collections::HashSet;

use image::RgbaImage;
use windows::Globalization::Language as WinLanguage;
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

use crate::settings::Language;

use super::icon_filter::filter_icon_hallucinations;
use super::multilingual::{
    lang_script_family, merge_engine_results, primary_subtag, rotate_gray_buf, unrotate_lines,
    EngineRun, ScriptFamily,
};
use super::preprocess::{prepare_grayscale_detail_capped, sampled_mean_luma};
use super::{active_lang_bcp47, prioritized_ocr_languages, NormalizedLine, NormalizedWord, TextOrientation};

struct ComGuard(bool);

impl ComGuard {
    fn new_mta() -> Self {
        // SAFETY: Initializes COM/WinRT on the current OCR worker thread.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self(hr.is_ok())
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: Paired with `CoInitializeEx` on the same thread.
            unsafe { CoUninitialize() };
        }
    }
}

fn create_software_bitmap(
    raw: &[u8],
    w: u32,
    h: u32,
    fmt: BitmapPixelFormat,
    alpha: BitmapAlphaMode,
) -> Result<SoftwareBitmap, String> {
    if w == 0 || h == 0 {
        return Err("Empty bitmap dimensions".to_string());
    }
    let writer = DataWriter::new().map_err(|e| format!("DataWriter failed: {e}"))?;
    writer
        .WriteBytes(raw)
        .map_err(|e| format!("WriteBytes failed: {e}"))?;
    let buf = writer
        .DetachBuffer()
        .map_err(|e| format!("DetachBuffer failed: {e}"))?;

    SoftwareBitmap::CreateCopyWithAlphaFromBuffer(&buf, fmt, w as i32, h as i32, alpha)
        .map_err(|e| format!("SoftwareBitmap failed: {e}"))
}

fn run_winrt_ocr_bitmap(
    engine: &OcrEngine,
    bitmap: &SoftwareBitmap,
    w: u32,
    h: u32,
    pass_bit: u8,
) -> Result<Vec<NormalizedLine>, String> {
    if w == 0 || h == 0 {
        return Ok(Vec::new());
    }

    let async_op = engine
        .RecognizeAsync(bitmap)
        .map_err(|e| format!("RecognizeAsync failed: {e}"))?;
    let result = async_op
        .join()
        .map_err(|e| format!("OCR recognition failed: {e}"))?;

    let lines = result
        .Lines()
        .map_err(|e| format!("OCR Lines() failed: {e}"))?;

    let fw = w as f32;
    let fh = h as f32;
    let mut out = Vec::new();

    for line in lines {
        let line_text = line.Text().map(|s| s.to_string_lossy()).unwrap_or_default();
        if line_text.trim().is_empty() {
            continue;
        }
        let mut words = Vec::new();
        let mut min_x = 1.0_f32;
        let mut min_y = 1.0_f32;
        let mut max_x = 0.0_f32;
        let mut max_y = 0.0_f32;

        if let Ok(win_words) = line.Words() {
            for word in win_words {
                let w_text = word.Text().map(|s| s.to_string_lossy()).unwrap_or_default();
                if w_text.is_empty() {
                    continue;
                }
                if let Ok(r) = word.BoundingRect() {
                    let x0 = (r.X / fw).clamp(0.0, 1.0);
                    let y0 = (r.Y / fh).clamp(0.0, 1.0);
                    let x1 = ((r.X + r.Width) / fw).clamp(0.0, 1.0);
                    let y1 = ((r.Y + r.Height) / fh).clamp(0.0, 1.0);
                    min_x = min_x.min(x0);
                    min_y = min_y.min(y0);
                    max_x = max_x.max(x1);
                    max_y = max_y.max(y1);
                    words.push(NormalizedWord {
                        text: w_text,
                        norm_rect: [x0, y0, x1, y1],
                        confidence: 0.85,
                        cand_margin: 0.7,
                        pass_mask: pass_bit,
                        pass_exact_agree: false,
                    });
                }
            }
        }

        if words.is_empty() {
            continue;
        }
        out.push(NormalizedLine {
            text: line_text,
            norm_rect: [min_x, min_y, max_x.max(min_x), max_y.max(min_y)],
            words,
            orientation: TextOrientation::Deg0,
        });
    }

    Ok(out)
}

fn select_available_languages(ui_lang: Language) -> Vec<String> {
    let mut available: Vec<String> = Vec::new();
    if let Ok(langs) = OcrEngine::AvailableRecognizerLanguages() {
        for wl in langs {
            if let Ok(tag) = wl.LanguageTag() {
                let s = tag.to_string_lossy();
                if !s.is_empty() {
                    available.push(s);
                }
            }
        }
    }

    if available.is_empty() {
        return Vec::new();
    }

    let mut selected: Vec<String> = Vec::new();
    let mut seen_primaries: HashSet<String> = HashSet::new();
    let mut try_add = |tag: &str| -> bool {
        let p = primary_subtag(tag);
        if seen_primaries.insert(p) {
            selected.push(tag.to_string());
        }
        selected.len() >= 4
    };

    // 1. Active ShotCraft UI language first (exact match or primary subtag match)
    let ui_tag = active_lang_bcp47(ui_lang);
    let ui_primary = primary_subtag(ui_tag);
    if let Some(m) = available
        .iter()
        .find(|t| t.eq_ignore_ascii_case(ui_tag))
        .or_else(|| available.iter().find(|t| primary_subtag(t) == ui_primary))
        && try_add(m)
    {
        return selected;
    }

    // 2. English second (ubiquitous in UIs, logs, code, and mixed documents)
    if let Some(m) = available
        .iter()
        .find(|t| t.eq_ignore_ascii_case("en-US"))
        .or_else(|| available.iter().find(|t| primary_subtag(t) == "en"))
        && try_add(m)
    {
        return selected;
    }

    // 3. Remaining ShotCraft prioritized languages in order
    for code in prioritized_ocr_languages(ui_lang) {
        let cp = primary_subtag(code);
        if let Some(m) = available
            .iter()
            .find(|t| t.eq_ignore_ascii_case(code))
            .or_else(|| available.iter().find(|t| primary_subtag(t) == cp))
            && try_add(m)
        {
            return selected;
        }
    }

    // 4. Any other installed OS OCR languages (e.g. `ru` when only en-US + ru are installed)
    for tag in &available {
        if try_add(tag) {
            break;
        }
    }

    selected
}

fn select_script_representative_langs(selected: &[String]) -> Vec<String> {
    let mut reps: Vec<String> = Vec::new();
    let mut seen_scripts: HashSet<ScriptFamily> = HashSet::new();
    for tag in selected {
        let sc = lang_script_family(tag);
        if seen_scripts.insert(sc) {
            reps.push(tag.clone());
            if reps.len() >= 3 {
                return reps;
            }
        }
    }
    reps
}

fn create_engine_for_tag(tag: &str) -> Result<OcrEngine, String> {
    if tag == "default" {
        return OcrEngine::TryCreateFromUserProfileLanguages()
            .map_err(|e| format!("Windows default OCR engine unavailable: {e}"));
    }
    let htag = windows::core::HSTRING::from(tag);
    let win_lang = WinLanguage::CreateLanguage(&htag)
        .map_err(|e| format!("WinLanguage({tag}) failed: {e}"))?;
    OcrEngine::TryCreateFromLanguage(&win_lang)
        .map_err(|e| format!("OcrEngine({tag}) failed: {e}"))
}

pub(super) fn recognize_normalized(
    img: &RgbaImage,
    lang: Language,
) -> Result<Vec<NormalizedLine>, String> {
    let orig_w = img.width();
    let orig_h = img.height();
    if orig_w == 0 || orig_h == 0 {
        return Ok(Vec::new());
    }

    let _com = ComGuard::new_mta();

    let mut selected_langs = select_available_languages(lang);
    if selected_langs.is_empty() {
        // Fallback if AvailableRecognizerLanguages() returned empty
        let mut found = None;
        if OcrEngine::TryCreateFromUserProfileLanguages().is_ok() {
            found = Some("default".to_string());
        } else {
            for tag in prioritized_ocr_languages(lang) {
                if create_engine_for_tag(tag).is_ok() {
                    found = Some(tag.to_string());
                    break;
                }
            }
        }
        match found {
            Some(tag) => selected_langs.push(tag),
            None => return Err("Windows OCR engine unavailable".to_string()),
        }
    }

    let detail_langs = select_script_representative_langs(&selected_langs);
    let max_dim = OcrEngine::MaxImageDimension().unwrap_or(2600);

    // Create one OcrEngine per unique selected language tag and reuse across all passes/orientations.
    let engines: Vec<(String, OcrEngine)> = selected_langs
        .iter()
        .filter_map(|tag| create_engine_for_tag(tag).ok().map(|eng| (tag.clone(), eng)))
        .collect();
    if engines.is_empty() {
        return Err("Windows OCR engine unavailable".to_string());
    }
    let detail_indices: Vec<usize> = engines
        .iter()
        .enumerate()
        .filter(|(_, (tag, _))| detail_langs.iter().any(|d| d == tag))
        .map(|(idx, _)| idx)
        .collect();

    // Clamp Pass 1 dimensions to `max_dim` so 4K/ultrawide captures never fail WinRT RecognizeAsync.
    let pass1_resized = if orig_w > max_dim || orig_h > max_dim {
        let scale = (max_dim as f32 / orig_w.max(orig_h) as f32).min(1.0);
        let nw = ((orig_w as f32 * scale).floor() as u32).clamp(1, max_dim);
        let nh = ((orig_h as f32 * scale).floor() as u32).clamp(1, max_dim);
        Some(image::imageops::resize(
            img,
            nw,
            nh,
            image::imageops::FilterType::Triangle,
        ))
    } else {
        None
    };
    let pass1_img = pass1_resized.as_ref().unwrap_or(img);
    let pass1_w = pass1_img.width();
    let pass1_h = pass1_img.height();
    let pass1_bmp = create_software_bitmap(
        pass1_img.as_raw(),
        pass1_w,
        pass1_h,
        BitmapPixelFormat::Rgba8,
        BitmapAlphaMode::Straight,
    )?;

    // Overlap grayscale/rotation preprocessing with 0° Pass 1 workers, sharing 1 SoftwareBitmap per orientation.
    let runs: Vec<EngineRun> = std::thread::scope(|s| {
        let mut handles = Vec::new();

        // 0° Pass 1 starts immediately on native RGBA8 across all selected languages (up to 4)
        for (tag, eng) in &engines {
            let tag_ref = tag.as_str();
            let bmp_ref = &pass1_bmp;
            handles.push(s.spawn(move || -> Result<EngineRun, String> {
                let _com = ComGuard::new_mta();
                let raw_lines = run_winrt_ocr_bitmap(eng, bmp_ref, pass1_w, pass1_h, 0b1)?;
                let (filtered, _) = filter_icon_hallucinations(img, raw_lines, &[]);
                Ok(EngineRun {
                    lang_tag: tag_ref.to_string(),
                    orientation: TextOrientation::Deg0,
                    pass_bit: 0b1,
                    lines: filtered,
                })
            }));
        }

        // Concurrently build Gray8 detail + rotated bitmaps while 0° Pass 1 executes
        let mean_luma = sampled_mean_luma(img);
        let (gw, gh, gray_buf) = prepare_grayscale_detail_capped(img, mean_luma, max_dim);
        let rot_180 = rotate_gray_buf(&gray_buf, gw as usize, gh as usize, TextOrientation::Deg180);
        let rot_90 = rotate_gray_buf(&gray_buf, gw as usize, gh as usize, TextOrientation::Deg90);
        let rot_270 = rotate_gray_buf(&gray_buf, gw as usize, gh as usize, TextOrientation::Deg270);

        let gray_bmp = create_software_bitmap(
            &gray_buf,
            gw,
            gh,
            BitmapPixelFormat::Gray8,
            BitmapAlphaMode::Ignore,
        )
        .ok()
        .map(std::sync::Arc::new);
        let oriented_bmps = [
            (TextOrientation::Deg0, 0b10u8, gw, gh, gray_bmp),
            (
                TextOrientation::Deg180,
                0b100u8,
                rot_180.0,
                rot_180.1,
                create_software_bitmap(
                    &rot_180.2,
                    rot_180.0,
                    rot_180.1,
                    BitmapPixelFormat::Gray8,
                    BitmapAlphaMode::Ignore,
                )
                .ok()
                .map(std::sync::Arc::new),
            ),
            (
                TextOrientation::Deg90,
                0b1000u8,
                rot_90.0,
                rot_90.1,
                create_software_bitmap(
                    &rot_90.2,
                    rot_90.0,
                    rot_90.1,
                    BitmapPixelFormat::Gray8,
                    BitmapAlphaMode::Ignore,
                )
                .ok()
                .map(std::sync::Arc::new),
            ),
            (
                TextOrientation::Deg270,
                0b10000u8,
                rot_270.0,
                rot_270.1,
                create_software_bitmap(
                    &rot_270.2,
                    rot_270.0,
                    rot_270.1,
                    BitmapPixelFormat::Gray8,
                    BitmapAlphaMode::Ignore,
                )
                .ok()
                .map(std::sync::Arc::new),
            ),
        ];

        for (orient, pass_bit, bw, bh, bmp_opt) in oriented_bmps {
            let Some(bmp_arc) = bmp_opt else {
                continue;
            };
            for &eng_idx in &detail_indices {
                let (tag, eng) = &engines[eng_idx];
                let tag_ref = tag.as_str();
                let bmp_clone = std::sync::Arc::clone(&bmp_arc);
                handles.push(s.spawn(move || -> Result<EngineRun, String> {
                    let _com = ComGuard::new_mta();
                    let raw_lines = run_winrt_ocr_bitmap(eng, &bmp_clone, bw, bh, pass_bit)?;
                    let lines = if orient == TextOrientation::Deg0 {
                        raw_lines
                    } else {
                        unrotate_lines(raw_lines, orient)
                    };
                    let (filtered, _) = filter_icon_hallucinations(img, lines, &[]);
                    Ok(EngineRun {
                        lang_tag: tag_ref.to_string(),
                        orientation: orient,
                        pass_bit,
                        lines: filtered,
                    })
                }));
            }
        }

        let mut out = Vec::with_capacity(handles.len());
        for h in handles {
            if let Ok(Ok(run)) = h.join()
                && !run.lines.is_empty()
            {
                out.push(run);
            }
        }
        out
    });

    Ok(merge_engine_results(runs, lang))
}
