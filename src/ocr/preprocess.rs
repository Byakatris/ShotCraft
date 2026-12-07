#![cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]

use std::collections::VecDeque;

use image::RgbaImage;

use super::{NormalizedLine, NormalizedWord};

/// Computes strided mean luminance (`0..=255`) in < 0.2 ms.
pub(super) fn sampled_mean_luma(img: &RgbaImage) -> u8 {
    let w = img.width() as usize;
    let h = img.height() as usize;
    if w == 0 || h == 0 {
        return 128;
    }
    let raw = img.as_raw();
    let step_x = (w / 48).max(1);
    let step_y = (h / 48).max(1);
    let mut sum: u64 = 0;
    let mut count: u64 = 0;
    let mut y = 0;
    while y < h {
        let mut x = 0;
        while x < w {
            let idx = (y * w + x) * 4;
            let r = raw[idx] as u64;
            let g = raw[idx + 1] as u64;
            let b = raw[idx + 2] as u64;
            sum += (r * 299 + g * 587 + b * 114) / 1000;
            count += 1;
            x += step_x;
        }
        y += step_y;
    }
    sum.checked_div(count).map_or(128, |v| v.min(255) as u8)
}

/// Produces an RGB-inverted opaque RGBA image so light text on dark UIs becomes dark-on-light.
pub(super) fn invert_rgba(img: &RgbaImage) -> RgbaImage {
    let mut raw = img.as_raw().clone();
    for px in raw.as_chunks_mut::<4>().0 {
        px[0] = 255 - px[0];
        px[1] = 255 - px[1];
        px[2] = 255 - px[2];
        px[3] = 255;
    }
    RgbaImage::from_raw(img.width(), img.height(), raw).unwrap_or_else(|| img.clone())
}

/// Builds an 8-bit grayscale buffer for Pass 2:
/// - Inverts luminance when `mean_luma < 128` (dark UI -> dark text on light paper).
/// - Upscales 2x bilinear when `< 1600x1200`.
/// - Applies 3x3 4-neighbor unsharp mask (`amount = 0.5`).
/// - Applies an adaptive soft border-fading contrast LUT so 1px keycap borders fade while thin strokes stay sharp.
#[cfg_attr(target_os = "windows", allow(dead_code))]
pub(super) fn prepare_grayscale_detail(img: &RgbaImage, mean_luma: u8) -> (u32, u32, Vec<u8>) {
    let w = img.width() as usize;
    let h = img.height() as usize;
    let dark = mean_luma < 128;
    let raw = img.as_raw();

    let mut base = Vec::with_capacity(w * h);
    for px in raw.as_chunks::<4>().0 {
        let l = ((px[0] as u32 * 299 + px[1] as u32 * 587 + px[2] as u32 * 114) / 1000) as u8;
        base.push(if dark { 255 - l } else { l });
    }

    let (uw, uh, up) = if w < 1600 && h < 1200 {
        let nw = w * 2;
        let nh = h * 2;
        let mut dst = vec![0u8; nw * nh];
        for y in 0..nh {
            let fy = (y as f32 + 0.5) * 0.5 - 0.5;
            let y0 = (fy.floor() as isize).clamp(0, (h - 1) as isize) as usize;
            let y1 = (y0 + 1).min(h - 1);
            let wy = (fy - y0 as f32).clamp(0.0, 1.0);
            for x in 0..nw {
                let fx = (x as f32 + 0.5) * 0.5 - 0.5;
                let x0 = (fx.floor() as isize).clamp(0, (w - 1) as isize) as usize;
                let x1 = (x0 + 1).min(w - 1);
                let wx = (fx - x0 as f32).clamp(0.0, 1.0);

                let v00 = base[y0 * w + x0] as f32;
                let v10 = base[y0 * w + x1] as f32;
                let v01 = base[y1 * w + x0] as f32;
                let v11 = base[y1 * w + x1] as f32;
                let top = v00 + (v10 - v00) * wx;
                let bot = v01 + (v11 - v01) * wx;
                dst[y * nw + x] = (top + (bot - top) * wy).round().clamp(0.0, 255.0) as u8;
            }
        }
        (nw, nh, dst)
    } else {
        (w, h, base)
    };

    // Precompute adaptive contrast LUT.
    let mut lut = [0u8; 256];
    let (contrast, brightness) = if dark {
        let bg_cutoff = (mean_luma as f32 + 8.0).clamp(45.0, 85.0);
        let x_white = (255.0 - bg_cutoff) / 255.0;
        let x_black = 38.0 / 255.0;
        let c = 1.0 / (x_white - x_black).max(0.1);
        let b = (0.5 - x_black) * c - 0.5;
        (c, b)
    } else {
        (1.35, 0.0)
    };
    for (i, slot) in lut.iter_mut().enumerate() {
        let x = i as f32 / 255.0;
        let y = ((x - 0.5) * contrast + 0.5 + brightness).clamp(0.0, 1.0);
        *slot = (y * 255.0).round() as u8;
    }

    let mut out = vec![0u8; uw * uh];
    for y in 0..uh {
        let ym = y.saturating_sub(1);
        let yp = (y + 1).min(uh - 1);
        for x in 0..uw {
            let xm = x.saturating_sub(1);
            let xp = (x + 1).min(uw - 1);
            let c = up[y * uw + x] as i32;
            let avg4 = (up[ym * uw + x] as i32
                + up[yp * uw + x] as i32
                + up[y * uw + xm] as i32
                + up[y * uw + xp] as i32)
                / 4;
            let sharp = (c + ((c - avg4) / 2)).clamp(0, 255) as usize;
            out[y * uw + x] = lut[sharp];
        }
    }

    (uw as u32, uh as u32, out)
}

pub(super) struct StripSlot {
    pub(super) x0_norm: f32,
    pub(super) x1_norm: f32,
    pub(super) src_norm: [f32; 4],
}

pub(super) struct KeycapStrip {
    pub(super) image: RgbaImage,
    pub(super) prefix_end_norm_x: f32,
    pub(super) slots: Vec<StripSlot>,
}

struct RoiCandidate {
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
}

const FONT_5X7_ZERO: [u8; 7] = [
    0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
];
const FONT_5X7_COLON: [u8; 7] = [
    0b00000, 0b01100, 0b01100, 0b00000, 0b01100, 0b01100, 0b00000,
];

fn draw_5x7_glyph(
    dst: &mut [u8],
    dst_w: usize,
    ox: usize,
    oy: usize,
    scale: usize,
    rows: &[u8; 7],
) {
    for (ry, &bits) in rows.iter().enumerate() {
        for rx in 0..5usize {
            if (bits >> (4 - rx)) & 1 == 1 {
                for sy in 0..scale {
                    let py = oy + ry * scale + sy;
                    for sx in 0..scale {
                        let px = ox + rx * scale + sx;
                        let idx = (py * dst_w + px) * 4;
                        dst[idx] = 0;
                        dst[idx + 1] = 0;
                        dst[idx + 2] = 0;
                        dst[idx + 3] = 255;
                    }
                }
            }
        }
    }
}

fn median_sorted(vals: &mut [u8]) -> u8 {
    if vals.is_empty() {
        return 128;
    }
    vals.sort_unstable();
    vals[vals.len() / 2]
}

fn count_box_enclosure_edges(
    lum: &[u8],
    w: usize,
    h: usize,
    bounds: [usize; 4],
    max_reach: usize,
) -> usize {
    let [x0, y0, x1, y1] = bounds;
    let cx = (x0 + x1) / 2;
    let cy = (y0 + y1) / 2;
    let pad = (x1 - x0).max(y1 - y0).max(4);
    let reach = max_reach.max(pad);

    let bg = lum[y0.saturating_sub(1) * w + cx] as i32;
    let scan = |dx: isize, dy: isize, start_x: usize, start_y: usize, steps: usize| -> bool {
        let mut x = start_x as isize;
        let mut y = start_y as isize;
        for _ in 0..steps {
            x += dx;
            y += dy;
            if x < 0 || y < 0 || x >= w as isize || y >= h as isize {
                break;
            }
            let v = lum[y as usize * w + x as usize] as i32;
            if (v - bg).abs() >= 18 {
                return true;
            }
        }
        false
    };

    let mut edges = 0;
    if scan(-1, 0, x0, cy, reach) {
        edges += 1;
    }
    if scan(1, 0, x1, cy, reach) {
        edges += 1;
    }
    if scan(0, -1, cx, y0, reach) {
        edges += 1;
    }
    if scan(0, 1, cx, y1, reach) {
        edges += 1;
    }
    edges
}

/// Finds uncovered narrow/boxed single-character ROIs (such as `[1]`, `[2]`, `[3]`, `[4]` keycaps)
/// using a 2D integral image + 8-connected components, then packs contrast-normalized crops into one
/// horizontal `"0:"`-prefixed strip for fast single-call recognition.
pub(super) fn build_uncovered_keycap_strip(
    img: &RgbaImage,
    existing_norm_boxes: &[[f32; 4]],
) -> Option<KeycapStrip> {
    let w = img.width() as usize;
    let h = img.height() as usize;
    if w < 16 || h < 16 {
        return None;
    }

    // Estimate median word height in pixels from existing detections.
    let mut heights: Vec<usize> = existing_norm_boxes
        .iter()
        .map(|b| ((b[3] - b[1]).max(0.0) * h as f32).round() as usize)
        .filter(|&bh| bh >= 5 && bh <= h / 4)
        .collect();
    let med_h = if heights.is_empty() {
        (h / 55).clamp(10, 28)
    } else {
        heights.sort_unstable();
        heights[heights.len() / 2].clamp(8, 36)
    };

    // Build pixel coverage mask for already-recognized words (expanded by 3 px).
    let mut covered = vec![false; w * h];
    let mut word_rows: Vec<(f32, f32)> = Vec::with_capacity(existing_norm_boxes.len());
    for b in existing_norm_boxes {
        let px0 = ((b[0] * w as f32).floor() as isize - 3).clamp(0, w as isize) as usize;
        let py0 = ((b[1] * h as f32).floor() as isize - 3).clamp(0, h as isize) as usize;
        let px1 = ((b[2] * w as f32).ceil() as isize + 3).clamp(0, w as isize) as usize;
        let py1 = ((b[3] * h as f32).ceil() as isize + 3).clamp(0, h as isize) as usize;
        for row in py0..py1 {
            covered[row * w + px0..row * w + px1].fill(true);
        }
        let cy = ((b[1] + b[3]) * 0.5) * h as f32;
        let wh = (b[3] - b[1]).max(0.0) * h as f32;
        word_rows.push((cy, wh));
    }

    let raw = img.as_raw();
    let mut lum = Vec::with_capacity(w * h);
    for px in raw.as_chunks::<4>().0 {
        lum.push(((px[0] as u32 * 299 + px[1] as u32 * 587 + px[2] as u32 * 114) / 1000) as u8);
    }

    // 2D integral image of luminance with stride (w + 1).
    let iw = w + 1;
    let mut integral = vec![0u64; iw * (h + 1)];
    for y in 0..h {
        let mut row_sum: u64 = 0;
        for x in 0..w {
            row_sum += lum[y * w + x] as u64;
            integral[(y + 1) * iw + (x + 1)] = integral[y * iw + (x + 1)] + row_sum;
        }
    }

    let k = ((med_h as f32 * 1.2).round() as usize).max(9) | 1;
    let r = k / 2;
    let mut active = vec![false; w * h];
    for y in 0..h {
        let y0 = y.saturating_sub(r);
        let y1 = (y + r + 1).min(h);
        for x in 0..w {
            let idx = y * w + x;
            if covered[idx] {
                continue;
            }
            let x0 = x.saturating_sub(r);
            let x1 = (x + r + 1).min(w);
            let area = ((x1 - x0) * (y1 - y0)) as u64;
            let sum = integral[y1 * iw + x1] + integral[y0 * iw + x0]
                - integral[y0 * iw + x1]
                - integral[y1 * iw + x0];
            let mean = (sum / area.max(1)) as i32;
            if (lum[idx] as i32 - mean).abs() > 32 {
                active[idx] = true;
            }
        }
    }

    // 8-connected BFS to locate uncovered small glyph components.
    let mut visited = vec![false; w * h];
    let mut queue = VecDeque::new();
    let mut candidates: Vec<RoiCandidate> = Vec::new();
    let min_bh = ((med_h as f32 * 0.45).round() as usize).max(5);
    let max_bh = ((med_h as f32 * 1.65).round() as usize).max(min_bh + 2);
    let max_bw = ((med_h as f32 * 1.85).round() as usize).max(8);

    for sy in 0..h {
        for sx in 0..w {
            let sidx = sy * w + sx;
            if !active[sidx] || visited[sidx] {
                continue;
            }
            visited[sidx] = true;
            queue.push_back((sx, sy));
            let mut min_x = sx;
            let mut max_x = sx;
            let mut min_y = sy;
            let mut max_y = sy;
            let mut area = 0usize;

            while let Some((cx, cy)) = queue.pop_front() {
                area += 1;
                min_x = min_x.min(cx);
                max_x = max_x.max(cx);
                min_y = min_y.min(cy);
                max_y = max_y.max(cy);

                let ny0 = cy.saturating_sub(1);
                let ny1 = (cy + 1).min(h - 1);
                let nx0 = cx.saturating_sub(1);
                let nx1 = (cx + 1).min(w - 1);
                for ny in ny0..=ny1 {
                    for nx in nx0..=nx1 {
                        let nidx = ny * w + nx;
                        if active[nidx] && !visited[nidx] {
                            visited[nidx] = true;
                            queue.push_back((nx, ny));
                        }
                    }
                }
            }

            let bw = max_x - min_x + 1;
            let bh = max_y - min_y + 1;
            if area < 5 || bh < min_bh || bh > max_bh || bw > max_bw || bw < 2 {
                continue;
            }
            // Reject solid circular dots / radio bullets (keep hollow/bordered keycap pills).
            let fill = area as f32 / (bw * bh) as f32;
            if fill >= 0.85 && (bw as f32) >= 0.65 * (bh as f32) {
                continue;
            }

            // Require a relatively uniform 2px interior ring around the glyph (rejects UI icons/sliders).
            let rx0 = min_x.saturating_sub(2);
            let ry0 = min_y.saturating_sub(2);
            let rx1 = (max_x + 2).min(w - 1);
            let ry1 = (max_y + 2).min(h - 1);
            let mut ring_sum = 0.0_f32;
            let mut ring_sq = 0.0_f32;
            let mut ring_n = 0.0_f32;
            for py in ry0..=ry1 {
                for px in rx0..=rx1 {
                    if px >= min_x && px <= max_x && py >= min_y && py <= max_y {
                        continue;
                    }
                    let v = lum[py * w + px] as f32;
                    ring_sum += v;
                    ring_sq += v * v;
                    ring_n += 1.0;
                }
            }
            if ring_n < 4.0 {
                continue;
            }
            let ring_mean = ring_sum / ring_n;
            let ring_var = (ring_sq / ring_n - ring_mean * ring_mean).max(0.0);
            if ring_var.sqrt() >= 34.0 {
                continue;
            }

            let cy = (min_y + max_y) as f32 * 0.5;
            let same_row = word_rows
                .iter()
                .any(|&(wy, wh)| (cy - wy).abs() <= (0.7 * wh).max(6.0));
            let edges = count_box_enclosure_edges(
                &lum,
                w,
                h,
                [min_x, min_y, max_x, max_y],
                med_h.max(10),
            );
            let is_keycap = (same_row && edges >= 3) || (edges == 4 && bh <= med_h);
            if !is_keycap {
                continue;
            }

            if bw >= med_h && bh >= med_h && bw > 10 && bh > 10 {
                // Component is the full pill box rather than the inner glyph: trim rim to isolate the glyph.
                let trim = (bh / 5).clamp(2, 4);
                candidates.push(RoiCandidate {
                    x0: min_x + trim,
                    y0: min_y + trim,
                    x1: (max_x + 1).saturating_sub(trim).max(min_x + trim + 1),
                    y1: (max_y + 1).saturating_sub(trim).max(min_y + trim + 1),
                });
            } else {
                let pad = (bh / 5).max(2);
                candidates.push(RoiCandidate {
                    x0: min_x.saturating_sub(pad),
                    y0: min_y.saturating_sub(pad),
                    x1: (max_x + 1 + pad).min(w),
                    y1: (max_y + 1 + pad).min(h),
                });
            }
            if candidates.len() >= 24 {
                break;
            }
        }
        if candidates.len() >= 24 {
            break;
        }
    }

    if candidates.is_empty() {
        return None;
    }

    // Sort candidates top-to-bottom, left-to-right.
    candidates.sort_by_key(|c| (c.y0 / med_h.max(1), c.x0));

    const TARGET_H: usize = 36;
    const PAD_Y: usize = 16;
    const GAP: usize = 56;
    let strip_h = TARGET_H + PAD_Y * 2;

    // Prefix: "0:" rendered at 5x7 * 5 (25x35) inside left margin.
    let glyph_scale = 5usize;
    let prefix_w = 16 + 5 * glyph_scale + 8 + 5 * glyph_scale + 64;

    let mut scaled_crops: Vec<(usize, Vec<u8>, StripSlot)> = Vec::with_capacity(candidates.len());
    let mut total_w = prefix_w;

    for cand in &candidates {
        let cw = cand.x1 - cand.x0;
        let ch = cand.y1 - cand.y0;
        if cw == 0 || ch == 0 {
            continue;
        }
        // Pick the channel (Lum, R, G, B) with strongest inner-vs-border contrast.
        let mut best_ch = 0usize;
        let mut best_span = -1.0_f32;
        let mut best_bg = 0.0_f32;
        let mut best_fg = 255.0_f32;

        for ch_idx in 0..4usize {
            let sample = |px: usize, py: usize| -> u8 {
                let idx = (py * w + px) * 4;
                match ch_idx {
                    0 => lum[py * w + px],
                    1 => raw[idx],
                    2 => raw[idx + 1],
                    _ => raw[idx + 2],
                }
            };
            let mut border = Vec::with_capacity((cw + ch) * 2);
            for px in cand.x0..cand.x1 {
                border.push(sample(px, cand.y0));
                border.push(sample(px, cand.y1 - 1));
            }
            for py in cand.y0..cand.y1 {
                border.push(sample(cand.x0, py));
                border.push(sample(cand.x1 - 1, py));
            }
            let bg = median_sorted(&mut border) as f32;

            let mut max_diff = 0.0_f32;
            let mut fg = bg;
            for py in cand.y0..cand.y1 {
                for px in cand.x0..cand.x1 {
                    let v = sample(px, py) as f32;
                    let d = (v - bg).abs();
                    if d > max_diff {
                        max_diff = d;
                        fg = v;
                    }
                }
            }
            if max_diff > best_span {
                best_span = max_diff;
                best_ch = ch_idx;
                best_bg = bg;
                best_fg = fg;
            }
        }

        if best_span < 18.0 {
            continue;
        }

        let target_w = ((cw as f32 * (TARGET_H as f32 / ch as f32)).round() as usize).max(12);
        let mut norm_patch = vec![255u8; target_w * TARGET_H];
        let denom = best_fg - best_bg;

        for dy in 0..TARGET_H {
            let fy = (dy as f32 + 0.5) * (ch as f32 / TARGET_H as f32) - 0.5;
            let sy0 = (fy.floor() as isize).clamp(0, (ch - 1) as isize) as usize;
            let sy1 = (sy0 + 1).min(ch - 1);
            let wy = (fy - sy0 as f32).clamp(0.0, 1.0);
            for dx in 0..target_w {
                let fx = (dx as f32 + 0.5) * (cw as f32 / target_w as f32) - 0.5;
                let sx0 = (fx.floor() as isize).clamp(0, (cw - 1) as isize) as usize;
                let sx1 = (sx0 + 1).min(cw - 1);
                let wx = (fx - sx0 as f32).clamp(0.0, 1.0);

                let get = |ox: usize, oy: usize| -> f32 {
                    let py = cand.y0 + oy;
                    let px = cand.x0 + ox;
                    let idx = (py * w + px) * 4;
                    match best_ch {
                        0 => lum[py * w + px] as f32,
                        1 => raw[idx] as f32,
                        2 => raw[idx + 1] as f32,
                        _ => raw[idx + 2] as f32,
                    }
                };
                let v00 = get(sx0, sy0);
                let v10 = get(sx1, sy0);
                let v01 = get(sx0, sy1);
                let v11 = get(sx1, sy1);
                let top = v00 + (v10 - v00) * wx;
                let bot = v01 + (v11 - v01) * wx;
                let v = top + (bot - top) * wy;

                // Map bg -> 255 (pure white), fg -> 0 (pure black) regardless of original polarity.
                let t = ((v - best_bg) / denom).clamp(0.0, 1.0);
                norm_patch[dy * target_w + dx] = ((1.0 - t) * 255.0).round() as u8;
            }
        }

        let slot = StripSlot {
            x0_norm: total_w as f32,
            x1_norm: (total_w + target_w) as f32,
            src_norm: [
                cand.x0 as f32 / w as f32,
                cand.y0 as f32 / h as f32,
                cand.x1 as f32 / w as f32,
                cand.y1 as f32 / h as f32,
            ],
        };
        total_w += target_w + GAP;
        scaled_crops.push((target_w, norm_patch, slot));
    }

    if scaled_crops.is_empty() {
        return None;
    }

    let mut strip_raw = vec![255u8; total_w * strip_h * 4];
    draw_5x7_glyph(&mut strip_raw, total_w, 16, PAD_Y, glyph_scale, &FONT_5X7_ZERO);
    draw_5x7_glyph(
        &mut strip_raw,
        total_w,
        16 + 5 * glyph_scale + 8,
        PAD_Y,
        glyph_scale,
        &FONT_5X7_COLON,
    );

    let inv_w = 1.0 / total_w as f32;
    let mut slots = Vec::with_capacity(scaled_crops.len());
    for (patch_w, patch, mut slot) in scaled_crops {
        let start_x = slot.x0_norm as usize;
        for py in 0..TARGET_H {
            for px in 0..patch_w {
                let v = patch[py * patch_w + px];
                let idx = ((PAD_Y + py) * total_w + start_x + px) * 4;
                strip_raw[idx] = v;
                strip_raw[idx + 1] = v;
                strip_raw[idx + 2] = v;
                strip_raw[idx + 3] = 255;
            }
        }
        slot.x0_norm *= inv_w;
        slot.x1_norm *= inv_w;
        slots.push(slot);
    }

    let image = RgbaImage::from_raw(total_w as u32, strip_h as u32, strip_raw)?;
    Some(KeycapStrip {
        image,
        prefix_end_norm_x: (prefix_w as f32 - GAP as f32 * 0.4) * inv_w,
        slots,
    })
}

/// Maps strip OCR words back to source image `NormalizedLine`s using slot X intervals.
pub(super) fn map_strip_words_to_lines(
    strip: &KeycapStrip,
    words: &[NormalizedWord],
) -> Vec<NormalizedLine> {
    let mut out = Vec::new();
    let mut used_slots = vec![false; strip.slots.len()];

    for word in words {
        let mid_x = (word.norm_rect[0] + word.norm_rect[2]) * 0.5;
        if mid_x <= strip.prefix_end_norm_x {
            continue;
        }
        // Match word center against slot intervals (with small horizontal tolerance).
        let slot_idx = strip.slots.iter().enumerate().find_map(|(i, s)| {
            if used_slots[i] {
                return None;
            }
            let pad = 0.015;
            if mid_x >= s.x0_norm - pad && mid_x <= s.x1_norm + pad {
                Some(i)
            } else {
                None
            }
        });
        let Some(idx) = slot_idx else {
            continue;
        };
        let cleaned = word.text.trim();
        if cleaned.is_empty()
            || !cleaned
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '@' | '#' | '$' | '%' | '&' | '+' | '=' | '?' | '!' | '€' | '£' | '¥' | '₴'))
        {
            continue;
        }
        used_slots[idx] = true;
        let src = strip.slots[idx].src_norm;
        out.push(NormalizedLine {
            text: cleaned.to_string(),
            norm_rect: src,
            words: vec![NormalizedWord {
                text: cleaned.to_string(),
                norm_rect: src,
            }],
        });
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_background_detection_and_inversion() {
        let dark = RgbaImage::from_pixel(64, 64, image::Rgba([20, 24, 34, 255]));
        let mean = sampled_mean_luma(&dark);
        assert!(mean < 40);
        let inv = invert_rgba(&dark);
        assert!(sampled_mean_luma(&inv) > 215);
    }

    #[test]
    fn grayscale_detail_upscales_small_images() {
        let img = RgbaImage::from_pixel(100, 80, image::Rgba([30, 30, 30, 255]));
        let (w, h, buf) = prepare_grayscale_detail(&img, 30);
        assert_eq!((w, h), (200, 160));
        assert_eq!(buf.len(), 200 * 160);
    }
}
