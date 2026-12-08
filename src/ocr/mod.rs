use egui::{Pos2, Rect};
use image::RgbaImage;

use crate::settings::Language;

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux", test))]
mod icon_filter;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux", test))]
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
    pub(super) confidence: f32,
    pub(super) cand_margin: f32,
    pub(super) pass_mask: u8,
    pub(super) pass_exact_agree: bool,
}

pub(super) struct NormalizedLine {
    pub(super) text: String,
    /// `[x0, y0, x1, y1]` in top-left normalized `[0.0, 1.0]` coordinates.
    pub(super) norm_rect: [f32; 4],
    pub(super) words: Vec<NormalizedWord>,
}

fn map_norm_rect(norm: [f32; 4], region: Rect) -> Rect {
    let clamp01 = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    let x0 = region.min.x + clamp01(norm[0]) * region.width();
    let y0 = region.min.y + clamp01(norm[1]) * region.height();
    let x1 = region.min.x + clamp01(norm[2]) * region.width();
    let y1 = region.min.y + clamp01(norm[3]) * region.height();
    Rect::from_min_max(
        Pos2::new(x0.min(x1), y0.min(y1)),
        Pos2::new(x0.max(x1), y0.max(y1)),
    )
}

/// 10 ShotCraft UI languages (excluding Russian).
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub(super) const OCR_LANGUAGES: [&str; 10] = [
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
    let mut out = Vec::with_capacity(OCR_LANGUAGES.len());
    out.push(primary);
    if primary != "en-US" {
        out.push("en-US");
    }
    for &code in &OCR_LANGUAGES {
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

    let lines: Vec<OcrLine> = raw_lines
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

    // Recursive XY-Cut++ multi-column layout + median-based row clustering & segment merging,
    // followed by post-merge row-level UI chrome filtering.
    let merged = layout_and_merge_lines(lines);
    Ok(icon_filter::filter_row_ui_chrome_ocr(img, region, merged))
}

fn rect_overlap_min(a: Rect, b: Rect) -> f32 {
    let inter = a.intersect(b);
    if inter.width() <= 0.0 || inter.height() <= 0.0 {
        return 0.0;
    }
    let inter_area = inter.width() * inter.height();
    let min_area = (a.width() * a.height()).min(b.width() * b.height()).max(1e-5);
    inter_area / min_area
}

fn median_f32(vals: &mut [f32]) -> f32 {
    if vals.is_empty() {
        return 0.0;
    }
    vals.sort_by(f32::total_cmp);
    vals[vals.len() / 2]
}

fn xy_cut_order(mut lines: Vec<OcrLine>, med_h: f32, depth: usize) -> Vec<OcrLine> {
    if lines.len() <= 2 || depth >= 6 {
        return lines;
    }

    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for l in &lines {
        min_x = min_x.min(l.rect.min.x);
        min_y = min_y.min(l.rect.min.y);
        max_x = max_x.max(l.rect.max.x);
        max_y = max_y.max(l.rect.max.y);
    }
    let region_w = (max_x - min_x).max(1.0);

    // 1. Try horizontal gutter split (>= 1.6 * med_h) first
    lines.sort_by(|a, b| a.rect.min.y.total_cmp(&b.rect.min.y));
    let mut running_max_y = lines[0].rect.max.y;
    let mut best_h_split: Option<(usize, f32)> = None;
    for (i, l) in lines.iter().enumerate().skip(1) {
        let gap = l.rect.min.y - running_max_y;
        if gap >= med_h * 1.6
            && best_h_split.is_none_or(|(_, bg)| gap > bg)
        {
            best_h_split = Some((i, gap));
        }
        running_max_y = running_max_y.max(l.rect.max.y);
    }
    if let Some((split_idx, _)) = best_h_split {
        let right = lines.split_off(split_idx);
        let mut out = xy_cut_order(lines, med_h, depth + 1);
        out.extend(xy_cut_order(right, med_h, depth + 1));
        return out;
    }

    // 2. Try vertical column gutter split (ignoring wide spanning headers)
    if region_w > med_h * 6.0 {
        let non_spanning: Vec<&OcrLine> = lines
            .iter()
            .filter(|l| l.rect.width() <= region_w * 0.65)
            .collect();
        let mut x_sorted: Vec<(f32, f32)> = non_spanning
            .iter()
            .map(|l| (l.rect.min.x, l.rect.max.x))
            .collect();
        if x_sorted.len() >= 4 {
            x_sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut running_max_x = x_sorted[0].1;
            let mut best_v_split: Option<(f32, f32)> = None;
            let min_gutter = (med_h * 1.8).max(20.0);
            for &(lx0, lx1) in x_sorted.iter().skip(1) {
                let gap = lx0 - running_max_x;
                if gap >= min_gutter {
                    let cut_x = (running_max_x + lx0) * 0.5;
                    let left_cnt = non_spanning.iter().filter(|l| l.rect.max.x <= cut_x).count();
                    let right_cnt = non_spanning.iter().filter(|l| l.rect.min.x >= cut_x).count();
                    let spans_cut = non_spanning
                        .iter()
                        .any(|l| l.rect.min.x < cut_x && l.rect.max.x > cut_x);
                    if !spans_cut
                        && left_cnt >= 2
                        && right_cnt >= 2
                        && best_v_split.is_none_or(|(_, bg)| gap > bg)
                    {
                        best_v_split = Some((cut_x, gap));
                    }
                }
                running_max_x = running_max_x.max(lx1);
            }
            if let Some((cut_x, _)) = best_v_split {
                let mut spanning = Vec::new();
                let mut left = Vec::new();
                let mut right = Vec::new();
                for l in lines {
                    if l.rect.width() > region_w * 0.65 {
                        spanning.push(l);
                    } else if l.rect.max.x <= cut_x {
                        left.push(l);
                    } else {
                        right.push(l);
                    }
                }
                let mut out = spanning;
                out.extend(xy_cut_order(left, med_h, depth + 1));
                out.extend(xy_cut_order(right, med_h, depth + 1));
                return out;
            }
        }
    }

    lines
}

fn layout_and_merge_lines(lines: Vec<OcrLine>) -> Vec<OcrLine> {
    if lines.is_empty() {
        return lines;
    }
    let mut heights: Vec<f32> = lines.iter().map(|l| l.rect.height().max(4.0)).collect();
    let med_h = median_f32(&mut heights).max(8.0);
    let ordered_regions = xy_cut_order(lines, med_h, 0);

    // Group leaf-ordered lines into median-tracked visual rows without tall-box snowballing
    let mut rows: Vec<Vec<OcrLine>> = Vec::new();
    let mut row_cys: Vec<f32> = Vec::new();
    let mut row_hs: Vec<f32> = Vec::new();
    let mut row_y0s: Vec<f32> = Vec::new();
    let mut row_y1s: Vec<f32> = Vec::new();

    let insert_sorted = |v: &mut Vec<f32>, val: f32| {
        let pos = v.partition_point(|&x| x < val);
        v.insert(pos, val);
    };

    for line in ordered_regions {
        let cy = line.rect.center().y;
        let lh = line.rect.height().max(1.0);
        let belongs = if !rows.is_empty() {
            let r_cy = row_cys[row_cys.len() / 2];
            let r_h = row_hs[row_hs.len() / 2].max(1.0);
            let r_y0 = row_y0s[row_y0s.len() / 2];
            let r_y1 = row_y1s[row_y1s.len() / 2];
            let min_h = lh.min(r_h);
            let max_h = lh.max(r_h);
            let y_overlap = (line.rect.max.y.min(r_y1) - line.rect.min.y.max(r_y0)).max(0.0);
            max_h <= min_h * 2.2
                && (y_overlap >= 0.50 * min_h || (cy - r_cy).abs() <= 0.45 * min_h)
        } else {
            false
        };

        if belongs {
            insert_sorted(&mut row_cys, cy);
            insert_sorted(&mut row_hs, lh);
            insert_sorted(&mut row_y0s, line.rect.min.y);
            insert_sorted(&mut row_y1s, line.rect.max.y);
            rows.last_mut().unwrap().push(line);
        } else {
            row_cys.clear();
            row_hs.clear();
            row_y0s.clear();
            row_y1s.clear();
            row_cys.push(cy);
            row_hs.push(lh);
            row_y0s.push(line.rect.min.y);
            row_y1s.push(line.rect.max.y);
            rows.push(vec![line]);
        }
    }

    let mut out = Vec::new();
    for mut row in rows {
        row.sort_by(|a, b| a.rect.min.x.total_cmp(&b.rect.min.x));
        let mut merged_row: Vec<OcrLine> = Vec::with_capacity(row.len());
        for seg in row {
            if let Some(prev) = merged_row.last_mut() {
                let row_h = prev.rect.height().min(seg.rect.height()).max(6.0);
                let gap = seg.rect.min.x - prev.rect.max.x;
                if gap <= row_h * 1.8 {
                    for w in seg.words {
                        let dup = prev
                            .words
                            .iter()
                            .any(|ew| rect_overlap_min(ew.rect, w.rect) >= 0.45);
                        if !dup {
                            prev.words.push(w);
                        }
                    }
                    prev.words
                        .sort_by(|a, b| a.rect.min.x.total_cmp(&b.rect.min.x));
                    prev.rect = prev.rect.union(seg.rect);
                    continue;
                }
            }
            merged_row.push(seg);
        }
        out.extend(merged_row);
    }
    out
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

fn char_rel_width(ch: char) -> f32 {
    match ch {
        'i' | 'l' | 'I' | '1' | '|' | '!' | '.' | ',' | ':' | ';' | '\'' | 'і' | 'ї' | 'І' | 'Ї' => 0.38,
        'f' | 'j' | 'r' | 't' | '(' | ')' | '[' | ']' | '-' | '/' | '\\' => 0.55,
        'm' | 'w' | 'M' | 'W' | '@' | '%' | 'ж' | 'ш' | 'щ' | 'ю' | 'Ж' | 'Ш' | 'Щ' | 'Ю' => 1.45,
        c if c.is_uppercase() => 1.15,
        _ => 1.00,
    }
}

fn char_x_offsets(text: &str, rect: Rect) -> Vec<f32> {
    let widths: Vec<f32> = text.chars().map(char_rel_width).collect();
    let total: f32 = widths.iter().sum::<f32>().max(1e-4);
    let mut xs = Vec::with_capacity(widths.len() + 1);
    let mut acc = 0.0_f32;
    xs.push(rect.min.x);
    for w in widths {
        acc += w;
        xs.push(rect.min.x + rect.width() * (acc / total));
    }
    xs
}

/// Finds the closest `TextCursor` to `pos` among the recognized words using line-first
/// hit-testing and proportional character widths.
pub fn hit_test_cursor(lines: &[OcrLine], pos: Pos2) -> Option<TextCursor> {
    let flat = flatten_words(lines);
    if flat.is_empty() {
        return None;
    }

    // 1. Exact word containment first (if multiple overlap, closest center.x)
    let mut best_idx = None;
    let mut best_exact_dx = f32::MAX;
    for (idx, fw) in flat.iter().enumerate() {
        let r = fw.word.rect;
        if r.contains(pos) {
            let dx = (r.center().x - pos.x).abs();
            if best_idx.is_none() || dx < best_exact_dx {
                best_exact_dx = dx;
                best_idx = Some(idx);
            }
        }
    }

    // 2. Line-first fallback: pick closest line vertically, then nearest word on that line
    let best_idx = best_idx.unwrap_or_else(|| {
        let mut target_line = 0usize;
        let mut best_line_dy = f32::MAX;
        for (li, line) in lines.iter().enumerate() {
            if line.words.is_empty() {
                continue;
            }
            if pos.y >= line.rect.min.y - 3.0 && pos.y <= line.rect.max.y + 3.0 {
                let dy = (pos.y - line.rect.center().y).abs();
                if dy < best_line_dy {
                    best_line_dy = dy;
                    target_line = li;
                }
            }
        }
        if best_line_dy == f32::MAX {
            for (li, line) in lines.iter().enumerate() {
                if line.words.is_empty() {
                    continue;
                }
                let dy = (pos.y - line.rect.center().y).abs();
                if dy < best_line_dy {
                    best_line_dy = dy;
                    target_line = li;
                }
            }
        }

        let mut chosen = 0usize;
        let mut best_dx = f32::MAX;
        for (idx, fw) in flat.iter().enumerate() {
            if fw.line_idx != target_line {
                continue;
            }
            let r = fw.word.rect;
            let dx = if pos.x < r.min.x {
                r.min.x - pos.x
            } else if pos.x > r.max.x {
                pos.x - r.max.x
            } else {
                0.0
            };
            if dx < best_dx {
                best_dx = dx;
                chosen = idx;
            }
        }
        chosen
    });

    let word = flat[best_idx].word;
    let offsets = char_x_offsets(&word.text, word.rect);
    let mut char_idx = 0usize;
    let mut best_cx = f32::MAX;
    for (ci, &x) in offsets.iter().enumerate() {
        let d = (pos.x - x).abs();
        if d < best_cx {
            best_cx = d;
            char_idx = ci;
        }
    }

    Some(TextCursor {
        word_idx: best_idx,
        char_idx,
    })
}

/// Returns continuous per-line highlight rectangles (in global logical coordinates) for the selected range.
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
    let mut rects: Vec<(usize, Rect)> = Vec::new();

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
        let (x0, x1) = if c0 == 0 && c1 == n_chars {
            (r.min.x, r.max.x)
        } else {
            let offsets = char_x_offsets(&fw.word.text, r);
            (
                offsets[c0.min(offsets.len() - 1)],
                offsets[c1.min(offsets.len() - 1)],
            )
        };
        if x1 > x0 + 0.5 {
            let slice_r = Rect::from_min_max(Pos2::new(x0, r.min.y), Pos2::new(x1, r.max.y));
            if let Some((prev_line, prev_r)) = rects.last_mut()
                && *prev_line == fw.line_idx
            {
                let h = prev_r.height().min(slice_r.height()).max(6.0);
                if slice_r.min.x - prev_r.max.x <= h * 2.2 {
                    *prev_r = prev_r.union(slice_r);
                    continue;
                }
            }
            rects.push((fw.line_idx, slice_r));
        }
    }

    rects.into_iter().map(|(_, r)| r).collect()
}

fn separator_between(prev: &OcrWord, cur: &OcrWord) -> &'static str {
    let h = prev.rect.height().min(cur.rect.height()).max(6.0);
    let gap = cur.rect.min.x - prev.rect.max.x;
    let prev_last = prev.text.chars().last();
    let cur_first = cur.text.chars().next();

    // Only glue touching fragments when at least one side is punctuation/path/bracket
    if gap <= 0.08 * h
        && (prev_last.is_some_and(|c| !c.is_alphanumeric())
            || cur_first.is_some_and(|c| !c.is_alphanumeric()))
    {
        return "";
    }
    if gap <= 0.45 * h
        && cur_first.is_some_and(|c| {
            matches!(
                c,
                ',' | '.' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '%' | '»' | '”' | '’' | '…'
            )
        })
    {
        return "";
    }
    if gap <= 0.45 * h
        && prev_last.is_some_and(|c| {
            matches!(
                c,
                '(' | '[' | '{' | '«' | '“' | '‘' | '$' | '€' | '£' | '¥' | '₴'
            )
        })
    {
        return "";
    }
    // Only glue tight path/hyphen separators when attached to an identifier (never standalone " - ")
    if gap <= 0.22 * h
        && prev.text.chars().count() > 1
        && (prev_last.is_some_and(|c| matches!(c, '/' | '\\' | '-' | '_'))
            || cur_first.is_some_and(|c| matches!(c, '/' | '\\')))
    {
        return "";
    }
    if gap >= 2.2 * h {
        return "\t";
    }
    " "
}

/// Extracts the plain text corresponding to the `[a, b]` cursor range, preserving gap-calibrated
/// punctuation spacing and newlines.
pub fn extract_selected_text(lines: &[OcrLine], a: TextCursor, b: TextCursor) -> String {
    let flat = flatten_words(lines);
    if flat.is_empty() {
        return String::new();
    }
    let (start, end) = if a <= b { (a, b) } else { (b, a) };
    let mut out = String::new();
    let mut prev: Option<(usize, &OcrWord)> = None;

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
        if let Some((pl, pw)) = prev {
            if fw.line_idx != pl {
                out.push('\n');
            } else {
                out.push_str(separator_between(pw, fw.word));
            }
        }
        out.push_str(&slice);
        prev = Some((fw.line_idx, fw.word));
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
        // Continuous per-line merge combines adjacent words on the same line into 1 rect
        assert_eq!(rects.len(), 1);
    }

    #[test]
    fn ocr_languages_has_10_without_russian_and_prioritizes_active() {
        let langs = prioritized_ocr_languages(Language::Uk);
        assert_eq!(langs.len(), 10);
        assert_eq!(langs[0], "uk-UA");
        assert_eq!(langs[1], "en-US");
        assert!(!langs.contains(&"ru-RU"));
    }

    #[test]
    fn cluster_and_merge_lines_joins_same_row_segments() {
        let seg1 = OcrLine {
            rect: Rect::from_min_max(Pos2::new(10.0, 10.0), Pos2::new(60.0, 28.0)),
            words: vec![OcrWord {
                text: "Hello".to_string(),
                rect: Rect::from_min_max(Pos2::new(10.0, 10.0), Pos2::new(60.0, 28.0)),
            }],
        };
        let seg2 = OcrLine {
            rect: Rect::from_min_max(Pos2::new(70.0, 11.0), Pos2::new(130.0, 27.0)),
            words: vec![OcrWord {
                text: "world".to_string(),
                rect: Rect::from_min_max(Pos2::new(70.0, 11.0), Pos2::new(130.0, 27.0)),
            }],
        };
        let seg3 = OcrLine {
            rect: Rect::from_min_max(Pos2::new(10.0, 42.0), Pos2::new(90.0, 60.0)),
            words: vec![OcrWord {
                text: "Next".to_string(),
                rect: Rect::from_min_max(Pos2::new(10.0, 42.0), Pos2::new(90.0, 60.0)),
            }],
        };
        let merged = layout_and_merge_lines(vec![seg3, seg2, seg1]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].words.len(), 2);
        assert_eq!(merged[0].words[0].text, "Hello");
        assert_eq!(merged[0].words[1].text, "world");
        assert_eq!(merged[1].words[0].text, "Next");
    }

    #[test]
    fn xy_cut_separates_two_columns_cleanly() {
        let mk = |t: &str, x0: f32, y0: f32, x1: f32, y1: f32| OcrLine {
            rect: Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x1, y1)),
            words: vec![OcrWord {
                text: t.to_string(),
                rect: Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x1, y1)),
            }],
        };
        let lines = vec![
            mk("Left1", 20.0, 20.0, 120.0, 40.0),
            mk("Right1", 300.0, 20.0, 400.0, 40.0),
            mk("Left2", 20.0, 50.0, 120.0, 70.0),
            mk("Right2", 300.0, 50.0, 400.0, 70.0),
        ];
        let ordered = layout_and_merge_lines(lines);
        let texts: Vec<&str> = ordered.iter().map(|l| l.words[0].text.as_str()).collect();
        assert_eq!(texts, vec!["Left1", "Left2", "Right1", "Right2"]);
    }

    #[test]
    fn separator_between_attaches_punctuation_and_paths() {
        let w = |t: &str, x0: f32, x1: f32| OcrWord {
            text: t.to_string(),
            rect: Rect::from_min_max(Pos2::new(x0, 10.0), Pos2::new(x1, 26.0)),
        };
        assert_eq!(separator_between(&w("Hello", 10.0, 50.0), &w(",", 52.0, 56.0)), "");
        assert_eq!(separator_between(&w("Hello", 10.0, 50.0), &w("world", 58.0, 100.0)), " ");
    }

    #[test]
    fn hit_test_prefers_exact_box_over_4px_expanded_neighbor() {
        let lines = vec![OcrLine {
            rect: Rect::from_min_max(Pos2::new(10.0, 10.0), Pos2::new(100.0, 30.0)),
            words: vec![
                OcrWord {
                    text: "left".to_string(),
                    rect: Rect::from_min_max(Pos2::new(10.0, 10.0), Pos2::new(50.0, 30.0)),
                },
                OcrWord {
                    text: "right".to_string(),
                    rect: Rect::from_min_max(Pos2::new(52.0, 10.0), Pos2::new(100.0, 30.0)),
                },
            ],
        }];
        let c = hit_test_cursor(&lines, Pos2::new(53.0, 20.0)).unwrap();
        assert_eq!(c.word_idx, 1);
    }
}
