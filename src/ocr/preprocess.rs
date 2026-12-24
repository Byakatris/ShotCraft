#![cfg_attr(not(any(target_os = "macos", target_os = "windows", target_os = "linux")), allow(dead_code))]

use image::RgbaImage;

use super::{NormalizedLine, NormalizedWord, TextOrientation};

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
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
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

/// Separable 2x Catmull-Rom bicubic upscale on 8-bit grayscale (`[-1, 9, 9, -1] / 16` half-pixel taps).
fn upscale_2x_catmull_rom(src: &[u8], w: usize, h: usize) -> Vec<u8> {
    let nw = w * 2;
    let nh = h * 2;
    let mut horiz = vec![0u8; nw * h];
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        let out_row = &mut horiz[y * nw..(y + 1) * nw];
        for x in 0..w {
            out_row[x * 2] = row[x];
            let p0 = row[x.saturating_sub(1)] as i32;
            let p1 = row[x] as i32;
            let p2 = row[(x + 1).min(w - 1)] as i32;
            let p3 = row[(x + 2).min(w - 1)] as i32;
            out_row[x * 2 + 1] = ((-p0 + 9 * p1 + 9 * p2 - p3 + 8) >> 4).clamp(0, 255) as u8;
        }
    }
    let mut dst = vec![0u8; nw * nh];
    for y in 0..h {
        let r0 = y.saturating_sub(1) * nw;
        let r1 = y * nw;
        let r2 = (y + 1).min(h - 1) * nw;
        let r3 = (y + 2).min(h - 1) * nw;
        let out_even = (y * 2) * nw;
        let out_odd = (y * 2 + 1) * nw;
        for x in 0..nw {
            dst[out_even + x] = horiz[r1 + x];
            let p0 = horiz[r0 + x] as i32;
            let p1 = horiz[r1 + x] as i32;
            let p2 = horiz[r2 + x] as i32;
            let p3 = horiz[r3 + x] as i32;
            dst[out_odd + x] = ((-p0 + 9 * p1 + 9 * p2 - p3 + 8) >> 4).clamp(0, 255) as u8;
        }
    }
    dst
}

/// Fades straight horizontal/vertical 1-2px box borders (>= 22px long) on light-mode tiles
/// back to white so boxed/tabled glyphs (digits, letters, symbols) are recognized cleanly.
fn suppress_thin_straight_borders(buf: &mut [u8], w: usize, h: usize) {
    if w < 24 || h < 24 {
        return;
    }
    let mut h_spans: Vec<(usize, usize, usize)> = Vec::new();
    for y in 1..(h - 1) {
        let mut x = 0usize;
        while x < w {
            if buf[y * w + x] < 195 {
                let start = x;
                while x < w && buf[y * w + x] < 195 {
                    x += 1;
                }
                let run = x - start;
                if run >= 22 {
                    let mut thin = 0usize;
                    for px in start..x {
                        if buf[(y - 1) * w + px] >= 210 || buf[(y + 1) * w + px] >= 210 {
                            thin += 1;
                        }
                    }
                    if thin * 10 >= run * 8 {
                        h_spans.push((y, start, x));
                    }
                }
            } else {
                x += 1;
            }
        }
    }

    // Row-major vertical run tracking (L1-resident, zero 2.5 MB `clear` allocation)
    let mut col_run = vec![0u16; w];
    let mut col_thin = vec![0u16; w];
    let mut v_spans: Vec<(usize, usize, usize)> = Vec::new();
    for y in 0..h {
        let row = &buf[y * w..(y + 1) * w];
        for x in 1..(w - 1) {
            if row[x] < 195 {
                col_run[x] = col_run[x].saturating_add(1);
                if row[x - 1] >= 210 || row[x + 1] >= 210 {
                    col_thin[x] = col_thin[x].saturating_add(1);
                }
            } else {
                let run = col_run[x] as usize;
                if run >= 22 && (col_thin[x] as usize) * 10 >= run * 8 {
                    v_spans.push((x, y - run, y));
                }
                col_run[x] = 0;
                col_thin[x] = 0;
            }
        }
    }
    for x in 1..(w - 1) {
        let run = col_run[x] as usize;
        if run >= 22 && (col_thin[x] as usize) * 10 >= run * 8 {
            v_spans.push((x, h - run, h));
        }
    }

    for (y, x0, x1) in h_spans {
        buf[y * w + x0..y * w + x1].fill(255);
    }
    for (x, y0, y1) in v_spans {
        for y in y0..y1 {
            buf[y * w + x] = 255;
        }
    }
}

/// General-purpose border-dissolving, local-polarity-unified 2x Catmull-Rom 8-bit grayscale
/// preprocessor. Dissolves dark-UI pill/keycap/card outlines and light-mode box frames so
/// boxed/circled digits, letters, and symbols are recognized naturally by the main OCR engine.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub(super) fn prepare_grayscale_detail(img: &RgbaImage, mean_luma: u8) -> (u32, u32, Vec<u8>) {
    prepare_grayscale_detail_capped(img, mean_luma, u32::MAX)
}

pub(super) fn prepare_grayscale_detail_capped(
    img: &RgbaImage,
    mean_luma: u8,
    max_dim: u32,
) -> (u32, u32, Vec<u8>) {
    let w = img.width() as usize;
    let h = img.height() as usize;
    if w == 0 || h == 0 {
        return (0, 0, Vec::new());
    }
    let raw = img.as_raw();
    let mut lum = Vec::with_capacity(w * h);
    for px in raw.as_chunks::<4>().0 {
        // Use max(luma, max_rgb*0.72) on saturated dark-UI hues (e.g. teal/red badges) so
        // colored text/digits on dark backgrounds stay high-contrast against dark outlines.
        let rec601 = (px[0] as u32 * 299 + px[1] as u32 * 587 + px[2] as u32 * 114) / 1000;
        let max_c = px[0].max(px[1]).max(px[2]) as u32;
        let boosted = rec601.max((max_c * 72) / 100).min(255) as u8;
        lum.push(boosted);
    }

    const TILE: usize = 48;
    let tx_cnt = w.div_ceil(TILE);
    let ty_cnt = h.div_ceil(TILE);
    let mut tile_dark = vec![mean_luma < 128; tx_cnt * ty_cnt];
    let mut tile_lo = vec![0.0_f32; tx_cnt * ty_cnt];
    let mut tile_hi = vec![255.0_f32; tx_cnt * ty_cnt];
    let mut samples = Vec::with_capacity(144);

    for ty in 0..ty_cnt {
        for tx in 0..tx_cnt {
            samples.clear();
            let y0 = ty * TILE;
            let y1 = ((ty + 1) * TILE).min(h);
            let x0 = tx * TILE;
            let x1 = ((tx + 1) * TILE).min(w);
            let sy_step = ((y1 - y0) / 10).max(1);
            let sx_step = ((x1 - x0) / 10).max(1);
            let mut y = y0;
            while y < y1 {
                let mut x = x0;
                while x < x1 {
                    samples.push(lum[y * w + x]);
                    x += sx_step;
                }
                y += sy_step;
            }
            samples.sort_unstable();
            let idx = ty * tx_cnt + tx;
            let n = samples.len();
            if n == 0 {
                continue;
            }
            let bg = samples[n / 2];
            let p02 = samples[(n * 2) / 100];
            let p98 = samples[((n * 98) / 100).min(n - 1)];
            if bg < 120 {
                tile_dark[idx] = true;
                // Dissolve pill fills (~45) & 1px pill outlines (~81) while keeping text (~150..255) crisp
                let cutoff = (bg as f32 + 0.42 * (p98 as f32 - bg as f32))
                    .max(bg as f32 + 28.0)
                    .min(138.0);
                tile_lo[idx] = cutoff;
                tile_hi[idx] = (p98 as f32).max(cutoff + 40.0);
            } else {
                tile_dark[idx] = false;
                tile_lo[idx] = p02 as f32;
                tile_hi[idx] = (bg as f32 - 22.0).max(p02 as f32 + 36.0);
            }
        }
    }

    let mut has_light_tile = false;
    for y in 0..h {
        let ty = (y / TILE).min(ty_cnt - 1);
        let row_off = y * w;
        for x in 0..w {
            let tx = (x / TILE).min(tx_cnt - 1);
            let tidx = ty * tx_cnt + tx;
            let l = lum[row_off + x] as f32;
            let lo = tile_lo[tidx];
            let hi = tile_hi[tidx];
            let t = ((l - lo) / (hi - lo).max(1.0)).clamp(0.0, 1.0);
            if tile_dark[tidx] {
                lum[row_off + x] = ((1.0 - t) * 255.0).round() as u8;
            } else {
                has_light_tile = true;
                lum[row_off + x] = (t * 255.0).round() as u8;
            }
        }
    }
    if has_light_tile {
        suppress_thin_straight_borders(&mut lum, w, h);
    }

    let (uw, uh, mut up) = if w < 1800
        && h < 1400
        && (w as u32).saturating_mul(2) <= max_dim
        && (h as u32).saturating_mul(2) <= max_dim
    {
        let upscaled = upscale_2x_catmull_rom(&lum, w, h);
        drop(lum);
        (w * 2, h * 2, upscaled)
    } else {
        (w, h, lum)
    };

    // In-place 3x3 cross unsharp mask using a 2-row rolling copy (avoids a full uw*uh allocation).
    let mut prev_row = up[..uw].to_vec();
    let mut cur_row = vec![0u8; uw];
    for y in 0..uh {
        let row_off = y * uw;
        cur_row.copy_from_slice(&up[row_off..row_off + uw]);
        let next_off = (y + 1).min(uh - 1) * uw;
        for x in 0..uw {
            let xm = x.saturating_sub(1);
            let xp = (x + 1).min(uw - 1);
            let c = cur_row[x] as i32;
            let top = if y == 0 { cur_row[x] } else { prev_row[x] } as i32;
            let bot = if y + 1 >= uh { cur_row[x] } else { up[next_off + x] } as i32;
            let avg4 = (top + bot + cur_row[xm] as i32 + cur_row[xp] as i32) / 4;
            up[row_off + x] = (c + ((c - avg4) * 7 / 20)).clamp(0, 255) as u8;
        }
        std::mem::swap(&mut prev_row, &mut cur_row);
    }

    (uw as u32, uh as u32, up)
}

#[cfg_attr(any(target_os = "macos", target_os = "windows"), allow(dead_code))]
pub(super) fn prepare_grayscale_detail_l8(img: &RgbaImage) -> (u32, u32, Vec<u8>) {
    let mean = sampled_mean_luma(img);
    prepare_grayscale_detail_capped(img, mean, u32::MAX)
}

#[cfg_attr(target_os = "linux", allow(dead_code))]
pub(super) fn rect_overlap_ratio(a: [f32; 4], b: [f32; 4]) -> f32 {
    let ix0 = a[0].max(b[0]);
    let iy0 = a[1].max(b[1]);
    let ix1 = a[2].min(b[2]);
    let iy1 = a[3].min(b[3]);
    if ix1 <= ix0 || iy1 <= iy0 {
        return 0.0;
    }
    let inter = (ix1 - ix0) * (iy1 - iy0);
    let area_a = ((a[2] - a[0]) * (a[3] - a[1])).max(1e-7);
    let area_b = ((b[2] - b[0]) * (b[3] - b[1])).max(1e-7);
    inter / area_a.min(area_b)
}

/// Fuses Pass 2 (`extra`) into Pass 1 (`primary`) while recording cross-pass consensus
/// on overlapping words and blocking any region overlapping `blocked_rects`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) fn merge_with_consensus(
    primary: &mut Vec<NormalizedLine>,
    extra: Vec<NormalizedLine>,
    blocked_rects: &[[f32; 4]],
    is_useful_fallback: fn(&NormalizedWord) -> bool,
) {
    for p_line in primary.iter_mut() {
        for pw in &mut p_line.words {
            for e_line in &extra {
                for ew in &e_line.words {
                    if rect_overlap_ratio(pw.norm_rect, ew.norm_rect) >= 0.40 {
                        pw.pass_mask |= ew.pass_mask;
                        if pw.text.trim().to_lowercase() == ew.text.trim().to_lowercase() {
                            pw.pass_exact_agree = true;
                            pw.confidence = pw.confidence.max(ew.confidence);
                        }
                    }
                }
            }
        }
    }

    let existing_boxes: Vec<[f32; 4]> = primary
        .iter()
        .flat_map(|l| l.words.iter().map(|w| w.norm_rect))
        .collect();

    for extra_line in extra {
        let kept_words: Vec<NormalizedWord> = extra_line
            .words
            .into_iter()
            .filter(|w| {
                is_useful_fallback(w)
                    && !blocked_rects
                        .iter()
                        .any(|&br| rect_overlap_ratio(w.norm_rect, br) >= 0.25)
                    && !existing_boxes
                        .iter()
                        .any(|&eb| rect_overlap_ratio(w.norm_rect, eb) >= 0.25)
            })
            .collect();
        if kept_words.is_empty() {
            continue;
        }
        let text = kept_words
            .iter()
            .map(|w| w.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let mut min_x = 1.0_f32;
        let mut min_y = 1.0_f32;
        let mut max_x = 0.0_f32;
        let mut max_y = 0.0_f32;
        for w in &kept_words {
            min_x = min_x.min(w.norm_rect[0]);
            min_y = min_y.min(w.norm_rect[1]);
            max_x = max_x.max(w.norm_rect[2]);
            max_y = max_y.max(w.norm_rect[3]);
        }
        primary.push(NormalizedLine {
            text,
            norm_rect: [min_x, min_y, max_x.max(min_x), max_y.max(min_y)],
            words: kept_words,
            orientation: TextOrientation::Deg0,
        });
    }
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
