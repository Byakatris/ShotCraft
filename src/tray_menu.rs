use std::time::{Duration, Instant};

use egui::{Color32, Key, Pos2, Rect, Stroke, Vec2};
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{WindowAttributes, WindowId, WindowLevel};

use crate::icons;
use crate::material::{
    button_press_hold, draw_m3_panel, lerp_color, morph_radius, spring_animate,
    spring_init_if_missing, spring_stretch_scale, with_alpha, ThemeColors,
};
use crate::platform::monitor_work_area_and_scale;
use crate::render::{configure_egui_dark_fonts, GlEguiWindow, WindowChrome};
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

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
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
    frame_interval: Duration,
    next_repaint_at: Option<Instant>,
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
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
            configure_egui_dark_fonts,
        )?;

        let excluded_from_capture = gl_win.exclude_from_capture();
        let t = Strings::for_lang(settings.language);
        let theme = ThemeColors::from_seed(settings.dark_mode, settings.accent_color_pos);
        let frame_interval = gl_win.monitor_frame_interval();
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
            frame_interval,
            next_repaint_at: None,
        };

        let _ = menu.draw_frame();
        menu.gl_win.show_overlay();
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

    pub fn next_wakeup_at(&self) -> Option<Instant> {
        self.next_repaint_at
    }

    pub fn on_wakeup_tick(&mut self) {
        self.next_repaint_at = None;
        self.gl_win.window.request_redraw();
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
            outcome = draw_tray_menu_ui(
                ctx,
                t,
                &theme,
                hotkeys,
                update_label,
                has_update,
                selected_idx,
                true,
            );
        });

        let repaint_delay = self.gl_win.paint_frame([0.0, 0.0, 0.0, 0.0], full_output);
        if repaint_delay == Some(Duration::ZERO) {
            if cfg!(target_os = "windows") && !self.gl_win.is_dcomp() {
                self.next_repaint_at = Some(Instant::now() + self.frame_interval);
            } else {
                self.next_repaint_at = None;
                self.gl_win.window.request_redraw();
            }
        } else {
            self.next_repaint_at = repaint_delay.map(|d| Instant::now() + d);
        }
        outcome
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_tray_menu_ui(
    ctx: &egui::Context,
    t: &Strings,
    theme: &ThemeColors,
    hotkeys: &[String; 4],
    update_label: &str,
    has_update: bool,
    selected_idx: &mut Option<usize>,
    animate_pop: bool,
) -> TrayMenuOutcome {
    let mut outcome = TrayMenuOutcome::KeepOpen;
    if ctx.input(|i| i.key_pressed(Key::Escape)) {
        return TrayMenuOutcome::Close;
    }

    let slide_y = if animate_pop {
        let pop_id = egui::Id::new("tray_menu_pop_in");
        spring_init_if_missing(ctx, pop_id, 0.0);
        let pop_t = spring_animate(ctx, pop_id, 1.0, 0.30, 0.82).clamp(0.0, 1.0);
        (1.0 - pop_t) * 6.0
    } else {
        0.0
    };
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
        return TrayMenuOutcome::Close;
    }

    theme.apply_to_egui(ctx);
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE)
        .show(ctx, |ui| {
            draw_m3_panel(ui.painter(), panel_rect, 16.0, theme);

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
            let pointer_pos = ctx.input(|i| i.pointer.hover_pos());
            let mut any_row_hovered = false;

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
                        Stroke::new(0.8_f32, with_alpha(theme.outline, 80)),
                    );
                    cur_y += DIV_H;
                }

                let row_rect =
                    Rect::from_min_size(Pos2::new(inner_left, cur_y), Vec2::new(inner_w, ROW_H));
                let row_id = egui::Id::new(("tray_menu_row", idx));
                let resp = ui.interact(row_rect, row_id, egui::Sense::click());
                if resp.hovered() {
                    any_row_hovered = true;
                    *selected_idx = Some(idx);
                    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let active = resp.hovered() || *selected_idx == Some(idx);
                let pressed = button_press_hold(
                    ctx,
                    row_id,
                    resp.is_pointer_button_down_on(),
                    resp.clicked(),
                );
                let hover_t = if animate_pop {
                    spring_animate(
                        ctx,
                        egui::Id::new(("tray_row_hov", idx)),
                        if active { 1.0 } else { 0.0 },
                        0.24,
                        0.85,
                    )
                    .clamp(0.0, 1.0)
                } else if active {
                    1.0
                } else {
                    0.0
                };

                let scale = if animate_pop {
                    spring_stretch_scale(ctx, row_id, active, pressed)
                } else {
                    Vec2::splat(1.0)
                };
                // Cap horizontal growth on wide menu rows so edges never collide with the panel frame.
                let grow_x = (row_rect.width() * (scale.x - 1.0)).clamp(-6.0, 6.0);
                let draw_rect = Rect::from_center_size(
                    row_rect.center(),
                    Vec2::new(row_rect.width() + grow_x, row_rect.height() * scale.y),
                );
                let row_r = if animate_pop {
                    morph_radius(ctx, row_id, draw_rect.height(), active || pressed)
                } else if active {
                    (draw_rect.height() * 0.28).clamp(6.0, 10.0)
                } else {
                    draw_rect.height() * 0.5
                };

                let is_quit = action == TrayMenuAction::Quit;
                let danger_col = Color32::from_rgb(220, 56, 68);
                if hover_t > 0.01 {
                    let pill_col = if is_quit {
                        with_alpha(danger_col, (220.0 * hover_t).round() as u8)
                    } else {
                        with_alpha(theme.accent, (255.0 * hover_t).round() as u8)
                    };
                    ui.painter().rect_filled(draw_rect, row_r, pill_col);
                }

                let base_fg = if accent_badge {
                    theme.accent
                } else {
                    theme.on_surface
                };
                let active_fg = if is_quit {
                    Color32::WHITE
                } else {
                    theme.on_accent
                };
                let fg = lerp_color(base_fg, active_fg, hover_t);

                let icon_rect = Rect::from_center_size(
                    Pos2::new(draw_rect.left() + 18.0, draw_rect.center().y),
                    Vec2::splat(16.0),
                );
                icon_fn(ui.painter(), icon_rect, fg);

                ui.painter().text(
                    Pos2::new(draw_rect.left() + 36.0, draw_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    label,
                    egui::FontId::proportional(13.5),
                    fg,
                );

                if accent_badge {
                    let dot_col = lerp_color(theme.accent, theme.on_accent, hover_t);
                    ui.painter().circle_filled(
                        Pos2::new(draw_rect.right() - 14.0, draw_rect.center().y),
                        3.5,
                        dot_col,
                    );
                }

                if !shortcut.is_empty() {
                    let muted = with_alpha(theme.on_surface, 150);
                    let sc_col = lerp_color(muted, with_alpha(theme.on_accent, 220), hover_t);
                    ui.painter().text(
                        Pos2::new(draw_rect.right() - 10.0, draw_rect.center().y),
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
            if !any_row_hovered
                && let Some(p) = pointer_pos
                && !panel_rect.contains(p)
            {
                *selected_idx = None;
            }
        });

    outcome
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

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "Manual preview renderer for Windows Tray Menu via SHOTCRAFT_TRAY_PREVIEW_PNG"]
    fn render_tray_menu_preview_png() {
        use std::ffi::{c_char, c_int, c_void, CStr};
        use glow::HasContext;

        #[link(name = "OpenGL", kind = "framework")]
        unsafe extern "C" {
            fn CGLChoosePixelFormat(
                attribs: *const i32,
                pix: *mut *mut c_void,
                npix: *mut i32,
            ) -> i32;
            fn CGLDestroyPixelFormat(pix: *mut c_void) -> i32;
            fn CGLCreateContext(
                pix: *mut c_void,
                share: *mut c_void,
                ctx: *mut *mut c_void,
            ) -> i32;
            fn CGLDestroyContext(ctx: *mut c_void) -> i32;
            fn CGLSetCurrentContext(ctx: *mut c_void) -> i32;
        }
        #[link(name = "CoreFoundation", kind = "framework")]
        unsafe extern "C" {
            fn CFBundleGetBundleWithIdentifier(bundle_id: *const c_void) -> *mut c_void;
            fn CFBundleGetFunctionPointerForName(
                bundle: *mut c_void,
                name: *const c_void,
            ) -> *const c_void;
            fn CFStringCreateWithCString(
                alloc: *const c_void,
                c_str: *const c_char,
                encoding: u32,
            ) -> *mut c_void;
            fn CFRelease(cf: *const c_void);
        }

        let out_path = std::env::var("SHOTCRAFT_TRAY_PREVIEW_PNG")
            .expect("Set SHOTCRAFT_TRAY_PREVIEW_PNG");

        let attribs: [i32; 8] = [
            99, 0x3200, // kCGLPFAOpenGLProfile, kCGLOGLPVersion_3_2_Core
            5,          // kCGLPFAAccelerated
            8, 24,      // kCGLPFAColorSize, 24
            11, 8,      // kCGLPFAAlphaSize, 8
            0,
        ];
        let mut pix: *mut c_void = std::ptr::null_mut();
        let mut npix: i32 = 0;
        let mut cgl_ctx: *mut c_void = std::ptr::null_mut();
        unsafe {
            let mut err = CGLChoosePixelFormat(attribs.as_ptr(), &mut pix, &mut npix);
            if err != 0 || pix.is_null() {
                let sw_attribs: [i32; 7] = [99, 0x3200, 8, 24, 11, 8, 0];
                err = CGLChoosePixelFormat(sw_attribs.as_ptr(), &mut pix, &mut npix);
                assert_eq!(err, 0, "CGLChoosePixelFormat failed");
            }
            assert_eq!(
                CGLCreateContext(pix, std::ptr::null_mut(), &mut cgl_ctx),
                0,
                "CGLCreateContext failed"
            );
            CGLDestroyPixelFormat(pix);
            assert_eq!(CGLSetCurrentContext(cgl_ctx), 0);
        }

        let gl_bundle = unsafe {
            let bid = CFStringCreateWithCString(
                std::ptr::null(),
                c"com.apple.opengl".as_ptr(),
                0x08000100,
            );
            let b = CFBundleGetBundleWithIdentifier(bid);
            CFRelease(bid);
            b
        };
        let gl = unsafe {
            std::sync::Arc::new(glow::Context::from_loader_function(|sym| {
                let Ok(cs) = std::ffi::CString::new(sym) else {
                    return std::ptr::null();
                };
                let s = CFStringCreateWithCString(std::ptr::null(), cs.as_ptr(), 0x08000100);
                let ptr = CFBundleGetFunctionPointerForName(gl_bundle, s);
                CFRelease(s);
                let _ = CStr::from_ptr;
                ptr
            }))
        };

        let scale = 2.0_f32;
        let panel_w = (WIN_LOGICAL_W * scale).round() as u32;
        let panel_h = (WIN_LOGICAL_H * scale).round() as u32;

        let render_one = |dark: bool, bg_rgb: [f32; 4]| -> image::RgbaImage {
            unsafe {
                let fbo = gl.create_framebuffer().unwrap();
                let tex = gl.create_texture().unwrap();
                gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    glow::RGBA8 as i32,
                    panel_w as i32,
                    panel_h as i32,
                    0,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(None),
                );
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
                gl.framebuffer_texture_2d(
                    glow::FRAMEBUFFER,
                    glow::COLOR_ATTACHMENT0,
                    glow::TEXTURE_2D,
                    Some(tex),
                    0,
                );
                gl.viewport(0, 0, panel_w as i32, panel_h as i32);
                gl.clear_color(bg_rgb[0], bg_rgb[1], bg_rgb[2], bg_rgb[3]);
                gl.clear(glow::COLOR_BUFFER_BIT);

                let mut painter = egui_glow::Painter::new(gl.clone(), "", None, false).unwrap();
                let ctx = egui::Context::default();
                configure_egui_dark_fonts(&ctx);
                let t = Strings::for_lang(Language::Uk);
                let theme = ThemeColors::from_seed(dark, 0.56);
                let hotkeys = [
                    "Ctrl+Shift+1".to_string(),
                    "Ctrl+Shift+2".to_string(),
                    "Ctrl+Shift+3".to_string(),
                    "Ctrl+Shift+4".to_string(),
                ];
                let mut sel = Some(1usize);
                let raw = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        Pos2::ZERO,
                        Vec2::new(WIN_LOGICAL_W, WIN_LOGICAL_H),
                    )),
                    ..Default::default()
                };
                let upd_lbl = format_update_menu_label(t, None);
                let full_output = ctx.run(raw, |ctx| {
                    ctx.set_pixels_per_point(scale);
                    let _ = draw_tray_menu_ui(
                        ctx,
                        t,
                        &theme,
                        &hotkeys,
                        &upd_lbl,
                        false,
                        &mut sel,
                        false,
                    );
                });
                let clipped = ctx.tessellate(full_output.shapes, scale);
                painter.paint_and_update_textures(
                    [panel_w, panel_h],
                    scale,
                    &clipped,
                    &full_output.textures_delta,
                );
                gl.finish();

                let mut pixels = vec![0u8; (panel_w * panel_h * 4) as usize];
                gl.read_pixels(
                    0,
                    0,
                    panel_w as i32,
                    panel_h as i32,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelPackData::Slice(Some(&mut pixels)),
                );
                painter.destroy();
                gl.delete_texture(tex);
                gl.delete_framebuffer(fbo);

                let row_bytes = (panel_w * 4) as usize;
                let mut flipped = vec![0u8; pixels.len()];
                for y in 0..panel_h as usize {
                    let src = &pixels[(panel_h as usize - 1 - y) * row_bytes..][..row_bytes];
                    flipped[y * row_bytes..][..row_bytes].copy_from_slice(src);
                }
                image::RgbaImage::from_raw(panel_w, panel_h, flipped).unwrap()
            }
        };

        let dark_img = render_one(true, [0.16, 0.17, 0.19, 1.0]);
        let light_img = render_one(false, [0.78, 0.80, 0.83, 1.0]);
        unsafe {
            CGLSetCurrentContext(std::ptr::null_mut());
            CGLDestroyContext(cgl_ctx);
        }

        let gap = 24u32;
        let mut combined = image::RgbaImage::from_pixel(
            panel_w * 2 + gap,
            panel_h,
            image::Rgba([34, 36, 40, 255]),
        );
        image::imageops::overlay(&mut combined, &dark_img, 0, 0);
        image::imageops::overlay(&mut combined, &light_img, (panel_w + gap) as i64, 0);
        combined.save(&out_path).expect("Failed to save preview PNG");
        let _ = std::mem::size_of::<c_int>;
    }
}
