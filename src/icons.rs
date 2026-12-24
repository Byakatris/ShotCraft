use egui::{Color32, Pos2, Rect, Stroke, Vec2};

struct IconGrid {
    origin: Pos2,
    u: f32,
}

impl IconGrid {
    fn new(r: Rect) -> Self {
        let side = r.width().min(r.height()).max(1.0);
        let origin = r.center() - Vec2::splat(side * 0.5);
        Self {
            origin,
            u: side / 24.0,
        }
    }

    fn pt(&self, x: f32, y: f32) -> Pos2 {
        Pos2::new(self.origin.x + x * self.u, self.origin.y + y * self.u)
    }

    fn sw(&self, units: f32) -> f32 {
        (units * self.u).max(1.25)
    }
}

fn clean_points(pts: &[Pos2], closed: bool) -> Vec<Pos2> {
    let mut clean: Vec<Pos2> = Vec::with_capacity(pts.len());
    for &p in pts {
        if clean.last().is_none_or(|&lp| lp.distance(p) >= 1e-3) {
            clean.push(p);
        }
    }
    if closed && clean.len() > 2 && clean.first().zip(clean.last()).is_some_and(|(a, b)| a.distance(*b) < 1e-3) {
        clean.pop();
    }
    clean
}

fn round_corners(pts: &[Pos2], radius: f32, closed: bool) -> Vec<Pos2> {
    let clean = clean_points(pts, closed);
    let n = clean.len();
    if n < 3 || radius <= 0.05 {
        return clean;
    }

    const STEPS: usize = 6;
    let mut out = Vec::with_capacity(n * (STEPS + 1));

    for i in 0..n {
        if !closed && (i == 0 || i == n - 1) {
            out.push(clean[i]);
            continue;
        }
        let prev = clean[(i + n - 1) % n];
        let curr = clean[i];
        let next = clean[(i + 1) % n];
        let v_in = curr - prev;
        let v_out = next - curr;
        let len_in = v_in.length();
        let len_out = v_out.length();
        if len_in < 1e-3 || len_out < 1e-3 {
            out.push(curr);
            continue;
        }
        let d = radius.min(0.45 * len_in).min(0.45 * len_out);
        let p_in = curr - (v_in / len_in) * d;
        let p_out = curr + (v_out / len_out) * d;

        for s in 0..=STEPS {
            let t = s as f32 / STEPS as f32;
            let omt = 1.0 - t;
            let q = Pos2::new(
                omt * omt * p_in.x + 2.0 * omt * t * curr.x + t * t * p_out.x,
                omt * omt * p_in.y + 2.0 * omt * t * curr.y + t * t * p_out.y,
            );
            if out.last().is_none_or(|&lp| lp.distance(q) >= 1e-3) {
                out.push(q);
            }
        }
    }

    out
}

fn premul_color(color: Color32, cov: f32) -> Color32 {
    let base_a = color.a() as f32 / 255.0;
    let a = (cov.clamp(0.0, 1.0) * base_a).clamp(0.0, 1.0);
    Color32::from_rgba_premultiplied(
        (color.r() as f32 * a).round() as u8,
        (color.g() as f32 * a).round() as u8,
        (color.b() as f32 * a).round() as u8,
        (255.0 * a).round() as u8,
    )
}

fn push_vertex(mesh: &mut egui::Mesh, pos: Pos2, color: Color32, cov: f32) -> u32 {
    let idx = mesh.vertices.len() as u32;
    mesh.vertices.push(egui::epaint::Vertex {
        pos,
        uv: egui::epaint::WHITE_UV,
        color: premul_color(color, cov),
    });
    idx
}

fn build_round_polyline_mesh(pts: &[Pos2], width: f32, feather: f32, color: Color32) -> egui::Mesh {
    let clean = clean_points(pts, false);
    let mut mesh = egui::Mesh::default();
    if clean.is_empty() {
        return mesh;
    }

    let r = (width * 0.5).max(0.25);
    let feather = feather.max(0.25);
    let r_in = (r - 0.5 * feather).max(0.0);
    let r_out = r + 0.5 * feather;
    let core_cov = if r < 0.5 * feather {
        (r / (0.5 * feather)).clamp(0.0, 1.0)
    } else {
        1.0
    };

    if clean.len() == 1 {
        let p = clean[0];
        const SEGS: usize = 16;
        let has_in = r_in > 1e-3;
        mesh.vertices.reserve(1 + SEGS * if has_in { 2 } else { 1 });
        mesh.indices.reserve(SEGS * if has_in { 9 } else { 3 });
        let center_idx = push_vertex(&mut mesh, p, color, core_cov);
        let mut out_ring = [0u32; SEGS];
        let mut in_ring = [0u32; SEGS];
        for i in 0..SEGS {
            let a = (i as f32 / SEGS as f32) * std::f32::consts::TAU;
            let dir = Vec2::new(a.cos(), a.sin());
            if has_in {
                in_ring[i] = push_vertex(&mut mesh, p + dir * r_in, color, core_cov);
            }
            out_ring[i] = push_vertex(&mut mesh, p + dir * r_out, color, 0.0);
        }
        for i in 0..SEGS {
            let next = (i + 1) % SEGS;
            if has_in {
                mesh.indices.extend_from_slice(&[
                    center_idx,
                    in_ring[i],
                    in_ring[next],
                    in_ring[i],
                    out_ring[i],
                    out_ring[next],
                    in_ring[i],
                    out_ring[next],
                    in_ring[next],
                ]);
            } else {
                mesh.indices
                    .extend_from_slice(&[center_idx, out_ring[i], out_ring[next]]);
            }
        }
        return mesh;
    }

    let n = clean.len();
    const CAP_SEGS: usize = 8;
    mesh.vertices.reserve(n * 4 + 2 + (CAP_SEGS - 1) * 4);
    mesh.indices.reserve((n - 1) * 18 + CAP_SEGS * 18);
    let seg_dirs: Vec<Vec2> = clean
        .windows(2)
        .map(|w| (w[1] - w[0]).normalized())
        .collect();

    struct SliceVerts {
        out_l: u32,
        in_l: u32,
        in_r: u32,
        out_r: u32,
    }

    let mut slices = Vec::with_capacity(n);
    for i in 0..n {
        let (n_dir, miter) = if i == 0 {
            let d = seg_dirs[0];
            (Vec2::new(-d.y, d.x), 1.0_f32)
        } else if i == n - 1 {
            let d = seg_dirs[n - 2];
            (Vec2::new(-d.y, d.x), 1.0_f32)
        } else {
            let d0 = seg_dirs[i - 1];
            let d1 = seg_dirs[i];
            let n0 = Vec2::new(-d0.y, d0.x);
            let n1 = Vec2::new(-d1.y, d1.x);
            let sum = n0 + n1;
            if sum.length_sq() < 1e-6 {
                (n0, 1.0_f32)
            } else {
                let u_m = sum.normalized();
                let dot = u_m.dot(n0).max(0.5);
                let miter = (1.0 / dot).min(1.5);
                (u_m, miter)
            }
        };

        let p = clean[i];
        let out_l = push_vertex(&mut mesh, p + n_dir * (r_out * miter), color, 0.0);
        let out_r = push_vertex(&mut mesh, p - n_dir * (r_out * miter), color, 0.0);
        let (in_l, in_r) = if r_in > 1e-3 {
            (
                push_vertex(&mut mesh, p + n_dir * (r_in * miter), color, core_cov),
                push_vertex(&mut mesh, p - n_dir * (r_in * miter), color, core_cov),
            )
        } else {
            let c = push_vertex(&mut mesh, p, color, core_cov);
            (c, c)
        };

        slices.push(SliceVerts {
            out_l,
            in_l,
            in_r,
            out_r,
        });
    }

    for w in slices.windows(2) {
        let a = &w[0];
        let b = &w[1];
        mesh.indices.extend_from_slice(&[
            a.out_l, a.in_l, b.in_l, a.out_l, b.in_l, b.out_l,
        ]);
        if r_in > 1e-3 {
            mesh.indices.extend_from_slice(&[
                a.in_l, a.in_r, b.in_r, a.in_l, b.in_r, b.in_l,
            ]);
        }
        mesh.indices.extend_from_slice(&[
            a.in_r, a.out_r, b.out_r, a.in_r, b.out_r, b.in_r,
        ]);
    }

    let mut emit_round_cap = |center: Pos2, base_n: Vec2, tangent: Vec2, start_in: u32, start_out: u32, end_in: u32, end_out: u32| {
        let c_vert = push_vertex(&mut mesh, center, color, core_cov);
        let mut cap_in = [0u32; CAP_SEGS + 1];
        let mut cap_out = [0u32; CAP_SEGS + 1];
        cap_in[0] = start_in;
        cap_out[0] = start_out;
        for k in 1..CAP_SEGS {
            let ang = std::f32::consts::PI * (k as f32 / CAP_SEGS as f32);
            let dir = base_n * ang.cos() + tangent * ang.sin();
            cap_in[k] = if r_in > 1e-3 {
                push_vertex(&mut mesh, center + dir * r_in, color, core_cov)
            } else {
                c_vert
            };
            cap_out[k] = push_vertex(&mut mesh, center + dir * r_out, color, 0.0);
        }
        cap_in[CAP_SEGS] = end_in;
        cap_out[CAP_SEGS] = end_out;

        for k in 0..CAP_SEGS {
            if r_in > 1e-3 {
                mesh.indices.extend_from_slice(&[
                    c_vert,
                    cap_in[k],
                    cap_in[k + 1],
                    cap_in[k],
                    cap_out[k],
                    cap_out[k + 1],
                    cap_in[k],
                    cap_out[k + 1],
                    cap_in[k + 1],
                ]);
            } else {
                mesh.indices
                    .extend_from_slice(&[c_vert, cap_out[k], cap_out[k + 1]]);
            }
        }
    };

    let d_start = seg_dirs[0];
    let n_start = Vec2::new(-d_start.y, d_start.x);
    emit_round_cap(
        clean[0],
        n_start,
        -d_start,
        slices[0].in_l,
        slices[0].out_l,
        slices[0].in_r,
        slices[0].out_r,
    );

    let d_end = seg_dirs[n - 2];
    let n_end = Vec2::new(-d_end.y, d_end.x);
    let last_slice = &slices[n - 1];
    emit_round_cap(
        clean[n - 1],
        -n_end,
        d_end,
        last_slice.in_r,
        last_slice.out_r,
        last_slice.in_l,
        last_slice.out_l,
    );

    mesh
}

fn stroke_round_polyline(
    p: &egui::Painter,
    pts: &[Pos2],
    width: f32,
    corner_radius: f32,
    color: Color32,
) {
    let rounded = if corner_radius > 0.05 && pts.len() >= 3 {
        round_corners(pts, corner_radius, false)
    } else {
        clean_points(pts, false)
    };
    if rounded.is_empty() {
        return;
    }
    let feather = (1.0 / p.ctx().pixels_per_point().max(1.0)).clamp(0.35, 1.0);
    let mesh = build_round_polyline_mesh(&rounded, width, feather, color);
    if !mesh.vertices.is_empty() && !mesh.indices.is_empty() {
        p.add(egui::Shape::mesh(mesh));
    }
}

fn stroke_round_segment(p: &egui::Painter, a: Pos2, b: Pos2, width: f32, color: Color32) {
    stroke_round_polyline(p, &[a, b], width, 0.0, color);
}

fn stroke_round_closed(
    p: &egui::Painter,
    pts: &[Pos2],
    width: f32,
    corner_radius: f32,
    color: Color32,
) {
    let rounded = round_corners(pts, corner_radius, true);
    if rounded.len() >= 3 {
        p.add(egui::Shape::closed_line(rounded, Stroke::new(width, color)));
    }
}

fn stroke_round_arc(
    p: &egui::Painter,
    center: Pos2,
    radius: f32,
    a0: f32,
    a1: f32,
    width: f32,
    color: Color32,
) {
    let steps = ((a1 - a0).abs() / 0.22).ceil().clamp(8.0, 32.0) as usize;
    let mut arc = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let a = a0 + (a1 - a0) * (i as f32 / steps as f32);
        arc.push(Pos2::new(
            center.x + radius * a.cos(),
            center.y + radius * a.sin(),
        ));
    }
    stroke_round_polyline(p, &arc, width, 0.0, color);
}

fn fill_rounded_convex(p: &egui::Painter, pts: &[Pos2], corner_radius: f32, color: Color32) {
    let rounded = round_corners(pts, corner_radius, true);
    if rounded.len() >= 3 {
        p.add(egui::Shape::convex_polygon(rounded, color, Stroke::NONE));
    }
}

pub fn draw_move_icon(p: &egui::Painter, r: Rect, c: Color32) {
    let g = IconGrid::new(r);
    let head = [
        g.pt(6.0, 3.6),
        g.pt(6.0, 18.6),
        g.pt(10.3, 14.3),
        g.pt(17.8, 12.6),
    ];
    let tail = [
        g.pt(10.0, 14.0),
        g.pt(13.1, 20.4),
        g.pt(15.6, 19.2),
        g.pt(12.2, 12.9),
    ];
    fill_rounded_convex(p, &head, 1.3 * g.u, c);
    fill_rounded_convex(p, &tail, 1.1 * g.u, c);
}

pub fn draw_pen_icon(p: &egui::Painter, r: Rect, c: Color32, dashed: bool) {
    let g = IconGrid::new(r);
    let outline = [
        g.pt(4.2, 17.4),
        g.pt(5.5, 12.2),
        g.pt(15.6, 3.1),
        g.pt(19.5, 7.0),
        g.pt(9.4, 16.2),
    ];
    stroke_round_closed(p, &outline, g.sw(1.9), 1.5 * g.u, c);
    stroke_round_segment(p, g.pt(13.5, 5.0), g.pt(17.4, 8.9), g.sw(1.7), c);
    p.circle_filled(g.pt(4.8, 16.8), 1.1 * g.u, c);

    let y = 20.4;
    let w = g.sw(2.0);
    if dashed {
        stroke_round_segment(p, g.pt(7.2, y), g.pt(9.6, y), w, c);
        stroke_round_segment(p, g.pt(12.2, y), g.pt(14.6, y), w, c);
        stroke_round_segment(p, g.pt(17.2, y), g.pt(19.6, y), w, c);
    } else {
        stroke_round_segment(p, g.pt(7.2, y), g.pt(19.6, y), w, c);
    }
}

/// Wide angled chisel-tip highlighter marker with solid/dashed underline.
pub fn draw_marker_icon(p: &egui::Painter, r: Rect, c: Color32, dashed: bool) {
    let g = IconGrid::new(r);

    let barrel = [
        g.pt(7.2, 12.4),
        g.pt(15.8, 3.8),
        g.pt(20.4, 8.4),
        g.pt(11.8, 17.0),
    ];
    fill_rounded_convex(
        p,
        &barrel,
        1.6 * g.u,
        crate::material::with_alpha(c, 205),
    );

    let tip = [
        g.pt(6.6, 13.0),
        g.pt(11.2, 17.6),
        g.pt(6.0, 20.2),
        g.pt(3.6, 18.4),
    ];
    fill_rounded_convex(p, &tip, 1.0 * g.u, c);

    let mark_col = crate::material::with_alpha(c, 195);
    let w = g.sw(3.0);
    let y = 20.2;
    if dashed {
        stroke_round_segment(p, g.pt(9.0, y), g.pt(13.0, y), w, mark_col);
        stroke_round_segment(p, g.pt(16.2, y), g.pt(20.2, y), w, mark_col);
    } else {
        stroke_round_segment(p, g.pt(9.0, y), g.pt(20.2, y), w, mark_col);
    }
}

pub fn draw_line_icon(p: &egui::Painter, r: Rect, c: Color32, dashed: bool) {
    let g = IconGrid::new(r);
    let a = g.pt(5.0, 19.0);
    let b = g.pt(19.0, 5.0);
    let w = g.sw(2.2);
    if dashed {
        let d = b - a;
        stroke_round_segment(p, a, a + d * 0.22, w, c);
        stroke_round_segment(p, a + d * 0.39, a + d * 0.61, w, c);
        stroke_round_segment(p, a + d * 0.78, b, w, c);
    } else {
        stroke_round_segment(p, a, b, w, c);
    }
    p.circle_filled(a, 2.4 * g.u, c);
    p.circle_filled(b, 2.4 * g.u, c);
}

pub fn draw_arrow_icon(p: &egui::Painter, r: Rect, c: Color32, dashed: bool) {
    let g = IconGrid::new(r);
    let a = g.pt(4.5, 19.5);
    let b = g.pt(19.0, 5.0);
    let w = g.sw(2.2);
    if dashed {
        let d = b - a;
        stroke_round_segment(p, a, a + d * 0.24, w, c);
        stroke_round_segment(p, a + d * 0.44, a + d * 0.68, w, c);
        stroke_round_segment(p, a + d * 0.84, b, w, c);
    } else {
        stroke_round_segment(p, a, b, w, c);
    }
    stroke_round_polyline(
        p,
        &[g.pt(11.5, 5.0), b, g.pt(19.0, 12.5)],
        w,
        1.4 * g.u,
        c,
    );
}

pub fn draw_text_icon(p: &egui::Painter, r: Rect, c: Color32) {
    let g = IconGrid::new(r);
    let w = g.sw(2.3);
    stroke_round_polyline(
        p,
        &[g.pt(5.0, 8.0), g.pt(5.0, 5.0), g.pt(19.0, 5.0), g.pt(19.0, 8.0)],
        w,
        1.4 * g.u,
        c,
    );
    stroke_round_segment(p, g.pt(12.0, 5.5), g.pt(12.0, 19.0), w, c);
    stroke_round_segment(p, g.pt(8.5, 19.0), g.pt(15.5, 19.0), g.sw(2.1), c);
}

pub fn draw_ellipse_icon(p: &egui::Painter, r: Rect, c: Color32, filled: bool) {
    let g = IconGrid::new(r);
    let radius = 8.2 * g.u;
    if filled {
        p.circle_filled(r.center(), radius, c);
    } else {
        p.circle_stroke(r.center(), radius, Stroke::new(g.sw(2.2), c));
    }
}

pub fn draw_rect_icon(p: &egui::Painter, r: Rect, c: Color32, filled: bool) {
    let g = IconGrid::new(r);
    let box_rect = Rect::from_min_max(g.pt(4.0, 4.0), g.pt(20.0, 20.0));
    let cr = 3.8 * g.u;
    if filled {
        p.rect_filled(box_rect, cr, c);
    } else {
        p.rect_stroke(box_rect, cr, Stroke::new(g.sw(2.2), c), egui::StrokeKind::Middle);
    }
}

pub fn draw_step_icon(p: &egui::Painter, r: Rect, c: Color32) {
    let g = IconGrid::new(r);
    let rad = 8.8 * g.u;
    p.circle_stroke(r.center(), rad, Stroke::new(g.sw(2.1), c));
    let sw = g.sw(2.0);
    stroke_round_segment(p, g.pt(12.2, 7.6), g.pt(12.2, 16.4), sw, c);
    stroke_round_segment(p, g.pt(9.8, 9.6), g.pt(12.2, 7.6), sw, c);
    stroke_round_segment(p, g.pt(9.8, 16.4), g.pt(14.6, 16.4), sw, c);
}

/// Google Material `blur_on` style tapered dot grid, or mosaic grid when `pixelate` is true.
pub fn draw_blur_icon(p: &egui::Painter, r: Rect, c: Color32, pixelate: bool) {
    let g = IconGrid::new(r);
    if pixelate {
        let cell = 5.4 * g.u;
        let sz = Vec2::splat(4.3 * g.u);
        let cr = 1.4 * g.u;
        let cx = r.center().x;
        let cy = r.center().y;
        for dy in [-1.0_f32, 0.0, 1.0] {
            for dx in [-1.0_f32, 0.0, 1.0] {
                let alpha = if ((dx + dy).abs() as i32) % 2 == 0 {
                    240
                } else {
                    135
                };
                let center = Pos2::new(cx + dx * cell, cy + dy * cell);
                p.rect_filled(
                    Rect::from_center_size(center, sz),
                    cr,
                    crate::material::with_alpha(c, alpha),
                );
            }
        }
        return;
    }

    let step = 5.6 * g.u;
    let cx = r.center().x;
    let cy = r.center().y;
    for dy in [-1.0_f32, 0.0, 1.0] {
        for dx in [-1.0_f32, 0.0, 1.0] {
            let dist = dx.abs() + dy.abs();
            let rad = if dist == 0.0 {
                2.5 * g.u
            } else if dist == 1.0 {
                2.0 * g.u
            } else {
                1.4 * g.u
            };
            let alpha = if dist == 0.0 {
                255
            } else if dist == 1.0 {
                205
            } else {
                135
            };
            p.circle_filled(
                Pos2::new(cx + dx * step, cy + dy * step),
                rad,
                crate::material::with_alpha(c, alpha),
            );
        }
    }
}

/// Text recognition / Live Text selection icon: corner scan brackets with text lines.
pub fn draw_ocr_icon(p: &egui::Painter, r: Rect, c: Color32) {
    let g = IconGrid::new(r);
    let sw = g.sw(2.0);
    let corner = 4.0_f32;
    let lo = 4.2_f32;
    let hi = 19.8_f32;
    // Top-left, top-right, bottom-left, bottom-right brackets
    for (cx, cy, dx, dy) in [
        (lo, lo, 1.0, 1.0),
        (hi, lo, -1.0, 1.0),
        (lo, hi, 1.0, -1.0),
        (hi, hi, -1.0, -1.0),
    ] {
        stroke_round_segment(p, g.pt(cx, cy), g.pt(cx + dx * corner, cy), sw, c);
        stroke_round_segment(p, g.pt(cx, cy), g.pt(cx, cy + dy * corner), sw, c);
    }
    // Inner text lines
    let lsw = g.sw(1.85);
    stroke_round_segment(p, g.pt(8.0, 9.2), g.pt(16.0, 9.2), lsw, c);
    stroke_round_segment(p, g.pt(8.0, 12.2), g.pt(16.0, 12.2), lsw, c);
    stroke_round_segment(p, g.pt(8.0, 15.2), g.pt(13.2, 15.2), lsw, c);
}

fn draw_history_arrow_icon(p: &egui::Painter, r: Rect, c: Color32, mirrored: bool) {
    let g = IconGrid::new(r);
    let w = g.sw(2.2);
    let gx = |x: f32| if mirrored { 24.0 - x } else { x };
    let mut curve = Vec::with_capacity(16);
    curve.push(g.pt(gx(5.0), 8.5));
    curve.push(g.pt(gx(14.5), 8.5));
    let arc_cx = 14.5_f32;
    let arc_cy = 13.75_f32;
    let arc_r = 5.25_f32;
    for i in 1..12 {
        let a = if mirrored {
            -std::f32::consts::FRAC_PI_2 - std::f32::consts::PI * (i as f32 / 12.0)
        } else {
            -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * (i as f32 / 12.0)
        };
        let cx = if mirrored { 24.0 - arc_cx } else { arc_cx };
        curve.push(g.pt(cx + arc_r * a.cos(), arc_cy + arc_r * a.sin()));
    }
    curve.push(g.pt(gx(14.5), 19.0));
    curve.push(g.pt(gx(10.0), 19.0));

    stroke_round_polyline(p, &curve, w, 0.0, c);
    stroke_round_polyline(
        p,
        &[g.pt(gx(9.2), 4.3), g.pt(gx(5.0), 8.5), g.pt(gx(9.2), 12.7)],
        w,
        1.2 * g.u,
        c,
    );
}

/// Smooth Material `undo` curved arrow.
pub fn draw_undo_icon(p: &egui::Painter, r: Rect, c: Color32) {
    draw_history_arrow_icon(p, r, c, false);
}

/// Smooth Material `redo` curved arrow (exact horizontal mirror of undo).
pub fn draw_redo_icon(p: &egui::Painter, r: Rect, c: Color32) {
    draw_history_arrow_icon(p, r, c, true);
}

/// Material `content_copy` icon.
pub fn draw_copy_icon(p: &egui::Painter, r: Rect, c: Color32) {
    let g = IconGrid::new(r);
    let back = Rect::from_min_max(g.pt(4.0, 3.2), g.pt(15.6, 16.6));
    let front = Rect::from_min_max(g.pt(8.4, 7.4), g.pt(20.0, 20.8));
    let cr = 2.8 * g.u;
    p.rect_stroke(
        back,
        cr,
        Stroke::new(g.sw(1.8), crate::material::with_alpha(c, 180)),
        egui::StrokeKind::Middle,
    );
    p.rect_filled(front, cr, crate::material::with_alpha(c, 50));
    p.rect_stroke(front, cr, Stroke::new(g.sw(1.9), c), egui::StrokeKind::Middle);
}

/// Material `download` / save-to-desktop icon.
pub fn draw_save_icon(p: &egui::Painter, r: Rect, c: Color32) {
    let g = IconGrid::new(r);
    let w = g.sw(2.1);
    stroke_round_segment(p, g.pt(12.0, 4.0), g.pt(12.0, 15.0), w, c);
    stroke_round_polyline(
        p,
        &[g.pt(7.5, 10.8), g.pt(12.0, 15.3), g.pt(16.5, 10.8)],
        w,
        1.3 * g.u,
        c,
    );
    stroke_round_polyline(
        p,
        &[
            g.pt(4.5, 15.5),
            g.pt(4.5, 19.5),
            g.pt(19.5, 19.5),
            g.pt(19.5, 15.5),
        ],
        w,
        2.4 * g.u,
        c,
    );
}

pub fn draw_close_icon(p: &egui::Painter, r: Rect, c: Color32) {
    let g = IconGrid::new(r);
    let w = g.sw(2.2);
    stroke_round_segment(p, g.pt(6.0, 6.0), g.pt(18.0, 18.0), w, c);
    stroke_round_segment(p, g.pt(18.0, 6.0), g.pt(6.0, 18.0), w, c);
}

pub fn draw_tray_fullscreen_icon(p: &egui::Painter, r: Rect, c: Color32) {
    let g = IconGrid::new(r);
    let w = g.sw(2.2);
    let cr = 2.6 * g.u;
    stroke_round_polyline(p, &[g.pt(3.5, 8.5), g.pt(3.5, 3.5), g.pt(8.5, 3.5)], w, cr, c);
    stroke_round_polyline(p, &[g.pt(15.5, 3.5), g.pt(20.5, 3.5), g.pt(20.5, 8.5)], w, cr, c);
    stroke_round_polyline(p, &[g.pt(3.5, 15.5), g.pt(3.5, 20.5), g.pt(8.5, 20.5)], w, cr, c);
    stroke_round_polyline(p, &[g.pt(15.5, 20.5), g.pt(20.5, 20.5), g.pt(20.5, 15.5)], w, cr, c);
}

pub fn draw_tray_area_icon(p: &egui::Painter, r: Rect, c: Color32) {
    let g = IconGrid::new(r);
    let w = g.sw(2.1);
    let cr = 2.4 * g.u;
    stroke_round_polyline(p, &[g.pt(3.5, 7.2), g.pt(3.5, 3.5), g.pt(7.2, 3.5)], w, cr, c);
    stroke_round_polyline(p, &[g.pt(16.8, 3.5), g.pt(20.5, 3.5), g.pt(20.5, 7.2)], w, cr, c);
    stroke_round_polyline(p, &[g.pt(3.5, 16.8), g.pt(3.5, 20.5), g.pt(7.2, 20.5)], w, cr, c);
    stroke_round_polyline(p, &[g.pt(16.8, 20.5), g.pt(20.5, 20.5), g.pt(20.5, 16.8)], w, cr, c);

    stroke_round_segment(p, g.pt(10.7, 3.5), g.pt(13.3, 3.5), w, c);
    stroke_round_segment(p, g.pt(10.7, 20.5), g.pt(13.3, 20.5), w, c);
    stroke_round_segment(p, g.pt(3.5, 10.7), g.pt(3.5, 13.3), w, c);
    stroke_round_segment(p, g.pt(20.5, 10.7), g.pt(20.5, 13.3), w, c);

    stroke_round_segment(p, g.pt(9.0, 12.0), g.pt(15.0, 12.0), w, c);
    stroke_round_segment(p, g.pt(12.0, 9.0), g.pt(12.0, 15.0), w, c);
}

pub fn draw_tray_window_icon(p: &egui::Painter, r: Rect, c: Color32) {
    let g = IconGrid::new(r);
    let win_r = Rect::from_min_max(g.pt(3.0, 4.0), g.pt(21.0, 20.0));
    p.rect_stroke(win_r, 3.4 * g.u, Stroke::new(g.sw(2.1), c), egui::StrokeKind::Middle);
    stroke_round_segment(p, g.pt(3.5, 9.0), g.pt(20.5, 9.0), g.sw(1.8), c);
    p.circle_filled(g.pt(6.4, 6.5), 1.05 * g.u, c);
    p.circle_filled(g.pt(9.4, 6.5), 1.05 * g.u, c);
}

pub fn draw_tray_live_draw_icon(p: &egui::Painter, r: Rect, c: Color32) {
    let g = IconGrid::new(r);
    let outline = [
        g.pt(4.0, 20.0),
        g.pt(5.4, 14.4),
        g.pt(15.8, 4.0),
        g.pt(20.0, 8.2),
        g.pt(9.6, 18.6),
    ];
    stroke_round_closed(p, &outline, g.sw(2.1), 1.6 * g.u, c);
    stroke_round_segment(p, g.pt(13.5, 6.3), g.pt(17.7, 10.5), g.sw(1.9), c);
}

pub fn draw_tray_folder_icon(p: &egui::Painter, r: Rect, c: Color32) {
    let g = IconGrid::new(r);
    let pts = [
        g.pt(3.0, 19.0),
        g.pt(3.0, 5.5),
        g.pt(9.8, 5.5),
        g.pt(12.0, 8.2),
        g.pt(21.0, 8.2),
        g.pt(21.0, 19.0),
    ];
    stroke_round_closed(p, &pts, g.sw(2.1), 2.4 * g.u, c);
}

pub fn draw_tray_settings_icon(p: &egui::Painter, r: Rect, c: Color32) {
    let g = IconGrid::new(r);
    let center = g.pt(12.0, 12.0);
    p.circle_stroke(center, 6.2 * g.u, Stroke::new(g.sw(2.1), c));
    p.circle_stroke(center, 2.4 * g.u, Stroke::new(g.sw(2.0), c));

    let tooth_w = g.sw(2.4);
    for i in 0..8 {
        let a = (i as f32 / 8.0) * std::f32::consts::TAU;
        let dir = Vec2::new(a.cos(), a.sin());
        let p0 = center + dir * (6.4 * g.u);
        let p1 = center + dir * (8.8 * g.u);
        stroke_round_segment(p, p0, p1, tooth_w, c);
    }
}

pub fn draw_tray_update_icon(p: &egui::Painter, r: Rect, c: Color32) {
    let g = IconGrid::new(r);
    let center = g.pt(12.0, 12.0);
    let rad = 7.5 * g.u;
    let w = g.sw(2.1);

    let a_start = 45.0_f32.to_radians();
    let a_head = -40.0_f32.to_radians();
    let a_end = a_head + std::f32::consts::TAU;
    stroke_round_arc(p, center, rad, a_start, a_end, w, c);

    // Geometrically tangent-aligned chevron at the leading tip (a_head, clockwise sweep)
    let tip = center + Vec2::new(a_head.cos(), a_head.sin()) * rad;
    let tan = Vec2::new(-a_head.sin(), a_head.cos()).normalized();
    let rad_v = Vec2::new(a_head.cos(), a_head.sin()).normalized();
    let wing_len = 4.2 * g.u;
    let wing_ang = 42.0_f32.to_radians();
    let c_w = wing_ang.cos();
    let s_w = wing_ang.sin();
    let back = -tan;
    let wing_1 = tip + (back * c_w + rad_v * s_w) * wing_len;
    let wing_2 = tip + (back * c_w - rad_v * s_w) * wing_len;
    stroke_round_polyline(p, &[wing_1, tip, wing_2], w, 1.1 * g.u, c);
}

fn draw_power_icon(p: &egui::Painter, r: Rect, c: Color32, stroke_px: f32, a0_deg: f32, a1_deg: f32, stem_top: f32) {
    let g = IconGrid::new(r);
    let center = g.pt(12.0, 12.6);
    let rad = 7.2 * g.u;
    let w = g.sw(stroke_px);
    stroke_round_arc(p, center, rad, a0_deg.to_radians(), a1_deg.to_radians(), w, c);
    stroke_round_segment(p, g.pt(12.0, stem_top), g.pt(12.0, 11.4), w, c);
}

pub fn draw_tray_quit_icon(p: &egui::Painter, r: Rect, c: Color32) {
    draw_power_icon(p, r, c, 2.2, -50.0, 230.0, 3.6);
}

pub fn draw_settings_lang_icon(p: &egui::Painter, r: Rect, c: Color32) {
    let g = IconGrid::new(r);
    let center = g.pt(12.0, 12.0);
    let rad = 8.2 * g.u;
    p.circle_stroke(center, rad, Stroke::new(g.sw(2.0), c));
    stroke_round_segment(p, g.pt(4.0, 12.0), g.pt(20.0, 12.0), g.sw(1.6), c);

    let rx = 3.8 * g.u;
    let ry = 8.2 * g.u;
    let mut meridian = Vec::with_capacity(24);
    for i in 0..24 {
        let a = (i as f32 / 24.0) * std::f32::consts::TAU;
        meridian.push(Pos2::new(center.x + rx * a.cos(), center.y + ry * a.sin()));
    }
    stroke_round_closed(p, &meridian, g.sw(1.6), 0.0, c);
}

/// Clean Material-style translate icon (glyph badge + Latin A mark).
pub fn draw_settings_translate_icon(p: &egui::Painter, r: Rect, c: Color32) {
    let g = IconGrid::new(r);
    let sw = g.sw(1.85);
    // Stylized translation glyph (left/top)
    stroke_round_segment(p, g.pt(4.0, 6.2), g.pt(12.2, 6.2), sw, c);
    stroke_round_segment(p, g.pt(8.1, 3.8), g.pt(8.1, 6.2), sw, c);
    stroke_round_polyline(p, &[g.pt(10.8, 6.2), g.pt(8.4, 11.2), g.pt(4.8, 14.0)], g.sw(1.75), 1.5 * g.u, c);
    stroke_round_polyline(p, &[g.pt(5.8, 8.8), g.pt(8.3, 11.3), g.pt(11.0, 13.4)], g.sw(1.75), 1.2 * g.u, c);
    // Stylized "A" (right/bottom)
    stroke_round_polyline(p, &[g.pt(11.6, 20.0), g.pt(15.6, 10.6), g.pt(19.6, 20.0)], sw, 0.8 * g.u, c);
    stroke_round_segment(p, g.pt(13.0, 17.0), g.pt(18.2, 17.0), g.sw(1.7), c);
}

pub fn draw_settings_layout_icon(p: &egui::Painter, r: Rect, c: Color32) {
    let g = IconGrid::new(r);
    let frame = Rect::from_min_max(g.pt(3.0, 4.0), g.pt(21.0, 20.0));
    p.rect_stroke(frame, 3.4 * g.u, Stroke::new(g.sw(2.0), c), egui::StrokeKind::Middle);

    let dock = Rect::from_min_max(g.pt(6.0, 13.5), g.pt(18.0, 17.5));
    let dock_bg = crate::material::with_alpha(c, ((c.a() as f32) * 0.35).round() as u8);
    p.rect_filled(dock, 2.0 * g.u, dock_bg);

    for x in [8.5_f32, 12.0, 15.5] {
        p.circle_filled(g.pt(x, 15.5), 1.05 * g.u, c);
    }
}

pub fn draw_settings_bg_icon(p: &egui::Painter, r: Rect, c: Color32) {
    let g = IconGrid::new(r);
    let back = Rect::from_min_max(g.pt(3.5, 3.5), g.pt(14.5, 14.5));
    let front = Rect::from_min_max(g.pt(9.5, 9.5), g.pt(20.5, 20.5));
    let cr = 3.0 * g.u;
    let soft_a = ((c.a() as f32) * 0.65).round() as u8;
    p.rect_stroke(
        back,
        cr,
        Stroke::new(g.sw(1.8), crate::material::with_alpha(c, soft_a)),
        egui::StrokeKind::Middle,
    );
    p.rect_filled(front, cr, crate::material::with_alpha(c, 65));
    p.rect_stroke(front, cr, Stroke::new(g.sw(2.0), c), egui::StrokeKind::Middle);
}

pub fn draw_settings_accent_icon(p: &egui::Painter, r: Rect, c: Color32) {
    let g = IconGrid::new(r);
    let center = g.pt(12.0, 12.0);
    p.circle_stroke(center, 8.0 * g.u, Stroke::new(g.sw(2.1), c));
    p.circle_filled(center, 4.0 * g.u, c);
}

pub fn draw_settings_angle_icon(p: &egui::Painter, r: Rect, c: Color32) {
    let g = IconGrid::new(r);
    let up = g.pt(15.0, 5.2);
    let vertex = g.pt(4.5, 19.0);
    let right = g.pt(19.5, 19.0);
    stroke_round_polyline(p, &[up, vertex, right], g.sw(2.1), 2.0 * g.u, c);

    let a_end = (up - vertex).y.atan2((up - vertex).x);
    stroke_round_arc(p, vertex, 7.8 * g.u, 0.0, a_end, g.sw(1.8), c);
}

pub fn draw_settings_startup_icon(p: &egui::Painter, r: Rect, c: Color32) {
    draw_power_icon(p, r, c, 2.0, -52.0, 232.0, 3.8);
}

pub fn draw_settings_format_icon(p: &egui::Painter, r: Rect, c: Color32) {
    let g = IconGrid::new(r);
    let frame = Rect::from_min_max(g.pt(3.2, 4.2), g.pt(20.8, 19.8));
    p.rect_stroke(frame, 3.0 * g.u, Stroke::new(g.sw(2.0), c), egui::StrokeKind::Middle);
    p.circle_filled(g.pt(8.4, 9.2), 1.4 * g.u, c);
    stroke_round_polyline(
        p,
        &[g.pt(5.5, 17.0), g.pt(10.5, 12.2), g.pt(14.0, 15.4), g.pt(16.4, 13.0), g.pt(18.6, 17.0)],
        g.sw(1.8),
        1.0 * g.u,
        c,
    );
}

pub fn draw_ruler_icon(p: &egui::Painter, r: Rect, c: Color32, calibrate_mode: bool) {
    let g = IconGrid::new(r);
    if calibrate_mode {
        // Calibration visual: thin diagonal line with crisp '+' crosshairs at both endpoints
        let a = g.pt(5.8, 18.2);
        let b = g.pt(18.2, 5.8);
        let sw = g.sw(1.8);
        stroke_round_segment(p, a, b, sw, c);
        let arm = 2.6 * g.u;
        for pt in [a, b] {
            stroke_round_segment(p, Pos2::new(pt.x - arm, pt.y), Pos2::new(pt.x + arm, pt.y), sw, c);
            stroke_round_segment(p, Pos2::new(pt.x, pt.y - arm), Pos2::new(pt.x, pt.y + arm), sw, c);
        }
        return;
    }
    let body = [
        g.pt(15.6, 3.6),
        g.pt(20.4, 8.4),
        g.pt(8.4, 20.4),
        g.pt(3.6, 15.6),
    ];
    stroke_round_closed(p, &body, g.sw(1.9), 1.6 * g.u, c);
    let tick_sw = g.sw(1.7);
    stroke_round_segment(p, g.pt(12.6, 6.6), g.pt(14.8, 8.8), tick_sw, c);
    stroke_round_segment(p, g.pt(9.6, 9.6), g.pt(12.2, 12.2), tick_sw, c);
    stroke_round_segment(p, g.pt(6.6, 12.6), g.pt(8.8, 14.8), tick_sw, c);
}

pub fn draw_settings_ruler_icon(p: &egui::Painter, r: Rect, c: Color32) {
    draw_ruler_icon(p, r, c, false);
}

pub fn draw_settings_decimals_icon(p: &egui::Painter, r: Rect, c: Color32) {
    let g = IconGrid::new(r);
    // Crisp ".00" decimal precision vector glyph
    p.circle_filled(g.pt(4.5, 16.5), 1.5 * g.u, c);
    let sw = g.sw(1.9);
    let z1 = Rect::from_min_max(g.pt(8.2, 7.2), g.pt(13.2, 17.2));
    let z2 = Rect::from_min_max(g.pt(15.2, 7.2), g.pt(20.2, 17.2));
    p.rect_stroke(z1, 2.4 * g.u, Stroke::new(sw, c), egui::StrokeKind::Middle);
    p.rect_stroke(z2, 2.4 * g.u, Stroke::new(sw, c), egui::StrokeKind::Middle);
}

pub fn draw_sun_icon(p: &egui::Painter, r: Rect, c: Color32, filled: bool) {
    let g = IconGrid::new(r);
    let center = g.pt(12.0, 12.0);
    if filled {
        p.circle_filled(center, 4.2 * g.u, c);
    } else {
        p.circle_stroke(center, 3.8 * g.u, Stroke::new(g.sw(1.8), c));
    }
    let sw = g.sw(1.9);
    let r_in = 6.3 * g.u;
    let r_out = 8.8 * g.u;
    for i in 0..8 {
        let a = (i as f32) * std::f32::consts::FRAC_PI_4;
        let dir = Vec2::new(a.cos(), a.sin());
        stroke_round_segment(p, center + dir * r_in, center + dir * r_out, sw, c);
    }
}

pub fn draw_moon_icon(p: &egui::Painter, r: Rect, c: Color32, filled: bool) {
    let g = IconGrid::new(r);
    let c1 = g.pt(12.0, 12.2);
    let r1 = 7.4 * g.u;
    let c2 = g.pt(15.8, 9.0);
    let r2 = 6.2 * g.u;

    let diff = c2 - c1;
    let d = diff.length();
    if d <= 1e-4 || d >= r1 + r2 || d <= (r1 - r2).abs() {
        if filled {
            p.circle_filled(c1, r1, c);
        } else {
            p.circle_stroke(c1, r1, Stroke::new(g.sw(1.8), c));
        }
        return;
    }

    let a = (r1 * r1 - r2 * r2 + d * d) / (2.0 * d);
    let h = (r1 * r1 - a * a).max(0.0).sqrt();
    let dir = diff / d;
    let perp = Vec2::new(-dir.y, dir.x);
    let mid = c1 + dir * a;
    let p1 = mid + perp * h;
    let p2 = mid - perp * h;

    fn sample_arc_vec(
        center: Pos2,
        rad: f32,
        start: Pos2,
        end: Pos2,
        segs: usize,
        keep_long: impl Fn(Pos2) -> bool,
    ) -> Vec<Pos2> {
        let a0 = (start.y - center.y).atan2(start.x - center.x);
        let a1 = (end.y - center.y).atan2(end.x - center.x);
        let mut da = (a1 - a0).rem_euclid(std::f32::consts::TAU);
        let mid_ccw = Pos2::new(
            center.x + rad * (a0 + da * 0.5).cos(),
            center.y + rad * (a0 + da * 0.5).sin(),
        );
        if !keep_long(mid_ccw) {
            da -= std::f32::consts::TAU;
        }
        let mut out = Vec::with_capacity(segs + 1);
        for i in 0..=segs {
            let t = i as f32 / segs as f32;
            let ang = a0 + da * t;
            out.push(Pos2::new(
                center.x + rad * ang.cos(),
                center.y + rad * ang.sin(),
            ));
        }
        out
    }

    const SEGS: usize = 20;
    let outer_pts = sample_arc_vec(c1, r1, p1, p2, SEGS, |m| (m - c2).length() > r2);
    let inner_pts = sample_arc_vec(c2, r2, p1, p2, SEGS, |m| (m - c1).length() < r1);

    let mut outline_pts = Vec::with_capacity(SEGS * 2 + 2);
    outline_pts.extend_from_slice(&outer_pts);
    for &pt in inner_pts.iter().rev().skip(1) {
        outline_pts.push(pt);
    }
    outline_pts.pop();

    if filled {
        let mut mesh = egui::Mesh::default();
        mesh.vertices.reserve((SEGS + 1) * 2);
        mesh.indices.reserve(SEGS * 6);
        for i in 0..=SEGS {
            mesh.colored_vertex(outer_pts[i], c);
            mesh.colored_vertex(inner_pts[i], c);
            if i < SEGS {
                let b = (i * 2) as u32;
                mesh.indices.extend_from_slice(&[b, b + 1, b + 2, b + 1, b + 3, b + 2]);
            }
        }
        p.add(egui::Shape::mesh(mesh));
        stroke_round_closed(p, &outline_pts, g.sw(0.9), 0.25 * g.u, c);
    } else {
        stroke_round_closed(p, &outline_pts, g.sw(1.8), 0.3 * g.u, c);
    }
}

/// Crisp small right arrow (`→`) vector icon for language direction labels.
pub fn draw_arrow_right_small_icon(p: &egui::Painter, r: Rect, c: Color32) {
    let g = IconGrid::new(r);
    let sw = g.sw(2.1);
    stroke_round_segment(p, g.pt(4.5, 12.0), g.pt(19.0, 12.0), sw, c);
    stroke_round_polyline(
        p,
        &[g.pt(14.2, 7.2), g.pt(19.0, 12.0), g.pt(14.2, 16.8)],
        sw,
        1.0 * g.u,
        c,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_corners_smooths_right_angle_and_preserves_endpoints() {
        let pts = [Pos2::new(0.0, 10.0), Pos2::new(0.0, 0.0), Pos2::new(10.0, 0.0)];
        let open = round_corners(&pts, 3.0, false);
        assert!(open.len() > 3);
        assert_eq!(open.first().copied(), Some(pts[0]));
        assert_eq!(open.last().copied(), Some(pts[2]));
        // Rounded arc pulls inward away from the sharp (0, 0) corner
        let min_dist_to_corner = open
            .iter()
            .map(|p| p.distance(pts[1]))
            .fold(f32::INFINITY, f32::min);
        assert!(min_dist_to_corner > 0.5 && min_dist_to_corner < 3.0);

        let sq = [
            Pos2::new(0.0, 0.0),
            Pos2::new(10.0, 0.0),
            Pos2::new(10.0, 10.0),
            Pos2::new(0.0, 10.0),
        ];
        let closed = round_corners(&sq, 2.5, true);
        assert_eq!(closed.len(), 28);
    }

    #[test]
    fn build_round_polyline_mesh_produces_valid_geometry_and_caps() {
        let pts = [Pos2::new(2.0, 2.0), Pos2::new(10.0, 2.0), Pos2::new(10.0, 10.0)];
        let mesh = build_round_polyline_mesh(
            &pts,
            2.2,
            0.8,
            Color32::from_rgba_unmultiplied(120, 200, 240, 175),
        );
        assert!(mesh.vertices.len() >= 20);
        assert!(!mesh.indices.is_empty());
        assert_eq!(mesh.indices.len() % 3, 0);
        let max_idx = mesh.indices.iter().copied().max().unwrap_or(0) as usize;
        assert!(max_idx < mesh.vertices.len());
        for v in &mesh.vertices {
            assert!(v.pos.x.is_finite() && v.pos.y.is_finite());
        }
        // Single-point cap fallback produces a complete anti-aliased disc
        let dot = build_round_polyline_mesh(&[Pos2::new(5.0, 5.0)], 3.0, 0.8, Color32::WHITE);
        assert!(dot.vertices.len() >= 17);
        assert_eq!(dot.indices.len() % 3, 0);
    }
}
