use egui::{Pos2, Rect};
use image::RgbaImage;

use crate::settings::Language;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(target_os = "macos", target_os = "windows", test))]
mod preprocess;
#[cfg(target_os = "windows")]
mod windows;

#[derive(Debug, Clone)]
pub struct OcrWord {
    pub text: String,
    pub rect: Rect,
}

#[derive(Debug, Clone)]
pub struct OcrLine {
    pub rect: Rect,
    pub words: Vec<OcrWord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct TextCursor {
    pub word_idx: usize,
    pub char_idx: usize,
}

pub(super) struct NormalizedWord {
    pub(super) text: String,
    /// `[x0, y0, x1, y1]` in top-left normalized `[0.0, 1.0]` coordinates.
    pub(super) norm_rect: [f32; 4],
}

pub(super) struct NormalizedLine {
    pub(super) text: String,
    /// `[x0, y0, x1, y1]` in top-left normalized `[0.0, 1.0]` coordinates.
    pub(super) norm_rect: [f32; 4],
    pub(super) words: Vec<NormalizedWord>,
}

fn map_norm_rect(norm: [f32; 4], region: Rect) -> Rect {
    let x0 = region.min.x + norm[0].clamp(0.0, 1.0) * region.width();
    let y0 = region.min.y + norm[1].clamp(0.0, 1.0) * region.height();
    let x1 = region.min.x + norm[2].clamp(0.0, 1.0) * region.width();
    let y1 = region.min.y + norm[3].clamp(0.0, 1.0) * region.height();
    Rect::from_min_max(
        Pos2::new(x0.min(x1), y0.min(y1)),
        Pos2::new(x0.max(x1), y0.max(y1)),
    )
}

/// 10 ShotCraft UI languages + 5 most spoken world languages (excluding Russian).
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub(super) const OCR_LANGUAGES_15: [&str; 15] = [
    "en-US",
    "uk-UA",
    "es-ES",
    "fr-FR",
    "de-DE",
    "pl-PL",
    "it-IT",
    "pt-BR",
    "tr-TR",
    "nl-NL",
    "zh-Hans",
    "hi-IN",
    "ar-SA",
    "ja-JP",
    "ko-KR",
];

#[cfg_attr(target_os = "linux", allow(dead_code))]
pub(super) fn active_lang_bcp47(lang: Language) -> &'static str {
    match lang {
        Language::En => "en-US",
        Language::Uk => "uk-UA",
        Language::Es => "es-ES",
        Language::Fr => "fr-FR",
        Language::De => "de-DE",
        Language::Pl => "pl-PL",
        Language::It => "it-IT",
        Language::Pt => "pt-BR",
        Language::Tr => "tr-TR",
        Language::Nl => "nl-NL",
    }
}

#[cfg_attr(target_os = "linux", allow(dead_code))]
pub(super) fn prioritized_ocr_languages(lang: Language) -> Vec<&'static str> {
    let primary = active_lang_bcp47(lang);
    let mut out = Vec::with_capacity(OCR_LANGUAGES_15.len());
    out.push(primary);
    if primary != "en-US" {
        out.push("en-US");
    }
    for &code in &OCR_LANGUAGES_15 {
        if code != primary && code != "en-US" {
            out.push(code);
        }
    }
    out
}

/// Runs platform OCR on `img` and maps recognized line/word bounding boxes onto `region`
/// in global logical coordinates, sorted in reading order (top-to-bottom, left-to-right).
pub fn recognize_text_in_region(
    img: &RgbaImage,
    region: Rect,
    lang: Language,
) -> Result<Vec<OcrLine>, String> {
    if img.width() == 0 || img.height() == 0 || region.width() <= 0.0 || region.height() <= 0.0 {
        return Ok(Vec::new());
    }

    #[cfg(target_os = "macos")]
    let raw_lines = macos::recognize_normalized(img, lang)?;
    #[cfg(target_os = "windows")]
    let raw_lines = windows::recognize_normalized(img, lang)?;
    #[cfg(target_os = "linux")]
    let raw_lines = linux::recognize_normalized(img, lang)?;

    let mut lines: Vec<OcrLine> = raw_lines
        .into_iter()
        .filter(|l| !l.text.trim().is_empty())
        .map(|l| {
            let line_rect = map_norm_rect(l.norm_rect, region);
            let mut words: Vec<OcrWord> = l
                .words
                .into_iter()
                .filter(|w| !w.text.is_empty())
                .map(|w| OcrWord {
                    text: w.text,
                    rect: map_norm_rect(w.norm_rect, region),
                })
                .collect();
            if words.is_empty() {
                words.push(OcrWord {
                    text: l.text.clone(),
                    rect: line_rect,
                });
            }
            words.sort_by(|a, b| a.rect.min.x.total_cmp(&b.rect.min.x));
            OcrLine {
                rect: line_rect,
                words,
            }
        })
        .collect();

    // Sort lines in reading order: group roughly by vertical overlap, then left-to-right.
    lines.sort_by(|a, b| {
        let same_row = (a.rect.center().y - b.rect.center().y).abs()
            < a.rect.height().min(b.rect.height()) * 0.5;
        if same_row {
            a.rect.min.x.total_cmp(&b.rect.min.x)
        } else {
            a.rect.center().y.total_cmp(&b.rect.center().y)
        }
    });

    Ok(lines)
}

/// Flattened word reference with its parent line index for selection & rendering.
pub struct FlatWord<'a> {
    pub line_idx: usize,
    pub word: &'a OcrWord,
}

pub fn flatten_words(lines: &[OcrLine]) -> Vec<FlatWord<'_>> {
    let mut out = Vec::new();
    for (line_idx, line) in lines.iter().enumerate() {
        for word in &line.words {
            out.push(FlatWord { line_idx, word });
        }
    }
    out
}

/// Finds the closest `TextCursor` to `pos` among the recognized words.
pub fn hit_test_cursor(lines: &[OcrLine], pos: Pos2) -> Option<TextCursor> {
    let flat = flatten_words(lines);
    if flat.is_empty() {
        return None;
    }

    // Prefer a word whose bounding box directly contains `pos` (with small vertical tolerance).
    let mut best_idx = 0usize;
    let mut best_dist = f32::MAX;
    for (idx, fw) in flat.iter().enumerate() {
        let r = fw.word.rect;
        if r.expand2(egui::vec2(4.0, 4.0)).contains(pos) {
            best_idx = idx;
            break;
        }
        let dx = if pos.x < r.min.x {
            r.min.x - pos.x
        } else if pos.x > r.max.x {
            pos.x - r.max.x
        } else {
            0.0
        };
        let dy = if pos.y < r.min.y {
            r.min.y - pos.y
        } else if pos.y > r.max.y {
            pos.y - r.max.y
        } else {
            0.0
        };
        // Weight vertical distance higher so dragging stays on the intended line.
        let dist = dx * dx + (dy * 2.5) * (dy * 2.5);
        if dist < best_dist {
            best_dist = dist;
            best_idx = idx;
        }
    }

    let word = flat[best_idx].word;
    let n_chars = word.text.chars().count();
    let char_idx = if word.rect.width() > 1.0 && n_chars > 0 {
        let frac = ((pos.x - word.rect.min.x) / word.rect.width()).clamp(0.0, 1.0);
        (frac * n_chars as f32).round() as usize
    } else {
        0
    };

    Some(TextCursor {
        word_idx: best_idx,
        char_idx: char_idx.min(n_chars),
    })
}

/// Returns the highlight rectangles (in global logical coordinates) for the selected range.
pub fn selection_highlight_rects(
    lines: &[OcrLine],
    a: TextCursor,
    b: TextCursor,
) -> Vec<Rect> {
    let flat = flatten_words(lines);
    if flat.is_empty() {
        return Vec::new();
    }
    let (start, end) = if a <= b { (a, b) } else { (b, a) };
    let mut rects = Vec::new();

    for (idx, fw) in flat.iter().enumerate() {
        if idx < start.word_idx || idx > end.word_idx {
            continue;
        }
        let r = fw.word.rect;
        let n_chars = fw.word.text.chars().count().max(1);
        let c0 = if idx == start.word_idx {
            start.char_idx.min(n_chars)
        } else {
            0
        };
        let c1 = if idx == end.word_idx {
            end.char_idx.min(n_chars)
        } else {
            n_chars
        };
        if c1 <= c0 && idx == start.word_idx && idx == end.word_idx {
            continue;
        }
        let x0 = r.min.x + r.width() * (c0 as f32 / n_chars as f32);
        let x1 = r.min.x + r.width() * (c1 as f32 / n_chars as f32);
        if x1 > x0 + 0.5 {
            rects.push(Rect::from_min_max(Pos2::new(x0, r.min.y), Pos2::new(x1, r.max.y)));
        }
    }

    rects
}

/// Extracts the plain text corresponding to the `[a, b]` cursor range, preserving spaces and newlines.
pub fn extract_selected_text(lines: &[OcrLine], a: TextCursor, b: TextCursor) -> String {
    let flat = flatten_words(lines);
    if flat.is_empty() {
        return String::new();
    }
    let (start, end) = if a <= b { (a, b) } else { (b, a) };
    let mut out = String::new();
    let mut prev_line: Option<usize> = None;

    for (idx, fw) in flat.iter().enumerate() {
        if idx < start.word_idx || idx > end.word_idx {
            continue;
        }
        let n_chars = fw.word.text.chars().count();
        let c0 = if idx == start.word_idx {
            start.char_idx.min(n_chars)
        } else {
            0
        };
        let c1 = if idx == end.word_idx {
            end.char_idx.min(n_chars)
        } else {
            n_chars
        };
        if c1 <= c0 {
            continue;
        }
        let slice: String = fw.word.text.chars().skip(c0).take(c1 - c0).collect();
        if let Some(pl) = prev_line {
            if fw.line_idx != pl {
                out.push('\n');
            } else {
                out.push(' ');
            }
        }
        out.push_str(&slice);
        prev_line = Some(fw.line_idx);
    }

    out
}

/// Returns a cursor range covering all recognized words.
pub fn select_all_range(lines: &[OcrLine]) -> Option<(TextCursor, TextCursor)> {
    let flat = flatten_words(lines);
    let last = flat.last()?;
    Some((
        TextCursor {
            word_idx: 0,
            char_idx: 0,
        },
        TextCursor {
            word_idx: flat.len() - 1,
            char_idx: last.word.text.chars().count(),
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_lines() -> Vec<OcrLine> {
        vec![
            OcrLine {
                rect: Rect::from_min_max(Pos2::new(10.0, 10.0), Pos2::new(110.0, 30.0)),
                words: vec![
                    OcrWord {
                        text: "Hello".to_string(),
                        rect: Rect::from_min_max(Pos2::new(10.0, 10.0), Pos2::new(55.0, 30.0)),
                    },
                    OcrWord {
                        text: "world".to_string(),
                        rect: Rect::from_min_max(Pos2::new(62.0, 10.0), Pos2::new(110.0, 30.0)),
                    },
                ],
            },
            OcrLine {
                rect: Rect::from_min_max(Pos2::new(10.0, 40.0), Pos2::new(120.0, 60.0)),
                words: vec![
                    OcrWord {
                        text: "Привіт".to_string(),
                        rect: Rect::from_min_max(Pos2::new(10.0, 40.0), Pos2::new(65.0, 60.0)),
                    },
                    OcrWord {
                        text: "світ".to_string(),
                        rect: Rect::from_min_max(Pos2::new(72.0, 40.0), Pos2::new(120.0, 60.0)),
                    },
                ],
            },
        ]
    }

    #[test]
    fn extract_partial_and_multiline_selection() {
        let lines = sample_lines();
        let a = TextCursor {
            word_idx: 1,
            char_idx: 0,
        };
        let b = TextCursor {
            word_idx: 2,
            char_idx: 6,
        };
        assert_eq!(extract_selected_text(&lines, a, b), "world\nПривіт");
        // Reversed drag order produces identical text.
        assert_eq!(extract_selected_text(&lines, b, a), "world\nПривіт");
    }

    #[test]
    fn select_all_covers_everything() {
        let lines = sample_lines();
        let (a, b) = select_all_range(&lines).unwrap();
        assert_eq!(
            extract_selected_text(&lines, a, b),
            "Hello world\nПривіт світ"
        );
    }

    #[test]
    fn hit_test_and_highlight_rects() {
        let lines = sample_lines();
        let c = hit_test_cursor(&lines, Pos2::new(32.5, 20.0)).unwrap();
        assert_eq!(c.word_idx, 0);
        assert!(c.char_idx >= 2 && c.char_idx <= 3);

        let rects = selection_highlight_rects(
            &lines,
            TextCursor {
                word_idx: 0,
                char_idx: 0,
            },
            TextCursor {
                word_idx: 1,
                char_idx: 5,
            },
        );
        assert_eq!(rects.len(), 2);
    }

    #[test]
    fn ocr_languages_has_15_without_russian_and_prioritizes_active() {
        let langs = prioritized_ocr_languages(Language::Uk);
        assert_eq!(langs.len(), 15);
        assert_eq!(langs[0], "uk-UA");
        assert_eq!(langs[1], "en-US");
        assert!(!langs.contains(&"ru-RU"));
    }
}
