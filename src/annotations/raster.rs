use ab_glyph::{Font, PxScale, ScaleFont};
use egui::{Pos2, Rect};
use image::{Rgba, RgbaImage};

use crate::settings::TextFont;

use super::{
    callout_anchor, compute_arrow_geometry, compute_ruler_label_layout, contrasting_fg,
    dash_params, egui_px_scale, ellipse_points, font_for, rect_corner_radius, ruler_blur_radius,
    sample_dashed_polyline, smooth_chaikin, text_blur_rect, text_box_and_content_rects, to_rgba,
    Annotation, TextPlacement, MARKER_ALPHA, MARKER_WIDTH_MULT, RULER_CROSS_HALF, RULER_LINE_WIDTH,
    RULER_PILL_RADIUS, TEXT_BG_RADIUS,
};

/// Crop the captured screenshot to `selection` and rasterize all annotations in exact Z-order.
pub fn render_export(
    source: &RgbaImage,
    selection: Rect,
    scale_factor: f32,
    annotations: &[Annotation],
) -> RgbaImage {
    if source.width() == 0 || source.height() == 0 {
        return RgbaImage::new(1, 1);
    }
    let img_w = source.width() as i32;
    let img_h = source.height() as i32;

    let (x0, x1) = if img_w <= 1 {
        (0, 1)
    } else {
        let s = ((selection.min.x * scale_factor).round() as i32).clamp(0, img_w - 1);
        let e = ((selection.max.x * scale_factor).round() as i32).clamp(s + 1, img_w);
        (s, e)
    };
    let (y0, y1) = if img_h <= 1 {
        (0, 1)
    } else {
        let s = ((selection.min.y * scale_factor).round() as i32).clamp(0, img_h - 1);
        let e = ((selection.max.y * scale_factor).round() as i32).clamp(s + 1, img_h);
        (s, e)
    };

    let out_w = (x1 - x0) as u32;
    let out_h = (y1 - y0) as u32;

    let mut out = image::imageops::crop_imm(source, x0 as u32, y0 as u32, out_w, out_h).to_image();

    let to_px = |p: Pos2| -> (f32, f32) {
        (
            p.x * scale_factor - x0 as f32,
            p.y * scale_factor - y0 as f32,
        )
    };

    for ann in annotations {
        if !ann.bounding_rect().expand(24.0).intersects(selection) {
            continue;
        }
        match ann {
            Annotation::Blur {
                rect,
                radius,
                pixelate,
            } => {
                let (bx0, by0) = to_px(rect.min);
                let (bx1, by1) = to_px(rect.max);
                apply_blur_effect(
                    &mut out,
                    bx0 as i32,
                    by0 as i32,
                    bx1 as i32,
                    by1 as i32,
                    *radius,
                    scale_factor,
                    *pixelate,
                );
            }
            Annotation::Marker {
                points,
                color,
                thickness,
                dashed,
            } => {
                let r = (thickness * MARKER_WIDTH_MULT * scale_factor * 0.5).max(3.0);
                let smoothed = smooth_chaikin(points);
                if *dashed {
                    let (dash_len, gap_len) = dash_params(*thickness * MARKER_WIDTH_MULT, true);
                    let dashes = sample_dashed_polyline(&smoothed, dash_len, gap_len);
                    raster_polylines_masked(
                        &mut out,
                        &dashes,
                        &to_px,
                        r,
                        to_rgba(*color, MARKER_ALPHA),
                        true,
                    );
                } else {
                    raster_polylines_masked(
                        &mut out,
                        &[smoothed],
                        &to_px,
                        r,
                        to_rgba(*color, MARKER_ALPHA),
                        false,
                    );
                }
            }
            Annotation::Pen {
                points,
                color,
                thickness,
                dashed,
            } => {
                let r = (thickness * scale_factor * 0.5).max(0.5);
                let rgba = to_rgba(*color, 255);
                let smoothed = smooth_chaikin(points);
                let polylines = if *dashed {
                    let (dash_len, gap_len) = dash_params(*thickness, false);
                    sample_dashed_polyline(&smoothed, dash_len, gap_len)
                } else {
                    vec![smoothed]
                };
                raster_opaque_polylines(&mut out, &polylines, &to_px, r, rgba);
            }
            Annotation::Line {
                start,
                end,
                color,
                thickness,
                dashed,
            } => {
                let r = (thickness * scale_factor * 0.5).max(0.5);
                let rgba = to_rgba(*color, 255);
                let polylines = if *dashed {
                    let (dash_len, gap_len) = dash_params(*thickness, false);
                    sample_dashed_polyline(&[*start, *end], dash_len, gap_len)
                } else {
                    vec![vec![*start, *end]]
                };
                raster_opaque_polylines(&mut out, &polylines, &to_px, r, rgba);
            }
            Annotation::Arrow {
                start,
                end,
                color,
                thickness,
                dashed,
            } => {
                raster_arrow(
                    &mut out,
                    *start,
                    *end,
                    &to_px,
                    thickness * scale_factor,
                    to_rgba(*color, 255),
                    *dashed,
                    *thickness,
                    scale_factor,
                );
            }
            Annotation::Text {
                pos,
                text,
                color,
                size,
                arrow_to,
                thickness,
                placement,
                font,
                box_size,
            } => {
                let layout =
                    text_box_and_content_rects(*pos, text, *size, *placement, *font, *box_size);
                let text_only_r = layout.content_rect;
                let bg = text_blur_rect(text_only_r, *size);
                let (bx0, by0) = to_px(bg.min);
                let (bx1, by1) = to_px(bg.max);
                smooth_blur_rounded_region(
                    &mut out,
                    bx0.floor() as i32,
                    by0.floor() as i32,
                    bx1.ceil() as i32,
                    by1.ceil() as i32,
                    (super::text_blur_radius_for_thickness(*thickness) * scale_factor).round() as i32,
                    TEXT_BG_RADIUS * scale_factor,
                );

                if let Some(target) = arrow_to {
                    let start = callout_anchor(text_only_r, *target);
                    raster_arrow(
                        &mut out,
                        start,
                        *target,
                        &to_px,
                        (*thickness * 0.85).max(2.0) * scale_factor,
                        to_rgba(*color, 255),
                        false,
                        (*thickness * 0.85).max(2.0),
                        scale_factor,
                    );
                }
                for pl in &layout.lines {
                    let (tx, ty) = to_px(pl.origin);
                    raster_text(
                        &mut out,
                        tx,
                        ty,
                        &pl.text,
                        size * scale_factor,
                        to_rgba(*color, 255),
                        *font,
                    );
                }
            }
            Annotation::TextReplace {
                cover_rects,
                pos,
                box_size,
                text,
                color,
                bg_color,
                size,
                font,
            } => {
                let layout = text_box_and_content_rects(
                    *pos,
                    text,
                    *size,
                    TextPlacement::LeftTop,
                    *font,
                    Some(*box_size),
                );
                let bg_rgba = to_rgba(*bg_color, 255);
                for cr in cover_rects {
                    let exp = cr.expand2(egui::Vec2::new(2.5, 1.5));
                    let (bx0, by0) = to_px(exp.min);
                    let (bx1, by1) = to_px(exp.max);
                    raster_filled_rounded_rect(
                        &mut out,
                        bx0,
                        by0,
                        bx1,
                        by1,
                        3.0 * scale_factor,
                        bg_rgba,
                    );
                }
                let bg = layout.content_rect.expand2(egui::Vec2::new(3.0, 2.0));
                let (bx0, by0) = to_px(bg.min);
                let (bx1, by1) = to_px(bg.max);
                raster_filled_rounded_rect(
                    &mut out,
                    bx0,
                    by0,
                    bx1,
                    by1,
                    3.0 * scale_factor,
                    bg_rgba,
                );
                for pl in &layout.lines {
                    let (tx, ty) = to_px(pl.origin);
                    raster_text(
                        &mut out,
                        tx,
                        ty,
                        &pl.text,
                        size * scale_factor,
                        to_rgba(*color, 255),
                        *font,
                    );
                }
            }
            Annotation::Ellipse {
                rect,
                color,
                thickness,
                filled,
            } => {
                if *filled {
                    let (rx0, ry0) = to_px(rect.min);
                    let (rx1, ry1) = to_px(rect.max);
                    raster_filled_ellipse(&mut out, rx0, ry0, rx1, ry1, to_rgba(*color, 255));
                } else {
                    let mut pts = ellipse_points(*rect, 96);
                    if let Some(&first) = pts.first() {
                        pts.push(first);
                    }
                    let r = (thickness * scale_factor * 0.5).max(0.5);
                    raster_opaque_polylines(&mut out, &[pts], &to_px, r, to_rgba(*color, 255));
                }
            }
            Annotation::Rect {
                rect,
                color,
                thickness,
                filled,
            } => {
                let (rx0, ry0) = to_px(rect.min);
                let (rx1, ry1) = to_px(rect.max);
                let corner_px =
                    rect_corner_radius(*thickness, rect.width(), rect.height()) * scale_factor;
                if *filled {
                    raster_filled_rounded_rect(
                        &mut out,
                        rx0,
                        ry0,
                        rx1,
                        ry1,
                        corner_px,
                        to_rgba(*color, 255),
                    );
                } else {
                    raster_rect(
                        &mut out,
                        rx0,
                        ry0,
                        rx1,
                        ry1,
                        thickness * scale_factor,
                        corner_px,
                        to_rgba(*color, 255),
                    );
                }
            }
            Annotation::Step {
                pos,
                number,
                color,
                radius,
            } => {
                let (cx, cy) = to_px(*pos);
                let rad = *radius * scale_factor;
                raster_disc(
                    &mut out,
                    cx,
                    cy,
                    rad + 0.75 * scale_factor,
                    Rgba([0, 0, 0, 255]),
                );
                raster_disc(&mut out, cx, cy, rad, to_rgba(*color, 255));
                let fg = to_rgba(contrasting_fg(*color), 255);
                let font_px = (*radius * 1.05).max(11.0) * scale_factor;
                raster_number(&mut out, cx, cy, *number, font_px, fg);
            }
            Annotation::Ruler {
                start,
                end,
                color,
                font_size,
                label,
                ..
            } => {
                let r = (RULER_LINE_WIDTH * scale_factor * 0.5).max(0.5);
                let rgba = to_rgba(*color, 255);
                let h = RULER_CROSS_HALF;
                let polylines = vec![
                    vec![*start, *end],
                    vec![Pos2::new(start.x - h, start.y), Pos2::new(start.x + h, start.y)],
                    vec![Pos2::new(start.x, start.y - h), Pos2::new(start.x, start.y + h)],
                    vec![Pos2::new(end.x - h, end.y), Pos2::new(end.x + h, end.y)],
                    vec![Pos2::new(end.x, end.y - h), Pos2::new(end.x, end.y + h)],
                ];
                raster_opaque_polylines(&mut out, &polylines, &to_px, r, rgba);
                if !label.is_empty() {
                    let (pill_global, tw, th) =
                        compute_ruler_label_layout(*start, *end, label, *font_size, selection);
                    let (bx0, by0) = to_px(pill_global.min);
                    let (bx1, by1) = to_px(pill_global.max);
                    smooth_blur_rounded_region(
                        &mut out,
                        bx0.floor() as i32,
                        by0.floor() as i32,
                        bx1.ceil() as i32,
                        by1.ceil() as i32,
                        (ruler_blur_radius(*font_size) * scale_factor).round() as i32,
                        RULER_PILL_RADIUS * scale_factor,
                    );
                    let text_origin = Pos2::new(
                        pill_global.center().x - tw * 0.5,
                        pill_global.center().y - th * 0.5,
                    );
                    let (tx, ty) = to_px(text_origin);
                    raster_text(
                        &mut out,
                        tx,
                        ty,
                        label,
                        *font_size * scale_factor,
                        rgba,
                        TextFont::Roboto,
                    );
                }
            }
        }
    }

    out
}

fn raster_opaque_polylines(
    img: &mut RgbaImage,
    polylines: &[Vec<Pos2>],
    to_px: &impl Fn(Pos2) -> (f32, f32),
    radius: f32,
    rgba: Rgba<u8>,
) {
    raster_polylines_masked(img, polylines, to_px, radius, rgba, false);
}

fn raster_text(
    img: &mut RgbaImage,
    x: f32,
    y: f32,
    text: &str,
    px_size: f32,
    color: Rgba<u8>,
    tf: TextFont,
) {
    let Some(font) = font_for(tf) else { return };
    let scale = egui_px_scale(font, px_size);
    let scaled = font.as_scaled(scale);
    let line_height = scaled.height() + scaled.line_gap();
    let ascent = scaled.ascent();

    let w = img.width() as i32;
    let h = img.height() as i32;

    for (line_idx, line) in text.lines().enumerate() {
        let mut cursor_x = x;
        let baseline_y = y + ascent + line_idx as f32 * line_height;
        let mut prev_id = None;
        for ch in line.chars() {
            let gid = font.glyph_id(ch);
            if let Some(prev) = prev_id {
                cursor_x += scaled.kern(prev, gid);
            }
            let glyph = gid.with_scale_and_position(scale, ab_glyph::point(cursor_x, baseline_y));
            if let Some(outlined) = font.outline_glyph(glyph) {
                let bounds = outlined.px_bounds();
                outlined.draw(|gx, gy, cov| {
                    let px = bounds.min.x as i32 + gx as i32;
                    let py = bounds.min.y as i32 + gy as i32;
                    if px >= 0 && px < w && py >= 0 && py < h && cov > 0.02 {
                        blend_pixel(img, px as u32, py as u32, color, cov);
                    }
                });
            }
            cursor_x += scaled.h_advance(gid);
            prev_id = Some(gid);
        }
    }
}

fn blend_pixel(img: &mut RgbaImage, x: u32, y: u32, src: Rgba<u8>, coverage: f32) {
    if src[3] == 255 && coverage >= 1.0 {
        *img.get_pixel_mut(x, y) = src;
        return;
    }
    let a = ((src[3] as f32 / 255.0) * coverage).clamp(0.0, 1.0);
    let inv = 1.0 - a;
    let dst = img.get_pixel_mut(x, y);
    dst[0] = (src[0] as f32 * a + dst[0] as f32 * inv).round() as u8;
    dst[1] = (src[1] as f32 * a + dst[1] as f32 * inv).round() as u8;
    dst[2] = (src[2] as f32 * a + dst[2] as f32 * inv).round() as u8;
    dst[3] = 255;
}

fn raster_polylines_masked(
    img: &mut RgbaImage,
    polylines: &[Vec<Pos2>],
    to_px: &impl Fn(Pos2) -> (f32, f32),
    radius: f32,
    color: Rgba<u8>,
    flat_caps: bool,
) {
    let px_lines: Vec<Vec<(f32, f32)>> = polylines
        .iter()
        .filter(|pts| !pts.is_empty())
        .map(|pts| pts.iter().map(|&p| to_px(p)).collect())
        .collect();
    raster_px_polylines_masked(img, &px_lines, radius, color, flat_caps);
}

/// Unified single-pass anti-aliased coverage-mask polyline rasterizer (`O(Segments * Length)`).
/// Guarantees uniform alpha without double-darkened seams and supports flat butt caps for dashed Marker.
fn raster_px_polylines_masked(
    img: &mut RgbaImage,
    px_polylines: &[Vec<(f32, f32)>],
    radius: f32,
    color: Rgba<u8>,
    flat_caps: bool,
) {
    if px_polylines.is_empty() || img.width() == 0 || img.height() == 0 {
        return;
    }
    let w = img.width() as i32;
    let h = img.height() as i32;
    let mut min_x = w;
    let mut max_x = -1;
    let mut min_y = h;
    let mut max_y = -1;

    let pad_f = radius + 2.0;
    let mut all_px: Vec<Vec<(f32, f32)>> = Vec::with_capacity(px_polylines.len());
    for pts in px_polylines {
        if pts.is_empty() {
            continue;
        }
        let mut clean: Vec<(f32, f32)> = Vec::with_capacity(pts.len());
        for &p in pts {
            if clean
                .last()
                .is_none_or(|&(lx, ly)| (p.0 - lx).hypot(p.1 - ly) >= 1e-3)
            {
                clean.push(p);
            }
        }
        for &(px, py) in &clean {
            min_x = min_x.min((px - pad_f).floor() as i32);
            max_x = max_x.max((px + pad_f).ceil() as i32);
            min_y = min_y.min((py - pad_f).floor() as i32);
            max_y = max_y.max((py + pad_f).ceil() as i32);
        }
        all_px.push(clean);
    }

    min_x = min_x.clamp(0, w - 1);
    max_x = max_x.clamp(0, w - 1);
    min_y = min_y.clamp(0, h - 1);
    max_y = max_y.clamp(0, h - 1);
    if max_x < min_x || max_y < min_y || all_px.is_empty() {
        return;
    }

    let mask_w = (max_x - min_x + 1) as usize;
    let mask_h = (max_y - min_y + 1) as usize;
    let mut mask = vec![0u8; mask_w * mask_h];
    let mut row_spans = vec![(mask_w, 0usize); mask_h];
    let outer = radius + 0.5;
    let outer2 = outer * outer;
    let inner = (outer - 1.0).max(0.0);
    let inner2 = inner * inner;
    let pad = (radius + 1.5).ceil() as i32;

    let stamp_seg = |mask: &mut [u8],
                     row_spans: &mut [(usize, usize)],
                     ax: f32,
                     ay: f32,
                     bx: f32,
                     by: f32,
                     cut_start: bool,
                     cut_end: bool| {
        let sx0 = ((ax.min(bx) as i32) - pad).clamp(min_x, max_x);
        let sx1 = ((ax.max(bx) as i32) + pad).clamp(min_x, max_x);
        let sy0 = ((ay.min(by) as i32) - pad).clamp(min_y, max_y);
        let sy1 = ((ay.max(by) as i32) + pad).clamp(min_y, max_y);
        let abx = bx - ax;
        let aby = by - ay;
        let len_sq = abx * abx + aby * aby;
        let inv_len_sq = if len_sq >= 1e-4 { 1.0 / len_sq } else { 0.0 };
        let slope_bound = (aby.abs() >= 1e-4).then(|| {
            let len = len_sq.sqrt();
            let inv_aby = 1.0 / aby;
            let half_x = (outer * len / aby.abs()) + 1.5;
            (inv_aby, half_x)
        });

        for y in sy0..=sy1 {
            let my = (y - min_y) as usize;
            let row_off = my * mask_w;
            let fy = y as f32 + 0.5;
            let (rx0, rx1) = if let Some((inv_aby, half_x)) = slope_bound {
                let x_line = ax + ((fy - ay) * inv_aby).clamp(0.0, 1.0) * abx;
                let lo = ((x_line - half_x).floor() as i32).clamp(sx0, sx1);
                let hi = ((x_line + half_x).ceil() as i32).clamp(sx0, sx1);
                (lo, hi)
            } else {
                (sx0, sx1)
            };
            let span = &mut row_spans[my];
            for x in rx0..=rx1 {
                let fx = x as f32 + 0.5;
                let t = if inv_len_sq == 0.0 {
                    0.0
                } else {
                    let raw_t = ((fx - ax) * abx + (fy - ay) * aby) * inv_len_sq;
                    if (cut_start && raw_t < 0.0) || (cut_end && raw_t > 1.0) {
                        continue;
                    }
                    raw_t.clamp(0.0, 1.0)
                };
                let dx = fx - (ax + abx * t);
                let dy = fy - (ay + aby * t);
                let d2 = dx * dx + dy * dy;
                if d2 <= outer2 {
                    let cov = if d2 <= inner2 {
                        255
                    } else {
                        ((outer - d2.sqrt()).clamp(0.0, 1.0) * 255.0).round() as u8
                    };
                    let mx = (x - min_x) as usize;
                    let idx = row_off + mx;
                    if cov > mask[idx] {
                        mask[idx] = cov;
                        if mx < span.0 {
                            span.0 = mx;
                        }
                        if mx + 1 > span.1 {
                            span.1 = mx + 1;
                        }
                    }
                }
            }
        }
    };

    for px_pts in &all_px {
        if px_pts.len() == 1 {
            stamp_seg(
                &mut mask,
                &mut row_spans,
                px_pts[0].0,
                px_pts[0].1,
                px_pts[0].0,
                px_pts[0].1,
                false,
                false,
            );
        } else {
            let last_seg = px_pts.len() - 2;
            for (seg_idx, seg) in px_pts.windows(2).enumerate() {
                stamp_seg(
                    &mut mask,
                    &mut row_spans,
                    seg[0].0,
                    seg[0].1,
                    seg[1].0,
                    seg[1].1,
                    flat_caps && seg_idx == 0,
                    flat_caps && seg_idx == last_seg,
                );
            }
        }
    }

    for (my, &(x_start, x_end)) in row_spans.iter().enumerate() {
        if x_start >= x_end {
            continue;
        }
        let row_off = my * mask_w;
        let iy = (min_y + my as i32) as u32;
        for mx in x_start..x_end {
            let cov = mask[row_off + mx];
            if cov > 0 {
                blend_pixel(img, (min_x + mx as i32) as u32, iy, color, f32::from(cov) / 255.0);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_blur_effect(
    img: &mut RgbaImage,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    radius: f32,
    scale_factor: f32,
    pixelate: bool,
) {
    if pixelate {
        let block = ((radius * 1.4).clamp(6.0, 28.0) * scale_factor).round() as i32;
        pixelate_region(img, x0, y0, x1, y1, block);
    } else {
        smooth_blur_region(
            img,
            x0,
            y0,
            x1,
            y1,
            (radius * scale_factor).round().clamp(3.0, 22.0) as i32,
        );
    }
}

/// Bake a real live blur or pixelate patch for `blur_rect` including the screen AND all earlier annotations.
pub fn bake_blur_patch(
    virtual_source: &RgbaImage,
    blur_rect: Rect,
    scale_factor: f32,
    blur_radius: f32,
    pixelate: bool,
    earlier: &[Annotation],
) -> egui::ColorImage {
    if !pixelate
        && virtual_source.width() > 0
        && virtual_source.height() > 0
        && !earlier
            .iter()
            .any(|a| a.bounding_rect().expand(24.0).intersects(blur_rect))
    {
        let img_w = virtual_source.width() as i32;
        let img_h = virtual_source.height() as i32;
        let (x0, x1) = if img_w <= 1 {
            (0, 1)
        } else {
            let s = ((blur_rect.min.x * scale_factor).round() as i32).clamp(0, img_w - 1);
            let e = ((blur_rect.max.x * scale_factor).round() as i32).clamp(s + 1, img_w);
            (s, e)
        };
        let (y0, y1) = if img_h <= 1 {
            (0, 1)
        } else {
            let s = ((blur_rect.min.y * scale_factor).round() as i32).clamp(0, img_h - 1);
            let e = ((blur_rect.max.y * scale_factor).round() as i32).clamp(s + 1, img_h);
            (s, e)
        };
        let rw = (x1 - x0) as usize;
        let rh = (y1 - y0) as usize;
        let stride = (img_w as usize) * 4;
        let raw = virtual_source.as_raw();
        let mut buf = vec![0u8; rw * rh * 3];
        for y in 0..rh {
            let src_row = (y0 as usize + y) * stride + (x0 as usize) * 4;
            let dst_row = y * rw * 3;
            for (spx, dpx) in raw[src_row..src_row + rw * 4]
                .as_chunks::<4>()
                .0
                .iter()
                .zip(buf[dst_row..dst_row + rw * 3].as_chunks_mut::<3>().0.iter_mut())
            {
                dpx[0] = spx[0];
                dpx[1] = spx[1];
                dpx[2] = spx[2];
            }
        }
        if rw >= 2 && rh >= 2 {
            let r = (blur_radius * scale_factor).round().clamp(3.0, 22.0) as usize;
            separable_box_blur_rgb_u8(&mut buf, rw, rh, r, 2);
        }
        return egui::ColorImage::from_rgb([rw, rh], &buf);
    }

    let mut img = render_export(virtual_source, blur_rect, scale_factor, earlier);
    let w = img.width() as i32;
    let h = img.height() as i32;
    apply_blur_effect(&mut img, 0, 0, w, h, blur_radius, scale_factor, pixelate);
    egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw())
}

/// Crop `source` only to `rect` and apply strong frosted-glass blur on demand (zero full-screen blur cost).
#[cfg(test)]
pub fn bake_text_blur_patch(
    source: &RgbaImage,
    rect: Rect,
    scale_factor: f32,
    prior: &[Annotation],
) -> egui::ColorImage {
    bake_blur_patch(
        source,
        rect,
        scale_factor,
        super::text_blur_radius_for_thickness(3.0),
        false,
        prior,
    )
}

/// Irreversible mosaic pixelation over `[x0..x1, y0..y1]`.
pub fn pixelate_region(
    img: &mut RgbaImage,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    block_size: i32,
) {
    let w = img.width() as i32;
    let h = img.height() as i32;
    if w == 0 || h == 0 {
        return;
    }
    let x0 = x0.clamp(0, w);
    let y0 = y0.clamp(0, h);
    let x1 = x1.clamp(0, w);
    let y1 = y1.clamp(0, h);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let bs = block_size.clamp(4, 64);
    let stride = (w as usize) * 4;
    let raw = img.as_mut();

    let mut by = y0;
    while by < y1 {
        let ey = (by + bs).min(y1);
        let mut bx = x0;
        while bx < x1 {
            let ex = (bx + bs).min(x1);
            let mut rs = 0u64;
            let mut gs = 0u64;
            let mut bs_sum = 0u64;
            let cnt = u64::from((ey - by) as u32) * u64::from((ex - bx) as u32);
            for py in by..ey {
                let row_off = (py as usize) * stride;
                for px in bx..ex {
                    let off = row_off + (px as usize) * 4;
                    rs += u64::from(raw[off]);
                    gs += u64::from(raw[off + 1]);
                    bs_sum += u64::from(raw[off + 2]);
                }
            }
            if let (Some(r), Some(g), Some(b)) =
                (rs.checked_div(cnt), gs.checked_div(cnt), bs_sum.checked_div(cnt))
            {
                let col = [r as u8, g as u8, b as u8, 255];
                for py in by..ey {
                    let row_off = (py as usize) * stride;
                    for px in bx..ex {
                        let off = row_off + (px as usize) * 4;
                        raw[off..off + 4].copy_from_slice(&col);
                    }
                }
            }
            bx = ex;
        }
        by = ey;
    }
}

fn rounded_box_sdf(
    fx: f32,
    fy: f32,
    lx: f32,
    ty: f32,
    rx: f32,
    by: f32,
    corner_radius: f32,
) -> f32 {
    let hx = ((rx - lx) * 0.5).max(0.5);
    let hy = ((by - ty) * 0.5).max(0.5);
    let cr = corner_radius.clamp(0.0, hx.min(hy));
    let qx = (fx - (lx + rx) * 0.5).abs() - (hx - cr);
    let qy = (fy - (ty + by) * 0.5).abs() - (hy - cr);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - cr
}

/// Row-major O(W * H) integer separable box blur over a packed `[R, G, B]` buffer.
/// Uses bit-exact fixed-point multiply-shift (`>> 20`) instead of per-pixel hardware division.
fn separable_box_blur_rgb_u8(
    buf: &mut [u8],
    w: usize,
    h: usize,
    radius: usize,
    passes: usize,
) {
    if w == 0 || h == 0 || radius == 0 || passes == 0 || buf.len() < w * h * 3 {
        return;
    }
    let row_bytes = w * 3;
    let mut tmp = vec![0u8; row_bytes * h];
    let mut col_sum = vec![[0u32; 3]; w];

    #[inline(always)]
    fn div_recip(cnt: u32) -> u32 {
        (1u32 << 20).div_ceil(cnt)
    }
    #[inline(always)]
    fn div_round_u8(sum: u32, half: u32, recip: u32) -> u8 {
        (((sum + half) * recip) >> 20) as u8
    }

    let max_cnt = (radius * 2 + 1) as u32;
    let full_half = max_cnt / 2;
    let full_recip = div_recip(max_cnt);

    for _ in 0..passes {
        for y in 0..h {
            let row = y * row_bytes;
            let src = &buf[row..row + row_bytes];
            let dst = &mut tmp[row..row + row_bytes];
            let mut rs = 0u32;
            let mut gs = 0u32;
            let mut bs = 0u32;
            let mut cnt = 0u32;
            for px in src.as_chunks::<3>().0.iter().take(radius.min(w - 1) + 1) {
                rs += u32::from(px[0]);
                gs += u32::from(px[1]);
                bs += u32::from(px[2]);
                cnt += 1;
            }
            let src_px = src.as_chunks::<3>().0;
            let dst_px = dst.as_chunks_mut::<3>().0;
            if w > radius * 2 + 1 {
                for x in 0..radius {
                    let half = cnt / 2;
                    let recip = div_recip(cnt);
                    dst_px[x][0] = div_round_u8(rs, half, recip);
                    dst_px[x][1] = div_round_u8(gs, half, recip);
                    dst_px[x][2] = div_round_u8(bs, half, recip);
                    let add = src_px[x + radius + 1];
                    rs += u32::from(add[0]);
                    gs += u32::from(add[1]);
                    bs += u32::from(add[2]);
                    cnt += 1;
                }
                let mid_end = w - radius - 1;
                for x in radius..mid_end {
                    dst_px[x][0] = div_round_u8(rs, full_half, full_recip);
                    dst_px[x][1] = div_round_u8(gs, full_half, full_recip);
                    dst_px[x][2] = div_round_u8(bs, full_half, full_recip);
                    let add = src_px[x + radius + 1];
                    let sub = src_px[x - radius];
                    rs = rs + u32::from(add[0]) - u32::from(sub[0]);
                    gs = gs + u32::from(add[1]) - u32::from(sub[1]);
                    bs = bs + u32::from(add[2]) - u32::from(sub[2]);
                }
                for x in mid_end..w {
                    let half = cnt / 2;
                    let recip = div_recip(cnt);
                    dst_px[x][0] = div_round_u8(rs, half, recip);
                    dst_px[x][1] = div_round_u8(gs, half, recip);
                    dst_px[x][2] = div_round_u8(bs, half, recip);
                    let sub = src_px[x - radius];
                    rs -= u32::from(sub[0]);
                    gs -= u32::from(sub[1]);
                    bs -= u32::from(sub[2]);
                    cnt -= 1;
                }
            } else {
                for x in 0..w {
                    let half = cnt / 2;
                    let recip = div_recip(cnt);
                    dst_px[x][0] = div_round_u8(rs, half, recip);
                    dst_px[x][1] = div_round_u8(gs, half, recip);
                    dst_px[x][2] = div_round_u8(bs, half, recip);
                    let add_x = x + radius + 1;
                    if add_x < w {
                        let add = src_px[add_x];
                        rs += u32::from(add[0]);
                        gs += u32::from(add[1]);
                        bs += u32::from(add[2]);
                        cnt += 1;
                    }
                    if x >= radius {
                        let sub = src_px[x - radius];
                        rs -= u32::from(sub[0]);
                        gs -= u32::from(sub[1]);
                        bs -= u32::from(sub[2]);
                        cnt -= 1;
                    }
                }
            }
        }

        col_sum.fill([0, 0, 0]);
        let init_rows = radius.min(h - 1);
        for ny in 0..=init_rows {
            let row = ny * row_bytes;
            for (cs, px) in col_sum
                .iter_mut()
                .zip(tmp[row..row + row_bytes].as_chunks::<3>().0.iter())
            {
                cs[0] += u32::from(px[0]);
                cs[1] += u32::from(px[1]);
                cs[2] += u32::from(px[2]);
            }
        }
        let mut cnt = (init_rows + 1) as u32;

        for y in 0..h {
            let half = cnt / 2;
            let recip = div_recip(cnt);
            let dst_row = y * row_bytes;
            for (cs, dst) in col_sum
                .iter()
                .zip(buf[dst_row..dst_row + row_bytes].as_chunks_mut::<3>().0.iter_mut())
            {
                dst[0] = div_round_u8(cs[0], half, recip);
                dst[1] = div_round_u8(cs[1], half, recip);
                dst[2] = div_round_u8(cs[2], half, recip);
            }
            let add_y = y + radius + 1;
            if add_y < h {
                let row = add_y * row_bytes;
                for (cs, px) in col_sum
                    .iter_mut()
                    .zip(tmp[row..row + row_bytes].as_chunks::<3>().0.iter())
                {
                    cs[0] += u32::from(px[0]);
                    cs[1] += u32::from(px[1]);
                    cs[2] += u32::from(px[2]);
                }
                cnt += 1;
            }
            if y >= radius {
                let row = (y - radius) * row_bytes;
                for (cs, px) in col_sum
                    .iter_mut()
                    .zip(tmp[row..row + row_bytes].as_chunks::<3>().0.iter())
                {
                    cs[0] -= u32::from(px[0]);
                    cs[1] -= u32::from(px[1]);
                    cs[2] -= u32::from(px[2]);
                }
                cnt -= 1;
            }
        }
    }
}

/// 2-pass separable Gaussian-approximating blur over `[x0..x1, y0..y1]` in `O(W * H)`.
pub fn smooth_blur_region(img: &mut RgbaImage, x0: i32, y0: i32, x1: i32, y1: i32, radius: i32) {
    smooth_blur_rounded_region(img, x0, y0, x1, y1, radius, 0.0);
}

/// 2-pass separable blur with optional rounded-corner masking so backdrop corners match GPU pills.
pub fn smooth_blur_rounded_region(
    img: &mut RgbaImage,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    radius: i32,
    corner_radius: f32,
) {
    let w = img.width() as i32;
    let h = img.height() as i32;
    if w == 0 || h == 0 {
        return;
    }
    let x0 = x0.clamp(0, w);
    let y0 = y0.clamp(0, h);
    let x1 = x1.clamp(0, w);
    let y1 = y1.clamp(0, h);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let rw = (x1 - x0) as usize;
    let rh = (y1 - y0) as usize;
    if rw < 2 || rh < 2 {
        return;
    }

    let stride = (w as usize) * 4;
    let x0u = x0 as usize;
    let y0u = y0 as usize;
    let mut buf = vec![0u8; rw * rh * 3];
    {
        let raw = img.as_raw();
        for y in 0..rh {
            let src_row = (y0u + y) * stride + x0u * 4;
            let dst_row = y * rw * 3;
            for x in 0..rw {
                let s = src_row + x * 4;
                let d = dst_row + x * 3;
                buf[d] = raw[s];
                buf[d + 1] = raw[s + 1];
                buf[d + 2] = raw[s + 2];
            }
        }
    }

    let r = radius.clamp(2, 22) as usize;
    separable_box_blur_rgb_u8(&mut buf, rw, rh, r, 2);

    let cr = corner_radius.max(0.0);
    let cr_ceil = cr.ceil() as usize;
    let raw = img.as_mut();
    for y in 0..rh {
        let dst_row = (y0u + y) * stride + x0u * 4;
        let src_row = y * rw * 3;
        let in_y_corner = cr > 0.0 && (y < cr_ceil || y >= rh.saturating_sub(cr_ceil));
        for x in 0..rw {
            let s = src_row + x * 3;
            let d = dst_row + x * 4;
            if !in_y_corner || (x >= cr_ceil && x < rw.saturating_sub(cr_ceil)) {
                raw[d] = buf[s];
                raw[d + 1] = buf[s + 1];
                raw[d + 2] = buf[s + 2];
                raw[d + 3] = 255;
            } else {
                let sdf = rounded_box_sdf(
                    x as f32 + 0.5,
                    y as f32 + 0.5,
                    0.0,
                    0.0,
                    rw as f32,
                    rh as f32,
                    cr,
                );
                let cov = (0.5 - sdf).clamp(0.0, 1.0);
                if cov > 0.0 {
                    let inv = 1.0 - cov;
                    raw[d] = (f32::from(buf[s]) * cov + f32::from(raw[d]) * inv).round() as u8;
                    raw[d + 1] =
                        (f32::from(buf[s + 1]) * cov + f32::from(raw[d + 1]) * inv).round() as u8;
                    raw[d + 2] =
                        (f32::from(buf[s + 2]) * cov + f32::from(raw[d + 2]) * inv).round() as u8;
                    raw[d + 3] = 255;
                }
            }
        }
    }
}

fn raster_disc(img: &mut RgbaImage, cx: f32, cy: f32, radius: f32, color: Rgba<u8>) {
    let w = img.width() as i32;
    let h = img.height() as i32;
    if w == 0 || h == 0 {
        return;
    }
    let outer = radius + 0.5;
    let outer2 = outer * outer;
    let inner = (outer - 1.0).max(0.0);
    let inner2 = inner * inner;
    let min_x = ((cx - radius - 1.5).floor() as i32).clamp(0, w - 1);
    let max_x = ((cx + radius + 1.5).ceil() as i32).clamp(0, w - 1);
    let min_y = ((cy - radius - 1.5).floor() as i32).clamp(0, h - 1);
    let max_y = ((cy + radius + 1.5).ceil() as i32).clamp(0, h - 1);

    for y in min_y..=max_y {
        let dy = y as f32 + 0.5 - cy;
        for x in min_x..=max_x {
            let dx = x as f32 + 0.5 - cx;
            let d2 = dx * dx + dy * dy;
            if d2 <= outer2 {
                let cov = if d2 <= inner2 {
                    1.0
                } else {
                    (outer - d2.sqrt()).clamp(0.0, 1.0)
                };
                if cov > 0.0 {
                    blend_pixel(img, x as u32, y as u32, color, cov);
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn raster_rect(
    img: &mut RgbaImage,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    thickness: f32,
    corner_radius_px: f32,
    color: Rgba<u8>,
) {
    let r = (thickness * 0.5).max(0.5);
    let w = (x1 - x0).abs();
    let h = (y1 - y0).abs();
    let cr = corner_radius_px.clamp(0.0, (w * 0.45).min(h * 0.45));
    let lx = x0.min(x1);
    let rx = x0.max(x1);
    let ty = y0.min(y1);
    let by = y0.max(y1);

    let mut pts = Vec::with_capacity(48);
    let corners = [
        (rx - cr, ty + cr, -std::f32::consts::FRAC_PI_2, 0.0),
        (rx - cr, by - cr, 0.0, std::f32::consts::FRAC_PI_2),
        (lx + cr, by - cr, std::f32::consts::FRAC_PI_2, std::f32::consts::PI),
        (lx + cr, ty + cr, std::f32::consts::PI, std::f32::consts::PI * 1.5),
    ];
    let steps = 10usize;
    for (cx, cy, a0, a1) in corners {
        for i in 0..=steps {
            let t = a0 + (a1 - a0) * (i as f32 / steps as f32);
            pts.push((cx + cr * t.cos(), cy + cr * t.sin()));
        }
    }
    if let Some(&first) = pts.first() {
        pts.push(first);
    }
    raster_px_polylines_masked(img, &[pts], r, color, false);
}

fn raster_filled_rounded_rect(
    img: &mut RgbaImage,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    corner_radius_px: f32,
    color: Rgba<u8>,
) {
    let iw = img.width() as i32;
    let ih = img.height() as i32;
    if iw == 0 || ih == 0 {
        return;
    }
    let lx = x0.min(x1);
    let rx = x0.max(x1);
    let ty = y0.min(y1);
    let by = y0.max(y1);

    let min_x = (lx.floor() as i32 - 1).clamp(0, iw - 1);
    let max_x = (rx.ceil() as i32 + 1).clamp(0, iw - 1);
    let min_y = (ty.floor() as i32 - 1).clamp(0, ih - 1);
    let max_y = (by.ceil() as i32 + 1).clamp(0, ih - 1);

    for y in min_y..=max_y {
        let fy = y as f32 + 0.5;
        for x in min_x..=max_x {
            let fx = x as f32 + 0.5;
            let sdf = rounded_box_sdf(fx, fy, lx, ty, rx, by, corner_radius_px);
            let cov = (0.5 - sdf).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_pixel(img, x as u32, y as u32, color, cov);
            }
        }
    }
}

fn raster_filled_ellipse(
    img: &mut RgbaImage,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    color: Rgba<u8>,
) {
    let iw = img.width() as i32;
    let ih = img.height() as i32;
    if iw == 0 || ih == 0 {
        return;
    }
    let lx = x0.min(x1);
    let rx = x0.max(x1);
    let ty = y0.min(y1);
    let by = y0.max(y1);
    let cx = (lx + rx) * 0.5;
    let cy = (ty + by) * 0.5;
    let rx_rad = ((rx - lx) * 0.5).max(1.0);
    let ry_rad = ((by - ty) * 0.5).max(1.0);
    let inv_rx2 = 1.0 / (rx_rad * rx_rad);
    let inv_ry2 = 1.0 / (ry_rad * ry_rad);

    let min_x = (lx.floor() as i32 - 1).clamp(0, iw - 1);
    let max_x = (rx.ceil() as i32 + 1).clamp(0, iw - 1);
    let min_y = (ty.floor() as i32 - 1).clamp(0, ih - 1);
    let max_y = (by.ceil() as i32 + 1).clamp(0, ih - 1);

    for y in min_y..=max_y {
        let dy = y as f32 + 0.5 - cy;
        for x in min_x..=max_x {
            let dx = x as f32 + 0.5 - cx;
            let f_val = dx * dx * inv_rx2 + dy * dy * inv_ry2 - 1.0;
            let grad = (dx * inv_rx2).hypot(dy * inv_ry2);
            let sdf_px = if grad < 1e-6 {
                -rx_rad.min(ry_rad)
            } else {
                f_val / (2.0 * grad)
            };
            let cov = (0.5 - sdf_px).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_pixel(img, x as u32, y as u32, color, cov);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn raster_arrow(
    img: &mut RgbaImage,
    start_logical: Pos2,
    end_logical: Pos2,
    to_px: &impl Fn(Pos2) -> (f32, f32),
    px_thickness: f32,
    color: Rgba<u8>,
    dashed: bool,
    logical_thickness: f32,
    scale_factor: f32,
) {
    let start = to_px(start_logical);
    let end = to_px(end_logical);
    let start_pos = Pos2::new(start.0, start.1);
    let end_pos = Pos2::new(end.0, end.1);
    let Some(geom) = compute_arrow_geometry(start_pos, end_pos, px_thickness, scale_factor) else {
        return;
    };
    let r = (px_thickness * 0.5).max(0.5);
    let wing_l = (geom.wing_l.x, geom.wing_l.y);
    let wing_r = (geom.wing_r.x, geom.wing_r.y);

    let mut px_polys: Vec<Vec<(f32, f32)>> = if dashed {
        let (dash_len, gap_len) = dash_params(logical_thickness, false);
        sample_dashed_polyline(&[start_logical, end_logical], dash_len, gap_len)
            .into_iter()
            .map(|seg| seg.into_iter().map(to_px).collect())
            .collect()
    } else {
        vec![vec![start, end]]
    };
    px_polys.push(vec![end, wing_l]);
    px_polys.push(vec![end, wing_r]);
    raster_px_polylines_masked(img, &px_polys, r, color, false);
}

/// Crisp vector glyph rasterizer for step numbers using embedded Roboto via `ab_glyph`.
fn raster_number(
    img: &mut RgbaImage,
    cx: f32,
    cy: f32,
    number: u32,
    font_px: f32,
    color: Rgba<u8>,
) {
    let Some(font) = font_for(TextFont::Roboto) else { return };
    let text = number.to_string();
    let scale = PxScale::from(font_px.max(10.0));
    let scaled = font.as_scaled(scale);

    let mut total_advance = 0.0_f32;
    let mut prev_id = None;
    for ch in text.chars() {
        let gid = font.glyph_id(ch);
        if let Some(prev) = prev_id {
            total_advance += scaled.kern(prev, gid);
        }
        total_advance += scaled.h_advance(gid);
        prev_id = Some(gid);
    }

    let mut glyphs = Vec::with_capacity(text.len());
    let mut cursor_x = cx - total_advance * 0.5;
    let baseline_y = cy + (scaled.ascent() + scaled.descent()) * 0.5;
    let mut prev_id = None;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;

    for ch in text.chars() {
        let gid = font.glyph_id(ch);
        if let Some(prev) = prev_id {
            cursor_x += scaled.kern(prev, gid);
        }
        let glyph = gid.with_scale_and_position(scale, ab_glyph::point(cursor_x, baseline_y));
        if let Some(outlined) = font.outline_glyph(glyph) {
            let b = outlined.px_bounds();
            min_y = min_y.min(b.min.y);
            max_y = max_y.max(b.max.y);
            glyphs.push(outlined);
        }
        cursor_x += scaled.h_advance(gid);
        prev_id = Some(gid);
    }

    let y_shift = if min_y.is_finite() && max_y.is_finite() {
        cy - (min_y + max_y) * 0.5
    } else {
        0.0
    };

    let w = img.width() as i32;
    let h = img.height() as i32;
    for outlined in glyphs {
        let bounds = outlined.px_bounds();
        outlined.draw(|gx, gy, cov| {
            let px = bounds.min.x.round() as i32 + gx as i32;
            let py = (bounds.min.y + y_shift).round() as i32 + gy as i32;
            if px >= 0 && px < w && py >= 0 && py < h && cov > 0.02 {
                blend_pixel(img, px as u32, py as u32, color, cov);
            }
        });
    }
}
