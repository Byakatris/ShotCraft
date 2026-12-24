pub mod history;
pub mod paint;
pub mod raster;
#[cfg(test)]
mod tests;

use std::f32::consts::TAU;
use std::sync::OnceLock;

use ab_glyph::{Font, FontArc, PxScale, ScaleFont};
use egui::{Color32, Pos2, Rect, Vec2};
use image::Rgba;

use crate::settings::TextFont;

pub use paint::{draw_egui_arrow, paint_annotations};
#[cfg(test)]
pub use raster::bake_text_blur_patch;
pub use raster::{bake_blur_patch, render_export};

pub const ROBOTO_FONT_BYTES: &[u8] = include_bytes!("../../assets/Roboto-Medium.ttf");

/// Shared visual constants used by both live GPU preview (`paint.rs`) and CPU export (`raster.rs`).
pub(crate) const MARKER_ALPHA: u8 = 105;
pub(crate) const MARKER_WIDTH_MULT: f32 = 3.8;
pub(crate) const TEXT_BG_RADIUS: f32 = 8.0;
pub(crate) const ARROW_HEAD_HALF_WIDTH_RATIO: f32 = 0.62;
pub(crate) const RULER_LINE_WIDTH: f32 = 1.6;
pub(crate) const RULER_CROSS_HALF: f32 = 6.5;
pub(crate) const RULER_PILL_RADIUS: f32 = 7.0;

#[derive(Clone)]
pub struct PositionedLine {
    pub text: String,
    pub origin: Pos2,
    pub width: f32,
}

#[derive(Clone)]
pub struct TextLayout {
    pub box_rect: Rect,
    pub content_rect: Rect,
    pub lines: Vec<PositionedLine>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ArrowGeometry {
    pub wing_l: Pos2,
    pub wing_r: Pos2,
}

/// Shared arrowhead geometry computation used identically by GPU preview and CPU export.
pub(crate) fn compute_arrow_geometry(
    start: Pos2,
    end: Pos2,
    stroke_width_px: f32,
    scale: f32,
) -> Option<ArrowGeometry> {
    let dir = end - start;
    let len = dir.length();
    if len < 2.0 {
        return None;
    }
    let unit = dir / len;
    let perp = Vec2::new(-unit.y, unit.x);
    let head_len = arrow_head_len(stroke_width_px, scale, len);
    let head_half_w = head_len * ARROW_HEAD_HALF_WIDTH_RATIO;
    Some(ArrowGeometry {
        wing_l: end - unit * head_len + perp * head_half_w,
        wing_r: end - unit * head_len - perp * head_half_w,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tool {
    Move,
    Pen,
    Marker,
    Line,
    Arrow,
    Text,
    Ellipse,
    Rect,
    Step,
    Blur,
    Ocr,
    Ruler,
}

impl Tool {
    #[cfg(test)]
    pub fn code(self) -> &'static str {
        match self {
            Self::Move => "move",
            Self::Pen => "pen",
            Self::Marker => "marker",
            Self::Line => "line",
            Self::Arrow => "arrow",
            Self::Text => "text",
            Self::Ellipse => "ellipse",
            Self::Rect => "rect",
            Self::Step => "step",
            Self::Blur => "blur",
            Self::Ocr => "ocr",
            Self::Ruler => "ruler",
        }
    }

    pub fn from_code(s: &str) -> Self {
        match s.trim() {
            "move" => Self::Move,
            "pen" => Self::Pen,
            "marker" => Self::Marker,
            "line" => Self::Line,
            "arrow" => Self::Arrow,
            "text" => Self::Text,
            "ellipse" => Self::Ellipse,
            "rect" => Self::Rect,
            "step" => Self::Step,
            "blur" => Self::Blur,
            "ocr" => Self::Ocr,
            "ruler" => Self::Ruler,
            _ => Self::Arrow,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextPlacement {
    LeftTop,
    CenterTop,
    RightTop,
    RightCenter,
    RightBottom,
    CenterBottom,
    LeftBottom,
    LeftCenter,
}

impl TextPlacement {
    /// Determine which of the 8 box points should attach to `curr` when dragging from `start` to `curr`.
    pub fn from_drag(start: Pos2, curr: Pos2) -> Self {
        let d = curr - start;
        if d.length_sq() < 16.0 {
            return Self::LeftTop;
        }
        let sector = (d.y.atan2(d.x) / std::f32::consts::FRAC_PI_4)
            .round()
            .rem_euclid(8.0) as i32;
        match sector {
            0 => Self::LeftCenter,
            1 => Self::LeftTop,
            2 => Self::CenterTop,
            3 => Self::RightTop,
            4 => Self::RightCenter,
            5 => Self::RightBottom,
            6 => Self::CenterBottom,
            _ => Self::LeftBottom,
        }
    }

    pub fn box_rect(self, anchor: Pos2, w: f32, h: f32) -> Rect {
        let min_x = match self {
            Self::LeftTop | Self::LeftCenter | Self::LeftBottom => anchor.x,
            Self::CenterTop | Self::CenterBottom => anchor.x - w * 0.5,
            Self::RightTop | Self::RightCenter | Self::RightBottom => anchor.x - w,
        };
        let min_y = match self {
            Self::LeftTop | Self::CenterTop | Self::RightTop => anchor.y,
            Self::LeftCenter | Self::RightCenter => anchor.y - h * 0.5,
            Self::LeftBottom | Self::CenterBottom | Self::RightBottom => anchor.y - h,
        };
        Rect::from_min_size(Pos2::new(min_x, min_y), Vec2::new(w, h))
    }

    pub fn h_align(self) -> egui::Align {
        match self {
            Self::LeftTop | Self::LeftCenter | Self::LeftBottom => egui::Align::Min,
            Self::CenterTop | Self::CenterBottom => egui::Align::Center,
            Self::RightTop | Self::RightCenter | Self::RightBottom => egui::Align::Max,
        }
    }

    pub fn h_align_frac(self) -> f32 {
        match self {
            Self::LeftTop | Self::LeftCenter | Self::LeftBottom => 0.0,
            Self::CenterTop | Self::CenterBottom => 0.5,
            Self::RightTop | Self::RightCenter | Self::RightBottom => 1.0,
        }
    }

    pub fn v_align_frac(self) -> f32 {
        match self {
            Self::LeftTop | Self::CenterTop | Self::RightTop => 0.0,
            Self::LeftCenter | Self::RightCenter => 0.5,
            Self::LeftBottom | Self::CenterBottom | Self::RightBottom => 1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum RulerMode {
    Pixels,
    Millimeters,
    Centimeters,
    Inches,
    Calibrated {
        units_per_px: f32,
        unit: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Annotation {
    Pen {
        points: Vec<Pos2>,
        color: Color32,
        thickness: f32,
        dashed: bool,
    },
    Marker {
        points: Vec<Pos2>,
        color: Color32,
        thickness: f32,
        dashed: bool,
    },
    Line {
        start: Pos2,
        end: Pos2,
        color: Color32,
        thickness: f32,
        dashed: bool,
    },
    Arrow {
        start: Pos2,
        end: Pos2,
        color: Color32,
        thickness: f32,
        dashed: bool,
    },
    Text {
        pos: Pos2,
        text: String,
        color: Color32,
        size: f32,
        arrow_to: Option<Pos2>,
        thickness: f32,
        placement: TextPlacement,
        font: TextFont,
        box_size: Option<Vec2>,
    },
    TextReplace {
        cover_rects: Vec<Rect>,
        pos: Pos2,
        box_size: Vec2,
        text: String,
        color: Color32,
        bg_color: Color32,
        size: f32,
        font: TextFont,
    },
    Ellipse {
        rect: Rect,
        color: Color32,
        thickness: f32,
        filled: bool,
    },
    Rect {
        rect: Rect,
        color: Color32,
        thickness: f32,
        filled: bool,
    },
    Step {
        pos: Pos2,
        number: u32,
        color: Color32,
        radius: f32,
    },
    Blur {
        rect: Rect,
        radius: f32,
        pixelate: bool,
    },
    Ruler {
        start: Pos2,
        end: Pos2,
        color: Color32,
        font_size: f32,
        label: String,
        mode: RulerMode,
    },
}

impl Annotation {
    pub fn bounding_rect(&self) -> Rect {
        match self {
            Self::Pen {
                points, thickness, ..
            }
            | Self::Marker {
                points, thickness, ..
            } => {
                if points.is_empty() {
                    return Rect::NOTHING;
                }
                let mut r = Rect::from_min_max(points[0], points[0]);
                for &p in points {
                    r.extend_with(p);
                }
                r.expand(*thickness * 0.5 + 6.0)
            }
            Self::Line {
                start,
                end,
                thickness,
                ..
            }
            | Self::Arrow {
                start,
                end,
                thickness,
                ..
            } => Rect::from_two_pos(*start, *end).expand(*thickness + 8.0),
            Self::Text {
                pos,
                text,
                size,
                arrow_to,
                placement,
                font,
                box_size,
                ..
            } => {
                let layout =
                    text_box_and_content_rects(*pos, text, *size, *placement, *font, *box_size);
                let mut r = layout
                    .box_rect
                    .union(text_blur_rect(layout.content_rect, *size));
                if let Some(target) = arrow_to {
                    r.extend_with(text_drag_handle(layout.content_rect));
                    r.extend_with(*target);
                }
                r.expand(6.0)
            }
            Self::TextReplace {
                cover_rects,
                pos,
                box_size,
                text,
                size,
                font,
                ..
            } => {
                let layout = text_box_and_content_rects(
                    *pos,
                    text,
                    *size,
                    TextPlacement::LeftTop,
                    *font,
                    Some(*box_size),
                );
                let mut r = layout
                    .box_rect
                    .union(layout.content_rect.expand2(Vec2::new(3.0, 2.0)));
                for cr in cover_rects {
                    r = r.union(cr.expand2(Vec2::new(2.5, 1.5)));
                }
                r
            }
            Self::Ellipse {
                rect, thickness, ..
            }
            | Self::Rect {
                rect, thickness, ..
            } => rect.expand(*thickness * 0.5 + 4.0),
            Self::Step { pos, radius, .. } => {
                Rect::from_center_size(*pos, Vec2::splat(*radius * 2.0 + 4.0))
            }
            Self::Blur { rect, .. } => *rect,
            Self::Ruler {
                start,
                end,
                font_size,
                label,
                ..
            } => {
                let mut r = Rect::from_two_pos(*start, *end).expand(RULER_CROSS_HALF + 4.0);
                if !label.is_empty() {
                    let pill = compute_ruler_label_rect(*start, *end, label, *font_size, Rect::EVERYTHING);
                    r = r.union(pill.expand(4.0));
                }
                r
            }
        }
    }

    pub fn hit_test(&self, p: Pos2) -> bool {
        match self {
            Self::Line { start, end, .. } | Self::Arrow { start, end, .. } => {
                dist_to_segment(p, *start, *end) <= 12.0
            }
            Self::Ruler {
                start,
                end,
                font_size,
                label,
                ..
            } => {
                if dist_to_segment(p, *start, *end) <= 12.0
                    || p.distance(*start) <= 12.0
                    || p.distance(*end) <= 12.0
                {
                    return true;
                }
                if !label.is_empty() {
                    let pill = compute_ruler_label_rect(*start, *end, label, *font_size, Rect::EVERYTHING);
                    if pill.expand(4.0).contains(p) {
                        return true;
                    }
                }
                false
            }
            Self::Pen {
                points, thickness, ..
            }
            | Self::Marker {
                points, thickness, ..
            } => {
                let tol = (*thickness * 0.5 + 10.0).max(12.0);
                if points.len() == 1 {
                    return points[0].distance(p) <= tol;
                }
                points.windows(2).any(|w| dist_to_segment(p, w[0], w[1]) <= tol)
            }
            Self::Text {
                pos,
                text,
                size,
                arrow_to,
                placement,
                font,
                box_size,
                ..
            } => {
                let layout =
                    text_box_and_content_rects(*pos, text, *size, *placement, *font, *box_size);
                if layout.box_rect.expand(6.0).contains(p)
                    || text_blur_rect(layout.content_rect, *size)
                        .expand(4.0)
                        .contains(p)
                {
                    return true;
                }
                if let Some(target) = arrow_to {
                    let start = callout_anchor(layout.content_rect, *target);
                    return dist_to_segment(p, start, *target) <= 12.0;
                }
                false
            }
            Self::TextReplace { .. } => self.bounding_rect().expand(4.0).contains(p),
            Self::Step { pos, radius, .. } => pos.distance(p) <= *radius + 4.0,
            _ => self.bounding_rect().expand(4.0).contains(p),
        }
    }

    pub fn translate(&mut self, delta: Vec2) {
        match self {
            Self::Pen { points, .. } | Self::Marker { points, .. } => {
                for pt in points {
                    *pt += delta;
                }
            }
            Self::Line { start, end, .. }
            | Self::Arrow { start, end, .. }
            | Self::Ruler { start, end, .. } => {
                *start += delta;
                *end += delta;
            }
            Self::Text { pos, arrow_to, .. } => {
                *pos += delta;
                if let Some(t) = arrow_to {
                    *t += delta;
                }
            }
            Self::TextReplace {
                cover_rects, pos, ..
            } => {
                *pos += delta;
                for r in cover_rects {
                    *r = r.translate(delta);
                }
            }
            Self::Step { pos, .. } => {
                *pos += delta;
            }
            Self::Ellipse { rect, .. }
            | Self::Rect { rect, .. }
            | Self::Blur { rect, .. } => {
                *rect = rect.translate(delta);
            }
        }
    }

    pub fn scale_coords(&mut self, factor: f32) {
        let sc = |p: &mut Pos2| {
            p.x *= factor;
            p.y *= factor;
        };
        match self {
            Self::Pen {
                points, thickness, ..
            }
            | Self::Marker {
                points, thickness, ..
            } => {
                for pt in points {
                    sc(pt);
                }
                *thickness *= factor;
            }
            Self::Line {
                start,
                end,
                thickness,
                ..
            }
            | Self::Arrow {
                start,
                end,
                thickness,
                ..
            } => {
                sc(start);
                sc(end);
                *thickness *= factor;
            }
            Self::Text {
                pos,
                size,
                arrow_to,
                thickness,
                box_size,
                ..
            } => {
                sc(pos);
                *size *= factor;
                *thickness *= factor;
                if let Some(t) = arrow_to {
                    sc(t);
                }
                if let Some(bs) = box_size {
                    *bs *= factor;
                }
            }
            Self::TextReplace {
                cover_rects,
                pos,
                box_size,
                size,
                ..
            } => {
                sc(pos);
                *box_size *= factor;
                *size *= factor;
                for r in cover_rects {
                    sc(&mut r.min);
                    sc(&mut r.max);
                }
            }
            Self::Ellipse {
                rect, thickness, ..
            }
            | Self::Rect {
                rect, thickness, ..
            } => {
                sc(&mut rect.min);
                sc(&mut rect.max);
                *thickness *= factor;
            }
            Self::Step { pos, radius, .. } => {
                sc(pos);
                *radius *= factor;
            }
            Self::Blur { rect, radius, .. } => {
                sc(&mut rect.min);
                sc(&mut rect.max);
                *radius *= factor;
            }
            Self::Ruler {
                start,
                end,
                font_size,
                ..
            } => {
                sc(start);
                sc(end);
                *font_size *= factor;
            }
        }
    }

    /// Control handles: 2 endpoints for Line/Arrow/Ruler, 4 corners for Rect/Ellipse/Blur, and 2 independent points (text card + arrow tip) for Text callouts.
    pub fn control_points(&self) -> Vec<Pos2> {
        match self {
            Self::Line { start, end, .. }
            | Self::Arrow { start, end, .. }
            | Self::Ruler { start, end, .. } => vec![*start, *end],
            Self::Rect { rect, .. } | Self::Ellipse { rect, .. } | Self::Blur { rect, .. } => {
                vec![
                    rect.left_top(),
                    rect.right_top(),
                    rect.right_bottom(),
                    rect.left_bottom(),
                ]
            }
            Self::Text {
                pos,
                text,
                size,
                arrow_to,
                placement,
                font,
                box_size,
                ..
            } => {
                let layout =
                    text_box_and_content_rects(*pos, text, *size, *placement, *font, *box_size);
                let r = layout.box_rect.expand(4.0);
                let mut pts = vec![
                    r.left_top(),
                    r.right_top(),
                    r.right_bottom(),
                    r.left_bottom(),
                    text_drag_handle(layout.content_rect),
                ];
                if let Some(target) = arrow_to {
                    pts.push(*target);
                }
                pts
            }
            Self::TextReplace {
                pos,
                box_size,
                text,
                size,
                font,
                ..
            } => {
                let layout = text_box_and_content_rects(
                    *pos,
                    text,
                    *size,
                    TextPlacement::LeftTop,
                    *font,
                    Some(*box_size),
                );
                let r = layout.box_rect.expand(4.0);
                vec![
                    r.left_top(),
                    r.right_top(),
                    r.right_bottom(),
                    r.left_bottom(),
                ]
            }
            _ => Vec::new(),
        }
    }

    pub fn move_control_point(&mut self, handle_idx: usize, new_pos: Pos2) {
        match self {
            Self::Line { start, end, .. }
            | Self::Arrow { start, end, .. }
            | Self::Ruler { start, end, .. } => {
                if handle_idx == 0 {
                    *start = new_pos;
                } else if handle_idx == 1 {
                    *end = new_pos;
                }
            }
            Self::Rect { rect, .. } | Self::Ellipse { rect, .. } | Self::Blur { rect, .. } => {
                let (anchor, min_x, max_x, min_y, max_y) = match handle_idx {
                    0 => (rect.right_bottom(), f32::NEG_INFINITY, rect.right() - 6.0, f32::NEG_INFINITY, rect.bottom() - 6.0),
                    1 => (rect.left_bottom(), rect.left() + 6.0, f32::INFINITY, f32::NEG_INFINITY, rect.bottom() - 6.0),
                    2 => (rect.left_top(), rect.left() + 6.0, f32::INFINITY, rect.top() + 6.0, f32::INFINITY),
                    3 => (rect.right_top(), f32::NEG_INFINITY, rect.right() - 6.0, rect.top() + 6.0, f32::INFINITY),
                    _ => return,
                };
                let clamped = Pos2::new(new_pos.x.clamp(min_x, max_x), new_pos.y.clamp(min_y, max_y));
                let r = Rect::from_two_pos(anchor, clamped);
                if r.width() >= 6.0 && r.height() >= 6.0 {
                    *rect = r;
                }
            }
            Self::Text {
                pos,
                text,
                size,
                arrow_to,
                placement,
                font,
                box_size,
                ..
            } => {
                if handle_idx == 4 {
                    let layout =
                        text_box_and_content_rects(*pos, text, *size, *placement, *font, *box_size);
                    let old_handle = text_drag_handle(layout.content_rect);
                    *pos += new_pos - old_handle;
                    return;
                }
                if handle_idx == 5 {
                    if let Some(t) = arrow_to {
                        *t = new_pos;
                    }
                    return;
                }
                let old_box =
                    text_box_and_content_rects(*pos, text, *size, *placement, *font, *box_size)
                        .box_rect
                        .expand(4.0);
                let (anchor, min_x, max_x, min_y, max_y) = match handle_idx {
                    0 => (old_box.right_bottom(), f32::NEG_INFINITY, old_box.right() - 44.0, f32::NEG_INFINITY, old_box.bottom() - (*size * 1.25 + 8.0)),
                    1 => (old_box.left_bottom(), old_box.left() + 44.0, f32::INFINITY, f32::NEG_INFINITY, old_box.bottom() - (*size * 1.25 + 8.0)),
                    2 => (old_box.left_top(), old_box.left() + 44.0, f32::INFINITY, old_box.top() + (*size * 1.25 + 8.0), f32::INFINITY),
                    3 => (old_box.right_top(), f32::NEG_INFINITY, old_box.right() - 44.0, old_box.top() + (*size * 1.25 + 8.0), f32::INFINITY),
                    _ => return,
                };
                let clamped_x = new_pos.x.clamp(min_x, max_x);
                let clamped_y = new_pos.y.clamp(min_y, max_y);
                let new_w = ((clamped_x - anchor.x).abs() - 8.0).max(36.0);
                let new_h = ((clamped_y - anchor.y).abs() - 8.0).max(*size * 1.25);
                *box_size = Some(Vec2::new(new_w, new_h));
                let new_box =
                    text_box_and_content_rects(*pos, text, *size, *placement, *font, *box_size)
                        .box_rect
                        .expand(4.0);
                let new_anchor = match handle_idx {
                    0 => new_box.right_bottom(),
                    1 => new_box.left_bottom(),
                    2 => new_box.left_top(),
                    3 => new_box.right_top(),
                    _ => return,
                };
                *pos += anchor - new_anchor;
            }
            Self::TextReplace {
                pos,
                box_size,
                text,
                size,
                font,
                ..
            } => {
                let old_box = text_box_and_content_rects(
                    *pos,
                    text,
                    *size,
                    TextPlacement::LeftTop,
                    *font,
                    Some(*box_size),
                )
                .box_rect
                .expand(4.0);
                let (anchor, min_x, max_x, min_y, max_y) = match handle_idx {
                    0 => (
                        old_box.right_bottom(),
                        f32::NEG_INFINITY,
                        old_box.right() - 44.0,
                        f32::NEG_INFINITY,
                        old_box.bottom() - (*size * 1.25 + 8.0),
                    ),
                    1 => (
                        old_box.left_bottom(),
                        old_box.left() + 44.0,
                        f32::INFINITY,
                        f32::NEG_INFINITY,
                        old_box.bottom() - (*size * 1.25 + 8.0),
                    ),
                    2 => (
                        old_box.left_top(),
                        old_box.left() + 44.0,
                        f32::INFINITY,
                        old_box.top() + (*size * 1.25 + 8.0),
                        f32::INFINITY,
                    ),
                    3 => (
                        old_box.right_top(),
                        f32::NEG_INFINITY,
                        old_box.right() - 44.0,
                        old_box.top() + (*size * 1.25 + 8.0),
                        f32::INFINITY,
                    ),
                    _ => return,
                };
                let clamped_x = new_pos.x.clamp(min_x, max_x);
                let clamped_y = new_pos.y.clamp(min_y, max_y);
                let new_w = ((clamped_x - anchor.x).abs() - 8.0).max(36.0);
                let new_h = ((clamped_y - anchor.y).abs() - 8.0).max(*size * 1.25);
                *box_size = Vec2::new(new_w, new_h);
                let new_box = text_box_and_content_rects(
                    *pos,
                    text,
                    *size,
                    TextPlacement::LeftTop,
                    *font,
                    Some(*box_size),
                )
                .box_rect
                .expand(4.0);
                let new_anchor = match handle_idx {
                    0 => new_box.right_bottom(),
                    1 => new_box.left_bottom(),
                    2 => new_box.left_top(),
                    3 => new_box.right_top(),
                    _ => return,
                };
                *pos += anchor - new_anchor;
            }
            _ => {}
        }
    }

    pub fn set_color(&mut self, new_color: Color32) {
        match self {
            Self::Pen { color, .. }
            | Self::Marker { color, .. }
            | Self::Line { color, .. }
            | Self::Arrow { color, .. }
            | Self::Text { color, .. }
            | Self::TextReplace { color, .. }
            | Self::Ellipse { color, .. }
            | Self::Rect { color, .. }
            | Self::Step { color, .. }
            | Self::Ruler { color, .. } => *color = new_color,
            Self::Blur { .. } => {}
        }
    }

    pub fn apply_thickness(&mut self, new_t: f32) {
        match self {
            Self::Pen { thickness, .. }
            | Self::Marker { thickness, .. }
            | Self::Line { thickness, .. }
            | Self::Arrow { thickness, .. }
            | Self::Ellipse { thickness, .. }
            | Self::Rect { thickness, .. } => *thickness = new_t,
            Self::Text {
                size, thickness, ..
            } => {
                *thickness = new_t;
                *size = text_font_size_for_thickness(new_t);
            }
            Self::TextReplace { size, .. } => {
                *size = (8.0 + new_t * 2.0).clamp(10.0, 56.0);
            }
            Self::Step { radius, .. } => {
                *radius = step_radius_for_thickness(new_t);
            }
            Self::Blur { radius, .. } => {
                *radius = blur_radius_for_thickness(new_t);
            }
            Self::Ruler { font_size, .. } => {
                *font_size = ruler_font_size_for_thickness(new_t);
            }
        }
    }
}

pub fn ruler_font_size_for_thickness(thickness: f32) -> f32 {
    (10.0 + thickness * 1.4).clamp(11.0, 38.0)
}

pub fn ruler_blur_radius(font_size: f32) -> f32 {
    (font_size * 0.75 + 6.0).clamp(12.0, 26.0)
}

pub(crate) fn compute_ruler_label_layout(
    start: Pos2,
    end: Pos2,
    label: &str,
    font_size: f32,
    bounds: Rect,
) -> (Rect, f32, f32) {
    let text_w = measure_line_width(label, font_size, TextFont::Roboto).max(font_size * 0.6);
    let text_h = text_line_height(font_size, TextFont::Roboto);
    let pad_x = (font_size * 0.32).clamp(6.0, 12.0);
    let pad_y = (font_size * 0.20).clamp(4.0, 8.0);
    let pill_w = text_w + pad_x * 2.0;
    let pill_h = text_h + pad_y * 2.0;
    let sz = Vec2::new(pill_w, pill_h);
    let mid = Pos2::new((start.x + end.x) * 0.5, (start.y + end.y) * 0.5);
    let gap = 8.0;

    #[derive(Clone, Copy)]
    enum Side {
        Top,
        Bottom,
        Right,
        Left,
    }

    let make_rect = |side: Side| -> Rect {
        match side {
            Side::Top => Rect::from_center_size(Pos2::new(mid.x, mid.y - gap - pill_h * 0.5), sz),
            Side::Bottom => Rect::from_center_size(Pos2::new(mid.x, mid.y + gap + pill_h * 0.5), sz),
            Side::Right => Rect::from_center_size(Pos2::new(mid.x + gap + pill_w * 0.5, mid.y), sz),
            Side::Left => Rect::from_center_size(Pos2::new(mid.x - gap - pill_w * 0.5, mid.y), sz),
        }
    };

    let horizontal = (end.x - start.x).abs() >= (end.y - start.y).abs();
    let order = if horizontal {
        [Side::Top, Side::Bottom, Side::Right, Side::Left]
    } else {
        [Side::Right, Side::Left, Side::Top, Side::Bottom]
    };

    if !bounds.is_finite() || !bounds.is_positive() {
        return (make_rect(order[0]), text_w, text_h);
    }

    let safe = if bounds.width() > 16.0 && bounds.height() > 16.0 {
        bounds.shrink(4.0)
    } else {
        bounds
    };

    for side in order {
        let cand = make_rect(side);
        if safe.contains_rect(cand) {
            return (cand, text_w, text_h);
        }
    }

    for side in order {
        let cand = make_rect(side);
        let primary_ok = match side {
            Side::Top => cand.top() >= safe.top() && cand.bottom() <= safe.bottom(),
            Side::Bottom => cand.bottom() <= safe.bottom() && cand.top() >= safe.top(),
            Side::Right => cand.right() <= safe.right() && cand.left() >= safe.left(),
            Side::Left => cand.left() >= safe.left() && cand.right() <= safe.right(),
        };
        if primary_ok {
            let min_x = cand
                .min
                .x
                .clamp(safe.left(), (safe.right() - pill_w).max(safe.left()));
            let min_y = cand
                .min
                .y
                .clamp(safe.top(), (safe.bottom() - pill_h).max(safe.top()));
            return (Rect::from_min_size(Pos2::new(min_x, min_y), sz), text_w, text_h);
        }
    }

    let first = make_rect(order[0]);
    let min_x = first
        .min
        .x
        .clamp(safe.left(), (safe.right() - pill_w).max(safe.left()));
    let min_y = first
        .min
        .y
        .clamp(safe.top(), (safe.bottom() - pill_h).max(safe.top()));
    (Rect::from_min_size(Pos2::new(min_x, min_y), sz), text_w, text_h)
}

/// Auto-place the ruler measurement badge around the segment midpoint (Top/Bottom/Right/Left)
/// so it avoids overlapping the line and stays inside `bounds` (selection or screen rect).
pub fn compute_ruler_label_rect(
    start: Pos2,
    end: Pos2,
    label: &str,
    font_size: f32,
    bounds: Rect,
) -> Rect {
    compute_ruler_label_layout(start, end, label, font_size, bounds).0
}

/// Format ruler measurement text according to mode and decimal precision.
/// Pixel mode is always whole integers; cm, inch and calibrated modes use `decimals` (0..=4).
pub fn format_ruler_label(
    px_len: f32,
    cm_len: f32,
    mode: &RulerMode,
    decimals: u8,
    mm_unit: &str,
    cm_unit: &str,
    in_unit: &str,
) -> String {
    let prec = usize::from(decimals.min(4));
    match mode {
        RulerMode::Pixels => format!("{} px", px_len.round().max(0.0) as u32),
        RulerMode::Millimeters => format!("{:.prec$} {}", (cm_len * 10.0).max(0.0), mm_unit),
        RulerMode::Centimeters => format!("{:.prec$} {}", cm_len.max(0.0), cm_unit),
        RulerMode::Inches => format!("{:.prec$} {}", (cm_len / 2.54).max(0.0), in_unit),
        RulerMode::Calibrated { units_per_px, unit } => {
            let val = (px_len * *units_per_px).max(0.0);
            if unit.is_empty() {
                format!("{val:.prec$}")
            } else {
                format!("{val:.prec$} {unit}")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum CalibrationParse {
    Reset,
    Value { value: f32, unit: String },
    Invalid,
}

/// Parse user calibration input like `"3"`, `"3.5"`, `"3,5 м"`, `"12mm"`, `""`, or `"0"`.
pub fn parse_calibration_input(raw: &str) -> CalibrationParse {
    let s = raw.trim();
    if s.is_empty() {
        return CalibrationParse::Reset;
    }

    let mut num_end = 0usize;
    let mut seen_digit = false;
    let mut seen_sep = false;
    for (idx, ch) in s.char_indices() {
        if idx == 0 && (ch == '+' || ch == '-') {
            num_end = idx + ch.len_utf8();
        } else if ch.is_ascii_digit() {
            seen_digit = true;
            num_end = idx + ch.len_utf8();
        } else if (ch == '.' || ch == ',') && !seen_sep {
            seen_sep = true;
            num_end = idx + ch.len_utf8();
        } else {
            break;
        }
    }

    if !seen_digit {
        return CalibrationParse::Invalid;
    }

    let num_str = s[..num_end].replace(',', ".");
    let Ok(val) = num_str.parse::<f32>() else {
        return CalibrationParse::Invalid;
    };
    if !val.is_finite() {
        return CalibrationParse::Invalid;
    }
    if val <= 0.0 {
        return CalibrationParse::Reset;
    }

    let unit: String = s[num_end..].trim().chars().take(16).collect();
    CalibrationParse::Value { value: val, unit }
}

pub fn text_font_size_for_thickness(thickness: f32) -> f32 {
    (13.0 + thickness * 2.2).clamp(16.0, 57.0)
}

pub fn step_radius_for_thickness(thickness: f32) -> f32 {
    (9.5 + thickness * 0.95).clamp(11.0, 28.5)
}

pub fn blur_radius_for_thickness(thickness: f32) -> f32 {
    (2.5 + thickness * 0.55).clamp(3.0, 14.0)
}

pub fn text_blur_radius_for_thickness(thickness: f32) -> f32 {
    (thickness * 1.1 + 10.0).clamp(12.0, 28.0)
}

/// 2-pass Chaikin corner-cutting to turn mouse polyline points into smooth curves.
pub(super) fn smooth_chaikin(pts: &[Pos2]) -> Vec<Pos2> {
    if pts.len() <= 2 {
        return pts.to_vec();
    }
    let mut cur = pts.to_vec();
    for _ in 0..2 {
        let mut next = Vec::with_capacity(cur.len() * 2);
        next.push(cur[0]);
        for w in cur.windows(2) {
            let p0 = w[0];
            let p1 = w[1];
            next.push(Pos2::new(p0.x * 0.75 + p1.x * 0.25, p0.y * 0.75 + p1.y * 0.25));
            next.push(Pos2::new(p0.x * 0.25 + p1.x * 0.75, p0.y * 0.25 + p1.y * 0.75));
        }
        if let Some(&last) = cur.last() {
            next.push(last);
        }
        cur = next;
    }
    cur
}

/// Iterative Ramer-Douglas-Peucker polyline simplification preserving endpoints.
pub(crate) fn simplify_rdp(pts: &[Pos2], epsilon: f32) -> Vec<Pos2> {
    if pts.len() <= 2 || epsilon <= 0.0 {
        return pts.to_vec();
    }
    let eps2 = epsilon * epsilon;
    let mut keep = vec![false; pts.len()];
    keep[0] = true;
    keep[pts.len() - 1] = true;

    let mut stack = Vec::with_capacity(32);
    stack.push((0usize, pts.len() - 1));

    while let Some((start, end)) = stack.pop() {
        if end <= start + 1 {
            continue;
        }
        let a = pts[start];
        let b = pts[end];
        let ab = b - a;
        let len2 = ab.length_sq();
        let mut max_d2 = -1.0_f32;
        let mut max_idx = start;

        for (i, &p) in pts.iter().enumerate().take(end).skip(start + 1) {
            let d2 = if len2 < 1e-6 {
                a.distance_sq(p)
            } else {
                let ap = p - a;
                let t = (ap.x * ab.x + ap.y * ab.y) / len2;
                let proj = a + ab * t.clamp(0.0, 1.0);
                proj.distance_sq(p)
            };
            if d2 > max_d2 {
                max_d2 = d2;
                max_idx = i;
            }
        }

        if max_d2 > eps2 {
            keep[max_idx] = true;
            stack.push((start, max_idx));
            stack.push((max_idx, end));
        }
    }

    let mut out = Vec::with_capacity(pts.len());
    for (i, &k) in keep.iter().enumerate() {
        if k {
            out.push(pts[i]);
        }
    }
    out
}

pub(super) fn font_for(tf: TextFont) -> Option<&'static FontArc> {
    static CACHE: [OnceLock<Option<FontArc>>; TextFont::COUNT] =
        [const { OnceLock::new() }; TextFont::COUNT];
    let slot = CACHE.get(tf as usize)?;
    slot.get_or_init(|| {
        tf.cached_font_bytes()
            .and_then(|b| FontArc::try_from_slice(b).ok())
            .or_else(|| FontArc::try_from_slice(ROBOTO_FONT_BYTES).ok())
    })
    .as_ref()
}

/// Match `epaint`'s exact `ab_glyph` pixel-scale conversion (`height_unscaled / units_per_em`)
/// so GPU preview (`egui`), blur baking, and CPU export (`raster_text`) share identical font metrics
/// across all system fonts.
pub(super) fn egui_px_scale(font: &FontArc, size: f32) -> PxScale {
    let scaling = font
        .units_per_em()
        .filter(|&u| u > 0.0)
        .map_or(1.15, |u| font.height_unscaled() / u);
    PxScale::from(size * scaling)
}

pub(super) fn text_line_height(size: f32, tf: TextFont) -> f32 {
    if let Some(font) = font_for(tf) {
        let scaled = font.as_scaled(egui_px_scale(font, size));
        (scaled.height() + scaled.line_gap()).max(size)
    } else {
        size * 1.25
    }
}

pub(super) fn measure_line_width(line: &str, size: f32, tf: TextFont) -> f32 {
    if let Some(font) = font_for(tf) {
        let scale = egui_px_scale(font, size);
        let scaled = font.as_scaled(scale);
        let mut w = 0.0_f32;
        let mut prev_id = None;
        for ch in line.chars() {
            let gid = font.glyph_id(ch);
            if let Some(prev) = prev_id {
                w += scaled.kern(prev, gid);
            }
            w += scaled.h_advance(gid);
            prev_id = Some(gid);
        }
        return w;
    }
    line.chars().count() as f32 * size * 0.72
}

/// Tight pixel/ink bounding box of all outlined glyphs across `lines`.
fn compute_glyph_ink_rect(lines: &[PositionedLine], size: f32, tf: TextFont) -> Option<Rect> {
    let font = font_for(tf)?;
    let scale = egui_px_scale(font, size);
    let scaled = font.as_scaled(scale);
    let ascent = scaled.ascent();

    let mut ink = Rect::NOTHING;
    for pl in lines {
        let mut cursor_x = pl.origin.x;
        let baseline_y = pl.origin.y + ascent;
        let mut prev_id = None;
        for ch in pl.text.chars() {
            let gid = font.glyph_id(ch);
            if let Some(prev) = prev_id {
                cursor_x += scaled.kern(prev, gid);
            }
            let glyph = gid.with_scale_and_position(scale, ab_glyph::point(cursor_x, baseline_y));
            if let Some(outlined) = font.outline_glyph(glyph) {
                let bb = outlined.px_bounds();
                if bb.width() > 0.0 && bb.height() > 0.0 {
                    ink.extend_with(Pos2::new(bb.min.x, bb.min.y));
                    ink.extend_with(Pos2::new(bb.max.x, bb.max.y));
                }
            }
            cursor_x += scaled.h_advance(gid);
            prev_id = Some(gid);
        }
    }
    ink.is_positive().then_some(ink)
}

/// Backdrop blur pill rect derived directly from the tight glyph ink bounds with symmetric padding.
pub fn text_blur_rect(content_rect: Rect, font_size: f32) -> Rect {
    let pad_x = (font_size * 0.22).clamp(6.0, 12.0);
    let pad_y = (font_size * 0.18).clamp(5.0, 10.0);
    content_rect.expand2(Vec2::new(pad_x, pad_y))
}

enum FontMeasurer<'a> {
    Scaled {
        font: &'a FontArc,
        scaled: ab_glyph::PxScaleFont<&'a FontArc>,
    },
    Fallback {
        char_w: f32,
    },
}

impl<'a> FontMeasurer<'a> {
    fn new(size: f32, tf: TextFont) -> Self {
        if let Some(font) = font_for(tf) {
            let scaled = font.as_scaled(egui_px_scale(font, size));
            Self::Scaled { font, scaled }
        } else {
            Self::Fallback {
                char_w: size * 0.72,
            }
        }
    }

    fn measure_str(&self, s: &str) -> f32 {
        match self {
            Self::Scaled { font, scaled } => {
                let mut w = 0.0_f32;
                let mut prev = None;
                for ch in s.chars() {
                    let gid = font.glyph_id(ch);
                    if let Some(p) = prev {
                        w += scaled.kern(p, gid);
                    }
                    w += scaled.h_advance(gid);
                    prev = Some(gid);
                }
                w
            }
            Self::Fallback { char_w } => s.chars().count() as f32 * *char_w,
        }
    }

    fn push_char_width(
        &self,
        cur_w: &mut f32,
        prev_gid: &mut Option<ab_glyph::GlyphId>,
        ch: char,
    ) -> f32 {
        match self {
            Self::Scaled { font, scaled } => {
                let gid = font.glyph_id(ch);
                let kern = prev_gid.map_or(0.0, |p| scaled.kern(p, gid));
                let adv = scaled.h_advance(gid);
                *prev_gid = Some(gid);
                let next_w = *cur_w + kern + adv;
                *cur_w = next_w;
                next_w
            }
            Self::Fallback { char_w } => {
                *cur_w += *char_w;
                *cur_w
            }
        }
    }
}

fn push_wrapped_chunk(
    s: &str,
    measurer: &FontMeasurer<'_>,
    limit: f32,
    out_lines: &mut Vec<String>,
) -> String {
    let mut chunk = String::new();
    let mut cur_w = 0.0_f32;
    let mut prev_gid = None;
    for ch in s.chars() {
        let prev_len = chunk.len();
        let next_w = measurer.push_char_width(&mut cur_w, &mut prev_gid, ch);
        if prev_len > 0 && next_w > limit {
            out_lines.push(std::mem::take(&mut chunk));
            chunk.push(ch);
            cur_w = 0.0;
            prev_gid = None;
            measurer.push_char_width(&mut cur_w, &mut prev_gid, ch);
        } else {
            chunk.push(ch);
        }
    }
    chunk
}

pub fn wrap_text_lines(
    text: &str,
    size: f32,
    tf: TextFont,
    wrap_width: Option<f32>,
) -> (Vec<String>, Vec2) {
    let line_height = text_line_height(size, tf);
    let measurer = FontMeasurer::new(size, tf);

    let mut out_lines: Vec<String> = Vec::new();
    let max_w = wrap_width.map(|w| w.max(24.0));

    for raw_line in text.split('\n') {
        let Some(limit) = max_w else {
            out_lines.push(raw_line.to_string());
            continue;
        };
        if raw_line.is_empty() {
            out_lines.push(String::new());
            continue;
        }
        let mut cur = String::new();
        let mut cur_w = 0.0_f32;
        let mut cur_last_gid: Option<ab_glyph::GlyphId> = None;
        for word in raw_line.split_inclusive(' ') {
            let trimmed_word = word.trim_end();
            let word_trimmed_w = measurer.measure_str(trimmed_word);
            let prev_len = cur.len();
            if prev_len == 0 {
                if word_trimmed_w > limit {
                    cur = push_wrapped_chunk(word, &measurer, limit, &mut out_lines);
                    cur_w = measurer.measure_str(&cur);
                    cur_last_gid = match &measurer {
                        FontMeasurer::Scaled { font, .. } => {
                            cur.chars().last().map(|c| font.glyph_id(c))
                        }
                        FontMeasurer::Fallback { .. } => None,
                    };
                } else {
                    cur.push_str(word);
                    cur_w = measurer.measure_str(&cur);
                    cur_last_gid = match &measurer {
                        FontMeasurer::Scaled { font, .. } => {
                            cur.chars().last().map(|c| font.glyph_id(c))
                        }
                        FontMeasurer::Fallback { .. } => None,
                    };
                }
            } else {
                let join_kern = match (&measurer, cur_last_gid, trimmed_word.chars().next()) {
                    (FontMeasurer::Scaled { font, scaled }, Some(prev_g), Some(first_ch)) => {
                        scaled.kern(prev_g, font.glyph_id(first_ch))
                    }
                    _ => 0.0,
                };
                if cur_w + join_kern + word_trimmed_w <= limit {
                    cur.push_str(word);
                    cur_w += join_kern;
                    for ch in word.chars() {
                        measurer.push_char_width(&mut cur_w, &mut cur_last_gid, ch);
                    }
                } else {
                    out_lines.push(cur.trim_end().to_string());
                    cur.clear();
                    if word_trimmed_w > limit {
                        cur = push_wrapped_chunk(word, &measurer, limit, &mut out_lines);
                    } else {
                        cur.push_str(word);
                    }
                    cur_w = measurer.measure_str(&cur);
                    cur_last_gid = match &measurer {
                        FontMeasurer::Scaled { font, .. } => {
                            cur.chars().last().map(|c| font.glyph_id(c))
                        }
                        FontMeasurer::Fallback { .. } => None,
                    };
                }
            }
        }
        if !cur.is_empty() {
            out_lines.push(cur.trim_end().to_string());
        }
    }

    if out_lines.is_empty() {
        out_lines.push(String::new());
    }

    let content_max_w = out_lines
        .iter()
        .map(|l| measurer.measure_str(l))
        .fold(0.0_f32, f32::max);
    let box_w = match max_w {
        Some(w) => w.max(24.0),
        None => content_max_w.max(24.0),
    };
    let box_h = (out_lines.len() as f32 * line_height).max(size);
    (out_lines, Vec2::new(box_w, box_h))
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct TextLayoutCacheKey {
    text: String,
    size_bits: u32,
    placement: u8,
    font: u8,
    box_w_bits: Option<u32>,
    box_h_bits: Option<u32>,
}

/// Compute box rect, tight glyph-pixel content rect, exact per-line origins, wrapped lines, and content size in a single pass.
pub fn text_box_and_content_rects(
    pos: Pos2,
    text: &str,
    size: f32,
    placement: TextPlacement,
    tf: TextFont,
    box_size: Option<Vec2>,
) -> TextLayout {
    use std::cell::RefCell;

    thread_local! {
        static LAYOUT_CACHE: RefCell<Vec<(TextLayoutCacheKey, std::sync::Arc<TextLayout>)>> = const { RefCell::new(Vec::new()) };
    }

    let size_bits = size.to_bits();
    let placement_u8 = placement as u8;
    let font_u8 = tf as u8;
    let box_w_bits = box_size.map(|v| v.x.to_bits());
    let box_h_bits = box_size.map(|v| v.y.to_bits());

    if let Some(cached) = LAYOUT_CACHE.with(|cell| {
        cell.borrow()
            .iter()
            .find(|(k, _)| {
                k.size_bits == size_bits
                    && k.placement == placement_u8
                    && k.font == font_u8
                    && k.box_w_bits == box_w_bits
                    && k.box_h_bits == box_h_bits
                    && k.text == text
            })
            .map(|(_, v)| std::sync::Arc::clone(v))
    }) {
        let delta = pos.to_vec2();
        let mut out = (*cached).clone();
        out.box_rect = out.box_rect.translate(delta);
        out.content_rect = out.content_rect.translate(delta);
        for pl in &mut out.lines {
            pl.origin += delta;
        }
        return out;
    }

    let key = TextLayoutCacheKey {
        text: text.to_string(),
        size_bits,
        placement: placement_u8,
        font: font_u8,
        box_w_bits,
        box_h_bits,
    };

    let layout_zero =
        std::sync::Arc::new(text_box_and_content_rects_uncached(Pos2::ZERO, text, size, placement, tf, box_size));
    LAYOUT_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        if cache.len() >= 32 {
            cache.remove(0);
        }
        cache.push((key, std::sync::Arc::clone(&layout_zero)));
    });

    let delta = pos.to_vec2();
    let mut out = (*layout_zero).clone();
    out.box_rect = out.box_rect.translate(delta);
    out.content_rect = out.content_rect.translate(delta);
    for pl in &mut out.lines {
        pl.origin += delta;
    }
    out
}

fn text_box_and_content_rects_uncached(
    pos: Pos2,
    text: &str,
    size: f32,
    placement: TextPlacement,
    tf: TextFont,
    box_size: Option<Vec2>,
) -> TextLayout {
    let wrap_w = box_size.map(|s| s.x);
    let (lines, measured_sz) = wrap_text_lines(text, size, tf, wrap_w);
    let line_height = text_line_height(size, tf);
    let total_h = (lines.len().max(1) as f32 * line_height).max(size);
    let final_w = box_size.map_or(measured_sz.x, |s| s.x.max(24.0));
    let final_h = box_size.map_or(total_h, |s| s.y.max(total_h));
    let box_r = placement.box_rect(pos, final_w, final_h);

    let h_frac = placement.h_align_frac();
    let v_frac = placement.v_align_frac();
    let text_top = box_r.top() + (box_r.height() - total_h) * v_frac;

    let mut positioned = Vec::with_capacity(lines.len());
    let mut max_line_w = 0.0_f32;
    for (li, line) in lines.into_iter().enumerate() {
        let lw = measure_line_width(&line, size, tf);
        max_line_w = max_line_w.max(lw);
        let lx = box_r.left() + (box_r.width() - lw) * h_frac;
        let ly = text_top + li as f32 * line_height;
        positioned.push(PositionedLine {
            text: line,
            origin: Pos2::new(lx, ly),
            width: lw,
        });
    }

    let fallback_w = max_line_w.max(20.0);
    let fallback_left = box_r.left() + (box_r.width() - fallback_w) * h_frac;
    let fallback_r = Rect::from_min_size(
        Pos2::new(fallback_left, text_top),
        Vec2::new(fallback_w, total_h),
    );
    let content_r = compute_glyph_ink_rect(&positioned, size, tf).unwrap_or(fallback_r);

    TextLayout {
        box_rect: box_r,
        content_rect: content_r,
        lines: positioned,
    }
}

/// Tight bounding rect around the actual wrapped text glyphs (not the stretched virtual box).
pub fn text_content_rect(
    pos: Pos2,
    text: &str,
    size: f32,
    placement: TextPlacement,
    tf: TextFont,
    box_size: Option<Vec2>,
) -> Rect {
    text_box_and_content_rects(pos, text, size, placement, tf, box_size).content_rect
}

pub fn text_drag_handle(content_r: Rect) -> Pos2 {
    content_r.center()
}

pub fn dash_params(stroke_width: f32, is_marker: bool) -> (f32, f32) {
    let w = stroke_width.max(1.0);
    if is_marker {
        ((w * 1.15).max(8.0), (w * 1.75).max(11.0))
    } else {
        ((w * 1.4).max(4.5), (w * 2.0).max(6.5))
    }
}

/// Split a polyline into tight alternating dash sub-polylines by arc length.
pub fn sample_dashed_polyline(pts: &[Pos2], dash_len: f32, gap_len: f32) -> Vec<Vec<Pos2>> {
    if pts.is_empty() {
        return Vec::new();
    }
    if pts.len() == 1 || dash_len <= 0.0 || gap_len <= 0.0 {
        return vec![pts.to_vec()];
    }

    let mut dashes: Vec<Vec<Pos2>> = Vec::new();
    let mut in_dash = true;
    let mut remaining = dash_len;
    let mut current: Vec<Pos2> = vec![pts[0]];

    for w in pts.windows(2) {
        let mut a = w[0];
        let b = w[1];
        let mut seg_rem = a.distance(b);
        if seg_rem < 1e-4 {
            continue;
        }
        let dir = (b - a) / seg_rem;
        while seg_rem > 1e-4 {
            if seg_rem <= remaining {
                if in_dash {
                    current.push(b);
                }
                remaining -= seg_rem;
                if remaining <= 1e-4 {
                    if in_dash {
                        if current.len() >= 2 {
                            dashes.push(std::mem::take(&mut current));
                        } else {
                            current.clear();
                        }
                        in_dash = false;
                        remaining = gap_len;
                    } else {
                        in_dash = true;
                        remaining = dash_len;
                        current = vec![b];
                    }
                }
                break;
            } else {
                let split = a + dir * remaining;
                if in_dash {
                    current.push(split);
                    if current.len() >= 2 {
                        dashes.push(std::mem::take(&mut current));
                    } else {
                        current.clear();
                    }
                    in_dash = false;
                    seg_rem -= remaining;
                    a = split;
                    remaining = gap_len;
                } else {
                    in_dash = true;
                    seg_rem -= remaining;
                    a = split;
                    remaining = dash_len;
                    current = vec![split];
                }
            }
        }
    }

    if in_dash && current.len() >= 2 {
        dashes.push(current);
    } else if dashes.is_empty() {
        dashes.push(vec![pts[0]]);
    }
    dashes
}

/// Shared arrowhead length formula used identically by GPU preview and CPU export.
pub fn arrow_head_len(stroke_width_px: f32, scale: f32, line_len_px: f32) -> f32 {
    (stroke_width_px * 3.0 + 10.0 * scale.max(0.5)).min(line_len_px * 0.55)
}

/// Shared rounded-rectangle corner radius formula (logical pixels) used identically by GPU preview and CPU export.
pub fn rect_corner_radius(thickness_logical: f32, width_logical: f32, height_logical: f32) -> f32 {
    (thickness_logical * 1.2)
        .clamp(4.0, 14.0)
        .min(width_logical.abs() * 0.45)
        .min(height_logical.abs() * 0.45)
}

/// Snap the callout arrow anchor to the closest of the 8 magnetic points on `box_rect`.
pub fn callout_anchor(box_rect: Rect, target: Pos2) -> Pos2 {
    let p = box_rect.expand(6.0);
    let pts = [
        p.left_top(),
        Pos2::new(p.center().x, p.top()),
        p.right_top(),
        Pos2::new(p.right(), p.center().y),
        p.right_bottom(),
        Pos2::new(p.center().x, p.bottom()),
        p.left_bottom(),
        Pos2::new(p.left(), p.center().y),
    ];
    pts.into_iter()
        .min_by(|a, b| a.distance_sq(target).total_cmp(&b.distance_sq(target)))
        .unwrap_or_else(|| p.center())
}

fn dist_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let len_sq = ab.length_sq();
    if len_sq < 1e-4 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

pub(super) fn contrasting_fg(c: Color32) -> Color32 {
    if crate::material::theme::luminance(c) > 55.0 {
        Color32::BLACK
    } else {
        Color32::WHITE
    }
}

pub(super) fn ellipse_points(rect: Rect, segments: usize) -> Vec<Pos2> {
    let center = rect.center();
    let rx = rect.width() * 0.5;
    let ry = rect.height() * 0.5;
    (0..segments)
        .map(|i| {
            let a = (i as f32 / segments as f32) * TAU;
            Pos2::new(center.x + rx * a.cos(), center.y + ry * a.sin())
        })
        .collect()
}

pub(super) fn to_rgba(c: Color32, alpha: u8) -> Rgba<u8> {
    Rgba([c.r(), c.g(), c.b(), alpha])
}

fn median_rgb(samples: &[[u8; 3]]) -> Option<Color32> {
    if samples.is_empty() {
        return None;
    }
    let mut rs: Vec<u8> = samples.iter().map(|p| p[0]).collect();
    let mut gs: Vec<u8> = samples.iter().map(|p| p[1]).collect();
    let mut bs: Vec<u8> = samples.iter().map(|p| p[2]).collect();
    let mid = samples.len() / 2;
    rs.select_nth_unstable(mid);
    gs.select_nth_unstable(mid);
    bs.select_nth_unstable(mid);
    Some(Color32::from_rgb(rs[mid], gs[mid], bs[mid]))
}

fn rgb_dist_sq(a: [u8; 3], b: [u8; 3]) -> i32 {
    let dr = a[0] as i32 - b[0] as i32;
    let dg = a[1] as i32 - b[1] as i32;
    let db = a[2] as i32 - b[2] as i32;
    dr * dr + dg * dg + db * db
}

/// Sample dominant background and glyph foreground colors for replacing OCR text in place.
pub fn sample_text_replacement_colors(
    img: &image::RgbaImage,
    region_origin: Pos2,
    scale_factor: f32,
    cover_rects: &[Rect],
    fallback_bg: Color32,
    fallback_fg: Color32,
) -> (Color32, Color32) {
    let iw = img.width() as i32;
    let ih = img.height() as i32;
    if iw == 0 || ih == 0 || cover_rects.is_empty() {
        return (fallback_bg, fallback_fg);
    }

    let sf = scale_factor.max(0.1);
    let px_rects: Vec<[i32; 4]> = cover_rects
        .iter()
        .map(|r| {
            let x0 = (((r.min.x - region_origin.x) * sf).floor() as i32).clamp(0, iw - 1);
            let y0 = (((r.min.y - region_origin.y) * sf).floor() as i32).clamp(0, ih - 1);
            let x1 = (((r.max.x - region_origin.x) * sf).ceil() as i32).clamp(x0 + 1, iw);
            let y1 = (((r.max.y - region_origin.y) * sf).ceil() as i32).clamp(y0 + 1, ih);
            [x0, y0, x1, y1]
        })
        .collect();

    let inside_any = |x: i32, y: i32| -> bool {
        px_rects
            .iter()
            .any(|pr| x >= pr[0] && x < pr[2] && y >= pr[1] && y < pr[3])
    };

    let ring_pad = ((3.0 * sf).round() as i32).max(2);
    let mut ring_coords: Vec<(i32, i32)> = Vec::new();
    for &[x0, y0, x1, y1] in &px_rects {
        let rx0 = (x0 - ring_pad).max(0);
        let ry0 = (y0 - ring_pad).max(0);
        let rx1 = (x1 + ring_pad).min(iw);
        let ry1 = (y1 + ring_pad).min(ih);
        for y in ry0..ry1 {
            let in_top_bot = y < y0 || y >= y1;
            if in_top_bot {
                for x in rx0..rx1 {
                    if !inside_any(x, y) {
                        ring_coords.push((x, y));
                    }
                }
            } else {
                for x in rx0..x0 {
                    if !inside_any(x, y) {
                        ring_coords.push((x, y));
                    }
                }
                for x in x1..rx1 {
                    if !inside_any(x, y) {
                        ring_coords.push((x, y));
                    }
                }
            }
        }
    }

    let mut bg_samples: Vec<[u8; 3]> = Vec::new();
    if ring_coords.len() >= 8 {
        let stride = (ring_coords.len() / 2000).max(1);
        for &(x, y) in ring_coords.iter().step_by(stride) {
            let p = img.get_pixel(x as u32, y as u32);
            bg_samples.push([p[0], p[1], p[2]]);
        }
    } else {
        for &[x0, y0, x1, y1] in &px_rects {
            for x in x0..x1 {
                let pt = img.get_pixel(x as u32, y0 as u32);
                bg_samples.push([pt[0], pt[1], pt[2]]);
                let pb = img.get_pixel(x as u32, (y1 - 1).max(y0) as u32);
                bg_samples.push([pb[0], pb[1], pb[2]]);
            }
            for y in (y0 + 1)..(y1 - 1).max(y0 + 1) {
                let pl = img.get_pixel(x0 as u32, y as u32);
                bg_samples.push([pl[0], pl[1], pl[2]]);
                let pr = img.get_pixel((x1 - 1).max(x0) as u32, y as u32);
                bg_samples.push([pr[0], pr[1], pr[2]]);
            }
        }
    }
    let bg_color = median_rgb(&bg_samples).unwrap_or(fallback_bg);
    let bg_rgb = [bg_color.r(), bg_color.g(), bg_color.b()];

    let total_area: usize = px_rects
        .iter()
        .map(|pr| ((pr[2] - pr[0]) as usize).saturating_mul((pr[3] - pr[1]) as usize))
        .sum();
    let stride = (total_area as f64 / 2500.0).sqrt().ceil().max(1.0) as i32;
    let mut fg_candidates: Vec<(i32, [u8; 3])> = Vec::new();
    for &[x0, y0, x1, y1] in &px_rects {
        let mut y = y0;
        while y < y1 {
            let mut x = x0;
            while x < x1 {
                let p = img.get_pixel(x as u32, y as u32);
                let rgb = [p[0], p[1], p[2]];
                let d2 = rgb_dist_sq(rgb, bg_rgb);
                if d2 >= 36 * 36 {
                    fg_candidates.push((d2, rgb));
                }
                x += stride;
            }
            y += stride;
        }
    }

    let fg_color = if fg_candidates.is_empty() {
        if contrasting_fg(bg_color) == Color32::BLACK {
            Color32::from_rgb(22, 22, 26)
        } else {
            Color32::from_rgb(248, 248, 250)
        }
    } else {
        let keep = (fg_candidates.len() * 3).div_ceil(10).clamp(1, 250);
        if keep < fg_candidates.len() {
            fg_candidates.select_nth_unstable_by_key(keep - 1, |a| std::cmp::Reverse(a.0));
        }
        let top_rgb: Vec<[u8; 3]> = fg_candidates
            .into_iter()
            .take(keep)
            .map(|(_, rgb)| rgb)
            .collect();
        let med = median_rgb(&top_rgb).unwrap_or(fallback_fg);
        if rgb_dist_sq([med.r(), med.g(), med.b()], bg_rgb) < 55 * 55 {
            if contrasting_fg(bg_color) == Color32::BLACK {
                Color32::from_rgb(22, 22, 26)
            } else {
                Color32::from_rgb(248, 248, 250)
            }
        } else {
            med
        }
    };

    (bg_color, fg_color)
}

/// Fit replacement text geometry (`pos`, `box_size`, `font_size`) into the original OCR rectangles.
pub fn fit_replacement_text(
    text: &str,
    cover_rects: &[Rect],
    vertical_text: bool,
    font: TextFont,
) -> (Pos2, Vec2, f32) {
    if cover_rects.is_empty() {
        return (Pos2::ZERO, Vec2::new(64.0, 20.0), 14.0);
    }
    let mut union_rect = cover_rects[0];
    for &r in &cover_rects[1..] {
        union_rect = union_rect.union(r);
    }

    let mut dims: Vec<f32> = cover_rects
        .iter()
        .map(|r| if vertical_text { r.width() } else { r.height() })
        .collect();
    dims.sort_by(|a, b| a.total_cmp(b));
    let line_h = dims[dims.len() / 2].max(1.0);

    if cover_rects.len() == 1 && !text.contains('\n') {
        let ref_layout = text_box_and_content_rects_uncached(
            Pos2::ZERO,
            text,
            100.0,
            TextPlacement::LeftTop,
            font,
            None,
        );
        let ink_ratio = (ref_layout.content_rect.height() / 100.0).clamp(0.70, 0.92);
        let base_size = (line_h / ink_ratio).clamp(10.0, 96.0);
        let orig_w = if vertical_text {
            union_rect.height().max(union_rect.width()).max(24.0)
        } else {
            union_rect.width().max(24.0)
        };
        let mut w = measure_line_width(text, base_size, font);
        let size = if w > orig_w * 1.15 && w > 1e-3 {
            let floor = (base_size * 0.75).max(10.0);
            let s = (base_size * (orig_w * 1.08 / w)).clamp(floor, base_size);
            w = measure_line_width(text, s, font);
            s
        } else {
            base_size
        };
        let box_w = w.max(orig_w) + 4.0;
        let min_h = if vertical_text {
            size
        } else {
            union_rect.height().max(size)
        };
        let layout = text_box_and_content_rects_uncached(
            Pos2::ZERO,
            text,
            size,
            TextPlacement::LeftTop,
            font,
            Some(Vec2::new(box_w, min_h)),
        );
        let pos = Pos2::new(
            union_rect.min.x,
            union_rect.center().y - layout.content_rect.center().y,
        );
        let box_size = Vec2::new(
            box_w,
            if vertical_text {
                layout.content_rect.height().max(size)
            } else {
                layout.content_rect.height().max(union_rect.height())
            },
        );
        (pos, box_size, size)
    } else {
        let base_size = (line_h / 0.82).clamp(10.0, 96.0);
        let floor = (base_size * 0.72).max(10.0);
        let target_w = if vertical_text {
            union_rect.width().max(180.0)
        } else {
            (union_rect.width() * 1.04).max(64.0)
        };
        let target_h = union_rect.height().max(line_h);
        let mut size = base_size;
        for _ in 0..6 {
            let layout = text_box_and_content_rects_uncached(
                Pos2::ZERO,
                text,
                size,
                TextPlacement::LeftTop,
                font,
                Some(Vec2::new(target_w, target_h)),
            );
            let layout_h = layout.content_rect.height();
            if layout_h <= target_h * 1.10 || size <= floor {
                break;
            }
            let ratio = (target_h / layout_h).sqrt().clamp(0.75, 0.96);
            size = (size * ratio).max(floor);
        }
        let layout_zero = text_box_and_content_rects_uncached(
            Pos2::ZERO,
            text,
            size,
            TextPlacement::LeftTop,
            font,
            Some(Vec2::new(target_w, target_h)),
        );
        let pos = Pos2::new(
            union_rect.min.x,
            union_rect.min.y - layout_zero.content_rect.min.y,
        );
        (pos, Vec2::new(target_w, target_h), size)
    }
}
