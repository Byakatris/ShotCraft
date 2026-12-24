use std::path::PathBuf;
use std::time::{Duration, Instant};

use egui::{CornerRadius, Pos2, Rect, Stroke, Vec2};
use raw_window_handle::HasWindowHandle;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoopProxy};
use winit::keyboard::{ModifiersState, PhysicalKey};
use winit::window::{WindowAttributes, WindowId};

use crate::app::AppEvent;
use crate::diagnostics;
use crate::export::ExportFormat;
use crate::icons;
use crate::material::{
    button_press_hold, lerp_color, m3_accent_slider, m3_jpeg_quality_slider, m3_theme_switch,
    morph_radius, spring_animate, spring_reset, spring_stretch_scale, with_alpha, ThemeColors,
};
use crate::platform::{
    is_launch_at_startup, is_wayland_session, pick_folder_dialog, set_launch_at_startup,
};
use crate::render::{configure_egui_dark_fonts, GlEguiWindow, WindowChrome};
use crate::settings::{
    default_desktop_dir, AppSettings, HotkeyCode, HotkeySlot, HotkeySpec, Language, RulerUnit,
    Strings, TextFont, ToolbarLayout, TranslateLang,
};
use crate::updater::UpdateState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsOutcome {
    KeepOpen,
    PrefsChanged,
    TrayMenuChanged,
    HotkeysChanged,
    Close,
}

impl SettingsOutcome {
    fn merge(self, next: Self) -> Self {
        use SettingsOutcome::*;
        match (self, next) {
            (Close, _) | (_, Close) => Close,
            (HotkeysChanged, _) | (_, HotkeysChanged) => HotkeysChanged,
            (TrayMenuChanged, _) | (_, TrayMenuChanged) => TrayMenuChanged,
            (PrefsChanged, _) | (_, PrefsChanged) => PrefsChanged,
            (KeepOpen, KeepOpen) => KeepOpen,
        }
    }
}

pub struct SettingsWindow {
    gl_win: GlEguiWindow,
    modifiers: ModifiersState,
    ui: SettingsUiState,
    slot_anim_x: f32,
    slot_anim_v: f32,
    slot_anim_t: Instant,
    slot_anim_settled: bool,
    measured_extra_h: f32,
    applied_win_h: f32,
    next_repaint_at: Option<Instant>,
    last_titlebar_theme: Option<((u8, u8, u8), bool)>,
}

struct SettingsUiState {
    event_proxy: Option<EventLoopProxy<AppEvent>>,
    recording: Option<HotkeySlot>,
    hotkey_warning: Option<(String, Instant)>,
    hk_failed: [bool; 4],
    launch_at_startup: bool,
    picking_folder: bool,
    lang_dropdown_open: bool,
    translate_dropdown_open: bool,
    font_dropdown_open: bool,
    angle_editing: bool,
    angle_just_opened: bool,
    angle_buf: String,
    angle_drag_accum: f32,
    cached_save_dir: Option<(PathBuf, String, String)>,
    pending_slider_save: bool,
    is_wayland: bool,
    update_state: UpdateState,
}

#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, Copy)]
struct SettingsLayoutMetrics {
    screen_rect: Rect,
    surface_rect: Rect,
    appearance_rect: Rect,
    behavior_rect: Rect,
    export_rect: Rect,
    subtab_rect: Option<Rect>,
    hotkeys_rect: Rect,
    footer_rect: Rect,
}

impl SettingsLayoutMetrics {
    const EMPTY: Self = Self {
        screen_rect: Rect::NOTHING,
        surface_rect: Rect::NOTHING,
        appearance_rect: Rect::NOTHING,
        behavior_rect: Rect::NOTHING,
        export_rect: Rect::NOTHING,
        subtab_rect: None,
        hotkeys_rect: Rect::NOTHING,
        footer_rect: Rect::NOTHING,
    };
}

const TOP_FRAME_PAD: f32 = if cfg!(target_os = "macos") {
    36.0
} else {
    0.0
};
const SURFACE_INNER_PAD: f32 = 10.0;
const GAP: f32 = 6.0;
const COL_W: f32 = 400.0;
const CONTROL_W: f32 = 186.0;
const LABEL_MAX_W: f32 = 178.0;
const CARD_PAD: f32 = 12.0;
const CARD_CHROME_V: f32 = CARD_PAD * 2.0;
const HEADING_H: f32 = 16.0;
const HEADING_GAP: f32 = 8.0;
const ROW_H: f32 = 30.0;
const PATH_H: f32 = 16.0;
const EXPORT_PATH_TOP_GAP: f32 = 10.0;
const EXPORT_PATH_BOT_GAP: f32 = 14.0;
const LEFT_BASE_ROW_GAP: f32 = 8.0;
const RIGHT_BASE_ROW_GAP: f32 = 7.0;
const SUBTAB_H: f32 = 42.0;
const FOOTER_PAD_V: f32 = 8.0;
const FOOTER_H: f32 = ROW_H + FOOTER_PAD_V * 2.0;
const WAYLAND_NOTE_GAP: f32 = 6.0;
const WAYLAND_NOTE_H: f32 = 14.0;
const WAYLAND_EXTRA_H: f32 = WAYLAND_NOTE_GAP + WAYLAND_NOTE_H;
const WIN_W: f32 = SURFACE_INNER_PAD * 2.0 + COL_W * 2.0 + GAP;

const EXPORT_CARD_H: f32 = CARD_CHROME_V
    + HEADING_H
    + HEADING_GAP
    + ROW_H
    + EXPORT_PATH_TOP_GAP
    + PATH_H
    + EXPORT_PATH_BOT_GAP
    + ROW_H;

const LEFT_BASE_H: f32 = (CARD_CHROME_V + HEADING_H + HEADING_GAP + 6.0 * ROW_H + 5.0 * LEFT_BASE_ROW_GAP)
    + GAP
    + EXPORT_CARD_H;

const BEHAVIOR_CARD_BASE_H: f32 =
    CARD_CHROME_V + HEADING_H + HEADING_GAP + 4.0 * ROW_H + 3.0 * RIGHT_BASE_ROW_GAP;

fn hotkeys_card_base_h(is_wayland: bool) -> f32 {
    CARD_CHROME_V
        + HEADING_H
        + HEADING_GAP
        + 4.0 * ROW_H
        + 3.0 * RIGHT_BASE_ROW_GAP
        + if is_wayland { WAYLAND_EXTRA_H } else { 0.0 }
}

fn right_base_h(is_wayland: bool) -> f32 {
    BEHAVIOR_CARD_BASE_H + GAP + hotkeys_card_base_h(is_wayland)
}

fn compute_body_h(slot_h: f32, is_wayland: bool) -> f32 {
    (LEFT_BASE_H + slot_h).max(right_base_h(is_wayland))
}

fn compute_surface_h(slot_h: f32, is_wayland: bool) -> f32 {
    SURFACE_INNER_PAD * 2.0 + compute_body_h(slot_h, is_wayland) + GAP + FOOTER_H
}

fn compute_window_h(slot_h: f32, is_wayland: bool, extra_h: f32) -> f32 {
    TOP_FRAME_PAD + compute_surface_h(slot_h, is_wayland) + extra_h
}

fn is_test_build_version(ver: &str) -> bool {
    ver.to_ascii_lowercase().contains("test")
}

fn format_settings_title(t: &Strings) -> String {
    let clean = t.settings_title.replace("ShotCraft", "");
    let clean = clean.trim();
    let ver = env!("CARGO_PKG_VERSION");
    if is_test_build_version(ver) {
        format!("ShotCraft v{ver} [TEST] — {clean}")
    } else {
        format!("ShotCraft v{ver} — {clean}")
    }
}

impl SettingsWindow {
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        event_loop: &ActiveEventLoop,
        lang: Language,
        initial_format: ExportFormat,
        dark_mode: bool,
        accent_color_pos: f32,
        event_proxy: EventLoopProxy<AppEvent>,
        update_state: UpdateState,
    ) -> Result<Self, String> {
        let t = Strings::for_lang(lang);
        let title = format_settings_title(t);
        let is_wayland = is_wayland_session();
        let is_jpeg = initial_format == ExportFormat::Jpeg;
        let initial_slot_h = if is_jpeg { SUBTAB_H } else { 0.0 };
        let initial_h = compute_window_h(initial_slot_h, is_wayland, 0.0);
        #[allow(unused_mut)]
        let mut win_attrs = WindowAttributes::default()
            .with_title(title)
            .with_resizable(false)
            .with_inner_size(LogicalSize::new(WIN_W, initial_h));
        if let Some(icon) = crate::tray::app_window_icon() {
            #[cfg(target_os = "windows")]
            {
                use winit::platform::windows::WindowAttributesExtWindows;
                win_attrs = win_attrs
                    .with_window_icon(Some(icon.clone()))
                    .with_taskbar_icon(Some(icon));
            }
            #[cfg(not(target_os = "windows"))]
            {
                win_attrs = win_attrs.with_window_icon(Some(icon));
            }
        }
        #[cfg(target_os = "macos")]
        {
            use winit::platform::macos::WindowAttributesExtMacOS;
            win_attrs = win_attrs
                .with_titlebar_transparent(true)
                .with_fullsize_content_view(true);
        }

        let gl_win = GlEguiWindow::open(
            event_loop,
            win_attrs,
            WindowChrome::Standard,
            false,
            configure_egui_dark_fonts,
        )?;
        let init_theme = ThemeColors::from_seed(dark_mode, accent_color_pos);
        let init_rgb = (init_theme.surface.r(), init_theme.surface.g(), init_theme.surface.b());
        if let Ok(handle) = gl_win.window.window_handle() {
            crate::platform::configure_settings_window(
                handle.as_raw(),
                init_rgb,
                init_theme.is_dark,
            );
        }
        let launch_at_startup = is_launch_at_startup();
        gl_win.window.focus_window();
        gl_win.window.request_redraw();

        Ok(Self {
            gl_win,
            modifiers: ModifiersState::empty(),
            ui: SettingsUiState {
                event_proxy: Some(event_proxy),
                recording: None,
                hotkey_warning: None,
                hk_failed: [false; 4],
                launch_at_startup,
                picking_folder: false,
                lang_dropdown_open: false,
                translate_dropdown_open: false,
                font_dropdown_open: false,
                angle_editing: false,
                angle_just_opened: false,
                angle_buf: String::new(),
                angle_drag_accum: 0.0,
                cached_save_dir: None,
                pending_slider_save: false,
                is_wayland,
                update_state,
            },
            slot_anim_x: initial_slot_h,
            slot_anim_v: 0.0,
            slot_anim_t: Instant::now(),
            slot_anim_settled: true,
            measured_extra_h: 0.0,
            applied_win_h: initial_h,
            next_repaint_at: None,
            last_titlebar_theme: Some((init_rgb, init_theme.is_dark)),
        })
    }

    pub fn is_recording_hotkey(&self) -> bool {
        self.ui.recording.is_some()
    }

    pub fn flush_pending_saves(&mut self, settings: &mut AppSettings) {
        if self.ui.pending_slider_save {
            settings.save();
            self.ui.pending_slider_save = false;
        }
    }

    pub fn set_hotkey_failures(&mut self, failed: [bool; 4]) {
        self.ui.hk_failed = failed;
        self.gl_win.window.request_redraw();
    }

    pub fn set_update_state(&mut self, state: UpdateState) {
        self.ui.update_state = state;
        self.gl_win.window.request_redraw();
    }

    pub fn window_id(&self) -> WindowId {
        self.gl_win.window_id()
    }

    pub fn focus(&self) {
        self.gl_win.window.set_minimized(false);
        self.gl_win.window.focus_window();
    }

    pub fn next_wakeup_at(&self) -> Option<Instant> {
        let warn_exp = self
            .ui
            .hotkey_warning
            .as_ref()
            .map(|(_, ts)| *ts + Duration::from_secs(4));
        match (warn_exp, self.next_repaint_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    pub fn on_wakeup_tick(&mut self) {
        self.next_repaint_at = None;
        self.gl_win.window.request_redraw();
    }

    pub fn on_folder_picked(&mut self, dir: Option<PathBuf>, settings: &mut AppSettings) -> bool {
        self.ui.picking_folder = false;
        let updated = if let Some(d) = dir {
            settings.save_dir = d;
            settings.save();
            true
        } else {
            false
        };
        self.gl_win.window.request_redraw();
        updated
    }

    pub fn handle_window_event(
        &mut self,
        event: &WindowEvent,
        settings: &mut AppSettings,
    ) -> SettingsOutcome {
        if let WindowEvent::CloseRequested = event {
            self.flush_pending_saves(settings);
            return SettingsOutcome::Close;
        }

        if let WindowEvent::ModifiersChanged(mods) = event {
            self.modifiers = mods.state();
        }

        if let WindowEvent::Focused(focused) = event {
            if !focused {
                self.modifiers = ModifiersState::empty();
                self.ui.recording = None;
                self.flush_pending_saves(settings);
            }
            self.gl_win.window.request_redraw();
        }

        #[cfg(not(target_os = "macos"))]
        if let WindowEvent::Resized(sz) = event {
            let sf = (self.gl_win.window.scale_factor() as f32).max(1.0);
            self.applied_win_h = sz.height as f32 / sf;
        }

        if let Some(slot) = self.ui.recording
            && let WindowEvent::KeyboardInput { event: key_ev, .. } = event
            && key_ev.state == ElementState::Pressed
        {
            if let PhysicalKey::Code(winit::keyboard::KeyCode::Escape) = key_ev.physical_key {
                self.ui.recording = None;
                self.gl_win.window.request_redraw();
                return SettingsOutcome::KeepOpen;
            }
            let t = Strings::for_lang(settings.language);
            if let PhysicalKey::Code(code) = key_ev.physical_key {
                if matches!(
                    code,
                    winit::keyboard::KeyCode::ControlLeft
                        | winit::keyboard::KeyCode::ControlRight
                        | winit::keyboard::KeyCode::AltLeft
                        | winit::keyboard::KeyCode::AltRight
                        | winit::keyboard::KeyCode::ShiftLeft
                        | winit::keyboard::KeyCode::ShiftRight
                        | winit::keyboard::KeyCode::SuperLeft
                        | winit::keyboard::KeyCode::SuperRight
                ) {
                    return SettingsOutcome::KeepOpen;
                }
                if let Some(hk_code) = HotkeyCode::from_winit(code) {
                    let spec = HotkeySpec {
                        ctrl: self.modifiers.control_key(),
                        alt: self.modifiers.alt_key(),
                        shift: self.modifiers.shift_key(),
                        super_key: self.modifiers.super_key(),
                        key: hk_code,
                    };
                    if !spec.is_valid_hotkey() {
                        self.ui.hotkey_warning =
                            Some((Strings::with_mod(t.hotkey_need_modifier), Instant::now()));
                        self.ui.recording = None;
                        self.gl_win.window.request_redraw();
                        return SettingsOutcome::KeepOpen;
                    }
                    if settings.hotkey_conflict(slot, spec).is_some() {
                        self.ui.hotkey_warning =
                            Some((t.hotkey_conflict.to_string(), Instant::now()));
                        self.ui.recording = None;
                        self.gl_win.window.request_redraw();
                        return SettingsOutcome::KeepOpen;
                    }
                    *settings.hotkey_mut(slot) = spec;
                    settings.save();
                    self.ui.hotkey_warning = None;
                    self.ui.recording = None;
                    self.gl_win.window.request_redraw();
                    return SettingsOutcome::HotkeysChanged;
                }
            }
            self.ui.hotkey_warning = Some((t.hotkey_unsupported_key.to_string(), Instant::now()));
            self.gl_win.window.request_redraw();
            return SettingsOutcome::KeepOpen;
        }

        if self.gl_win.on_window_event(event) {
            self.gl_win.window.request_redraw();
        }

        if matches!(event, WindowEvent::RedrawRequested) {
            return self.draw_frame(settings);
        }

        SettingsOutcome::KeepOpen
    }

    fn draw_frame(&mut self, settings: &mut AppSettings) -> SettingsOutcome {
        let frame_start = Instant::now();
        self.gl_win.make_current();
        if let Some((_, ts)) = &self.ui.hotkey_warning
            && ts.elapsed() >= Duration::from_secs(4)
        {
            self.ui.hotkey_warning = None;
        }

        // One shared critically-damped spring drives BOTH the window height and the
        // JPEG sub-panel reveal, so the window edge and the panel glide together.
        let is_jpeg = settings.export_format == ExportFormat::Jpeg;
        let target_slot = if is_jpeg { SUBTAB_H } else { 0.0 };
        if self.slot_anim_settled {
            if (target_slot - self.slot_anim_x).abs() >= 0.01 {
                self.slot_anim_settled = false;
                self.slot_anim_t = frame_start;
            }
        } else {
            let dt = frame_start.saturating_duration_since(self.slot_anim_t).as_secs_f32();
            self.slot_anim_t = frame_start;
            if dt >= 1e-6 {
                let (x, v, _) = crate::material::spring::spring_step(
                    self.slot_anim_x / SUBTAB_H,
                    self.slot_anim_v / SUBTAB_H,
                    target_slot / SUBTAB_H,
                    dt,
                    0.42,
                    1.0,
                );
                self.slot_anim_x = (x * SUBTAB_H).clamp(0.0, SUBTAB_H);
                self.slot_anim_v = v * SUBTAB_H;
                if (self.slot_anim_x - target_slot).abs() < 0.25 {
                    self.slot_anim_x = target_slot;
                    self.slot_anim_v = 0.0;
                    self.slot_anim_settled = true;
                }
            }
        }
        let mut slot_animating = !self.slot_anim_settled;
        // Whole logical pixels keep the window edge crisp on every frame.
        let slot_h = self.slot_anim_x.round();
        let desired_h = compute_window_h(slot_h, self.ui.is_wayland, self.measured_extra_h);

        if (desired_h - self.applied_win_h).abs() >= 0.5 {
            let resized_anchored = self
                .gl_win
                .window
                .window_handle()
                .ok()
                .is_some_and(|handle| {
                    crate::platform::resize_window_anchored_top(
                        handle.as_raw(),
                        WIN_W as f64,
                        desired_h as f64,
                    )
                });
            if !resized_anchored {
                let _ = self
                    .gl_win
                    .window
                    .request_inner_size(LogicalSize::new(WIN_W, desired_h));
            } else {
                self.applied_win_h = desired_h;
            }
            self.gl_win.sync_surface_size_current();
        }

        let raw_input = self.gl_win.take_egui_input();
        let egui_ctx = self.gl_win.egui_ctx.clone();
        let mut outcome = SettingsOutcome::KeepOpen;
        let mut lang_changed = false;
        let mut metrics = SettingsLayoutMetrics::EMPTY;
        let full_output = egui_ctx.run(raw_input, |ctx| {
            let (step_outcome, step_lang_changed, step_metrics) =
                self.ui.draw_ui(ctx, settings, slot_h);
            outcome = step_outcome;
            lang_changed = step_lang_changed;
            metrics = step_metrics;
        });

        let post_target = if settings.export_format == ExportFormat::Jpeg {
            SUBTAB_H
        } else {
            0.0
        };
        if self.slot_anim_settled && (post_target - self.slot_anim_x).abs() >= 0.01 {
            self.slot_anim_settled = false;
            self.slot_anim_t = frame_start;
            slot_animating = true;
        }

        let mut need_size_sync = false;
        if self.slot_anim_settled {
            let expected_surface_h = compute_surface_h(slot_h, self.ui.is_wayland);
            let drift = (metrics.surface_rect.height() - expected_surface_h).round();
            if drift.is_finite()
                && (0.0..=120.0).contains(&drift)
                && (drift - self.measured_extra_h).abs() >= 1.0
            {
                self.measured_extra_h = drift;
                need_size_sync = true;
            }
        }

        if lang_changed {
            let t = Strings::for_lang(settings.language);
            self.gl_win.window.set_title(&format_settings_title(t));
        }

        let cur_theme = ThemeColors::from_seed(
            settings.dark_mode,
            settings.accent_color_pos,
        );
        let surface_rgb = (cur_theme.surface.r(), cur_theme.surface.g(), cur_theme.surface.b());
        let titlebar_key = (surface_rgb, cur_theme.is_dark);
        if self.last_titlebar_theme != Some(titlebar_key) {
            if let Ok(handle) = self.gl_win.window.window_handle() {
                crate::platform::update_settings_window_theme(
                    handle.as_raw(),
                    surface_rgb,
                    cur_theme.is_dark,
                );
            }
            self.last_titlebar_theme = Some(titlebar_key);
        }

        let clear_col = cur_theme.surface;
        let repaint_delay = self.gl_win.paint_frame(
            [
                clear_col.r() as f32 / 255.0,
                clear_col.g() as f32 / 255.0,
                clear_col.b() as f32 / 255.0,
                1.0,
            ],
            full_output,
        );

        if slot_animating
            || outcome != SettingsOutcome::KeepOpen
            || need_size_sync
            || repaint_delay == Some(Duration::ZERO)
        {
            // Driven by native VSync (`SwapInterval::Wait(1)`) and analytical wall-clock spring
            // physics so animations run smoothly at full monitor refresh rate (60..520+ Hz).
            self.next_repaint_at = None;
            self.gl_win.window.request_redraw();
        } else {
            self.next_repaint_at = repaint_delay.map(|d| Instant::now() + d);
        }

        outcome
    }
}

impl SettingsUiState {
    fn draw_ui(
        &mut self,
        ctx: &egui::Context,
        settings: &mut AppSettings,
        slot_h: f32,
    ) -> (SettingsOutcome, bool, SettingsLayoutMetrics) {
        let reveal_t = (slot_h / SUBTAB_H).clamp(0.0, 1.0);
        let t = Strings::for_lang(settings.language);
        let theme = ThemeColors::from_seed(
            settings.dark_mode,
            settings.accent_color_pos,
        );
        theme.apply_to_egui(ctx);
        let mut outcome = SettingsOutcome::KeepOpen;
        let mut lang_changed = false;
        let mut dropdown_anchor = Rect::NOTHING;
        let mut translate_anchor = Rect::NOTHING;
        let mut font_anchor = Rect::NOTHING;
        let prev_recording = self.recording;

        if let Some((_, ts)) = &self.hotkey_warning {
            let rem = Duration::from_secs(4).saturating_sub(ts.elapsed());
            if !rem.is_zero() {
                ctx.request_repaint_after(rem);
            }
        }

        let mut surface_rect = Rect::NOTHING;
        let mut appearance_rect = Rect::NOTHING;
        let mut behavior_rect = Rect::NOTHING;
        let mut export_rect = Rect::NOTHING;
        let mut subtab_rect = None;
        let mut hotkeys_rect = Rect::NOTHING;
        let mut footer_rect = Rect::NOTHING;

        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(theme.surface)
                    .inner_margin(egui::Margin {
                        left: 0,
                        right: 0,
                        top: TOP_FRAME_PAD as i8,
                        bottom: 0,
                    }),
            )
            .show(ctx, |ui| {
                let surface_resp = egui::Frame::NONE
                    .fill(theme.surface)
                    .inner_margin(egui::Margin::same(SURFACE_INNER_PAD as i8))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        let body_h = compute_body_h(slot_h, self.is_wayland);
                        let left_row_gap =
                            LEFT_BASE_ROW_GAP + (body_h - (LEFT_BASE_H + slot_h)).max(0.0) / 5.0;
                        let right_row_gap =
                            RIGHT_BASE_ROW_GAP + (body_h - right_base_h(self.is_wayland)).max(0.0) / 6.0;

                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::ZERO;
                            ui.allocate_ui_with_layout(
                                Vec2::new(COL_W, body_h),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    let (app_out, app_rect) = self.draw_appearance_card(
                                        ui,
                                        settings,
                                        t,
                                        &theme,
                                        left_row_gap,
                                        &mut dropdown_anchor,
                                        &mut translate_anchor,
                                        &mut font_anchor,
                                    );
                                    outcome = outcome.merge(app_out);
                                    appearance_rect = app_rect;
                                    ui.add_space(GAP);
                                    let (exp_out, exp_rect, sub_rect) = self.draw_export_card(
                                        ui,
                                        settings,
                                        t,
                                        &theme,
                                        slot_h,
                                        reveal_t,
                                    );
                                    outcome = outcome.merge(exp_out);
                                    export_rect = exp_rect;
                                    subtab_rect = sub_rect;
                                },
                            );
                            ui.add_space(GAP);
                            ui.allocate_ui_with_layout(
                                Vec2::new(COL_W, body_h),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    let (beh_out, beh_rect) = self.draw_behavior_card(
                                        ui,
                                        settings,
                                        t,
                                        &theme,
                                        right_row_gap,
                                    );
                                    outcome = outcome.merge(beh_out);
                                    behavior_rect = beh_rect;
                                    ui.add_space(GAP);
                                    hotkeys_rect = ui
                                        .push_id("settings_hotkeys_card", |ui| {
                                            self.draw_hotkeys_card(
                                                ui,
                                                settings,
                                                t,
                                                &theme,
                                                right_row_gap,
                                            )
                                        })
                                        .inner;
                                },
                            );
                        });

                        ui.add_space(GAP);
                        footer_rect = self.draw_footer_bar(ui, t, &theme);
                    });
                surface_rect = surface_resp.response.rect;
            });

        if self.pending_slider_save && ctx.input(|i| !i.pointer.any_down()) {
            settings.save();
            self.pending_slider_save = false;
        }

        let lang_popup_rect = draw_dropdown_popup(
            ctx,
            "lang_dropdown_popup",
            "lang_drop_anim",
            self.lang_dropdown_open,
            dropdown_anchor,
            &theme,
            |ui| {
                for lang in Language::ALL {
                    let selected = settings.language == lang;
                    if dropdown_item(ui, lang.label(), 13.0, selected, &theme) {
                        if !selected {
                            settings.language = lang;
                            settings.save();
                            outcome = outcome.merge(SettingsOutcome::TrayMenuChanged);
                            lang_changed = true;
                        }
                        self.lang_dropdown_open = false;
                    }
                }
            },
        );

        let translate_popup_rect = draw_dropdown_popup(
            ctx,
            "translate_dropdown_popup",
            "translate_drop_anim",
            self.translate_dropdown_open,
            translate_anchor,
            &theme,
            |ui| {
                for tl in TranslateLang::ALL {
                    let selected = settings.translate_lang == tl;
                    if dropdown_item(ui, tl.label(), 13.0, selected, &theme) {
                        if !selected {
                            settings.translate_lang = tl;
                            settings.save();
                            outcome = outcome.merge(SettingsOutcome::PrefsChanged);
                        }
                        self.translate_dropdown_open = false;
                    }
                }
            },
        );

        let font_popup_rect = draw_dropdown_popup(
            ctx,
            "font_dropdown_popup",
            "font_drop_anim",
            self.font_dropdown_open,
            font_anchor,
            &theme,
            |ui| {
                for tf in TextFont::ALL {
                    let selected = settings.text_font == tf;
                    if dropdown_item(ui, tf.label(), 12.5, selected, &theme) {
                        if !selected {
                            settings.text_font = tf;
                            settings.save();
                            outcome = outcome.merge(SettingsOutcome::PrefsChanged);
                        }
                        self.font_dropdown_open = false;
                    }
                }
            },
        );

        if let Some(click_pos) = ctx.input(|i| {
            if i.pointer.primary_clicked() {
                i.pointer.interact_pos()
            } else {
                None
            }
        }) {
            if self.lang_dropdown_open
                && !lang_popup_rect.contains(click_pos)
                && !dropdown_anchor.contains(click_pos)
            {
                self.lang_dropdown_open = false;
            }
            if self.translate_dropdown_open
                && !translate_popup_rect.contains(click_pos)
                && !translate_anchor.contains(click_pos)
            {
                self.translate_dropdown_open = false;
            }
            if self.font_dropdown_open
                && !font_popup_rect.contains(click_pos)
                && !font_anchor.contains(click_pos)
            {
                self.font_dropdown_open = false;
            }
            if self.recording.is_some() && self.recording == prev_recording {
                self.recording = None;
            }
        }

        let metrics = SettingsLayoutMetrics {
            screen_rect: ctx.screen_rect(),
            surface_rect,
            appearance_rect,
            behavior_rect,
            export_rect,
            subtab_rect,
            hotkeys_rect,
            footer_rect,
        };
        (outcome, lang_changed, metrics)
    }

    fn apply_slider_save(
        &mut self,
        changed: bool,
        committed: bool,
        settings: &mut AppSettings,
        outcome: &mut SettingsOutcome,
    ) {
        if changed {
            self.pending_slider_save = true;
            *outcome = outcome.merge(SettingsOutcome::PrefsChanged);
        }
        if committed && self.pending_slider_save {
            settings.save();
            self.pending_slider_save = false;
            *outcome = outcome.merge(SettingsOutcome::PrefsChanged);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_appearance_card(
        &mut self,
        ui: &mut egui::Ui,
        settings: &mut AppSettings,
        t: &Strings,
        theme: &ThemeColors,
        row_gap: f32,
        dropdown_anchor: &mut Rect,
        translate_anchor: &mut Rect,
        font_anchor: &mut Rect,
    ) -> (SettingsOutcome, Rect) {
        let mut outcome = SettingsOutcome::KeepOpen;
        let icon_col = muted_text_color(theme.on_surface);
        let card_rect = m3_card(ui, theme, |ui| {
            section_heading(ui, t.settings_section_appearance, theme);
            ui.add_space(HEADING_GAP);

            settings_row(ui, icons::draw_settings_lang_icon, t.settings_lang, icon_col, theme, |ui| {
                let arrow = if self.lang_dropdown_open { "^" } else { "v" };
                let label = format!("{}  {}", settings.language.label(), arrow);
                let (rect, resp) =
                    draw_dropdown_trigger(ui, &label, 13.0, self.lang_dropdown_open, theme);
                *dropdown_anchor = rect;
                if resp.clicked() {
                    self.lang_dropdown_open = !self.lang_dropdown_open;
                    self.translate_dropdown_open = false;
                    self.font_dropdown_open = false;
                }
            });
            ui.add_space(row_gap);

            settings_row(
                ui,
                icons::draw_settings_translate_icon,
                t.settings_translate_lang,
                icon_col,
                theme,
                |ui| {
                    let arrow = if self.translate_dropdown_open { "^" } else { "v" };
                    let label = format!("{}  {}", settings.translate_lang.label(), arrow);
                    let (rect, resp) = draw_dropdown_trigger(
                        ui,
                        &label,
                        13.0,
                        self.translate_dropdown_open,
                        theme,
                    );
                    *translate_anchor = rect;
                    if resp.clicked() {
                        self.translate_dropdown_open = !self.translate_dropdown_open;
                        self.lang_dropdown_open = false;
                        self.font_dropdown_open = false;
                    }
                },
            );
            ui.add_space(row_gap);

            settings_row(ui, icons::draw_settings_bg_icon, t.settings_bg_color, icon_col, theme, |ui| {
                if m3_theme_switch(ui, &mut settings.dark_mode, theme) {
                    settings.save();
                    outcome = outcome.merge(SettingsOutcome::PrefsChanged);
                }
            });
            ui.add_space(row_gap);

            settings_row(
                ui,
                icons::draw_settings_accent_icon,
                t.settings_accent_color,
                theme.accent,
                theme,
                |ui| {
                    let (changed, committed) =
                        m3_accent_slider(ui, &mut settings.accent_color_pos, theme);
                    self.apply_slider_save(changed, committed, settings, &mut outcome);
                },
            );
            ui.add_space(row_gap);

            settings_row(ui, icons::draw_text_icon, t.settings_text_font, icon_col, theme, |ui| {
                let arrow = if self.font_dropdown_open { "^" } else { "v" };
                let label = format!("{}  {}", settings.text_font.label(), arrow);
                let (rect, resp) =
                    draw_dropdown_trigger(ui, &label, 12.5, self.font_dropdown_open, theme);
                *font_anchor = rect;
                if resp.clicked() {
                    self.font_dropdown_open = !self.font_dropdown_open;
                    self.lang_dropdown_open = false;
                    self.translate_dropdown_open = false;
                }
            });
            ui.add_space(row_gap);

            settings_row(
                ui,
                icons::draw_settings_layout_icon,
                t.settings_toolbar_layout,
                icon_col,
                theme,
                |ui| {
                    let options = [
                        (ToolbarLayout::Horizontal, t.layout_horizontal),
                        (ToolbarLayout::Vertical, t.layout_vertical),
                    ];
                    if let Some(next) = m3_segmented_control(
                        ui,
                        "settings_layout_slide",
                        settings.toolbar_layout,
                        &options,
                        &[egui::Id::new("seg_horiz"), egui::Id::new("seg_vert")],
                        12.0,
                        0.38,
                        0.78,
                        theme,
                    ) {
                        settings.toolbar_layout = next;
                        settings.save();
                        outcome = outcome.merge(SettingsOutcome::PrefsChanged);
                    }
                },
            );
        });
        (outcome, card_rect)
    }

    fn draw_behavior_card(
        &mut self,
        ui: &mut egui::Ui,
        settings: &mut AppSettings,
        t: &Strings,
        theme: &ThemeColors,
        row_gap: f32,
    ) -> (SettingsOutcome, Rect) {
        let mut outcome = SettingsOutcome::KeepOpen;
        let icon_col = muted_text_color(theme.on_surface);
        let card_rect = m3_card(ui, theme, |ui| {
            section_heading(ui, t.settings_section_behavior, theme);
            ui.add_space(HEADING_GAP);

            settings_row(ui, icons::draw_settings_angle_icon, t.settings_shift_angle, icon_col, theme, |ui| {
                let (changed, committed) = angle_step_widget(
                    ui,
                    &mut settings.snap_angle_deg,
                    &mut self.angle_editing,
                    &mut self.angle_just_opened,
                    &mut self.angle_buf,
                    &mut self.angle_drag_accum,
                    t.settings_angle_hint,
                    theme,
                );
                self.apply_slider_save(changed, committed, settings, &mut outcome);
            });
            ui.add_space(row_gap);

            settings_row(
                ui,
                icons::draw_settings_ruler_icon,
                t.settings_ruler_unit,
                icon_col,
                theme,
                |ui| {
                    let options = [
                        (RulerUnit::Px, "px"),
                        (RulerUnit::Mm, t.ruler_unit_mm),
                        (RulerUnit::Cm, t.ruler_unit_cm),
                        (RulerUnit::Inch, t.ruler_unit_in_btn),
                    ];
                    let hit_ids = [
                        egui::Id::new(("settings_ruler_unit", 0usize)),
                        egui::Id::new(("settings_ruler_unit", 1usize)),
                        egui::Id::new(("settings_ruler_unit", 2usize)),
                        egui::Id::new(("settings_ruler_unit", 3usize)),
                    ];
                    if let Some(next) = m3_segmented_control(
                        ui,
                        "settings_ruler_unit_slide",
                        settings.ruler_unit,
                        &options,
                        &hit_ids,
                        11.5,
                        0.34,
                        0.80,
                        theme,
                    ) {
                        settings.ruler_unit = next;
                        settings.save();
                        outcome = outcome.merge(SettingsOutcome::PrefsChanged);
                    }
                },
            );
            ui.add_space(row_gap);

            settings_row(
                ui,
                icons::draw_settings_decimals_icon,
                t.settings_ruler_decimals,
                icon_col,
                theme,
                |ui| {
                    let options = [(0u8, "0"), (1, "1"), (2, "2"), (3, "3"), (4, "4")];
                    let hit_ids = [
                        egui::Id::new(("settings_ruler_dec", 0usize)),
                        egui::Id::new(("settings_ruler_dec", 1usize)),
                        egui::Id::new(("settings_ruler_dec", 2usize)),
                        egui::Id::new(("settings_ruler_dec", 3usize)),
                        egui::Id::new(("settings_ruler_dec", 4usize)),
                    ];
                    if let Some(next) = m3_segmented_control(
                        ui,
                        "settings_ruler_dec_slide",
                        settings.ruler_decimals,
                        &options,
                        &hit_ids,
                        12.0,
                        0.34,
                        0.80,
                        theme,
                    ) {
                        settings.ruler_decimals = next;
                        settings.save();
                        outcome = outcome.merge(SettingsOutcome::PrefsChanged);
                    }
                },
            );
            ui.add_space(row_gap);

            settings_row(
                ui,
                icons::draw_settings_startup_icon,
                t.settings_launch_at_startup,
                icon_col,
                theme,
                |ui| {
                    let (slot_rect, _) =
                        ui.allocate_exact_size(Vec2::new(CONTROL_W, ROW_H), egui::Sense::hover());
                    let sw_rect = Rect::from_min_size(
                        Pos2::new(slot_rect.right() - 44.0, slot_rect.center().y - 12.0),
                        Vec2::new(44.0, 24.0),
                    );
                    let sw_resp =
                        ui.interact(sw_rect, egui::Id::new("settings_autostart_hit"), egui::Sense::click());
                    let on = self.launch_at_startup;
                    let pressed = button_press_hold(
                        ui.ctx(),
                        sw_resp.id,
                        sw_resp.is_pointer_button_down_on(),
                        sw_resp.clicked(),
                    );
                    let anim_t = spring_animate(
                        ui.ctx(),
                        egui::Id::new("settings_autostart_sw"),
                        if on { 1.0 } else { 0.0 },
                        0.32,
                        0.82,
                    )
                    .clamp(0.0, 1.0);
                    let track_bg = lerp_color(theme.surface_container_high, theme.accent, anim_t);
                    ui.painter().rect_filled(sw_rect, 12.0, track_bg);
                    let knob_x = sw_rect.left() + 12.0 + anim_t * (sw_rect.width() - 24.0);
                    let knob_col = lerp_color(theme.on_surface, theme.on_accent, anim_t);
                    let knob_r_target = if pressed {
                        9.2
                    } else if sw_resp.hovered() {
                        8.5
                    } else {
                        7.5
                    };
                    let knob_r = spring_animate(
                        ui.ctx(),
                        egui::Id::new("settings_autostart_knob_r"),
                        knob_r_target,
                        0.28,
                        0.78,
                    )
                    .clamp(6.0, 10.5);
                    ui.painter().circle_filled(
                        Pos2::new(knob_x, sw_rect.center().y),
                        knob_r,
                        knob_col,
                    );
                    if sw_resp.clicked() {
                        let next = !on;
                        match set_launch_at_startup(next) {
                            Ok(()) => self.launch_at_startup = next,
                            Err(e) => diagnostics::log_error("autostart", &e),
                        }
                    }
                },
            );
        });
        (outcome, card_rect)
    }

    fn draw_export_card(
        &mut self,
        ui: &mut egui::Ui,
        settings: &mut AppSettings,
        t: &Strings,
        theme: &ThemeColors,
        slot_h: f32,
        reveal_t: f32,
    ) -> (SettingsOutcome, Rect, Option<Rect>) {
        let mut outcome = SettingsOutcome::KeepOpen;
        let icon_col = muted_text_color(theme.on_surface);
        let sub_bg_idx = ui.painter().add(egui::Shape::Noop);
        let sub_grad_idx = ui.painter().add(egui::Shape::Noop);
        let export_rect = m3_card(ui, theme, |ui| {
            section_heading(ui, t.settings_section_export, theme);
            ui.add_space(HEADING_GAP);

            settings_row(ui, icons::draw_tray_folder_icon, t.settings_folder, icon_col, theme, |ui| {
                let half_btn = (CONTROL_W - 8.0) * 0.5;
                if m3_sized_pill_btn(ui, half_btn, t.settings_desktop, false, true, theme) {
                    let desktop = default_desktop_dir();
                    if settings.save_dir != desktop {
                        settings.save_dir = desktop;
                        settings.save();
                        outcome = outcome.merge(SettingsOutcome::PrefsChanged);
                    }
                }
                ui.add_space(8.0);
                let can_pick = !self.picking_folder;
                if m3_sized_pill_btn(ui, half_btn, t.settings_choose, false, can_pick, theme) {
                    self.picking_folder = true;
                    if let Some(proxy) = self.event_proxy.clone() {
                        std::thread::spawn(move || {
                            let dir = std::panic::catch_unwind(pick_folder_dialog).ok().flatten();
                            let _ = proxy.send_event(AppEvent::FolderPicked(dir));
                        });
                    }
                }
            });
            ui.add_space(EXPORT_PATH_TOP_GAP);

            let need_refresh = self
                .cached_save_dir
                .as_ref()
                .is_none_or(|(p, _, _)| p != &settings.save_dir);
            if need_refresh {
                let full = settings.save_dir.display().to_string();
                let trunc = truncate_path_middle(&full, 44);
                self.cached_save_dir = Some((settings.save_dir.clone(), full, trunc));
            }
            let (_, path_str, display_path) = self.cached_save_dir.as_ref().unwrap();
            ui.allocate_ui_with_layout(
                Vec2::new(ui.available_width(), PATH_H),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(display_path.as_str())
                                .size(11.5)
                                .color(theme.accent),
                        )
                        .truncate(),
                    )
                    .on_hover_text(path_str.as_str());
                },
            );

            ui.add_space(EXPORT_PATH_BOT_GAP);
            settings_row(
                ui,
                icons::draw_settings_format_icon,
                t.settings_export_format,
                icon_col,
                theme,
                |ui| {
                    let options = [
                        (ExportFormat::Png, ExportFormat::Png.label()),
                        (ExportFormat::Jpeg, ExportFormat::Jpeg.label()),
                        (ExportFormat::Webp, ExportFormat::Webp.label()),
                    ];
                    let hit_ids = [
                        egui::Id::new(("settings_fmt", 0usize)),
                        egui::Id::new(("settings_fmt", 1usize)),
                        egui::Id::new(("settings_fmt", 2usize)),
                    ];
                    if let Some(next) = m3_segmented_control(
                        ui,
                        "settings_export_fmt_slide",
                        settings.export_format,
                        &options,
                        &hit_ids,
                        11.5,
                        0.34,
                        0.80,
                        theme,
                    ) {
                        settings.export_format = next;
                        settings.save();
                        outcome = outcome.merge(SettingsOutcome::PrefsChanged);
                    }
                },
            );
        });

        let mut subtab_rect = None;
        if slot_h >= 1.0 {
            const OVERLAP: f32 = 14.0;
            let (clip_rect, _) =
                ui.allocate_exact_size(Vec2::new(COL_W, slot_h), egui::Sense::hover());
            subtab_rect = Some(clip_rect);
            let drawer_w = COL_W;
            let drawer_rect = Rect::from_min_max(
                Pos2::new(export_rect.left(), export_rect.bottom() - OVERLAP),
                Pos2::new(export_rect.right(), export_rect.bottom() + slot_h),
            );
            let vis_alpha = reveal_t.powf(0.75).clamp(0.0, 1.0);
            let sub_base = lerp_color(theme.surface, theme.surface_container, 0.5);
            let sub_bg = with_alpha(sub_base, (255.0 * vis_alpha).round() as u8);
            let corner_r = CornerRadius {
                nw: 0,
                ne: 0,
                sw: 12,
                se: 12,
            };
            ui.painter()
                .set(sub_bg_idx, egui::Shape::rect_filled(drawer_rect, corner_r, sub_bg));

            let gy_top = drawer_rect.top();
            let gy_seam = export_rect.bottom();
            let gy_bot = (drawer_rect.bottom() - 12.0).max(gy_seam);
            let gy_mid = (gy_seam + (gy_bot - gy_seam) * 0.42).min(gy_bot);
            if gy_bot > gy_top + 0.5 {
                let mut mesh = egui::Mesh::default();
                let max_a = if theme.is_dark { 58.0 } else { 22.0 };
                let top_col = egui::Color32::from_black_alpha((max_a * vis_alpha).round() as u8);
                let mid_col =
                    egui::Color32::from_black_alpha((max_a * 0.30 * vis_alpha).round() as u8);
                let bot_col = egui::Color32::TRANSPARENT;
                let gx0 = drawer_rect.left();
                let gx1 = drawer_rect.right().max(gx0);
                for (y, col) in [
                    (gy_top, top_col),
                    (gy_seam, top_col),
                    (gy_mid, mid_col),
                    (gy_bot, bot_col),
                ] {
                    mesh.colored_vertex(Pos2::new(gx0, y), col);
                    mesh.colored_vertex(Pos2::new(gx1, y), col);
                }
                for band in 0..3u32 {
                    let b = band * 2;
                    mesh.add_triangle(b, b + 1, b + 3);
                    mesh.add_triangle(b, b + 3, b + 2);
                }
                ui.painter().set(sub_grad_idx, egui::Shape::mesh(mesh));
            }

            let slide_offset = -(SUBTAB_H - slot_h);
            let content_rect = Rect::from_min_size(
                Pos2::new(clip_rect.left() + 12.0, clip_rect.top() + slide_offset + 6.0),
                Vec2::new(drawer_w - 24.0, ROW_H),
            );
            let shown_clip = Rect::from_min_max(
                clip_rect.min,
                Pos2::new(clip_rect.right(), export_rect.bottom() + slot_h),
            );
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(content_rect)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            child.set_clip_rect(shown_clip.intersect(ui.clip_rect()));
            let label_alpha = (reveal_t.clamp(0.0, 1.0) * 255.0).round() as u8;
            let label_col = with_alpha(theme.on_surface, label_alpha);
            child.allocate_ui_with_layout(
                Vec2::new((drawer_w - 24.0 - CONTROL_W - 8.0).max(80.0), ROW_H),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(t.settings_jpeg_quality)
                                .size(13.0)
                                .color(label_col),
                        )
                        .truncate(),
                    );
                },
            );
            child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (changed, committed) =
                    m3_jpeg_quality_slider(ui, &mut settings.jpeg_quality, theme);
                self.apply_slider_save(changed, committed, settings, &mut outcome);
            });
        }
        (outcome, export_rect, subtab_rect)
    }

    fn draw_hotkeys_card(
        &mut self,
        ui: &mut egui::Ui,
        settings: &AppSettings,
        t: &Strings,
        theme: &ThemeColors,
        row_gap: f32,
    ) -> Rect {
        m3_card(ui, theme, |ui| {
            ui.allocate_ui_with_layout(
                Vec2::new(ui.available_width(), HEADING_H),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    section_heading(ui, t.settings_hotkeys, theme);
                    if let Some((warn, _)) = &self.hotkey_warning {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(warn)
                                        .size(11.0)
                                        .color(theme.error),
                                )
                                .truncate(),
                            );
                        });
                    }
                },
            );
            ui.add_space(HEADING_GAP);

            type HotkeyRowEntry<'a> = (
                HotkeySlot,
                &'a str,
                HotkeySpec,
                fn(&egui::Painter, Rect, egui::Color32),
            );
            let slots: [HotkeyRowEntry<'_>; 4] = [
                (
                    HotkeySlot::Fullscreen,
                    t.hk_full,
                    settings.hk_fullscreen,
                    icons::draw_tray_fullscreen_icon,
                ),
                (
                    HotkeySlot::Area,
                    t.hk_area,
                    settings.hk_area,
                    icons::draw_tray_area_icon,
                ),
                (
                    HotkeySlot::Window,
                    t.hk_window,
                    settings.hk_window,
                    icons::draw_tray_window_icon,
                ),
                (
                    HotkeySlot::LiveDraw,
                    t.hk_live_draw,
                    settings.hk_live_draw,
                    icons::draw_tray_live_draw_icon,
                ),
            ];
            for (idx, (slot, label, spec, icon_fn)) in slots.into_iter().enumerate() {
                if idx > 0 {
                    ui.add_space(row_gap);
                }
                hotkey_row(
                    ui,
                    icon_fn,
                    label,
                    spec,
                    self.recording == Some(slot),
                    self.hk_failed[idx],
                    t.hotkey_register_failed,
                    t.hk_press,
                    theme,
                    || {
                        self.hotkey_warning = None;
                        self.recording = Some(slot);
                    },
                );
            }

            if self.is_wayland {
                let muted = muted_text_color(theme.on_surface);
                ui.add_space(WAYLAND_NOTE_GAP);
                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), WAYLAND_NOTE_H),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(t.wayland_hotkeys_note)
                                    .size(10.5)
                                    .color(muted),
                            )
                            .truncate(),
                        );
                    },
                );
            }
        })
    }

    fn draw_footer_bar(&mut self, ui: &mut egui::Ui, t: &Strings, theme: &ThemeColors) -> Rect {
        let muted = muted_text_color(theme.on_surface);
        let resp = egui::Frame::NONE
            .fill(theme.surface_container)
            .corner_radius(CornerRadius::same(12))
            .inner_margin(egui::Margin::symmetric(12, FOOTER_PAD_V as i8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(concat!("ShotCraft v", env!("CARGO_PKG_VERSION")))
                            .size(12.0)
                            .color(muted),
                    );
                    if is_test_build_version(env!("CARGO_PKG_VERSION")) {
                        ui.add_space(6.0);
                        egui::Frame::NONE
                            .fill(with_alpha(theme.accent, 34))
                            .corner_radius(CornerRadius::same(4))
                            .inner_margin(egui::Margin::symmetric(6, 1))
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new("TEST")
                                        .size(10.5)
                                        .strong()
                                        .color(theme.accent),
                                );
                            });
                    }
                    ui.add_space(10.0);
                    if m3_sized_pill_btn(ui, 64.0, t.settings_open_log, false, true, theme) {
                        diagnostics::open_log_dir();
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let busy = matches!(
                            self.update_state,
                            UpdateState::Checking | UpdateState::Downloading { .. }
                        );
                        match &self.update_state {
                            UpdateState::Available(info) => {
                                if m3_sized_pill_btn(ui, 124.0, t.update_install, true, true, theme) {
                                    self.update_state = UpdateState::Downloading {
                                        version: info.version.clone(),
                                        progress: 0.0,
                                    };
                                    if let Some(proxy) = &self.event_proxy {
                                        let _ = proxy.send_event(AppEvent::TriggerUpdateInstall);
                                    }
                                }
                                ui.add_space(6.0);
                                if m3_icon_pill_btn(
                                    ui,
                                    30.0,
                                    icons::draw_tray_update_icon,
                                    t.update_check,
                                    theme,
                                ) {
                                    self.update_state = UpdateState::Checking;
                                    if let Some(proxy) = &self.event_proxy {
                                        let _ = proxy.send_event(AppEvent::TriggerUpdateCheck);
                                    }
                                }
                            }
                            _ => {
                                let btn_text = if matches!(
                                    self.update_state,
                                    UpdateState::Downloading { .. }
                                ) {
                                    t.update_downloading
                                } else if matches!(self.update_state, UpdateState::Checking) {
                                    t.update_checking
                                } else {
                                    t.update_check
                                };
                                if m3_sized_pill_btn(ui, 124.0, btn_text, false, !busy, theme)
                                    && !busy
                                {
                                    self.update_state = UpdateState::Checking;
                                    if let Some(proxy) = &self.event_proxy {
                                        let _ = proxy.send_event(AppEvent::TriggerUpdateCheck);
                                    }
                                }
                            }
                        }

                        if !matches!(self.update_state, UpdateState::Idle) {
                            let presentation = format_update_status(
                                &self.update_state,
                                t,
                                theme,
                                env!("CARGO_PKG_VERSION"),
                            );
                            ui.add_space(10.0);
                            if let UpdateState::Downloading { progress, .. } = &self.update_state {
                                let (bar_rect, _) = ui
                                    .allocate_exact_size(Vec2::new(100.0, 5.0), egui::Sense::hover());
                                ui.painter()
                                    .rect_filled(bar_rect, 2.5, theme.surface_container_high);
                                let fill_w = (bar_rect.width() * progress.clamp(0.0, 1.0)).max(5.0);
                                let fill_rect = Rect::from_min_size(
                                    bar_rect.min,
                                    Vec2::new(fill_w, bar_rect.height()),
                                );
                                ui.painter().rect_filled(fill_rect, 2.5, theme.accent);
                                ui.add_space(8.0);
                            }

                            let status_resp = ui.add(
                                egui::Label::new(
                                    egui::RichText::new(presentation.text)
                                        .size(11.5)
                                        .color(presentation.color),
                                )
                                .sense(if presentation.release_url.is_some() {
                                    egui::Sense::click()
                                } else {
                                    egui::Sense::hover()
                                }),
                            );
                            if let Some(url) = presentation.release_url {
                                let resp = status_resp
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .on_hover_text(&url);
                                if resp.clicked() {
                                    crate::updater::open_url_in_browser(&url);
                                }
                            } else if let Some(tip) = presentation.tooltip {
                                status_resp.on_hover_text(tip);
                            }
                        }
                    });
                });
            });
        resp.response.rect
    }
}
#[allow(clippy::too_many_arguments)]
fn draw_dropdown_popup(
    ctx: &egui::Context,
    area_id: &'static str,
    anim_id: &'static str,
    open: bool,
    anchor: Rect,
    theme: &ThemeColors,
    add_items: impl FnOnce(&mut egui::Ui),
) -> Rect {
    let id = egui::Id::new(anim_id);
    if !open || anchor == Rect::NOTHING {
        spring_reset(ctx, id, 0.0);
        return Rect::NOTHING;
    }
    let pop_t = spring_animate(ctx, id, 1.0, 0.36, 0.78).clamp(0.0, 1.08);
    let max_y = (ctx.screen_rect().bottom() - 256.0).max(16.0);
    let base_y = (anchor.bottom() + 6.0).min(max_y);
    let drop_pos = Pos2::new(anchor.left(), base_y - (1.0 - pop_t) * 8.0);
    let area_resp = egui::Area::new(egui::Id::new(area_id))
        .fixed_pos(drop_pos)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            dropdown_popup_frame(ui, anchor.width() - 12.0, theme, add_items);
        });
    area_resp.response.rect
}

fn section_heading(ui: &mut egui::Ui, title: &str, theme: &ThemeColors) {
    let col = muted_text_color(theme.on_surface);
    ui.allocate_ui_with_layout(
        Vec2::new(ui.available_width().min(200.0), 16.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.label(
                egui::RichText::new(title.to_uppercase())
                    .size(10.5)
                    .strong()
                    .color(col),
            );
        },
    );
}

fn settings_row(
    ui: &mut egui::Ui,
    icon_fn: fn(&egui::Painter, Rect, egui::Color32),
    label: &str,
    icon_color: egui::Color32,
    theme: &ThemeColors,
    add_control: impl FnOnce(&mut egui::Ui),
) {
    ui.horizontal(|ui| {
        settings_row_label(ui, icon_fn, label, LABEL_MAX_W, icon_color, theme.on_surface);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add_control);
    });
}

#[allow(clippy::too_many_arguments)]
fn m3_segmented_control<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    slide_id: &'static str,
    current: T,
    options: &[(T, &str)],
    hit_ids: &[egui::Id],
    font_size: f32,
    response: f32,
    damping: f32,
    theme: &ThemeColors,
) -> Option<T> {
    let count = options.len().max(1);
    let (seg_rect, _) = ui.allocate_exact_size(Vec2::new(CONTROL_W, ROW_H), egui::Sense::hover());
    ui.painter()
        .rect_filled(seg_rect, 15.0, theme.surface_container_high);

    let active_idx = options
        .iter()
        .position(|(val, _)| *val == current)
        .unwrap_or(0);
    let slide_t = spring_animate(
        ui.ctx(),
        egui::Id::new(slide_id),
        active_idx as f32,
        response,
        damping,
    )
    .clamp(-0.04, (count - 1) as f32 + 0.04);

    let seg_w = seg_rect.width() / count as f32;
    let mut resps = Vec::with_capacity(count);
    for (i, &id) in hit_ids.iter().enumerate().take(count) {
        let btn_rect = Rect::from_min_size(
            Pos2::new(seg_rect.left() + seg_w * i as f32, seg_rect.top()),
            Vec2::new(seg_w, seg_rect.height()),
        );
        resps.push((btn_rect, ui.interact(btn_rect, id, egui::Sense::click())));
    }

    let pill_rect = Rect::from_min_size(
        Pos2::new(seg_rect.left() + 2.0 + slide_t * seg_w, seg_rect.top() + 2.0),
        Vec2::new(seg_w - 4.0, seg_rect.height() - 4.0),
    );
    let mut chosen = None;
    for (i, ((val, _), (_, resp))) in options.iter().zip(resps.iter()).enumerate() {
        if resp.clicked() && i != active_idx {
            chosen = Some(*val);
        }
    }
    let (_, active_resp) = &resps[active_idx];
    let raw_any_pressed = resps.iter().any(|(_, r)| r.is_pointer_button_down_on());
    let any_pressed = button_press_hold(
        ui.ctx(),
        ui.make_persistent_id(slide_id),
        raw_any_pressed,
        chosen.is_some() || resps.iter().any(|(_, r)| r.clicked()),
    );
    let pill_scale = spring_stretch_scale(
        ui.ctx(),
        egui::Id::new((slide_id, "pill_spring")),
        active_resp.hovered(),
        any_pressed,
    );
    let pill_draw = Rect::from_center_size(
        pill_rect.center(),
        Vec2::new(pill_rect.width() * pill_scale.x, pill_rect.height() * pill_scale.y),
    );
    let pill_r = morph_radius(
        ui.ctx(),
        egui::Id::new((slide_id, "pill_r")),
        pill_draw.height(),
        true,
    );
    ui.painter().rect_filled(pill_draw, pill_r, theme.accent);

    for (i, ((_, label), (btn_rect, _))) in options.iter().zip(resps.iter()).enumerate() {
        let selected = i == active_idx;
        ui.painter()
            .with_clip_rect(btn_rect.shrink2(Vec2::new(2.0, 0.0)))
            .text(
                btn_rect.center(),
                egui::Align2::CENTER_CENTER,
                *label,
                egui::FontId::proportional(font_size),
                if selected {
                    theme.on_accent
                } else {
                    theme.on_surface
                },
            );
    }
    chosen
}

#[allow(clippy::too_many_arguments)]
fn draw_morph_pill(
    ui: &egui::Ui,
    rect: Rect,
    resp: &egui::Response,
    morphed: bool,
    hovered: bool,
    pressed: bool,
    fill: egui::Color32,
    stroke: Option<Stroke>,
) -> Rect {
    let scale = spring_stretch_scale(ui.ctx(), resp.id, hovered, pressed);
    let draw_rect = Rect::from_center_size(
        rect.center(),
        Vec2::new(rect.width() * scale.x, rect.height() * scale.y),
    );
    let r = morph_radius(ui.ctx(), resp.id, draw_rect.height(), morphed || pressed);
    ui.painter().rect_filled(draw_rect, r, fill);
    if let Some(s) = stroke {
        ui.painter()
            .rect_stroke(draw_rect, r, s, egui::StrokeKind::Inside);
    }
    draw_rect
}

fn settings_row_label(
    ui: &mut egui::Ui,
    icon_fn: fn(&egui::Painter, Rect, egui::Color32),
    text: &str,
    max_width: f32,
    icon_color: egui::Color32,
    text_color: egui::Color32,
) {
    let (slot, _) = ui.allocate_exact_size(Vec2::new(16.0, ROW_H), egui::Sense::hover());
    let icon_rect = Rect::from_center_size(slot.center(), Vec2::splat(16.0));
    icon_fn(ui.painter(), icon_rect, icon_color);
    ui.add_space(7.0);
    ui.allocate_ui_with_layout(
        Vec2::new((max_width - 23.0).max(60.0), ROW_H),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            let resp = ui.add(
                egui::Label::new(egui::RichText::new(text).size(13.0).color(text_color))
                    .truncate(),
            );
            if text.chars().count() > 22 {
                resp.on_hover_text(text);
            }
        },
    );
}

struct UpdateStatusPresentation {
    text: String,
    color: egui::Color32,
    release_url: Option<String>,
    tooltip: Option<String>,
}

fn muted_text_color(on_surface: egui::Color32) -> egui::Color32 {
    with_alpha(on_surface, 175)
}

fn format_update_status(
    state: &UpdateState,
    t: &Strings,
    theme: &ThemeColors,
    current_ver: &str,
) -> UpdateStatusPresentation {
    let muted = muted_text_color(theme.on_surface);
    match state {
        UpdateState::Idle => UpdateStatusPresentation {
            text: format!("v{current_ver}"),
            color: muted,
            release_url: None,
            tooltip: None,
        },
        UpdateState::Checking => UpdateStatusPresentation {
            text: t.update_checking.to_string(),
            color: muted,
            release_url: None,
            tooltip: None,
        },
        UpdateState::UpToDate => UpdateStatusPresentation {
            text: format!("{} (v{current_ver})", t.update_up_to_date),
            color: theme.accent,
            release_url: None,
            tooltip: None,
        },
        UpdateState::Available(info) => UpdateStatusPresentation {
            text: format!("{}: v{}  (v{current_ver})", t.update_available, info.version),
            color: theme.accent,
            release_url: Some(info.html_url.clone()),
            tooltip: None,
        },
        UpdateState::Downloading { version, progress } => {
            let pct = (progress.clamp(0.0, 1.0) * 100.0).round() as u32;
            UpdateStatusPresentation {
                text: format!("{} v{version} ({pct}%)", t.update_downloading_pct),
                color: theme.accent,
                release_url: None,
                tooltip: None,
            }
        }
        UpdateState::Installed(ver) => UpdateStatusPresentation {
            text: format!("{} (v{ver})", t.update_installed),
            color: theme.accent,
            release_url: None,
            tooltip: None,
        },
        UpdateState::OpenedManual(ver) => UpdateStatusPresentation {
            text: format!("{} (v{ver})", t.update_opened),
            color: theme.accent,
            release_url: None,
            tooltip: None,
        },
        UpdateState::Failed(err) => UpdateStatusPresentation {
            text: t.update_failed.to_string(),
            color: theme.error,
            release_url: None,
            tooltip: Some(err.clone()),
        },
    }
}

pub fn truncate_path_middle(path: &str, max_chars: usize) -> String {
    let total = path.chars().count();
    if total <= max_chars || max_chars < 6 {
        return path.to_string();
    }
    let head_len = (max_chars - 1) / 3;
    let tail_len = max_chars - 1 - head_len;
    let head: String = path.chars().take(head_len).collect();
    let tail: String = path
        .chars()
        .rev()
        .take(tail_len)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("{head}…{tail}")
}

fn draw_dropdown_trigger(
    ui: &mut egui::Ui,
    label: &str,
    font_size: f32,
    open: bool,
    theme: &ThemeColors,
) -> (Rect, egui::Response) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(186.0, 30.0), egui::Sense::click());
    let pressed = button_press_hold(
        ui.ctx(),
        resp.id,
        resp.is_pointer_button_down_on(),
        resp.clicked(),
    );
    let lit = open || pressed;
    let draw_rect = draw_morph_pill(
        ui,
        rect,
        &resp,
        open,
        resp.hovered(),
        pressed,
        if lit {
            theme.accent
        } else if resp.hovered() {
            theme.hover_container()
        } else {
            theme.surface_container_high
        },
        None,
    );
    let clipped = ui.painter().with_clip_rect(draw_rect.shrink2(Vec2::new(8.0, 0.0)));
    clipped.text(
        draw_rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(font_size),
        if lit {
            theme.on_accent
        } else {
            theme.on_surface
        },
    );
    (rect, resp)
}

fn dropdown_popup_frame(
    ui: &mut egui::Ui,
    width: f32,
    theme: &ThemeColors,
    add_items: impl FnOnce(&mut egui::Ui),
) {
    egui::Frame::NONE
        .fill(theme.surface_container)
        .corner_radius(CornerRadius::same(12))
        .shadow(egui::Shadow {
            offset: [0, 6],
            blur: 16,
            spread: 0,
            color: egui::Color32::from_black_alpha(if theme.is_dark { 105 } else { 40 }),
        })
        .inner_margin(egui::Margin::same(6))
        .show(ui, |ui| {
            ui.set_width(width);
            egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                add_items(ui);
            });
        });
}

fn dropdown_item(
    ui: &mut egui::Ui,
    label: &str,
    font_size: f32,
    selected: bool,
    theme: &ThemeColors,
) -> bool {
    let (r, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), egui::Sense::click());
    let hovered = resp.hovered();
    let clicked = resp.clicked();
    let pressed = button_press_hold(ui.ctx(), resp.id, resp.is_pointer_button_down_on(), clicked);
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let scale = spring_stretch_scale(ui.ctx(), resp.id, hovered, pressed);
    let grow_x = (r.width() * (scale.x - 1.0)).clamp(-4.0, 4.0);
    let draw_r = Rect::from_center_size(r.center(), Vec2::new(r.width() + grow_x, r.height() * scale.y));
    let radius = morph_radius(ui.ctx(), resp.id, draw_r.height(), selected || pressed);
    let lit = selected || pressed;
    let bg = if lit {
        theme.accent
    } else if hovered {
        theme.surface_container_high
    } else {
        egui::Color32::TRANSPARENT
    };
    ui.painter().rect_filled(draw_r, radius, bg);
    let clipped = ui.painter().with_clip_rect(draw_r.shrink2(Vec2::new(8.0, 0.0)));
    clipped.text(
        Pos2::new(draw_r.left() + 10.0, draw_r.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(font_size),
        if lit {
            theme.on_accent
        } else {
            theme.on_surface
        },
    );
    clicked
}

fn step_angle_preset(cur: u16, steps: isize) -> u16 {
    const PRESETS: [u16; 9] = [1, 2, 5, 10, 15, 30, 45, 60, 90];
    let cur_idx = PRESETS
        .iter()
        .enumerate()
        .min_by_key(|(_, p)| p.abs_diff(cur))
        .map_or(8, |(i, _)| i as isize);
    let next_idx = (cur_idx + steps).clamp(0, (PRESETS.len() - 1) as isize) as usize;
    PRESETS[next_idx]
}

#[allow(clippy::too_many_arguments)]
fn angle_step_widget(
    ui: &mut egui::Ui,
    deg: &mut u16,
    editing: &mut bool,
    just_opened: &mut bool,
    buf: &mut String,
    drag_accum: &mut f32,
    hint: &str,
    theme: &ThemeColors,
) -> (bool, bool) {
    let mut changed = false;

    if *editing {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(186.0, 30.0), egui::Sense::hover());
        let edit_r = (30.0_f32 * 0.28).clamp(6.0, 10.0);
        ui.painter().rect_filled(rect, edit_r, theme.surface_container_high);
        ui.painter().rect_stroke(
            rect,
            edit_r,
            Stroke::new(1.4_f32, theme.accent),
            egui::StrokeKind::Inside,
        );
        let resp = ui.put(
            rect.shrink2(Vec2::new(10.0, 4.0)),
            egui::TextEdit::singleline(buf)
                .horizontal_align(egui::Align::Center)
                .text_color(theme.accent)
                .frame(false),
        );
        if *just_opened {
            resp.request_focus();
            *just_opened = false;
        }
        let clicked_outside = ui.input(|i| {
            i.pointer.primary_clicked()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| !rect.contains(p))
        });
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
        if enter || clicked_outside || resp.lost_focus() {
            if let Ok(v) = buf.trim().parse::<u16>() {
                let clamped = v.clamp(1, 90);
                if clamped != *deg {
                    *deg = clamped;
                    changed = true;
                }
            }
            *editing = false;
            return (changed, changed);
        } else if esc {
            *editing = false;
        }
        return (false, false);
    }

    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(186.0, 30.0), egui::Sense::click_and_drag());
    if resp.drag_started() {
        *drag_accum = 0.0;
    }
    if resp.dragged() {
        *drag_accum += resp.drag_delta().x;
        let step_px = 16.0;
        if drag_accum.abs() >= step_px {
            let count = (drag_accum.abs() / step_px).floor() as isize;
            let sign = if *drag_accum > 0.0 { 1isize } else { -1isize };
            *drag_accum -= (count as f32) * step_px * (sign as f32);
            let next = step_angle_preset(*deg, count * sign);
            if *deg != next {
                *deg = next;
                changed = true;
            }
        }
    } else if resp.clicked() {
        *buf = deg.to_string();
        *editing = true;
        *just_opened = true;
    }

    let pressed = button_press_hold(
        ui.ctx(),
        resp.id,
        resp.is_pointer_button_down_on(),
        resp.clicked(),
    );
    let lit = resp.dragged() || pressed;
    let bg = if lit {
        theme.accent
    } else if resp.hovered() {
        theme.hover_container()
    } else {
        theme.surface_container_high
    };
    let fg = if lit {
        theme.on_accent
    } else {
        theme.accent
    };
    let draw_rect = draw_morph_pill(
        ui,
        rect,
        &resp,
        resp.dragged(),
        resp.hovered(),
        pressed,
        bg,
        None,
    );
    ui.painter().text(
        draw_rect.center(),
        egui::Align2::CENTER_CENTER,
        format!("<  {}°  >", *deg),
        egui::FontId::proportional(12.5),
        fg,
    );
    let committed = resp.drag_stopped();
    resp.on_hover_text(hint);
    (changed, committed)
}

fn m3_card(ui: &mut egui::Ui, theme: &ThemeColors, add_contents: impl FnOnce(&mut egui::Ui)) -> Rect {
    let resp = egui::Frame::NONE
        .fill(theme.surface_container)
        .corner_radius(CornerRadius::same(12))
        .shadow(egui::Shadow {
            offset: [0, 2],
            blur: 8,
            spread: 0,
            color: egui::Color32::from_black_alpha(if theme.is_dark { 42 } else { 18 }),
        })
        .inner_margin(egui::Margin::same(CARD_PAD as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui);
        });
    resp.response.rect
}

fn m3_sized_pill_btn(
    ui: &mut egui::Ui,
    width: f32,
    text: &str,
    primary: bool,
    enabled: bool,
    theme: &ThemeColors,
) -> bool {
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 30.0), sense);
    let hovered = enabled && resp.hovered();
    let pressed = enabled
        && button_press_hold(
            ui.ctx(),
            resp.id,
            resp.is_pointer_button_down_on(),
            resp.clicked(),
        );
    let (bg, fg) = if !enabled {
        (
            theme.surface_container_high,
            with_alpha(theme.on_surface, 140),
        )
    } else if primary || pressed {
        (
            if primary && hovered && !pressed {
                theme.accent_hover
            } else {
                theme.accent
            },
            theme.on_accent,
        )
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
    let draw_rect = draw_morph_pill(ui, rect, &resp, false, hovered, pressed, bg, None);
    ui.painter()
        .with_clip_rect(draw_rect.shrink2(Vec2::new(6.0, 0.0)))
        .text(
            draw_rect.center(),
            egui::Align2::CENTER_CENTER,
            text,
            egui::FontId::proportional(12.5),
            fg,
        );
    enabled && resp.clicked()
}

fn m3_icon_pill_btn(
    ui: &mut egui::Ui,
    width: f32,
    draw_icon: fn(&egui::Painter, Rect, egui::Color32),
    tooltip: &str,
    theme: &ThemeColors,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 30.0), egui::Sense::click());
    let hovered = resp.hovered();
    let pressed = button_press_hold(
        ui.ctx(),
        resp.id,
        resp.is_pointer_button_down_on(),
        resp.clicked(),
    );
    let draw_rect = draw_morph_pill(
        ui,
        rect,
        &resp,
        false,
        hovered,
        pressed,
        if pressed {
            theme.accent
        } else if hovered {
            theme.hover_container()
        } else {
            theme.surface_container_high
        },
        None,
    );
    let icon_col = if pressed {
        theme.on_accent
    } else if hovered {
        theme.accent
    } else {
        theme.on_surface
    };
    draw_icon(
        ui.painter(),
        Rect::from_center_size(draw_rect.center(), Vec2::splat(16.0)),
        icon_col,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tooltip)
        .clicked()
}

#[allow(clippy::too_many_arguments)]
fn hotkey_row(
    ui: &mut egui::Ui,
    icon_fn: fn(&egui::Painter, Rect, egui::Color32),
    label: &str,
    spec: HotkeySpec,
    recording: bool,
    failed: bool,
    failed_tip: &str,
    press_text: &str,
    theme: &ThemeColors,
    on_click: impl FnOnce(),
) {
    let icon_col = muted_text_color(theme.on_surface);
    ui.horizontal(|ui| {
        settings_row_label(ui, icon_fn, label, LABEL_MAX_W, icon_col, theme.on_surface);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (rect, resp) =
                ui.allocate_exact_size(Vec2::new(CONTROL_W, ROW_H), egui::Sense::click());
            let pressed = button_press_hold(
                ui.ctx(),
                resp.id,
                resp.is_pointer_button_down_on(),
                resp.clicked(),
            );
            let bg = if recording {
                theme.accent_hover
            } else if pressed {
                theme.accent
            } else if resp.hovered() {
                theme.hover_container()
            } else {
                theme.surface_container_high
            };
            let stroke = if failed && !recording {
                Some(Stroke::new(1.4_f32, theme.error))
            } else {
                None
            };
            let draw_rect = draw_morph_pill(
                ui,
                rect,
                &resp,
                recording,
                resp.hovered(),
                pressed,
                bg,
                stroke,
            );

            if recording {
                ui.painter().text(
                    draw_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    press_text,
                    egui::FontId::proportional(12.0),
                    theme.on_accent,
                );
            } else {
                let parts = spec.display_parts();
                let font = egui::FontId::proportional(11.0);
                let text_col = if failed {
                    theme.error
                } else {
                    theme.accent
                };
                let gap = 4.0;
                let mut widths = [0.0_f32; 5];
                let mut galleys: [Option<std::sync::Arc<egui::Galley>>; 5] = Default::default();
                let count = parts.len().min(widths.len());
                for (i, &part) in parts.iter().take(count).enumerate() {
                    let galley = ui.painter().layout_no_wrap(part.to_string(), font.clone(), text_col);
                    widths[i] = (galley.size().x + 11.0).max(22.0);
                    galleys[i] = Some(galley);
                }
                let total_w: f32 =
                    widths[..count].iter().sum::<f32>() + gap * (count.saturating_sub(1) as f32);
                let mut x = draw_rect.center().x - total_w * 0.5;
                let cap_h = 21.0;
                let cap_top = draw_rect.center().y - cap_h * 0.5;
                let clipped = ui.painter().with_clip_rect(draw_rect.shrink2(Vec2::new(4.0, 1.0)));
                for (g_opt, &w) in galleys[..count].iter_mut().zip(widths[..count].iter()) {
                    let cap_rect = Rect::from_min_size(Pos2::new(x, cap_top), Vec2::new(w, cap_h));
                    clipped.rect_filled(cap_rect, 5.0, theme.surface);
                    if let Some(galley) = g_opt.take() {
                        let gsz = galley.size();
                        let pos = Pos2::new(
                            cap_rect.center().x - gsz.x * 0.5,
                            cap_rect.center().y - gsz.y * 0.5,
                        );
                        clipped.galley(pos, galley, text_col);
                    }
                    x += w + gap;
                }
            }

            let clicked = resp.clicked();
            if failed && !recording {
                resp.on_hover_text(failed_tip);
            }
            if clicked {
                on_click();
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updater::ReleaseInfo;

    #[test]
    fn truncate_path_middle_preserves_short_and_truncates_long() {
        assert_eq!(truncate_path_middle("/Users/me/Desktop", 30), "/Users/me/Desktop");
        let long = "/Users/developer/Library/CloudStorage/GoogleDrive/ShotCraft/Captures";
        let out = truncate_path_middle(long, 30);
        assert_eq!(out.chars().count(), 30);
        assert!(out.contains('…'));
        assert!(out.ends_with("Captures"));
        assert!(out.starts_with("/Users/de"));
    }

    #[test]
    fn step_angle_preset_respects_bounds_and_multi_step() {
        assert_eq!(step_angle_preset(15, 1), 30);
        assert_eq!(step_angle_preset(15, 2), 45);
        assert_eq!(step_angle_preset(1, -3), 1);
        assert_eq!(step_angle_preset(90, 3), 90);
    }

    #[test]
    fn format_update_status_maps_all_states_without_duplicate_version() {
        let t = Strings::for_lang(Language::En);
        let theme = ThemeColors::from_seed(true, 0.56);

        let idle = format_update_status(&UpdateState::Idle, t, &theme, "0.6.2");
        assert_eq!(idle.text, "v0.6.2");
        assert!(idle.release_url.is_none());

        let avail = format_update_status(
            &UpdateState::Available(ReleaseInfo {
                version: "0.7.0".into(),
                tag_name: "v0.7.0".into(),
                html_url: "https://github.com/Byakatris/ShotCraft/releases/tag/v0.7.0".into(),
                asset_name: "ShotCraft-v0.7.0.dmg".into(),
                download_url: "https://github.com/Byakatris/ShotCraft/releases/download/v0.7.0/ShotCraft-v0.7.0.dmg".into(),
                asset_size: None,
                checksums_url: None,
                checksums_sig_url: None,
            }),
            t,
            &theme,
            "0.6.2",
        );
        assert!(avail.text.contains("0.7.0"));
        assert_eq!(
            avail.release_url.as_deref(),
            Some("https://github.com/Byakatris/ShotCraft/releases/tag/v0.7.0")
        );

        let inst = format_update_status(&UpdateState::Installed("0.7.0".into()), t, &theme, "0.6.2");
        assert!(inst.text.contains(t.update_installed));
        assert!(!inst.text.contains(t.update_available));

        let fail = format_update_status(&UpdateState::Failed("timeout".into()), t, &theme, "0.6.2");
        assert!(fail.release_url.is_none());
        assert_eq!(fail.tooltip.as_deref(), Some("timeout"));
    }

    #[test]
    fn settings_outcome_merge_preserves_highest_priority() {
        use SettingsOutcome::*;
        assert_eq!(KeepOpen.merge(PrefsChanged), PrefsChanged);
        assert_eq!(PrefsChanged.merge(TrayMenuChanged), TrayMenuChanged);
        assert_eq!(TrayMenuChanged.merge(HotkeysChanged), HotkeysChanged);
        assert_eq!(HotkeysChanged.merge(Close), Close);
    }

    fn run_settings_layout(
        format: ExportFormat,
        reveal_t: f32,
        lang: Language,
        is_wayland: bool,
    ) -> SettingsLayoutMetrics {
        let ctx = egui::Context::default();
        configure_egui_dark_fonts(&ctx);
        let mut settings = AppSettings {
            export_format: format,
            language: lang,
            ..AppSettings::default()
        };
        let mut state = SettingsUiState {
            event_proxy: None,
            recording: None,
            hotkey_warning: None,
            hk_failed: [false; 4],
            launch_at_startup: false,
            picking_folder: false,
            lang_dropdown_open: false,
            translate_dropdown_open: false,
            font_dropdown_open: false,
            angle_editing: false,
            angle_just_opened: false,
            angle_buf: String::new(),
            angle_drag_accum: 0.0,
            cached_save_dir: None,
            pending_slider_save: false,
            is_wayland,
            update_state: UpdateState::Idle,
        };
        let slot_h = if format == ExportFormat::Jpeg {
            (SUBTAB_H * reveal_t).round()
        } else {
            0.0
        };
        let win_h = compute_window_h(slot_h, is_wayland, 0.0);
        let mut metrics = SettingsLayoutMetrics::EMPTY;
        for _ in 0..2 {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(WIN_W, win_h))),
                ..Default::default()
            };
            let _ = ctx.run(raw, |ctx| {
                let (_, _, m) = state.draw_ui(ctx, &mut settings, slot_h);
                metrics = m;
            });
        }
        metrics
    }

    fn assert_close(actual: f32, expected: f32, label: &str) {
        assert!(
            (actual - expected).abs() <= 0.5,
            "{label}: expected {expected}, got {actual}"
        );
    }

    #[test]
    fn settings_layout_enforces_exact_10px_frame_and_6px_gaps_for_png_jpeg_and_mid_anim() {
        let cases = [
            (ExportFormat::Png, 0.0, Language::Uk, false),
            (ExportFormat::Jpeg, 1.0, Language::Uk, false),
            (ExportFormat::Jpeg, 0.5, Language::Uk, false),
            (ExportFormat::Png, 0.0, Language::En, false),
            (ExportFormat::Png, 0.0, Language::Uk, true),
            (ExportFormat::Jpeg, 1.0, Language::Uk, true),
        ];
        for (fmt, t, lang, wayland) in cases {
            let m = run_settings_layout(fmt, t, lang, wayland);
            let inner_pad = SURFACE_INNER_PAD;

            // Surface fills left/right/bottom flush with exact top frame
            assert_close(m.surface_rect.left() - m.screen_rect.left(), 0.0, "outer left");
            assert_close(m.screen_rect.right() - m.surface_rect.right(), 0.0, "outer right");
            assert_close(m.screen_rect.bottom() - m.surface_rect.bottom(), 0.0, "outer bottom");
            assert_close(m.surface_rect.top() - m.screen_rect.top(), TOP_FRAME_PAD, "outer top");

            // Inner surface padding around cards and footer
            assert_close(m.appearance_rect.left() - m.surface_rect.left(), inner_pad, "inner left");
            assert_close(m.surface_rect.right() - m.behavior_rect.right(), inner_pad, "inner right");
            assert_close(m.appearance_rect.top() - m.surface_rect.top(), inner_pad, "inner top");
            assert_close(m.surface_rect.bottom() - m.footer_rect.bottom(), inner_pad, "inner bottom");

            // Exact 6px gaps between all blocks
            assert_close(m.behavior_rect.left() - m.appearance_rect.right(), GAP, "col gap");
            assert_close(m.export_rect.top() - m.appearance_rect.bottom(), GAP, "left cards gap");
            assert_close(m.hotkeys_rect.top() - m.behavior_rect.bottom(), GAP, "right cards gap");
            let left_lower_bottom = m
                .subtab_rect
                .map_or(m.export_rect.bottom(), |r| r.bottom());
            assert_close(m.footer_rect.top() - left_lower_bottom, GAP, "left footer gap");
            assert_close(m.footer_rect.top() - m.hotkeys_rect.bottom(), GAP, "right footer gap");

            // Column alignment
            assert_close(m.appearance_rect.top(), m.behavior_rect.top(), "top align");
            assert_close(left_lower_bottom, m.hotkeys_rect.bottom(), "bottom align");
            assert_close(m.footer_rect.left(), m.appearance_rect.left(), "footer left");
            assert_close(m.footer_rect.right(), m.behavior_rect.right(), "footer right");
        }
    }

    #[test]
    fn settings_layout_keeps_hotkeys_uncompressed_and_stretches_only_left_cards_on_jpeg() {
        let png = run_settings_layout(ExportFormat::Png, 0.0, Language::Uk, false);
        let jpeg = run_settings_layout(ExportFormat::Jpeg, 1.0, Language::Uk, false);

        assert_close(jpeg.appearance_rect.height(), png.appearance_rect.height(), "appearance height unchanged");
        assert_close(jpeg.export_rect.height(), png.export_rect.height(), "export height unchanged");

        let beh_grow = jpeg.behavior_rect.height() - png.behavior_rect.height();
        let hk_grow = jpeg.hotkeys_rect.height() - png.hotkeys_rect.height();
        assert!(beh_grow > 19.0, "behavior card should stretch ~21.0px, got {beh_grow}");
        assert!(hk_grow > 19.0, "hotkeys card should stretch ~21.0px, got {hk_grow}");
        assert_close(beh_grow + hk_grow, SUBTAB_H, "combined right stretch == SUBTAB_H");
        assert_close(
            jpeg.screen_rect.height() - png.screen_rect.height(),
            SUBTAB_H,
            "window height grows by SUBTAB_H",
        );
    }

    #[test]
    fn test_build_badge_detection_matches_version_tag() {
        assert!(is_test_build_version("0.7.9-test"));
        assert!(is_test_build_version("0.8.0-TEST"));
        assert!(!is_test_build_version("0.7.9"));
    }
}
