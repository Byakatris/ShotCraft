use std::time::{Duration, Instant};

use egui::{Color32, Key, Pos2, Rect, Stroke, Vec2};
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{WindowAttributes, WindowId, WindowLevel};

use crate::icons;
use crate::material::{draw_m3_panel, lerp_color, spring_animate, spring_init_if_missing, ThemeColors};
use crate::platform::monitor_work_area_and_scale;
use crate::render::{cached_base_font_definitions, GlEguiWindow, WindowChrome};
use crate::settings::{AppSettings, Language, Strings};
use crate::tray::format_update_menu_label;

const MENU_LOGICAL_W: f32 = 304.0;
const SHADOW_PAD_X: f32 = 16.0;
const SHADOW_PAD_TOP: f32 = 12.0;
const SHADOW_PAD_BOTTOM: f32 = 22.0;
const ROW_H: f32 = 32.0;
const DIV_H: f32 = 11.0;
const PAD_Y: f32 = 8.0;
const PANEL_H: f32 = PAD_Y * 2.0 + 8.0 * ROW_H + 2.0 * DIV_H;
const WIN_LOGICAL_W: f32 = MENU_LOGICAL_W + SHADOW_PAD_X * 2.0;
const WIN_LOGICAL_H: f32 = PANEL_H + SHADOW_PAD_TOP + SHADOW_PAD_BOTTOM;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayMenuAction {
    CaptureFull,
    CaptureArea,
    CaptureWindow,
    LiveDraw,
    OpenFolder,
    Settings,
    CheckUpdates,
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayMenuOutcome {
    KeepOpen,
    Close,
    Action(TrayMenuAction),
}

const ALL_ACTIONS: [TrayMenuAction; 8] = [
    TrayMenuAction::CaptureFull,
    TrayMenuAction::CaptureArea,
    TrayMenuAction::CaptureWindow,
    TrayMenuAction::LiveDraw,
    TrayMenuAction::OpenFolder,
    TrayMenuAction::Settings,
    TrayMenuAction::CheckUpdates,
    TrayMenuAction::Quit,
];

/// Compute physical top-left origin for the popup menu near `anchor_px` clamped inside `work_rect` `(left, top, right, bottom)`.
pub(crate) fn compute_tray_menu_origin(
    anchor_px: (i32, i32),
    menu_px: (u32, u32),
    work_rect: (i32, i32, i32, i32),
) -> (i32, i32) {
    let (wl, wt, wr, wb) = work_rect;
    let mw = menu_px.0.min(i32::MAX as u32) as i32;
    let mh = menu_px.1.min(i32::MAX as u32) as i32;

    let min_x = wl + 8;
    let max_x = (wr - mw - 8).max(min_x);
    let x = (anchor_px.0 - mw / 2).clamp(min_x, max_x);

    let min_y = wt + 4;
    let max_y = (wb - mh - 4).max(min_y);
    let work_mid_y = wt + (wb - wt) / 2;
    let y = if anchor_px.1 >= work_mid_y {
        (wb - mh - 4).clamp(min_y, max_y)
    } else {
        min_y
    };
    (x, y)
}

fn configure_menu_fonts(ctx: &egui::Context) {
    ctx.set_fonts(cached_base_font_definitions());

    let mut style = (*ctx.style()).clone();
    style.visuals.dark_mode = true;
    ctx.set_style(style);
}

#[allow(dead_code)]
pub struct TrayMenuWindow {
    gl_win: GlEguiWindow,
    excluded_from_capture: bool,
    lang: Language,
    theme: ThemeColors,
    hotkeys: [String; 4],
    update_label: String,
    has_update: bool,
    opened_at: Instant,
    has_received_focus: bool,
    selected_idx: Option<usize>,
    logical_size: Vec2,
}

#[allow(dead_code)]
impl TrayMenuWindow {
    pub fn open(
        event_loop: &ActiveEventLoop,
        anchor_px: (i32, i32),
        settings: &AppSettings,
        available_version: Option<&str>,
    ) -> Result<Self, String> {
        let (work_rect, scale) = monitor_work_area_and_scale(anchor_px);
        let phys_w = (WIN_LOGICAL_W * scale).round().max(1.0) as u32;
        let phys_h = (WIN_LOGICAL_H * scale).round().max(1.0) as u32;
        let (ox, oy) = compute_tray_menu_origin(anchor_px, (phys_w, phys_h), work_rect);

        #[allow(unused_mut)]
        let mut win_attrs = WindowAttributes::default()
            .with_title("ShotCraft Menu")
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_window_level(WindowLevel::AlwaysOnTop)
            .with_position(PhysicalPosition::new(ox, oy))
            .with_inner_size(PhysicalSize::new(phys_w, phys_h));

        #[cfg(target_os = "windows")]
        {
            use winit::platform::windows::WindowAttributesExtWindows;
            win_attrs = win_attrs
                .with_skip_taskbar(true)
                .with_undecorated_shadow(false);
        }

        let gl_win = GlEguiWindow::open(
            event_loop,
            win_attrs,
            WindowChrome::Overlay {
                transparent: true,
                physical_bounds: Some((ox, oy, phys_w, phys_h)),
            },
            false,
            configure_menu_fonts,
        )?;

        let excluded_from_capture = gl_win.exclude_from_capture();
        let t = Strings::for_lang(settings.language);
        let theme = ThemeColors::from_positions(settings.bg_color_pos, settings.accent_color_pos);
        let mut menu = Self {
            gl_win,
            excluded_from_capture,
            lang: settings.language,
            theme,
            hotkeys: [
                settings.hk_fullscreen.display(),
                settings.hk_area.display(),
                settings.hk_window.display(),
                settings.hk_live_draw.display(),
            ],
            update_label: format_update_menu_label(t, available_version),
            has_update: available_version.is_some(),
            opened_at: Instant::now(),
            has_received_focus: false,
            selected_idx: None,
            logical_size: Vec2::new(WIN_LOGICAL_W, WIN_LOGICAL_H),
        };

        let _ = menu.draw_frame();
        menu.gl_win.show_overlay();
        menu.sync_logical_size();
        menu.gl_win.set_foreground();
        menu.gl_win.window.request_redraw();

        Ok(menu)
    }

    pub fn window_id(&self) -> WindowId {
        self.gl_win.window_id()
    }

    pub fn is_excluded_from_capture(&self) -> bool {
        self.excluded_from_capture
    }

    fn sync_logical_size(&mut self) {
        let size = self.gl_win.window.inner_size();
        if size.width > 0 && size.height > 0 {
            let sf = (self.gl_win.window.scale_factor() as f32).max(1.0);
            self.logical_size = Vec2::new(size.width as f32 / sf, size.height as f32 / sf);
        }
    }

    pub fn handle_window_event(&mut self, event: &WindowEvent) -> TrayMenuOutcome {
        match event {
            WindowEvent::CloseRequested => return TrayMenuOutcome::Close,
            WindowEvent::Focused(true) => {
                self.has_received_focus = true;
            }
            WindowEvent::Focused(false) => {
                if self.has_received_focus || self.opened_at.elapsed() >= Duration::from_millis(120)
                {
                    return TrayMenuOutcome::Close;
                }
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                self.sync_logical_size();
            }
            WindowEvent::KeyboardInput { event: key_ev, .. }
                if key_ev.state == ElementState::Pressed =>
            {
                match key_ev.physical_key {
                    PhysicalKey::Code(KeyCode::Escape) => return TrayMenuOutcome::Close,
                    PhysicalKey::Code(KeyCode::ArrowDown) => {
                        self.selected_idx = Some(match self.selected_idx {
                            Some(i) => (i + 1) % ALL_ACTIONS.len(),
                            None => 0,
                        });
                        self.gl_win.window.request_redraw();
                    }
                    PhysicalKey::Code(KeyCode::ArrowUp) => {
                        self.selected_idx = Some(match self.selected_idx {
                            Some(0) | None => ALL_ACTIONS.len() - 1,
                            Some(i) => i - 1,
                        });
                        self.gl_win.window.request_redraw();
                    }
                    PhysicalKey::Code(KeyCode::Enter) => {
                        if let Some(idx) = self.selected_idx
                            && let Some(&action) = ALL_ACTIONS.get(idx)
                        {
                            return TrayMenuOutcome::Action(action);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }

        if self.gl_win.on_window_event(event) {
            self.gl_win.window.request_redraw();
        }

        if matches!(event, WindowEvent::RedrawRequested) {
            return self.draw_frame();
        }

        TrayMenuOutcome::KeepOpen
    }

    fn draw_frame(&mut self) -> TrayMenuOutcome {
        self.gl_win.make_current();
        let raw_input = self.gl_win.take_egui_input();
        let mut outcome = TrayMenuOutcome::KeepOpen;
        let t = Strings::for_lang(self.lang);
        let theme = self.theme;
        let hotkeys = &self.hotkeys;
        let update_label = &self.update_label;
        let has_update = self.has_update;
        let selected_idx = &mut self.selected_idx;

        let full_output = self.gl_win.egui_ctx.run(raw_input, |ctx| {
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                outcome = TrayMenuOutcome::Close;
                return;
            }

            let pop_id = egui::Id::new("tray_menu_pop_in");
            spring_init_if_missing(ctx, pop_id, 0.0);
            let pop_t = spring_animate(ctx, pop_id, 1.0, 0.30, 0.82).clamp(0.0, 1.0);
            let slide_y = (1.0 - pop_t) * 6.0;
            let panel_rect = Rect::from_min_size(
                Pos2::new(SHADOW_PAD_X, SHADOW_PAD_TOP + slide_y),
                Vec2::new(MENU_LOGICAL_W, PANEL_H),
            );
            if ctx.input(|i| {
                i.pointer.primary_clicked()
                    && i.pointer
                        .interact_pos()
                        .is_some_and(|p| !panel_rect.contains(p))
            }) {
                outcome = TrayMenuOutcome::Close;
                return;
            }

            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    draw_m3_panel(ui.painter(), panel_rect, 14.0, &theme);

                    type TrayRowEntry<'a> = (
                        TrayMenuAction,
                        &'a str,
                        &'a str,
                        fn(&egui::Painter, Rect, Color32),
                        bool,
                    );
                    let rows: [TrayRowEntry<'_>; 8] = [
                        (
                            TrayMenuAction::CaptureFull,
                            t.menu_full,
                            &hotkeys[0],
                            icons::draw_tray_fullscreen_icon,
                            false,
                        ),
                        (
                            TrayMenuAction::CaptureArea,
                            t.menu_area,
                            &hotkeys[1],
                            icons::draw_tray_area_icon,
                            false,
                        ),
                        (
                            TrayMenuAction::CaptureWindow,
                            t.menu_window,
                            &hotkeys[2],
                            icons::draw_tray_window_icon,
                            false,
                        ),
                        (
                            TrayMenuAction::LiveDraw,
                            t.menu_live_draw,
                            &hotkeys[3],
                            icons::draw_tray_live_draw_icon,
                            false,
                        ),
                        (
                            TrayMenuAction::OpenFolder,
                            t.menu_open_folder,
                            "",
                            icons::draw_tray_folder_icon,
                            false,
                        ),
                        (
                            TrayMenuAction::Settings,
                            t.menu_settings,
                            "",
                            icons::draw_tray_settings_icon,
                            false,
                        ),
                        (
                            TrayMenuAction::CheckUpdates,
                            update_label,
                            "",
                            icons::draw_tray_update_icon,
                            has_update,
                        ),
                        (
                            TrayMenuAction::Quit,
                            t.menu_quit,
                            "",
                            icons::draw_tray_quit_icon,
                            false,
                        ),
                    ];

                    let mut cur_y = panel_rect.top() + PAD_Y;
                    let inner_left = panel_rect.left() + 8.0;
                    let inner_w = panel_rect.width() - 16.0;

                    for (idx, (action, label, shortcut, icon_fn, accent_badge)) in
                        rows.into_iter().enumerate()
                    {
                        if idx == 4 || idx == 7 {
                            let div_y = cur_y + DIV_H * 0.5;
                            ui.painter().line_segment(
                                [
                                    Pos2::new(panel_rect.left() + 14.0, div_y),
                                    Pos2::new(panel_rect.right() - 14.0, div_y),
                                ],
                                Stroke::new(1.0_f32, theme.outline),
                            );
                            cur_y += DIV_H;
                        }

                        let row_rect =
                            Rect::from_min_size(Pos2::new(inner_left, cur_y), Vec2::new(inner_w, ROW_H));
                        let resp = ui.interact(
                            row_rect,
                            egui::Id::new(("tray_menu_row", idx)),
                            egui::Sense::click(),
                        );
                        if resp.hovered() {
                            *selected_idx = Some(idx);
                            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        let active = resp.hovered() || *selected_idx == Some(idx);
                        let hover_t = spring_animate(
                            ctx,
                            egui::Id::new(("tray_row_hov", idx)),
                            if active { 1.0 } else { 0.0 },
                            0.24,
                            0.85,
                        )
                        .clamp(0.0, 1.0);

                        let is_quit = action == TrayMenuAction::Quit;
                        let danger_col = Color32::from_rgb(248, 113, 113);
                        if hover_t > 0.01 {
                            let pill_col = if is_quit {
                                Color32::from_rgba_unmultiplied(
                                    220,
                                    56,
                                    68,
                                    (48.0 * hover_t).round() as u8,
                                )
                            } else {
                                Color32::from_rgba_unmultiplied(
                                    theme.accent.r(),
                                    theme.accent.g(),
                                    theme.accent.b(),
                                    (36.0 * hover_t).round() as u8,
                                )
                            };
                            ui.painter().rect_filled(row_rect, 8.0, pill_col);
                            let stroke_col = if is_quit {
                                Color32::from_rgba_unmultiplied(
                                    248,
                                    113,
                                    113,
                                    (120.0 * hover_t).round() as u8,
                                )
                            } else {
                                Color32::from_rgba_unmultiplied(
                                    theme.accent.r(),
                                    theme.accent.g(),
                                    theme.accent.b(),
                                    (110.0 * hover_t).round() as u8,
                                )
                            };
                            ui.painter().rect_stroke(
                                row_rect,
                                8.0,
                                Stroke::new(1.0_f32, stroke_col),
                                egui::StrokeKind::Inside,
                            );
                        }

                        let base_fg = if accent_badge {
                            theme.accent
                        } else {
                            theme.on_surface
                        };
                        let fg = if is_quit {
                            lerp_color(theme.on_surface, danger_col, hover_t)
                        } else {
                            lerp_color(base_fg, theme.accent, hover_t * 0.7)
                        };

                        let icon_rect = Rect::from_center_size(
                            Pos2::new(row_rect.left() + 18.0, row_rect.center().y),
                            Vec2::splat(16.0),
                        );
                        icon_fn(ui.painter(), icon_rect, fg);

                        ui.painter().text(
                            Pos2::new(row_rect.left() + 36.0, row_rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            label,
                            egui::FontId::proportional(13.5),
                            fg,
                        );

                        if accent_badge {
                            ui.painter().circle_filled(
                                Pos2::new(row_rect.right() - 14.0, row_rect.center().y),
                                3.5,
                                theme.accent,
                            );
                        }

                        if !shortcut.is_empty() {
                            let muted = Color32::from_rgba_unmultiplied(
                                theme.on_surface.r(),
                                theme.on_surface.g(),
                                theme.on_surface.b(),
                                150,
                            );
                            let sc_col = lerp_color(muted, theme.accent, hover_t);
                            ui.painter().text(
                                Pos2::new(row_rect.right() - 10.0, row_rect.center().y),
                                egui::Align2::RIGHT_CENTER,
                                shortcut,
                                egui::FontId::proportional(11.5),
                                sc_col,
                            );
                        }

                        if resp.clicked() {
                            outcome = TrayMenuOutcome::Action(action);
                        }

                        cur_y += ROW_H;
                    }
                });
        });

        let needs_repaint = self.gl_win.paint_frame([0.0, 0.0, 0.0, 0.0], full_output);
        if needs_repaint {
            self.gl_win.window.request_redraw();
        }
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_menu_origin_positions_above_bottom_taskbar_and_clamps_edges() {
        let menu_px = (324, 314);
        let work = (0, 0, 1920, 1032);

        // Typical bottom-right system tray near (1780, 1055)
        let (x, y) = compute_tray_menu_origin((1780, 1055), menu_px, work);
        assert_eq!(x, 1920 - 324 - 8);
        assert_eq!(y, 1032 - 314 - 4);

        // Top taskbar near (960, 20)
        let (tx, ty) = compute_tray_menu_origin((960, 20), menu_px, (0, 48, 1920, 1080));
        assert_eq!(tx, 960 - 162);
        assert_eq!(ty, 48 + 4);

        // Negative secondary monitor coordinates
        let (nx, ny) = compute_tray_menu_origin((-100, 1050), menu_px, (-1920, 0, 0, 1040));
        assert!((-1912..=-332).contains(&nx));
        assert_eq!(ny, 1040 - 314 - 4);
    }

    #[test]
    fn tray_menu_shadow_padding_contains_elevation_shadow_during_pop_in() {
        const {
            assert!(SHADOW_PAD_X >= 10.0);
            assert!(SHADOW_PAD_TOP >= 6.0);
            assert!(SHADOW_PAD_BOTTOM >= 20.0);
        }
    }
}
