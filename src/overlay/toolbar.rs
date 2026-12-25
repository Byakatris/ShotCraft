use egui::{Color32, CornerRadius, Pos2, Rect, Stroke, TextureId, Vec2};

use crate::annotations::{
    callout_anchor, draw_egui_arrow, text_font_size_for_thickness, Annotation, TextPlacement, Tool,
};
use crate::icons;
use crate::material::{
    button_press_hold, draw_m3_panel, draw_rounded_texture_uv, m3_action_button, m3_color_slider,
    m3_color_slider_vertical, m3_size_slider, m3_size_slider_vertical, m3_tool_button,
    morph_radius, spring_animate, spring_init_if_missing, spring_stretch_scale, with_alpha,
    ThemeColors,
};
use crate::settings::{Strings, TextFont, ToolbarLayout};

use super::{DragAction, OverlayOutcome, OverlayShared, TranslationPopupState};

pub(super) struct PendingEditorMetrics {
    pub(super) box_w: f32,
    pub(super) box_h: f32,
    pub(super) font_size: f32,
    pub(super) edit_font: TextFont,
    pub(super) orig_wrap: Option<f32>,
}

const EDITOR_PAD_X: f32 = 6.0;
const EDITOR_PAD_Y: f32 = 4.0;
const EDITOR_MAX_WRAP_W: f32 = 640.0;

/// Exact screen-local frame rect shared by both the live blur pill and the `egui::Area` editor,
/// snapped to whole logical pixels so typing never causes sub-pixel shimmer or frame/blur drift.
pub(super) fn pending_editor_local_rect(
    pending: &super::PendingText,
    m: &PendingEditorMetrics,
    local_rect: Rect,
    offset: Vec2,
    view_scale: f32,
) -> Rect {
    let shifted = pending.pos + offset;
    let local_pt = Pos2::new(shifted.x * view_scale, shifted.y * view_scale);
    let frame_w = (m.box_w * view_scale).ceil() + EDITOR_PAD_X * 2.0;
    let frame_h = (m.box_h * view_scale).ceil() + EDITOR_PAD_Y * 2.0;
    let raw = pending.placement.box_rect(local_pt, frame_w, frame_h);
    let min_x = raw
        .min
        .x
        .clamp(8.0, (local_rect.max.x - frame_w - 8.0).max(8.0))
        .round();
    let min_y = raw
        .min
        .y
        .clamp(8.0, (local_rect.max.y - frame_h - 8.0).max(8.0))
        .round();
    Rect::from_min_size(Pos2::new(min_x, min_y), Vec2::new(frame_w, frame_h))
}

#[derive(Clone, Copy)]
enum ToolIconKind {
    Static(fn(&egui::Painter, Rect, Color32)),
    Mod(fn(&egui::Painter, Rect, Color32, bool)),
}
type ToolEntry = (Tool, &'static str, &'static str, ToolIconKind);

pub(super) fn draw_text_callout_preview(
    painter: &egui::Painter,
    shared: &OverlayShared,
    metrics: Option<&PendingEditorMetrics>,
    local_rect: Rect,
    offset: Vec2,
    view_scale: f32,
    pending_blur_tex: Option<(Rect, TextureId)>,
) {
    let map_pt = |p: Pos2| -> Pos2 {
        let s = p + offset;
        Pos2::new(s.x * view_scale, s.y * view_scale)
    };
    let map_rect = |r: Rect| -> Rect { Rect::from_min_max(map_pt(r.min), map_pt(r.max)) };

    if matches!(shared.input.drag_action, Some(DragAction::TextCallout))
        && let (Some(start), Some(curr)) = (shared.input.drag_start, shared.input.drag_curr)
    {
        let box_w = 104.0;
        let box_h = shared.text_font_size() + 10.0;
        let placement = TextPlacement::from_drag(start, curr);
        let preview_box = placement.box_rect(curr, box_w, box_h);
        painter.rect_stroke(
            map_rect(preview_box),
            8.0 * view_scale,
            Stroke::new(1.4_f32, shared.tools.active_color),
            egui::StrokeKind::Inside,
        );
        if start.distance(curr) >= 10.0 {
            let anchor = callout_anchor(preview_box, start);
            draw_egui_arrow(
                painter,
                map_pt(anchor),
                map_pt(start),
                Stroke::new(
                    (shared.tools.thickness * 0.85).max(2.0) * view_scale,
                    shared.tools.active_color,
                ),
                view_scale,
            );
        }
    } else if let (Some(pending), Some(m)) = (&shared.input.pending_text, metrics) {
        let bg_local = pending_editor_local_rect(pending, m, local_rect, offset, view_scale);
        if let Some((patch_rect, tex)) = pending_blur_tex {
            draw_rounded_texture_uv(
                painter,
                tex,
                patch_rect.size(),
                Rect::from_min_size(Pos2::ZERO, patch_rect.size()),
                bg_local,
                8.0,
                Color32::WHITE,
            );
        } else {
            painter.rect_filled(
                bg_local,
                8.0,
                with_alpha(shared.theme.surface, 224),
            );
        }
        if let Some(target) = pending.arrow_to {
            let inv_scale = 1.0 / view_scale.max(0.1);
            let live_box = Rect::from_min_max(
                Pos2::new(bg_local.min.x * inv_scale, bg_local.min.y * inv_scale) - offset,
                Pos2::new(bg_local.max.x * inv_scale, bg_local.max.y * inv_scale) - offset,
            );
            let anchor = callout_anchor(live_box, target);
            let (arrow_thick, arrow_col) = match &pending.original {
                Some((_, Annotation::Text { thickness, color, .. })) => (*thickness, *color),
                _ => (shared.tools.thickness, shared.tools.active_color),
            };
            draw_egui_arrow(
                painter,
                map_pt(anchor),
                map_pt(target),
                Stroke::new((arrow_thick * 0.85).max(2.0) * view_scale, arrow_col),
                view_scale,
            );
        }
    }
}

pub(super) fn draw_inline_text_editor(
    ctx: &egui::Context,
    shared: &mut OverlayShared,
    metrics: Option<&PendingEditorMetrics>,
    local_rect: Rect,
    offset: Vec2,
    view_scale: f32,
) {
    let Some(m) = metrics else {
        return;
    };
    let active_color = shared.tools.active_color;
    let Some(pending) = &mut shared.input.pending_text else {
        return;
    };
    let shifted = pending.pos + offset;
    let local_pt = Pos2::new(shifted.x * view_scale, shifted.y * view_scale);
    if !local_rect.expand(40.0).contains(local_pt) {
        return;
    }
    let font_size = m.font_size;
    let edit_font = m.edit_font;
    let orig_wrap = m.orig_wrap;
    let scaled_w = (m.box_w * view_scale).ceil();
    let scaled_h = (m.box_h * view_scale).ceil();
    let editor_rect = pending_editor_local_rect(pending, m, local_rect, offset, view_scale);
    let editor_pos = editor_rect.min;
    let edit_color = match &pending.original {
        Some((_, Annotation::Text { color, .. })) => *color,
        _ => active_color,
    };
    let h_align = pending.placement.h_align();
    let just_opened = pending.just_opened;
    pending.just_opened = false;

    let edit_font_id = egui::FontId::new(
        font_size * view_scale,
        crate::annotations::paint::resolve_text_font_family(ctx, edit_font),
    );
    let wrap_limit = orig_wrap.unwrap_or(EDITOR_MAX_WRAP_W).max(24.0) * view_scale;

    let mut text_changed = false;
    egui::Area::new(egui::Id::new("inline_text_editor"))
        .fixed_pos(editor_pos)
        .constrain(false)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            egui::Frame::NONE
                .fill(Color32::from_rgba_unmultiplied(
                    shared.theme.surface_container.r(),
                    shared.theme.surface_container.g(),
                    shared.theme.surface_container.b(),
                    110,
                ))
                .stroke(Stroke::new(1.4_f32, shared.theme.accent))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(egui::Margin::symmetric(EDITOR_PAD_X as i8, EDITOR_PAD_Y as i8))
                .show(ui, |ui| {
                    ui.set_min_size(Vec2::new(scaled_w, scaled_h));
                    ui.set_max_width(scaled_w);
                    let mut layouter = |ui: &egui::Ui, text: &str, _wrap_width: f32| {
                        let job = egui::text::LayoutJob::simple(
                            text.to_owned(),
                            edit_font_id.clone(),
                            edit_color,
                            wrap_limit,
                        );
                        ui.fonts(|f| f.layout_job(job))
                    };
                    let edit = egui::TextEdit::multiline(&mut pending.buf)
                        .desired_width(scaled_w)
                        .desired_rows(1)
                        .margin(egui::Margin::ZERO)
                        .layouter(&mut layouter)
                        .font(edit_font_id.clone())
                        .horizontal_align(h_align)
                        .text_color(edit_color)
                        .frame(false);
                    let resp = ui.add(edit);
                    text_changed = resp.changed();
                    if just_opened {
                        resp.request_focus();
                    }
                });
        });

    if text_changed {
        // Re-run layout & blur baking in the same frame so the box grows smoothly without 1-frame jitter.
        ctx.request_discard("pending_text_changed");
    }
}

pub(super) fn draw_floating_toolbar(
    ctx: &egui::Context,
    shared: &mut OverlayShared,
    sel: Rect,
    local_rect: Rect,
    cmd_held: bool,
) -> (Option<OverlayOutcome>, Rect) {
    let is_vert = shared.toolbar_layout == ToolbarLayout::Vertical;
    let grip_pad = 10.0;
    let (bar_w, bar_h) = if is_vert {
        (96.0, 632.0 + grip_pad)
    } else {
        (666.0 + grip_pad, 84.0)
    };

    let (default_x, default_y) = if is_vert {
        let right_fits = sel.max.x + bar_w + 18.0 <= local_rect.max.x;
        let x = if right_fits {
            sel.max.x + 12.0
        } else if sel.min.x - bar_w - 18.0 >= 0.0 {
            sel.min.x - bar_w - 12.0
        } else {
            (local_rect.max.x - bar_w - 14.0).max(12.0)
        };
        let y = (sel.center().y - bar_h * 0.5)
            .clamp(12.0, (local_rect.max.y - bar_h - 12.0).max(12.0));
        (x, y)
    } else {
        let x = (sel.center().x - bar_w * 0.5)
            .clamp(12.0, (local_rect.max.x - bar_w - 12.0).max(12.0));
        let below = sel.max.y + bar_h + 26.0 <= local_rect.max.y;
        let y = if below {
            sel.max.y + 12.0
        } else if sel.min.y - bar_h - 18.0 >= 0.0 {
            sel.min.y - bar_h - 12.0
        } else {
            (local_rect.max.y - bar_h - 28.0).max(16.0)
        };
        (x, y)
    };

    let (tx, ty) = if let Some(pos) = shared.input.toolbar_pos {
        (
            pos.x.clamp(8.0, (local_rect.max.x - bar_w - 8.0).max(8.0)),
            pos.y.clamp(8.0, (local_rect.max.y - bar_h - 8.0).max(8.0)),
        )
    } else {
        (default_x, default_y)
    };

    let pop_id = egui::Id::new("toolbar_pop_in");
    spring_init_if_missing(ctx, pop_id, 0.0);
    let pop_t = spring_animate(ctx, pop_id, 1.0, 0.42, 0.76);
    let pop_offset_y = (1.0 - pop_t) * 14.0;
    let bar_rect = Rect::from_min_size(Pos2::new(tx, ty + pop_offset_y), Vec2::new(bar_w, bar_h));
    let bar_radius = 14.0;
    let mut outcome: Option<OverlayOutcome> = None;

    egui::Area::new(egui::Id::new("m3_toolbar"))
        .fixed_pos(bar_rect.min)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            draw_m3_panel(ui.painter(), bar_rect, bar_radius, &shared.theme);

            let grip_rect = if is_vert {
                Rect::from_min_size(bar_rect.min, Vec2::new(bar_w, grip_pad + 4.0))
            } else {
                Rect::from_min_size(bar_rect.min, Vec2::new(grip_pad + 4.0, bar_h))
            };
            let grip_resp = ui.interact(grip_rect, egui::Id::new("toolbar_grip"), egui::Sense::drag());
            if grip_resp.dragged() {
                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                let d = grip_resp.drag_delta();
                shared.input.toolbar_pos = Some(Pos2::new(
                    (bar_rect.min.x + d.x)
                        .clamp(8.0, (local_rect.max.x - bar_w - 8.0).max(8.0)),
                    (bar_rect.min.y + d.y)
                        .clamp(8.0, (local_rect.max.y - bar_h - 8.0).max(8.0)),
                ));
            } else if grip_resp.hovered() {
                ctx.set_cursor_icon(egui::CursorIcon::Grab);
            }

            let grip_hov = spring_animate(
                ctx,
                egui::Id::new("toolbar_grip_hov"),
                if grip_resp.hovered() || grip_resp.dragged() {
                    1.0
                } else {
                    0.0
                },
                0.32,
                0.74,
            )
            .clamp(0.0, 1.2);
            let grip_alpha = (205.0 + 50.0 * grip_hov).round() as u8;
            let ac = shared.theme.accent;
            let grip_col = Color32::from_rgba_unmultiplied(ac.r(), ac.g(), ac.b(), grip_alpha);
            let half_w = 1.0 + 0.4 * grip_hov;
            let end_pad = 12.0 - 3.0 * grip_hov;
            let grip_pill = if is_vert {
                Rect::from_min_max(
                    Pos2::new(grip_rect.left() + end_pad, grip_rect.top() + 7.0 - half_w),
                    Pos2::new(grip_rect.right() - end_pad, grip_rect.top() + 7.0 + half_w),
                )
            } else {
                Rect::from_min_max(
                    Pos2::new(grip_rect.left() + 8.0 - half_w, grip_rect.top() + end_pad),
                    Pos2::new(grip_rect.left() + 8.0 + half_w, grip_rect.bottom() - end_pad),
                )
            };
            ui.painter()
                .rect_filled(grip_pill, CornerRadius::same(2), grip_col);

            let t = Strings::for_lang(shared.lang);
            let tools: [ToolEntry; 12] = [
                (Tool::Move, "t_move", t.tool_move, ToolIconKind::Static(icons::draw_move_icon)),
                (Tool::Pen, "t_pen", t.tool_pen, ToolIconKind::Mod(icons::draw_pen_icon)),
                (Tool::Marker, "t_marker", t.tool_marker, ToolIconKind::Mod(icons::draw_marker_icon)),
                (Tool::Line, "t_line", t.tool_line, ToolIconKind::Mod(icons::draw_line_icon)),
                (Tool::Arrow, "t_arrow", t.tool_arrow, ToolIconKind::Mod(icons::draw_arrow_icon)),
                (Tool::Text, "t_text", t.tool_text, ToolIconKind::Static(icons::draw_text_icon)),
                (Tool::Ellipse, "t_ellipse", t.tool_ellipse, ToolIconKind::Mod(icons::draw_ellipse_icon)),
                (Tool::Rect, "t_rect", t.tool_rect, ToolIconKind::Mod(icons::draw_rect_icon)),
                (Tool::Step, "t_step", t.tool_step, ToolIconKind::Static(icons::draw_step_icon)),
                (Tool::Blur, "t_blur", t.tool_blur, ToolIconKind::Mod(icons::draw_blur_icon)),
                (Tool::Ocr, "t_ocr", t.tool_ocr, ToolIconKind::Static(icons::draw_ocr_icon)),
                (Tool::Ruler, "t_ruler", t.tool_ruler, ToolIconKind::Mod(icons::draw_ruler_icon)),
            ];

            let prev_color_pos = shared.tools.color_pos;
            let prev_thick = shared.tools.thickness;
            let mut slider_dragging = false;

            if is_vert {
                ui.add_space(grip_pad);
                ui.allocate_ui_with_layout(
                    Vec2::new(bar_w, bar_h - grip_pad),
                    egui::Layout::left_to_right(egui::Align::Min),
                    |ui| {
                        ui.add_space(6.0);
                        ui.allocate_ui_with_layout(
                            Vec2::new(40.0, bar_h),
                            egui::Layout::top_down(egui::Align::Center),
                            |ui| {
                                ui.add_space(8.0);
                                ui.spacing_mut().item_spacing.y = 3.5;
                                let btn_sz = Vec2::splat(32.0);
                                render_tool_and_action_buttons(
                                    ui,
                                    btn_sz,
                                    true,
                                    cmd_held,
                                    &tools,
                                    t,
                                    shared,
                                    &mut outcome,
                                );
                            },
                        );

                        let sep_x = bar_rect.left() + 51.0;
                        let sep_col = with_alpha(shared.theme.outline, 100);
                        ui.painter().line_segment(
                            [
                                Pos2::new(sep_x, bar_rect.top() + grip_pad + 10.0),
                                Pos2::new(sep_x, bar_rect.bottom() - 10.0),
                            ],
                            Stroke::new(1.0_f32, sep_col),
                        );

                        ui.add_space(6.0);
                        ui.allocate_ui_with_layout(
                            Vec2::new(36.0, bar_h),
                            egui::Layout::top_down(egui::Align::Center),
                            |ui| {
                                ui.add_space(10.0);
                                ui.spacing_mut().item_spacing.y = 10.0;
                                let (col, c_drag) = m3_color_slider_vertical(
                                    ui,
                                    412.0,
                                    &mut shared.tools.color_pos,
                                    t.slider_color,
                                    &shared.theme,
                                );
                                shared.tools.active_color = col;
                                let s_drag = m3_size_slider_vertical(
                                    ui,
                                    144.0,
                                    &mut shared.tools.thickness,
                                    1.5,
                                    20.0,
                                    t.slider_size,
                                    &shared.theme,
                                );
                                slider_dragging = c_drag || s_drag;
                            },
                        );
                    },
                );
            } else {
                let content_rect =
                    Rect::from_min_max(bar_rect.min + Vec2::new(grip_pad, 0.0), bar_rect.max);
                ui.scope_builder(egui::UiBuilder::new().max_rect(content_rect), |ui| {
                    ui.allocate_ui_with_layout(
                        content_rect.size(),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.add_space(8.0);
                            let pad_x = 10.0;
                            let btn_sz = Vec2::splat(32.0);

                            ui.horizontal(|ui| {
                                ui.add_space(pad_x);
                                ui.spacing_mut().item_spacing.x = 4.5;
                                render_tool_and_action_buttons(
                                    ui,
                                    btn_sz,
                                    false,
                                    cmd_held,
                                    &tools,
                                    t,
                                    shared,
                                    &mut outcome,
                                );
                            });

                            ui.add_space(4.0);
                            let sep_y = ui.cursor().top();
                            let sep_col = with_alpha(shared.theme.outline, 100);
                            ui.painter().line_segment(
                                [
                                    Pos2::new(bar_rect.left() + grip_pad + pad_x, sep_y),
                                    Pos2::new(bar_rect.right() - pad_x, sep_y),
                                ],
                                Stroke::new(1.0_f32, sep_col),
                            );
                            ui.add_space(5.0);

                            ui.horizontal(|ui| {
                                ui.add_space(pad_x);
                                ui.spacing_mut().item_spacing.x = 12.0;
                                let color_w =
                                    (content_rect.width() - pad_x * 2.0 - 138.0 - 12.0).max(200.0);
                                let (col, c_drag) = m3_color_slider(
                                    ui,
                                    color_w,
                                    &mut shared.tools.color_pos,
                                    t.slider_color,
                                    &shared.theme,
                                );
                                shared.tools.active_color = col;
                                let s_drag = m3_size_slider(
                                    ui,
                                    &mut shared.tools.thickness,
                                    1.5,
                                    20.0,
                                    t.slider_size,
                                    &shared.theme,
                                );
                                slider_dragging = c_drag || s_drag;
                            });
                        },
                    );
                });
            }

            let target_idx = shared
                .input
                .selected_annotation
                .or(shared.input.last_edited_idx);
            let color_changed = (shared.tools.color_pos - prev_color_pos).abs() > 1e-4;
            let thick_changed = (shared.tools.thickness - prev_thick).abs() > 1e-4;

            if (color_changed || thick_changed)
                && let Some(idx) = target_idx
                && let Some(ann) = shared.annotations.get_mut(idx)
            {
                if shared.tools.slider_orig.is_none() {
                    shared.tools.slider_orig = Some((idx, ann.clone()));
                }
                if color_changed {
                    ann.set_color(shared.tools.active_color);
                }
                if thick_changed {
                    ann.apply_thickness(shared.tools.thickness);
                }
                let is_self_blur = matches!(
                    ann,
                    Annotation::Blur { .. } | Annotation::Text { .. } | Annotation::Ruler { .. }
                );
                let is_blur_ann = matches!(ann, Annotation::Blur { .. });
                let self_blur_dirty = thick_changed && is_self_blur;
                let later_blur_dirty = !is_blur_ann
                    && shared
                        .annotations
                        .iter()
                        .skip(idx + 1)
                        .any(|a| {
                            matches!(
                                a,
                                Annotation::Blur { .. }
                                    | Annotation::Text { .. }
                                    | Annotation::Ruler { .. }
                            )
                        });
                if self_blur_dirty || later_blur_dirty {
                    let rebake_from = if self_blur_dirty { idx } else { idx + 1 };
                    if slider_dragging {
                        if self_blur_dirty {
                            shared.blur.defer_blur_idx = Some(idx);
                        }
                        shared.blur.pending_blur_rebake = Some(
                            shared
                                .blur
                                .pending_blur_rebake
                                .map_or(rebake_from, |prev| prev.min(rebake_from)),
                        );
                    } else {
                        shared.blur.clear_deferred();
                        shared.rebake_blurs_from(rebake_from);
                    }
                }
            }

            if !slider_dragging && ctx.input(|i| !i.pointer.any_down()) {
                shared.commit_slider_undo();
                shared.flush_pending_blur_rebake();
            }
        });

    (outcome, bar_rect)
}

#[allow(clippy::too_many_arguments)]
fn render_tool_and_action_buttons(
    ui: &mut egui::Ui,
    btn_sz: Vec2,
    vertical_bar: bool,
    cmd_held: bool,
    tools: &[ToolEntry; 12],
    t: &Strings,
    shared: &mut OverlayShared,
    outcome: &mut Option<OverlayOutcome>,
) {
    for &(tool, id_salt, tip_template, icon_kind) in tools {
        let resp = match icon_kind {
            ToolIconKind::Static(draw_fn) => m3_tool_button(
                ui,
                id_salt,
                btn_sz,
                shared.tools.active_tool == tool,
                tip_template,
                &shared.theme,
                draw_fn,
            ),
            ToolIconKind::Mod(draw_fn) => m3_tool_button(
                ui,
                id_salt,
                btn_sz,
                shared.tools.active_tool == tool,
                tip_template,
                &shared.theme,
                |p, r, c| draw_fn(p, r, c, cmd_held),
            ),
        };
        if resp.clicked() {
            shared.commit_pending_text();
            shared.cancel_pending_ruler_cal();
            if tool != shared.tools.active_tool {
                shared.close_translation_popup();
            }
            shared.tools.active_tool = tool;
            if tool == Tool::Ocr {
                shared.ocr.error = None;
                if shared.live_draw && !shared.has_live_background() {
                    shared.ocr.scanned_rect = None;
                }
                shared.ensure_ocr_started();
            }
        }
    }

    m3_divider(ui, &shared.theme, vertical_bar);

    let tip_undo = Strings::with_mod(t.act_undo);
    let tip_redo = Strings::with_mod(t.act_redo);
    let tip_copy = Strings::with_mod(t.act_copy);
    let tip_save = Strings::with_mod(t.act_save);

    if m3_action_button(ui, btn_sz, &tip_undo, &shared.theme, icons::draw_undo_icon)
        .clicked()
    {
        shared.undo();
    }
    if m3_action_button(ui, btn_sz, &tip_redo, &shared.theme, icons::draw_redo_icon)
        .clicked()
    {
        shared.redo();
    }
    if m3_action_button(ui, btn_sz, &tip_copy, &shared.theme, icons::draw_copy_icon).clicked()
    {
        if shared.live_draw {
            *outcome = Some(OverlayOutcome::LiveCopy);
        } else if shared.prepare_export_selection().is_some() {
            *outcome = Some(OverlayOutcome::CopyAndClose);
        }
    }
    if m3_action_button(ui, btn_sz, &tip_save, &shared.theme, icons::draw_save_icon)
        .clicked()
    {
        if shared.live_draw {
            *outcome = Some(OverlayOutcome::LiveSave);
        } else if shared.prepare_export_selection().is_some() {
            *outcome = Some(OverlayOutcome::SaveAndClose);
        }
    }
    if m3_action_button(
        ui,
        btn_sz,
        t.act_close,
        &shared.theme,
        icons::draw_close_icon,
    )
    .clicked()
    {
        *outcome = Some(OverlayOutcome::Close);
    }
}

pub(super) fn draw_error_banner(
    ctx: &egui::Context,
    shared: &OverlayShared,
    local_rect: Rect,
) {
    let Some((msg, _)) = &shared.status_error else {
        return;
    };
    let w = (msg.chars().count() as f32 * 7.4 + 32.0)
        .clamp(220.0, (local_rect.width() - 40.0).max(220.0));
    let pos = Pos2::new((local_rect.center().x - w * 0.5).max(16.0), 18.0);
    egui::Area::new(egui::Id::new("overlay_error_toast"))
        .fixed_pos(pos)
        .order(egui::Order::Tooltip)
        .show(ctx, |ui| {
            let r = Rect::from_min_size(pos, Vec2::new(w, 34.0));
            draw_m3_panel(ui.painter(), r, r.height() * 0.5, &shared.theme);
            ui.painter()
                .with_clip_rect(r.shrink2(Vec2::new(14.0, 0.0)))
                .text(
                    r.center(),
                    egui::Align2::CENTER_CENTER,
                    msg,
                    egui::FontId::proportional(13.0),
                    shared.theme.error,
                );
        });
}

pub(super) fn draw_ocr_floating_ui(
    ctx: &egui::Context,
    shared: &mut OverlayShared,
    local_rect: Rect,
    toolbar_rect: Option<Rect>,
    global_to_local: &dyn Fn(Pos2) -> Pos2,
) {
    let t = Strings::for_lang(shared.lang);

    if let Some((msg, _)) = &shared.ocr.toast {
        let w = (msg.chars().count() as f32 * 7.6 + 32.0)
            .clamp(160.0, (local_rect.width() - 40.0).max(160.0));
        let top_y = if shared.status_error.is_some() { 60.0 } else { 18.0 };
        let pos = Pos2::new((local_rect.center().x - w * 0.5).max(16.0), top_y);
        egui::Area::new(egui::Id::new("ocr_copied_toast"))
            .fixed_pos(pos)
            .order(egui::Order::Tooltip)
            .show(ctx, |ui| {
                let r = Rect::from_min_size(pos, Vec2::new(w, 34.0));
                draw_m3_panel(ui.painter(), r, r.height() * 0.5, &shared.theme);
                ui.painter().text(
                    r.center(),
                    egui::Align2::CENTER_CENTER,
                    msg,
                    egui::FontId::proportional(13.0),
                    shared.theme.accent,
                );
            });
    }

    if shared.tools.active_tool != Tool::Ocr
        || shared.input.mode != super::Mode::Annotating
    {
        return;
    }

    let Some(sel_global) = shared.input.selection else {
        return;
    };
    let sel_local = Rect::from_min_max(
        global_to_local(sel_global.min),
        global_to_local(sel_global.max),
    )
    .intersect(local_rect);

    if shared.is_ocr_busy() {
        let msg = t.ocr_scanning;
        let w = (msg.chars().count() as f32 * 7.4 + 28.0).clamp(140.0, 320.0);
        let pos = Pos2::new(
            (sel_local.center().x - w * 0.5).clamp(12.0, (local_rect.max.x - w - 12.0).max(12.0)),
            (sel_local.top() + 12.0).clamp(12.0, (local_rect.max.y - 44.0).max(12.0)),
        );
        egui::Area::new(egui::Id::new("ocr_status_pill"))
            .fixed_pos(pos)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let r = Rect::from_min_size(pos, Vec2::new(w, 30.0));
                draw_m3_panel(ui.painter(), r, r.height() * 0.5, &shared.theme);
                ui.painter().text(
                    r.center(),
                    egui::Align2::CENTER_CENTER,
                    msg,
                    egui::FontId::proportional(12.5),
                    shared.theme.on_surface,
                );
            });
        return;
    }

    if shared.ocr.lines.is_empty() && shared.ocr.scanned_rect.is_some() {
        let msg = if let Some(err) = &shared.ocr.error {
            format!("{err}  •  {}", t.ocr_error_hint)
        } else {
            t.ocr_no_text.to_string()
        };
        let is_err = shared.ocr.error.is_some();
        let w = (msg.chars().count() as f32 * 7.2 + 28.0)
            .clamp(140.0, (local_rect.width() - 40.0).max(140.0));
        let pos = Pos2::new(
            (sel_local.center().x - w * 0.5).clamp(12.0, (local_rect.max.x - w - 12.0).max(12.0)),
            (sel_local.top() + 12.0).clamp(12.0, (local_rect.max.y - 44.0).max(12.0)),
        );
        egui::Area::new(egui::Id::new("ocr_empty_pill"))
            .fixed_pos(pos)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let r = Rect::from_min_size(pos, Vec2::new(w, 30.0));
                draw_m3_panel(ui.painter(), r, r.height() * 0.5, &shared.theme);
                ui.painter().text(
                    r.center(),
                    egui::Align2::CENTER_CENTER,
                    msg,
                    egui::FontId::proportional(12.5),
                    if is_err {
                        shared.theme.error
                    } else {
                        with_alpha(shared.theme.on_surface, 185)
                    },
                );
            });
        return;
    }

    if shared.ocr.translation_popup.is_some() {
        draw_translation_popup(ctx, shared, sel_local, local_rect, toolbar_rect, global_to_local);
        return;
    }

    let selected = shared.selected_ocr_text();
    if selected.is_empty() {
        return;
    }

    let copy_label = t.ocr_copy_text;
    let translate_label = t.ocr_translate;
    let font_id = egui::FontId::proportional(13.0);
    let (copy_w, translate_w) = ctx.fonts(|f| {
        let cw = f
            .layout_no_wrap(copy_label.to_string(), font_id.clone(), Color32::WHITE)
            .size()
            .x;
        let tw = f
            .layout_no_wrap(translate_label.to_string(), font_id.clone(), Color32::WHITE)
            .size()
            .x;
        ((cw + 28.0).max(96.0), (tw + 28.0).max(96.0))
    });
    let btn_gap = 8.0;
    let h = 32.0;
    let total_w = copy_w + btn_gap + translate_w;
    let min_x = 12.0;
    let max_x = (local_rect.max.x - total_w - 12.0).max(12.0);
    let min_y = 12.0;
    let max_y = (local_rect.max.y - h - 12.0).max(12.0);

    let sel_local_union =
        if let (Some(a), Some(b)) = (shared.ocr.sel_anchor, shared.ocr.sel_focus) {
            let mut ul: Option<Rect> = None;
            for hr in crate::ocr::selection_highlight_rects(&shared.ocr.lines, a, b) {
                let lr = Rect::from_min_max(global_to_local(hr.min), global_to_local(hr.max));
                if local_rect.intersects(lr) {
                    ul = Some(match ul {
                        Some(prev) => prev.union(lr),
                        None => lr,
                    });
                }
            }
            ul
        } else {
            None
        };

    let pos = position_ocr_popup(
        Vec2::new(total_w, h),
        sel_local_union,
        sel_local,
        toolbar_rect,
        min_x,
        max_x,
        min_y,
        max_y,
    );

    let mut copy_clicked = false;
    let mut translate_clicked = false;
    egui::Area::new(egui::Id::new("ocr_copy_text_pill"))
        .fixed_pos(pos)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            let copy_rect = Rect::from_min_size(pos, Vec2::new(copy_w, h));
            let tr_rect = Rect::from_min_size(
                Pos2::new(copy_rect.right() + btn_gap, pos.y),
                Vec2::new(translate_w, h),
            );
            copy_clicked = draw_ocr_floating_pill_btn(
                ctx,
                ui,
                egui::Id::new("ocr_copy_text_btn"),
                copy_rect,
                copy_label,
                13.0,
                true,
                &shared.theme,
            );
            translate_clicked = draw_ocr_floating_pill_btn(
                ctx,
                ui,
                egui::Id::new("ocr_translate_text_btn"),
                tr_rect,
                translate_label,
                13.0,
                true,
                &shared.theme,
            );
        });
    if copy_clicked {
        shared.copy_selected_ocr_text();
        ctx.request_repaint();
    } else if translate_clicked {
        shared.start_translation_for_current_selection();
        ctx.request_repaint();
    }
}

#[allow(clippy::too_many_arguments)]
fn position_ocr_popup(
    size: Vec2,
    anchor_local: Option<Rect>,
    sel_local: Rect,
    toolbar_rect: Option<Rect>,
    min_x: f32,
    max_x: f32,
    min_y: f32,
    max_y: f32,
) -> Pos2 {
    let w = size.x;
    let h = size.y;
    let anchor_x = anchor_local.map_or(sel_local.center().x, |u| u.center().x);
    let cand_x = (anchor_x - w * 0.5).clamp(min_x, max_x);
    let mut candidates = Vec::with_capacity(4);
    if let Some(u) = anchor_local {
        candidates.push(Pos2::new(cand_x, (u.bottom() + 10.0).clamp(min_y, max_y)));
        candidates.push(Pos2::new(cand_x, (u.top() - h - 10.0).clamp(min_y, max_y)));
    }
    candidates.push(Pos2::new(
        (sel_local.center().x - w * 0.5).clamp(min_x, max_x),
        (sel_local.bottom() - h - 12.0).clamp(min_y, max_y),
    ));
    candidates.push(Pos2::new(
        (sel_local.center().x - w * 0.5).clamp(min_x, max_x),
        (sel_local.top() + 12.0).clamp(min_y, max_y),
    ));
    candidates
        .into_iter()
        .find(|&p| {
            let r = Rect::from_min_size(p, size);
            toolbar_rect.is_none_or(|tb| !tb.expand(6.0).intersects(r))
        })
        .unwrap_or_else(|| {
            let fallback_y = toolbar_rect.map_or(
                (sel_local.bottom() - h - 12.0).clamp(min_y, max_y),
                |tb| {
                    if tb.top() > h + 24.0 {
                        (tb.top() - h - 10.0).clamp(min_y, max_y)
                    } else {
                        (tb.bottom() + 10.0).clamp(min_y, max_y)
                    }
                },
            );
            Pos2::new(cand_x, fallback_y)
        })
}

#[allow(clippy::too_many_arguments)]
fn draw_ocr_floating_pill_btn(
    ctx: &egui::Context,
    ui: &mut egui::Ui,
    id: egui::Id,
    rect: Rect,
    label: &str,
    font_size: f32,
    with_panel_shadow: bool,
    theme: &ThemeColors,
) -> bool {
    let resp = ui.interact(rect, id, egui::Sense::click());
    let hovered = resp.hovered();
    let clicked = resp.clicked();
    let pressed = button_press_hold(ctx, id, resp.is_pointer_button_down_on(), clicked);
    if hovered {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let stretch = spring_stretch_scale(ctx, id, hovered, pressed);
    let draw_rect = Rect::from_center_size(
        rect.center(),
        Vec2::new(rect.width() * stretch.x, rect.height() * stretch.y),
    );
    let radius = morph_radius(ctx, id, draw_rect.height(), pressed);

    if with_panel_shadow {
        draw_m3_panel(ui.painter(), draw_rect, radius, theme);
        if pressed {
            ui.painter().rect_filled(draw_rect, radius, theme.accent);
        } else if hovered {
            ui.painter()
                .rect_filled(draw_rect, radius, with_alpha(theme.accent, 34));
        }
    } else {
        let bg = if pressed {
            theme.accent
        } else if hovered {
            theme.hover_container()
        } else {
            theme.surface_container_high
        };
        ui.painter().rect_filled(draw_rect, radius, bg);
    }

    let text_col = if pressed {
        theme.on_accent
    } else if with_panel_shadow || hovered {
        theme.accent
    } else {
        theme.on_surface
    };
    ui.painter().text(
        draw_rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(font_size),
        text_col,
    );
    clicked
}

fn draw_translation_popup(
    ctx: &egui::Context,
    shared: &mut OverlayShared,
    sel_local: Rect,
    local_rect: Rect,
    toolbar_rect: Option<Rect>,
    global_to_local: &dyn Fn(Pos2) -> Pos2,
) {
    let t = Strings::for_lang(shared.lang);
    let (anchor_global, just_opened, src_lang, target_code, body_text, is_loading, is_ready, is_error) = {
        let Some(popup) = &shared.ocr.translation_popup else {
            return;
        };
        let target_code = shared.translate_lang.short_code();
        match &popup.state {
            TranslationPopupState::Loading => (
                popup.anchor_global,
                popup.just_opened,
                None,
                target_code,
                t.ocr_translating.to_string(),
                true,
                false,
                false,
            ),
            TranslationPopupState::Ready(res) => {
                let src = res
                    .detected_lang
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                (
                    popup.anchor_global,
                    popup.just_opened,
                    src,
                    res.target_lang.short_code(),
                    res.translated_text.clone(),
                    false,
                    true,
                    false,
                )
            }
            TranslationPopupState::Error(err) => (
                popup.anchor_global,
                popup.just_opened,
                None,
                target_code,
                format!(
                    "{}: {err}\n\n{}",
                    t.ocr_translate_failed, t.ocr_translate_offline_hint
                ),
                false,
                false,
                true,
            ),
        }
    };

    let pad_x = 12.0;
    let pad_y = 10.0;
    let header_h = 24.0;
    let tile_pad_x = 10.0;
    let tile_pad_y = 8.0;
    let btn_gap = 8.0;
    let copy_label = t.ocr_copy_translation;
    let save_label = t.ocr_replace_text;
    let btn_font = egui::FontId::proportional(12.5);
    let (mut copy_w, mut replace_w) = ctx.fonts(|f| {
        let cw = f
            .layout_no_wrap(copy_label.to_string(), btn_font.clone(), Color32::WHITE)
            .size()
            .x;
        let rw = f
            .layout_no_wrap(save_label.to_string(), btn_font.clone(), Color32::WHITE)
            .size()
            .x;
        ((cw + 24.0).max(88.0), (rw + 24.0).max(88.0))
    });
    let card_w = 320.0_f32
        .max(copy_w + btn_gap + replace_w + pad_x * 2.0)
        .clamp(300.0, 380.0)
        .min((local_rect.width() - 24.0).max(220.0));
    let avail_footer_w = (card_w - pad_x * 2.0 - btn_gap).max(120.0);
    if copy_w + replace_w > avail_footer_w {
        let sc = avail_footer_w / (copy_w + replace_w);
        copy_w *= sc;
        replace_w *= sc;
    }
    let inner_text_w = (card_w - pad_x * 2.0 - tile_pad_x * 2.0).max(120.0);
    let body_font = egui::FontId::proportional(13.5);
    let text_h = ctx.fonts(|f| {
        let job = egui::text::LayoutJob::simple(
            body_text.clone(),
            body_font.clone(),
            Color32::WHITE,
            inner_text_w,
        );
        f.layout_job(job).size().y
    });
    let max_scroll_h = if is_ready { 142.0 } else { 112.0 };
    let tile_h = (text_h + tile_pad_y * 2.0 + 4.0).clamp(40.0, max_scroll_h + tile_pad_y * 2.0);
    let footer_part = if is_ready { 8.0 + 28.0 } else { 0.0 };
    let card_h = (pad_y * 2.0 + header_h + 6.0 + tile_h + footer_part).min(240.0);
    let actual_tile_h = (card_h - pad_y * 2.0 - header_h - 6.0 - footer_part).max(36.0);

    let anchor_local = Rect::from_min_max(
        global_to_local(anchor_global.min),
        global_to_local(anchor_global.max),
    );
    let min_x = 12.0;
    let max_x = (local_rect.max.x - card_w - 12.0).max(12.0);
    let min_y = 12.0;
    let max_y = (local_rect.max.y - card_h - 12.0).max(12.0);
    let pos = position_ocr_popup(
        Vec2::new(card_w, card_h),
        Some(anchor_local),
        sel_local,
        toolbar_rect,
        min_x,
        max_x,
        min_y,
        max_y,
    );
    let card_rect = Rect::from_min_size(Pos2::new(pos.x.round(), pos.y.round()), Vec2::new(card_w, card_h));

    let mut close_clicked = false;
    let mut copy_clicked = false;
    let mut replace_clicked = false;

    if let Some(popup) = &mut shared.ocr.translation_popup {
        popup.just_opened = false;
    }

    egui::Area::new(egui::Id::new("ocr_translation_popup"))
        .fixed_pos(card_rect.min)
        .constrain(false)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            draw_m3_panel(ui.painter(), card_rect, 16.0, &shared.theme);

            // Header row
            let header_rect = Rect::from_min_size(
                Pos2::new(card_rect.left() + pad_x, card_rect.top() + pad_y),
                Vec2::new(card_w - pad_x * 2.0, header_h),
            );
            let hdr_col = if is_error {
                shared.theme.error
            } else {
                shared.theme.accent
            };
            let hdr_font = egui::FontId::proportional(12.0);
            let mut hx = header_rect.left() + 2.0;
            let hy = header_rect.center().y;
            if let Some(src) = &src_lang {
                let src_g = ui
                    .painter()
                    .layout_no_wrap(src.clone(), hdr_font.clone(), hdr_col);
                let sw = src_g.size().x;
                let sh = src_g.size().y;
                ui.painter().galley(Pos2::new(hx, hy - sh * 0.5), src_g, hdr_col);
                hx += sw + 4.0;
            }
            icons::draw_arrow_right_small_icon(
                ui.painter(),
                Rect::from_center_size(Pos2::new(hx + 6.0, hy), Vec2::splat(12.0)),
                hdr_col,
            );
            hx += 16.0;
            ui.painter().text(
                Pos2::new(hx, hy),
                egui::Align2::LEFT_CENTER,
                target_code,
                hdr_font,
                hdr_col,
            );

            let close_rect = Rect::from_center_size(
                Pos2::new(header_rect.right() - 12.0, header_rect.center().y),
                Vec2::splat(24.0),
            );
            let close_resp = ui.interact(
                close_rect,
                egui::Id::new("ocr_translation_close_btn"),
                egui::Sense::click(),
            );
            let c_hov = close_resp.hovered();
            let c_press = button_press_hold(
                ctx,
                egui::Id::new("ocr_tr_close_morph"),
                close_resp.is_pointer_button_down_on(),
                close_resp.clicked(),
            );
            if c_hov {
                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let close_scale = spring_stretch_scale(
                ctx,
                egui::Id::new("ocr_tr_close_morph"),
                c_hov,
                c_press,
            );
            let close_draw = Rect::from_center_size(
                close_rect.center(),
                Vec2::new(
                    close_rect.width() * close_scale.x,
                    close_rect.height() * close_scale.y,
                ),
            );
            let c_r = morph_radius(
                ctx,
                egui::Id::new("ocr_tr_close_morph"),
                close_draw.height(),
                c_press,
            );
            let c_bg = if c_press {
                shared.theme.accent
            } else if c_hov {
                shared.theme.hover_container()
            } else {
                shared.theme.surface_container_high
            };
            ui.painter().rect_filled(close_draw, c_r, c_bg);
            let icon_col = if c_press {
                shared.theme.on_accent
            } else if c_hov {
                shared.theme.accent
            } else {
                with_alpha(shared.theme.on_surface, 200)
            };
            icons::draw_close_icon(
                ui.painter(),
                Rect::from_center_size(close_draw.center(), Vec2::splat(13.0)),
                icon_col,
            );
            close_clicked = close_resp.clicked();

            // Borderless tonal tile
            let tile_rect = Rect::from_min_size(
                Pos2::new(card_rect.left() + pad_x, header_rect.bottom() + 6.0),
                Vec2::new(card_w - pad_x * 2.0, actual_tile_h),
            );
            ui.painter()
                .rect_filled(tile_rect, CornerRadius::same(10), shared.theme.surface_container_high);
            let tile_inner = tile_rect.shrink2(Vec2::new(tile_pad_x, tile_pad_y));
            let text_color = if is_error {
                shared.theme.error
            } else if is_loading {
                with_alpha(shared.theme.on_surface, 175)
            } else {
                shared.theme.on_surface
            };
            ui.scope_builder(egui::UiBuilder::new().max_rect(tile_inner), |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("ocr_translation_scroll")
                    .max_height(tile_inner.height().max(20.0))
                    .show(ui, |ui| {
                        ui.set_width(tile_inner.width());
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&body_text)
                                    .font(body_font.clone())
                                    .color(text_color),
                            )
                            .wrap(),
                        );
                    });
            });

            // Footer Copy & Replace pill buttons when Ready
            if is_ready {
                let btn_y = tile_rect.bottom() + 8.0;
                let replace_rect = Rect::from_min_size(
                    Pos2::new(tile_rect.right() - replace_w, btn_y),
                    Vec2::new(replace_w, 28.0),
                );
                let copy_rect = Rect::from_min_size(
                    Pos2::new(replace_rect.left() - btn_gap - copy_w, btn_y),
                    Vec2::new(copy_w, 28.0),
                );
                copy_clicked = draw_ocr_floating_pill_btn(
                    ctx,
                    ui,
                    egui::Id::new("ocr_translation_copy_btn"),
                    copy_rect,
                    copy_label,
                    12.5,
                    false,
                    &shared.theme,
                );
                replace_clicked = draw_ocr_floating_pill_btn(
                    ctx,
                    ui,
                    egui::Id::new("ocr_translation_replace_btn"),
                    replace_rect,
                    save_label,
                    12.5,
                    false,
                    &shared.theme,
                );
            }
        });

    let clicked_outside = !just_opened
        && ctx.input(|i| {
            i.pointer.primary_clicked()
                && i.pointer.interact_pos().is_some_and(|p| {
                    !card_rect.contains(p) && toolbar_rect.is_none_or(|tb| !tb.contains(p))
                })
        });

    if close_clicked || clicked_outside {
        shared.close_translation_popup();
        ctx.request_repaint();
    } else if copy_clicked {
        shared.copy_translation_text();
        ctx.request_repaint();
    } else if replace_clicked {
        shared.apply_translation_replacement();
        ctx.request_repaint();
    }
}

pub(super) fn draw_ruler_calibration_popup(
    ctx: &egui::Context,
    shared: &mut OverlayShared,
    local_rect: Rect,
    toolbar_rect: Option<Rect>,
    offset: Vec2,
    view_scale: f32,
) {
    let (mid_global, px_len, just_opened, invalid_input) = match &shared.input.pending_ruler_cal {
        Some(cal) => (
            Pos2::new((cal.start.x + cal.end.x) * 0.5, (cal.start.y + cal.end.y) * 0.5),
            cal.px_len,
            cal.just_opened,
            cal.invalid_input,
        ),
        None => return,
    };

    let shifted = mid_global + offset;
    let mid_local = Pos2::new(shifted.x * view_scale, shifted.y * view_scale);
    if !local_rect.contains(mid_local) {
        return;
    }

    let t = Strings::for_lang(shared.lang);
    let pop_w = 228.0;
    let pop_h = 84.0;
    let min_x = (mid_local.x - pop_w * 0.5).clamp(12.0, (local_rect.max.x - pop_w - 12.0).max(12.0));
    let min_y = if mid_local.y + 18.0 + pop_h <= local_rect.max.y - 12.0 {
        mid_local.y + 18.0
    } else {
        (mid_local.y - pop_h - 18.0).clamp(12.0, (local_rect.max.y - pop_h - 12.0).max(12.0))
    };
    let pop_rect = Rect::from_min_size(Pos2::new(min_x.round(), min_y.round()), Vec2::new(pop_w, pop_h));

    let mut should_commit = false;
    let mut should_cancel = false;

    egui::Area::new(egui::Id::new("ruler_calibration_popup"))
        .fixed_pos(pop_rect.min)
        .constrain(false)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            draw_m3_panel(ui.painter(), pop_rect, 16.0, &shared.theme);
            let inner = pop_rect.shrink2(Vec2::new(10.0, 8.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.label(
                    egui::RichText::new(format!("{}  ({} px)", t.ruler_cal_title, px_len.round() as u32))
                        .size(11.5)
                        .color(with_alpha(shared.theme.on_surface, 190)),
                );

                let frame = egui::Frame::NONE
                    .fill(shared.theme.surface_container_high)
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(egui::Margin::symmetric(8, 4));
                let frame = if invalid_input {
                    frame.stroke(Stroke::new(1.2_f32, shared.theme.error))
                } else {
                    frame
                };
                frame.show(ui, |ui| {
                        ui.set_width(inner.width() - 16.0);
                        if let Some(cal) = &mut shared.input.pending_ruler_cal {
                            cal.just_opened = false;
                            let resp = ui.add(
                                egui::TextEdit::singleline(&mut cal.buf)
                                    .desired_width(inner.width() - 16.0)
                                    .font(egui::FontId::proportional(13.5))
                                    .text_color(shared.theme.on_surface)
                                    .frame(false),
                            );
                            if resp.changed() {
                                cal.invalid_input = false;
                            }
                            if just_opened {
                                resp.request_focus();
                            }
                        }
                    });

                ui.label(
                    egui::RichText::new(t.ruler_cal_hint)
                        .size(10.5)
                        .color(with_alpha(shared.theme.on_surface, 150)),
                );
            });
        });

    let clicked_outside = !just_opened
        && ctx.input(|i| {
            i.pointer.primary_clicked()
                && i.pointer.interact_pos().is_some_and(|p| {
                    !pop_rect.contains(p) && toolbar_rect.is_none_or(|tb| !tb.contains(p))
                })
        });
    if clicked_outside {
        let is_empty = shared
            .input
            .pending_ruler_cal
            .as_ref()
            .is_some_and(|c| c.buf.trim().is_empty());
        if is_empty {
            should_cancel = true;
        } else {
            should_commit = true;
        }
    }

    if should_commit {
        shared.commit_pending_ruler_cal();
    } else if should_cancel {
        shared.cancel_pending_ruler_cal();
    }
}

pub(super) fn draw_ruler_cal_status_pill(
    ctx: &egui::Context,
    shared: &mut OverlayShared,
    local_rect: Rect,
    toolbar_rect: Option<Rect>,
) {
    if shared.tools.active_tool != Tool::Ruler
        || shared.input.mode != super::Mode::Annotating
        || shared.input.pending_ruler_cal.is_some()
    {
        return;
    }
    let Some(cal) = &shared.tools.ruler_calibration else {
        return;
    };

    let t = Strings::for_lang(shared.lang);
    let label = if cal.unit.is_empty() {
        format!("{}  •  {}", t.ruler_cal_active, t.ruler_cal_reset)
    } else {
        format!("{} ({})  •  {}", t.ruler_cal_active, cal.unit, t.ruler_cal_reset)
    };
    let w = (label.chars().count() as f32 * 7.2 + 28.0).clamp(132.0, 280.0);
    let h = 28.0;
    let (x, y) = if let Some(tb) = toolbar_rect {
        let cx = (tb.center().x - w * 0.5).clamp(12.0, (local_rect.max.x - w - 12.0).max(12.0));
        let cy = if tb.top() > h + 18.0 {
            tb.top() - h - 8.0
        } else {
            (tb.bottom() + 8.0).clamp(12.0, (local_rect.max.y - h - 12.0).max(12.0))
        };
        (cx, cy)
    } else {
        ((local_rect.center().x - w * 0.5).max(12.0), 14.0)
    };
    let pos = Pos2::new(x, y);
    let mut reset_clicked = false;
    egui::Area::new(egui::Id::new("ruler_cal_status_pill"))
        .fixed_pos(pos)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            let r = Rect::from_min_size(pos, Vec2::new(w, h));
            reset_clicked = draw_ocr_floating_pill_btn(
                ctx,
                ui,
                egui::Id::new("ruler_cal_reset_btn"),
                r,
                &label,
                12.0,
                true,
                &shared.theme,
            );
        });
    if reset_clicked {
        shared.tools.ruler_calibration = None;
        ctx.request_repaint();
    }
}

fn m3_divider(ui: &mut egui::Ui, theme: &ThemeColors, vertical_bar: bool) {
    let div_col = with_alpha(theme.outline, 100);
    if vertical_bar {
        let (div_rect, _) = ui.allocate_exact_size(Vec2::new(24.0, 6.0), egui::Sense::hover());
        ui.painter().line_segment(
            [
                Pos2::new(div_rect.left(), div_rect.center().y),
                Pos2::new(div_rect.right(), div_rect.center().y),
            ],
            Stroke::new(1.0_f32, div_col),
        );
    } else {
        let (div_rect, _) = ui.allocate_exact_size(Vec2::new(6.0, 22.0), egui::Sense::hover());
        ui.painter().line_segment(
            [
                Pos2::new(div_rect.center().x, div_rect.top()),
                Pos2::new(div_rect.center().x, div_rect.bottom()),
            ],
            Stroke::new(1.0_f32, div_col),
        );
    }
}

pub(super) fn compute_pending_editor_metrics(
    ctx: &egui::Context,
    shared: &OverlayShared,
    local_rect: Rect,
    offset: Vec2,
    view_scale: f32,
) -> Option<(PendingEditorMetrics, Rect)> {
    let pending = shared.input.pending_text.as_ref()?;
    let shifted = pending.pos + offset;
    let local_pt = Pos2::new(shifted.x * view_scale, shifted.y * view_scale);
    if !local_rect.contains(local_pt) {
        return None;
    }
    let (font_size, edit_font, orig_wrap) = match &pending.original {
        Some((_, Annotation::Text { size, font, box_size, .. })) => {
            (*size, *font, box_size.map(|s| s.x))
        }
        _ => (
            text_font_size_for_thickness(shared.tools.thickness),
            shared.text_font,
            None,
        ),
    };
    let font_id = egui::FontId::new(
        font_size,
        crate::annotations::paint::resolve_text_font_family(ctx, edit_font),
    );
    let wrap_limit = orig_wrap.unwrap_or(EDITOR_MAX_WRAP_W).max(24.0);
    let (galley_sz, row_h) = ctx.fonts(|f| {
        let job = egui::text::LayoutJob::simple(
            pending.buf.clone(),
            font_id.clone(),
            Color32::WHITE,
            wrap_limit,
        );
        let g = f.layout_job(job);
        (g.size(), f.row_height(&font_id))
    });
    let box_w = if let Some(w) = orig_wrap {
        w.max(24.0)
    } else {
        (galley_sz.x.ceil() + 8.0).clamp(24.0, EDITOR_MAX_WRAP_W)
    };
    let box_h = galley_sz.y.max(row_h).ceil();
    let metrics = PendingEditorMetrics {
        box_w,
        box_h,
        font_size,
        edit_font,
        orig_wrap,
    };
    let local_box = pending_editor_local_rect(pending, &metrics, local_rect, offset, view_scale);
    let inv_scale = 1.0 / view_scale.max(0.1);
    let live_box = Rect::from_min_max(
        Pos2::new(local_box.min.x * inv_scale, local_box.min.y * inv_scale) - offset,
        Pos2::new(local_box.max.x * inv_scale, local_box.max.y * inv_scale) - offset,
    );
    Some((metrics, live_box))
}
