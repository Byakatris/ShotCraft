use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Color32, Pos2, Rect, Stroke, Vec2};
use image::RgbaImage;
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::window::{WindowAttributes, WindowId, WindowLevel};

use crate::capture::CapturedScreen;
use crate::material::{draw_rounded_texture_uv, with_alpha, ThemeColors};
use crate::render::{cached_base_font_definitions, GlEguiWindow, WindowChrome};

const FLASH_DURATION_SECS: f32 = 0.68;

#[derive(Debug, Clone, Copy)]
pub struct FlashFrame {
    pub scale: f32,
    pub center: Pos2,
    pub alpha: u8,
    pub dim_alpha: u8,
    pub radius: f32,
}

/// Compute one animation frame for `elapsed_secs` inside `logical_size`. Returns `None` once finished.
pub fn compute_flash_frame(elapsed_secs: f32, logical_size: Vec2) -> Option<FlashFrame> {
    if !elapsed_secs.is_finite() || elapsed_secs >= FLASH_DURATION_SECS {
        return None;
    }
    let t = (elapsed_secs.max(0.0) / FLASH_DURATION_SECS).clamp(0.0, 1.0);
    let local_rect = Rect::from_min_size(Pos2::ZERO, logical_size);
    let center_mid = local_rect.center();

    if t < 0.38 {
        let p1 = (t / 0.38).clamp(0.0, 1.0);
        let e1 = 1.0 - (1.0 - p1).powi(4);
        let scale = 1.0 - 0.30 * e1;
        Some(FlashFrame {
            scale,
            center: center_mid,
            alpha: 255,
            dim_alpha: 96,
            radius: 16.0 * e1,
        })
    } else {
        let p2 = ((t - 0.38) / 0.62).clamp(0.0, 1.0);
        let e2 = p2 * p2 * p2 * (p2 * (p2 * 6.0 - 15.0) + 10.0);
        let scale = (0.70 * (1.0 - e2)).max(0.002);
        let cy = center_mid.y + (local_rect.bottom() - center_mid.y) * e2;
        let alpha = ((1.0 - p2.powi(2)) * 255.0).round().clamp(0.0, 255.0) as u8;
        let dim_alpha = ((1.0 - e2) * 96.0).round().clamp(0.0, 96.0) as u8;
        Some(FlashFrame {
            scale,
            center: Pos2::new(center_mid.x, cy),
            alpha,
            dim_alpha,
            radius: 16.0 + 10.0 * e2,
        })
    }
}

pub struct CaptureFlashWindow {
    gl_win: GlEguiWindow,
    tex_id: egui::TextureId,
    bg_tex_id: Option<egui::TextureId>,
    logical_size: Vec2,
    theme: ThemeColors,
    badge: Option<String>,
    started_at: Option<Instant>,
    frame_interval: Duration,
    next_repaint_at: Option<Instant>,
}

impl CaptureFlashWindow {
    pub fn open(
        event_loop: &ActiveEventLoop,
        screen: &CapturedScreen,
        shot_image: &RgbaImage,
        bg_image: Option<&Arc<RgbaImage>>,
        theme: ThemeColors,
        badge: Option<String>,
    ) -> Result<Self, String> {
        #[allow(unused_mut)]
        let mut win_attrs = WindowAttributes::default()
            .with_title("ShotCraft Flash")
            .with_decorations(false)
            .with_transparent(false)
            .with_resizable(false)
            .with_window_level(WindowLevel::AlwaysOnTop);

        if screen.physical_coords {
            win_attrs = win_attrs
                .with_position(PhysicalPosition::new(screen.x, screen.y))
                .with_inner_size(PhysicalSize::new(
                    screen.physical_width.max(1),
                    screen.physical_height.max(1),
                ));
        } else {
            win_attrs = win_attrs
                .with_position(LogicalPosition::new(screen.x as f64, screen.y as f64))
                .with_inner_size(LogicalSize::new(
                    screen.logical_width as f64,
                    screen.logical_height as f64,
                ));
        }

        #[cfg(target_os = "windows")]
        {
            use winit::platform::windows::WindowAttributesExtWindows;
            win_attrs = win_attrs
                .with_skip_taskbar(true)
                .with_undecorated_shadow(false);
        }

        let physical_bounds = screen.physical_coords.then_some((
            screen.x,
            screen.y,
            screen.physical_width.max(1),
            screen.physical_height.max(1),
        ));
        let mut gl_win = GlEguiWindow::open(
            event_loop,
            win_attrs,
            WindowChrome::Overlay {
                transparent: false,
                physical_bounds,
            },
            false,
            |ctx| ctx.set_fonts(cached_base_font_definitions()),
        )?;
        let _ = gl_win.window.set_cursor_hittest(false);

        let tex_id = gl_win.upload_rgba_texture(shot_image)?;
        let bg_tex_id = match bg_image {
            Some(bg) => Some(gl_win.upload_rgba_texture(bg)?),
            None => None,
        };

        let frame_interval = gl_win.monitor_frame_interval();
        let mut flash = Self {
            gl_win,
            tex_id,
            bg_tex_id,
            logical_size: Vec2::new(screen.logical_width.max(1.0), screen.logical_height.max(1.0)),
            theme,
            badge,
            started_at: None,
            frame_interval,
            next_repaint_at: None,
        };
        if let Some(initial) = compute_flash_frame(0.0, flash.logical_size) {
            flash.paint_flash_frame(initial);
        }
        flash.gl_win.show_overlay();
        flash.sync_logical_size();
        flash.gl_win.window.request_redraw();

        Ok(flash)
    }

    pub fn window_id(&self) -> WindowId {
        self.gl_win.window_id()
    }

    pub fn next_wakeup_at(&self) -> Option<Instant> {
        self.next_repaint_at
    }

    pub fn on_wakeup_tick(&mut self, now: Instant) {
        if let Some(at) = self.next_repaint_at
            && now >= at
        {
            self.next_repaint_at = None;
            self.gl_win.window.request_redraw();
        }
    }

    fn sync_logical_size(&mut self) {
        let size = self.gl_win.window.inner_size();
        if size.width > 0 && size.height > 0 {
            let sf = (self.gl_win.window.scale_factor() as f32).max(1.0);
            self.logical_size = Vec2::new(size.width as f32 / sf, size.height as f32 / sf);
        }
    }

    fn paint_flash_frame(&mut self, frame: FlashFrame) {
        self.gl_win.make_current();
        let local_rect = Rect::from_min_size(Pos2::ZERO, self.logical_size);
        let raw_input = self.gl_win.take_egui_input();
        let frame_rect = Rect::from_center_size(frame.center, self.logical_size * frame.scale);
        let tint = Color32::from_rgba_unmultiplied(255, 255, 255, frame.alpha);
        let border_col = with_alpha(self.theme.accent, frame.alpha);
        let toast_bg = with_alpha(
            self.theme.surface,
            ((frame.alpha as f32) * 0.94).round().clamp(0.0, 255.0) as u8,
        );
        let toast_fg = with_alpha(self.theme.on_surface, frame.alpha);

        let card_tex_id = self.tex_id;
        let bg_tex_id = self.bg_tex_id.unwrap_or(card_tex_id);
        let full_output = self.gl_win.egui_ctx.run(raw_input, |ctx| {
            let painter = ctx.layer_painter(egui::LayerId::background());
            painter.image(
                bg_tex_id,
                local_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
            painter.rect_filled(
                local_rect,
                0.0,
                Color32::from_black_alpha(frame.dim_alpha),
            );
            draw_rounded_texture_uv(
                &painter,
                card_tex_id,
                frame_rect.size(),
                Rect::from_min_size(Pos2::ZERO, frame_rect.size()),
                frame_rect,
                frame.radius,
                tint,
            );
            painter.rect_stroke(
                frame_rect,
                frame.radius,
                Stroke::new(2.8_f32, border_col),
                egui::StrokeKind::Outside,
            );
            if let Some(badge_text) = self.badge.as_deref()
                && frame.alpha > 8
            {
                let font = egui::FontId::proportional(13.0);
                let galley = painter.layout_no_wrap(badge_text.to_string(), font.clone(), toast_fg);
                let pill_w = (galley.size().x + 38.0).max(96.0);
                let pill_h = 32.0;
                let pill_center = Pos2::new(local_rect.center().x, local_rect.bottom() - 54.0);
                let pill_rect = Rect::from_center_size(pill_center, Vec2::new(pill_w, pill_h));
                let shadow_alpha = ((frame.alpha as f32) * if self.theme.is_dark { 0.42 } else { 0.16 })
                    .round()
                    .clamp(0.0, 255.0) as u8;
                painter.add(
                    egui::Shadow {
                        offset: [0, 6],
                        blur: 16,
                        spread: 0,
                        color: Color32::from_black_alpha(shadow_alpha),
                    }
                    .as_shape(pill_rect, pill_h * 0.5),
                );
                painter.rect_filled(pill_rect, pill_h * 0.5, toast_bg);
                painter.circle_filled(
                    Pos2::new(pill_rect.left() + 14.0, pill_rect.center().y),
                    4.0,
                    border_col,
                );
                painter.galley(
                    Pos2::new(
                        pill_rect.left() + 24.0,
                        pill_rect.center().y - galley.size().y * 0.5,
                    ),
                    galley,
                    toast_fg,
                );
            }
        });

        self.gl_win
            .paint_frame([0.0, 0.0, 0.0, 1.0], full_output);
    }

    /// Returns `true` when the shrink & fade-out animation is finished or closed.
    pub fn handle_window_event(&mut self, event: &WindowEvent) -> bool {
        if matches!(event, WindowEvent::CloseRequested) {
            return true;
        }
        if matches!(
            event,
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }
        ) {
            self.sync_logical_size();
        }
        let _ = self.gl_win.on_window_event(event);
        if !matches!(event, WindowEvent::RedrawRequested) {
            return false;
        }

        let start = *self.started_at.get_or_insert_with(Instant::now);
        let Some(frame) = compute_flash_frame(start.elapsed().as_secs_f32(), self.logical_size)
        else {
            return true;
        };

        self.paint_flash_frame(frame);
        if cfg!(target_os = "windows") && !self.gl_win.is_dcomp() {
            // Layered windows do not wait on DWM/WGL VSync, so pace frames to monitor Hz.
            self.next_repaint_at = Some(Instant::now() + self.frame_interval);
        } else {
            // VSync (`SwapInterval::Wait(1)`) paces every animation frame at native display Hz (60..520+ Hz).
            self.next_repaint_at = None;
            self.gl_win.window.request_redraw();
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flash_frame_curve_continuity_and_bounds() {
        let size = Vec2::new(1000.0, 800.0);

        let f0 = compute_flash_frame(0.0, size).unwrap();
        assert!((f0.scale - 1.0).abs() < 1e-4);
        assert_eq!(f0.alpha, 255);
        assert_eq!(f0.dim_alpha, 96);
        assert_eq!(f0.center, Pos2::new(500.0, 400.0));

        let f_before = compute_flash_frame(FLASH_DURATION_SECS * 0.3799, size).unwrap();
        let f_after = compute_flash_frame(FLASH_DURATION_SECS * 0.3801, size).unwrap();
        assert!((f_before.scale - f_after.scale).abs() < 0.01);
        assert!((f_before.radius - f_after.radius).abs() < 0.1);
        assert!(f_before.alpha == 255 && f_after.alpha == 255);
        assert_eq!(f_before.dim_alpha, 96);

        let f_late = compute_flash_frame(FLASH_DURATION_SECS * 0.85, size).unwrap();
        assert!(f_late.scale < 0.70 && f_late.scale >= 0.002);
        assert!(f_late.center.y > 400.0 && f_late.center.y <= 800.0);
        assert!(f_late.alpha < 255);
        assert!(f_late.dim_alpha < 96);

        assert!(compute_flash_frame(FLASH_DURATION_SECS, size).is_none());
        assert!(compute_flash_frame(FLASH_DURATION_SECS + 1.0, size).is_none());
        assert!(compute_flash_frame(f32::NAN, size).is_none());
    }
}
