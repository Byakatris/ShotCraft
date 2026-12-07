use image::RgbaImage;
use windows::Globalization::Language as WinLanguage;
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

use crate::settings::Language;

use super::preprocess::{
    build_uncovered_keycap_strip, invert_rgba, map_strip_words_to_lines, sampled_mean_luma,
};
use super::{prioritized_ocr_languages, NormalizedLine, NormalizedWord};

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

fn run_winrt_ocr(engine: &OcrEngine, src: &RgbaImage) -> Result<Vec<NormalizedLine>, String> {
    let w = src.width();
    let h = src.height();
    if w == 0 || h == 0 {
        return Ok(Vec::new());
    }

    let writer = DataWriter::new().map_err(|e| format!("DataWriter failed: {e}"))?;
    writer
        .WriteBytes(src.as_raw())
        .map_err(|e| format!("WriteBytes failed: {e}"))?;
    let buf = writer
        .DetachBuffer()
        .map_err(|e| format!("DetachBuffer failed: {e}"))?;

    let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
        &buf,
        BitmapPixelFormat::Rgba8,
        w as i32,
        h as i32,
        BitmapAlphaMode::Straight,
    )
    .map_err(|e| format!("SoftwareBitmap failed: {e}"))?;

    let async_op = engine
        .RecognizeAsync(&bitmap)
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
        });
    }

    Ok(out)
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

    // Invert dark UIs so light text becomes crisp dark-on-light for WinRT OcrEngine,
    // and upscale 1x/small captures so small UI labels are detected reliably.
    let inverted_storage = if sampled_mean_luma(img) < 128 {
        Some(invert_rgba(img))
    } else {
        None
    };
    let contrast_img = inverted_storage.as_ref().unwrap_or(img);

    let upscaled;
    let src = if orig_w < 1600 && orig_h < 1200 {
        upscaled = image::imageops::resize(
            contrast_img,
            orig_w * 2,
            orig_h * 2,
            image::imageops::FilterType::Triangle,
        );
        &upscaled
    } else {
        contrast_img
    };

    let _com = ComGuard::new_mta();

    let engine = OcrEngine::TryCreateFromUserProfileLanguages()
        .or_else(|err| {
            for tag in prioritized_ocr_languages(lang) {
                let htag = windows::core::HSTRING::from(tag);
                if let Ok(win_lang) = WinLanguage::CreateLanguage(&htag)
                    && let Ok(eng) = OcrEngine::TryCreateFromLanguage(&win_lang)
                {
                    return Ok(eng);
                }
            }
            Err(err)
        })
        .map_err(|e| format!("Windows OCR engine unavailable: {e}"))?;

    let mut lines = run_winrt_ocr(&engine, src)?;

    // Rescue any remaining uncovered boxed single-glyph ROIs (e.g. [1]..[4]) in one batched strip.
    let covered: Vec<[f32; 4]> = lines
        .iter()
        .flat_map(|l| l.words.iter().map(|w| w.norm_rect))
        .collect();
    if let Some(strip) = build_uncovered_keycap_strip(img, &covered) {
        let strip_engine = WinLanguage::CreateLanguage(&windows::core::HSTRING::from("en-US"))
            .and_then(|l| OcrEngine::TryCreateFromLanguage(&l))
            .unwrap_or_else(|_| engine.clone());
        if let Ok(strip_lines) = run_winrt_ocr(&strip_engine, &strip.image) {
            let strip_words: Vec<NormalizedWord> =
                strip_lines.into_iter().flat_map(|l| l.words).collect();
            lines.extend(map_strip_words_to_lines(&strip, &strip_words));
        }
    }

    Ok(lines)
}
