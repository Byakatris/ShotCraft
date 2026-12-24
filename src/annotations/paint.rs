use std::collections::HashMap;
use std::f32::consts::PI;
use std::sync::{Arc, Mutex};

use egui::{Color32, Pos2, Rect, Stroke, TextureId, Vec2};

use crate::material::draw_rounded_texture_uv;
use crate::render::MarkerGlState;

use super::{
    callout_anchor, compute_arrow_geometry, compute_ruler_label_rect, contrasting_fg, dash_params,
    ellipse_points, rect_corner_radius, sample_dashed_polyline, smooth_chaikin, text_blur_rect,
    text_box_and_content_rects, Annotation, TextPlacement, MARKER_ALPHA, MARKER_WIDTH_MULT,
    RULER_CROSS_HALF, RULER_LINE_WIDTH, RULER_PILL_RADIUS, TEXT_BG_RADIUS,
};

fn emit_aa_disc(
    center: Pos2,
    r_in: f32,
    r_out: f32,
    core_cov: f32,
    verts: &mut Vec<[f32; 3]>,
    indices: &mut Vec<u32>,
    bbox: &mut Rect,
) {
    let segs = ((r_out * 0.8).ceil() as usize).clamp(12, 32);
    let center_idx = verts.len() as u32;
    verts.push([center.x, center.y, core_cov]);
    bbox.extend_with(center);

    let mut ring_out = Vec::with_capacity(segs);
    for i in 0..segs {
        let a = (i as f32 / segs as f32) * std::f32::consts::TAU;
        let dir = Vec2::new(a.cos(), a.sin());
        let po = center + dir * r_out;
        bbox.extend_with(po);
        ring_out.push(po);
    }

    if r_in > 1e-3 {
        let in_start = verts.len() as u32;
        for i in 0..segs {
            let a = (i as f32 / segs as f32) * std::f32::consts::TAU;
            let pi = center + Vec2::new(a.cos(), a.sin()) * r_in;
            verts.push([pi.x, pi.y, core_cov]);
        }
        let out_start = verts.len() as u32;
        for po in ring_out {
            verts.push([po.x, po.y, 0.0]);
        }
        for i in 0..segs {
            let next = (i + 1) % segs;
            let i0 = in_start + i as u32;
            let i1 = in_start + next as u32;
            let o0 = out_start + i as u32;
            let o1 = out_start + next as u32;
            indices.extend_from_slice(&[center_idx, i0, i1, i0, o0, o1, i0, o1, i1]);
        }
    } else {
        let out_start = verts.len() as u32;
        for po in ring_out {
            verts.push([po.x, po.y, 0.0]);
        }
        for i in 0..segs {
            let next = (i + 1) % segs;
            indices.extend_from_slice(&[center_idx, out_start + i as u32, out_start + next as u32]);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_aa_segment(
    a: Pos2,
    b: Pos2,
    r_in: f32,
    r_out: f32,
    feather: f32,
    core_cov: f32,
    round_start: bool,
    round_end: bool,
    arc_segs: usize,
    inner_ring: &mut Vec<Pos2>,
    outer_ring: &mut Vec<Pos2>,
    verts: &mut Vec<[f32; 3]>,
    indices: &mut Vec<u32>,
    bbox: &mut Rect,
) {
    let d = b - a;
    let len = d.length();
    if len < 1e-3 {
        emit_aa_disc(a, r_in, r_out, core_cov, verts, indices, bbox);
        return;
    }

    let u = d / len;
    let n = Vec2::new(-u.y, u.x);
    let base_angle = n.y.atan2(n.x);
    let half_f = 0.5 * feather;
    let start_in_inset = if round_start { 0.0 } else { half_f.min(len * 0.4) };
    let end_in_inset = if round_end { 0.0 } else { half_f.min(len * 0.4) };

    inner_ring.clear();
    outer_ring.clear();

    if round_end {
        for i in 0..=arc_segs {
            let ang = base_angle - PI * (i as f32 / arc_segs as f32);
            let dir = Vec2::new(ang.cos(), ang.sin());
            inner_ring.push(b + dir * r_in);
            outer_ring.push(b + dir * r_out);
        }
    } else {
        let b_in = b - u * end_in_inset;
        let b_out = b + u * half_f;
        inner_ring.push(b_in + n * r_in);
        outer_ring.push(b_out + n * r_out);
        inner_ring.push(b_in - n * r_in);
        outer_ring.push(b_out - n * r_out);
    }

    if round_start {
        for i in 0..=arc_segs {
            let ang = base_angle - PI - PI * (i as f32 / arc_segs as f32);
            let dir = Vec2::new(ang.cos(), ang.sin());
            inner_ring.push(a + dir * r_in);
            outer_ring.push(a + dir * r_out);
        }
    } else {
        let a_in = a + u * start_in_inset;
        let a_out = a - u * half_f;
        inner_ring.push(a_in - n * r_in);
        outer_ring.push(a_out - n * r_out);
        inner_ring.push(a_in + n * r_in);
        outer_ring.push(a_out + n * r_out);
    }

    let k = inner_ring.len();
    let mid = Pos2::new((a.x + b.x) * 0.5, (a.y + b.y) * 0.5);
    let center_idx = verts.len() as u32;
    verts.push([mid.x, mid.y, core_cov]);
    bbox.extend_with(mid);

    for &po in outer_ring.iter() {
        bbox.extend_with(po);
    }

    if r_in > 1e-3 {
        let in_start = verts.len() as u32;
        for &pi in inner_ring.iter() {
            verts.push([pi.x, pi.y, core_cov]);
        }
        let out_start = verts.len() as u32;
        for &po in outer_ring.iter() {
            verts.push([po.x, po.y, 0.0]);
        }
        for i in 0..k {
            let next = (i + 1) % k;
            let i0 = in_start + i as u32;
            let i1 = in_start + next as u32;
            let o0 = out_start + i as u32;
            let o1 = out_start + next as u32;
            indices.extend_from_slice(&[center_idx, i0, i1, i0, o0, o1, i0, o1, i1]);
        }
    } else {
        let out_start = verts.len() as u32;
        for &po in outer_ring.iter() {
            verts.push([po.x, po.y, 0.0]);
        }
        for i in 0..k {
            let next = (i + 1) % k;
            indices.extend_from_slice(&[center_idx, out_start + i as u32, out_start + next as u32]);
        }
    }
}

/// Tessellate polylines into seamless anti-aliased stadium/capsule geometry (`[x, y, coverage]`, triangle indices, and bounding rect).
pub(crate) fn tessellate_polylines_aa<S: AsRef<[Pos2]>>(
    polylines: &[S],
    width: f32,
    round_caps: bool,
    feather_px: f32,
) -> (Vec<[f32; 3]>, Vec<u32>, Rect) {
    let r = (width * 0.5).max(0.25);
    let feather = feather_px.max(0.25);
    let r_in = (r - 0.5 * feather).max(0.0);
    let r_out = r + 0.5 * feather;
    let core_cov = if r < 0.5 * feather {
        (r / (0.5 * feather)).clamp(0.0, 1.0)
    } else {
        1.0
    };

    let mut verts = Vec::new();
    let mut indices = Vec::new();
    let mut bbox = Rect::NOTHING;
    let mut inner_ring = Vec::with_capacity(48);
    let mut outer_ring = Vec::with_capacity(48);
    let cap_arc_segs = ((r_out * 0.65).ceil() as usize).clamp(8, 20);
    let join_arc_segs = ((r_out * 0.35).ceil() as usize).clamp(4, 10);

    for pts_ref in polylines {
        let pts = pts_ref.as_ref();
        if pts.is_empty() {
            continue;
        }
        let mut clean: Vec<Pos2> = Vec::with_capacity(pts.len());
        for &p in pts {
            if clean.last().is_none_or(|&lp| lp.distance(p) >= 1e-3) {
                clean.push(p);
            }
        }
        if clean.len() <= 1 {
            if let Some(&p) = clean.first() {
                emit_aa_disc(p, r_in, r_out, core_cov, &mut verts, &mut indices, &mut bbox);
            }
            continue;
        }
        let last_seg = clean.len() - 2;
        for (seg_idx, seg) in clean.windows(2).enumerate() {
            let round_start = round_caps || seg_idx > 0;
            let round_end = round_caps || seg_idx < last_seg;
            let arc_segs = if seg_idx == 0 || seg_idx == last_seg {
                cap_arc_segs
            } else {
                join_arc_segs
            };
            emit_aa_segment(
                seg[0],
                seg[1],
                r_in,
                r_out,
                feather,
                core_cov,
                round_start,
                round_end,
                arc_segs,
                &mut inner_ring,
                &mut outer_ring,
                &mut verts,
                &mut indices,
                &mut bbox,
            );
        }
    }

    (verts, indices, bbox)
}

pub(crate) fn resolve_text_font_family(
    ctx: &egui::Context,
    font: crate::settings::TextFont,
) -> egui::FontFamily {
    let fam = egui::FontFamily::Name(font.egui_family().into());
    if ctx.fonts(|f| f.families().contains(&fam)) {
        fam
    } else {
        egui::FontFamily::Proportional
    }
}

fn resolve_font_from_list(
    families: &[egui::FontFamily],
    font: crate::settings::TextFont,
) -> egui::FontFamily {
    let fam = egui::FontFamily::Name(font.egui_family().into());
    if families.contains(&fam) {
        fam
    } else {
        egui::FontFamily::Proportional
    }
}

fn mesh_from_cov_verts(verts: &[[f32; 3]], indices: Vec<u32>, color: Color32) -> egui::Mesh {
    let mut mesh = egui::Mesh {
        indices,
        ..Default::default()
    };
    mesh.vertices.reserve(verts.len());
    let base_a = color.a() as f32 / 255.0;
    let r = color.r() as f32;
    let g = color.g() as f32;
    let b = color.b() as f32;
    for &[x, y, cov] in verts {
        let a = (cov.clamp(0.0, 1.0) * base_a).clamp(0.0, 1.0);
        let c = Color32::from_rgba_premultiplied(
            (r * a).round() as u8,
            (g * a).round() as u8,
            (b * a).round() as u8,
            (255.0 * a).round() as u8,
        );
        mesh.vertices.push(egui::epaint::Vertex {
            pos: Pos2::new(x, y),
            uv: egui::epaint::WHITE_UV,
            color: c,
        });
    }
    mesh
}

fn paint_polyline_group(
    painter: &egui::Painter,
    mut polylines: Vec<Vec<Pos2>>,
    map_pt: &impl Fn(Pos2) -> Pos2,
    width: f32,
    color: Color32,
    round_caps: bool,
) {
    for sub in &mut polylines {
        for p in sub {
            *p = map_pt(*p);
        }
    }
    let feather_px = 1.0 / painter.ctx().pixels_per_point().max(1.0);
    let (verts, indices, _) = tessellate_polylines_aa(&polylines, width, round_caps, feather_px);
    if !verts.is_empty() && !indices.is_empty() {
        painter.add(egui::Shape::mesh(mesh_from_cov_verts(&verts, indices, color)));
    }
}

/// Draw all annotations in exact creation Z-order onto a monitor pane.
/// `offset` shifts global virtual coordinates by `-mon_offset`; `view_scale` adapts mixed-DPI panes.
#[allow(clippy::too_many_arguments)]
pub fn paint_annotations(
    painter: &egui::Painter,
    annotations: &[Annotation],
    selected_idx: Option<usize>,
    defer_blur_idx: Option<usize>,
    offset: Vec2,
    view_scale: f32,
    blur_patches: &HashMap<usize, TextureId>,
    accent: Color32,
    marker_gl: Option<&Arc<Mutex<MarkerGlState>>>,
    label_bounds: Rect,
) {
    let map_pt = |p: Pos2| -> Pos2 {
        let s = p + offset;
        Pos2::new(s.x * view_scale, s.y * view_scale)
    };
    let map_rect = |r: Rect| -> Rect { Rect::from_min_max(map_pt(r.min), map_pt(r.max)) };

    let clip_rect = painter.clip_rect();
    let needs_fonts = annotations.iter().any(|a| {
        matches!(a, Annotation::Text { .. } | Annotation::TextReplace { .. })
    });
    let registered_families: Vec<egui::FontFamily> = if needs_fonts {
        painter.ctx().fonts(|f| f.families())
    } else {
        Vec::new()
    };
    for (idx, ann) in annotations.iter().enumerate() {
        let skip_baked = defer_blur_idx == Some(idx);
        let mut cached_text_layout = None;
        match ann {
            Annotation::Blur { rect, pixelate, .. } => {
                let local_rect = map_rect(*rect);
                if !local_rect.expand(8.0).intersects(clip_rect) && selected_idx != Some(idx) {
                    continue;
                }
                if !skip_baked
                    && let Some(&patch_tex) = blur_patches.get(&idx)
                {
                    painter.image(
                        patch_tex,
                        local_rect,
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    continue;
                }
                if *pixelate {
                    painter.rect_filled(
                        local_rect,
                        4.0,
                        Color32::from_black_alpha(130),
                    );
                }
                painter.rect_stroke(
                    local_rect,
                    4.0,
                    Stroke::new(1.2_f32, crate::material::with_alpha(accent, 185)),
                    egui::StrokeKind::Outside,
                );
            }
            Annotation::Marker {
                points,
                color,
                thickness,
                dashed,
            } => {
                let width = *thickness * MARKER_WIDTH_MULT * view_scale;
                let local_bounds = map_rect(ann.bounding_rect()).expand(width + 4.0);
                if !local_bounds.intersects(clip_rect) && selected_idx != Some(idx) {
                    continue;
                }
                let marker_col = crate::material::with_alpha(*color, MARKER_ALPHA);
                let smoothed = smooth_chaikin(points);
                let mut polylines = if *dashed {
                    let (dash_len, gap_len) = dash_params(*thickness * MARKER_WIDTH_MULT, true);
                    sample_dashed_polyline(&smoothed, dash_len, gap_len)
                } else {
                    vec![smoothed]
                };
                for sub in &mut polylines {
                    for p in sub {
                        *p = map_pt(*p);
                    }
                }
                let feather_px = 1.0 / painter.ctx().pixels_per_point().max(1.0);
                let (verts, indices, bbox) =
                    tessellate_polylines_aa(&polylines, width, !*dashed, feather_px);
                if !verts.is_empty() && !indices.is_empty() {
                    if let Some(gl_state) = marker_gl {
                        let clipped = bbox.intersect(painter.clip_rect());
                        if clipped.is_positive() {
                            let rgb = [
                                color.r() as f32 / 255.0,
                                color.g() as f32 / 255.0,
                                color.b() as f32 / 255.0,
                            ];
                            let alpha = MARKER_ALPHA as f32 / 255.0;
                            let state = Arc::clone(gl_state);
                            painter.add(egui::Shape::Callback(egui::PaintCallback {
                                rect: clipped,
                                callback: Arc::new(egui_glow::CallbackFn::new(
                                    move |info, glow_painter| {
                                        if let Ok(mut st) = state.lock() {
                                            st.draw_stroke(
                                                glow_painter.gl(),
                                                &info,
                                                glow_painter.intermediate_fbo(),
                                                verts.as_flattened(),
                                                &indices,
                                                rgb,
                                                alpha,
                                                bbox,
                                            );
                                        }
                                    },
                                )),
                            }));
                        }
                    } else {
                        painter.add(egui::Shape::mesh(mesh_from_cov_verts(
                            &verts,
                            indices,
                            marker_col,
                        )));
                    }
                }
            }
            Annotation::Pen {
                points,
                color,
                thickness,
                dashed,
            } => {
                let lw = *thickness * view_scale;
                let local_bounds = map_rect(ann.bounding_rect()).expand(lw + 4.0);
                if !local_bounds.intersects(clip_rect) && selected_idx != Some(idx) {
                    continue;
                }
                let smoothed = smooth_chaikin(points);
                let polylines = if *dashed {
                    let (dash_len, gap_len) = dash_params(*thickness, false);
                    sample_dashed_polyline(&smoothed, dash_len, gap_len)
                } else {
                    vec![smoothed]
                };
                paint_polyline_group(painter, polylines, &map_pt, lw, *color, true);
            }
            Annotation::Line {
                start,
                end,
                color,
                thickness,
                dashed,
            } => {
                let lw = *thickness * view_scale;
                let local_bounds = map_rect(ann.bounding_rect()).expand(lw + 4.0);
                if !local_bounds.intersects(clip_rect) && selected_idx != Some(idx) {
                    continue;
                }
                if *dashed {
                    let (dash_len, gap_len) = dash_params(*thickness, false);
                    let polylines = sample_dashed_polyline(&[*start, *end], dash_len, gap_len);
                    paint_polyline_group(painter, polylines, &map_pt, lw, *color, true);
                } else {
                    let segs = [[map_pt(*start), map_pt(*end)]];
                    let feather_px = 1.0 / painter.ctx().pixels_per_point().max(1.0);
                    let (verts, indices, _) = tessellate_polylines_aa(&segs, lw, true, feather_px);
                    if !verts.is_empty() && !indices.is_empty() {
                        painter.add(egui::Shape::mesh(mesh_from_cov_verts(&verts, indices, *color)));
                    }
                }
            }
            Annotation::Arrow {
                start,
                end,
                color,
                thickness,
                dashed,
            } => {
                let lw = *thickness * view_scale;
                let local_bounds = map_rect(ann.bounding_rect()).expand(lw * 2.0 + 16.0);
                if !local_bounds.intersects(clip_rect) && selected_idx != Some(idx) {
                    continue;
                }
                if *dashed {
                    let (dash_len, gap_len) = dash_params(*thickness, false);
                    draw_egui_arrow_dashed(
                        painter,
                        *start,
                        *end,
                        &map_pt,
                        Stroke::new(*thickness * view_scale, *color),
                        view_scale,
                        (dash_len, gap_len),
                    );
                } else {
                    draw_egui_arrow(
                        painter,
                        map_pt(*start),
                        map_pt(*end),
                        Stroke::new(*thickness * view_scale, *color),
                        view_scale,
                    );
                }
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
                let content_r = layout.content_rect;
                let bg_global = text_blur_rect(content_r, *size);
                let mut bounds = layout.box_rect.union(bg_global);
                if let Some(target) = arrow_to {
                    bounds.extend_with(super::text_drag_handle(content_r));
                    bounds.extend_with(*target);
                }
                if !map_rect(bounds.expand(6.0)).expand(16.0).intersects(clip_rect)
                    && selected_idx != Some(idx)
                {
                    continue;
                }
                let font_id = egui::FontId::new(
                    *size * view_scale,
                    resolve_font_from_list(&registered_families, *font),
                );
                let bg_local = map_rect(bg_global);

                if !skip_baked && let Some(&patch_tex) = blur_patches.get(&idx) {
                    draw_rounded_texture_uv(
                        painter,
                        patch_tex,
                        bg_global.size(),
                        Rect::from_min_size(Pos2::ZERO, bg_global.size()),
                        bg_local,
                        TEXT_BG_RADIUS * view_scale,
                        Color32::WHITE,
                    );
                } else {
                    painter.rect_filled(
                        bg_local,
                        TEXT_BG_RADIUS * view_scale,
                        Color32::from_rgba_unmultiplied(18, 18, 20, 215),
                    );
                }

                if let Some(target) = arrow_to {
                    let start = map_pt(callout_anchor(content_r, *target));
                    draw_egui_arrow(
                        painter,
                        start,
                        map_pt(*target),
                        Stroke::new((*thickness * 0.85).max(2.0) * view_scale, *color),
                        view_scale,
                    );
                }
                for pl in &layout.lines {
                    let center_top = map_pt(Pos2::new(pl.origin.x + pl.width * 0.5, pl.origin.y));
                    painter.text(
                        center_top,
                        egui::Align2::CENTER_TOP,
                        &pl.text,
                        font_id.clone(),
                        *color,
                    );
                }
                cached_text_layout = Some(layout);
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
                let mut bounds = layout
                    .box_rect
                    .union(layout.content_rect.expand2(Vec2::new(3.0, 2.0)));
                for cr in cover_rects {
                    bounds = bounds.union(cr.expand2(Vec2::new(2.5, 1.5)));
                }
                if !map_rect(bounds).expand(12.0).intersects(clip_rect)
                    && selected_idx != Some(idx)
                {
                    continue;
                }
                let font_id = egui::FontId::new(
                    *size * view_scale,
                    resolve_font_from_list(&registered_families, *font),
                );
                for cr in cover_rects {
                    painter.rect_filled(
                        map_rect(cr.expand2(Vec2::new(2.5, 1.5))),
                        3.0 * view_scale,
                        *bg_color,
                    );
                }
                painter.rect_filled(
                    map_rect(layout.content_rect.expand2(Vec2::new(3.0, 2.0))),
                    3.0 * view_scale,
                    *bg_color,
                );
                for pl in &layout.lines {
                    let center_top = map_pt(Pos2::new(pl.origin.x + pl.width * 0.5, pl.origin.y));
                    painter.text(
                        center_top,
                        egui::Align2::CENTER_TOP,
                        &pl.text,
                        font_id.clone(),
                        *color,
                    );
                }
                cached_text_layout = Some(layout);
            }
            Annotation::Ellipse {
                rect,
                color,
                thickness,
                filled,
            } => {
                let lrect = map_rect(*rect);
                if !lrect.expand(*thickness * view_scale + 8.0).intersects(clip_rect)
                    && selected_idx != Some(idx)
                {
                    continue;
                }
                let pts = ellipse_points(lrect, 48);
                if *filled {
                    painter.add(egui::Shape::convex_polygon(pts, *color, Stroke::NONE));
                } else {
                    painter.add(egui::Shape::closed_line(
                        pts,
                        Stroke::new(*thickness * view_scale, *color),
                    ));
                }
            }
            Annotation::Rect {
                rect,
                color,
                thickness,
                filled,
            } => {
                let cr = rect_corner_radius(*thickness, rect.width(), rect.height()) * view_scale;
                let lrect = map_rect(*rect);
                if !lrect.expand(*thickness * view_scale + 8.0).intersects(clip_rect)
                    && selected_idx != Some(idx)
                {
                    continue;
                }
                if *filled {
                    painter.rect_filled(lrect, cr, *color);
                } else {
                    painter.rect_stroke(
                        lrect,
                        cr,
                        Stroke::new(*thickness * view_scale, *color),
                        egui::StrokeKind::Middle,
                    );
                }
            }
            Annotation::Step {
                pos,
                number,
                color,
                radius,
            } => {
                let lpos = map_pt(*pos);
                let rad = *radius * view_scale;
                if !Rect::from_center_size(lpos, Vec2::splat((rad + 8.0) * 2.0)).intersects(clip_rect)
                    && selected_idx != Some(idx)
                {
                    continue;
                }
                painter.circle_filled(lpos, rad, *color);
                painter.circle_stroke(lpos, rad, Stroke::new(1.5 * view_scale, Color32::BLACK));
                let text_color = contrasting_fg(*color);
                painter.text(
                    lpos,
                    egui::Align2::CENTER_CENTER,
                    number.to_string(),
                    egui::FontId::proportional((rad * 1.05).max(11.0)),
                    text_color,
                );
            }
            Annotation::Ruler {
                start,
                end,
                color,
                font_size,
                label,
                ..
            } => {
                let lw = RULER_LINE_WIDTH * view_scale;
                let h = RULER_CROSS_HALF;
                let pill_global = (!label.is_empty()).then(|| {
                    compute_ruler_label_rect(*start, *end, label, *font_size, label_bounds)
                });
                let mut gbounds = Rect::from_two_pos(*start, *end).expand(h + 4.0);
                if let Some(pg) = pill_global {
                    gbounds = gbounds.union(pg);
                }
                if !map_rect(gbounds).expand(4.0).intersects(clip_rect) && selected_idx != Some(idx)
                {
                    continue;
                }
                let segs = [
                    [map_pt(*start), map_pt(*end)],
                    [
                        map_pt(Pos2::new(start.x - h, start.y)),
                        map_pt(Pos2::new(start.x + h, start.y)),
                    ],
                    [
                        map_pt(Pos2::new(start.x, start.y - h)),
                        map_pt(Pos2::new(start.x, start.y + h)),
                    ],
                    [
                        map_pt(Pos2::new(end.x - h, end.y)),
                        map_pt(Pos2::new(end.x + h, end.y)),
                    ],
                    [
                        map_pt(Pos2::new(end.x, end.y - h)),
                        map_pt(Pos2::new(end.x, end.y + h)),
                    ],
                ];
                let feather_px = 1.0 / painter.ctx().pixels_per_point().max(1.0);
                let (verts, indices, _) = tessellate_polylines_aa(&segs, lw, true, feather_px);
                if !verts.is_empty() && !indices.is_empty() {
                    painter.add(egui::Shape::mesh(mesh_from_cov_verts(&verts, indices, *color)));
                }
                if let Some(pill_global) = pill_global {
                    let pill_local = map_rect(pill_global);
                    let cr = RULER_PILL_RADIUS * view_scale;
                    if !skip_baked && let Some(&patch_tex) = blur_patches.get(&idx) {
                        draw_rounded_texture_uv(
                            painter,
                            patch_tex,
                            pill_global.size(),
                            Rect::from_min_size(Pos2::ZERO, pill_global.size()),
                            pill_local,
                            cr,
                            Color32::WHITE,
                        );
                    } else {
                        painter.rect_filled(
                            pill_local,
                            cr,
                            Color32::from_rgba_unmultiplied(18, 18, 20, 145),
                        );
                    }
                    painter.text(
                        pill_local.center(),
                        egui::Align2::CENTER_CENTER,
                        label,
                        egui::FontId::proportional(*font_size * view_scale),
                        *color,
                    );
                }
            }
        }

        if selected_idx == Some(idx) {
            if let Some(layout) = cached_text_layout.as_ref()
                && let Annotation::Text {
                    size, arrow_to, ..
                } = ann
            {
                let mut global_b = layout
                    .box_rect
                    .union(text_blur_rect(layout.content_rect, *size));
                if let Some(target) = arrow_to {
                    global_b.extend_with(super::text_drag_handle(layout.content_rect));
                    global_b.extend_with(*target);
                }
                let b = map_rect(global_b.expand(6.0)).expand(4.0);
                painter.rect_stroke(
                    b,
                    6.0,
                    Stroke::new(1.4_f32, accent),
                    egui::StrokeKind::Outside,
                );
                let guide_global = layout.box_rect.expand(4.0);
                let guide = map_rect(guide_global);
                painter.rect_stroke(
                    guide,
                    6.0,
                    Stroke::new(1.2_f32, crate::material::with_alpha(accent, 160)),
                    egui::StrokeKind::Outside,
                );
                let cps = [
                    guide_global.left_top(),
                    guide_global.right_top(),
                    guide_global.right_bottom(),
                    guide_global.left_bottom(),
                    super::text_drag_handle(layout.content_rect),
                ];
                for cp in cps {
                    let lcp = map_pt(cp);
                    painter.circle_filled(lcp, 6.0, accent);
                    painter.circle_stroke(lcp, 6.0, Stroke::new(1.5_f32, Color32::WHITE));
                }
                if let Some(target) = arrow_to {
                    let lcp = map_pt(*target);
                    painter.circle_filled(lcp, 6.0, accent);
                    painter.circle_stroke(lcp, 6.0, Stroke::new(1.5_f32, Color32::WHITE));
                }
            } else if let Some(layout) = cached_text_layout.as_ref()
                && let Annotation::TextReplace { cover_rects, .. } = ann
            {
                let mut global_b = layout
                    .box_rect
                    .union(layout.content_rect.expand2(Vec2::new(3.0, 2.0)));
                for cr in cover_rects {
                    global_b = global_b.union(cr.expand2(Vec2::new(2.5, 1.5)));
                }
                let b = map_rect(global_b).expand(4.0);
                painter.rect_stroke(
                    b,
                    6.0,
                    Stroke::new(1.4_f32, accent),
                    egui::StrokeKind::Outside,
                );
                let guide_global = layout.box_rect.expand(4.0);
                painter.rect_stroke(
                    map_rect(guide_global),
                    6.0,
                    Stroke::new(1.2_f32, crate::material::with_alpha(accent, 160)),
                    egui::StrokeKind::Outside,
                );
                for cp in [
                    guide_global.left_top(),
                    guide_global.right_top(),
                    guide_global.right_bottom(),
                    guide_global.left_bottom(),
                ] {
                    let lcp = map_pt(cp);
                    painter.circle_filled(lcp, 6.0, accent);
                    painter.circle_stroke(lcp, 6.0, Stroke::new(1.5_f32, Color32::WHITE));
                }
            } else {
                let b = map_rect(ann.bounding_rect()).expand(4.0);
                painter.rect_stroke(
                    b,
                    6.0,
                    Stroke::new(1.4_f32, accent),
                    egui::StrokeKind::Outside,
                );
                for cp in ann.control_points() {
                    let lcp = map_pt(cp);
                    painter.circle_filled(lcp, 6.0, accent);
                    painter.circle_stroke(lcp, 6.0, Stroke::new(1.5_f32, Color32::WHITE));
                }
            }
        }
    }
}

pub fn draw_egui_arrow(
    painter: &egui::Painter,
    start: Pos2,
    end: Pos2,
    stroke: Stroke,
    scale: f32,
) {
    let Some(geom) = compute_arrow_geometry(start, end, stroke.width, scale) else {
        return;
    };
    let feather_px = 1.0 / painter.ctx().pixels_per_point().max(1.0);
    let polys = [
        [start, end],
        [end, geom.wing_l],
        [end, geom.wing_r],
    ];
    let (verts, indices, _) = tessellate_polylines_aa(&polys, stroke.width, true, feather_px);
    if !verts.is_empty() && !indices.is_empty() {
        painter.add(egui::Shape::mesh(mesh_from_cov_verts(
            &verts,
            indices,
            stroke.color,
        )));
    }
}

fn draw_egui_arrow_dashed(
    painter: &egui::Painter,
    start_logical: Pos2,
    end_logical: Pos2,
    map_pt: &impl Fn(Pos2) -> Pos2,
    stroke: Stroke,
    scale: f32,
    (dash_len, gap_len): (f32, f32),
) {
    let start = map_pt(start_logical);
    let end = map_pt(end_logical);
    let Some(geom) = compute_arrow_geometry(start, end, stroke.width, scale) else {
        return;
    };
    let dashes = sample_dashed_polyline(&[start_logical, end_logical], dash_len, gap_len);
    let mut mapped: Vec<Vec<Pos2>> = dashes
        .into_iter()
        .map(|sub| sub.into_iter().map(map_pt).collect())
        .collect();
    mapped.push(vec![end, geom.wing_l]);
    mapped.push(vec![end, geom.wing_r]);
    let feather_px = 1.0 / painter.ctx().pixels_per_point().max(1.0);
    let (verts, indices, _) = tessellate_polylines_aa(&mapped, stroke.width, true, feather_px);
    if !verts.is_empty() && !indices.is_empty() {
        painter.add(egui::Shape::mesh(mesh_from_cov_verts(
            &verts,
            indices,
            stroke.color,
        )));
    }
}
