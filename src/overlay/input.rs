use egui::{CursorIcon, Pos2, Rect, Vec2};

use crate::annotations::history::AnnotationCommand;
use crate::annotations::{text_box_and_content_rects, Annotation, RulerMode, TextPlacement, Tool};
use crate::settings::RulerUnit;

use super::{
    DragAction, Mode, OverlayShared, PendingRulerCalibration, PendingText, ResizeHandle,
};

#[allow(clippy::too_many_arguments)]
fn place_step_annotation(shared: &mut OverlayShared, pos: Pos2) {
    let prev_step = shared.tools.step_counter;
    let ann = Annotation::Step {
        pos,
        number: prev_step,
        color: shared.tools.active_color,
        radius: shared.step_radius(),
    };
    shared.annotations.push(ann);
    shared.tools.step_counter = prev_step + 1;
    shared.push_undo_cmd(AnnotationCommand::Push {
        ann: None,
        prev_step,
        next_step: shared.tools.step_counter,
    });
    shared.input.last_edited_idx = Some(shared.annotations.len() - 1);
    shared.input.selected_annotation = None;
}

fn hit_selected_control_point(
    shared: &OverlayShared,
    pos: Pos2,
    mon_scale: f32,
    blur_only: bool,
) -> Option<(usize, usize)> {
    let idx = shared.input.selected_annotation?;
    let ann = shared.annotations.get(idx)?;
    if blur_only && !matches!(ann, Annotation::Blur { .. }) {
        return None;
    }
    ann.control_points()
        .into_iter()
        .enumerate()
        .find(|(_, cp)| cp.distance(pos) <= 12.0 * mon_scale)
        .map(|(h, _)| (idx, h))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_canvas_pointer(
    ctx: &egui::Context,
    ui: &mut egui::Ui,
    shared: &mut OverlayShared,
    local_rect: Rect,
    virtual_rect: Rect,
    mon_offset: Vec2,
    mon_scale: f32,
    shift_held: bool,
    cmd_held: bool,
) {
    let resp = ui.allocate_rect(local_rect, egui::Sense::click_and_drag());
    let to_global = |p: Pos2| -> Pos2 { (mon_offset + p.to_vec2() * mon_scale).to_pos2() };

    if shared.input.mode == Mode::WindowSelect {
        ctx.set_cursor_icon(CursorIcon::PointingHand);
        if let Some(hover_global) = shared.input.hover_pos {
            if let Some(win) = shared.windows.iter().find(|w| w.rect.contains(hover_global)) {
                shared.input.selection = Some(win.rect);
                shared.hovered_window_label = Some(win.label.clone());
            } else {
                shared.input.selection = None;
                shared.hovered_window_label = None;
            }
        }
        if resp.clicked() && shared.input.selection.is_some() {
            shared.input.mode = Mode::Annotating;
        }
        return;
    }

    if shared.input.mode == Mode::Selecting {
        ctx.set_cursor_icon(CursorIcon::Crosshair);
        if resp.drag_started() {
            shared.input.drag_start = ctx
                .input(|i| i.pointer.press_origin())
                .or_else(|| resp.interact_pointer_pos())
                .map(to_global);
        }
        if resp.dragged()
            && let (Some(a), Some(b)) = (
                shared.input.drag_start,
                resp.interact_pointer_pos().map(to_global),
            )
        {
            shared.input.selection = Some(Rect::from_two_pos(a, b).intersect(virtual_rect));
        }
        if resp.drag_stopped() {
            if let Some(sel) = shared.input.selection {
                if sel.width() >= 12.0 && sel.height() >= 12.0 {
                    shared.input.mode = Mode::Annotating;
                } else {
                    shared.input.selection = None;
                }
            }
            shared.input.drag_start = None;
        }
        return;
    }

    // Mode::Annotating
    if shared.input.pending_ruler_cal.is_some() || shared.ocr.translation_popup.is_some() {
        ctx.set_cursor_icon(CursorIcon::Default);
        return;
    }

    if shared.tools.active_tool == Tool::Ocr {
        let over_text = shared.input.hover_pos.is_some_and(|hp| {
            shared
                .ocr
                .lines
                .iter()
                .any(|l| l.rect.expand(4.0).contains(hp))
        });
        if shared.is_ocr_busy() && shared.ocr.lines.is_empty() {
            ctx.set_cursor_icon(CursorIcon::Progress);
        } else if over_text || resp.dragged() {
            ctx.set_cursor_icon(CursorIcon::Text);
        } else {
            ctx.set_cursor_icon(CursorIcon::Default);
        }
        if resp.triple_clicked()
            && let Some(pos) = resp.interact_pointer_pos().map(to_global)
        {
            shared.ocr.mod_tap_started = None;
            shared.close_translation_popup();
            let win_rects: Vec<Rect> = shared.windows.iter().map(|w| w.rect).collect();
            if let Some(c) = crate::ocr::hit_test_anchor(&shared.ocr.lines, pos, &win_rects)
                && let Some((first, last)) =
                    crate::ocr::block_range_for_cursor(&shared.ocr.lines, c)
            {
                shared.ocr.sel_anchor = Some(first);
                shared.ocr.sel_focus = Some(last);
                if cmd_held {
                    shared.start_translation_for_current_selection();
                }
            }
        } else if resp.double_clicked()
            && let Some(pos) = resp.interact_pointer_pos().map(to_global)
        {
            shared.ocr.mod_tap_started = None;
            shared.close_translation_popup();
            let win_rects: Vec<Rect> = shared.windows.iter().map(|w| w.rect).collect();
            if let Some(c) = crate::ocr::hit_test_anchor(&shared.ocr.lines, pos, &win_rects) {
                let flat = crate::ocr::flatten_words(&shared.ocr.lines);
                if let Some(fw) = flat.get(c.word_idx) {
                    let chars: Vec<char> = fw.word.text.chars().collect();
                    let len = chars.len();
                    let (mut c0, mut c1) = (0usize, len);
                    if len >= 2 {
                        let lead = chars.iter().take_while(|ch| !ch.is_alphanumeric()).count();
                        let trail = chars.iter().rev().take_while(|ch| !ch.is_alphanumeric()).count();
                        if lead + trail < len && c.char_idx >= lead && c.char_idx <= len - trail {
                            c0 = lead;
                            c1 = len - trail;
                        }
                    }
                    shared.ocr.sel_anchor = Some(crate::ocr::TextCursor {
                        word_idx: c.word_idx,
                        char_idx: c0,
                    });
                    shared.ocr.sel_focus = Some(crate::ocr::TextCursor {
                        word_idx: c.word_idx,
                        char_idx: c1,
                    });
                    if cmd_held {
                        shared.start_translation_for_current_selection();
                    }
                }
            }
        } else if resp.drag_started() {
            shared.ocr.mod_tap_started = None;
            shared.close_translation_popup();
            if let Some(start) = ctx
                .input(|i| i.pointer.press_origin())
                .or_else(|| resp.interact_pointer_pos())
                .map(to_global)
            {
                if shift_held
                    && let Some(anchor) = shared.ocr.sel_anchor
                {
                    if let Some(c) =
                        crate::ocr::hit_test_cursor_in_scope(&shared.ocr.lines, start, anchor)
                    {
                        shared.ocr.sel_focus = Some(c);
                    }
                } else {
                    let win_rects: Vec<Rect> = shared.windows.iter().map(|w| w.rect).collect();
                    if let Some(c) =
                        crate::ocr::hit_test_anchor(&shared.ocr.lines, start, &win_rects)
                    {
                        shared.ocr.sel_anchor = Some(c);
                        shared.ocr.sel_focus = Some(c);
                    } else {
                        shared.ocr.sel_anchor = None;
                        shared.ocr.sel_focus = None;
                    }
                }
            }
        } else if resp.dragged() {
            if let Some(curr) = resp.interact_pointer_pos().map(to_global) {
                if let Some(anchor) = shared.ocr.sel_anchor {
                    if let Some(c) =
                        crate::ocr::hit_test_cursor_in_scope(&shared.ocr.lines, curr, anchor)
                    {
                        shared.ocr.sel_focus = Some(c);
                    }
                } else {
                    let win_rects: Vec<Rect> = shared.windows.iter().map(|w| w.rect).collect();
                    if let Some(c) =
                        crate::ocr::hit_test_anchor(&shared.ocr.lines, curr, &win_rects)
                    {
                        shared.ocr.sel_anchor = Some(c);
                        shared.ocr.sel_focus = Some(c);
                    }
                }
            }
        } else if resp.drag_stopped() {
            if cmd_held && !shared.selected_ocr_text().is_empty() {
                shared.start_translation_for_current_selection();
            }
        } else if resp.clicked() {
            shared.ocr.mod_tap_started = None;
            if shift_held
                && let Some(anchor) = shared.ocr.sel_anchor
                && let Some(pos) = resp.interact_pointer_pos().map(to_global)
                && let Some(c) =
                    crate::ocr::hit_test_cursor_in_scope(&shared.ocr.lines, pos, anchor)
            {
                shared.ocr.sel_focus = Some(c);
            } else {
                shared.close_translation_popup();
                shared.ocr.sel_anchor = None;
                shared.ocr.sel_focus = None;
            }
        }
        return;
    }

    if shared.tools.active_tool == Tool::Text
        && resp.clicked()
        && let Some(pos) = resp.interact_pointer_pos().map(to_global)
    {
        if shared.input.pending_text.is_some() {
            shared.commit_pending_text();
        } else if let Some(idx) = shared
            .annotations
            .iter()
            .rposition(|a| matches!(a, Annotation::Text { .. }) && a.hit_test(pos))
        {
            shared.open_text_for_edit(idx);
        } else {
            shared.input.pending_text = Some(PendingText {
                pos,
                arrow_to: None,
                placement: TextPlacement::LeftTop,
                buf: String::new(),
                just_opened: true,
                original: None,
            });
        }
    }

    if (shared.tools.active_tool == Tool::Pen || shared.tools.active_tool == Tool::Marker)
        && resp.clicked()
        && let Some(pos) = resp.interact_pointer_pos().map(to_global)
    {
        let ann = match shared.tools.active_tool {
            Tool::Pen => Annotation::Pen {
                points: vec![pos],
                color: shared.tools.active_color,
                thickness: shared.tools.thickness,
                dashed: cmd_held,
            },
            _ => Annotation::Marker {
                points: vec![pos],
                color: shared.tools.active_color,
                thickness: shared.tools.thickness,
                dashed: cmd_held,
            },
        };
        let step = shared.tools.step_counter;
        shared.annotations.push(ann);
        shared.push_undo_cmd(AnnotationCommand::Push {
            ann: None,
            prev_step: step,
            next_step: step,
        });
        shared.input.last_edited_idx = Some(shared.annotations.len() - 1);
        shared.input.selected_annotation = None;
    }

    if shared.tools.active_tool == Tool::Step
        && resp.clicked()
        && let Some(pos) = resp.interact_pointer_pos().map(to_global)
    {
        place_step_annotation(shared, pos);
    }

    if shared.tools.active_tool == Tool::Move
        && resp.double_clicked()
        && let Some(pos) = resp.interact_pointer_pos().map(to_global)
    {
        shared.commit_pending_text();
        if let Some(idx) = shared
            .annotations
            .iter()
            .rposition(|a| matches!(a, Annotation::Text { .. }) && a.hit_test(pos))
        {
            shared.open_text_for_edit(idx);
        }
    } else if shared.tools.active_tool == Tool::Move
        && resp.clicked()
        && let Some(pos) = resp.interact_pointer_pos().map(to_global)
    {
        shared.input.selected_annotation = shared.annotations.iter().rposition(|a| a.hit_test(pos));
        if shared.input.selected_annotation.is_some() {
            shared.input.last_edited_idx = shared.input.selected_annotation;
        }
    }

    let cursor = match shared.tools.active_tool {
        Tool::Move => {
            if shared.input.drag_action.is_some() {
                CursorIcon::Grabbing
            } else {
                CursorIcon::Default
            }
        }
        Tool::Text => CursorIcon::Text,
        _ => CursorIcon::Crosshair,
    };
    ctx.set_cursor_icon(cursor);

    if resp.drag_started() {
        let start_pos = ctx
            .input(|i| i.pointer.press_origin())
            .or_else(|| resp.interact_pointer_pos())
            .map(to_global);
        if let Some(pos) = start_pos {
            shared.commit_pending_text();
            shared.input.drag_start = Some(pos);
            shared.input.drag_curr = Some(pos);
            shared.input.shift_anchor_idx = None;

            match shared.tools.active_tool {
                Tool::Move => {
                    if let Some((idx, handle_idx)) =
                        hit_selected_control_point(shared, pos, mon_scale, false)
                    {
                        shared.input.drag_orig_ann =
                            shared.annotations.get(idx).cloned().map(|a| (idx, a));
                        shared.input.last_edited_idx = Some(idx);
                        shared.input.drag_action =
                            Some(DragAction::EditAnnotationHandle { idx, handle_idx });
                    } else if let Some(handle) = (!shared.live_draw)
                        .then(|| {
                            shared
                                .input
                                .selection
                                .and_then(|s| hit_resize_handle(s, pos, 12.0 * mon_scale))
                        })
                        .flatten()
                    {
                        shared.input.drag_action = Some(DragAction::ResizeSelection { handle });
                    } else if !shared.live_draw
                        && shared
                            .input
                            .selection
                            .is_some_and(|s| hit_selection_border(s, pos))
                    {
                        shared.input.drag_orig_sel = shared.input.selection;
                        shared.input.drag_action =
                            Some(DragAction::MoveSelectionAndAll { last_pos: pos });
                    } else if let Some(idx) = shared.annotations.iter().rposition(|a| a.hit_test(pos))
                    {
                        shared.input.drag_orig_ann = Some((idx, shared.annotations[idx].clone()));
                        shared.input.selected_annotation = Some(idx);
                        shared.input.last_edited_idx = Some(idx);
                        shared.input.drag_action =
                            Some(DragAction::MoveAnnotation { idx, last_pos: pos });
                    } else {
                        shared.input.selected_annotation = None;
                    }
                }
                Tool::Pen => {
                    shared.input.drag_action = Some(DragAction::DrawAnnotation);
                    shared.input.in_progress = Some(Annotation::Pen {
                        points: vec![pos],
                        color: shared.tools.active_color,
                        thickness: shared.tools.thickness,
                        dashed: cmd_held,
                    });
                }
                Tool::Marker => {
                    shared.input.drag_action = Some(DragAction::DrawAnnotation);
                    shared.input.in_progress = Some(Annotation::Marker {
                        points: vec![pos],
                        color: shared.tools.active_color,
                        thickness: shared.tools.thickness,
                        dashed: cmd_held,
                    });
                }
                Tool::Text => {
                    shared.input.drag_action = Some(DragAction::TextCallout);
                }
                Tool::Step => {
                    place_step_annotation(shared, pos);
                    shared.input.drag_start = None;
                }
                Tool::Blur => {
                    if let Some((idx, handle_idx)) =
                        hit_selected_control_point(shared, pos, mon_scale, true)
                    {
                        shared.input.drag_orig_ann =
                            shared.annotations.get(idx).cloned().map(|a| (idx, a));
                        shared.input.last_edited_idx = Some(idx);
                        shared.input.drag_action =
                            Some(DragAction::EditAnnotationHandle { idx, handle_idx });
                    } else {
                        shared.input.drag_action = Some(DragAction::DrawAnnotation);
                    }
                }
                Tool::Line | Tool::Arrow | Tool::Ellipse | Tool::Rect => {
                    shared.input.drag_action = Some(DragAction::DrawAnnotation);
                }
                Tool::Ruler => {
                    shared.input.drag_action = Some(if cmd_held {
                        DragAction::DrawRulerCalibrate
                    } else {
                        DragAction::DrawAnnotation
                    });
                }
                Tool::Ocr => {}
            }
        }
    }

    if resp.dragged()
        && let Some(curr) = resp.interact_pointer_pos().map(to_global)
    {
        shared.input.drag_curr = Some(curr);
        match shared.input.drag_action {
            Some(DragAction::EditAnnotationHandle { idx, handle_idx }) => {
                let snap_deg = shared.snap_angle_deg as f32;
                if let Some(ann) = shared.annotations.get_mut(idx) {
                    let target_pos = if shift_held {
                        match ann {
                            Annotation::Line { start, end, .. }
                            | Annotation::Arrow { start, end, .. }
                            | Annotation::Ruler { start, end, .. } => {
                                let anchor = if handle_idx == 0 { *end } else { *start };
                                snap_angle(anchor, curr, snap_deg)
                            }
                            Annotation::Text {
                                pos,
                                text,
                                size,
                                placement,
                                font,
                                box_size,
                                ..
                            } if handle_idx == 5 => {
                                let layout = text_box_and_content_rects(
                                    *pos, text, *size, *placement, *font, *box_size,
                                );
                                snap_angle(layout.content_rect.center(), curr, snap_deg)
                            }
                            _ => curr,
                        }
                    } else {
                        curr
                    };
                    ann.move_control_point(handle_idx, target_pos);
                }
                shared.refresh_ruler_label(idx);
                if matches!(
                    shared.annotations.get(idx),
                    Some(
                        Annotation::Blur { .. }
                            | Annotation::Text { .. }
                            | Annotation::Ruler { .. }
                    )
                ) {
                    shared.blur.defer_blur_idx = Some(idx);
                    shared.blur.pending_blur_rebake = Some(idx);
                }
            }
            Some(DragAction::ResizeSelection { handle }) => {
                if let Some(sel) = &mut shared.input.selection {
                    *sel = apply_resize(*sel, handle, curr, virtual_rect);
                }
            }
            Some(DragAction::MoveSelectionAndAll { last_pos }) => {
                if let Some(sel) = &mut shared.input.selection {
                    let raw_delta = curr - last_pos;
                    let dx = raw_delta.x.clamp(
                        virtual_rect.left() - sel.left(),
                        virtual_rect.right() - sel.right(),
                    );
                    let dy = raw_delta.y.clamp(
                        virtual_rect.top() - sel.top(),
                        virtual_rect.bottom() - sel.bottom(),
                    );
                    let delta = Vec2::new(dx, dy);
                    *sel = sel.translate(delta);
                    for ann in &mut shared.annotations {
                        ann.translate(delta);
                    }
                }
                shared.input.drag_action =
                    Some(DragAction::MoveSelectionAndAll { last_pos: curr });
            }
            Some(DragAction::MoveAnnotation { idx, last_pos }) => {
                let delta = curr - last_pos;
                if let Some(ann) = shared.annotations.get_mut(idx) {
                    ann.translate(delta);
                }
                shared.input.drag_action = Some(DragAction::MoveAnnotation { idx, last_pos: curr });
                if matches!(
                    shared.annotations.get(idx),
                    Some(
                        Annotation::Blur { .. }
                            | Annotation::Text { .. }
                            | Annotation::Ruler { .. }
                    )
                ) {
                    shared.blur.defer_blur_idx = Some(idx);
                    shared.blur.pending_blur_rebake = Some(idx);
                }
            }
            Some(DragAction::TextCallout) => {
                if let Some(start) = shared.input.drag_start {
                    shared.input.drag_curr = Some(if shift_held {
                        snap_angle(start, curr, shared.snap_angle_deg as f32)
                    } else {
                        curr
                    });
                }
            }
            Some(DragAction::DrawRulerCalibrate) => {
                if let Some(start) = shared.input.drag_start {
                    let end = if shift_held {
                        snap_angle(start, curr, shared.snap_angle_deg as f32)
                    } else {
                        curr
                    };
                    let px_len = shared.measure_segment_px(start, end);
                    shared.input.in_progress = Some(Annotation::Ruler {
                        start,
                        end,
                        color: shared.tools.active_color,
                        font_size: shared.ruler_font_size(),
                        label: format!("{} px -> ?", px_len.round() as u32),
                        mode: RulerMode::Pixels,
                    });
                }
            }
            Some(DragAction::DrawAnnotation) => {
                if let Some(start) = shared.input.drag_start {
                    let snap_deg = shared.snap_angle_deg as f32;
                    match shared.tools.active_tool {
                        Tool::Pen | Tool::Marker => {
                            let freehand = match &mut shared.input.in_progress {
                                Some(Annotation::Pen { points, dashed, .. })
                                | Some(Annotation::Marker { points, dashed, .. }) => {
                                    Some((points, dashed))
                                }
                                _ => None,
                            };
                            if let Some((points, dashed)) = freehand {
                                *dashed = cmd_held;
                                if shift_held {
                                    let anchor_idx = *shared
                                        .input
                                        .shift_anchor_idx
                                        .get_or_insert(points.len().saturating_sub(1));
                                    if let Some(&anchor) = points.get(anchor_idx) {
                                        let snapped = snap_angle(anchor, curr, snap_deg);
                                        points.truncate(anchor_idx + 1);
                                        points.push(snapped);
                                    }
                                } else {
                                    shared.input.shift_anchor_idx = None;
                                    if points.last().is_none_or(|p| p.distance(curr) > 3.5) {
                                        points.push(curr);
                                    }
                                }
                            }
                        }
                        Tool::Line => {
                            let end = if shift_held {
                                snap_angle(start, curr, snap_deg)
                            } else {
                                curr
                            };
                            shared.input.in_progress = Some(Annotation::Line {
                                start,
                                end,
                                color: shared.tools.active_color,
                                thickness: shared.tools.thickness,
                                dashed: cmd_held,
                            });
                        }
                        Tool::Arrow => {
                            let end = if shift_held {
                                snap_angle(start, curr, snap_deg)
                            } else {
                                curr
                            };
                            shared.input.in_progress = Some(Annotation::Arrow {
                                start,
                                end,
                                color: shared.tools.active_color,
                                thickness: shared.tools.thickness,
                                dashed: cmd_held,
                            });
                        }
                        Tool::Ellipse => {
                            let rect = if shift_held {
                                circle_from_center(start, curr)
                            } else {
                                Rect::from_two_pos(start, curr)
                            };
                            shared.input.in_progress = Some(Annotation::Ellipse {
                                rect,
                                color: shared.tools.active_color,
                                thickness: shared.tools.thickness,
                                filled: cmd_held,
                            });
                        }
                        Tool::Rect => {
                            let end = if shift_held {
                                snap_square(start, curr)
                            } else {
                                curr
                            };
                            shared.input.in_progress = Some(Annotation::Rect {
                                rect: Rect::from_two_pos(start, end),
                                color: shared.tools.active_color,
                                thickness: shared.tools.thickness,
                                filled: cmd_held,
                            });
                        }
                        Tool::Blur => {
                            let end = if shift_held {
                                snap_square(start, curr)
                            } else {
                                curr
                            };
                            shared.input.in_progress = Some(Annotation::Blur {
                                rect: Rect::from_two_pos(start, end),
                                radius: shared.blur_radius(),
                                pixelate: cmd_held,
                            });
                        }
                        Tool::Ruler => {
                            let end = if shift_held {
                                snap_angle(start, curr, snap_deg)
                            } else {
                                curr
                            };
                            let mode = if let Some(cal) = &shared.tools.ruler_calibration {
                                RulerMode::Calibrated {
                                    units_per_px: cal.units_per_px,
                                    unit: cal.unit.clone(),
                                }
                            } else {
                                match shared.ruler_unit {
                                    RulerUnit::Px => RulerMode::Pixels,
                                    RulerUnit::Mm => RulerMode::Millimeters,
                                    RulerUnit::Cm => RulerMode::Centimeters,
                                    RulerUnit::Inch => RulerMode::Inches,
                                }
                            };
                            let label = shared.format_ruler_for(start, end, &mode);
                            shared.input.in_progress = Some(Annotation::Ruler {
                                start,
                                end,
                                color: shared.tools.active_color,
                                font_size: shared.ruler_font_size(),
                                label,
                                mode,
                            });
                        }
                        _ => {}
                    }
                }
            }
            None => {}
        }
    }

    if resp.drag_stopped() {
        if matches!(shared.input.drag_action, Some(DragAction::DrawRulerCalibrate)) {
            let preview = shared.input.in_progress.take();
            if let Some(Annotation::Ruler {
                start,
                end,
                color,
                font_size,
                ..
            }) = preview
            {
                let px_len = shared.measure_segment_px(start, end);
                if px_len >= 2.0 {
                    shared.input.pending_ruler_cal = Some(PendingRulerCalibration {
                        start,
                        end,
                        px_len,
                        color,
                        font_size,
                        buf: String::new(),
                        just_opened: true,
                        invalid_input: false,
                    });
                }
            }
        } else if matches!(shared.input.drag_action, Some(DragAction::TextCallout))
            && let (Some(start), Some(curr)) = (shared.input.drag_start, shared.input.drag_curr)
        {
            let (text_pos, arrow_to, placement) = if start.distance(curr) >= 10.0 {
                (curr, Some(start), TextPlacement::from_drag(start, curr))
            } else {
                (start, None, TextPlacement::LeftTop)
            };
            shared.input.pending_text = Some(PendingText {
                pos: text_pos,
                arrow_to,
                placement,
                buf: String::new(),
                just_opened: true,
                original: None,
            });
        }
        if let Some(mut ann) = shared.input.in_progress.take() {
            match &mut ann {
                Annotation::Pen { points, .. } | Annotation::Marker { points, .. }
                    if points.len() > 4 =>
                {
                    *points = crate::annotations::simplify_rdp(points, 0.85);
                }
                _ => {}
            }
            let step = shared.tools.step_counter;
            let is_blur = matches!(ann, Annotation::Blur { .. });
            let new_idx = shared.annotations.len();
            shared.annotations.push(ann);
            shared.push_undo_cmd(AnnotationCommand::Push {
                ann: None,
                prev_step: step,
                next_step: step,
            });
            shared.input.last_edited_idx = Some(new_idx);
            shared.input.selected_annotation = if is_blur { Some(new_idx) } else { None };
            if is_blur && shared.live_draw && !shared.has_live_background() {
                shared.blur.need_live_blur_capture = true;
            } else {
                shared.rebake_blurs_from(new_idx);
            }
        } else if let Some(action) = shared.input.drag_action {
            match action {
                DragAction::MoveAnnotation { idx, .. }
                | DragAction::EditAnnotationHandle { idx, .. } => {
                    if let Some((orig_idx, old)) = shared.input.drag_orig_ann.take()
                        && orig_idx == idx
                        && idx < shared.annotations.len()
                        && old != shared.annotations[idx]
                    {
                        shared.push_undo_cmd(AnnotationCommand::Replace { idx, swapped: old });
                    }
                    shared.blur.clear_deferred();
                    shared.rebake_blurs_from(idx);
                }
                DragAction::MoveSelectionAndAll { .. } => {
                    if let (Some(orig_sel), Some(cur_sel)) =
                        (shared.input.drag_orig_sel.take(), shared.input.selection)
                    {
                        let delta = cur_sel.min - orig_sel.min;
                        if delta.length_sq() > 1e-4 && !shared.annotations.is_empty() {
                            shared.push_undo_cmd(AnnotationCommand::TranslateAll { delta });
                        }
                    }
                    shared.blur.clear_deferred();
                    shared.rebake_blurs_from(0);
                }
                DragAction::ResizeSelection { .. }
                    if shared
                        .annotations
                        .iter()
                        .any(|a| matches!(a, Annotation::Ruler { .. })) =>
                {
                    shared.blur.clear_deferred();
                    shared.rebake_ruler_blurs();
                }
                _ => {}
            }
        }
        shared.input.drag_orig_ann = None;
        shared.input.drag_orig_sel = None;
        shared.input.drag_start = None;
        shared.input.drag_curr = None;
        shared.input.drag_action = None;
        shared.input.shift_anchor_idx = None;
    }
}

pub(super) fn hit_selection_border(sel: Rect, pos: Pos2) -> bool {
    let outer = sel.expand(10.0);
    let inner = sel.shrink(10.0);
    outer.contains(pos) && !inner.contains(pos)
}

pub(super) fn hit_resize_handle(sel: Rect, pos: Pos2, tol: f32) -> Option<ResizeHandle> {
    let handles = [
        (ResizeHandle::TopLeft, sel.left_top()),
        (ResizeHandle::Top, Pos2::new(sel.center().x, sel.top())),
        (ResizeHandle::TopRight, sel.right_top()),
        (ResizeHandle::Right, Pos2::new(sel.right(), sel.center().y)),
        (ResizeHandle::BottomRight, sel.right_bottom()),
        (ResizeHandle::Bottom, Pos2::new(sel.center().x, sel.bottom())),
        (ResizeHandle::BottomLeft, sel.left_bottom()),
        (ResizeHandle::Left, Pos2::new(sel.left(), sel.center().y)),
    ];
    handles
        .into_iter()
        .find(|(_, p)| p.distance(pos) <= tol)
        .map(|(h, _)| h)
}

pub(super) fn apply_resize(sel: Rect, handle: ResizeHandle, pos: Pos2, bounds: Rect) -> Rect {
    let p = pos.clamp(bounds.min, bounds.max);
    let min_size = 24.0;
    let mut left = sel.left();
    let mut right = sel.right();
    let mut top = sel.top();
    let mut bottom = sel.bottom();

    match handle {
        ResizeHandle::TopLeft => {
            left = p.x.min(right - min_size);
            top = p.y.min(bottom - min_size);
        }
        ResizeHandle::Top => {
            top = p.y.min(bottom - min_size);
        }
        ResizeHandle::TopRight => {
            right = p.x.max(left + min_size);
            top = p.y.min(bottom - min_size);
        }
        ResizeHandle::Right => {
            right = p.x.max(left + min_size);
        }
        ResizeHandle::BottomRight => {
            right = p.x.max(left + min_size);
            bottom = p.y.max(top + min_size);
        }
        ResizeHandle::Bottom => {
            bottom = p.y.max(top + min_size);
        }
        ResizeHandle::BottomLeft => {
            left = p.x.min(right - min_size);
            bottom = p.y.max(top + min_size);
        }
        ResizeHandle::Left => {
            left = p.x.min(right - min_size);
        }
    }

    Rect::from_min_max(Pos2::new(left, top), Pos2::new(right, bottom))
}

pub(super) fn snap_square(start: Pos2, curr: Pos2) -> Pos2 {
    let dx = curr.x - start.x;
    let dy = curr.y - start.y;
    let side = dx.abs().max(dy.abs());
    Pos2::new(start.x + side * dx.signum(), start.y + side * dy.signum())
}

pub(super) fn circle_from_center(center: Pos2, curr: Pos2) -> Rect {
    let r = center.distance(curr);
    Rect::from_center_size(center, Vec2::splat(r * 2.0))
}

pub(super) fn snap_angle(start: Pos2, curr: Pos2, snap_deg: f32) -> Pos2 {
    let d = curr - start;
    let len = d.length();
    if len < 1.0 {
        return curr;
    }
    let step = snap_deg.clamp(1.0, 90.0).to_radians();
    let angle = (d.y.atan2(d.x) / step).round() * step;
    start + Vec2::new(len * angle.cos(), len * angle.sin())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_resize_all_handles_and_clamping() {
        let bounds = Rect::from_min_max(Pos2::ZERO, Pos2::new(1000.0, 800.0));
        let sel = Rect::from_min_max(Pos2::new(100.0, 100.0), Pos2::new(300.0, 300.0));

        let tl = apply_resize(sel, ResizeHandle::TopLeft, Pos2::new(50.0, 60.0), bounds);
        assert_eq!(tl, Rect::from_min_max(Pos2::new(50.0, 60.0), Pos2::new(300.0, 300.0)));

        // Cannot invert past min_size (24)
        let tl_clamp = apply_resize(sel, ResizeHandle::TopLeft, Pos2::new(500.0, 500.0), bounds);
        assert_eq!(tl_clamp.width(), 24.0);
        assert_eq!(tl_clamp.height(), 24.0);

        // Out-of-bounds right/bottom clamped to screen bounds
        let br = apply_resize(sel, ResizeHandle::BottomRight, Pos2::new(1500.0, 1200.0), bounds);
        assert_eq!(br.max, Pos2::new(1000.0, 800.0));

        let t = apply_resize(sel, ResizeHandle::Top, Pos2::new(200.0, 40.0), bounds);
        assert_eq!(t.top(), 40.0);
        assert_eq!(t.left(), 100.0);

        let b = apply_resize(sel, ResizeHandle::Bottom, Pos2::new(200.0, 450.0), bounds);
        assert_eq!(b.bottom(), 450.0);

        let l = apply_resize(sel, ResizeHandle::Left, Pos2::new(20.0, 200.0), bounds);
        assert_eq!(l.left(), 20.0);

        let r = apply_resize(sel, ResizeHandle::Right, Pos2::new(420.0, 200.0), bounds);
        assert_eq!(r.right(), 420.0);
    }

    #[test]
    fn snap_angle_and_square_geometry() {
        let s = Pos2::new(100.0, 100.0);
        let snapped_90 = snap_angle(s, Pos2::new(200.0, 115.0), 90.0);
        assert!((snapped_90.y - 100.0).abs() < 0.01);
        assert!(snapped_90.x > 199.0);

        let snapped_45 = snap_angle(s, Pos2::new(200.0, 195.0), 45.0);
        assert!(((snapped_45.x - 100.0) - (snapped_45.y - 100.0)).abs() < 0.5);

        let sq = snap_square(s, Pos2::new(150.0, 200.0));
        assert_eq!(sq, Pos2::new(200.0, 200.0));

        let circle = circle_from_center(s, Pos2::new(130.0, 140.0));
        assert_eq!(circle.center(), s);
        assert!((circle.width() - 100.0).abs() < 0.01);
        assert!((circle.height() - 100.0).abs() < 0.01);

        let zero_circle = circle_from_center(s, s);
        assert_eq!(zero_circle.center(), s);
        assert_eq!(zero_circle.size(), Vec2::ZERO);
    }

    #[test]
    fn hit_test_selection_handles_and_border() {
        let sel = Rect::from_min_max(Pos2::new(100.0, 100.0), Pos2::new(300.0, 200.0));
        assert_eq!(
            hit_resize_handle(sel, Pos2::new(102.0, 101.0), 12.0),
            Some(ResizeHandle::TopLeft)
        );
        assert_eq!(
            hit_resize_handle(sel, Pos2::new(200.0, 200.0), 12.0),
            Some(ResizeHandle::Bottom)
        );
        assert_eq!(hit_resize_handle(sel, Pos2::new(200.0, 150.0), 12.0), None);

        assert!(hit_selection_border(sel, Pos2::new(150.0, 100.0)));
        assert!(!hit_selection_border(sel, Pos2::new(200.0, 150.0)));
    }
}
