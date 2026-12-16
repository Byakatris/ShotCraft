use image::RgbaImage;
use windows::Globalization::Language as WinLanguage;
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

use crate::settings::Language;

use super::icon_filter::filter_icon_hallucinations;
use super::preprocess::{merge_with_consensus, prepare_grayscale_detail_capped, sampled_mean_luma};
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

fn run_winrt_ocr_buf(
    engine: &OcrEngine,
    raw: &[u8],
    w: u32,
    h: u32,
    fmt: BitmapPixelFormat,
    alpha: BitmapAlphaMode,
    pass_bit: u8,
) -> Result<Vec<NormalizedLine>, String> {
    if w == 0 || h == 0 {
        return Ok(Vec::new());
    }

    let writer = DataWriter::new().map_err(|e| format!("DataWriter failed: {e}"))?;
    writer
        .WriteBytes(raw)
        .map_err(|e| format!("WriteBytes failed: {e}"))?;
    let buf = writer
        .DetachBuffer()
        .map_err(|e| format!("DetachBuffer failed: {e}"))?;

    let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
        &buf,
        fmt,
        w as i32,
        h as i32,
        alpha,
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

    let max_dim = OcrEngine::MaxImageDimension().unwrap_or(2600);
    let mean_luma = sampled_mean_luma(img);
    let (gw, gh, gray_buf) = prepare_grayscale_detail_capped(img, mean_luma, max_dim);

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

    let (mut lines, rejected) = filter_icon_hallucinations(
        img,
        run_winrt_ocr_buf(
            &engine,
            pass1_img.as_raw(),
            pass1_img.width(),
            pass1_img.height(),
            BitmapPixelFormat::Rgba8,
            BitmapAlphaMode::Straight,
            0b1,
        )?,
        &[],
    );
    let neighbors: Vec<[f32; 4]> = lines
        .iter()
        .flat_map(|l| l.words.iter())
        .filter(|w| w.text.chars().filter(|c| c.is_alphanumeric()).count() >= 2)
        .map(|w| w.norm_rect)
        .take(12)
        .collect();

    // Pass 2: general-purpose border-dissolving 2x Gray8 image (capped to WinRT MaxImageDimension)
    if let Ok(extra) = run_winrt_ocr_buf(
        &engine,
        &gray_buf,
        gw,
        gh,
        BitmapPixelFormat::Gray8,
        BitmapAlphaMode::Ignore,
        0b10,
    ) {
        let (filtered_extra, _) = filter_icon_hallucinations(img, extra, &neighbors);
        merge_with_consensus(&mut lines, filtered_extra, &rejected, |_| true);
    }

    Ok(lines)
}
