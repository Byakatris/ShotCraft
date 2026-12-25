use std::f32::consts::FRAC_PI_2;

use egui::epaint::{Mesh, Vertex};
use egui::{Color32, Pos2, Rect, Response, Sense, Stroke, TextureId, Ui, Vec2};

use super::spring::{
    button_press_hold, morph_radius, spring_animate, spring_reset, spring_scale,
    spring_stretch_scale,
};
use super::theme::{
    COLOR_STOPS, ThemeColors, lerp_color, luminance, safe_clamp01, sample_stops, with_alpha,
};
use crate::icons::{draw_moon_icon, draw_sun_icon};

const COLOR_PRESETS: [f32; 10] = [0.00, 0.12, 0.22, 0.34, 0.46, 0.56, 0.70, 0.80, 0.88, 1.00];
const SIZE_PRESETS: [f32; 5] = [2.0, 5.0, 10.0, 15.0, 20.0];
const SIZE_PRESET_LABELS: [&str; 5] = ["2 px", "5 px", "10 px", "15 px", "20 px"];

/// Draw a rounded-rectangle textured mesh with explicit global UV rect mapping onto `local_rect`
/// and per-corner radii `[top_left, top_right, bottom_right, bottom_left]`.
pub fn draw_rounded_texture_uv_corners(
    painter: &egui::Painter,
    tex_id: TextureId,
    virtual_size: Vec2,
    global_rect: Rect,
    local_rect: Rect,
    radii: [f32; 4],
    tint: Color32,
) {
    if local_rect.width() <= 0.5 || local_rect.height() <= 0.5 {
        return;
    }
    let vw = virtual_size.x.max(1.0);
    let vh = virtual_size.y.max(1.0);
    let max_r = (local_rect.width() * 0.5).min(local_rect.height() * 0.5);
    let [r_tl, r_tr, r_br, r_bl] = radii.map(|r| r.min(max_r).max(0.0));
    let mut perimeter = Vec::with_capacity(32);
    if r_tl < 0.5 && r_tr < 0.5 && r_br < 0.5 && r_bl < 0.5 {
        perimeter.push(local_rect.left_top());
        perimeter.push(local_rect.right_top());
        perimeter.push(local_rect.right_bottom());
        perimeter.push(local_rect.left_bottom());
    } else {
        let segs = 7;
        let corners = [
            (
                r_tr,
                Pos2::new(local_rect.right() - r_tr, local_rect.top() + r_tr),
                -FRAC_PI_2,
                0.0,
                local_rect.right_top(),
            ),
            (
                r_br,
                Pos2::new(local_rect.right() - r_br, local_rect.bottom() - r_br),
                0.0,
                FRAC_PI_2,
                local_rect.right_bottom(),
            ),
            (
                r_bl,
                Pos2::new(local_rect.left() + r_bl, local_rect.bottom() - r_bl),
                FRAC_PI_2,
                std::f32::consts::PI,
                local_rect.left_bottom(),
            ),
            (
                r_tl,
                Pos2::new(local_rect.left() + r_tl, local_rect.top() + r_tl),
                std::f32::consts::PI,
                std::f32::consts::PI + FRAC_PI_2,
                local_rect.left_top(),
            ),
        ];
        for (r, center, a0, a1, sharp_pt) in corners {
            if r < 0.5 {
                perimeter.push(sharp_pt);
            } else {
                for i in 0..=segs {
                    let t = i as f32 / segs as f32;
                    let a = a0 + (a1 - a0) * t;
                    perimeter.push(Pos2::new(center.x + r * a.cos(), center.y + r * a.sin()));
                }
            }
        }
    }

    let mut mesh = Mesh::with_texture(tex_id);
    mesh.vertices.reserve(perimeter.len() + 1);
    mesh.indices.reserve(perimeter.len() * 3);
    let offset = global_rect.min - local_rect.min;
    let uv_of = |lp: Pos2| -> Pos2 {
        let gp = lp + offset;
        Pos2::new(safe_clamp01(gp.x / vw), safe_clamp01(gp.y / vh))
    };

    let center = local_rect.center();
    mesh.vertices.push(Vertex {
        pos: center,
        uv: uv_of(center),
        color: tint,
    });
    for &p in &perimeter {
        mesh.vertices.push(Vertex {
            pos: p,
            uv: uv_of(p),
            color: tint,
        });
    }
    let n = perimeter.len() as u32;
    for i in 0..n {
        let next = (i + 1) % n;
        mesh.indices.push(0);
        mesh.indices.push(1 + i);
        mesh.indices.push(1 + next);
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// Draw a rounded-rectangle textured mesh with explicit global UV rect mapping onto `local_rect`.
pub fn draw_rounded_texture_uv(
    painter: &egui::Painter,
    tex_id: TextureId,
    virtual_size: Vec2,
    global_rect: Rect,
    local_rect: Rect,
    radius: f32,
    tint: Color32,
) {
    draw_rounded_texture_uv_corners(
        painter,
        tex_id,
        virtual_size,
        global_rect,
        local_rect,
        [radius; 4],
        tint,
    );
}

pub fn draw_m3_panel(painter: &egui::Painter, rect: Rect, radius: f32, theme: &ThemeColors) {
    let cr = egui::CornerRadius::same(radius.round().clamp(0.0, 255.0) as u8);
    let (amb_a, con_a) = if theme.is_dark { (95, 70) } else { (36, 22) };
    let ambient = egui::Shadow {
        offset: [0, 5],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(amb_a),
    };
    let contact = egui::Shadow {
        offset: [0, 1],
        blur: 6,
        spread: 0,
        color: Color32::from_black_alpha(con_a),
    };
    painter.add(ambient.as_shape(rect, cr));
    painter.add(contact.as_shape(rect, cr));
    painter.rect_filled(rect, radius, theme.surface);
}

pub fn draw_m3_selection_frame(
    painter: &egui::Painter,
    sharp_tex: TextureId,
    screen_size: Vec2,
    sel: Rect,
    show_handles: bool,
    theme: &ThemeColors,
) {
    let pane_rect = Rect::from_min_size(Pos2::ZERO, screen_size);
    let vis_sel = sel.intersect(pane_rect);
    if vis_sel.width() <= 0.5 || vis_sel.height() <= 0.5 {
        return;
    }

    let base_r = 8.0_f32.min(sel.width() * 0.2).min(sel.height() * 0.2);
    let left_in = sel.left() >= pane_rect.left() - 0.5;
    let right_in = sel.right() <= pane_rect.right() + 0.5;
    let top_in = sel.top() >= pane_rect.top() - 0.5;
    let bottom_in = sel.bottom() <= pane_rect.bottom() + 0.5;
    let corner_radii = [
        if left_in && top_in { base_r } else { 0.0 },
        if right_in && top_in { base_r } else { 0.0 },
        if right_in && bottom_in { base_r } else { 0.0 },
        if left_in && bottom_in { base_r } else { 0.0 },
    ];
    draw_rounded_texture_uv_corners(
        painter,
        sharp_tex,
        screen_size,
        vis_sel,
        vis_sel,
        corner_radii,
        Color32::WHITE,
    );

    painter.rect_stroke(
        sel,
        base_r,
        Stroke::new(1.8_f32, theme.accent),
        egui::StrokeKind::Outside,
    );

    if show_handles {
        let handle_bounds = pane_rect.expand(6.0);
        let handle_pts = [
            sel.left_top(),
            Pos2::new(sel.center().x, sel.top()),
            sel.right_top(),
            Pos2::new(sel.right(), sel.center().y),
            sel.right_bottom(),
            Pos2::new(sel.center().x, sel.bottom()),
            sel.left_bottom(),
            Pos2::new(sel.left(), sel.center().y),
        ];
        for p in handle_pts {
            if handle_bounds.contains(p) {
                painter.circle_filled(p, 5.5, theme.accent);
                painter.circle_stroke(p, 5.5, Stroke::new(1.3_f32, theme.surface));
            }
        }
    }
}

pub fn m3_tool_button(
    ui: &mut Ui,
    id_salt: &str,
    size: Vec2,
    active: bool,
    tooltip: &str,
    theme: &ThemeColors,
    draw_icon: impl FnOnce(&egui::Painter, Rect, Color32),
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hovered = resp.hovered();
    let id = ui.make_persistent_id(id_salt);
    let pressed = button_press_hold(ui.ctx(), id, resp.is_pointer_button_down_on(), resp.clicked());
    let scale = spring_stretch_scale(ui.ctx(), id, hovered, pressed);
    let draw_rect = Rect::from_center_size(
        rect.center(),
        Vec2::new(rect.width() * scale.x, rect.height() * scale.y),
    );

    let t = spring_animate(
        ui.ctx(),
        id.with("active_t"),
        if active || pressed { 1.0 } else { 0.0 },
        0.36,
        0.80,
    )
    .clamp(0.0, 1.0);
    let radius = morph_radius(ui.ctx(), id, draw_rect.height(), active || pressed);

    let base_fill = if hovered && !active {
        theme.hover_container()
    } else {
        theme.surface_container_high
    };
    let active_fill = if hovered && active {
        theme.accent_hover
    } else {
        theme.accent
    };
    let fill = lerp_color(base_fill, active_fill, t);
    let icon_color = lerp_color(theme.on_surface, theme.on_accent, t);

    let painter = ui.painter();
    painter.rect_filled(draw_rect, radius, fill);

    let min_scale = scale.x.min(scale.y);
    draw_icon(painter, draw_rect.shrink(6.0 * min_scale), icon_color);
    if hovered {
        resp.on_hover_text(crate::settings::Strings::with_mod(tooltip))
    } else {
        resp
    }
}

pub fn m3_action_button(
    ui: &mut Ui,
    size: Vec2,
    tooltip: &str,
    theme: &ThemeColors,
    draw_icon: impl FnOnce(&egui::Painter, Rect, Color32),
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hovered = resp.hovered();
    let pressed = button_press_hold(
        ui.ctx(),
        resp.id,
        resp.is_pointer_button_down_on(),
        resp.clicked(),
    );
    let scale = spring_stretch_scale(ui.ctx(), resp.id, hovered, pressed);
    let draw_rect = Rect::from_center_size(
        rect.center(),
        Vec2::new(rect.width() * scale.x, rect.height() * scale.y),
    );
    let radius = morph_radius(ui.ctx(), resp.id, draw_rect.height(), pressed);
    let painter = ui.painter();

    let (fill, fg) = if pressed {
        (theme.accent, theme.on_accent)
    } else {
        (
            if hovered {
                theme.hover_container()
            } else {
                theme.surface_container_high
            },
            theme.on_surface,
        )
    };

    painter.rect_filled(draw_rect, radius, fill);

    let min_scale = scale.x.min(scale.y);
    draw_icon(painter, draw_rect.shrink(6.0 * min_scale), fg);
    resp.on_hover_text(tooltip)
}

fn draw_teardrop(
    painter: &egui::Painter,
    center: Pos2,
    r: f32,
    tip: Pos2,
    fill: Color32,
) {
    let to_tip = tip - center;
    let d = to_tip.length();
    if d <= r + 1.5 {
        painter.circle_filled(center, r, fill);
        return;
    }

    let dir_angle = to_tip.y.atan2(to_tip.x);
    let alpha = (r / d).clamp(-0.99, 0.99).acos();
    let a_start = dir_angle + alpha;
    let a_end = dir_angle + std::f32::consts::TAU - alpha;

    let arc_segs = 20usize;
    let mut pts = Vec::with_capacity(arc_segs + 3);
    for i in 0..=arc_segs {
        let f = i as f32 / arc_segs as f32;
        let a = a_start + (a_end - a_start) * f;
        pts.push(Pos2::new(center.x + r * a.cos(), center.y + r * a.sin()));
    }
    let perp = Vec2::new(-to_tip.y / d, to_tip.x / d) * 1.4;
    pts.push(tip - perp);
    pts.push(tip + perp);

    painter.add(egui::epaint::PathShape::convex_polygon(
        pts,
        fill,
        Stroke::NONE,
    ));
}

fn draw_m3_handle_bar(
    painter: &egui::Painter,
    anchor: Pos2,
    track_thick: f32,
    pop_t: f32,
    vertical: bool,
    fill: Color32,
    gap_bg: Option<Color32>,
) {
    let (gap_sz, bar_sz) = if vertical {
        let h = 4.0 - 1.0 * pop_t.clamp(0.0, 1.0);
        let w = 20.0 + 2.0 * pop_t.clamp(0.0, 1.0);
        (Vec2::new(track_thick + 4.0, 11.0), Vec2::new(w, h))
    } else {
        let w = 4.0 - 1.0 * pop_t.clamp(0.0, 1.0);
        let h = 20.0 + 2.0 * pop_t.clamp(0.0, 1.0);
        (Vec2::new(11.0, track_thick + 4.0), Vec2::new(w, h))
    };
    if let Some(bg) = gap_bg {
        painter.rect_filled(Rect::from_center_size(anchor, gap_sz), 3.0, bg);
    }
    let bar = Rect::from_center_size(anchor, bar_sz);
    painter.rect_filled(bar, 2.0, fill);
}

fn draw_stops_track(
    painter: &egui::Painter,
    track_rect: Rect,
    stops: &[(f32, Color32)],
    vertical: bool,
) -> Rect {
    let r = if vertical {
        track_rect.width() * 0.5
    } else {
        track_rect.height() * 0.5
    };
    let first_c = stops.first().map_or(Color32::WHITE, |s| s.1);
    let last_c = stops.last().map_or(Color32::WHITE, |s| s.1);

    let inner = if vertical {
        painter.circle_filled(
            Pos2::new(track_rect.center().x, track_rect.top() + r),
            r,
            first_c,
        );
        painter.circle_filled(
            Pos2::new(track_rect.center().x, track_rect.bottom() - r),
            r,
            last_c,
        );
        Rect::from_min_max(
            Pos2::new(track_rect.left(), track_rect.top() + r),
            Pos2::new(track_rect.right(), track_rect.bottom() - r),
        )
    } else {
        painter.circle_filled(
            Pos2::new(track_rect.left() + r, track_rect.center().y),
            r,
            first_c,
        );
        painter.circle_filled(
            Pos2::new(track_rect.right() - r, track_rect.center().y),
            r,
            last_c,
        );
        Rect::from_min_max(
            Pos2::new(track_rect.left() + r, track_rect.top()),
            Pos2::new(track_rect.right() - r, track_rect.bottom()),
        )
    };

    let n = stops.len();
    let mut mesh = Mesh::default();
    mesh.vertices.reserve(n * 2);
    mesh.indices.reserve(n.saturating_sub(1) * 6);
    for (idx, &(stop_t, col)) in stops.iter().enumerate() {
        let (p0, p1) = if vertical {
            let y = inner.top() + inner.height() * stop_t;
            (Pos2::new(inner.left(), y), Pos2::new(inner.right(), y))
        } else {
            let x = inner.left() + inner.width() * stop_t;
            (Pos2::new(x, inner.top()), Pos2::new(x, inner.bottom()))
        };
        mesh.vertices.push(Vertex {
            pos: p0,
            uv: Pos2::ZERO,
            color: col,
        });
        mesh.vertices.push(Vertex {
            pos: p1,
            uv: Pos2::ZERO,
            color: col,
        });
        if idx + 1 < n {
            let base = (idx * 2) as u32;
            if vertical {
                mesh.indices
                    .extend_from_slice(&[base, base + 1, base + 2, base + 1, base + 3, base + 2]);
            } else {
                mesh.indices
                    .extend_from_slice(&[base, base + 2, base + 1, base + 1, base + 2, base + 3]);
            }
        }
    }
    painter.add(egui::Shape::mesh(mesh));
    inner
}

pub fn m3_color_slider(
    ui: &mut Ui,
    width: f32,
    color_pos: &mut f32,
    tooltip: &str,
    theme: &ThemeColors,
) -> (Color32, bool) {
    color_slider_impl(ui, width.max(120.0), color_pos, tooltip, theme, false)
}

pub fn m3_color_slider_vertical(
    ui: &mut Ui,
    height: f32,
    color_pos: &mut f32,
    tooltip: &str,
    theme: &ThemeColors,
) -> (Color32, bool) {
    color_slider_impl(ui, height.max(120.0), color_pos, tooltip, theme, true)
}

fn slider_visual_pos(ctx: &egui::Context, id: egui::Id, value: f32, active: bool) -> f32 {
    if active {
        spring_reset(ctx, id, value);
        value
    } else {
        safe_clamp01(spring_animate(ctx, id, value, 0.34, 0.78))
    }
}

fn preset_slider_layout(
    ui: &mut Ui,
    extent: f32,
    track_thick: f32,
    vertical: bool,
) -> (Rect, Rect, Rect) {
    let total_size = if vertical {
        Vec2::new(32.0, extent)
    } else {
        Vec2::new(extent, 28.0)
    };
    let (rect, _) = ui.allocate_exact_size(total_size, Sense::hover());
    let track_rect = if vertical {
        Rect::from_center_size(
            Pos2::new(rect.right() - 8.5, rect.center().y),
            Vec2::new(track_thick, total_size.y - 14.0),
        )
    } else {
        Rect::from_center_size(
            Pos2::new(rect.center().x, rect.bottom() - 7.0),
            Vec2::new((total_size.x - 14.0).max(40.0), track_thick),
        )
    };
    let slider_hit = if vertical {
        Rect::from_min_max(Pos2::new(rect.left() + 12.0, rect.top()), rect.max)
    } else {
        Rect::from_min_max(Pos2::new(rect.left(), rect.top() + 11.0), rect.max)
    };
    (rect, track_rect, slider_hit)
}

#[allow(clippy::too_many_arguments)]
fn draw_slider_droplet(
    painter: &egui::Painter,
    anchor: Pos2,
    track_thick: f32,
    pop_t: f32,
    base_r: f32,
    pop_r: f32,
    pop_dist: f32,
    vertical: bool,
    screen_rect: Rect,
    fill: Color32,
    halo: Color32,
) -> Pos2 {
    let drop_r = base_r + pop_r * pop_t;
    let dist = pop_dist.max(drop_r * 1.75) * pop_t;
    let (drop_center, tip) = if vertical {
        let dir = if anchor.x + 38.0 <= screen_rect.max.x {
            1.0
        } else {
            -1.0
        };
        let dc = Pos2::new(anchor.x + dist * dir, anchor.y);
        let tip = Pos2::new(anchor.x + 2.0 * dir, anchor.y);
        (dc, tip)
    } else {
        let dir = if anchor.y + 38.0 <= screen_rect.max.y {
            1.0
        } else {
            -1.0
        };
        let dc = Pos2::new(anchor.x, anchor.y + dist * dir);
        let tip = Pos2::new(anchor.x, anchor.y + 2.0 * dir);
        (dc, tip)
    };
    draw_m3_handle_bar(painter, anchor, track_thick, pop_t, vertical, fill, Some(halo));
    if pop_t > 0.04 {
        draw_teardrop(painter, drop_center, drop_r, tip, fill);
    }
    drop_center
}

fn color_slider_impl(
    ui: &mut Ui,
    extent: f32,
    color_pos: &mut f32,
    tooltip: &str,
    theme: &ThemeColors,
    vertical: bool,
) -> (Color32, bool) {
    *color_pos = safe_clamp01(*color_pos);
    let track_thick = 9.0;
    let (rect, track_rect, slider_hit) = preset_slider_layout(ui, extent, track_thick, vertical);
    let r_cap = track_thick * 0.5;
    let inner_span = if vertical {
        (track_rect.height() - r_cap * 2.0).max(1.0)
    } else {
        (track_rect.width() - r_cap * 2.0).max(1.0)
    };
    let inner_start = if vertical {
        track_rect.top() + r_cap
    } else {
        track_rect.left() + r_cap
    };

    for (idx, &preset_t) in COLOR_PRESETS.iter().enumerate() {
        let dot_center = if vertical {
            Pos2::new(rect.left() + 6.5, inner_start + inner_span * preset_t)
        } else {
            Pos2::new(inner_start + inner_span * preset_t, rect.top() + 5.5)
        };
        let hit_rect = Rect::from_center_size(dot_center, Vec2::splat(13.0));
        let preset_resp = ui.interact(
            hit_rect,
            ui.make_persistent_id(("m3_color_preset", vertical, idx)),
            Sense::click(),
        );
        if preset_resp.clicked() {
            *color_pos = preset_t;
        }
        let col = sample_stops(&COLOR_STOPS, preset_t);
        let selected = (*color_pos - preset_t).abs() < 0.03;
        let dot_scale = spring_scale(
            ui.ctx(),
            preset_resp.id,
            preset_resp.hovered(),
            preset_resp.is_pointer_button_down_on(),
        );
        let r = (if selected { 4.7 } else { 3.9 }) * dot_scale;
        ui.painter().circle_filled(dot_center, r, col);
        if selected {
            ui.painter()
                .circle_stroke(dot_center, r + 1.0, Stroke::new(1.4_f32, theme.on_surface));
        } else if (luminance(col) - luminance(theme.surface)).abs() < 35.0 {
            ui.painter().circle_stroke(
                dot_center,
                r,
                Stroke::new(0.9_f32, with_alpha(theme.on_surface, 60)),
            );
        }
    }

    let resp = ui.interact(
        slider_hit,
        ui.make_persistent_id(("m3_color_track_interact", vertical)),
        Sense::click_and_drag(),
    );

    if (resp.dragged() || resp.clicked())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let coord = if vertical { pos.y } else { pos.x };
        *color_pos = safe_clamp01((coord - inner_start) / inner_span);
    }

    let current = sample_stops(&COLOR_STOPS, *color_pos);
    let active = resp.dragged() || resp.is_pointer_button_down_on();
    let vis_pos = slider_visual_pos(
        ui.ctx(),
        ui.make_persistent_id(("m3_color_vis_pos", vertical)),
        *color_pos,
        active,
    );

    let screen_rect = ui.ctx().screen_rect();
    let painter = ui.painter().with_clip_rect(screen_rect);
    let inner = draw_stops_track(&painter, track_rect, &COLOR_STOPS, vertical);

    let pop_t = spring_animate(
        ui.ctx(),
        ui.make_persistent_id(("m3_color_droplet", vertical)),
        if active { 1.0 } else { 0.0 },
        0.34,
        0.72,
    )
    .clamp(0.0, 1.15);
    let anchor = if vertical {
        Pos2::new(track_rect.center().x, inner.top() + inner.height() * vis_pos)
    } else {
        Pos2::new(inner.left() + inner.width() * vis_pos, track_rect.center().y)
    };
    let handle_fill = if (luminance(current) - luminance(theme.surface)).abs() < 35.0 {
        theme.on_surface
    } else {
        current
    };
    draw_slider_droplet(
        &painter,
        anchor,
        track_thick,
        pop_t,
        6.0,
        6.5,
        17.5,
        vertical,
        screen_rect,
        handle_fill,
        theme.surface,
    );

    let dragging = resp.dragged();
    resp.on_hover_text(tooltip);
    (current, dragging)
}

fn draw_simple_stops_slider(
    ui: &mut Ui,
    id_key: &'static str,
    pos_val: &mut f32,
    stops: &[(f32, Color32)],
    theme: &ThemeColors,
) -> (bool, bool) {
    *pos_val = safe_clamp01(*pos_val);
    let total_size = Vec2::new(186.0, 30.0);
    let (rect, resp) = ui.allocate_exact_size(total_size, Sense::click_and_drag());
    let track_h = 10.0;
    let track_rect =
        Rect::from_center_size(rect.center(), Vec2::new(total_size.x - 16.0, track_h));
    let r = track_h * 0.5;
    let inner_left = track_rect.left() + r;
    let inner_w = (track_rect.width() - r * 2.0).max(1.0);

    let mut changed = false;
    if (resp.dragged() || resp.clicked())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let next = safe_clamp01((pos.x - inner_left) / inner_w);
        if (next - *pos_val).abs() > 1e-4 {
            *pos_val = next;
            changed = true;
        }
    }

    let active = resp.dragged() || resp.is_pointer_button_down_on();
    let vis_pos = slider_visual_pos(
        ui.ctx(),
        ui.make_persistent_id(("m3_simple_vis", id_key)),
        *pos_val,
        active,
    );

    let inner = draw_stops_track(ui.painter(), track_rect, stops, false);
    let anchor = Pos2::new(inner.left() + inner.width() * vis_pos, track_rect.center().y);

    let pop_t = spring_animate(
        ui.ctx(),
        ui.make_persistent_id(("m3_simple_droplet", id_key)),
        if active { 1.0 } else { 0.0 },
        0.34,
        0.72,
    )
    .clamp(0.0, 1.15);

    if pop_t <= 0.04 {
        draw_m3_handle_bar(
            ui.painter(),
            anchor,
            track_h,
            0.0,
            false,
            theme.accent,
            Some(theme.surface_container),
        );
    } else {
        let screen_rect = ui.ctx().screen_rect();
        let fg_painter = ui
            .ctx()
            .layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                ui.make_persistent_id(("m3_simple_fg", id_key)),
            ))
            .with_clip_rect(screen_rect);
        draw_slider_droplet(
            &fg_painter,
            anchor,
            track_h,
            pop_t,
            5.0,
            5.8,
            21.0,
            false,
            screen_rect,
            theme.accent,
            theme.surface_container,
        );
    }

    let committed = resp.drag_stopped() || resp.clicked();
    (changed, committed)
}

/// Light / Dark theme pill slider with Sun (left) and Moon (right) icons.
pub fn m3_theme_switch(ui: &mut Ui, dark_mode: &mut bool, theme: &ThemeColors) -> bool {
    let total_size = Vec2::new(186.0, 30.0);
    let (rect, resp) = ui.allocate_exact_size(total_size, Sense::click_and_drag());
    let prev = *dark_mode;

    if (resp.clicked() || resp.dragged())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        *dark_mode = pos.x >= rect.center().x;
    }

    let slide_t = spring_animate(
        ui.ctx(),
        ui.make_persistent_id("m3_theme_switch_slide"),
        if *dark_mode { 1.0 } else { 0.0 },
        0.34,
        0.76,
    )
    .clamp(-0.04, 1.04);

    let painter = ui.painter();
    painter.rect_filled(rect, 15.0, theme.surface_container_high);

    let half_w = rect.width() * 0.5;
    let base_thumb = Rect::from_min_size(
        Pos2::new(rect.left() + 2.0 + slide_t * half_w, rect.top() + 2.0),
        Vec2::new(half_w - 4.0, rect.height() - 4.0),
    );
    let thumb_id = ui.make_persistent_id("m3_theme_switch_thumb");
    let pressed = button_press_hold(
        ui.ctx(),
        thumb_id,
        resp.is_pointer_button_down_on(),
        resp.clicked(),
    );
    let scale = spring_stretch_scale(ui.ctx(), thumb_id, resp.hovered(), pressed);
    let thumb_rect = Rect::from_center_size(
        base_thumb.center(),
        Vec2::new(base_thumb.width() * scale.x, base_thumb.height() * scale.y),
    );
    let thumb_r = morph_radius(ui.ctx(), thumb_id, thumb_rect.height(), true);
    painter.rect_filled(thumb_rect, thumb_r, theme.accent);

    let sun_rect = Rect::from_center_size(
        Pos2::new(rect.left() + half_w * 0.5, rect.center().y),
        Vec2::splat(16.0),
    );
    let moon_rect = Rect::from_center_size(
        Pos2::new(rect.left() + half_w * 1.5, rect.center().y),
        Vec2::splat(16.0),
    );
    let inactive_col = with_alpha(theme.on_surface, 165);
    let sun_col = lerp_color(theme.on_accent, inactive_col, slide_t.clamp(0.0, 1.0));
    let moon_col = lerp_color(inactive_col, theme.on_accent, slide_t.clamp(0.0, 1.0));
    draw_sun_icon(painter, sun_rect, sun_col, !*dark_mode);
    draw_moon_icon(painter, moon_rect, moon_col, *dark_mode);

    *dark_mode != prev
}

pub fn m3_accent_slider(ui: &mut Ui, accent_pos: &mut f32, theme: &ThemeColors) -> (bool, bool) {
    draw_simple_stops_slider(ui, "accent", accent_pos, &COLOR_STOPS, theme)
}

pub fn m3_jpeg_quality_slider(ui: &mut Ui, quality: &mut u8, theme: &ThemeColors) -> (bool, bool) {
    let mut clamped = (*quality).clamp(60, 100);
    let total_size = Vec2::new(186.0, 30.0);
    let (rect, resp) = ui.allocate_exact_size(total_size, Sense::click_and_drag());
    let track_h = 8.0;
    let track_rect =
        Rect::from_center_size(rect.center(), Vec2::new(total_size.x - 16.0, track_h));

    let mut changed = false;
    if (resp.dragged() || resp.clicked())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let t = ((pos.x - track_rect.left()) / track_rect.width().max(1.0)).clamp(0.0, 1.0);
        let next = (60.0 + t * 40.0).round() as u8;
        if next != clamped {
            clamped = next;
            *quality = next;
            changed = true;
        }
    }

    let t = (clamped.saturating_sub(60) as f32 / 40.0).clamp(0.0, 1.0);
    let active = resp.dragged() || resp.is_pointer_button_down_on();
    let vis_t = slider_visual_pos(ui.ctx(), ui.make_persistent_id("m3_jpeg_q_vis"), t, active);

    let anchor = Pos2::new(track_rect.left() + track_rect.width() * vis_t, track_rect.center().y);
    let gap = 5.5;
    let left_end = (anchor.x - gap).min(track_rect.right());
    if left_end - track_rect.left() > 1.0 {
        let left_rect = Rect::from_min_max(
            track_rect.min,
            Pos2::new(left_end, track_rect.bottom()),
        );
        ui.painter().rect_filled(left_rect, 4.0, theme.accent);
    }
    let right_start = (anchor.x + gap).max(track_rect.left());
    if track_rect.right() - right_start > 1.0 {
        let right_rect = Rect::from_min_max(
            Pos2::new(right_start, track_rect.top()),
            track_rect.max,
        );
        ui.painter()
            .rect_filled(right_rect, 4.0, theme.surface_container_high);
    }

    let pop_t = spring_animate(
        ui.ctx(),
        ui.make_persistent_id("m3_jpeg_q_droplet"),
        if active { 1.0 } else { 0.0 },
        0.34,
        0.72,
    )
    .clamp(0.0, 1.15);

    if pop_t <= 0.04 {
        draw_m3_handle_bar(ui.painter(), anchor, track_h, 0.0, false, theme.accent, None);
    } else {
        let screen_rect = ui.ctx().screen_rect();
        let fg_painter = ui
            .ctx()
            .layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                ui.make_persistent_id("m3_jpeg_q_fg"),
            ))
            .with_clip_rect(screen_rect);

        let drop_center = draw_slider_droplet(
            &fg_painter,
            anchor,
            track_h,
            pop_t,
            5.2,
            6.8,
            23.0,
            false,
            screen_rect,
            theme.accent,
            lerp_color(theme.surface, theme.surface_container, 0.5),
        );
        if pop_t > 0.35 {
            let a = (((pop_t - 0.35) / 0.65).clamp(0.0, 1.0) * 255.0) as u8;
            fg_painter.text(
                drop_center,
                egui::Align2::CENTER_CENTER,
                format!("{clamped}%"),
                egui::FontId::proportional(9.5),
                with_alpha(theme.on_accent, a),
            );
        }
    }

    let committed = resp.drag_stopped() || resp.clicked();
    (changed, committed)
}

pub fn m3_size_slider(
    ui: &mut Ui,
    value: &mut f32,
    min: f32,
    max: f32,
    tooltip: &str,
    theme: &ThemeColors,
) -> bool {
    size_slider_impl(ui, 138.0, value, min, max, tooltip, theme, false)
}

pub fn m3_size_slider_vertical(
    ui: &mut Ui,
    height: f32,
    value: &mut f32,
    min: f32,
    max: f32,
    tooltip: &str,
    theme: &ThemeColors,
) -> bool {
    size_slider_impl(ui, height.max(90.0), value, min, max, tooltip, theme, true)
}

#[allow(clippy::too_many_arguments)]
fn size_slider_impl(
    ui: &mut Ui,
    extent: f32,
    value: &mut f32,
    min: f32,
    max: f32,
    tooltip: &str,
    theme: &ThemeColors,
    vertical: bool,
) -> bool {
    let span = (max - min).max(1e-4);
    if !value.is_finite() {
        *value = min;
    } else {
        *value = value.clamp(min, min + span);
    }

    let track_thick = 8.0;
    let (rect, track_rect, slider_hit) = preset_slider_layout(ui, extent, track_thick, vertical);

    for (idx, &sz) in SIZE_PRESETS.iter().enumerate() {
        let pt = safe_clamp01((sz - min) / span);
        let dot_center = if vertical {
            Pos2::new(
                rect.left() + 6.5,
                track_rect.bottom() - track_rect.height() * pt,
            )
        } else {
            Pos2::new(track_rect.left() + track_rect.width() * pt, rect.top() + 5.5)
        };
        let hit_rect = Rect::from_center_size(dot_center, Vec2::splat(13.0));
        let preset_resp = ui.interact(
            hit_rect,
            ui.make_persistent_id(("m3_size_preset", vertical, idx)),
            Sense::click(),
        );
        if preset_resp.clicked() {
            *value = sz.clamp(min, max);
        }
        let selected = (*value - sz).abs() < 0.6;
        let base_r = 2.2 + 2.6 * pt;
        let dot_scale = spring_scale(
            ui.ctx(),
            preset_resp.id,
            preset_resp.hovered(),
            preset_resp.is_pointer_button_down_on(),
        );
        let r = (if selected { base_r + 0.6 } else { base_r }) * dot_scale;
        let fill = if selected {
            theme.accent
        } else if preset_resp.hovered() {
            theme.on_surface
        } else {
            with_alpha(theme.on_surface, 150)
        };
        ui.painter().circle_filled(dot_center, r, fill);
        if selected {
            ui.painter()
                .circle_stroke(dot_center, r + 1.0, Stroke::new(1.3_f32, theme.on_surface));
        }
        preset_resp.on_hover_text(SIZE_PRESET_LABELS[idx]);
    }

    let resp = ui.interact(
        slider_hit,
        ui.make_persistent_id(("m3_size_track_interact", vertical)),
        Sense::click_and_drag(),
    );

    if (resp.dragged() || resp.clicked())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let t = if vertical {
            safe_clamp01((track_rect.bottom() - pos.y) / track_rect.height().max(1.0))
        } else {
            safe_clamp01((pos.x - track_rect.left()) / track_rect.width().max(1.0))
        };
        *value = min + t * span;
    }

    let t = safe_clamp01((*value - min) / span);
    let active = resp.dragged() || resp.is_pointer_button_down_on();
    let vis_t = slider_visual_pos(
        ui.ctx(),
        ui.make_persistent_id(("m3_size_vis_t", vertical)),
        t,
        active,
    );

    let screen_rect = ui.ctx().screen_rect();
    let painter = ui.painter().with_clip_rect(screen_rect);

    let anchor = if vertical {
        Pos2::new(
            track_rect.center().x,
            track_rect.bottom() - track_rect.height() * vis_t,
        )
    } else {
        Pos2::new(
            track_rect.left() + track_rect.width() * vis_t,
            track_rect.center().y,
        )
    };
    let gap = 5.5;
    let r_tr = track_thick * 0.5;
    if vertical {
        let act_top = (anchor.y + gap).min(track_rect.bottom());
        if track_rect.bottom() - act_top > 1.0 {
            let r = Rect::from_min_max(Pos2::new(track_rect.left(), act_top), track_rect.max);
            painter.rect_filled(r, r_tr, theme.accent);
        }
        let inact_bot = (anchor.y - gap).max(track_rect.top());
        if inact_bot - track_rect.top() > 1.0 {
            let r = Rect::from_min_max(track_rect.min, Pos2::new(track_rect.right(), inact_bot));
            painter.rect_filled(r, r_tr, theme.surface_container_high);
        }
    } else {
        let act_right = (anchor.x - gap).min(track_rect.right());
        if act_right - track_rect.left() > 1.0 {
            let r = Rect::from_min_max(track_rect.min, Pos2::new(act_right, track_rect.bottom()));
            painter.rect_filled(r, r_tr, theme.accent);
        }
        let inact_left = (anchor.x + gap).max(track_rect.left());
        if track_rect.right() - inact_left > 1.0 {
            let r = Rect::from_min_max(Pos2::new(inact_left, track_rect.top()), track_rect.max);
            painter.rect_filled(r, r_tr, theme.surface_container_high);
        }
    }

    let pop_t = spring_animate(
        ui.ctx(),
        ui.make_persistent_id(("m3_size_droplet", vertical)),
        if active { 1.0 } else { 0.0 },
        0.34,
        0.72,
    )
    .clamp(0.0, 1.15);

    if pop_t <= 0.04 {
        draw_m3_handle_bar(&painter, anchor, track_thick, 0.0, vertical, theme.accent, None);
    } else {
        let drop_center = draw_slider_droplet(
            &painter,
            anchor,
            track_thick,
            pop_t,
            5.2,
            6.6,
            22.0,
            vertical,
            screen_rect,
            theme.accent,
            theme.surface,
        );

        if pop_t > 0.3 {
            painter.text(
                drop_center,
                egui::Align2::CENTER_CENTER,
                format!("{:.0}", *value),
                egui::FontId::proportional(11.0),
                theme.on_accent,
            );
        }
    }

    let dragging = resp.dragged();
    let val_now = *value;
    resp.on_hover_ui(|ui| {
        ui.label(format!("{tooltip}: {val_now:.0} px"));
    });
    dragging
}
