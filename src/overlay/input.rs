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
    pane_idx: usize,
    local_rect: Rect,
    _virtual_rect: Rect,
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
            shared.input.selecting_drag = shared.input.drag_start.is_some();
            shared.input.drag_pane_idx = shared.input.selecting_drag.then_some(pane_idx);
        }
        if resp.dragged()
            && let Some(curr) = shared
                .input
                .hover_pos
                .or_else(|| resp.interact_pointer_pos().map(to_global))
        {
            shared.update_active_drag(curr, shift_held, cmd_held);
        }
        if resp.drag_stopped() {
            shared.finish_active_drag();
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
            if shared.input.drag_action.is_some() {
                shared.input.drag_pane_idx = Some(pane_idx);
            }
        }
    }

    if resp.dragged()
        && let Some(curr) = shared
            .input
            .hover_pos
            .or_else(|| resp.interact_pointer_pos().map(to_global))
    {
        shared.update_active_drag(curr, shift_held, cmd_held);
    }

    if resp.drag_stopped() {
        shared.finish_active_drag();
    }
}

impl OverlayShared {
    pub(super) fn update_active_drag(&mut self, curr: Pos2, shift_held: bool, cmd_held: bool) {
        let virtual_rect = self.virtual_rect();
        if self.input.mode == Mode::Selecting {
            if self.input.selecting_drag
                && let Some(anchor) = self.input.drag_start
            {
                let monitors = self.monitor_bounds();
                self.input.selection = Some(clamp_selection_from_anchor(
                    anchor,
                    curr,
                    &monitors,
                    virtual_rect,
                ));
            }
            return;
        }

        self.input.drag_curr = Some(curr);
        match self.input.drag_action {
            Some(DragAction::EditAnnotationHandle { idx, handle_idx }) => {
                let snap_deg = self.snap_angle_deg as f32;
                if let Some(ann) = self.annotations.get_mut(idx) {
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
                self.refresh_ruler_label(idx);
                if matches!(
                    self.annotations.get(idx),
                    Some(
                        Annotation::Blur { .. }
                            | Annotation::Text { .. }
                            | Annotation::Ruler { .. }
                    )
                ) {
                    self.blur.defer_blur_idx = Some(idx);
                    self.blur.pending_blur_rebake = Some(idx);
                }
            }
            Some(DragAction::ResizeSelection { handle }) => {
                let monitors = self.monitor_bounds();
                if let Some(sel) = &mut self.input.selection {
                    *sel = apply_resize_in_monitors(*sel, handle, curr, &monitors, virtual_rect);
                }
            }
            Some(DragAction::MoveSelectionAndAll { last_pos }) => {
                let monitors = self.monitor_bounds();
                if let Some(sel) = &mut self.input.selection {
                    let delta =
                        clamp_move_selection_delta(*sel, curr - last_pos, &monitors, virtual_rect);
                    *sel = sel.translate(delta);
                    for ann in &mut self.annotations {
                        ann.translate(delta);
                    }
                }
                self.input.drag_action =
                    Some(DragAction::MoveSelectionAndAll { last_pos: curr });
            }
            Some(DragAction::MoveAnnotation { idx, last_pos }) => {
                let delta = curr - last_pos;
                if let Some(ann) = self.annotations.get_mut(idx) {
                    ann.translate(delta);
                }
                self.input.drag_action = Some(DragAction::MoveAnnotation { idx, last_pos: curr });
                if matches!(
                    self.annotations.get(idx),
                    Some(
                        Annotation::Blur { .. }
                            | Annotation::Text { .. }
                            | Annotation::Ruler { .. }
                    )
                ) {
                    self.blur.defer_blur_idx = Some(idx);
                    self.blur.pending_blur_rebake = Some(idx);
                }
            }
            Some(DragAction::TextCallout) => {
                if let Some(start) = self.input.drag_start {
                    self.input.drag_curr = Some(if shift_held {
                        snap_angle(start, curr, self.snap_angle_deg as f32)
                    } else {
                        curr
                    });
                }
            }
            Some(DragAction::DrawRulerCalibrate) => {
                if let Some(start) = self.input.drag_start {
                    let end = if shift_held {
                        snap_angle(start, curr, self.snap_angle_deg as f32)
                    } else {
                        curr
                    };
                    let px_len = self.measure_segment_px(start, end);
                    self.input.in_progress = Some(Annotation::Ruler {
                        start,
                        end,
                        color: self.tools.active_color,
                        font_size: self.ruler_font_size(),
                        label: format!("{} px -> ?", px_len.round() as u32),
                        mode: RulerMode::Pixels,
                    });
                }
            }
            Some(DragAction::DrawAnnotation) => {
                if let Some(start) = self.input.drag_start {
                    let snap_deg = self.snap_angle_deg as f32;
                    match self.tools.active_tool {
                        Tool::Pen | Tool::Marker => {
                            let freehand = match &mut self.input.in_progress {
                                Some(Annotation::Pen { points, dashed, .. })
                                | Some(Annotation::Marker { points, dashed, .. }) => {
                                    Some((points, dashed))
                                }
                                _ => None,
                            };
                            if let Some((points, dashed)) = freehand {
                                *dashed = cmd_held;
                                if shift_held {
                                    let anchor_idx = *self
                                        .input
                                        .shift_anchor_idx
                                        .get_or_insert(points.len().saturating_sub(1));
                                    if let Some(&anchor) = points.get(anchor_idx) {
                                        let snapped = snap_angle(anchor, curr, snap_deg);
                                        points.truncate(anchor_idx + 1);
                                        points.push(snapped);
                                    }
                                } else {
                                    self.input.shift_anchor_idx = None;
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
                            self.input.in_progress = Some(Annotation::Line {
                                start,
                                end,
                                color: self.tools.active_color,
                                thickness: self.tools.thickness,
                                dashed: cmd_held,
                            });
                        }
                        Tool::Arrow => {
                            let end = if shift_held {
                                snap_angle(start, curr, snap_deg)
                            } else {
                                curr
                            };
                            self.input.in_progress = Some(Annotation::Arrow {
                                start,
                                end,
                                color: self.tools.active_color,
                                thickness: self.tools.thickness,
                                dashed: cmd_held,
                            });
                        }
                        Tool::Ellipse => {
                            let rect = if shift_held {
                                circle_from_center(start, curr)
                            } else {
                                Rect::from_two_pos(start, curr)
                            };
                            self.input.in_progress = Some(Annotation::Ellipse {
                                rect,
                                color: self.tools.active_color,
                                thickness: self.tools.thickness,
                                filled: cmd_held,
                            });
                        }
                        Tool::Rect => {
                            let end = if shift_held {
                                snap_square(start, curr)
                            } else {
                                curr
                            };
                            self.input.in_progress = Some(Annotation::Rect {
                                rect: Rect::from_two_pos(start, end),
                                color: self.tools.active_color,
                                thickness: self.tools.thickness,
                                filled: cmd_held,
                            });
                        }
                        Tool::Blur => {
                            let end = if shift_held {
                                snap_square(start, curr)
                            } else {
                                curr
                            };
                            self.input.in_progress = Some(Annotation::Blur {
                                rect: Rect::from_two_pos(start, end),
                                radius: self.blur_radius(),
                                pixelate: cmd_held,
                            });
                        }
                        Tool::Ruler => {
                            let end = if shift_held {
                                snap_angle(start, curr, snap_deg)
                            } else {
                                curr
                            };
                            let mode = if let Some(cal) = &self.tools.ruler_calibration {
                                RulerMode::Calibrated {
                                    units_per_px: cal.units_per_px,
                                    unit: cal.unit.clone(),
                                }
                            } else {
                                match self.ruler_unit {
                                    RulerUnit::Px => RulerMode::Pixels,
                                    RulerUnit::Mm => RulerMode::Millimeters,
                                    RulerUnit::Cm => RulerMode::Centimeters,
                                    RulerUnit::Inch => RulerMode::Inches,
                                }
                            };
                            let label = self.format_ruler_for(start, end, &mode);
                            self.input.in_progress = Some(Annotation::Ruler {
                                start,
                                end,
                                color: self.tools.active_color,
                                font_size: self.ruler_font_size(),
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

    pub(super) fn finish_active_drag(&mut self) {
        if self.input.mode == Mode::Selecting {
            if !self.input.selecting_drag {
                return;
            }
            self.input.selecting_drag = false;
            self.input.drag_pane_idx = None;
            if let Some(sel) = self.input.selection {
                if sel.width() >= 12.0 && sel.height() >= 12.0 {
                    self.input.mode = Mode::Annotating;
                } else {
                    self.input.selection = None;
                }
            }
            self.input.drag_start = None;
            return;
        }

        if self.input.drag_action.is_none() {
            return;
        }

        if matches!(self.input.drag_action, Some(DragAction::DrawRulerCalibrate)) {
            let preview = self.input.in_progress.take();
            if let Some(Annotation::Ruler {
                start,
                end,
                color,
                font_size,
                ..
            }) = preview
            {
                let px_len = self.measure_segment_px(start, end);
                if px_len >= 2.0 {
                    self.input.pending_ruler_cal = Some(PendingRulerCalibration {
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
        } else if matches!(self.input.drag_action, Some(DragAction::TextCallout))
            && let (Some(start), Some(curr)) = (self.input.drag_start, self.input.drag_curr)
        {
            let (text_pos, arrow_to, placement) = if start.distance(curr) >= 10.0 {
                (curr, Some(start), TextPlacement::from_drag(start, curr))
            } else {
                (start, None, TextPlacement::LeftTop)
            };
            self.input.pending_text = Some(PendingText {
                pos: text_pos,
                arrow_to,
                placement,
                buf: String::new(),
                just_opened: true,
                original: None,
            });
        }
        if let Some(mut ann) = self.input.in_progress.take() {
            match &mut ann {
                Annotation::Pen { points, .. } | Annotation::Marker { points, .. }
                    if points.len() > 4 =>
                {
                    *points = crate::annotations::simplify_rdp(points, 0.85);
                }
                _ => {}
            }
            let step = self.tools.step_counter;
            let is_blur = matches!(ann, Annotation::Blur { .. });
            let new_idx = self.annotations.len();
            self.annotations.push(ann);
            self.push_undo_cmd(AnnotationCommand::Push {
                ann: None,
                prev_step: step,
                next_step: step,
            });
            self.input.last_edited_idx = Some(new_idx);
            self.input.selected_annotation = if is_blur { Some(new_idx) } else { None };
            if is_blur && self.live_draw && !self.has_live_background() {
                self.blur.need_live_blur_capture = true;
            } else {
                self.rebake_blurs_from(new_idx);
            }
        } else if let Some(action) = self.input.drag_action {
            match action {
                DragAction::MoveAnnotation { idx, .. }
                | DragAction::EditAnnotationHandle { idx, .. } => {
                    if let Some((orig_idx, old)) = self.input.drag_orig_ann.take()
                        && orig_idx == idx
                        && idx < self.annotations.len()
                        && old != self.annotations[idx]
                    {
                        self.push_undo_cmd(AnnotationCommand::Replace { idx, swapped: old });
                    }
                    self.blur.clear_deferred();
                    self.rebake_blurs_from(idx);
                }
                DragAction::MoveSelectionAndAll { .. } => {
                    if let (Some(orig_sel), Some(cur_sel)) =
                        (self.input.drag_orig_sel.take(), self.input.selection)
                    {
                        let delta = cur_sel.min - orig_sel.min;
                        if delta.length_sq() > 1e-4 && !self.annotations.is_empty() {
                            self.push_undo_cmd(AnnotationCommand::TranslateAll { delta });
                        }
                    }
                    self.blur.clear_deferred();
                    self.rebake_blurs_from(0);
                }
                DragAction::ResizeSelection { .. }
                    if self
                        .annotations
                        .iter()
                        .any(|a| matches!(a, Annotation::Ruler { .. })) =>
                {
                    self.blur.clear_deferred();
                    self.rebake_ruler_blurs();
                }
                _ => {}
            }
        }
        self.input.drag_orig_ann = None;
        self.input.drag_orig_sel = None;
        self.input.drag_start = None;
        self.input.drag_curr = None;
        self.input.drag_action = None;
        self.input.drag_pane_idx = None;
        self.input.shift_anchor_idx = None;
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

fn merge_intervals(intervals: &mut Vec<(f32, f32)>) {
    if intervals.is_empty() {
        return;
    }
    intervals.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut write = 0usize;
    for read in 1..intervals.len() {
        let next = intervals[read];
        if next.0 <= intervals[write].1 + 1.0 {
            intervals[write].1 = intervals[write].1.max(next.1);
        } else {
            write += 1;
            intervals[write] = next;
        }
    }
    intervals.truncate(write + 1);
}

fn allowed_x_span_for_y_range(
    y0: f32,
    y1: f32,
    anchor_x: f32,
    monitors: &[Rect],
) -> Option<(f32, f32)> {
    if monitors.is_empty() {
        return None;
    }
    let (ymin, ymax) = if y0 <= y1 { (y0, y1) } else { (y1, y0) };
    let mut cuts = vec![ymin, ymax];
    if ymax - ymin > 0.5 {
        for m in monitors {
            if m.min.y > ymin + 0.5 && m.min.y < ymax - 0.5 {
                cuts.push(m.min.y);
            }
            if m.max.y > ymin + 0.5 && m.max.y < ymax - 0.5 {
                cuts.push(m.max.y);
            }
        }
    }
    cuts.sort_by(f32::total_cmp);
    cuts.dedup_by(|a, b| (*a - *b).abs() < 0.5);

    let mut out: Option<(f32, f32)> = None;
    let strip_count = if cuts.len() < 2 { 1 } else { cuts.len() - 1 };
    for i in 0..strip_count {
        let y_mid = if cuts.len() < 2 {
            (ymin + ymax) * 0.5
        } else {
            (cuts[i] + cuts[i + 1]) * 0.5
        };
        let mut xs = Vec::new();
        for m in monitors {
            if m.min.y - 1.0 <= y_mid && y_mid <= m.max.y + 1.0 {
                xs.push((m.min.x, m.max.x));
            }
        }
        merge_intervals(&mut xs);
        let containing = xs
            .into_iter()
            .find(|&(x0, x1)| x0 - 1.0 <= anchor_x && anchor_x <= x1 + 1.0)?;
        out = Some(match out {
            Some((a0, a1)) => (a0.max(containing.0), a1.min(containing.1)),
            None => containing,
        });
    }
    out.filter(|&(a0, a1)| a0 <= a1)
}

fn allowed_y_span_for_x_range(
    x0: f32,
    x1: f32,
    anchor_y: f32,
    monitors: &[Rect],
) -> Option<(f32, f32)> {
    if monitors.is_empty() {
        return None;
    }
    let (xmin, xmax) = if x0 <= x1 { (x0, x1) } else { (x1, x0) };
    let mut cuts = vec![xmin, xmax];
    if xmax - xmin > 0.5 {
        for m in monitors {
            if m.min.x > xmin + 0.5 && m.min.x < xmax - 0.5 {
                cuts.push(m.min.x);
            }
            if m.max.x > xmin + 0.5 && m.max.x < xmax - 0.5 {
                cuts.push(m.max.x);
            }
        }
    }
    cuts.sort_by(f32::total_cmp);
    cuts.dedup_by(|a, b| (*a - *b).abs() < 0.5);

    let mut out: Option<(f32, f32)> = None;
    let strip_count = if cuts.len() < 2 { 1 } else { cuts.len() - 1 };
    for i in 0..strip_count {
        let x_mid = if cuts.len() < 2 {
            (xmin + xmax) * 0.5
        } else {
            (cuts[i] + cuts[i + 1]) * 0.5
        };
        let mut ys = Vec::new();
        for m in monitors {
            if m.min.x - 1.0 <= x_mid && x_mid <= m.max.x + 1.0 {
                ys.push((m.min.y, m.max.y));
            }
        }
        merge_intervals(&mut ys);
        let containing = ys
            .into_iter()
            .find(|&(y0, y1)| y0 - 1.0 <= anchor_y && anchor_y <= y1 + 1.0)?;
        out = Some(match out {
            Some((a0, a1)) => (a0.max(containing.0), a1.min(containing.1)),
            None => containing,
        });
    }
    out.filter(|&(a0, a1)| a0 <= a1)
}

pub(super) fn is_rect_covered_by_monitors(rect: Rect, monitors: &[Rect]) -> bool {
    if monitors.is_empty() {
        return true;
    }
    let Some((x0, x1)) = allowed_x_span_for_y_range(rect.top(), rect.bottom(), rect.center().x, monitors) else {
        return false;
    };
    x0 - 1.0 <= rect.left() && rect.right() <= x1 + 1.0
}

pub(super) fn clamp_selection_from_anchor(
    anchor: Pos2,
    curr: Pos2,
    monitors: &[Rect],
    virtual_rect: Rect,
) -> Rect {
    if monitors.len() <= 1 {
        return Rect::from_two_pos(anchor, curr).intersect(virtual_rect);
    }
    let anchor = anchor.clamp(virtual_rect.min, virtual_rect.max);
    let curr = curr.clamp(virtual_rect.min, virtual_rect.max);
    let raw = Rect::from_two_pos(anchor, curr);
    if is_rect_covered_by_monitors(raw, monitors) {
        return raw;
    }

    let cy_a = allowed_y_span_for_x_range(anchor.x, anchor.x, anchor.y, monitors)
        .map_or(anchor.y, |(y0, y1)| curr.y.clamp(y0, y1));
    let cx_a = allowed_x_span_for_y_range(anchor.y.min(cy_a), anchor.y.max(cy_a), anchor.x, monitors)
        .map_or(anchor.x, |(x0, x1)| curr.x.clamp(x0, x1));
    let cand_a = Pos2::new(cx_a, cy_a);

    let cx_b = allowed_x_span_for_y_range(anchor.y, anchor.y, anchor.x, monitors)
        .map_or(anchor.x, |(x0, x1)| curr.x.clamp(x0, x1));
    let cy_b = allowed_y_span_for_x_range(anchor.x.min(cx_b), anchor.x.max(cx_b), anchor.y, monitors)
        .map_or(anchor.y, |(y0, y1)| curr.y.clamp(y0, y1));
    let cand_b = Pos2::new(cx_b, cy_b);

    let dist_a = cand_a.distance_sq(curr);
    let dist_b = cand_b.distance_sq(curr);
    let best = if (dist_a - dist_b).abs() <= 1.0 {
        let area_a = (cand_a.x - anchor.x).abs() * (cand_a.y - anchor.y).abs();
        let area_b = (cand_b.x - anchor.x).abs() * (cand_b.y - anchor.y).abs();
        if area_a >= area_b { cand_a } else { cand_b }
    } else if dist_a < dist_b {
        cand_a
    } else {
        cand_b
    };

    Rect::from_two_pos(anchor, best)
}

pub(super) fn apply_resize_in_monitors(
    sel: Rect,
    handle: ResizeHandle,
    pos: Pos2,
    monitors: &[Rect],
    virtual_rect: Rect,
) -> Rect {
    if monitors.len() <= 1 {
        return apply_resize(sel, handle, pos, virtual_rect);
    }
    let min_size = 24.0;
    let p = pos.clamp(virtual_rect.min, virtual_rect.max);

    match handle {
        ResizeHandle::Left => {
            let (x0, _) = allowed_x_span_for_y_range(sel.top(), sel.bottom(), sel.center().x, monitors)
                .unwrap_or((virtual_rect.left(), virtual_rect.right()));
            let left = p.x.max(x0).min(sel.right() - min_size);
            Rect::from_min_max(Pos2::new(left, sel.top()), sel.right_bottom())
        }
        ResizeHandle::Right => {
            let (_, x1) = allowed_x_span_for_y_range(sel.top(), sel.bottom(), sel.center().x, monitors)
                .unwrap_or((virtual_rect.left(), virtual_rect.right()));
            let right = p.x.min(x1).max(sel.left() + min_size);
            Rect::from_min_max(sel.left_top(), Pos2::new(right, sel.bottom()))
        }
        ResizeHandle::Top => {
            let (y0, _) = allowed_y_span_for_x_range(sel.left(), sel.right(), sel.center().y, monitors)
                .unwrap_or((virtual_rect.top(), virtual_rect.bottom()));
            let top = p.y.max(y0).min(sel.bottom() - min_size);
            Rect::from_min_max(Pos2::new(sel.left(), top), sel.right_bottom())
        }
        ResizeHandle::Bottom => {
            let (_, y1) = allowed_y_span_for_x_range(sel.left(), sel.right(), sel.center().y, monitors)
                .unwrap_or((virtual_rect.top(), virtual_rect.bottom()));
            let bottom = p.y.min(y1).max(sel.top() + min_size);
            Rect::from_min_max(sel.left_top(), Pos2::new(sel.right(), bottom))
        }
        ResizeHandle::TopLeft
        | ResizeHandle::TopRight
        | ResizeHandle::BottomRight
        | ResizeHandle::BottomLeft => {
            let (anchor, constrained) = match handle {
                ResizeHandle::TopLeft => (
                    sel.right_bottom(),
                    Pos2::new(
                        p.x.min(sel.right() - min_size),
                        p.y.min(sel.bottom() - min_size),
                    ),
                ),
                ResizeHandle::TopRight => (
                    sel.left_bottom(),
                    Pos2::new(
                        p.x.max(sel.left() + min_size),
                        p.y.min(sel.bottom() - min_size),
                    ),
                ),
                ResizeHandle::BottomRight => (
                    sel.left_top(),
                    Pos2::new(
                        p.x.max(sel.left() + min_size),
                        p.y.max(sel.top() + min_size),
                    ),
                ),
                ResizeHandle::BottomLeft => (
                    sel.right_top(),
                    Pos2::new(
                        p.x.min(sel.right() - min_size),
                        p.y.max(sel.top() + min_size),
                    ),
                ),
                _ => unreachable!(),
            };
            let clamped = clamp_selection_from_anchor(anchor, constrained, monitors, virtual_rect);
            if clamped.width() >= min_size && clamped.height() >= min_size {
                clamped
            } else {
                sel
            }
        }
    }
}

pub(super) fn clamp_move_selection_delta(
    sel: Rect,
    raw_delta: Vec2,
    monitors: &[Rect],
    virtual_rect: Rect,
) -> Vec2 {
    let clamped_x = raw_delta.x.clamp(
        virtual_rect.left() - sel.left(),
        virtual_rect.right() - sel.right(),
    );
    let clamped_y = raw_delta.y.clamp(
        virtual_rect.top() - sel.top(),
        virtual_rect.bottom() - sel.bottom(),
    );
    let clamped = Vec2::new(clamped_x, clamped_y);
    if monitors.len() <= 1 || is_rect_covered_by_monitors(sel.translate(clamped), monitors) {
        return clamped;
    }

    let dx = if let Some((x0, x1)) =
        allowed_x_span_for_y_range(sel.top(), sel.bottom(), sel.center().x, monitors)
    {
        clamped.x.clamp((x0 - sel.left()).min(0.0), (x1 - sel.right()).max(0.0))
    } else {
        0.0
    };
    let moved_x = sel.translate(Vec2::new(dx, 0.0));
    let dy = if let Some((y0, y1)) =
        allowed_y_span_for_x_range(moved_x.left(), moved_x.right(), moved_x.center().y, monitors)
    {
        clamped.y.clamp((y0 - moved_x.top()).min(0.0), (y1 - moved_x.bottom()).max(0.0))
    } else {
        0.0
    };
    Vec2::new(dx, dy)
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

    #[test]
    fn vertical_mixed_size_monitors_clamp_selection_to_monitor_union() {
        // Top 1920x1080, Bottom 1512x982 centered below it
        let top = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1920.0, 1080.0));
        let bottom = Rect::from_min_max(Pos2::new(204.0, 1080.0), Pos2::new(1716.0, 2062.0));
        let monitors = [top, bottom];
        let virtual_rect = top.union(bottom);

        // 1) Dragging from bottom monitor up and past left/right edges clamps horizontally to [204, 1716]
        let from_bottom = clamp_selection_from_anchor(
            Pos2::new(800.0, 1500.0),
            Pos2::new(50.0, 200.0),
            &monitors,
            virtual_rect,
        );
        assert_eq!(from_bottom.left(), 204.0);
        assert_eq!(from_bottom.top(), 200.0);
        assert!(is_rect_covered_by_monitors(from_bottom, &monitors));

        // 2) Dragging from top monitor left overhang (x=50) downward stops at y=1080 (anchor does not shift)
        let from_overhang = clamp_selection_from_anchor(
            Pos2::new(50.0, 200.0),
            Pos2::new(500.0, 1500.0),
            &monitors,
            virtual_rect,
        );
        assert_eq!(from_overhang.left(), 50.0);
        assert_eq!(from_overhang.top(), 200.0);
        assert_eq!(from_overhang.bottom(), 1080.0);
        assert!(is_rect_covered_by_monitors(from_overhang, &monitors));

        // 3) Selecting purely on top monitor allows full [0, 1920] width
        let top_only = clamp_selection_from_anchor(
            Pos2::new(10.0, 100.0),
            Pos2::new(1900.0, 900.0),
            &monitors,
            virtual_rect,
        );
        assert_eq!(top_only.left(), 10.0);
        assert_eq!(top_only.right(), 1900.0);

        // 4) Resize handles and move stay strictly inside monitor union
        let spanning = Rect::from_min_max(Pos2::new(300.0, 400.0), Pos2::new(1500.0, 1500.0));
        let resized_left = apply_resize_in_monitors(
            spanning,
            ResizeHandle::Left,
            Pos2::new(50.0, 900.0),
            &monitors,
            virtual_rect,
        );
        assert_eq!(resized_left.left(), 204.0);
        assert!(is_rect_covered_by_monitors(resized_left, &monitors));

        let resized_tl = apply_resize_in_monitors(
            spanning,
            ResizeHandle::TopLeft,
            Pos2::new(50.0, 100.0),
            &monitors,
            virtual_rect,
        );
        assert_eq!(resized_tl.left(), 204.0);
        assert_eq!(resized_tl.top(), 100.0);
        assert!(is_rect_covered_by_monitors(resized_tl, &monitors));

        let delta = clamp_move_selection_delta(
            spanning,
            Vec2::new(-300.0, 0.0),
            &monitors,
            virtual_rect,
        );
        assert_eq!(delta.x, -96.0);
        assert!(is_rect_covered_by_monitors(spanning.translate(delta), &monitors));
    }

    #[test]
    fn horizontal_mixed_height_monitors_clamp_selection_vertically() {
        let left = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(2560.0, 1440.0));
        let right = Rect::from_min_max(Pos2::new(2560.0, 200.0), Pos2::new(4480.0, 1280.0));
        let monitors = [left, right];
        let virtual_rect = left.union(right);

        // Dragging from right monitor across to left monitor above y=200 clamps top to 200
        let sel = clamp_selection_from_anchor(
            Pos2::new(3000.0, 800.0),
            Pos2::new(1000.0, 50.0),
            &monitors,
            virtual_rect,
        );
        assert_eq!(sel.left(), 1000.0);
        assert_eq!(sel.top(), 200.0);
        assert!(is_rect_covered_by_monitors(sel, &monitors));
    }
}
