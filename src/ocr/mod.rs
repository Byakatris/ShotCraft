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
mod multilingual;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux", test))]
mod preprocess;
#[cfg(target_os = "windows")]
mod windows;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TextOrientation {
    #[default]
    Deg0,
    Deg90,
    Deg180,
    Deg270,
}

#[derive(Debug, Clone)]
pub struct OcrWord {
    pub text: String,
    pub rect: Rect,
}

#[derive(Debug, Clone)]
pub struct OcrLine {
    pub rect: Rect,
    pub words: Vec<OcrWord>,
    /// Front-to-back OS window index (`None` = desktop/unowned background layer).
    pub window_id: Option<usize>,
    /// Logical text block ID (single-line UI phrase or tightly-spaced multi-line paragraph).
    pub block_id: usize,
    /// Selection-group ID (connected cluster of nearby blocks within the same `window_id`).
    pub group_id: usize,
    /// Detected reading orientation of this line (`Deg0`, `Deg90` CW, `Deg180`, `Deg270` CW).
    pub orientation: TextOrientation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct TextCursor {
    pub word_idx: usize,
    pub char_idx: usize,
}

#[derive(Clone)]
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
    pub(super) orientation: TextOrientation,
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

/// Returns the topmost OS window index (front-to-back Z-order) containing `pos`.
pub fn window_id_for_point(pos: Pos2, window_rects: &[Rect]) -> Option<usize> {
    window_rects.iter().position(|w| w.contains(pos))
}

fn window_id_for_rect(rect: Rect, window_rects: &[Rect]) -> Option<usize> {
    if window_rects.is_empty() {
        return None;
    }
    if let Some(id) = window_id_for_point(rect.center(), window_rects) {
        return Some(id);
    }
    let area = (rect.width() * rect.height()).max(1e-4);
    window_rects.iter().position(|w| {
        let inter = w.intersect(rect);
        inter.width() > 0.0
            && inter.height() > 0.0
            && (inter.width() * inter.height()) >= 0.25 * area
    })
}

/// Runs platform OCR on `img` and maps recognized line/word bounding boxes onto `region`
/// in global logical coordinates, partitioned by OS window, grouped into logical text blocks
/// and proximity selection groups.
pub fn recognize_text_in_region(
    img: &RgbaImage,
    region: Rect,
    lang: Language,
    window_rects: &[Rect],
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
            sort_words_for_orientation(&mut words, l.orientation);
            OcrLine {
                rect: line_rect,
                words,
                window_id: None,
                block_id: 0,
                group_id: 0,
                orientation: l.orientation,
            }
        })
        .collect();

    // Stage 1 & 2: split across window boundaries & wide gaps, merge rows per window, then filter UI chrome.
    let split = split_lines_by_window_and_gap(lines, window_rects);
    let merged = merge_rows_per_window(split);
    let filtered = icon_filter::filter_row_ui_chrome_ocr(img, region, merged);

    // Stage 3 & 4: re-tag window ownership cleanly after filtering, form logical blocks & proximity groups.
    let clean_split = split_lines_by_window_and_gap(filtered, window_rects);
    Ok(build_blocks_and_groups(clean_split))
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

struct UnionFind {
    parent: Vec<usize>,
}

impl UnionFind {
    fn new(n: usize) -> Self {
        Self {
            parent: (0..n).collect(),
        }
    }

    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            self.parent[x] = self.parent[self.parent[x]];
            x = self.parent[x];
        }
        x
    }

    fn union(&mut self, a: usize, b: usize) {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra != rb {
            self.parent[rb] = ra;
        }
    }
}

fn sort_words_for_orientation(words: &mut [OcrWord], orientation: TextOrientation) {
    match orientation {
        TextOrientation::Deg0 => {
            words.sort_by(|a, b| a.rect.min.x.total_cmp(&b.rect.min.x));
        }
        TextOrientation::Deg180 => {
            // Upside-down text reads right-to-left on screen (which is left-to-right when rotated 180°).
            words.sort_by(|a, b| b.rect.max.x.total_cmp(&a.rect.max.x));
        }
        TextOrientation::Deg90 => {
            // 90° CW rotated text reads top-to-bottom on screen.
            words.sort_by(|a, b| a.rect.min.y.total_cmp(&b.rect.min.y));
        }
        TextOrientation::Deg270 => {
            // 270° CW (90° CCW) rotated text reads bottom-to-top on screen.
            words.sort_by(|a, b| b.rect.max.y.total_cmp(&a.rect.max.y));
        }
    }
}

fn words_union_rect(words: &[OcrWord]) -> Rect {
    let mut r = words[0].rect;
    for w in words.iter().skip(1) {
        r = r.union(w.rect);
    }
    r
}

fn split_lines_by_window_and_gap(lines: Vec<OcrLine>, window_rects: &[Rect]) -> Vec<OcrLine> {
    const MAX_WORD_GAP_MULT: f32 = 2.5;
    let mut out = Vec::with_capacity(lines.len());
    for mut line in lines {
        if line.words.is_empty() {
            continue;
        }
        let orientation = line.orientation;
        sort_words_for_orientation(&mut line.words, orientation);

        let mut cur_words: Vec<OcrWord> = Vec::new();
        let mut cur_wid: Option<usize> = None;

        for word in line.words {
            let wid = window_id_for_rect(word.rect, window_rects);
            let split_here = if let Some(prev) = cur_words.last() {
                let (min_h, gap) = match orientation {
                    TextOrientation::Deg0 => (
                        prev.rect.height().min(word.rect.height()).max(6.0),
                        word.rect.min.x - prev.rect.max.x,
                    ),
                    TextOrientation::Deg180 => (
                        prev.rect.height().min(word.rect.height()).max(6.0),
                        horiz_gap(prev.rect, word.rect),
                    ),
                    TextOrientation::Deg90 | TextOrientation::Deg270 => (
                        prev.rect.width().min(word.rect.width()).max(6.0),
                        vert_gap(prev.rect, word.rect),
                    ),
                };
                wid != cur_wid || gap > min_h * MAX_WORD_GAP_MULT
            } else {
                false
            };

            if split_here && !cur_words.is_empty() {
                let rect = words_union_rect(&cur_words);
                out.push(OcrLine {
                    rect,
                    words: std::mem::take(&mut cur_words),
                    window_id: cur_wid,
                    block_id: 0,
                    group_id: 0,
                    orientation,
                });
            }
            if cur_words.is_empty() {
                cur_wid = wid;
            }
            cur_words.push(word);
        }

        if !cur_words.is_empty() {
            let rect = words_union_rect(&cur_words);
            out.push(OcrLine {
                rect,
                words: cur_words,
                window_id: cur_wid,
                block_id: 0,
                group_id: 0,
                orientation,
            });
        }
    }
    out
}

fn partition_by_window(lines: Vec<OcrLine>) -> Vec<(Option<usize>, Vec<OcrLine>)> {
    let mut parts: Vec<(Option<usize>, Vec<OcrLine>)> = Vec::new();
    for line in lines {
        if let Some((_, bucket)) = parts.iter_mut().find(|(wid, _)| *wid == line.window_id) {
            bucket.push(line);
        } else {
            parts.push((line.window_id, vec![line]));
        }
    }
    parts.sort_by_key(|(wid, _)| match wid {
        Some(i) => (0u8, *i),
        None => (1u8, usize::MAX),
    });
    parts
}

struct RowBucket {
    lines: Vec<OcrLine>,
    cys: Vec<f32>,
    hs: Vec<f32>,
    y0s: Vec<f32>,
    y1s: Vec<f32>,
}

impl RowBucket {
    fn new(line: OcrLine) -> Self {
        let cy = line.rect.center().y;
        let lh = line.rect.height().max(1.0);
        let y0 = line.rect.min.y;
        let y1 = line.rect.max.y;
        Self {
            lines: vec![line],
            cys: vec![cy],
            hs: vec![lh],
            y0s: vec![y0],
            y1s: vec![y1],
        }
    }

    fn median_cy(&self) -> f32 {
        self.cys[self.cys.len() / 2]
    }

    fn matches(&self, line: &OcrLine) -> Option<f32> {
        let cy = line.rect.center().y;
        let lh = line.rect.height().max(1.0);
        let r_cy = self.median_cy();
        let r_h = self.hs[self.hs.len() / 2].max(1.0);
        let r_y0 = self.y0s[self.y0s.len() / 2];
        let r_y1 = self.y1s[self.y1s.len() / 2];
        let min_h = lh.min(r_h);
        let max_h = lh.max(r_h);
        let y_overlap = (line.rect.max.y.min(r_y1) - line.rect.min.y.max(r_y0)).max(0.0);
        let dy = (cy - r_cy).abs();
        if max_h <= min_h * 2.2 && (y_overlap >= 0.50 * min_h || dy <= 0.45 * min_h) {
            Some(dy)
        } else {
            None
        }
    }

    fn push(&mut self, line: OcrLine) {
        let insert_sorted = |v: &mut Vec<f32>, val: f32| {
            let pos = v.partition_point(|&x| x < val);
            v.insert(pos, val);
        };
        insert_sorted(&mut self.cys, line.rect.center().y);
        insert_sorted(&mut self.hs, line.rect.height().max(1.0));
        insert_sorted(&mut self.y0s, line.rect.min.y);
        insert_sorted(&mut self.y1s, line.rect.max.y);
        self.lines.push(line);
    }
}

fn bucket_lines_into_visual_rows(mut lines: Vec<OcrLine>) -> Vec<RowBucket> {
    if lines.is_empty() {
        return Vec::new();
    }
    lines.sort_by(|a, b| {
        a.rect
            .min
            .y
            .total_cmp(&b.rect.min.y)
            .then_with(|| a.rect.min.x.total_cmp(&b.rect.min.x))
    });

    // Multi-row bucket matching prevents tall labels/CAD markers on the same Y band from splitting normal rows.
    let mut rows: Vec<RowBucket> = Vec::new();
    for line in lines {
        let mut best_row: Option<(usize, f32)> = None;
        for (idx, row) in rows.iter().enumerate() {
            if let Some(dy) = row.matches(&line)
                && best_row.is_none_or(|(_, best_dy)| dy < best_dy)
            {
                best_row = Some((idx, dy));
            }
        }
        if let Some((idx, _)) = best_row {
            rows[idx].push(line);
        } else {
            rows.push(RowBucket::new(line));
        }
    }
    rows.sort_by(|a, b| a.median_cy().total_cmp(&b.median_cy()));
    rows
}

fn merge_window_rows(lines: Vec<OcrLine>) -> Vec<OcrLine> {
    let mut deg0_lines = Vec::new();
    let mut rotated_lines = Vec::new();
    for line in lines {
        if line.orientation == TextOrientation::Deg0 {
            deg0_lines.push(line);
        } else {
            rotated_lines.push(line);
        }
    }

    let rows = bucket_lines_into_visual_rows(deg0_lines);
    let mut out = Vec::new();
    for mut bucket in rows {
        bucket
            .lines
            .sort_by(|a, b| a.rect.min.x.total_cmp(&b.rect.min.x));
        let mut merged_row: Vec<OcrLine> = Vec::with_capacity(bucket.lines.len());
        for seg in bucket.lines {
            if let Some(prev) = merged_row.last_mut() {
                let row_h = prev.rect.height().min(seg.rect.height()).max(6.0);
                let gap = seg.rect.min.x - prev.rect.max.x;
                if gap <= row_h * 2.5 {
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
                    prev.rect = words_union_rect(&prev.words);
                    continue;
                }
            }
            merged_row.push(seg);
        }
        out.extend(merged_row);
    }
    out.extend(rotated_lines);
    out
}

fn merge_rows_per_window(lines: Vec<OcrLine>) -> Vec<OcrLine> {
    let mut out = Vec::with_capacity(lines.len());
    for (_, bucket) in partition_by_window(lines) {
        out.extend(merge_window_rows(bucket));
    }
    out
}

fn horiz_gap(a: Rect, b: Rect) -> f32 {
    (a.min.x.max(b.min.x) - a.max.x.min(b.max.x)).max(0.0)
}

fn vert_gap(a: Rect, b: Rect) -> f32 {
    (a.min.y.max(b.min.y) - a.max.y.min(b.max.y)).max(0.0)
}

fn horiz_overlap(a: Rect, b: Rect) -> f32 {
    (a.max.x.min(b.max.x) - a.min.x.max(b.min.x)).max(0.0)
}

fn vert_overlap(a: Rect, b: Rect) -> f32 {
    (a.max.y.min(b.max.y) - a.min.y.max(b.min.y)).max(0.0)
}

struct OcrBlock {
    rect: Rect,
    line_h: f32,
    lines: Vec<OcrLine>,
}

fn order_lines_row_by_row(lines: Vec<OcrLine>) -> Vec<OcrLine> {
    if lines.is_empty() {
        return lines;
    }
    let orientation = lines[0].orientation;
    let mut out = Vec::with_capacity(lines.len());
    match orientation {
        TextOrientation::Deg0 => {
            let rows = bucket_lines_into_visual_rows(lines);
            for mut bucket in rows {
                bucket
                    .lines
                    .sort_by(|a, b| a.rect.min.x.total_cmp(&b.rect.min.x));
                for mut line in bucket.lines {
                    sort_words_for_orientation(&mut line.words, line.orientation);
                    out.push(line);
                }
            }
        }
        TextOrientation::Deg180 => {
            // Upside-down paragraph: lines advance bottom-to-top on screen, right-to-left within a row.
            let mut rows = bucket_lines_into_visual_rows(lines);
            rows.sort_by(|a, b| b.median_cy().total_cmp(&a.median_cy()));
            for mut bucket in rows {
                bucket
                    .lines
                    .sort_by(|a, b| b.rect.max.x.total_cmp(&a.rect.max.x));
                for mut line in bucket.lines {
                    sort_words_for_orientation(&mut line.words, line.orientation);
                    out.push(line);
                }
            }
        }
        TextOrientation::Deg90 => {
            // 90° CW paragraph: lines advance right-to-left on screen, top-to-bottom within a column.
            let mut cols = lines;
            cols.sort_by(|a, b| {
                b.rect
                    .center()
                    .x
                    .total_cmp(&a.rect.center().x)
                    .then_with(|| a.rect.min.y.total_cmp(&b.rect.min.y))
            });
            for mut line in cols {
                sort_words_for_orientation(&mut line.words, line.orientation);
                out.push(line);
            }
        }
        TextOrientation::Deg270 => {
            // 270° CW (90° CCW) paragraph: lines advance left-to-right on screen, bottom-to-top within a column.
            let mut cols = lines;
            cols.sort_by(|a, b| {
                a.rect
                    .center()
                    .x
                    .total_cmp(&b.rect.center().x)
                    .then_with(|| b.rect.max.y.total_cmp(&a.rect.max.y))
            });
            for mut line in cols {
                sort_words_for_orientation(&mut line.words, line.orientation);
                out.push(line);
            }
        }
    }
    out
}

fn build_blocks_and_groups(lines: Vec<OcrLine>) -> Vec<OcrLine> {
    if lines.is_empty() {
        return lines;
    }

    let mut result = Vec::with_capacity(lines.len());
    let mut next_block_id = 0usize;
    let mut next_group_id = 0usize;

    for (_wid, mut win_lines) in partition_by_window(lines) {
        if win_lines.is_empty() {
            continue;
        }
        win_lines.sort_by(|a, b| {
            a.rect
                .min
                .y
                .total_cmp(&b.rect.min.y)
                .then_with(|| a.rect.min.x.total_cmp(&b.rect.min.x))
        });

        // Stage 3: Cluster tightly stacked lines into logical blocks (paragraphs / UI phrases).
        let n = win_lines.len();
        let mut block_uf = UnionFind::new(n);

        for j in 1..n {
            let b = &win_lines[j];
            let is_vert = matches!(b.orientation, TextOrientation::Deg90 | TextOrientation::Deg270);
            let hb = if is_vert {
                b.rect.width().max(4.0)
            } else {
                b.rect.height().max(4.0)
            };
            let mut best_parent: Option<(usize, f32)> = None;

            for i in (0..j).rev() {
                let a = &win_lines[i];
                if a.orientation != b.orientation {
                    continue;
                }
                let ha = if is_vert {
                    a.rect.width().max(4.0)
                } else {
                    a.rect.height().max(4.0)
                };
                let min_h = ha.min(hb);
                let max_h = ha.max(hb);
                if max_h > min_h * 1.45 {
                    continue;
                }

                let score = if is_vert {
                    let dx = horiz_gap(a.rect, b.rect);
                    if dx > min_h * 1.05 {
                        continue;
                    }
                    let y_ov = vert_overlap(a.rect, b.rect);
                    let min_len = a.rect.height().min(b.rect.height()).max(1.0);
                    let edge_aligned = (a.rect.min.y - b.rect.min.y).abs() <= min_h * 2.5
                        || (a.rect.max.y - b.rect.max.y).abs() <= min_h * 2.5;
                    if y_ov < 0.20 * min_len && !edge_aligned {
                        continue;
                    }
                    dx
                } else {
                    let dy = b.rect.min.y - a.rect.max.y;
                    if dy > min_h * 1.05 || dy < -0.35 * min_h {
                        continue;
                    }
                    let x_ov = horiz_overlap(a.rect, b.rect);
                    let min_w = a.rect.width().min(b.rect.width()).max(1.0);
                    let left_aligned = (a.rect.min.x - b.rect.min.x).abs() <= min_h * 2.5;
                    if x_ov < 0.20 * min_w && !left_aligned {
                        continue;
                    }

                    // Check no intervening line sits strictly between A and B in the same X span.
                    let blocked = win_lines[i + 1..j].iter().any(|c| {
                        c.orientation == a.orientation
                            && c.rect.min.y >= a.rect.max.y - 2.0
                            && c.rect.max.y <= b.rect.min.y + 2.0
                            && horiz_overlap(c.rect, a.rect) > 0.0
                            && horiz_overlap(c.rect, b.rect) > 0.0
                    });
                    if blocked {
                        continue;
                    }
                    dy.max(0.0)
                };

                if best_parent.is_none_or(|(_, best_s)| score < best_s) {
                    best_parent = Some((i, score));
                }
            }

            if let Some((parent_idx, _)) = best_parent {
                block_uf.union(parent_idx, j);
            }
        }

        // Assemble OcrBlock structs from DSU components.
        let mut comp_map: Vec<(usize, Vec<OcrLine>)> = Vec::new();
        for (idx, line) in win_lines.into_iter().enumerate() {
            let root = block_uf.find(idx);
            if let Some((_, bucket)) = comp_map.iter_mut().find(|(r, _)| *r == root) {
                bucket.push(line);
            } else {
                comp_map.push((root, vec![line]));
            }
        }

        let mut blocks: Vec<OcrBlock> = comp_map
            .into_iter()
            .map(|(_, mut blines)| {
                blines.sort_by(|a, b| {
                    a.rect
                        .min
                        .y
                        .total_cmp(&b.rect.min.y)
                        .then_with(|| a.rect.min.x.total_cmp(&b.rect.min.x))
                });
                let mut rect = blines[0].rect;
                let mut hs: Vec<f32> = Vec::with_capacity(blines.len());
                for l in &blines {
                    rect = rect.union(l.rect);
                    hs.push(l.rect.height().max(4.0));
                }
                let line_h = median_f32(&mut hs).max(6.0);
                OcrBlock {
                    rect,
                    line_h,
                    lines: blines,
                }
            })
            .collect();

        blocks.sort_by(|a, b| {
            a.rect
                .min
                .y
                .total_cmp(&b.rect.min.y)
                .then_with(|| a.rect.min.x.total_cmp(&b.rect.min.x))
        });

        // Stage 4: Cluster nearby blocks into proximity selection groups.
        let nb = blocks.len();
        let mut group_uf = UnionFind::new(nb);

        // Helper: returns true if `span_blk` horizontally overlaps >= 2 horizontally disjoint blocks at `row_blk`'s Y band.
        let spans_multiple_columns_at = |span_idx: usize, row_idx: usize, blks: &[OcrBlock]| -> bool {
            let sr = blks[span_idx].rect;
            let rr = blks[row_idx].rect;
            let rh = blks[row_idx].line_h.max(6.0);
            let mut row_peers: Vec<Rect> = blks
                .iter()
                .enumerate()
                .filter(|&(k, bk)| {
                    k != span_idx
                        && vert_overlap(bk.rect, rr) >= 0.40 * rh.min(bk.line_h.max(6.0))
                        && horiz_overlap(sr, bk.rect) > 0.0
                })
                .map(|(_, bk)| bk.rect)
                .collect();
            if row_peers.len() < 2 {
                return false;
            }
            row_peers.sort_by(|a, b| a.min.x.total_cmp(&b.min.x));
            for pair in row_peers.windows(2) {
                if pair[1].min.x - pair[0].max.x > rh * 2.0 {
                    return true;
                }
            }
            false
        };

        for i in 0..nb {
            for j in (i + 1)..nb {
                let b1 = &blocks[i];
                let b2 = &blocks[j];
                if b1.lines[0].orientation != b2.lines[0].orientation {
                    continue;
                }
                let h = b1.line_h.min(b2.line_h).max(8.0);
                let dx = horiz_gap(b1.rect, b2.rect);
                let dy = vert_gap(b1.rect, b2.rect);
                let x_ov = horiz_overlap(b1.rect, b2.rect);
                let y_ov = vert_overlap(b1.rect, b2.rect);

                // Case A: Horizontally nearby single-line blocks on the exact same visual row.
                // Multi-line columns stay in separate groups so dragging across a row never sweeps down a column.
                if b1.lines.len() == 1
                    && b2.lines.len() == 1
                    && y_ov >= 0.50 * b1.rect.height().min(b2.rect.height())
                    && (b1.rect.center().y - b2.rect.center().y).abs() <= 0.45 * h
                    && dx <= h * 3.2
                {
                    group_uf.union(i, j);
                    continue;
                }

                // Case B: Vertically nearby blocks in the same column / stack.
                if dy <= h * 3.0 {
                    let near_x =
                        x_ov > 0.0 || (dx <= h * 1.5 && (b1.rect.min.x - b2.rect.min.x).abs() <= h * 2.5);
                    if !near_x {
                        continue;
                    }
                    let (top_idx, bot_idx) = if b1.rect.min.y <= b2.rect.min.y {
                        (i, j)
                    } else {
                        (j, i)
                    };
                    let top = blocks[top_idx].rect;
                    let bot = blocks[bot_idx].rect;
                    let max_w = top.width().max(bot.width()).max(1.0);
                    let aligned = (top.min.x - bot.min.x).abs() <= h * 3.0
                        || (top.max.x - bot.max.x).abs() <= h * 3.0
                        || (top.center().x - bot.center().x).abs() <= h * 3.0
                        || x_ov >= 0.45 * max_w;
                    if !aligned {
                        continue;
                    }
                    // Anti-bridge guard: wide header spanning 2+ columns must not glue those columns together.
                    if spans_multiple_columns_at(top_idx, bot_idx, &blocks)
                        || spans_multiple_columns_at(bot_idx, top_idx, &blocks)
                    {
                        continue;
                    }
                    // Check no intervening block sits directly between `top` and `bot`.
                    let blocked = blocks.iter().enumerate().any(|(k, bk)| {
                        k != top_idx
                            && k != bot_idx
                            && bk.rect.min.y >= top.max.y - 2.0
                            && bk.rect.max.y <= bot.min.y + 2.0
                            && horiz_overlap(bk.rect, top) > 0.0
                            && horiz_overlap(bk.rect, bot) > 0.0
                    });
                    if !blocked {
                        group_uf.union(i, j);
                    }
                }
            }
        }

        // Assemble groups and sort canonically: group (min.y, min.x) -> block reading order -> lines top-to-bottom.
        let mut group_map: Vec<(usize, Vec<OcrBlock>)> = Vec::new();
        for (idx, blk) in blocks.into_iter().enumerate() {
            let root = group_uf.find(idx);
            if let Some((_, bucket)) = group_map.iter_mut().find(|(r, _)| *r == root) {
                bucket.push(blk);
            } else {
                group_map.push((root, vec![blk]));
            }
        }

        let mut groups: Vec<(Rect, Vec<OcrBlock>)> = group_map
            .into_iter()
            .map(|(_, blks)| {
                let mut g_rect = blks[0].rect;
                for b in blks.iter().skip(1) {
                    g_rect = g_rect.union(b.rect);
                }
                (g_rect, blks)
            })
            .collect();

        groups.sort_by(|(ra, _), (rb, _)| {
            ra.min
                .y
                .total_cmp(&rb.min.y)
                .then_with(|| ra.min.x.total_cmp(&rb.min.x))
        });

        for (_, g_blocks) in groups {
            let gid = next_group_id;
            next_group_id += 1;
            let mut group_lines = Vec::new();
            for blk in g_blocks {
                let bid = next_block_id;
                next_block_id += 1;
                for mut line in blk.lines {
                    line.block_id = bid;
                    line.group_id = gid;
                    group_lines.push(line);
                }
            }
            // Enforce strict visual top-to-bottom, left-to-right row order inside every group.
            result.extend(order_lines_row_by_row(group_lines));
        }
    }

    result
}

#[cfg(test)]
fn layout_and_merge_lines(lines: Vec<OcrLine>) -> Vec<OcrLine> {
    layout_lines_with_windows(lines, &[])
}

#[cfg(test)]
fn layout_lines_with_windows(lines: Vec<OcrLine>, window_rects: &[Rect]) -> Vec<OcrLine> {
    let split = split_lines_by_window_and_gap(lines, window_rects);
    let merged = merge_rows_per_window(split);
    build_blocks_and_groups(merged)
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

fn char_axis_offsets(text: &str, start: f32, span: f32, forward: bool) -> Vec<f32> {
    let widths: Vec<f32> = text.chars().map(char_rel_width).collect();
    let total: f32 = widths.iter().sum::<f32>().max(1e-4);
    let mut offsets = Vec::with_capacity(widths.len() + 1);
    let mut acc = 0.0_f32;
    let dir = if forward { 1.0 } else { -1.0 };
    offsets.push(start);
    for w in widths {
        acc += w;
        offsets.push(start + dir * span * (acc / total));
    }
    offsets
}

fn word_char_offsets(word: &OcrWord, orientation: TextOrientation) -> (Vec<f32>, bool) {
    let r = word.rect;
    match orientation {
        TextOrientation::Deg0 => (char_axis_offsets(&word.text, r.min.x, r.width(), true), true),
        TextOrientation::Deg180 => (char_axis_offsets(&word.text, r.max.x, r.width(), false), true),
        TextOrientation::Deg90 => (char_axis_offsets(&word.text, r.min.y, r.height(), true), false),
        TextOrientation::Deg270 => (char_axis_offsets(&word.text, r.max.y, r.height(), false), false),
    }
}

fn cursor_in_word(
    word: &OcrWord,
    word_idx: usize,
    pos: Pos2,
    orientation: TextOrientation,
) -> TextCursor {
    let (offsets, horizontal) = word_char_offsets(word, orientation);
    let coord = if horizontal { pos.x } else { pos.y };
    let mut char_idx = 0usize;
    let mut best_d = f32::MAX;
    for (ci, &v) in offsets.iter().enumerate() {
        let d = (coord - v).abs();
        if d < best_d {
            best_d = d;
            char_idx = ci;
        }
    }
    TextCursor { word_idx, char_idx }
}

fn dist_point_to_rect_xy(pos: Pos2, r: Rect) -> (f32, f32) {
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
    (dx, dy)
}

/// Finds an initial anchor `TextCursor` near `pos`, strictly isolated to the topmost OS window
/// containing `pos` (when `window_rects` is non-empty) and rejecting clicks far in empty space.
pub fn hit_test_anchor(lines: &[OcrLine], pos: Pos2, window_rects: &[Rect]) -> Option<TextCursor> {
    let flat = flatten_words(lines);
    if flat.is_empty() {
        return None;
    }

    let filter_win = !window_rects.is_empty();
    let clicked_win = if filter_win {
        window_id_for_point(pos, window_rects)
    } else {
        None
    };
    let line_allowed = |li: usize| !filter_win || lines[li].window_id == clicked_win;

    // 1. Exact word containment first (closest center along reading axis if overlapping)
    let mut best_exact: Option<(usize, f32)> = None;
    for (idx, fw) in flat.iter().enumerate() {
        if !line_allowed(fw.line_idx) {
            continue;
        }
        let r = fw.word.rect;
        if r.contains(pos) {
            let d = match lines[fw.line_idx].orientation {
                TextOrientation::Deg90 | TextOrientation::Deg270 => (r.center().y - pos.y).abs(),
                TextOrientation::Deg0 | TextOrientation::Deg180 => (r.center().x - pos.x).abs(),
            };
            if best_exact.is_none_or(|(_, bd)| d < bd) {
                best_exact = Some((idx, d));
            }
        }
    }
    if let Some((idx, _)) = best_exact {
        return Some(cursor_in_word(
            flat[idx].word,
            idx,
            pos,
            lines[flat[idx].line_idx].orientation,
        ));
    }

    // 2. Containing logical block (expanded 6px): pick closest line across line-stacking axis, then nearest word
    let mut block_rects: Vec<(usize, Rect)> = Vec::new();
    for (li, line) in lines.iter().enumerate() {
        if !line_allowed(li) || line.words.is_empty() {
            continue;
        }
        if let Some((_, br)) = block_rects.iter_mut().find(|(bid, _)| *bid == line.block_id) {
            *br = br.union(line.rect);
        } else {
            block_rects.push((line.block_id, line.rect));
        }
    }
    if let Some((target_bid, _)) = block_rects
        .iter()
        .find(|(_, br)| br.expand(6.0).contains(pos))
        .copied()
    {
        let mut target_line = None;
        let mut best_perp = f32::MAX;
        for (li, line) in lines.iter().enumerate() {
            if !line_allowed(li) || line.block_id != target_bid || line.words.is_empty() {
                continue;
            }
            let perp = match line.orientation {
                TextOrientation::Deg90 | TextOrientation::Deg270 => {
                    (pos.x - line.rect.center().x).abs()
                }
                TextOrientation::Deg0 | TextOrientation::Deg180 => {
                    (pos.y - line.rect.center().y).abs()
                }
            };
            if perp < best_perp {
                best_perp = perp;
                target_line = Some(li);
            }
        }
        if let Some(tli) = target_line {
            let mut chosen = None;
            let mut best_along = f32::MAX;
            let t_orient = lines[tli].orientation;
            for (idx, fw) in flat.iter().enumerate() {
                if fw.line_idx != tli {
                    continue;
                }
                let (dx, dy) = dist_point_to_rect_xy(pos, fw.word.rect);
                let along = match t_orient {
                    TextOrientation::Deg90 | TextOrientation::Deg270 => dy,
                    TextOrientation::Deg0 | TextOrientation::Deg180 => dx,
                };
                if along < best_along {
                    best_along = along;
                    chosen = Some(idx);
                }
            }
            if let Some(idx) = chosen {
                return Some(cursor_in_word(
                    flat[idx].word,
                    idx,
                    pos,
                    lines[flat[idx].line_idx].orientation,
                ));
            }
        }
    }

    // 3. Nearest 2D word within reasonable grab radius (never snap across huge empty space)
    let mut best_near: Option<(usize, f32)> = None;
    for (idx, fw) in flat.iter().enumerate() {
        if !line_allowed(fw.line_idx) {
            continue;
        }
        let r = fw.word.rect;
        let (dx, dy) = dist_point_to_rect_xy(pos, r);
        let dist = dx.hypot(dy);
        let font_h = match lines[fw.line_idx].orientation {
            TextOrientation::Deg90 | TextOrientation::Deg270 => r.width(),
            TextOrientation::Deg0 | TextOrientation::Deg180 => r.height(),
        };
        let max_grab = (font_h.max(8.0) * 3.5).max(48.0);
        if dist <= max_grab && best_near.is_none_or(|(_, bd)| dist < bd) {
            best_near = Some((idx, dist));
        }
    }
    best_near.map(|(idx, _)| {
        cursor_in_word(
            flat[idx].word,
            idx,
            pos,
            lines[flat[idx].line_idx].orientation,
        )
    })
}

/// Finds the closest `TextCursor` to `pos` strictly within the same `(window_id, group_id)`
/// as `anchor`. Prevents drag-selection from bleeding across OS windows or far-apart columns.
pub fn hit_test_cursor_in_scope(
    lines: &[OcrLine],
    pos: Pos2,
    anchor: TextCursor,
) -> Option<TextCursor> {
    let flat = flatten_words(lines);
    let anchor_line_idx = flat.get(anchor.word_idx)?.line_idx;
    let anchor_line = lines.get(anchor_line_idx)?;
    let target_win = anchor_line.window_id;
    let target_group = anchor_line.group_id;

    let in_scope = |li: usize| {
        let l = &lines[li];
        l.window_id == target_win && l.group_id == target_group && !l.words.is_empty()
    };

    // 1. Exact word containment inside scope
    let mut best_exact: Option<(usize, f32)> = None;
    for (idx, fw) in flat.iter().enumerate() {
        if !in_scope(fw.line_idx) {
            continue;
        }
        let r = fw.word.rect;
        if r.contains(pos) {
            let dx = (r.center().x - pos.x).abs();
            if best_exact.is_none_or(|(_, bdx)| dx < bdx) {
                best_exact = Some((idx, dx));
            }
        }
    }
    if let Some((idx, _)) = best_exact {
        return Some(cursor_in_word(
            flat[idx].word,
            idx,
            pos,
            lines[flat[idx].line_idx].orientation,
        ));
    }

    // 2. Lines whose Y (or X for vertical text) band contains `pos`: pick nearest along reading axis
    let mut target_line: Option<usize> = None;
    let mut best_row_score = (f32::MAX, f32::MAX);
    for (li, line) in lines.iter().enumerate() {
        if !in_scope(li) {
            continue;
        }
        let in_band = match line.orientation {
            TextOrientation::Deg0 | TextOrientation::Deg180 => {
                pos.y >= line.rect.min.y - 4.0 && pos.y <= line.rect.max.y + 4.0
            }
            TextOrientation::Deg90 | TextOrientation::Deg270 => {
                pos.x >= line.rect.min.x - 4.0 && pos.x <= line.rect.max.x + 4.0
            }
        };
        if in_band {
            let (dx, dy) = dist_point_to_rect_xy(pos, line.rect);
            let score = match line.orientation {
                TextOrientation::Deg0 | TextOrientation::Deg180 => {
                    (dx, (pos.y - line.rect.center().y).abs())
                }
                TextOrientation::Deg90 | TextOrientation::Deg270 => {
                    (dy, (pos.x - line.rect.center().x).abs())
                }
            };
            if score < best_row_score {
                best_row_score = score;
                target_line = Some(li);
            }
        }
    }

    // 3. Fallback: closest line inside scope
    if target_line.is_none() {
        let mut best_vert_score = (f32::MAX, f32::MAX);
        for (li, line) in lines.iter().enumerate() {
            if !in_scope(li) {
                continue;
            }
            let (dx, dy) = dist_point_to_rect_xy(pos, line.rect);
            let score = match line.orientation {
                TextOrientation::Deg0 | TextOrientation::Deg180 => (dy, dx),
                TextOrientation::Deg90 | TextOrientation::Deg270 => (dx, dy),
            };
            if score < best_vert_score {
                best_vert_score = score;
                target_line = Some(li);
            }
        }
    }

    let tli = target_line?;
    let mut chosen = None;
    let mut best_d = f32::MAX;
    let t_orient = lines[tli].orientation;
    for (idx, fw) in flat.iter().enumerate() {
        if fw.line_idx != tli {
            continue;
        }
        let (dx, dy) = dist_point_to_rect_xy(pos, fw.word.rect);
        let d = match t_orient {
            TextOrientation::Deg0 | TextOrientation::Deg180 => dx,
            TextOrientation::Deg90 | TextOrientation::Deg270 => dy,
        };
        if d < best_d {
            best_d = d;
            chosen = Some(idx);
        }
    }
    chosen.map(|idx| cursor_in_word(flat[idx].word, idx, pos, lines[flat[idx].line_idx].orientation))
}

/// Finds the closest `TextCursor` to `pos` among recognized words.
#[cfg(test)]
pub fn hit_test_cursor(lines: &[OcrLine], pos: Pos2) -> Option<TextCursor> {
    hit_test_anchor(lines, pos, &[])
}

/// Returns the `(start, end)` cursor range covering the entire logical block (`block_id`)
/// containing `cursor` (used for triple-click paragraph/block selection).
pub fn block_range_for_cursor(lines: &[OcrLine], cursor: TextCursor) -> Option<(TextCursor, TextCursor)> {
    let flat = flatten_words(lines);
    let anchor_li = flat.get(cursor.word_idx)?.line_idx;
    let target_block = lines.get(anchor_li)?.block_id;
    let first = flat.iter().position(|fw| lines[fw.line_idx].block_id == target_block)?;
    let last = flat.iter().rposition(|fw| lines[fw.line_idx].block_id == target_block)?;
    let len = flat[last].word.text.chars().count();
    Some((
        TextCursor {
            word_idx: first,
            char_idx: 0,
        },
        TextCursor {
            word_idx: last,
            char_idx: len,
        },
    ))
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
        let orientation = lines[fw.line_idx].orientation;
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
        let slice_r = if c0 == 0 && c1 == n_chars {
            r
        } else {
            let (offsets, horizontal) = word_char_offsets(fw.word, orientation);
            let v0 = offsets[c0.min(offsets.len() - 1)];
            let v1 = offsets[c1.min(offsets.len() - 1)];
            let lo = v0.min(v1);
            let hi = v0.max(v1);
            if horizontal {
                Rect::from_min_max(Pos2::new(lo, r.min.y), Pos2::new(hi, r.max.y))
            } else {
                Rect::from_min_max(Pos2::new(r.min.x, lo), Pos2::new(r.max.x, hi))
            }
        };
        if slice_r.width() > 0.5 && slice_r.height() > 0.5 {
            if let Some((prev_line, prev_r)) = rects.last_mut()
                && *prev_line == fw.line_idx
            {
                let (h, gap) = match orientation {
                    TextOrientation::Deg0 | TextOrientation::Deg180 => (
                        prev_r.height().min(slice_r.height()).max(6.0),
                        horiz_gap(*prev_r, slice_r),
                    ),
                    TextOrientation::Deg90 | TextOrientation::Deg270 => (
                        prev_r.width().min(slice_r.width()).max(6.0),
                        vert_gap(*prev_r, slice_r),
                    ),
                };
                if gap <= h * 2.6 {
                    *prev_r = prev_r.union(slice_r);
                    continue;
                }
            }
            rects.push((fw.line_idx, slice_r));
        }
    }

    rects.into_iter().map(|(_, r)| r).collect()
}

fn separator_between(prev: &OcrWord, cur: &OcrWord, orientation: TextOrientation) -> &'static str {
    let (h, gap) = match orientation {
        TextOrientation::Deg0 => (
            prev.rect.height().min(cur.rect.height()).max(6.0),
            cur.rect.min.x - prev.rect.max.x,
        ),
        TextOrientation::Deg180 => (
            prev.rect.height().min(cur.rect.height()).max(6.0),
            horiz_gap(prev.rect, cur.rect),
        ),
        TextOrientation::Deg90 | TextOrientation::Deg270 => (
            prev.rect.width().min(cur.rect.width()).max(6.0),
            vert_gap(prev.rect, cur.rect),
        ),
    };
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
                out.push_str(separator_between(pw, fw.word, lines[fw.line_idx].orientation));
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

    fn mk_line(words: Vec<OcrWord>) -> OcrLine {
        let rect = words_union_rect(&words);
        OcrLine {
            rect,
            words,
            window_id: None,
            block_id: 0,
            group_id: 0,
            orientation: TextOrientation::Deg0,
        }
    }

    fn mk_word(t: &str, x0: f32, y0: f32, x1: f32, y1: f32) -> OcrWord {
        OcrWord {
            text: t.to_string(),
            rect: Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x1, y1)),
        }
    }

    fn sample_lines() -> Vec<OcrLine> {
        vec![
            mk_line(vec![
                mk_word("Hello", 10.0, 10.0, 55.0, 30.0),
                mk_word("world", 62.0, 10.0, 110.0, 30.0),
            ]),
            mk_line(vec![
                mk_word("Привіт", 10.0, 40.0, 65.0, 60.0),
                mk_word("світ", 72.0, 40.0, 120.0, 60.0),
            ]),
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
        let seg1 = mk_line(vec![mk_word("Hello", 10.0, 10.0, 60.0, 28.0)]);
        let seg2 = mk_line(vec![mk_word("world", 70.0, 11.0, 130.0, 27.0)]);
        let seg3 = mk_line(vec![mk_word("Next", 10.0, 42.0, 90.0, 60.0)]);
        let merged = layout_and_merge_lines(vec![seg3, seg2, seg1]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].words.len(), 2);
        assert_eq!(merged[0].words[0].text, "Hello");
        assert_eq!(merged[0].words[1].text, "world");
        assert_eq!(merged[1].words[0].text, "Next");
    }

    #[test]
    fn xy_cut_separates_two_columns_cleanly() {
        let mk = |t: &str, x0: f32, y0: f32, x1: f32, y1: f32| mk_line(vec![mk_word(t, x0, y0, x1, y1)]);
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
        let w = |t: &str, x0: f32, x1: f32| mk_word(t, x0, 10.0, x1, 26.0);
        assert_eq!(separator_between(&w("Hello", 10.0, 50.0), &w(",", 52.0, 56.0), TextOrientation::Deg0), "");
        assert_eq!(separator_between(&w("Hello", 10.0, 50.0), &w("world", 58.0, 100.0), TextOrientation::Deg0), " ");
    }

    #[test]
    fn hit_test_prefers_exact_box_over_4px_expanded_neighbor() {
        let lines = vec![mk_line(vec![
            mk_word("left", 10.0, 10.0, 50.0, 30.0),
            mk_word("right", 52.0, 10.0, 100.0, 30.0),
        ])];
        let c = hit_test_cursor(&lines, Pos2::new(53.0, 20.0)).unwrap();
        assert_eq!(c.word_idx, 1);
    }

    #[test]
    fn window_isolation_prevents_cross_window_merge_and_selection() {
        // Front-to-back Z-order:
        // 0: ShotCraft Settings (right, overlapping Explorer)
        // 1: Gemini (left)
        // 2: Explorer (behind Settings)
        let win_settings = Rect::from_min_max(Pos2::new(650.0, 100.0), Pos2::new(1020.0, 500.0));
        let win_gemini = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(620.0, 510.0));
        let win_explorer = Rect::from_min_max(Pos2::new(625.0, 0.0), Pos2::new(900.0, 480.0));
        let windows = vec![win_settings, win_gemini, win_explorer];

        // Even if raw OCR merged Gemini + Explorer on the same Y row, Stage 1 splits by window_id.
        let raw = vec![
            mk_line(vec![
                mk_word("GeminiText", 500.0, 50.0, 610.0, 66.0),
                mk_word("GoogleDrive", 635.0, 50.0, 740.0, 66.0),
            ]),
            mk_line(vec![mk_word("ShotCraft", 680.0, 150.0, 780.0, 166.0)]),
        ];

        let laid_out = layout_lines_with_windows(raw, &windows);
        assert_eq!(laid_out.len(), 3);

        let gem_line = laid_out.iter().find(|l| l.words[0].text == "GeminiText").unwrap();
        let exp_line = laid_out.iter().find(|l| l.words[0].text == "GoogleDrive").unwrap();
        let set_line = laid_out.iter().find(|l| l.words[0].text == "ShotCraft").unwrap();
        assert_eq!(gem_line.window_id, Some(1));
        assert_eq!(exp_line.window_id, Some(2));
        assert_eq!(set_line.window_id, Some(0));

        // Dragging from Gemini across into Explorer and Settings MUST stay inside Gemini.
        let anchor = hit_test_anchor(&laid_out, Pos2::new(510.0, 58.0), &windows).unwrap();
        let focus = hit_test_cursor_in_scope(&laid_out, Pos2::new(720.0, 158.0), anchor).unwrap();
        let selected = extract_selected_text(&laid_out, anchor, focus);
        assert!(!selected.contains("GoogleDrive"));
        assert!(!selected.contains("ShotCraft"));
        assert!(selected.contains("miniText") || selected.contains("GeminiText"));
    }

    #[test]
    fn logical_blocks_group_tight_paragraphs_and_split_separated_rows() {
        let mk = |t: &str, x0: f32, y0: f32, x1: f32, y1: f32| mk_line(vec![mk_word(t, x0, y0, x1, y1)]);
        // 3 tightly stacked lines (h=14, dy=8 = 0.57*h) -> ONE multi-line block
        // 1 separated row below (dy=24 = 1.71*h) -> SEPARATE block, same proximity group
        let lines = layout_and_merge_lines(vec![
            mk("LineOne", 20.0, 100.0, 220.0, 114.0),
            mk("LineTwo", 20.0, 122.0, 220.0, 136.0),
            mk("LineThree", 20.0, 144.0, 160.0, 158.0),
            mk("Orchestrator", 20.0, 182.0, 180.0, 196.0),
        ]);
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0].block_id, lines[1].block_id);
        assert_eq!(lines[1].block_id, lines[2].block_id);
        assert_ne!(lines[2].block_id, lines[3].block_id);
        // Fairly close vertically -> same proximity group
        assert_eq!(lines[2].group_id, lines[3].group_id);

        // Triple-click on LineTwo selects the entire 3-line paragraph block, not Orchestrator
        let cur = hit_test_cursor(&lines, Pos2::new(60.0, 128.0)).unwrap();
        let (a, b) = block_range_for_cursor(&lines, cur).unwrap();
        assert_eq!(
            extract_selected_text(&lines, a, b),
            "LineOne\nLineTwo\nLineThree"
        );
    }

    #[test]
    fn settings_two_columns_and_wide_title_do_not_bridge_groups() {
        let mk = |t: &str, x0: f32, y0: f32, x1: f32, y1: f32| mk_line(vec![mk_word(t, x0, y0, x1, y1)]);
        // Wide title spanning both columns above left labels and right controls
        let raw = vec![
            mk("ShotCraft Settings Title", 20.0, 10.0, 380.0, 24.0),
            mk("Мова", 20.0, 44.0, 70.0, 58.0),
            mk("Українська", 250.0, 44.0, 350.0, 58.0),
            mk("Колір фону", 20.0, 78.0, 100.0, 92.0),
            mk("Шрифт тексту", 20.0, 112.0, 120.0, 126.0),
            mk("GOST Type", 250.0, 112.0, 350.0, 126.0),
        ];
        let lines = layout_and_merge_lines(raw);

        let mova = lines.iter().find(|l| l.words[0].text == "Мова").unwrap();
        let kolir = lines.iter().find(|l| l.words[0].text == "Колір фону").unwrap();
        let shryft = lines.iter().find(|l| l.words[0].text == "Шрифт тексту").unwrap();
        let ukr = lines.iter().find(|l| l.words[0].text == "Українська").unwrap();
        let gost = lines.iter().find(|l| l.words[0].text == "GOST Type").unwrap();

        // Left column stacked labels are fairly close -> same group
        assert_eq!(mova.group_id, kolir.group_id);
        assert_eq!(kolir.group_id, shryft.group_id);
        // Right column controls are far horizontally -> separate group(s) from left column
        assert_ne!(mova.group_id, ukr.group_id);
        assert_ne!(shryft.group_id, gost.group_id);

        // Dragging down the left column selects left labels line-by-line without grabbing Українська
        let anchor = hit_test_anchor(&lines, Pos2::new(22.0, 50.0), &[]).unwrap();
        let focus = hit_test_cursor_in_scope(&lines, Pos2::new(340.0, 120.0), anchor).unwrap();
        let text = extract_selected_text(&lines, anchor, focus);
        assert!(text.contains("Мова"));
        assert!(text.contains("Колір фону"));
        assert!(text.contains("Шрифт тексту"));
        assert!(!text.contains("Українська"));
        assert!(!text.contains("GOST"));
    }

    #[test]
    fn nearby_inline_chips_merge_while_far_empty_anchor_returns_none() {
        // Horizontal chips with gap = 22px (h=12 -> 1.83*h <= 2.5*h) merge into one line/block
        let lines = layout_and_merge_lines(vec![
            mk_line(vec![mk_word("Горизонт.", 100.0, 100.0, 160.0, 112.0)]),
            mk_line(vec![mk_word("Вертик.", 182.0, 100.0, 232.0, 112.0)]),
        ]);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].words.len(), 2);

        // Clicking far in empty space (300px away) must not snap to a phantom word
        assert!(hit_test_anchor(&lines, Pos2::new(500.0, 400.0), &[]).is_none());
    }

    #[test]
    fn tall_marker_does_not_split_horizontal_row() {
        // Tall CAD marker (h=42) at min.y=101 next to a normal-sized horizontal line (h=14)
        let lines = layout_and_merge_lines(vec![
            mk_line(vec![mk_word("Стіна", 100.0, 100.0, 150.0, 114.0)]),
            mk_line(vec![mk_word("A1", 800.0, 101.0, 840.0, 143.0)]),
            mk_line(vec![mk_word("зовнішня", 158.0, 102.0, 230.0, 116.0)]),
        ]);
        let merged_row = lines
            .iter()
            .find(|l| l.words.iter().any(|w| w.text == "Стіна"))
            .unwrap();
        let row_texts: Vec<&str> = merged_row.words.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(row_texts, vec!["Стіна", "зовнішня"]);
    }

    #[test]
    fn indented_and_overlapping_blocks_stay_strictly_monotonic_top_to_bottom() {
        let mk = |t: &str, x0: f32, y0: f32, x1: f32, y1: f32| mk_line(vec![mk_word(t, x0, y0, x1, y1)]);
        // Top block (slightly indented, min.x=120) and bottom block (min.x=100) in the same group
        // with a small vertical overlap at the boundary (descender / tight CAD text).
        let lines = layout_and_merge_lines(vec![
            mk("Line0", 120.0, 100.0, 260.0, 114.0),
            mk("Line1", 120.0, 120.0, 260.0, 134.0),
            mk("Line2", 120.0, 140.0, 260.0, 154.0),
            mk("Line3", 100.0, 168.0, 260.0, 182.0),
            mk("Line4", 100.0, 188.0, 260.0, 202.0),
            mk("Line5", 100.0, 208.0, 260.0, 222.0),
        ]);
        let texts: Vec<&str> = lines.iter().map(|l| l.words[0].text.as_str()).collect();
        assert_eq!(texts, vec!["Line0", "Line1", "Line2", "Line3", "Line4", "Line5"]);

        // Dragging top-to-bottom monotonically increases word_idx and never flips to the end.
        let anchor = hit_test_anchor(&lines, Pos2::new(122.0, 107.0), &[]).unwrap();
        let mid = hit_test_cursor_in_scope(&lines, Pos2::new(200.0, 147.0), anchor).unwrap();
        let after_mid = hit_test_cursor_in_scope(&lines, Pos2::new(140.0, 175.0), anchor).unwrap();
        let end = hit_test_cursor_in_scope(&lines, Pos2::new(258.0, 215.0), anchor).unwrap();
        assert!(anchor <= mid && mid <= after_mid && after_mid <= end);
        assert_eq!(
            extract_selected_text(&lines, anchor, end),
            "Line0\nLine1\nLine2\nLine3\nLine4\nLine5"
        );
    }

    #[test]
    fn side_by_side_multiline_columns_stay_separate_groups() {
        let mk = |t: &str, x0: f32, y0: f32, x1: f32, y1: f32| mk_line(vec![mk_word(t, x0, y0, x1, y1)]);
        // Two 3-line columns separated by 40px (~2.86*h <= 3.2*h): must stay separate groups.
        let lines = layout_and_merge_lines(vec![
            mk("Col1A", 20.0, 100.0, 120.0, 114.0),
            mk("Col1B", 20.0, 120.0, 120.0, 134.0),
            mk("Col1C", 20.0, 140.0, 120.0, 154.0),
            mk("Col2A", 160.0, 100.0, 260.0, 114.0),
            mk("Col2B", 160.0, 120.0, 260.0, 134.0),
            mk("Col2C", 160.0, 140.0, 260.0, 154.0),
        ]);
        let c1 = lines.iter().find(|l| l.words[0].text == "Col1A").unwrap();
        let c2 = lines.iter().find(|l| l.words[0].text == "Col2A").unwrap();
        assert_ne!(c1.group_id, c2.group_id);
    }

    #[test]
    fn select_all_range_selects_across_all_windows_and_groups() {
        let win_a = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(300.0, 300.0));
        let win_b = Rect::from_min_max(Pos2::new(320.0, 0.0), Pos2::new(620.0, 300.0));
        let lines = layout_lines_with_windows(
            vec![
                mk_line(vec![mk_word("Alpha", 20.0, 20.0, 80.0, 34.0)]),
                mk_line(vec![mk_word("Beta", 340.0, 20.0, 400.0, 34.0)]),
            ],
            &[win_a, win_b],
        );
        let (a, b) = select_all_range(&lines).unwrap();
        assert_eq!(extract_selected_text(&lines, a, b), "Alpha\nBeta");
    }

    fn mk_oriented_line(words: Vec<OcrWord>, orientation: TextOrientation) -> OcrLine {
        let rect = words_union_rect(&words);
        OcrLine {
            rect,
            words,
            window_id: None,
            block_id: 0,
            group_id: 0,
            orientation,
        }
    }

    #[test]
    fn deg180_single_and_multiline_selection_reads_left_to_right() {
        // Upside-down 2-line paragraph:
        // Reading line 1 (bottom on screen, y=140..160): "Hello" (right) then "world" (left)
        // Reading line 2 (top on screen, y=100..120): "Next" (right) then "line" (left)
        let lines = layout_and_merge_lines(vec![
            mk_oriented_line(
                vec![
                    mk_word("line", 100.0, 100.0, 150.0, 120.0),
                    mk_word("Next", 160.0, 100.0, 210.0, 120.0),
                ],
                TextOrientation::Deg180,
            ),
            mk_oriented_line(
                vec![
                    mk_word("world", 100.0, 140.0, 160.0, 160.0),
                    mk_word("Hello", 170.0, 140.0, 230.0, 160.0),
                ],
                TextOrientation::Deg180,
            ),
        ]);
        assert_eq!(lines.len(), 2);
        // Line 0 in reading order is bottom on screen ("Hello world")
        assert_eq!(
            lines[0].words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(),
            vec!["Hello", "world"]
        );
        // Line 1 in reading order is top on screen ("Next line")
        assert_eq!(
            lines[1].words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(),
            vec!["Next", "line"]
        );

        // Anchor on right side of "Hello" (reading start) -> drag to left side of "line" (reading end)
        let anchor = hit_test_anchor(&lines, Pos2::new(228.0, 150.0), &[]).unwrap();
        let focus = hit_test_cursor_in_scope(&lines, Pos2::new(102.0, 110.0), anchor).unwrap();
        assert_eq!(extract_selected_text(&lines, anchor, focus), "Hello world\nNext line");
        // Reversed drag order gives identical text
        assert_eq!(extract_selected_text(&lines, focus, anchor), "Hello world\nNext line");

        // Partial-word highlight rect on Deg180 "Hello" (170..230) from char 0 (right) to char 2 (mid)
        let rects = selection_highlight_rects(
            &lines,
            TextCursor { word_idx: 0, char_idx: 0 },
            TextCursor { word_idx: 0, char_idx: 2 },
        );
        assert_eq!(rects.len(), 1);
        assert!(rects[0].max.x <= 230.1 && rects[0].min.x >= 170.0);
    }

    #[test]
    fn deg90_and_deg270_multiline_selection_and_orientation_isolation() {
        // 90° CW: columns go right-to-left, words within column go top-to-bottom
        let deg90_lines = layout_and_merge_lines(vec![
            mk_oriented_line(
                vec![
                    mk_word("Top", 240.0, 20.0, 260.0, 60.0),
                    mk_word("Down", 240.0, 68.0, 260.0, 120.0),
                ],
                TextOrientation::Deg90,
            ),
            mk_oriented_line(
                vec![
                    mk_word("Second", 210.0, 20.0, 230.0, 90.0),
                    mk_word("Col", 210.0, 98.0, 230.0, 135.0),
                ],
                TextOrientation::Deg90,
            ),
        ]);
        let (a90, b90) = select_all_range(&deg90_lines).unwrap();
        assert_eq!(extract_selected_text(&deg90_lines, a90, b90), "Top Down\nSecond Col");
        let c90 = hit_test_anchor(&deg90_lines, Pos2::new(250.0, 40.0), &[]).unwrap();
        assert_eq!(c90.word_idx, 0);

        // 270° CW (90° CCW): columns go left-to-right, words within column go bottom-to-top
        let deg270_lines = layout_and_merge_lines(vec![
            mk_oriented_line(
                vec![
                    mk_word("Up", 100.0, 20.0, 120.0, 60.0),
                    mk_word("Bottom", 100.0, 68.0, 120.0, 130.0),
                ],
                TextOrientation::Deg270,
            ),
            mk_oriented_line(
                vec![mk_word("Next", 130.0, 60.0, 150.0, 110.0)],
                TextOrientation::Deg270,
            ),
        ]);
        let (a270, b270) = select_all_range(&deg270_lines).unwrap();
        assert_eq!(extract_selected_text(&deg270_lines, a270, b270), "Bottom Up\nNext");

        // Deg0 and Deg90 lines right next to each other must stay in separate blocks and groups
        let mixed = layout_and_merge_lines(vec![
            mk_oriented_line(
                vec![mk_word("Horizontal", 100.0, 100.0, 200.0, 120.0)],
                TextOrientation::Deg0,
            ),
            mk_oriented_line(
                vec![mk_word("Vertical", 100.0, 126.0, 120.0, 210.0)],
                TextOrientation::Deg90,
            ),
        ]);
        assert_ne!(mixed[0].block_id, mixed[1].block_id);
        assert_ne!(mixed[0].group_id, mixed[1].group_id);
    }
}
