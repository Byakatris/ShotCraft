#![cfg_attr(
    not(any(target_os = "macos", target_os = "windows", target_os = "linux")),
    allow(dead_code)
)]

use std::collections::VecDeque;

use egui::{Pos2, Rect};
use image::RgbaImage;

use super::{NormalizedLine, NormalizedWord, OcrLine, TextOrientation};

pub(super) fn median_sorted(vals: &mut [u8]) -> u8 {
    if vals.is_empty() {
        return 128;
    }
    vals.sort_unstable();
    vals[vals.len() / 2]
}

pub(super) fn is_icon_hallucination_symbol(ch: char) -> bool {
    matches!(
        ch,
        '®' | '©'
            | '™'
            | '℗'
            | '℠'
            | '¤'
            | '¦'
            | '§'
            | '¶'
            | '°'
            | '‹'
            | '›'
            | '•'
            | '·'
            | '\u{2190}'..='\u{21FF}' // Arrows
            | '\u{2220}'..='\u{2222}' // Angles (∠, ∡, ∢)
            | '\u{2300}'..='\u{23FF}' // Misc Technical (⌘, ⌥, ⏻, ⌄, ⌃)
            | '\u{2500}'..='\u{25FF}' // Box Drawing, Block Elements, Geometric Shapes
            | '\u{2600}'..='\u{27BF}' // Misc Symbols & Dingbats (✎, ✏, ⚙, ✓, ✕)
            | '\u{2B00}'..='\u{2BFF}' // Misc Symbols and Arrows
            | '\u{4E00}'..='\u{9FFF}' // Lone CJK ideographs (no CJK in 10 OCR languages)
            | '\u{1F000}'..='\u{1FAFF}' // Emoji / Pictographs
    )
}

pub(super) struct PatchStats {
    pub(super) bw: usize,
    pub(super) bh: usize,
    pub(super) tight_bw: usize,
    pub(super) tight_bh: usize,
    pub(super) tight_norm: [f32; 4],
    pub(super) fg_count: usize,
    pub(super) fg_chroma_median: u8,
    pub(super) fg_chroma_p75: u8,
    pub(super) fg_hue_deg: f32,
    pub(super) fg_contrast_median: u8,
    pub(super) multi_color: bool,
    pub(super) non_diacritic_ccs: usize,
    pub(super) hole_count: usize,
    pub(super) has_inner_enclosure: bool,
    pub(super) sw_cv: f32,
    pub(super) mean_transitions: f32,
}

fn rgb_chroma_and_hue(r: u8, g: u8, b: u8) -> (u8, Option<f32>) {
    let max_c = r.max(g).max(b);
    let min_c = r.min(g).min(b);
    let chroma = max_c - min_c;
    if chroma < 24 {
        return (chroma, None);
    }
    let rf = r as f32;
    let gf = g as f32;
    let bf = b as f32;
    let df = chroma as f32;
    let mut hue = if max_c == r {
        60.0 * (((gf - bf) / df) % 6.0)
    } else if max_c == g {
        60.0 * ((bf - rf) / df + 2.0)
    } else {
        60.0 * ((rf - gf) / df + 4.0)
    };
    if hue < 0.0 {
        hue += 360.0;
    }
    (chroma, Some(hue))
}

fn circular_hue_diff(a: f32, b: f32) -> f32 {
    let d = (a - b).abs();
    d.min(360.0 - d)
}

pub(super) fn analyze_rgba_patch(img: &RgbaImage, norm_rect: [f32; 4]) -> Option<PatchStats> {
    let w = img.width() as usize;
    let h = img.height() as usize;
    if w < 4 || h < 4 {
        return None;
    }
    let x0 = ((norm_rect[0] * w as f32).floor() as isize).clamp(0, (w - 1) as isize) as usize;
    let y0 = ((norm_rect[1] * h as f32).floor() as isize).clamp(0, (h - 1) as isize) as usize;
    let x1 = ((norm_rect[2] * w as f32).ceil() as isize).clamp((x0 + 1) as isize, w as isize) as usize;
    let y1 = ((norm_rect[3] * h as f32).ceil() as isize).clamp((y0 + 1) as isize, h as isize) as usize;
    let bw = x1 - x0;
    let bh = y1 - y0;
    if bw < 3 || bh < 3 {
        return None;
    }

    let raw = img.as_raw();
    let ox0 = x0.saturating_sub(2);
    let oy0 = y0.saturating_sub(2);
    let ox1 = (x1 + 2).min(w);
    let oy1 = (y1 + 2).min(h);
    let cap = (ox1 - ox0 + oy1 - oy0) * 2;
    let mut br = Vec::with_capacity(cap);
    let mut bg_g = Vec::with_capacity(cap);
    let mut bb = Vec::with_capacity(cap);
    for px in ox0..ox1 {
        let i0 = (oy0 * w + px) * 4;
        let i1 = ((oy1 - 1) * w + px) * 4;
        br.push(raw[i0]);
        bg_g.push(raw[i0 + 1]);
        bb.push(raw[i0 + 2]);
        br.push(raw[i1]);
        bg_g.push(raw[i1 + 1]);
        bb.push(raw[i1 + 2]);
    }
    for py in oy0..oy1 {
        let i0 = (py * w + ox0) * 4;
        let i1 = (py * w + (ox1 - 1)) * 4;
        br.push(raw[i0]);
        bg_g.push(raw[i0 + 1]);
        bb.push(raw[i0 + 2]);
        br.push(raw[i1]);
        bg_g.push(raw[i1 + 1]);
        bb.push(raw[i1 + 2]);
    }
    let bg_r = median_sorted(&mut br) as i32;
    let bg_g_med = median_sorted(&mut bg_g) as i32;
    let bg_b = median_sorted(&mut bb) as i32;
    let bg_luma = (bg_r * 299 + bg_g_med * 587 + bg_b * 114) / 1000;

    let mut fg_mask = vec![false; bw * bh];
    let mut fg_chromas = Vec::new();
    let mut fg_contrasts = Vec::new();
    let mut fg_hues = Vec::new();
    let mut hue_buckets = [0usize; 6];
    let mut t_min_x = bw;
    let mut t_min_y = bh;
    let mut t_max_x = 0usize;
    let mut t_max_y = 0usize;

    for py in y0..y1 {
        for px in x0..x1 {
            let idx = (py * w + px) * 4;
            let r = raw[idx];
            let g = raw[idx + 1];
            let b = raw[idx + 2];
            let dr = (r as i32 - bg_r).abs();
            let dg = (g as i32 - bg_g_med).abs();
            let db = (b as i32 - bg_b).abs();
            let max_d = dr.max(dg).max(db);
            if max_d >= 26 || (dr * dr + dg * dg + db * db) >= 34 * 34 {
                let lx = px - x0;
                let ly = py - y0;
                fg_mask[ly * bw + lx] = true;
                t_min_x = t_min_x.min(lx);
                t_min_y = t_min_y.min(ly);
                t_max_x = t_max_x.max(lx);
                t_max_y = t_max_y.max(ly);

                let fg_luma = (r as i32 * 299 + g as i32 * 587 + b as i32 * 114) / 1000;
                fg_contrasts.push((fg_luma - bg_luma).unsigned_abs().min(255) as u8);

                let (chroma, hue) = rgb_chroma_and_hue(r, g, b);
                fg_chromas.push(chroma);
                if chroma >= 38
                    && let Some(hv) = hue
                {
                    fg_hues.push(hv);
                    let bucket = ((hv / 60.0).floor() as usize).min(5);
                    hue_buckets[bucket] += 1;
                }
            }
        }
    }

    let fg_count = fg_chromas.len();
    if fg_count < 4 || t_min_x > t_max_x || t_min_y > t_max_y {
        return None;
    }

    let tight_bw = (t_max_x - t_min_x + 1).max(1);
    let tight_bh = (t_max_y - t_min_y + 1).max(1);
    let tight_norm = [
        (x0 + t_min_x) as f32 / w as f32,
        (y0 + t_min_y) as f32 / h as f32,
        (x0 + t_max_x + 1) as f32 / w as f32,
        (y0 + t_max_y + 1) as f32 / h as f32,
    ];

    fg_chromas.sort_unstable();
    let fg_chroma_median = fg_chromas[fg_chromas.len() / 2];
    let fg_chroma_p75 = fg_chromas[(fg_chromas.len() * 3) / 4];
    let fg_contrast_median = median_sorted(&mut fg_contrasts);

    let fg_hue_deg = if fg_hues.is_empty() {
        0.0
    } else {
        fg_hues.sort_by(f32::total_cmp);
        fg_hues[fg_hues.len() / 2]
    };

    let min_bucket = (fg_count / 7).max(3);
    let mut active_mask = 0u8;
    for (b_idx, &c) in hue_buckets.iter().enumerate() {
        if c >= min_bucket {
            active_mask |= 1u8 << b_idx;
        }
    }
    // Only count as multi-color if at least two NON-adjacent 60° hue buckets are active
    // (prevents single-color teal ~180° or orange ~30° from splitting across a bucket boundary).
    let mut multi_color = false;
    for a in 0..6usize {
        if (active_mask & (1 << a)) == 0 {
            continue;
        }
        for b in (a + 1)..6usize {
            if (active_mask & (1 << b)) == 0 {
                continue;
            }
            let dist = (b - a).min(6 - (b - a));
            if dist >= 2 {
                multi_color = true;
            }
        }
    }

    // 8-connected components on fg_mask
    let min_cc_area = (fg_count / 30).max(2);
    let mut visited = vec![false; bw * bh];
    let mut queue = VecDeque::new();
    struct CcInfo {
        area: usize,
        x0: usize,
        y0: usize,
        x1: usize,
        y1: usize,
    }
    let mut ccs: Vec<CcInfo> = Vec::new();
    for sy in 0..bh {
        for sx in 0..bw {
            let sidx = sy * bw + sx;
            if !fg_mask[sidx] || visited[sidx] {
                continue;
            }
            visited[sidx] = true;
            queue.push_back((sx, sy));
            let mut area = 0usize;
            let (mut cx0, mut cy0, mut cx1, mut cy1) = (sx, sy, sx, sy);
            while let Some((cx, cy)) = queue.pop_front() {
                area += 1;
                cx0 = cx0.min(cx);
                cy0 = cy0.min(cy);
                cx1 = cx1.max(cx);
                cy1 = cy1.max(cy);
                for ny in cy.saturating_sub(1)..=(cy + 1).min(bh - 1) {
                    for nx in cx.saturating_sub(1)..=(cx + 1).min(bw - 1) {
                        let nidx = ny * bw + nx;
                        if fg_mask[nidx] && !visited[nidx] {
                            visited[nidx] = true;
                            queue.push_back((nx, ny));
                        }
                    }
                }
            }
            if area >= min_cc_area {
                ccs.push(CcInfo {
                    area,
                    x0: cx0,
                    y0: cy0,
                    x1: cx1,
                    y1: cy1,
                });
            }
        }
    }

    let cc_count = ccs.len();
    let mut has_inner_enclosure = false;
    let mut non_diacritic_ccs = cc_count;
    if cc_count >= 2 {
        let mut biggest_idx = 0usize;
        for (i, c) in ccs.iter().enumerate() {
            if c.area > ccs[biggest_idx].area {
                biggest_idx = i;
            }
        }
        let big = &ccs[biggest_idx];
        let big_cx = (big.x0 + big.x1) as f32 * 0.5;
        let big_bbox_area = ((big.x1 - big.x0 + 1) * (big.y1 - big.y0 + 1)) as f32;
        let mut diacritic_dots = 0usize;
        for (i, c) in ccs.iter().enumerate() {
            if i == biggest_idx {
                continue;
            }
            let c_cx = (c.x0 + c.x1) as f32 * 0.5;
            let c_cy = (c.y0 + c.y1) as f32 * 0.5;
            let c_bbox_area = ((c.x1 - c.x0 + 1) * (c.y1 - c.y0 + 1)) as f32;
            if big_bbox_area > 2.5 * c_bbox_area
                && c_cx >= big.x0 as f32
                && c_cx <= big.x1 as f32
                && c_cy >= big.y0 as f32
                && c_cy <= big.y1 as f32
            {
                has_inner_enclosure = true;
            }
            let aligned_above_or_below = (c_cx - big_cx).abs() <= 0.48 * tight_bw as f32
                && c.area <= (big.area * 35) / 100
                && (c.y1 <= big.y0 + 2 || c.y0 + 2 >= big.y1);
            if aligned_above_or_below {
                diacritic_dots += 1;
            }
        }
        non_diacritic_ccs = cc_count.saturating_sub(diacritic_dots);
    }

    // Euler hole count: 4-connected BFS on !fg_mask seeded from 1px outer frame
    let pw = bw + 2;
    let ph = bh + 2;
    let mut bg_vis = vec![false; pw * ph];
    let mut bg_q = VecDeque::new();
    bg_vis[0] = true;
    bg_q.push_back((0usize, 0usize));
    let is_bg_cell = |px: usize, py: usize| -> bool {
        if px == 0 || py == 0 || px == pw - 1 || py == ph - 1 {
            true
        } else {
            !fg_mask[(py - 1) * bw + (px - 1)]
        }
    };
    while let Some((cx, cy)) = bg_q.pop_front() {
        let nbrs = [
            (cx.wrapping_sub(1), cy),
            (cx + 1, cy),
            (cx, cy.wrapping_sub(1)),
            (cx, cy + 1),
        ];
        for (nx, ny) in nbrs {
            if nx < pw && ny < ph && !bg_vis[ny * pw + nx] && is_bg_cell(nx, ny) {
                bg_vis[ny * pw + nx] = true;
                bg_q.push_back((nx, ny));
            }
        }
    }
    let mut hole_count = 0usize;
    for py in 1..(ph - 1) {
        for px in 1..(pw - 1) {
            if bg_vis[py * pw + px] || !is_bg_cell(px, py) {
                continue;
            }
            bg_vis[py * pw + px] = true;
            bg_q.push_back((px, py));
            let mut h_area = 0usize;
            while let Some((cx, cy)) = bg_q.pop_front() {
                h_area += 1;
                let nbrs = [
                    (cx.wrapping_sub(1), cy),
                    (cx + 1, cy),
                    (cx, cy.wrapping_sub(1)),
                    (cx, cy + 1),
                ];
                for (nx, ny) in nbrs {
                    if nx < pw && ny < ph && !bg_vis[ny * pw + nx] && is_bg_cell(nx, ny) {
                        bg_vis[ny * pw + nx] = true;
                        bg_q.push_back((nx, ny));
                    }
                }
            }
            if h_area >= 2 {
                hole_count += 1;
            }
        }
    }

    // 4-direction run-length stroke width & horizontal transitions
    let mut transitions = 0usize;
    for ry in t_min_y..=t_max_y {
        let mut prev = false;
        for rx in t_min_x..=t_max_x {
            let cur = fg_mask[ry * bw + rx];
            if cur && !prev {
                transitions += 1;
            }
            prev = cur;
        }
    }
    let mean_transitions = transitions as f32 / tight_bh.max(1) as f32;

    let mut sw_samples = Vec::with_capacity(fg_count.min(256));
    let sample_step = (fg_count / 180).max(1);
    let mut fg_seen = 0usize;
    for ly in t_min_y..=t_max_y {
        for lx in t_min_x..=t_max_x {
            if !fg_mask[ly * bw + lx] {
                continue;
            }
            fg_seen += 1;
            if !fg_seen.is_multiple_of(sample_step) {
                continue;
            }
            let run_len = |dx: isize, dy: isize| -> f32 {
                let mut len = 1usize;
                for dir in [-1isize, 1isize] {
                    let mut x = lx as isize + dx * dir;
                    let mut y = ly as isize + dy * dir;
                    while x >= 0
                        && y >= 0
                        && (x as usize) < bw
                        && (y as usize) < bh
                        && fg_mask[y as usize * bw + x as usize]
                    {
                        len += 1;
                        x += dx * dir;
                        y += dy * dir;
                    }
                }
                len as f32
            };
            let rh = run_len(1, 0);
            let rv = run_len(0, 1);
            let rd1 = run_len(1, 1) * std::f32::consts::SQRT_2;
            let rd2 = run_len(1, -1) * std::f32::consts::SQRT_2;
            sw_samples.push(rh.min(rv).min(rd1).min(rd2));
        }
    }
    let sw_cv = if sw_samples.is_empty() {
        0.0
    } else {
        let mean = sw_samples.iter().sum::<f32>() / sw_samples.len() as f32;
        let var = sw_samples
            .iter()
            .map(|&v| (v - mean) * (v - mean))
            .sum::<f32>()
            / sw_samples.len() as f32;
        if mean > 0.1 { var.sqrt() / mean } else { 0.0 }
    };

    Some(PatchStats {
        bw,
        bh,
        tight_bw,
        tight_bh,
        tight_norm,
        fg_count,
        fg_chroma_median,
        fg_chroma_p75,
        fg_hue_deg,
        fg_contrast_median,
        multi_color,
        non_diacritic_ccs,
        hole_count,
        has_inner_enclosure,
        sw_cv,
        mean_transitions,
    })
}

/// Checks for a continuous symmetric pill/box border around pixel bounds `[x0, y0, x1, y1]`
/// (exclusive `x1`, `y1`). Returns `true` for real keycaps `[1]..[4]` and `false` for
/// free-standing leading icons whose neighbors are ragged text or distant card borders.
pub(super) fn has_continuous_box_enclosure(
    lum: &[u8],
    w: usize,
    h: usize,
    bounds: [usize; 4],
    med_h: usize,
) -> bool {
    let [x0, y0, x1, y1] = bounds;
    if x1 <= x0 + 1 || y1 <= y0 + 1 || w < 8 || h < 8 {
        return false;
    }
    // Sample interior background from the 1px ring immediately outside [x0..x1, y0..y1]
    let rx0 = x0.saturating_sub(1);
    let ry0 = y0.saturating_sub(1);
    let rx1 = (x1 + 1).min(w);
    let ry1 = (y1 + 1).min(h);
    let mut ring = Vec::with_capacity((rx1 - rx0 + ry1 - ry0) * 2);
    for px in rx0..rx1 {
        ring.push(lum[ry0 * w + px]);
        ring.push(lum[(ry1 - 1) * w + px]);
    }
    for py in ry0..ry1 {
        ring.push(lum[py * w + rx0]);
        ring.push(lum[py * w + (rx1 - 1)]);
    }
    let bg = median_sorted(&mut ring) as i32;
    let max_pad = ((med_h as f32 * 1.15).round() as usize).clamp(8, 28);

    // Find first contrasting wall on each side and verify >= 70% continuity along glyph span
    let find_wall = |is_horiz: bool, dir: isize| -> Option<usize> {
        let start = if is_horiz {
            if dir < 0 { x0 } else { x1 - 1 }
        } else if dir < 0 {
            y0
        } else {
            y1 - 1
        };
        let mid = if is_horiz {
            (y0 + y1) / 2
        } else {
            (x0 + x1) / 2
        };
        for d in 2..=max_pad {
            let coord = start as isize + dir * d as isize;
            if coord < 1 || (is_horiz && coord >= (w - 1) as isize) || (!is_horiz && coord >= (h - 1) as isize) {
                return None;
            }
            let c = coord as usize;
            let center_v = if is_horiz { lum[mid * w + c] } else { lum[c * w + mid] } as i32;
            if (center_v - bg).abs() < 14 {
                continue;
            }
            // Verify continuity along the orthogonal span (allowing +-1px anti-aliasing wobble)
            let (span_lo, span_hi) = if is_horiz { (y0, y1) } else { (x0, x1) };
            let span_len = (span_hi - span_lo).max(1);
            let mut hits = 0usize;
            for s in span_lo..span_hi {
                let hit = (-1isize..=1isize).any(|off| {
                    let cc = (c as isize + off).clamp(0, (if is_horiz { w } else { h } - 1) as isize) as usize;
                    let v = if is_horiz { lum[s * w + cc] } else { lum[cc * w + s] } as i32;
                    (v - bg).abs() >= 12
                });
                if hit {
                    hits += 1;
                }
            }
            if hits * 10 >= span_len * 7 {
                return Some(d);
            }
        }
        None
    };

    let d_left = find_wall(true, -1);
    let d_right = find_wall(true, 1);
    let d_top = find_wall(false, -1);
    let d_bot = find_wall(false, 1);

    let walls = [d_left, d_right, d_top, d_bot].into_iter().flatten().count();
    if walls < 3 {
        return false;
    }
    if let (Some(dl), Some(dr)) = (d_left, d_right)
        && dl.max(dr) > dl.min(dr) * 2 + 6
    {
        return false;
    }
    if let (Some(dt), Some(db)) = (d_top, d_bot)
        && dt.max(db) > dt.min(db) * 2 + 6
    {
        return false;
    }
    true
}

pub(super) fn has_continuous_box_enclosure_norm(img: &RgbaImage, norm_rect: [f32; 4]) -> bool {
    let w = img.width() as usize;
    let h = img.height() as usize;
    if w < 12 || h < 12 {
        return false;
    }
    let x0 = ((norm_rect[0] * w as f32).floor() as isize).clamp(0, (w - 2) as isize) as usize;
    let y0 = ((norm_rect[1] * h as f32).floor() as isize).clamp(0, (h - 2) as isize) as usize;
    let x1 = ((norm_rect[2] * w as f32).ceil() as isize).clamp((x0 + 2) as isize, w as isize) as usize;
    let y1 = ((norm_rect[3] * h as f32).ceil() as isize).clamp((y0 + 2) as isize, h as isize) as usize;
    let bh = y1 - y0;
    let max_pad = ((bh as f32 * 1.15).round() as usize).clamp(8, 28);
    let rx0 = x0.saturating_sub(max_pad + 2);
    let ry0 = y0.saturating_sub(max_pad + 2);
    let rx1 = (x1 + max_pad + 2).min(w);
    let ry1 = (y1 + max_pad + 2).min(h);
    let rw = rx1 - rx0;
    let rh = ry1 - ry0;
    let raw = img.as_raw();
    let mut lum = Vec::with_capacity(rw * rh);
    for py in ry0..ry1 {
        for px in rx0..rx1 {
            let idx = (py * w + px) * 4;
            lum.push(((raw[idx] as u32 * 299 + raw[idx + 1] as u32 * 587 + raw[idx + 2] as u32 * 114) / 1000) as u8);
        }
    }
    has_continuous_box_enclosure(&lum, rw, rh, [x0 - rx0, y0 - ry0, x1 - rx0, y1 - ry0], bh)
}

/// Returns `true` when a recognized 1-character token is likely a misread UI icon rather than
/// genuine text or a boxed keycap digit (`[1]..[4]`).
#[derive(Clone, Copy)]
pub(super) struct PatchColorStats {
    pub(super) fg_chroma_median: u8,
    pub(super) fg_chroma_p75: u8,
    pub(super) fg_hue_deg: f32,
}

/// Lightweight color-only patch analysis (no `fg_mask`, CC BFS, Euler BFS, or SWT).
pub(super) fn analyze_patch_color(img: &RgbaImage, norm_rect: [f32; 4]) -> Option<PatchColorStats> {
    let w = img.width() as usize;
    let h = img.height() as usize;
    if w < 4 || h < 4 {
        return None;
    }
    let x0 = ((norm_rect[0] * w as f32).floor() as isize).clamp(0, (w - 1) as isize) as usize;
    let y0 = ((norm_rect[1] * h as f32).floor() as isize).clamp(0, (h - 1) as isize) as usize;
    let x1 = ((norm_rect[2] * w as f32).ceil() as isize).clamp((x0 + 1) as isize, w as isize) as usize;
    let y1 = ((norm_rect[3] * h as f32).ceil() as isize).clamp((y0 + 1) as isize, h as isize) as usize;
    if x1 - x0 < 3 || y1 - y0 < 3 {
        return None;
    }
    let raw = img.as_raw();
    let ox0 = x0.saturating_sub(2);
    let oy0 = y0.saturating_sub(2);
    let ox1 = (x1 + 2).min(w);
    let oy1 = (y1 + 2).min(h);
    let cap = (ox1 - ox0 + oy1 - oy0) * 2;
    let mut br = Vec::with_capacity(cap);
    let mut bg_g = Vec::with_capacity(cap);
    let mut bb = Vec::with_capacity(cap);
    for px in ox0..ox1 {
        let i0 = (oy0 * w + px) * 4;
        let i1 = ((oy1 - 1) * w + px) * 4;
        br.push(raw[i0]);
        bg_g.push(raw[i0 + 1]);
        bb.push(raw[i0 + 2]);
        br.push(raw[i1]);
        bg_g.push(raw[i1 + 1]);
        bb.push(raw[i1 + 2]);
    }
    for py in oy0..oy1 {
        let i0 = (py * w + ox0) * 4;
        let i1 = (py * w + (ox1 - 1)) * 4;
        br.push(raw[i0]);
        bg_g.push(raw[i0 + 1]);
        bb.push(raw[i0 + 2]);
        br.push(raw[i1]);
        bg_g.push(raw[i1 + 1]);
        bb.push(raw[i1 + 2]);
    }
    let bg_r = median_sorted(&mut br) as i32;
    let bg_g_med = median_sorted(&mut bg_g) as i32;
    let bg_b = median_sorted(&mut bb) as i32;

    let mut fg_chromas = Vec::new();
    let mut fg_hues = Vec::new();
    for py in y0..y1 {
        for px in x0..x1 {
            let idx = (py * w + px) * 4;
            let r = raw[idx];
            let g = raw[idx + 1];
            let b = raw[idx + 2];
            let dr = (r as i32 - bg_r).abs();
            let dg = (g as i32 - bg_g_med).abs();
            let db = (b as i32 - bg_b).abs();
            if dr.max(dg).max(db) >= 26 || (dr * dr + dg * dg + db * db) >= 34 * 34 {
                let (chroma, hue) = rgb_chroma_and_hue(r, g, b);
                fg_chromas.push(chroma);
                if chroma >= 38
                    && let Some(hv) = hue
                {
                    fg_hues.push(hv);
                }
            }
        }
    }
    if fg_chromas.len() < 4 {
        return None;
    }
    fg_chromas.sort_unstable();
    let fg_chroma_median = fg_chromas[fg_chromas.len() / 2];
    let fg_chroma_p75 = fg_chromas[(fg_chromas.len() * 3) / 4];
    let fg_hue_deg = if fg_hues.is_empty() {
        0.0
    } else {
        fg_hues.sort_by(f32::total_cmp);
        fg_hues[fg_hues.len() / 2]
    };
    Some(PatchColorStats {
        fg_chroma_median,
        fg_chroma_p75,
        fg_hue_deg,
    })
}

pub(super) fn is_likely_ui_icon(
    img: &RgbaImage,
    word: &NormalizedWord,
    neighbor_rects: &[([f32; 4], Option<PatchColorStats>)],
) -> bool {
    let trimmed = word.text.trim();
    if trimmed.is_empty() {
        return true;
    }
    let mut chars = trimmed.chars();
    let Some(first) = chars.next() else {
        return true;
    };
    if chars.next().is_some() {
        return false;
    }
    if is_icon_hallucination_symbol(first) {
        return true;
    }

    let Some(stats) = analyze_rgba_patch(img, word.norm_rect) else {
        return false;
    };
    if stats.multi_color || stats.hole_count >= 3 {
        return true;
    }

    let tight_aspect = stats.tight_bw as f32 / stats.tight_bh.max(1) as f32;
    let tight_fill = stats.fg_count as f32 / (stats.tight_bw * stats.tight_bh).max(1) as f32;

    // Keycap / boxed / clean digit protection: a high-confidence, single-color ASCII
    // digit with <= 2 holes is real numeric text (e.g. [1]..[4], step badges), never a UI icon.
    if first.is_ascii_digit()
        && word.confidence >= 0.80
        && !stats.multi_color
        && stats.hole_count <= 2
        && tight_fill < 0.70
    {
        return false;
    }
    if first.is_ascii_digit()
        && tight_fill < 0.62
        && stats.mean_transitions < 2.6
        && has_continuous_box_enclosure_norm(img, stats.tight_norm)
    {
        return false;
    }

    if stats.has_inner_enclosure && !first.is_ascii_digit() {
        return true;
    }

    // Check neighbor colors & same-row accent hue sharing
    let mut color_mismatch = false;
    let mut same_row_accent_match = false;
    let wy_c = (word.norm_rect[1] + word.norm_rect[3]) * 0.5;
    let wh = (word.norm_rect[3] - word.norm_rect[1]).max(0.005);

    if stats.fg_chroma_median >= 45 || (stats.fg_chroma_p75 >= 50 && stats.fg_chroma_median >= 28) {
        let mut neighbor_chromas = Vec::new();
        let mut neighbor_hues = Vec::new();
        for &(nr, ref cached_ns) in neighbor_rects.iter().take(12) {
            let owned;
            let ns = match cached_ns {
                Some(s) => s,
                None => {
                    owned = analyze_patch_color(img, nr);
                    let Some(ref s) = owned else { continue };
                    s
                }
            };
            neighbor_chromas.push(ns.fg_chroma_median);
            if ns.fg_chroma_median >= 24 {
                neighbor_hues.push(ns.fg_hue_deg);
            }
            let ny_c = (nr[1] + nr[3]) * 0.5;
            let h_gap = (nr[0] - word.norm_rect[2])
                .max(word.norm_rect[0] - nr[2])
                .max(0.0);
            if (ny_c - wy_c).abs() <= wh * 0.75
                && h_gap <= wh * 9.0
                && ns.fg_chroma_p75 >= 35
                && circular_hue_diff(ns.fg_hue_deg, stats.fg_hue_deg) <= 30.0
            {
                same_row_accent_match = true;
            }
        }
        if !same_row_accent_match {
            if !neighbor_chromas.is_empty() {
                let n_med = median_sorted(&mut neighbor_chromas);
                let hue_diff = neighbor_hues
                    .iter()
                    .any(|&nh| circular_hue_diff(nh, stats.fg_hue_deg) > 40.0);
                if (n_med <= 32 && stats.fg_chroma_p75 >= n_med.saturating_add(30))
                    || (n_med <= 25)
                    || hue_diff
                {
                    color_mismatch = true;
                }
            } else if stats.fg_chroma_median >= 75 && (tight_fill >= 0.35 || stats.mean_transitions >= 2.0) {
                color_mismatch = true;
            }
        }
    }

    if same_row_accent_match && first.is_alphanumeric() && !stats.has_inner_enclosure && stats.non_diacritic_ccs <= 1 {
        return false;
    }

    let box_aspect = stats.bw as f32 / stats.bh.max(1) as f32;
    let icon_shape = (0.70..=1.42).contains(&tight_aspect)
        || tight_fill >= 0.42
        || stats.mean_transitions >= 2.2
        || (stats.fg_chroma_p75 >= 60 && (0.55..=2.2).contains(&box_aspect));

    if color_mismatch && icon_shape {
        return true;
    }

    // Weighted evidence score for monochrome / ambiguous single-char hallucinations
    let mut score: f32 = 0.0;
    if (word.pass_mask & 0b11) == 0b11 && !word.pass_exact_agree {
        score += 2.2;
    }
    if word.pass_mask == 0b10 && word.confidence < 0.75 {
        score += 1.2;
    }
    if word.confidence < 0.55 || word.cand_margin < 0.25 {
        score += 1.2;
    }
    if word.pass_exact_agree && word.confidence >= 0.80 && word.cand_margin >= 0.45 {
        score -= 1.5;
    }
    if stats.non_diacritic_ccs >= 2
        && !matches!(first, '=' | '%' | ':' | ';' | '!' | '?' | '"')
        && !(!first.is_ascii() && first.is_alphabetic())
    {
        score += 1.8;
    }
    if (0.78..=1.35).contains(&tight_aspect)
        && (tight_fill >= 0.48 || stats.mean_transitions >= 2.4)
        && !matches!(
            first,
            'O' | '0' | 'Q' | 'D' | 'G' | 'M' | 'W' | 'Ж' | 'Ш' | 'Щ' | 'Ю' | 'Ф' | '@'
        )
    {
        score += 1.3;
    }
    if stats.sw_cv >= 0.55 {
        score += 1.2;
    }
    if color_mismatch {
        score += 1.6;
    }

    score >= 3.0
}

fn word_has_icon_prefix_attachment(
    img: &RgbaImage,
    w: &NormalizedWord,
    neighbor_rects: &[([f32; 4], Option<PatchColorStats>)],
) -> Option<String> {
    let trimmed = w.text.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() < 3 {
        return None;
    }
    let has_path_or_code = trimmed.contains('.') || trimmed.contains('/');
    if is_icon_hallucination_symbol(chars[0]) {
        // Handle "®3Область" -> strip symbol + optional stray digit attached to capitalized word
        if chars.len() >= 4
            && chars[1].is_ascii_digit()
            && chars[2].is_alphabetic()
            && chars[2].is_uppercase()
        {
            return Some(chars[2..].iter().collect());
        }
        return Some(chars[1..].iter().collect());
    }
    if matches!(chars[0], '(' | '[' | '{') && is_icon_hallucination_symbol(chars[1]) {
        let mut out = String::with_capacity(trimmed.len());
        out.push(chars[0]);
        out.extend(&chars[2..]);
        return Some(out);
    }
    if has_path_or_code {
        let (check_idx, prefix_rect) = if matches!(chars[0], '(' | '[' | '{') && !chars[1].is_ascii() {
            let x1 = w.norm_rect[0] + (w.norm_rect[2] - w.norm_rect[0]) * (2.2 / chars.len() as f32).min(0.45);
            (Some(1), [w.norm_rect[0], w.norm_rect[1], x1, w.norm_rect[3]])
        } else if !chars[0].is_ascii() && chars[1..].iter().all(|c| c.is_ascii()) {
            let x1 = w.norm_rect[0] + (w.norm_rect[2] - w.norm_rect[0]) * (1.5 / chars.len() as f32).min(0.40);
            (Some(0), [w.norm_rect[0], w.norm_rect[1], x1, w.norm_rect[3]])
        } else {
            (None, [0.0; 4])
        };
        if let Some(ci) = check_idx
            && let Some(ps) = analyze_rgba_patch(img, prefix_rect)
        {
            let suffix_rect = [prefix_rect[2], w.norm_rect[1], w.norm_rect[2], w.norm_rect[3]];
            let mut n_chromas = Vec::new();
            if let Some(ss) = analyze_rgba_patch(img, suffix_rect) {
                n_chromas.push(ss.fg_chroma_median);
            }
            for &(nr, ref cached_ns) in neighbor_rects.iter().take(4) {
                if let Some(ns) = cached_ns {
                    n_chromas.push(ns.fg_chroma_median);
                } else if let Some(ns) = analyze_patch_color(img, nr) {
                    n_chromas.push(ns.fg_chroma_median);
                }
            }
            let n_med = median_sorted(&mut n_chromas);
            if ps.multi_color || (ps.fg_chroma_p75 >= 45 && n_med <= 28) {
                let mut out = String::with_capacity(trimmed.len());
                if ci == 1 {
                    out.push(chars[0]);
                    out.extend(&chars[2..]);
                } else {
                    out.extend(&chars[1..]);
                }
                return Some(out);
            }
        }
    }
    None
}

/// Cleans inline bracket+icon tokens, attached icon prefixes, and standalone icon false
/// positives on `lines`, returning `(kept_lines, rejected_icon_rects)` so downstream passes
/// never resurrect dropped icons.
pub(super) fn filter_icon_hallucinations(
    img: &RgbaImage,
    lines: Vec<NormalizedLine>,
    extra_neighbors: &[[f32; 4]],
) -> (Vec<NormalizedLine>, Vec<[f32; 4]>) {
    let mut global_neighbors: Vec<([f32; 4], Option<PatchColorStats>)> = lines
        .iter()
        .flat_map(|l| l.words.iter())
        .filter(|w| w.text.chars().filter(|c| c.is_alphanumeric()).count() >= 2)
        .take(12)
        .map(|w| (w.norm_rect, analyze_patch_color(img, w.norm_rect)))
        .collect();
    if global_neighbors.is_empty() {
        for &r in extra_neighbors.iter().take(12) {
            global_neighbors.push((r, analyze_patch_color(img, r)));
        }
    }

    let mut out = Vec::with_capacity(lines.len());
    let mut rejected_rects = Vec::new();

    for line in lines {
        let mut neighbor_rects: Vec<([f32; 4], Option<PatchColorStats>)> = line
            .words
            .iter()
            .filter(|w| w.text.chars().filter(|c| c.is_alphanumeric()).count() >= 2)
            .map(|w| (w.norm_rect, analyze_patch_color(img, w.norm_rect)))
            .collect();
        if neighbor_rects.is_empty() {
            neighbor_rects = global_neighbors.clone();
        }

        let line_orientation = line.orientation;
        let words = line.words;
        let mut kept: Vec<NormalizedWord> = Vec::with_capacity(words.len());
        let mut pending_prefix: Option<(String, [f32; 4])> = None;

        for (idx, w) in words.iter().enumerate() {
            let trimmed = w.text.trim();
            if trimmed.is_empty() {
                continue;
            }
            let chars: Vec<char> = trimmed.chars().collect();
            if chars.len() == 2 {
                let (c0, c1) = (chars[0], chars[1]);
                let has_next = idx + 1 < words.len();
                if matches!(c0, '(' | '[' | '{') {
                    let right_half = [
                        w.norm_rect[0] + (w.norm_rect[2] - w.norm_rect[0]) * 0.35,
                        w.norm_rect[1],
                        w.norm_rect[2],
                        w.norm_rect[3],
                    ];
                    let dummy = NormalizedWord {
                        text: c1.to_string(),
                        norm_rect: right_half,
                        confidence: w.confidence,
                        cand_margin: w.cand_margin,
                        pass_mask: w.pass_mask,
                        pass_exact_agree: w.pass_exact_agree,
                    };
                    if is_icon_hallucination_symbol(c1) || is_likely_ui_icon(img, &dummy, &neighbor_rects) {
                        rejected_rects.push(right_half);
                        let open_rect = [
                            w.norm_rect[0],
                            w.norm_rect[1],
                            (w.norm_rect[0] + w.norm_rect[2]) * 0.5,
                            w.norm_rect[3],
                        ];
                        if has_next {
                            pending_prefix = Some((c0.to_string(), open_rect));
                        } else {
                            kept.push(NormalizedWord {
                                text: c0.to_string(),
                                norm_rect: open_rect,
                                confidence: w.confidence,
                                cand_margin: w.cand_margin,
                                pass_mask: w.pass_mask,
                                pass_exact_agree: w.pass_exact_agree,
                            });
                        }
                        continue;
                    }
                }
                if matches!(c1, ')' | ']' | '}') && !kept.is_empty() {
                    let left_half = [
                        w.norm_rect[0],
                        w.norm_rect[1],
                        (w.norm_rect[0] + w.norm_rect[2]) * 0.5,
                        w.norm_rect[3],
                    ];
                    let dummy = NormalizedWord {
                        text: c0.to_string(),
                        norm_rect: left_half,
                        confidence: w.confidence,
                        cand_margin: w.cand_margin,
                        pass_mask: w.pass_mask,
                        pass_exact_agree: w.pass_exact_agree,
                    };
                    if is_icon_hallucination_symbol(c0) || is_likely_ui_icon(img, &dummy, &neighbor_rects) {
                        rejected_rects.push(left_half);
                        if let Some(prev) = kept.last_mut() {
                            prev.text.push(c1);
                            prev.norm_rect[2] = prev.norm_rect[2].max(w.norm_rect[2]);
                        }
                        continue;
                    }
                }
                // Drop 2-char colored icon hallucinations (e.g. "rs", "o8", "Г7")
                if w.confidence < 0.85
                    && let Some(ps) = analyze_rgba_patch(img, w.norm_rect)
                {
                    let aspect = ps.tight_bw as f32 / ps.tight_bh.max(1) as f32;
                    let mut n_chromas = Vec::new();
                    for &(_nr, ref cached_ns) in neighbor_rects.iter().take(6) {
                        if let Some(ns) = cached_ns {
                            n_chromas.push(ns.fg_chroma_median);
                        }
                    }
                    let n_med = median_sorted(&mut n_chromas);
                    if (0.70..=1.45).contains(&aspect)
                        && (ps.multi_color || (ps.fg_chroma_p75 >= 55 && !n_chromas.is_empty() && n_med <= 28))
                    {
                        rejected_rects.push(w.norm_rect);
                        continue;
                    }
                }
            }

            if chars.len() == 1 && is_likely_ui_icon(img, w, &neighbor_rects) {
                // Protect accented/alphabetic single-letter words flanked on BOTH sides by words on the same row
                let has_left = !kept.is_empty();
                let has_right = idx + 1 < words.len();
                let is_inline_alpha = chars[0].is_alphabetic() && has_left && has_right;
                if !is_inline_alpha {
                    rejected_rects.push(w.norm_rect);
                    if let Some(prev) = kept.last()
                        && matches!(prev.text.as_str(), "(" | "[" | "{")
                        && let Some(open_w) = kept.pop()
                    {
                        pending_prefix = Some((open_w.text, open_w.norm_rect));
                    }
                    continue;
                }
            }

            let mut next_text = w.text.clone();
            let mut next_rect = w.norm_rect;
            if let Some(cleaned) = word_has_icon_prefix_attachment(img, w, &neighbor_rects) {
                next_text = cleaned;
            }
            if let Some((prefix, pre_rect)) = pending_prefix.take() {
                next_text = format!("{prefix}{next_text}");
                next_rect[0] = next_rect[0].min(pre_rect[0]);
                next_rect[1] = next_rect[1].min(pre_rect[1]);
                next_rect[3] = next_rect[3].max(pre_rect[3]);
            }
            kept.push(NormalizedWord {
                text: next_text,
                norm_rect: next_rect,
                confidence: w.confidence,
                cand_margin: w.cand_margin,
                pass_mask: w.pass_mask,
                pass_exact_agree: w.pass_exact_agree,
            });
        }

        if let Some((prefix, pre_rect)) = pending_prefix.take() {
            kept.push(NormalizedWord {
                text: prefix,
                norm_rect: pre_rect,
                confidence: 1.0,
                cand_margin: 1.0,
                pass_mask: 0b1,
                pass_exact_agree: false,
            });
        }

        if kept.is_empty() {
            continue;
        }
        let text = kept.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
        let mut min_x = 1.0_f32;
        let mut min_y = 1.0_f32;
        let mut max_x = 0.0_f32;
        let mut max_y = 0.0_f32;
        for w in &kept {
            min_x = min_x.min(w.norm_rect[0]);
            min_y = min_y.min(w.norm_rect[1]);
            max_x = max_x.max(w.norm_rect[2]);
            max_y = max_y.max(w.norm_rect[3]);
        }
        out.push(NormalizedLine {
            text,
            norm_rect: [min_x, min_y, max_x.max(min_x), max_y.max(min_y)],
            words: kept,
            orientation: line_orientation,
        });
    }
    (out, rejected_rects)
}

fn is_valid_leading_one_letter_word(ch: char) -> bool {
    matches!(
        ch,
        'a' | 'A'
            | 'I'
            | 'у'
            | 'У'
            | 'в'
            | 'В'
            | 'і'
            | 'І'
            | 'з'
            | 'З'
            | 'о'
            | 'О'
            | 'я'
            | 'Я'
            | 'y'
            | 'Y'
            | 'o'
            | 'O'
            | 'à'
            | 'À'
            | 'è'
            | 'È'
            | 'e'
            | 'E'
            | 'u'
            | 'U'
            | 'w'
            | 'W'
            | 'z'
            | 'Z'
            | 'i'
            | 'є'
            | 'Є'
            | 'й'
            | 'Й'
            | 'é'
            | 'É'
    )
}

fn is_cyrillic_char(c: char) -> bool {
    ('\u{0400}'..='\u{04FF}').contains(&c)
}

fn is_numeric_or_unit_token(text: &str) -> bool {
    let t = text.trim();
    !t.is_empty()
        && t.chars().any(|c| c.is_ascii_digit())
        && t.chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '%' | '°' | '+' | '-'))
}

fn is_left_stepper_bracket(t: &str) -> bool {
    matches!(t, "<" | "＜" | "‹")
}

fn is_right_stepper_bracket(t: &str) -> bool {
    matches!(t, ">" | "＞" | "›")
}

fn is_unsupported_script_garbage(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() {
        return true;
    }
    let has_alnum = t.chars().any(|c| c.is_alphanumeric());
    let all_sym = t.chars().all(|c| !c.is_alphanumeric());
    if all_sym && t.chars().all(|c| matches!(c, '…' | '!' | '！' | '?' | '？' | '.' | '•' | '·' | '-' | '_' | '—')) {
        return true;
    }
    // Vietnamese extended Latin (U+1EA0..U+1EFF) is not in the 10 OCR languages and only appears
    // as icon hallucinations (e.g. "ỊẠỊT").
    let has_viet_ext = t.chars().any(|c| ('\u{1EA0}'..='\u{1EFF}').contains(&c));
    has_viet_ext || (!has_alnum && t.chars().count() <= 3 && t.chars().any(is_icon_hallucination_symbol))
}

fn strip_stepper_brackets_from_token(t: &str) -> Option<String> {
    let chars: Vec<char> = t.chars().collect();
    if chars.len() >= 3
        && matches!(chars[0], '<' | '＜' | '‹' | 'K')
        && matches!(chars[chars.len() - 1], '>' | '＞' | '›')
    {
        let inner: String = chars[1..chars.len() - 1].iter().collect();
        if is_numeric_or_unit_token(inner.trim()) {
            return Some(inner.trim().to_string());
        }
    }
    // Handle "< 90°12" / "K190°12" style stepper misread around degree sign (require trailing digits for 'K' so "K90°" stays intact)
    if t.contains('°')
        && chars.len() >= 4
        && (matches!(chars[0], '<' | '＜' | '‹')
            || (chars[0] == 'K' && t.split('°').nth(1).is_some_and(|after| !after.is_empty() && after.chars().all(|c| c.is_ascii_digit()))))
    {
        let digits_deg: String = chars[1..]
            .iter()
            .copied()
            .take_while(|c| c.is_ascii_digit() || *c == '°')
            .collect();
        if digits_deg.contains('°') && digits_deg.chars().any(|c| c.is_ascii_digit()) {
            return Some(digits_deg);
        }
    }
    None
}

/// Post-merge row-level UI chrome filter operating on merged `OcrLine`s: removes monochrome/accent
/// leading row icons (`[T]`, `∠`, `✎`, `❏`), trailing dropdown chevrons (`v`, `^`), flanking
/// stepper arrows (`< 90° >`, `＜45°>`), and pure-symbol/garbage toolbar hallucinations.
pub(super) fn filter_row_ui_chrome_ocr(
    img: &RgbaImage,
    region: Rect,
    lines: Vec<OcrLine>,
) -> Vec<OcrLine> {
    if lines.is_empty() || region.width() <= 0.0 || region.height() <= 0.0 {
        return lines;
    }
    let mut deg0_lines = Vec::with_capacity(lines.len());
    let mut rotated_lines = Vec::new();
    for line in lines {
        if line.orientation == TextOrientation::Deg0 {
            deg0_lines.push(line);
        } else {
            rotated_lines.push(line);
        }
    }
    if deg0_lines.is_empty() {
        return rotated_lines;
    }

    let norm_lines: Vec<NormalizedLine> = deg0_lines
        .into_iter()
        .map(|l| {
            let words: Vec<NormalizedWord> = l
                .words
                .into_iter()
                .map(|w| NormalizedWord {
                    text: w.text,
                    norm_rect: [
                        ((w.rect.min.x - region.min.x) / region.width()).clamp(0.0, 1.0),
                        ((w.rect.min.y - region.min.y) / region.height()).clamp(0.0, 1.0),
                        ((w.rect.max.x - region.min.x) / region.width()).clamp(0.0, 1.0),
                        ((w.rect.max.y - region.min.y) / region.height()).clamp(0.0, 1.0),
                    ],
                    confidence: 0.9,
                    cand_margin: 0.9,
                    pass_mask: 0b1,
                    pass_exact_agree: true,
                })
                .collect();
            let text = words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
            NormalizedLine {
                text,
                norm_rect: [
                    ((l.rect.min.x - region.min.x) / region.width()).clamp(0.0, 1.0),
                    ((l.rect.min.y - region.min.y) / region.height()).clamp(0.0, 1.0),
                    ((l.rect.max.x - region.min.x) / region.width()).clamp(0.0, 1.0),
                    ((l.rect.max.y - region.min.y) / region.height()).clamp(0.0, 1.0),
                ],
                words,
                orientation: TextOrientation::Deg0,
            }
        })
        .collect();

    let filtered = filter_row_ui_chrome(img, norm_lines);
    let mut out: Vec<OcrLine> = filtered
        .into_iter()
        .map(|nl| {
            let words = nl
                .words
                .into_iter()
                .map(|nw| super::OcrWord {
                    text: nw.text,
                    rect: Rect::from_min_max(
                        Pos2::new(
                            region.min.x + nw.norm_rect[0] * region.width(),
                            region.min.y + nw.norm_rect[1] * region.height(),
                        ),
                        Pos2::new(
                            region.min.x + nw.norm_rect[2] * region.width(),
                            region.min.y + nw.norm_rect[3] * region.height(),
                        ),
                    ),
                })
                .collect();
            OcrLine {
                rect: Rect::from_min_max(
                    Pos2::new(
                        region.min.x + nl.norm_rect[0] * region.width(),
                        region.min.y + nl.norm_rect[1] * region.height(),
                    ),
                    Pos2::new(
                        region.min.x + nl.norm_rect[2] * region.width(),
                        region.min.y + nl.norm_rect[3] * region.height(),
                    ),
                ),
                words,
                window_id: None,
                block_id: 0,
                group_id: 0,
                orientation: nl.orientation,
            }
        })
        .collect();
    out.extend(rotated_lines);
    out
}

pub(super) fn filter_row_ui_chrome(
    img: &RgbaImage,
    mut lines: Vec<NormalizedLine>,
) -> Vec<NormalizedLine> {
    if lines.is_empty() {
        return lines;
    }
    let img_w = img.width().max(1) as f32;
    let img_h = img.height().max(1) as f32;

    // 1. Detect left icon gutter columns across rows
    let mut row_heights: Vec<f32> = lines
        .iter()
        .map(|l| (l.norm_rect[3] - l.norm_rect[1]).max(0.004))
        .collect();
    row_heights.sort_by(f32::total_cmp);
    let med_h = row_heights[row_heights.len() / 2];

    struct GutterSample {
        line_idx: usize,
        w0_cx: f32,
        w1_x0: f32,
        w0_char: Option<char>,
    }
    let mut gutter_samples = Vec::new();
    for (li, line) in lines.iter().enumerate() {
        if line.words.len() >= 2
            && line.words[0].text.chars().count() == 1
            && line.words[1].text.chars().filter(|c| c.is_alphanumeric()).count() >= 2
        {
            let w0 = &line.words[0];
            let w1 = &line.words[1];
            gutter_samples.push(GutterSample {
                line_idx: li,
                w0_cx: (w0.norm_rect[0] + w0.norm_rect[2]) * 0.5,
                w1_x0: w1.norm_rect[0],
                w0_char: w0.text.chars().next(),
            });
        }
    }
    let mut in_gutter = vec![false; lines.len()];
    for s in &gutter_samples {
        let aligned: Vec<&GutterSample> = gutter_samples
            .iter()
            .filter(|o| (o.w0_cx - s.w0_cx).abs() <= med_h * 0.65 && (o.w1_x0 - s.w1_x0).abs() <= med_h * 0.65)
            .collect();
        if aligned.len() >= 2 {
            let sequential_nums = aligned
                .iter()
                .all(|a| a.w0_char.is_some_and(|c| c.is_ascii_digit()));
            if !sequential_nums {
                in_gutter[s.line_idx] = true;
            }
        }
    }

    // 3. Per-line UI chrome filtering (leading icons, dropdown chevrons, stepper arrows)
    let mut keep_line = vec![true; lines.len()];
    for (li, line) in lines.iter_mut().enumerate() {
        if line.words.is_empty() {
            keep_line[li] = false;
            continue;
        }

        // (0) Drop standalone garbage/symbol-only lines (e.g. "…！", "ỊẠỊT")
        if line.words.iter().all(|w| is_unsupported_script_garbage(&w.text)) {
            keep_line[li] = false;
            continue;
        }

        // (a) Strip merged stepper "<90°>", "＜45°>" into "90°" / "45°"
        for w in &mut line.words {
            let t = w.text.trim();
            if let Some(cleaned) = strip_stepper_brackets_from_token(t) {
                w.text = cleaned;
            }
        }

        // (b) Strip flanking stepper arrows "<  90°  >" or edge-only "<" / ">" around numeric pill
        if line.words.len() >= 3
            && is_left_stepper_bracket(line.words[0].text.trim())
            && is_right_stepper_bracket(line.words.last().unwrap().text.trim())
        {
            let mid = &line.words[1..line.words.len() - 1];
            if mid.len() <= 3 && mid.iter().all(|w| is_numeric_or_unit_token(&w.text)) {
                line.words.pop();
                line.words.remove(0);
            }
        } else if line.words.len() == 2 {
            let w0_t = line.words[0].text.trim();
            let w1_t = line.words[1].text.trim();
            if is_left_stepper_bracket(w0_t)
                && is_numeric_or_unit_token(w1_t)
                && has_continuous_box_enclosure_norm(img, line.words[1].norm_rect)
            {
                line.words.remove(0);
            } else if is_right_stepper_bracket(w1_t)
                && is_numeric_or_unit_token(w0_t)
                && has_continuous_box_enclosure_norm(img, line.words[0].norm_rect)
            {
                line.words.pop();
            }
        }

        if line.words.is_empty() {
            keep_line[li] = false;
            continue;
        }

        // (c) Strip trailing dropdown chevron ("Українська  v", "GOST Type AU (System)  v")
        if line.words.len() >= 2 {
            let last_idx = line.words.len() - 1;
            let last_t = line.words[last_idx].text.trim().to_string();
            let prev = &line.words[last_idx - 1];
            let last_w = &line.words[last_idx];
            let prev_h = ((prev.norm_rect[3] - prev.norm_rect[1]) * img_h).max(4.0);
            let last_h = ((last_w.norm_rect[3] - last_w.norm_rect[1]) * img_h).max(1.0);
            let last_w_px = ((last_w.norm_rect[2] - last_w.norm_rect[0]) * img_w).max(1.0);
            let gap = (last_w.norm_rect[0] - prev.norm_rect[2]) * img_w;
            let prev_has_alnum = prev.text.chars().any(|c| c.is_alphanumeric());

            let prev_multi_alnum = prev.text.chars().filter(|c| c.is_alphanumeric()).count() >= 2;
            let drop_chevron = if prev_multi_alnum && matches!(last_t.as_str(), "v" | "^" | "∨" | "▾") {
                true
            } else if prev_has_alnum && last_t == "V" {
                (last_w_px / last_h) >= 1.15 || last_h <= 0.72 * prev_h || gap >= 0.75 * prev_h
            } else {
                false
            };
            if drop_chevron {
                line.words.pop();
            }
        }

        if line.words.is_empty() {
            keep_line[li] = false;
            continue;
        }

        // (d) Strip leading monochrome/accent UI icon ([T], ∠, ✎, ❏) or non-ASCII garbage prefix ("Г-7")
        if line.words.len() >= 2
            && line.words[1].text.chars().filter(|c| c.is_alphanumeric()).count() >= 2
            && line.words[0].text.chars().count() <= 3
            && line.words[0].text.contains('-')
            && line.words[0].text.chars().any(|c| c.is_ascii_digit())
            && line.words[0].text.chars().any(|c| c.is_alphabetic() && !c.is_ascii())
            && line.words[1].text.chars().any(is_cyrillic_char)
            && line.words[1].text.chars().next().is_some_and(|c| c.is_uppercase())
        {
            line.words.remove(0);
        }
        if line.words.len() >= 2
            && line.words[0].text.chars().count() == 1
            && line.words[1].text.chars().filter(|c| c.is_alphanumeric()).count() >= 2
        {
            let w0 = &line.words[0];
            let w1 = &line.words[1];
            let ch = w0.text.chars().next().unwrap_or(' ');
            let is_boxed_digit = ch.is_ascii_digit() && has_continuous_box_enclosure_norm(img, w0.norm_rect);
            if !is_boxed_digit
                && let (Some(s0), Some(s1)) = (analyze_rgba_patch(img, w0.norm_rect), analyze_rgba_patch(img, w1.norm_rect))
            {
                let mut icon_score = 0i32;
                let aspect0 = s0.tight_bw as f32 / s0.tight_bh.max(1) as f32;
                let fill0 = s0.fg_count as f32 / (s0.tight_bw * s0.tight_bh).max(1) as f32;
                let w1_h_px = ((w1.norm_rect[3] - w1.norm_rect[1]) * img_h).max(4.0);
                let gap_px = (w1.norm_rect[0] - w0.norm_rect[2]) * img_w;

                if (0.80..=1.38).contains(&aspect0) {
                    icon_score += 2;
                }
                if (s0.fg_contrast_median as f32) <= 0.84 * (s1.fg_contrast_median as f32) {
                    icon_score += 2;
                }
                if (s0.tight_bh as f32) >= 1.12 * (s1.tight_bh as f32) {
                    icon_score += 2;
                }
                if s0.non_diacritic_ccs >= 2 || s0.has_inner_enclosure {
                    icon_score += 2;
                }
                if gap_px >= 0.55 * w1_h_px {
                    icon_score += 1;
                }
                let w1_first = w1.text.chars().next().unwrap_or('a');
                let script_mismatch = ch.is_ascii_alphabetic() && w1.text.chars().any(is_cyrillic_char);
                let invalid_lead = w1_first.is_uppercase() && !ch.is_ascii_digit() && !is_valid_leading_one_letter_word(ch);
                if script_mismatch || invalid_lead {
                    icon_score += 1;
                }
                if s0.mean_transitions >= 2.0 || fill0 >= 0.45 {
                    icon_score += 1;
                }
                if in_gutter[li] {
                    icon_score += 2;
                }
                if icon_score >= 4 {
                    line.words.remove(0);
                }
            }
        }

        if line.words.is_empty() {
            keep_line[li] = false;
            continue;
        }

        // Refresh line text and norm_rect
        line.text = line.words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
        let mut min_x = 1.0_f32;
        let mut min_y = 1.0_f32;
        let mut max_x = 0.0_f32;
        let mut max_y = 0.0_f32;
        for w in &line.words {
            min_x = min_x.min(w.norm_rect[0]);
            min_y = min_y.min(w.norm_rect[1]);
            max_x = max_x.max(w.norm_rect[2]);
            max_y = max_y.max(w.norm_rect[3]);
        }
        line.norm_rect = [min_x, min_y, max_x.max(min_x), max_y.max(min_y)];
    }

    lines
        .into_iter()
        .enumerate()
        .filter_map(|(i, l)| keep_line[i].then_some(l))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw_box_with_char(img: &mut RgbaImage, bx: u32, by: u32, bw: u32, bh: u32, fg: [u8; 4], glyph_rows: &[u8; 7]) {
        let border = [70, 95, 115, 255];
        for x in bx..(bx + bw) {
            img.put_pixel(x, by, image::Rgba(border));
            img.put_pixel(x, by + bh - 1, image::Rgba(border));
        }
        for y in by..(by + bh) {
            img.put_pixel(bx, y, image::Rgba(border));
            img.put_pixel(bx + bw - 1, y, image::Rgba(border));
        }
        let gx0 = bx + (bw - 10) / 2;
        let gy0 = by + (bh - 14) / 2;
        for (ry, &bits) in glyph_rows.iter().enumerate() {
            for rx in 0..5u32 {
                if (bits >> (4 - rx)) & 1 == 1 {
                    for sy in 0..2 {
                        for sx in 0..2 {
                            img.put_pixel(gx0 + rx * 2 + sx, gy0 + ry as u32 * 2 + sy, image::Rgba(fg));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn keycap_digits_teal_are_kept_while_rust_icon_is_rejected() {
        let mut img = RgbaImage::from_pixel(240, 60, image::Rgba([15, 22, 38, 255]));
        let teal = [94, 234, 212, 255];
        let glyph_2: [u8; 7] = [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111];
        draw_box_with_char(&mut img, 20, 14, 28, 28, teal, &glyph_2);
        // Orange Rust-like icon at x=160..182, y=16..38
        for y in 18..36 {
            for x in 162..180 {
                img.put_pixel(x, y, image::Rgba([226, 98, 22, 255]));
            }
        }
        // Neutral white text neighbor
        for y in 20..34 {
            for x in 80..145 {
                if (x + y) % 2 == 0 {
                    img.put_pixel(x, y, image::Rgba([235, 240, 250, 255]));
                }
            }
        }
        let w2 = NormalizedWord {
            text: "2".to_string(),
            norm_rect: [27.0 / 240.0, 21.0 / 60.0, 41.0 / 240.0, 35.0 / 60.0],
            confidence: 0.85,
            cand_margin: 0.7,
            pass_mask: 0b100,
            pass_exact_agree: false,
        };
        let w_icon = NormalizedWord {
            text: "б".to_string(),
            norm_rect: [160.0 / 240.0, 16.0 / 60.0, 182.0 / 240.0, 38.0 / 60.0],
            confidence: 0.80,
            cand_margin: 0.4,
            pass_mask: 0b1,
            pass_exact_agree: false,
        };
        let neighbor = [80.0 / 240.0, 18.0 / 60.0, 145.0 / 240.0, 36.0 / 60.0];
        assert!(!is_likely_ui_icon(&img, &w2, &[(neighbor, None)]));
        assert!(is_likely_ui_icon(&img, &w_icon, &[(neighbor, None)]));
    }

    #[test]
    fn row_chrome_drops_dropdown_v_stepper_arrows_and_leading_icon_but_keeps_code() {
        let mut img = RgbaImage::from_pixel(320, 120, image::Rgba([15, 22, 38, 255]));
        // Leading muted square icon at x=10..26, y=10..26
        for y in 11..25 {
            for x in 11..25 {
                if x == 11 || x == 24 || y == 11 || y == 24 || x == 17 {
                    img.put_pixel(x, y, image::Rgba([140, 150, 165, 255]));
                }
            }
        }
        // Bright label at x=36..120, y=13..24
        for y in 14..24 {
            for x in 36..120 {
                if (x + y) % 2 == 0 {
                    img.put_pixel(x, y, image::Rgba([235, 240, 250, 255]));
                }
            }
        }
        let mk = |t: &str, r: [f32; 4]| NormalizedWord {
            text: t.to_string(),
            norm_rect: r,
            confidence: 0.95,
            cand_margin: 0.9,
            pass_mask: 0b11,
            pass_exact_agree: true,
        };
        let lines = vec![
            NormalizedLine {
                text: "T Шрифт".into(),
                norm_rect: [10.0 / 320.0, 10.0 / 120.0, 120.0 / 320.0, 26.0 / 120.0],
                words: vec![
                    mk("T", [10.0 / 320.0, 10.0 / 120.0, 26.0 / 320.0, 26.0 / 120.0]),
                    mk("Шрифт", [36.0 / 320.0, 13.0 / 120.0, 120.0 / 320.0, 24.0 / 120.0]),
                ],
                orientation: TextOrientation::Deg0,
            },
            NormalizedLine {
                text: "Українська v".into(),
                norm_rect: [10.0 / 320.0, 40.0 / 120.0, 140.0 / 320.0, 56.0 / 120.0],
                words: vec![
                    mk("Українська", [10.0 / 320.0, 40.0 / 120.0, 100.0 / 320.0, 56.0 / 120.0]),
                    mk("v", [128.0 / 320.0, 43.0 / 120.0, 138.0 / 320.0, 53.0 / 120.0]),
                ],
                orientation: TextOrientation::Deg0,
            },
            NormalizedLine {
                text: "< 90° >".into(),
                norm_rect: [10.0 / 320.0, 70.0 / 120.0, 110.0 / 320.0, 86.0 / 120.0],
                words: vec![
                    mk("<", [10.0 / 320.0, 70.0 / 120.0, 22.0 / 320.0, 86.0 / 120.0]),
                    mk("90°", [45.0 / 320.0, 70.0 / 120.0, 75.0 / 320.0, 86.0 / 120.0]),
                    mk(">", [98.0 / 320.0, 70.0 / 120.0, 110.0 / 320.0, 86.0 / 120.0]),
                ],
                orientation: TextOrientation::Deg0,
            },
            NormalizedLine {
                text: "a < b".into(),
                norm_rect: [10.0 / 320.0, 95.0 / 120.0, 70.0 / 320.0, 110.0 / 120.0],
                words: vec![
                    mk("a", [10.0 / 320.0, 95.0 / 120.0, 20.0 / 320.0, 110.0 / 120.0]),
                    mk("<", [30.0 / 320.0, 95.0 / 120.0, 40.0 / 320.0, 110.0 / 120.0]),
                    mk("b", [50.0 / 320.0, 95.0 / 120.0, 60.0 / 320.0, 110.0 / 120.0]),
                ],
                orientation: TextOrientation::Deg0,
            },
        ];
        let out = filter_row_ui_chrome(&img, lines);
        assert_eq!(out[0].text, "Шрифт");
        assert_eq!(out[1].text, "Українська");
        assert_eq!(out[2].text, "90°");
        assert_eq!(out[3].text, "a < b");
    }
}
