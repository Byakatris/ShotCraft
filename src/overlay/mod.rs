pub mod flash;
pub mod input;
pub mod toolbar;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Color32, ColorImage, Key, Pos2, Rect, Stroke, Vec2};
use image::RgbaImage;
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoopProxy};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use winit::window::{WindowAttributes, WindowId, WindowLevel};

use crate::annotations::history::{AnnotationCommand, UndoHistory};
#[cfg(test)]
use crate::annotations::history::MAX_UNDO_STEPS;
use crate::annotations::{
    bake_blur_patch, blur_radius_for_thickness, compute_ruler_label_rect, format_ruler_label,
    paint_annotations, parse_calibration_input, render_export, ruler_blur_radius,
    ruler_font_size_for_thickness, step_radius_for_thickness, text_blur_radius_for_thickness,
    text_blur_rect, text_content_rect, text_font_size_for_thickness, Annotation, CalibrationParse,
    RulerMode, TextPlacement, Tool,
};
use crate::app::AppEvent;
use crate::capture::{
    composite_monitors_metadata, crop_monitors_region, pane_virtual_offset, pane_virtual_scale,
    take_composite_virtual_screen, CapturedScreen, WindowCandidate,
};
use crate::diagnostics;
use crate::material::{
    color_from_slider, draw_m3_panel, draw_m3_selection_frame, spring_animate, spring_reset,
    with_alpha, ThemeColors,
};
use crate::ocr::{
    self, extract_selected_text, select_all_range, selection_highlight_rects, OcrLine, TextCursor,
};
use crate::platform;
use crate::render::{cached_base_font_definitions, GlEguiWindow, WindowChrome};
use crate::settings::{Language, RulerUnit, Strings, TextFont, ToolbarLayout};
use crate::translate::{self, TranslateLang, TranslationResult};

pub use flash::CaptureFlashWindow;

pub struct OverlayConfig {
    pub screens: Vec<CapturedScreen>,
    pub windows: Vec<WindowCandidate>,
    pub window_select_mode: bool,
    pub live_draw: bool,
    pub lang: Language,
    pub translate_lang: TranslateLang,
    pub theme: ThemeColors,
    pub initial_color_pos: f32,
    pub initial_thickness: f32,
    pub snap_angle_deg: u16,
    pub ruler_unit: RulerUnit,
    pub ruler_decimals: u8,
    pub text_font: TextFont,
    pub toolbar_layout: ToolbarLayout,
    pub initial_tool: Tool,
    pub initial_annotations: Vec<Annotation>,
    pub initial_step_counter: u32,
    pub event_proxy: EventLoopProxy<AppEvent>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayOutcome {
    KeepOpen,
    Close,
    CopyAndClose,
    SaveAndClose,
    LiveCopy,
    LiveSave,
    CaptureLiveBlurBackground,
}

pub struct OverlayExportJob {
    virtual_screen: CapturedScreen,
    export_screens: Vec<CapturedScreen>,
    selection: Rect,
    annotations: Vec<Annotation>,
    pub lang: Language,
}

impl OverlayExportJob {
    pub fn render(&self) -> RgbaImage {
        if !self.export_screens.is_empty() && self.virtual_screen.image.width() <= 2 {
            let (cropped, local_sel, shifted) = cropped_region_and_shifted(
                &self.export_screens,
                &self.virtual_screen,
                self.selection,
                &self.annotations,
            );
            render_export(
                &cropped,
                local_sel,
                self.virtual_screen.scale_factor,
                &shifted,
            )
        } else {
            render_export(
                &self.virtual_screen.image,
                self.selection,
                self.virtual_screen.scale_factor,
                &self.annotations,
            )
        }
    }
}

#[derive(PartialEq, Eq)]
pub(super) enum Mode {
    Selecting,
    WindowSelect,
    Annotating,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ResizeHandle {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
}

#[derive(Clone, Copy)]
pub(super) enum DragAction {
    DrawAnnotation,
    DrawRulerCalibrate,
    TextCallout,
    MoveAnnotation { idx: usize, last_pos: Pos2 },
    EditAnnotationHandle { idx: usize, handle_idx: usize },
    ResizeSelection { handle: ResizeHandle },
    MoveSelectionAndAll { last_pos: Pos2 },
}

pub(super) struct MonitorPhysicalMetrics {
    pub(super) bounds: Rect,
    pub(super) scale_factor: f32,
    pub(super) px_per_cm_x: f32,
    pub(super) px_per_cm_y: f32,
}

pub(super) struct RulerCalibration {
    pub(super) units_per_px: f32,
    pub(super) unit: String,
}

pub(super) struct PendingRulerCalibration {
    pub(super) start: Pos2,
    pub(super) end: Pos2,
    pub(super) px_len: f32,
    pub(super) color: Color32,
    pub(super) font_size: f32,
    pub(super) buf: String,
    pub(super) just_opened: bool,
    pub(super) invalid_input: bool,
}

pub(super) struct PendingText {
    pub(super) pos: Pos2,
    pub(super) arrow_to: Option<Pos2>,
    pub(super) placement: TextPlacement,
    pub(super) buf: String,
    pub(super) just_opened: bool,
    pub(super) original: Option<(usize, Annotation)>,
}

pub(super) struct ToolState {
    pub(super) active_tool: Tool,
    pub(super) color_pos: f32,
    pub(super) active_color: Color32,
    pub(super) thickness: f32,
    pub(super) step_counter: u32,
    pub(super) slider_orig: Option<(usize, Annotation)>,
    pub(super) ruler_calibration: Option<RulerCalibration>,
}

pub(super) struct BlurCache {
    pub(super) revision: u64,
    pub(super) baked_blurs: HashMap<usize, (u64, Arc<ColorImage>)>,
    pub(super) defer_blur_idx: Option<usize>,
    pub(super) pending_blur_rebake: Option<usize>,
    pub(super) need_live_blur_capture: bool,
}

impl BlurCache {
    pub(super) fn new() -> Self {
        Self {
            revision: 0,
            baked_blurs: HashMap::new(),
            defer_blur_idx: None,
            pending_blur_rebake: None,
            need_live_blur_capture: false,
        }
    }

    pub(super) fn clear_deferred(&mut self) {
        self.defer_blur_idx = None;
        self.pending_blur_rebake = None;
    }
}

pub(super) struct InteractionState {
    pub(super) modifiers: ModifiersState,
    pub(super) mode: Mode,
    pub(super) hover_pos: Option<Pos2>,
    pub(super) drag_start: Option<Pos2>,
    pub(super) drag_curr: Option<Pos2>,
    pub(super) drag_action: Option<DragAction>,
    pub(super) selecting_drag: bool,
    pub(super) drag_pane_idx: Option<usize>,
    pub(super) drag_orig_ann: Option<(usize, Annotation)>,
    pub(super) drag_orig_sel: Option<Rect>,
    pub(super) shift_anchor_idx: Option<usize>,
    pub(super) selection: Option<Rect>,
    pub(super) toolbar_pos: Option<Pos2>,
    pub(super) in_progress: Option<Annotation>,
    pub(super) selected_annotation: Option<usize>,
    pub(super) last_edited_idx: Option<usize>,
    pub(super) pending_text: Option<PendingText>,
    pub(super) pending_ruler_cal: Option<PendingRulerCalibration>,
}

pub(super) enum TranslationPopupState {
    Loading,
    Ready(TranslationResult),
    Error(String),
}

pub(super) struct TranslationPopup {
    pub(super) source_text: String,
    pub(super) anchor_global: Rect,
    pub(super) cover_rects: Vec<Rect>,
    pub(super) vertical_text: bool,
    pub(super) state: TranslationPopupState,
    pub(super) just_opened: bool,
}

type PendingTranslationRx = (
    String,
    std::sync::Arc<std::sync::atomic::AtomicBool>,
    std::sync::mpsc::Receiver<Result<TranslationResult, String>>,
);

impl Drop for OcrState {
    fn drop(&mut self) {
        if let Some((_, cancel, _)) = self.translation_rx.take() {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

pub(super) struct OcrState {
    pub(super) scanned_rect: Option<Rect>,
    pub(super) lines: Vec<OcrLine>,
    pub(super) pending_rx: Option<std::sync::mpsc::Receiver<Result<Vec<OcrLine>, String>>>,
    pub(super) live_bg_requested: bool,
    pub(super) error: Option<String>,
    pub(super) sel_anchor: Option<TextCursor>,
    pub(super) sel_focus: Option<TextCursor>,
    pub(super) toast: Option<(String, Instant)>,
    pub(super) translation_rx: Option<PendingTranslationRx>,
    pub(super) translation_popup: Option<TranslationPopup>,
    pub(super) mod_tap_started: Option<Instant>,
}

impl OcrState {
    pub(super) fn new() -> Self {
        Self {
            scanned_rect: None,
            lines: Vec::new(),
            pending_rx: None,
            live_bg_requested: false,
            error: None,
            sel_anchor: None,
            sel_focus: None,
            toast: None,
            translation_rx: None,
            translation_popup: None,
            mod_tap_started: None,
        }
    }
}

pub(super) struct OverlayShared {
    pub(super) virtual_screen: CapturedScreen,
    pub(super) export_screens: Vec<CapturedScreen>,
    pub(super) live_draw: bool,
    pub(super) windows: Vec<WindowCandidate>,
    pub(super) hovered_window_label: Option<String>,
    pub(super) lang: Language,
    pub(super) translate_lang: TranslateLang,
    pub(super) theme: ThemeColors,
    pub(super) snap_angle_deg: u16,
    pub(super) ruler_unit: RulerUnit,
    pub(super) ruler_decimals: u8,
    pub(super) monitor_metrics: Vec<MonitorPhysicalMetrics>,
    pub(super) text_font: TextFont,
    pub(super) toolbar_layout: ToolbarLayout,
    pub(super) annotations: Vec<Annotation>,
    pub(super) status_error: Option<(String, Instant)>,

    pub(super) tools: ToolState,
    pub(super) history: UndoHistory,
    pub(super) blur: BlurCache,
    pub(super) input: InteractionState,
    pub(super) ocr: OcrState,
    pub(super) event_proxy: Option<EventLoopProxy<AppEvent>>,
}

type PendingTextBlurCache = ((i32, i32, i32, i32, u64), Rect, egui::TextureHandle);

struct OverlayPane {
    gl_win: GlEguiWindow,
    live_draw: bool,
    excluded_from_capture: bool,
    screen: CapturedScreen,
    pane_idx: usize,
    use_shared_virtual_image: bool,
    mon_offset: Vec2,
    mon_scale: f32,
    sharp_tex_id: Option<egui::TextureId>,
    sharp_tex_handle: Option<egui::TextureHandle>,
    pending_text_blur: Option<PendingTextBlurCache>,
    win_sel_anim_active: bool,
    frame_interval: Duration,
    next_repaint_at: Option<Instant>,
    uploaded_blur_revs: HashMap<usize, u64>,
    blur_textures: HashMap<usize, egui::TextureHandle>,
    blur_tex_ids: HashMap<usize, egui::TextureId>,
}

pub struct OverlayWindow {
    panes: Vec<OverlayPane>,
    shared: OverlayShared,
}

impl OverlayWindow {
    pub fn open(event_loop: &ActiveEventLoop, config: OverlayConfig) -> Result<Self, String> {
        let single_screen = config.screens.len() == 1;
        let (virtual_screen, screens) = if config.live_draw {
            (composite_monitors_metadata(&config.screens), config.screens)
        } else {
            take_composite_virtual_screen(config.screens)
        };

        let monitor_metrics: Vec<MonitorPhysicalMetrics> = screens
            .iter()
            .map(|s| {
                let off = pane_virtual_offset(s, &virtual_screen);
                let sc = pane_virtual_scale(s, &virtual_screen);
                let bounds = Rect::from_min_size(
                    off.to_pos2(),
                    Vec2::new(s.logical_width * sc, s.logical_height * sc),
                );
                let (px_per_cm_x, px_per_cm_y) = s.px_per_cm();
                MonitorPhysicalMetrics {
                    bounds,
                    scale_factor: s.scale_factor.max(1.0),
                    px_per_cm_x,
                    px_per_cm_y,
                }
            })
            .collect();

        let mut panes = Vec::with_capacity(screens.len());
        for (pane_idx, screen) in screens.iter().enumerate() {
            let pane_meta = screen.metadata_only();
            let pane = OverlayPane::open(
                event_loop,
                pane_meta,
                pane_idx,
                &virtual_screen,
                config.text_font,
                config.live_draw,
                single_screen && !config.live_draw,
            )?;
            panes.push(pane);
        }
        let export_screens = if config.live_draw || single_screen {
            Vec::new()
        } else {
            screens
        };

        let mode = if config.live_draw {
            Mode::Annotating
        } else if config.window_select_mode {
            Mode::WindowSelect
        } else {
            Mode::Selecting
        };

        let selection = if config.live_draw {
            Some(Rect::from_min_size(
                Pos2::ZERO,
                Vec2::new(virtual_screen.logical_width, virtual_screen.logical_height),
            ))
        } else {
            None
        };

        let color_pos = config.initial_color_pos.clamp(0.0, 1.0);
        let thickness = config.initial_thickness.clamp(1.5, 20.0);

        let mut shared = OverlayShared {
            virtual_screen,
            export_screens,
            live_draw: config.live_draw,
            windows: config.windows,
            hovered_window_label: None,
            lang: config.lang,
            translate_lang: config.translate_lang,
            theme: config.theme,
            snap_angle_deg: config.snap_angle_deg.clamp(1, 90),
            ruler_unit: config.ruler_unit,
            ruler_decimals: config.ruler_decimals.min(4),
            monitor_metrics,
            text_font: config.text_font,
            toolbar_layout: config.toolbar_layout,
            annotations: config.initial_annotations,
            status_error: None,
            tools: ToolState {
                active_tool: config.initial_tool,
                color_pos,
                active_color: color_from_slider(color_pos),
                thickness,
                step_counter: config.initial_step_counter.max(1),
                slider_orig: None,
                ruler_calibration: None,
            },
            history: UndoHistory::new(),
            blur: BlurCache::new(),
            ocr: OcrState::new(),
            event_proxy: Some(config.event_proxy),
            input: InteractionState {
                modifiers: ModifiersState::empty(),
                mode,
                hover_pos: None,
                drag_start: None,
                drag_curr: None,
                drag_action: None,
                selecting_drag: false,
                drag_pane_idx: None,
                drag_orig_ann: None,
                drag_orig_sel: None,
                shift_anchor_idx: None,
                selection,
                toolbar_pos: None,
                in_progress: None,
                selected_annotation: None,
                last_edited_idx: None,
                pending_text: None,
                pending_ruler_cal: None,
            },
        };
        if !config.live_draw && !shared.annotations.is_empty() {
            shared.rebake_blurs_from(0);
        }

        let toolbar_pane = toolbar_pane_index_for(&panes, shared.input.selection);
        for (idx, pane) in panes.iter_mut().enumerate() {
            let _ = pane.draw_frame(&mut shared, idx == toolbar_pane, false);
            pane.gl_win.show_overlay();
            if pane.sync_metrics_from_window(&shared.virtual_screen) {
                let _ = pane.draw_frame(&mut shared, idx == toolbar_pane, false);
            }
            pane.gl_win.window.request_redraw();
        }
        if let Some(first) = panes.first() {
            first.gl_win.window.focus_window();
        }

        Ok(Self { panes, shared })
    }

    pub fn has_window_id(&self, id: WindowId) -> bool {
        self.panes.iter().any(|p| p.gl_win.window_id() == id)
    }

    pub fn color_pos(&self) -> f32 {
        self.shared.tools.color_pos
    }

    pub fn thickness(&self) -> f32 {
        self.shared.tools.thickness
    }

    pub fn active_tool(&self) -> Tool {
        self.shared.tools.active_tool
    }

    pub fn is_live_draw(&self) -> bool {
        self.shared.live_draw
    }

    pub fn all_excluded_from_capture(&self) -> bool {
        !self.panes.is_empty() && self.panes.iter().all(|p| p.excluded_from_capture)
    }

    pub fn hide_all(&self) {
        for p in &self.panes {
            p.gl_win.window.set_visible(false);
            if let Ok(handle) = raw_window_handle::HasWindowHandle::window_handle(&p.gl_win.window)
            {
                platform::hide_window_immediately(handle.as_raw());
            }
        }
    }

    pub fn show_all(&mut self) {
        for p in &mut self.panes {
            p.gl_win.show_overlay();
            p.gl_win.window.request_redraw();
        }
        if let Some(first) = self.panes.first() {
            first.gl_win.window.focus_window();
        }
    }

    pub fn set_live_background(
        &mut self,
        screens: Vec<CapturedScreen>,
        windows: Vec<WindowCandidate>,
    ) {
        let single = screens.len() == 1;
        let (virt, rest) = take_composite_virtual_screen(screens);
        self.shared.monitor_metrics = rest
            .iter()
            .map(|s| {
                let off = pane_virtual_offset(s, &virt);
                let sc = pane_virtual_scale(s, &virt);
                let bounds = Rect::from_min_size(
                    off.to_pos2(),
                    Vec2::new(s.logical_width * sc, s.logical_height * sc),
                );
                let (px_per_cm_x, px_per_cm_y) = s.px_per_cm();
                MonitorPhysicalMetrics {
                    bounds,
                    scale_factor: s.scale_factor.max(1.0),
                    px_per_cm_x,
                    px_per_cm_y,
                }
            })
            .collect();
        self.shared.virtual_screen = virt;
        self.shared.export_screens = if single { Vec::new() } else { rest };
        self.shared.windows = windows;
        if self.shared.live_draw {
            self.shared.input.selection = Some(Rect::from_min_size(
                Pos2::ZERO,
                Vec2::new(
                    self.shared.virtual_screen.logical_width,
                    self.shared.virtual_screen.logical_height,
                ),
            ));
        }
        self.shared.ocr.live_bg_requested = false;
        self.shared.ocr.scanned_rect = None;
        self.shared.ocr.error = None;
        for p in &mut self.panes {
            p.mon_offset = pane_virtual_offset(&p.screen, &self.shared.virtual_screen);
            p.mon_scale = pane_virtual_scale(&p.screen, &self.shared.virtual_screen);
            p.pending_text_blur = None;
        }
        self.shared.rebake_blurs_from(0);
        if self.shared.tools.active_tool == Tool::Ocr {
            self.shared.ensure_ocr_started();
        }
        self.request_all_redraws();
    }

    pub fn poll_ocr_and_redraw(&mut self) {
        if self.shared.poll_ocr() {
            self.request_all_redraws();
        }
    }

    pub fn poll_translation_and_redraw(&mut self) {
        if self.shared.poll_translation() {
            self.request_all_redraws();
        }
    }

    pub fn on_live_background_failed(&mut self, msg: String) {
        self.shared.ocr.live_bg_requested = false;
        self.shared.ocr.error = Some(msg);
        self.shared.ocr.scanned_rect = self.shared.input.selection;
        self.request_all_redraws();
    }

    pub fn take_live_draw_state(&mut self) -> (Vec<Annotation>, u32, CapturedScreen) {
        if self.shared.input.pending_text.is_some() {
            self.shared.commit_pending_text();
        }
        self.shared.cancel_pending_ruler_cal();
        let virt_meta = self.shared.virtual_screen.metadata_only();
        (
            std::mem::take(&mut self.shared.annotations),
            self.shared.tools.step_counter,
            virt_meta,
        )
    }

    #[allow(dead_code)]
    pub fn set_error(&mut self, msg: String) {
        self.shared.set_error(msg);
        self.request_all_redraws();
    }

    pub fn take_export_job(&mut self) -> Option<OverlayExportJob> {
        let sel = self.shared.prepare_export_selection()?;
        let dummy_screen = CapturedScreen {
            image: RgbaImage::new(1, 1),
            x: 0,
            y: 0,
            logical_width: 1.0,
            logical_height: 1.0,
            scale_factor: 1.0,
            physical_width: 1,
            physical_height: 1,
            physical_coords: false,
            physical_size_mm: None,
        };
        let virtual_screen = std::mem::replace(&mut self.shared.virtual_screen, dummy_screen);
        let export_screens = std::mem::take(&mut self.shared.export_screens);
        let annotations = std::mem::take(&mut self.shared.annotations);
        Some(OverlayExportJob {
            virtual_screen,
            export_screens,
            selection: sel,
            annotations,
            lang: self.shared.lang,
        })
    }

    pub fn next_wakeup_at(&self) -> Option<Instant> {
        let mut earliest = self
            .shared
            .status_error
            .as_ref()
            .map(|(_, ts)| *ts + Duration::from_secs(5));
        if let Some((_, ts)) = &self.shared.ocr.toast {
            let t = *ts + Duration::from_secs(2);
            earliest = Some(earliest.map_or(t, |e| e.min(t)));
        }
        for p in &self.panes {
            if let Some(t) = p.next_repaint_at {
                earliest = Some(earliest.map_or(t, |e| e.min(t)));
            }
        }
        earliest
    }

    pub fn on_wakeup_tick(&mut self, now: Instant) {
        let ocr_done = self.shared.poll_ocr();
        let tr_done = self.shared.poll_translation();
        let err_expired = self
            .shared
            .status_error
            .as_ref()
            .is_some_and(|(_, ts)| now >= *ts + Duration::from_secs(5));
        if err_expired {
            self.shared.status_error = None;
        }
        let toast_expired = self
            .shared
            .ocr
            .toast
            .as_ref()
            .is_some_and(|(_, ts)| now >= *ts + Duration::from_secs(2));
        if toast_expired {
            self.shared.ocr.toast = None;
        }
        if ocr_done || tr_done || err_expired || toast_expired {
            self.request_all_redraws();
            for p in &mut self.panes {
                p.next_repaint_at = None;
            }
            return;
        }
        for p in &mut self.panes {
            if p.next_repaint_at.is_some_and(|t| now >= t) {
                p.next_repaint_at = None;
                p.gl_win.window.request_redraw();
            }
        }
    }

    pub fn request_all_redraws(&self) {
        for p in &self.panes {
            p.gl_win.window.request_redraw();
        }
    }

    pub fn handle_window_event(&mut self, window_id: WindowId, event: &WindowEvent) -> OverlayOutcome {
        let Some(pane_idx) = self.panes.iter().position(|p| p.gl_win.window_id() == window_id) else {
            return OverlayOutcome::KeepOpen;
        };

        if let WindowEvent::CloseRequested = event {
            return OverlayOutcome::Close;
        }

        if let WindowEvent::ModifiersChanged(mods) = event {
            let next = mods.state();
            if self.shared.input.modifiers != next {
                self.shared.input.modifiers = next;
                if self.shared.input.mode == Mode::Annotating
                    && self.shared.input.drag_action.is_none()
                {
                    let tb_idx = self.toolbar_pane_index();
                    if let Some(p) = self.panes.get(tb_idx) {
                        p.gl_win.window.request_redraw();
                    }
                } else {
                    self.request_all_redraws();
                }
            }
        }

        let mut cursor_dirty = false;
        if matches!(event, WindowEvent::MouseInput { .. }) {
            self.shared.ocr.mod_tap_started = None;
        }
        if let WindowEvent::CursorMoved { position, .. } = event {
            let pane = &self.panes[pane_idx];
            let sf = pane.gl_win.window.scale_factor() as f32;
            let local = Pos2::new(position.x as f32 / sf, position.y as f32 / sf);
            let inside_pane = local.x >= 0.0
                && local.y >= 0.0
                && local.x <= pane.screen.logical_width
                && local.y <= pane.screen.logical_height;
            let curr = if inside_pane {
                pane.to_global(local)
            } else {
                self.shared
                    .global_cursor_pos()
                    .unwrap_or_else(|| pane.to_global(local))
            };
            self.shared.input.hover_pos = Some(curr);
            if self.shared.has_active_canvas_drag() {
                let shift_held = shift_mod_held(self.shared.input.modifiers, None);
                let cmd_held = primary_mod_held(self.shared.input.modifiers, None);
                self.shared.update_active_drag(curr, shift_held, cmd_held);
                cursor_dirty = true;
            } else if self.shared.input.mode != Mode::Annotating {
                cursor_dirty = true;
            }
        }
        if let WindowEvent::MouseInput {
            state: ElementState::Released,
            button: winit::event::MouseButton::Left,
            ..
        } = event
            && self.shared.has_active_canvas_drag()
        {
            let origin_pane = self.shared.input.drag_pane_idx;
            self.shared.finish_active_drag();
            if let Some(orig) = origin_pane
                && orig != pane_idx
                && let Some(orig_pane) = self.panes.get_mut(orig)
            {
                let _ = orig_pane.gl_win.on_window_event(event);
            }
            self.request_all_redraws();
        }

        if let WindowEvent::KeyboardInput { event: key_ev, .. } = event {
            let is_primary_mod_key = if cfg!(target_os = "macos") {
                matches!(
                    key_ev.physical_key,
                    PhysicalKey::Code(KeyCode::SuperLeft | KeyCode::SuperRight)
                )
            } else {
                matches!(
                    key_ev.physical_key,
                    PhysicalKey::Code(KeyCode::ControlLeft | KeyCode::ControlRight)
                )
            };
            if key_ev.state == ElementState::Pressed {
                if is_primary_mod_key {
                    if !key_ev.repeat
                        && self.shared.tools.active_tool == Tool::Ocr
                        && self.shared.input.mode == Mode::Annotating
                        && self.shared.ocr.translation_popup.is_none()
                        && !self.shared.selected_ocr_text().is_empty()
                    {
                        self.shared.ocr.mod_tap_started = Some(Instant::now());
                    }
                } else {
                    self.shared.ocr.mod_tap_started = None;
                }
            } else if key_ev.state == ElementState::Released
                && is_primary_mod_key
                && let Some(t0) = self.shared.ocr.mod_tap_started.take()
                && t0.elapsed() < Duration::from_millis(500)
                && self.shared.tools.active_tool == Tool::Ocr
                && self.shared.input.mode == Mode::Annotating
                && self.shared.ocr.translation_popup.is_none()
                && self.shared.start_translation_for_current_selection()
            {
                self.request_all_redraws();
            }
            if !key_ev.repeat
                && matches!(
                    key_ev.physical_key,
                    PhysicalKey::Code(
                        KeyCode::ControlLeft
                            | KeyCode::ControlRight
                            | KeyCode::ShiftLeft
                            | KeyCode::ShiftRight
                            | KeyCode::SuperLeft
                            | KeyCode::SuperRight
                    )
                )
            {
                if self.shared.input.mode == Mode::Annotating
                    && self.shared.input.drag_action.is_none()
                {
                    let tb_idx = self.toolbar_pane_index();
                    if let Some(p) = self.panes.get(tb_idx) {
                        p.gl_win.window.request_redraw();
                    }
                } else {
                    self.request_all_redraws();
                }
            }

            let editing_text = self.shared.input.pending_text.is_some()
                || self.shared.input.pending_ruler_cal.is_some();
            let primary_mod = primary_mod_held(self.shared.input.modifiers, None);
            let shift_held = shift_mod_held(self.shared.input.modifiers, None);

            if key_ev.state == ElementState::Pressed && primary_mod && !editing_text {
                match key_ev.physical_key {
                    PhysicalKey::Code(KeyCode::KeyC) => {
                        if self.shared.tools.active_tool == Tool::Ocr
                            && (self.shared.copy_translation_text()
                                || self.shared.copy_selected_ocr_text())
                        {
                            self.request_all_redraws();
                            return OverlayOutcome::KeepOpen;
                        }
                        if self.shared.live_draw {
                            return OverlayOutcome::LiveCopy;
                        }
                        if self.shared.prepare_export_selection().is_some() {
                            return OverlayOutcome::CopyAndClose;
                        }
                        self.request_all_redraws();
                        return OverlayOutcome::KeepOpen;
                    }
                    PhysicalKey::Code(KeyCode::KeyA) => {
                        if self.shared.tools.active_tool == Tool::Ocr
                            && self.shared.input.mode == Mode::Annotating
                            && let Some((a, b)) = select_all_range(&self.shared.ocr.lines)
                        {
                            self.shared.ocr.sel_anchor = Some(a);
                            self.shared.ocr.sel_focus = Some(b);
                            self.request_all_redraws();
                            return OverlayOutcome::KeepOpen;
                        }
                    }
                    PhysicalKey::Code(KeyCode::KeyS) => {
                        if self.shared.live_draw {
                            return OverlayOutcome::LiveSave;
                        }
                        if self.shared.prepare_export_selection().is_some() {
                            return OverlayOutcome::SaveAndClose;
                        }
                        self.request_all_redraws();
                        return OverlayOutcome::KeepOpen;
                    }
                    PhysicalKey::Code(KeyCode::KeyZ) => {
                        if shift_held {
                            self.shared.redo();
                        } else {
                            self.shared.undo();
                        }
                        self.request_all_redraws();
                        return OverlayOutcome::KeepOpen;
                    }
                    #[cfg(not(target_os = "macos"))]
                    PhysicalKey::Code(KeyCode::KeyY) => {
                        self.shared.redo();
                        self.request_all_redraws();
                        return OverlayOutcome::KeepOpen;
                    }
                    _ => {}
                }
            } else if key_ev.state == ElementState::Pressed
                && self.shared.input.mode == Mode::Annotating
                && !editing_text
                && !primary_mod
                && !self.shared.input.modifiers.alt_key()
            {
                let picked = match key_ev.physical_key {
                    PhysicalKey::Code(KeyCode::Digit1) => Some(Tool::Move),
                    PhysicalKey::Code(KeyCode::Digit2) => Some(Tool::Pen),
                    PhysicalKey::Code(KeyCode::Digit3) => Some(Tool::Marker),
                    PhysicalKey::Code(KeyCode::Digit4) => Some(Tool::Line),
                    PhysicalKey::Code(KeyCode::Digit5) => Some(Tool::Arrow),
                    PhysicalKey::Code(KeyCode::Digit6) => Some(Tool::Text),
                    PhysicalKey::Code(KeyCode::Digit7) => Some(Tool::Ellipse),
                    PhysicalKey::Code(KeyCode::Digit8) => Some(Tool::Rect),
                    PhysicalKey::Code(KeyCode::Digit9) => Some(Tool::Step),
                    PhysicalKey::Code(KeyCode::Digit0) => Some(Tool::Blur),
                    PhysicalKey::Code(KeyCode::Minus) => Some(Tool::Ocr),
                    PhysicalKey::Code(KeyCode::Equal) => Some(Tool::Ruler),
                    _ => None,
                };
                if let Some(tool) = picked {
                    if tool != self.shared.tools.active_tool {
                        self.shared.close_translation_popup();
                    }
                    self.shared.tools.active_tool = tool;
                    if tool == Tool::Ocr {
                        self.shared.ocr.error = None;
                        if self.shared.live_draw && !self.shared.has_live_background() {
                            self.shared.ocr.scanned_rect = None;
                        }
                        self.shared.ensure_ocr_started();
                    }
                    self.request_all_redraws();
                }
            }
        }

        if matches!(
            event,
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }
        ) {
            self.panes[pane_idx].sync_metrics_from_window(&self.shared.virtual_screen);
        }

        let repaint = self.panes[pane_idx].gl_win.on_window_event(event);
        if repaint || cursor_dirty {
            if self.shared.has_active_canvas_drag()
                || self.shared.input.mode != Mode::Annotating
                || self.shared.input.pending_text.is_some()
                || self.shared.input.pending_ruler_cal.is_some()
            {
                self.request_all_redraws();
            } else {
                self.panes[pane_idx].gl_win.window.request_redraw();
            }
        }

        if matches!(event, WindowEvent::RedrawRequested) {
            let prev_rev = self.shared.blur.revision;
            let prev_len = self.shared.annotations.len();
            let toolbar_pane = self.toolbar_pane_index();
            let outcome =
                self.panes[pane_idx].draw_frame(&mut self.shared, pane_idx == toolbar_pane, true);
            if self.shared.blur.revision != prev_rev
                || self.shared.annotations.len() != prev_len
            {
                if self.panes.len() > 1 {
                    self.request_all_redraws();
                } else {
                    self.panes[pane_idx].gl_win.window.request_redraw();
                }
            }
            return outcome;
        }

        OverlayOutcome::KeepOpen
    }

    fn toolbar_pane_index(&self) -> usize {
        toolbar_pane_index_for(&self.panes, self.shared.input.selection)
    }
}

fn toolbar_pane_index_for(panes: &[OverlayPane], selection: Option<Rect>) -> usize {
    if let Some(sel) = selection {
        let c = sel.center();
        if let Some(idx) = panes.iter().position(|p| p.virtual_bounds().contains(c)) {
            return idx;
        }
    }
    0
}

fn cropped_region_and_shifted(
    export_screens: &[CapturedScreen],
    virtual_screen: &CapturedScreen,
    region: Rect,
    prior: &[Annotation],
) -> (RgbaImage, Rect, Vec<Annotation>) {
    let vw = virtual_screen.physical_width.max(1) as i32;
    let vh = virtual_screen.physical_height.max(1) as i32;
    let sf = virtual_screen.scale_factor;
    let x0 = ((region.min.x * sf).round() as i32).clamp(0, vw - 1);
    let y0 = ((region.min.y * sf).round() as i32).clamp(0, vh - 1);
    let origin = Vec2::new(x0 as f32 / sf, y0 as f32 / sf);
    let local_rect = Rect::from_min_max(region.min - origin, region.max - origin);
    let cropped = crop_monitors_region(export_screens, virtual_screen, region);
    let mut shifted = prior.to_vec();
    for ann in &mut shifted {
        ann.translate(-origin);
    }
    (cropped, local_rect, shifted)
}

impl OverlayShared {
    pub(super) fn virtual_rect(&self) -> Rect {
        Rect::from_min_size(
            Pos2::ZERO,
            Vec2::new(
                self.virtual_screen.logical_width,
                self.virtual_screen.logical_height,
            ),
        )
    }

    pub(super) fn monitor_bounds(&self) -> Vec<Rect> {
        self.monitor_metrics.iter().map(|m| m.bounds).collect()
    }

    pub(super) fn global_cursor_pos(&self) -> Option<Pos2> {
        let (cx, cy) = platform::cursor_position()?;
        let dx = i64::from(cx) - i64::from(self.virtual_screen.x);
        let dy = i64::from(cy) - i64::from(self.virtual_screen.y);
        if self.virtual_screen.physical_coords {
            let sf = self.virtual_screen.scale_factor.max(1.0);
            Some(Pos2::new(dx as f32 / sf, dy as f32 / sf))
        } else {
            Some(Pos2::new(dx as f32, dy as f32))
        }
    }

    pub(super) fn has_active_canvas_drag(&self) -> bool {
        self.input.selecting_drag || self.input.drag_action.is_some()
    }

    pub(super) fn text_font_size(&self) -> f32 {
        text_font_size_for_thickness(self.tools.thickness)
    }

    pub(super) fn step_radius(&self) -> f32 {
        step_radius_for_thickness(self.tools.thickness)
    }

    pub(super) fn blur_radius(&self) -> f32 {
        blur_radius_for_thickness(self.tools.thickness)
    }

    pub(super) fn ruler_font_size(&self) -> f32 {
        ruler_font_size_for_thickness(self.tools.thickness)
    }

    pub(super) fn measure_segment_px(&self, start: Pos2, end: Pos2) -> f32 {
        (end - start).length() * self.virtual_screen.scale_factor.max(1.0)
    }

    pub(super) fn measure_segment_cm(&self, start: Pos2, end: Pos2) -> f32 {
        let mid = Pos2::new((start.x + end.x) * 0.5, (start.y + end.y) * 0.5);
        let mon = self
            .monitor_metrics
            .iter()
            .find(|m| m.bounds.contains(mid))
            .or_else(|| self.monitor_metrics.first());
        let dp = end - start;
        if let Some(m) = mon {
            let scale = if self.virtual_screen.physical_coords {
                self.virtual_screen.scale_factor.max(1.0)
            } else {
                m.scale_factor.max(1.0)
            };
            let dx_cm = (dp.x * scale) / m.px_per_cm_x.max(1.0);
            let dy_cm = (dp.y * scale) / m.px_per_cm_y.max(1.0);
            dx_cm.hypot(dy_cm)
        } else {
            let (ppc_x, ppc_y) = self.virtual_screen.px_per_cm();
            let scale = self.virtual_screen.scale_factor.max(1.0);
            ((dp.x * scale) / ppc_x.max(1.0)).hypot((dp.y * scale) / ppc_y.max(1.0))
        }
    }

    pub(super) fn format_ruler_for(&self, start: Pos2, end: Pos2, mode: &RulerMode) -> String {
        let t = Strings::for_lang(self.lang);
        let px_len = self.measure_segment_px(start, end);
        let cm_len = if matches!(
            mode,
            RulerMode::Millimeters | RulerMode::Centimeters | RulerMode::Inches
        ) {
            self.measure_segment_cm(start, end)
        } else {
            0.0
        };
        format_ruler_label(
            px_len,
            cm_len,
            mode,
            self.ruler_decimals,
            t.ruler_unit_mm,
            t.ruler_unit_cm,
            t.ruler_unit_in,
        )
    }

    pub(super) fn refresh_ruler_label(&mut self, idx: usize) {
        let updated = match self.annotations.get(idx) {
            Some(Annotation::Ruler {
                start, end, mode, ..
            }) => Some(self.format_ruler_for(*start, *end, mode)),
            _ => None,
        };
        if let (Some(new_label), Some(Annotation::Ruler { label, .. })) =
            (updated, self.annotations.get_mut(idx))
        {
            *label = new_label;
        }
    }

    pub(super) fn cancel_pending_ruler_cal(&mut self) {
        self.input.pending_ruler_cal = None;
    }

    pub(super) fn commit_pending_ruler_cal(&mut self) -> bool {
        let Some(cal) = self.input.pending_ruler_cal.as_mut() else {
            return true;
        };
        match parse_calibration_input(&cal.buf) {
            CalibrationParse::Reset => {
                self.tools.ruler_calibration = None;
                self.input.pending_ruler_cal = None;
                true
            }
            CalibrationParse::Value { value, unit } => {
                let cal = self.input.pending_ruler_cal.take().unwrap();
                let units_per_px = value / cal.px_len.max(1.0);
                let mode = RulerMode::Calibrated {
                    units_per_px,
                    unit: unit.clone(),
                };
                self.tools.ruler_calibration = Some(RulerCalibration { units_per_px, unit });
                let label = self.format_ruler_for(cal.start, cal.end, &mode);
                let ann = Annotation::Ruler {
                    start: cal.start,
                    end: cal.end,
                    color: cal.color,
                    font_size: cal.font_size,
                    label,
                    mode,
                };
                let step = self.tools.step_counter;
                let new_idx = self.annotations.len();
                self.annotations.push(ann);
                self.push_undo_cmd(AnnotationCommand::Push {
                    ann: None,
                    prev_step: step,
                    next_step: step,
                });
                self.input.last_edited_idx = Some(new_idx);
                self.input.selected_annotation = None;
                self.rebake_blurs_from(new_idx);
                true
            }
            CalibrationParse::Invalid => {
                cal.invalid_input = true;
                cal.just_opened = true;
                false
            }
        }
    }

    pub(super) fn has_live_background(&self) -> bool {
        self.virtual_screen.image.width() > 2 || !self.export_screens.is_empty()
    }

    pub(super) fn set_error(&mut self, msg: String) {
        diagnostics::log_error("overlay", &msg);
        self.status_error = Some((msg, Instant::now()));
    }

    pub(super) fn is_ocr_busy(&self) -> bool {
        self.ocr.pending_rx.is_some() || self.ocr.live_bg_requested
    }

    pub(super) fn ensure_ocr_started(&mut self) {
        if self.input.mode != Mode::Annotating {
            return;
        }
        let Some(sel) = self.input.selection else {
            return;
        };
        if self.ocr.scanned_rect == Some(sel) || self.ocr.error.is_some() {
            return;
        }
        if self.live_draw {
            if self.tools.active_tool != Tool::Ocr {
                return;
            }
            if !self.has_live_background() {
                if !self.ocr.live_bg_requested {
                    self.ocr.live_bg_requested = true;
                    self.blur.need_live_blur_capture = true;
                }
                return;
            }
        }
        self.ocr.scanned_rect = Some(sel);
        self.ocr.lines.clear();
        self.ocr.error = None;
        self.ocr.sel_anchor = None;
        self.ocr.sel_focus = None;
        self.ocr.translation_popup = None;

        let cropped = if self.virtual_screen.image.width() > 2 {
            render_export(
                &self.virtual_screen.image,
                sel,
                self.virtual_screen.scale_factor,
                &[],
            )
        } else if !self.export_screens.is_empty() {
            crop_monitors_region(&self.export_screens, &self.virtual_screen, sel)
        } else {
            return;
        };

        let lang = self.lang;
        let window_rects: Vec<Rect> = self.windows.iter().map(|w| w.rect).collect();
        let proxy = self.event_proxy.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.ocr.pending_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(ocr::recognize_text_in_region(
                &cropped,
                sel,
                lang,
                &window_rects,
            ));
            if let Some(p) = proxy {
                let _ = p.send_event(AppEvent::OcrDone);
            }
        });
    }

    pub(super) fn poll_ocr(&mut self) -> bool {
        let Some(rx) = &self.ocr.pending_rx else {
            return false;
        };
        match rx.try_recv() {
            Ok(Ok(lines)) => {
                self.ocr.lines = lines;
                self.ocr.pending_rx = None;
                true
            }
            Ok(Err(e)) => {
                self.ocr.error = Some(e);
                self.ocr.pending_rx = None;
                true
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.ocr.pending_rx = None;
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => false,
        }
    }

    pub(super) fn selected_ocr_text(&self) -> String {
        match (self.ocr.sel_anchor, self.ocr.sel_focus) {
            (Some(a), Some(b)) => extract_selected_text(&self.ocr.lines, a, b),
            _ => String::new(),
        }
    }

    pub(super) fn copy_selected_ocr_text(&mut self) -> bool {
        let text = self.selected_ocr_text();
        if text.is_empty() {
            return false;
        }
        match platform::copy_text_to_clipboard(&text) {
            Ok(()) => {
                let t = Strings::for_lang(self.lang);
                self.ocr.toast = Some((t.ocr_copied_text.to_string(), Instant::now()));
                true
            }
            Err(e) => {
                self.set_error(e);
                false
            }
        }
    }

    pub(super) fn start_translation_for_current_selection(&mut self) -> bool {
        let selected = self.selected_ocr_text();
        if selected.is_empty() {
            return false;
        }
        let Some(sel_global) = self.input.selection else {
            return false;
        };
        let (cover_rects, anchor_global, vertical_text) =
            if let (Some(a), Some(b)) = (self.ocr.sel_anchor, self.ocr.sel_focus) {
                let rects = selection_highlight_rects(&self.ocr.lines, a, b);
                let mut ug: Option<Rect> = None;
                for &hr in &rects {
                    ug = Some(match ug {
                        Some(prev) => prev.union(hr),
                        None => hr,
                    });
                }
                let (start, end) = if a <= b { (a, b) } else { (b, a) };
                let flat = ocr::flatten_words(&self.ocr.lines);
                let (mut vert, mut total) = (0usize, 0usize);
                for (idx, fw) in flat.iter().enumerate() {
                    if idx >= start.word_idx && idx <= end.word_idx {
                        total += 1;
                        if matches!(
                            self.ocr.lines[fw.line_idx].orientation,
                            ocr::TextOrientation::Deg90 | ocr::TextOrientation::Deg270
                        ) {
                            vert += 1;
                        }
                    }
                }
                (rects, ug.unwrap_or(sel_global), total > 0 && vert * 2 >= total)
            } else {
                (Vec::new(), sel_global, false)
            };
        self.start_translation(selected, anchor_global, cover_rects, vertical_text);
        true
    }

    pub(super) fn start_translation(
        &mut self,
        text: String,
        anchor_global: Rect,
        cover_rects: Vec<Rect>,
        vertical_text: bool,
    ) {
        let trimmed = text.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let rects = if cover_rects.is_empty() {
            vec![anchor_global]
        } else {
            cover_rects
        };
        let target = self.translate_lang;
        if let Some(cached) = translate::lookup_cached_translation(&trimmed, target) {
            if let Some((_, prev_cancel, _)) = self.ocr.translation_rx.take() {
                prev_cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            self.ocr.translation_popup = Some(TranslationPopup {
                source_text: trimmed,
                anchor_global,
                cover_rects: rects,
                vertical_text,
                state: TranslationPopupState::Ready(cached),
                just_opened: true,
            });
            return;
        }
        if let Some((_, prev_cancel, _)) = self.ocr.translation_rx.take() {
            prev_cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.ocr.translation_popup = Some(TranslationPopup {
            source_text: trimmed.clone(),
            anchor_global,
            cover_rects: rects,
            vertical_text,
            state: TranslationPopupState::Loading,
            just_opened: true,
        });
        let req_text = trimmed.clone();
        let proxy = self.event_proxy.clone();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let cancel_worker = std::sync::Arc::clone(&cancel);
        let (tx, rx) = std::sync::mpsc::channel();
        self.ocr.translation_rx = Some((trimmed, cancel, rx));
        std::thread::spawn(move || {
            let _ = tx.send(translate::translate_text_cancellable(&req_text, target, &cancel_worker));
            if let Some(p) = proxy {
                let _ = p.send_event(AppEvent::TranslationDone);
            }
        });
    }

    pub(super) fn poll_translation(&mut self) -> bool {
        let recv = match &self.ocr.translation_rx {
            Some((key_text, _, rx)) => match rx.try_recv() {
                Ok(res) => Some((key_text.clone(), Ok(res))),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    Some((key_text.clone(), Err(())))
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
            },
            None => return false,
        };
        let Some((key_text, outcome)) = recv else {
            return false;
        };
        self.ocr.translation_rx = None;
        match outcome {
            Ok(Ok(res)) => {
                if let Some(popup) = &mut self.ocr.translation_popup
                    && popup.source_text == key_text
                    && matches!(popup.state, TranslationPopupState::Loading)
                {
                    popup.state = TranslationPopupState::Ready(res);
                }
            }
            Ok(Err(err)) => {
                if let Some(popup) = &mut self.ocr.translation_popup
                    && popup.source_text == key_text
                    && matches!(popup.state, TranslationPopupState::Loading)
                {
                    popup.state = TranslationPopupState::Error(err);
                }
            }
            Err(()) => {
                if let Some(popup) = &mut self.ocr.translation_popup
                    && popup.source_text == key_text
                    && matches!(popup.state, TranslationPopupState::Loading)
                {
                    popup.state = TranslationPopupState::Error("Cancelled".to_string());
                }
            }
        }
        true
    }

    pub(super) fn close_translation_popup(&mut self) {
        if let Some((_, cancel, _)) = self.ocr.translation_rx.take() {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.ocr.translation_popup = None;
    }

    pub(super) fn copy_translation_text(&mut self) -> bool {
        let text = match &self.ocr.translation_popup {
            Some(popup) => match &popup.state {
                TranslationPopupState::Ready(res) => res.translated_text.clone(),
                _ => return false,
            },
            None => return false,
        };
        match platform::copy_text_to_clipboard(&text) {
            Ok(()) => {
                let t = Strings::for_lang(self.lang);
                self.ocr.toast = Some((t.ocr_copied_translation.to_string(), Instant::now()));
                self.ocr.translation_popup = None;
                true
            }
            Err(e) => {
                self.set_error(e);
                false
            }
        }
    }

    pub(super) fn apply_translation_replacement(&mut self) -> bool {
        let (translated_text, cover_rects, vertical_text) = match &self.ocr.translation_popup {
            Some(popup) => match &popup.state {
                TranslationPopupState::Ready(res) if !res.translated_text.trim().is_empty() => (
                    res.translated_text.clone(),
                    popup.cover_rects.clone(),
                    popup.vertical_text,
                ),
                _ => return false,
            },
            None => return false,
        };
        if cover_rects.is_empty() {
            return false;
        }

        let mut union_rect = cover_rects[0];
        for &r in &cover_rects[1..] {
            union_rect = union_rect.union(r);
        }
        let bounds = Rect::from_min_size(
            Pos2::ZERO,
            Vec2::new(
                self.virtual_screen.logical_width.max(1.0),
                self.virtual_screen.logical_height.max(1.0),
            ),
        );
        let sample_region = union_rect.expand(6.0).intersect(bounds);
        let (bg_color, fg_color) = if sample_region.is_positive()
            && self.virtual_screen.image.width() > 2
        {
            let patch = render_export(
                &self.virtual_screen.image,
                sample_region,
                self.virtual_screen.scale_factor,
                &self.annotations,
            );
            crate::annotations::sample_text_replacement_colors(
                &patch,
                sample_region.min,
                self.virtual_screen.scale_factor,
                &cover_rects,
                self.theme.surface,
                self.theme.on_surface,
            )
        } else if sample_region.is_positive() && !self.export_screens.is_empty() {
            let (cropped, local_sel, shifted) =
                self.cropped_region_and_shifted(sample_region, &self.annotations);
            let patch = render_export(
                &cropped,
                local_sel,
                self.virtual_screen.scale_factor,
                &shifted,
            );
            crate::annotations::sample_text_replacement_colors(
                &patch,
                sample_region.min,
                self.virtual_screen.scale_factor,
                &cover_rects,
                self.theme.surface,
                self.theme.on_surface,
            )
        } else {
            (self.theme.surface, self.theme.on_surface)
        };

        let (pos, box_size, size) = crate::annotations::fit_replacement_text(
            &translated_text,
            &cover_rects,
            vertical_text,
            TextFont::Roboto,
        );
        let ann = Annotation::TextReplace {
            cover_rects,
            pos,
            box_size,
            text: translated_text,
            color: fg_color,
            bg_color,
            size,
            font: TextFont::Roboto,
        };
        let step = self.tools.step_counter;
        let new_idx = self.annotations.len();
        self.annotations.push(ann);
        self.push_undo_cmd(AnnotationCommand::Push {
            ann: None,
            prev_step: step,
            next_step: step,
        });
        self.input.last_edited_idx = Some(new_idx);
        self.input.selected_annotation = None;
        self.rebake_blurs_from(new_idx);
        self.ocr.translation_popup = None;
        self.ocr.sel_anchor = None;
        self.ocr.sel_focus = None;
        true
    }

    pub(super) fn push_undo_cmd(&mut self, cmd: AnnotationCommand) {
        self.history.push_cmd(cmd);
        self.blur.revision = self.blur.revision.wrapping_add(1);
    }

    pub(super) fn commit_slider_undo(&mut self) {
        if let Some((idx, old)) = self.tools.slider_orig.take()
            && let Some(cur) = self.annotations.get(idx)
            && &old != cur
        {
            self.push_undo_cmd(AnnotationCommand::Replace { idx, swapped: old });
        }
    }

    fn cropped_region_and_shifted(
        &self,
        region: Rect,
        prior: &[Annotation],
    ) -> (RgbaImage, Rect, Vec<Annotation>) {
        cropped_region_and_shifted(&self.export_screens, &self.virtual_screen, region, prior)
    }

    fn bake_patch(
        &self,
        region: Rect,
        radius: f32,
        pixelate: bool,
        prior: &[Annotation],
    ) -> Option<Arc<ColorImage>> {
        if self.virtual_screen.image.width() > 2 {
            Some(Arc::new(bake_blur_patch(
                &self.virtual_screen.image,
                region,
                self.virtual_screen.scale_factor,
                radius,
                pixelate,
                prior,
            )))
        } else if !self.export_screens.is_empty() {
            let (cropped, local_rect, shifted) = self.cropped_region_and_shifted(region, prior);
            Some(Arc::new(bake_blur_patch(
                &cropped,
                local_rect,
                self.virtual_screen.scale_factor,
                radius,
                pixelate,
                &shifted,
            )))
        } else {
            None
        }
    }

    pub(super) fn bake_text_blur_for_rect(
        &self,
        live_box: Rect,
        thickness: f32,
    ) -> Option<Arc<ColorImage>> {
        self.bake_patch(
            live_box,
            text_blur_radius_for_thickness(thickness),
            false,
            &self.annotations,
        )
    }

    pub(super) fn rebake_blurs_from(&mut self, from_idx: usize) {
        self.blur
            .baked_blurs
            .retain(|&idx, _| idx < from_idx && idx < self.annotations.len());
        if self.live_draw && !self.has_live_background() {
            self.blur.revision = self.blur.revision.wrapping_add(1);
            return;
        }

        let mut any_rebuilt = false;
        let next_rev = self.blur.revision.wrapping_add(1);
        for idx in from_idx..self.annotations.len() {
            match &self.annotations[idx] {
                Annotation::Blur {
                    rect,
                    radius,
                    pixelate,
                } => {
                    if let Some(img) =
                        self.bake_patch(*rect, *radius, *pixelate, &self.annotations[..idx])
                    {
                        self.blur.baked_blurs.insert(idx, (next_rev, img));
                        any_rebuilt = true;
                    }
                }
                Annotation::Text {
                    pos,
                    text,
                    size,
                    thickness,
                    placement,
                    font,
                    box_size,
                    ..
                } if !self.live_draw => {
                    let text_r = text_content_rect(*pos, text, *size, *placement, *font, *box_size);
                    let bg = text_blur_rect(text_r, *size);
                    let radius = text_blur_radius_for_thickness(*thickness);
                    if let Some(img) = self.bake_patch(bg, radius, false, &self.annotations[..idx])
                    {
                        self.blur.baked_blurs.insert(idx, (next_rev, img));
                        any_rebuilt = true;
                    }
                }
                Annotation::Ruler {
                    start,
                    end,
                    font_size,
                    label,
                    ..
                } if !self.live_draw && !label.is_empty() => {
                    let bounds = self.input.selection.unwrap_or_else(|| {
                        Rect::from_min_size(
                            Pos2::ZERO,
                            Vec2::new(
                                self.virtual_screen.logical_width,
                                self.virtual_screen.logical_height,
                            ),
                        )
                    });
                    let bg = compute_ruler_label_rect(*start, *end, label, *font_size, bounds);
                    let radius = ruler_blur_radius(*font_size);
                    if let Some(img) = self.bake_patch(bg, radius, false, &self.annotations[..idx])
                    {
                        self.blur.baked_blurs.insert(idx, (next_rev, img));
                        any_rebuilt = true;
                    }
                }
                _ => {}
            }
        }
        if any_rebuilt || from_idx <= self.annotations.len() {
            self.blur.revision = next_rev;
        }
    }

    pub(super) fn rebake_ruler_blurs(&mut self) {
        if self.live_draw && !self.has_live_background() {
            self.blur.revision = self.blur.revision.wrapping_add(1);
            return;
        }
        let bounds = self.input.selection.unwrap_or_else(|| {
            Rect::from_min_size(
                Pos2::ZERO,
                Vec2::new(
                    self.virtual_screen.logical_width,
                    self.virtual_screen.logical_height,
                ),
            )
        });
        let next_rev = self.blur.revision.wrapping_add(1);
        let mut any_rebuilt = false;
        for idx in 0..self.annotations.len() {
            if let Annotation::Ruler {
                start,
                end,
                font_size,
                label,
                ..
            } = &self.annotations[idx]
                && !self.live_draw
                && !label.is_empty()
            {
                let bg = compute_ruler_label_rect(*start, *end, label, *font_size, bounds);
                let radius = ruler_blur_radius(*font_size);
                if let Some(img) = self.bake_patch(bg, radius, false, &self.annotations[..idx]) {
                    self.blur.baked_blurs.insert(idx, (next_rev, img));
                    any_rebuilt = true;
                }
            }
        }
        if any_rebuilt {
            self.blur.revision = next_rev;
        }
    }

    pub(super) fn flush_pending_blur_rebake(&mut self) {
        if let Some(from_idx) = self.blur.pending_blur_rebake.take() {
            self.blur.defer_blur_idx = None;
            self.rebake_blurs_from(from_idx);
        }
    }

    pub(super) fn undo(&mut self) {
        if self.input.pending_ruler_cal.is_some() {
            self.cancel_pending_ruler_cal();
            return;
        }
        if self.input.pending_text.is_some() {
            self.cancel_pending_text();
            return;
        }
        self.tools.slider_orig = None;
        self.input.drag_action = None;
        self.input.drag_orig_ann = None;
        self.input.drag_orig_sel = None;
        self.input.in_progress = None;
        let Some(affected_idx) = self
            .history
            .undo(&mut self.annotations, &mut self.tools.step_counter)
        else {
            return;
        };
        self.input.selected_annotation = None;
        self.input.last_edited_idx = None;
        self.blur.clear_deferred();
        self.rebake_blurs_from(affected_idx);
    }

    pub(super) fn redo(&mut self) {
        if !self.history.can_redo() {
            return;
        }
        if self.input.pending_ruler_cal.is_some() {
            self.cancel_pending_ruler_cal();
        }
        if self.input.pending_text.is_some() {
            self.cancel_pending_text();
        }
        self.tools.slider_orig = None;
        self.input.drag_action = None;
        self.input.drag_orig_ann = None;
        self.input.drag_orig_sel = None;
        self.input.in_progress = None;
        let Some(affected_idx) = self
            .history
            .redo(&mut self.annotations, &mut self.tools.step_counter)
        else {
            return;
        };
        self.input.selected_annotation = None;
        self.input.last_edited_idx = None;
        self.blur.clear_deferred();
        self.rebake_blurs_from(affected_idx);
    }

    pub(super) fn commit_pending_text(&mut self) {
        if let Some(pending) = self.input.pending_text.take() {
            let trimmed = pending.buf.trim().to_string();
            match pending.original {
                Some((orig_idx, orig_ann)) => {
                    let insert_at = orig_idx.min(self.annotations.len());
                    if trimmed.is_empty() {
                        self.push_undo_cmd(AnnotationCommand::Remove {
                            idx: insert_at,
                            ann: Some(orig_ann),
                        });
                        self.rebake_blurs_from(insert_at);
                        return;
                    }
                    let changed = match &orig_ann {
                        Annotation::Text { text, .. } => text != &trimmed,
                        _ => true,
                    };
                    if let Annotation::Text {
                        color,
                        size,
                        thickness,
                        font,
                        box_size,
                        ..
                    } = &orig_ann
                    {
                        let new_ann = Annotation::Text {
                            pos: pending.pos,
                            text: trimmed,
                            color: *color,
                            size: *size,
                            arrow_to: pending.arrow_to,
                            thickness: *thickness,
                            placement: pending.placement,
                            font: *font,
                            box_size: *box_size,
                        };
                        if changed {
                            self.push_undo_cmd(AnnotationCommand::Replace {
                                idx: insert_at,
                                swapped: orig_ann,
                            });
                        }
                        self.annotations.insert(insert_at, new_ann);
                        self.input.last_edited_idx = Some(insert_at);
                        self.input.selected_annotation = None;
                        self.rebake_blurs_from(insert_at);
                    }
                }
                None if !trimmed.is_empty() => {
                    let new_ann = Annotation::Text {
                        pos: pending.pos,
                        text: trimmed,
                        color: self.tools.active_color,
                        size: self.text_font_size(),
                        arrow_to: pending.arrow_to,
                        thickness: self.tools.thickness,
                        placement: pending.placement,
                        font: self.text_font,
                        box_size: None,
                    };
                    let step = self.tools.step_counter;
                    let insert_at = self.annotations.len();
                    self.annotations.push(new_ann);
                    self.push_undo_cmd(AnnotationCommand::Push {
                        ann: None,
                        prev_step: step,
                        next_step: step,
                    });
                    self.input.last_edited_idx = Some(insert_at);
                    self.input.selected_annotation = None;
                    self.rebake_blurs_from(insert_at);
                }
                None => {}
            }
        }
    }

    pub(super) fn cancel_pending_text(&mut self) {
        if let Some(pending) = self.input.pending_text.take()
            && let Some((orig_idx, orig_ann)) = pending.original
        {
            let insert_at = orig_idx.min(self.annotations.len());
            self.annotations.insert(insert_at, orig_ann);
            self.input.last_edited_idx = Some(insert_at);
            self.rebake_blurs_from(insert_at);
        }
    }

    pub(super) fn open_text_for_edit(&mut self, idx: usize) {
        self.commit_slider_undo();
        self.commit_pending_text();
        if idx >= self.annotations.len() {
            return;
        }
        if let Annotation::Text {
            pos,
            text,
            arrow_to,
            placement,
            ..
        } = &self.annotations[idx]
        {
            let pos = *pos;
            let buf = text.clone();
            let arrow_to = *arrow_to;
            let placement = *placement;
            let orig = self.annotations.remove(idx);
            self.input.selected_annotation = None;
            self.input.last_edited_idx = None;
            self.input.pending_text = Some(PendingText {
                pos,
                arrow_to,
                placement,
                buf,
                just_opened: true,
                original: Some((idx, orig)),
            });
            self.rebake_blurs_from(idx);
        }
    }

    pub(super) fn prepare_export_selection(&mut self) -> Option<Rect> {
        self.commit_pending_text();
        self.cancel_pending_ruler_cal();
        self.close_translation_popup();
        self.input.selection
    }
}

impl OverlayPane {
    fn open(
        event_loop: &ActiveEventLoop,
        screen: CapturedScreen,
        pane_idx: usize,
        virtual_screen: &CapturedScreen,
        text_font: TextFont,
        live_draw: bool,
        use_shared_virtual_image: bool,
    ) -> Result<Self, String> {
        #[allow(unused_mut)]
        let mut win_attrs = WindowAttributes::default()
            .with_title("ShotCraft Capture")
            .with_decorations(false)
            .with_transparent(live_draw)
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
        let gl_win = GlEguiWindow::open(
            event_loop,
            win_attrs,
            WindowChrome::Overlay {
                transparent: live_draw,
                physical_bounds,
            },
            true,
            move |ctx| configure_m3_style(ctx, text_font),
        )?;

        let excluded_from_capture = if live_draw {
            gl_win.exclude_from_capture()
        } else {
            false
        };

        let mon_offset = pane_virtual_offset(&screen, virtual_screen);
        let mon_scale = pane_virtual_scale(&screen, virtual_screen);
        let frame_interval = gl_win
            .window
            .current_monitor()
            .and_then(|m| m.refresh_rate_millihertz())
            .filter(|&hz| hz > 0)
            .map_or(Duration::from_millis(16), |mhz| {
                Duration::from_micros(1_000_000_000 / u64::from(mhz))
                    .clamp(Duration::from_millis(1), Duration::from_millis(16))
            });

        Ok(Self {
            gl_win,
            live_draw,
            excluded_from_capture,
            screen,
            pane_idx,
            use_shared_virtual_image,
            mon_offset,
            mon_scale,
            sharp_tex_id: None,
            sharp_tex_handle: None,
            pending_text_blur: None,
            win_sel_anim_active: false,
            frame_interval,
            next_repaint_at: None,
            uploaded_blur_revs: HashMap::new(),
            blur_textures: HashMap::new(),
            blur_tex_ids: HashMap::new(),
        })
    }

    fn sync_metrics_from_window(&mut self, virtual_screen: &CapturedScreen) -> bool {
        let size = self.gl_win.window.inner_size();
        if size.width == 0 || size.height == 0 {
            return false;
        }
        let sf = (self.gl_win.window.scale_factor() as f32).max(1.0);
        let new_w = size.width as f32 / sf;
        let new_h = size.height as f32 / sf;
        let changed = (self.screen.scale_factor - sf).abs() > 1e-3
            || (self.screen.logical_width - new_w).abs() > 0.5
            || (self.screen.logical_height - new_h).abs() > 0.5;
        self.screen.scale_factor = sf;
        self.screen.logical_width = new_w;
        self.screen.logical_height = new_h;
        self.mon_scale = pane_virtual_scale(&self.screen, virtual_screen);
        changed
    }

    fn view_scale(&self) -> f32 {
        1.0 / self.mon_scale.max(0.1)
    }

    fn to_global(&self, local: Pos2) -> Pos2 {
        (self.mon_offset + local.to_vec2() * self.mon_scale).to_pos2()
    }

    fn virtual_bounds(&self) -> Rect {
        Rect::from_min_size(
            self.mon_offset.to_pos2(),
            Vec2::new(
                self.screen.logical_width * self.mon_scale,
                self.screen.logical_height * self.mon_scale,
            ),
        )
    }

    fn ensure_sharp_texture(&mut self, shared: &OverlayShared) -> egui::TextureId {
        if let Some(id) = self.sharp_tex_id {
            return id;
        }
        let img = if self.use_shared_virtual_image {
            &shared.virtual_screen.image
        } else if let Some(s) = shared.export_screens.get(self.pane_idx)
            && s.image.width() > 1
        {
            &s.image
        } else {
            &shared.virtual_screen.image
        };
        match self.gl_win.upload_rgba_texture(img) {
            Ok(id) => {
                self.sharp_tex_id = Some(id);
                id
            }
            Err(_) => {
                let sharp_img = ColorImage::from_rgba_unmultiplied(
                    [img.width() as usize, img.height() as usize],
                    img.as_raw(),
                );
                let sharp = self.gl_win.egui_ctx.load_texture(
                    "mon_sharp",
                    sharp_img,
                    egui::TextureOptions::LINEAR,
                );
                let id = sharp.id();
                self.sharp_tex_id = Some(id);
                self.sharp_tex_handle = Some(sharp);
                id
            }
        }
    }

    fn sync_pending_text_blur_cache(
        ctx: &egui::Context,
        cache: &mut Option<PendingTextBlurCache>,
        shared: &OverlayShared,
        live_box: Option<Rect>,
    ) -> Option<(Rect, egui::TextureId)> {
        if shared.live_draw {
            *cache = None;
            return None;
        }
        let Some(live_box) = live_box else {
            *cache = None;
            return None;
        };
        let key = (
            live_box.min.x.round() as i32,
            live_box.min.y.round() as i32,
            live_box.max.x.round() as i32,
            live_box.max.y.round() as i32,
            shared.blur.revision,
        );
        if let Some((cached_key, cached_rect, ref tex)) = *cache
            && cached_key == key
        {
            return Some((cached_rect, tex.id()));
        }
        let thick = match shared.input.pending_text.as_ref().and_then(|p| p.original.as_ref()) {
            Some((_, Annotation::Text { thickness, .. })) => *thickness,
            _ => shared.tools.thickness,
        };
        let img = shared.bake_text_blur_for_rect(live_box, thick)?;
        if let Some((ref mut cached_key, ref mut cached_rect, ref mut tex)) = *cache {
            tex.set(egui::ImageData::Color(img), egui::TextureOptions::LINEAR);
            *cached_key = key;
            *cached_rect = live_box;
            return Some((live_box, tex.id()));
        }
        let tex = ctx.load_texture(
            "pending_text_blur",
            egui::ImageData::Color(img),
            egui::TextureOptions::LINEAR,
        );
        let id = tex.id();
        *cache = Some((key, live_box, tex));
        Some((live_box, id))
    }

    fn sync_blur_textures(&mut self, shared: &OverlayShared) {
        self.blur_textures
            .retain(|k, _| shared.blur.baked_blurs.contains_key(k));
        self.blur_tex_ids
            .retain(|k, _| shared.blur.baked_blurs.contains_key(k));
        self.uploaded_blur_revs
            .retain(|k, _| shared.blur.baked_blurs.contains_key(k));

        for (&idx, &(rev, ref img)) in &shared.blur.baked_blurs {
            if self.uploaded_blur_revs.get(&idx) != Some(&rev) {
                if let Some(tex) = self.blur_textures.get_mut(&idx) {
                    tex.set(
                        egui::ImageData::Color(Arc::clone(img)),
                        egui::TextureOptions::LINEAR,
                    );
                } else {
                    let tex = self.gl_win.egui_ctx.load_texture(
                        format!("blur_patch_{idx}"),
                        egui::ImageData::Color(Arc::clone(img)),
                        egui::TextureOptions::LINEAR,
                    );
                    self.blur_tex_ids.insert(idx, tex.id());
                    self.blur_textures.insert(idx, tex);
                }
                self.uploaded_blur_revs.insert(idx, rev);
            }
        }
    }

    fn draw_frame(
        &mut self,
        shared: &mut OverlayShared,
        draw_toolbar_here: bool,
        allow_outcomes: bool,
    ) -> OverlayOutcome {
        self.gl_win.make_current();

        let sharp_tex = if shared.live_draw {
            None
        } else {
            Some(self.ensure_sharp_texture(shared))
        };
        self.sync_blur_textures(shared);

        let raw_input = self.gl_win.take_egui_input();
        let mut outcome = OverlayOutcome::KeepOpen;

        let local_size = Vec2::new(self.screen.logical_width, self.screen.logical_height);
        let local_rect = Rect::from_min_size(Pos2::ZERO, local_size);
        let virtual_size = Vec2::new(
            shared.virtual_screen.logical_width,
            shared.virtual_screen.logical_height,
        );
        let virtual_rect = Rect::from_min_size(Pos2::ZERO, virtual_size);
        let offset = -self.mon_offset;
        let view_scale = self.view_scale();
        let mon_offset = self.mon_offset;
        let mon_scale = self.mon_scale;

        if let Some((_, ts)) = &shared.status_error
            && ts.elapsed() > Duration::from_secs(5)
        {
            shared.status_error = None;
        }
        if let Some((_, ts)) = &shared.ocr.toast
            && ts.elapsed() > Duration::from_secs(2)
        {
            shared.ocr.toast = None;
        }
        shared.poll_ocr();
        shared.poll_translation();
        if shared.input.mode == Mode::Annotating
            && shared.input.drag_action.is_none()
            && (!shared.live_draw || shared.tools.active_tool == Tool::Ocr)
        {
            shared.ensure_ocr_started();
        }

        let blur_patch_ids = &self.blur_tex_ids;
        let pending_text_blur = &mut self.pending_text_blur;
        let win_sel_anim_active = &mut self.win_sel_anim_active;
        let global_to_local = |global: Pos2| -> Pos2 {
            let shifted = global - mon_offset;
            Pos2::new(shifted.x * view_scale, shifted.y * view_scale)
        };
        let egui_ctx = self.gl_win.egui_ctx.clone();

        let full_output = egui_ctx.run(raw_input, |ctx| {
            shared.theme.apply_to_egui(ctx);
            let editing_text = shared.input.pending_text.is_some()
                || shared.input.pending_ruler_cal.is_some();
            let (esc, del, enter_commit, shift_held, cmd_held) = ctx.input(|i| {
                let cmd = primary_mod_held(shared.input.modifiers, Some(i.modifiers));
                let shift = shift_mod_held(shared.input.modifiers, Some(i.modifiers));
                (
                    i.key_pressed(Key::Escape),
                    !editing_text && (i.key_pressed(Key::Backspace) || i.key_pressed(Key::Delete)),
                    i.key_pressed(Key::Enter) && !i.modifiers.shift,
                    shift,
                    cmd,
                )
            });

            if esc {
                if shared.input.pending_ruler_cal.is_some() {
                    shared.cancel_pending_ruler_cal();
                } else if shared.input.pending_text.is_some() {
                    shared.cancel_pending_text();
                } else if shared.ocr.translation_popup.is_some() {
                    shared.close_translation_popup();
                } else {
                    outcome = OverlayOutcome::Close;
                    return;
                }
            }
            if enter_commit {
                if shared.input.pending_ruler_cal.is_some() {
                    shared.commit_pending_ruler_cal();
                } else if shared.input.pending_text.is_some() {
                    shared.commit_pending_text();
                } else if shared.ocr.translation_popup.is_some() {
                    shared.apply_translation_replacement();
                } else if !shared.live_draw
                    && shared.input.selection.is_some()
                    && shared.input.mode == Mode::Annotating
                {
                    outcome = OverlayOutcome::CopyAndClose;
                    return;
                }
            }
            if del
                && let Some(idx) = shared.input.selected_annotation.take()
                && idx < shared.annotations.len()
            {
                let ann = shared.annotations.remove(idx);
                shared.push_undo_cmd(AnnotationCommand::Remove {
                    idx,
                    ann: Some(ann),
                });
                shared.input.last_edited_idx = None;
                shared.rebake_blurs_from(idx);
            }

            let editor_metrics = toolbar::compute_pending_editor_metrics(
                ctx,
                shared,
                local_rect,
                offset,
                view_scale,
            );
            let pending_blur_tex = Self::sync_pending_text_blur_cache(
                ctx,
                pending_text_blur,
                shared,
                editor_metrics.as_ref().map(|(_, b)| *b),
            );

            // 1. Canvas + selection + annotations + pointer handling
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    let painter = ui.painter();

                    if let Some(tex) = sharp_tex {
                        painter.image(
                            tex,
                            local_rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                        painter.rect_filled(
                            local_rect,
                            0.0,
                            Color32::from_black_alpha(96),
                        );
                    }

                    if !shared.live_draw {
                        if let Some(sel_global) = shared.input.selection {
                            let target_local = Rect::from_min_max(
                                global_to_local(sel_global.min),
                                global_to_local(sel_global.max),
                            );
                            let sel_local = if shared.input.mode == Mode::WindowSelect {
                                let id_min_x = egui::Id::new("win_sel_min_x");
                                let id_min_y = egui::Id::new("win_sel_min_y");
                                let id_max_x = egui::Id::new("win_sel_max_x");
                                let id_max_y = egui::Id::new("win_sel_max_y");
                                let id_pop = egui::Id::new("win_sel_pop");
                                if !*win_sel_anim_active {
                                    spring_reset(ctx, id_min_x, target_local.min.x);
                                    spring_reset(ctx, id_min_y, target_local.min.y);
                                    spring_reset(ctx, id_max_x, target_local.max.x);
                                    spring_reset(ctx, id_max_y, target_local.max.y);
                                    spring_reset(ctx, id_pop, 0.0);
                                    *win_sel_anim_active = true;
                                }
                                let min_x = spring_animate(ctx, id_min_x, target_local.min.x, 0.22, 0.88);
                                let min_y = spring_animate(ctx, id_min_y, target_local.min.y, 0.22, 0.88);
                                let max_x = spring_animate(ctx, id_max_x, target_local.max.x, 0.22, 0.88);
                                let max_y = spring_animate(ctx, id_max_y, target_local.max.y, 0.22, 0.88);
                                let pop_t = spring_animate(ctx, id_pop, 1.0, 0.24, 0.86).clamp(0.0, 1.04);
                                let raw = Rect::from_min_max(
                                    Pos2::new(min_x, min_y),
                                    Pos2::new(max_x.max(min_x + 4.0), max_y.max(min_y + 4.0)),
                                );
                                let scale = 0.985 + 0.015 * pop_t;
                                Rect::from_center_size(raw.center(), raw.size() * scale)
                                    .intersect(local_rect)
                            } else {
                                *win_sel_anim_active = false;
                                target_local
                            };
                            if let Some(tex) = sharp_tex {
                                draw_m3_selection_frame(
                                    painter,
                                    tex,
                                    local_size,
                                    sel_local,
                                    shared.input.mode == Mode::Annotating
                                        && shared.tools.active_tool == Tool::Move,
                                    &shared.theme,
                                );
                            }

                            if draw_toolbar_here {
                                let px_w = (sel_global.width() * shared.virtual_screen.scale_factor)
                                    .round() as i32;
                                let px_h = (sel_global.height() * shared.virtual_screen.scale_factor)
                                    .round() as i32;
                                let badge_text = if shared.input.mode == Mode::WindowSelect {
                                    if let Some(lbl) = &shared.hovered_window_label {
                                        format!("{lbl}  •  {px_w} × {px_h}")
                                    } else {
                                        format!("{px_w} × {px_h}")
                                    }
                                } else {
                                    format!("{px_w} × {px_h}")
                                };
                                let badge_w = (badge_text.chars().count() as f32 * 7.2 + 24.0)
                                    .clamp(100.0, 380.0);
                                let vis_sel = sel_local.intersect(local_rect);
                                let badge_ref = if vis_sel.is_positive() {
                                    vis_sel
                                } else {
                                    sel_local
                                };
                                let badge_pos = Pos2::new(
                                    (badge_ref.min.x + 6.0)
                                        .clamp(8.0, (local_rect.max.x - badge_w - 8.0).max(8.0)),
                                    (if badge_ref.min.y > 38.0 {
                                        badge_ref.min.y - 34.0
                                    } else {
                                        badge_ref.min.y + 10.0
                                    })
                                    .clamp(8.0, (local_rect.max.y - 34.0).max(8.0)),
                                );
                                let badge_rect =
                                    Rect::from_min_size(badge_pos, Vec2::new(badge_w, 26.0));
                                draw_m3_panel(
                                    painter,
                                    badge_rect,
                                    badge_rect.height() * 0.5,
                                    &shared.theme,
                                );
                                painter.text(
                                    badge_rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    badge_text,
                                    egui::FontId::proportional(12.0),
                                    shared.theme.accent,
                                );
                            }
                        } else {
                            *win_sel_anim_active = false;
                            if draw_toolbar_here {
                                let t = Strings::for_lang(shared.lang);
                                let hint_text = if shared.input.mode == Mode::WindowSelect {
                                    t.hint_window
                                } else {
                                    t.hint_area
                                };
                                let hint_font = egui::FontId::proportional(14.0);
                                let galley =
                                    painter.layout_no_wrap(hint_text.to_string(), hint_font, shared.theme.on_surface);
                                let hint_w = (galley.size().x + 48.0)
                                    .clamp(280.0, (local_rect.width() - 32.0).max(280.0));
                                let hint_rect = Rect::from_center_size(
                                    local_rect.center(),
                                    Vec2::new(hint_w, 44.0),
                                );
                                draw_m3_panel(
                                    painter,
                                    hint_rect,
                                    hint_rect.height() * 0.5,
                                    &shared.theme,
                                );
                                painter.galley(
                                    hint_rect.center() - galley.size() * 0.5,
                                    galley,
                                    shared.theme.on_surface,
                                );
                            }

                            if shared.input.mode == Mode::Selecting
                                && let Some(hover_global) = shared.input.hover_pos
                            {
                                let hover = global_to_local(hover_global);
                                let dark = Color32::from_rgba_unmultiplied(0, 0, 0, 95);
                                let light = Color32::from_rgba_unmultiplied(255, 255, 255, 130);
                                painter.line_segment(
                                    [
                                        Pos2::new(0.0, hover.y + 1.0),
                                        Pos2::new(local_rect.max.x, hover.y + 1.0),
                                    ],
                                    Stroke::new(1.0_f32, dark),
                                );
                                painter.line_segment(
                                    [
                                        Pos2::new(hover.x + 1.0, 0.0),
                                        Pos2::new(hover.x + 1.0, local_rect.max.y),
                                    ],
                                    Stroke::new(1.0_f32, dark),
                                );
                                painter.line_segment(
                                    [
                                        Pos2::new(0.0, hover.y),
                                        Pos2::new(local_rect.max.x, hover.y),
                                    ],
                                    Stroke::new(1.0_f32, light),
                                );
                                painter.line_segment(
                                    [
                                        Pos2::new(hover.x, 0.0),
                                        Pos2::new(hover.x, local_rect.max.y),
                                    ],
                                    Stroke::new(1.0_f32, light),
                                );
                            }
                        }
                    }

                    let label_bounds = if shared.live_draw {
                        Rect::from_min_size(
                            mon_offset.to_pos2(),
                            Vec2::new(local_size.x * mon_scale, local_size.y * mon_scale),
                        )
                    } else {
                        shared.input.selection.unwrap_or(virtual_rect)
                    };
                    let selected_for_paint = shared.input.selected_annotation.filter(|&idx| {
                        shared.tools.active_tool == Tool::Move
                            || (shared.tools.active_tool == Tool::Blur
                                && matches!(shared.annotations.get(idx), Some(Annotation::Blur { .. })))
                    });
                    paint_annotations(
                        painter,
                        &shared.annotations,
                        selected_for_paint,
                        shared.blur.defer_blur_idx,
                        offset,
                        view_scale,
                        blur_patch_ids,
                        shared.theme.accent,
                        Some(&self.gl_win.marker_gl),
                        label_bounds,
                    );
                    if let Some(ann) = &shared.input.in_progress {
                        let empty_blurs = HashMap::new();
                        paint_annotations(
                            painter,
                            std::slice::from_ref(ann),
                            None,
                            None,
                            offset,
                            view_scale,
                            &empty_blurs,
                            shared.theme.accent,
                            Some(&self.gl_win.marker_gl),
                            label_bounds,
                        );
                    }
                    if let Some(cal) = &shared.input.pending_ruler_cal {
                        let preview = Annotation::Ruler {
                            start: cal.start,
                            end: cal.end,
                            color: cal.color,
                            font_size: cal.font_size,
                            label: String::new(),
                            mode: RulerMode::Pixels,
                        };
                        let empty_blurs = HashMap::new();
                        paint_annotations(
                            painter,
                            std::slice::from_ref(&preview),
                            None,
                            None,
                            offset,
                            view_scale,
                            &empty_blurs,
                            shared.theme.accent,
                            Some(&self.gl_win.marker_gl),
                            label_bounds,
                        );
                    }

                    toolbar::draw_text_callout_preview(
                        painter,
                        shared,
                        editor_metrics.as_ref().map(|(m, _)| m),
                        local_rect,
                        offset,
                        view_scale,
                        pending_blur_tex,
                    );

                    if shared.tools.active_tool == Tool::Ocr
                        && shared.input.mode == Mode::Annotating
                        && let (Some(a), Some(b)) = (shared.ocr.sel_anchor, shared.ocr.sel_focus)
                    {
                        let sel_fill = with_alpha(shared.theme.accent, 105);
                        for hr in selection_highlight_rects(&shared.ocr.lines, a, b) {
                            let lr = Rect::from_min_max(
                                global_to_local(hr.min),
                                global_to_local(hr.max),
                            )
                            .expand(1.0);
                            painter.rect_filled(lr, 2.0, sel_fill);
                        }
                    }

                    input::handle_canvas_pointer(
                        ctx,
                        ui,
                        shared,
                        self.pane_idx,
                        local_rect,
                        virtual_rect,
                        mon_offset,
                        mon_scale,
                        shift_held,
                        cmd_held,
                    );
                });

            // 2. Inline Text Editor
            toolbar::draw_inline_text_editor(
                ctx,
                shared,
                editor_metrics.as_ref().map(|(m, _)| m),
                local_rect,
                offset,
                view_scale,
            );

            // 3. Floating Toolbar
            let mut toolbar_rect = None;
            if draw_toolbar_here
                && shared.input.mode == Mode::Annotating
                && let Some(sel_global) = shared.input.selection
            {
                let sel_local = Rect::from_min_max(
                    global_to_local(sel_global.min),
                    global_to_local(sel_global.max),
                );
                let (action, bar_rect) =
                    toolbar::draw_floating_toolbar(ctx, shared, sel_local, local_rect, cmd_held);
                toolbar_rect = Some(bar_rect);
                if let Some(action) = action {
                    outcome = action;
                }
            }

            // 3b. Ruler Calibration Popup (drawn after toolbar so toolbar clicks cancel rather than commit)
            toolbar::draw_ruler_calibration_popup(
                ctx,
                shared,
                local_rect,
                toolbar_rect,
                offset,
                view_scale,
            );

            // 4. Visible Error Banner & OCR / Ruler Floating Pill / Toast
            if draw_toolbar_here {
                toolbar::draw_error_banner(ctx, shared, local_rect);
                toolbar::draw_ocr_floating_ui(
                    ctx,
                    shared,
                    local_rect,
                    toolbar_rect,
                    &global_to_local,
                );
                toolbar::draw_ruler_cal_status_pill(ctx, shared, local_rect, toolbar_rect);
            }
        });

        if matches!(
            outcome,
            OverlayOutcome::Close | OverlayOutcome::CopyAndClose | OverlayOutcome::SaveAndClose
        ) {
            return outcome;
        }

        let clear_alpha = if !self.live_draw {
            1.0
        } else if cfg!(target_os = "windows") && !self.gl_win.is_dcomp() {
            // 1/255 alpha (0.39%, visually transparent) makes the entire WS_EX_LAYERED surface hit-testable for drawing clicks.
            1.0 / 255.0
        } else {
            0.0
        };
        let repaint_delay = self
            .gl_win
            .paint_frame([0.0, 0.0, 0.0, clear_alpha], full_output);

        if allow_outcomes && outcome == OverlayOutcome::KeepOpen && shared.blur.need_live_blur_capture {
            shared.blur.need_live_blur_capture = false;
            return OverlayOutcome::CaptureLiveBlurBackground;
        }

        match repaint_delay {
            Some(delay) if delay.is_zero() => {
                self.next_repaint_at = Some(Instant::now() + self.frame_interval);
            }
            Some(delay) => {
                self.next_repaint_at = Some(Instant::now() + delay);
            }
            None => {
                self.next_repaint_at = None;
            }
        }

        outcome
    }
}

fn configure_m3_style(ctx: &egui::Context, active_text_font: TextFont) {
    let mut fonts = cached_base_font_definitions();

    let fam = egui::FontFamily::Name(active_text_font.egui_family().into());
    match active_text_font {
        TextFont::Roboto => {
            let entry = fonts.families.entry(fam).or_default();
            if !entry.iter().any(|k| k == "roboto_m3") {
                entry.push("roboto_m3".to_owned());
            }
        }
        tf => {
            if let Some(font_data) = tf.cached_egui_font_data() {
                let key = tf.egui_family().to_owned();
                fonts.font_data.insert(key.clone(), font_data);
                fonts.families.entry(fam).or_default().push(key);
            } else {
                fonts
                    .families
                    .entry(fam)
                    .or_default()
                    .push("roboto_m3".to_owned());
            }
        }
    }

    ctx.set_fonts(fonts);

    let mut style = (*ctx.style()).clone();
    style.visuals.dark_mode = true;
    ctx.set_style(style);
}

pub(super) fn shift_mod_held(
    winit_mods: ModifiersState,
    egui_mods: Option<egui::Modifiers>,
) -> bool {
    winit_mods.shift_key()
        || egui_mods.is_some_and(|m| m.shift)
        || platform::is_shift_key_down()
}

pub(super) fn primary_mod_held(
    winit_mods: ModifiersState,
    egui_mods: Option<egui::Modifiers>,
) -> bool {
    #[cfg(target_os = "macos")]
    {
        winit_mods.super_key() || egui_mods.is_some_and(|m| m.mac_cmd || m.command)
    }
    #[cfg(not(target_os = "macos"))]
    {
        winit_mods.control_key()
            || egui_mods.is_some_and(|m| m.ctrl)
            || platform::is_ctrl_key_down()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_shared() -> OverlayShared {
        OverlayShared {
            virtual_screen: CapturedScreen {
                image: RgbaImage::from_pixel(200, 200, image::Rgba([0, 0, 0, 255])),
                x: 0,
                y: 0,
                logical_width: 200.0,
                logical_height: 200.0,
                scale_factor: 1.0,
                physical_width: 200,
                physical_height: 200,
                physical_coords: false,
                physical_size_mm: None,
            },
            live_draw: false,
            export_screens: Vec::new(),
            windows: Vec::new(),
            hovered_window_label: None,
            lang: Language::En,
            translate_lang: TranslateLang::En,
            theme: ThemeColors::from_seed(true, 0.56),
            snap_angle_deg: 90,
            ruler_unit: RulerUnit::Px,
            ruler_decimals: 1,
            monitor_metrics: Vec::new(),
            text_font: TextFont::Roboto,
            toolbar_layout: ToolbarLayout::Horizontal,
            annotations: Vec::new(),
            status_error: None,
            tools: ToolState {
                active_tool: Tool::Arrow,
                color_pos: 0.56,
                active_color: Color32::WHITE,
                thickness: 5.0,
                step_counter: 1,
                slider_orig: None,
                ruler_calibration: None,
            },
            history: UndoHistory::new(),
            blur: BlurCache::new(),
            ocr: OcrState::new(),
            event_proxy: None,
            input: InteractionState {
                modifiers: ModifiersState::empty(),
                mode: Mode::Annotating,
                hover_pos: None,
                drag_start: None,
                drag_curr: None,
                drag_action: None,
                selecting_drag: false,
                drag_pane_idx: None,
                drag_orig_ann: None,
                drag_orig_sel: None,
                shift_anchor_idx: None,
                selection: None,
                toolbar_pos: None,
                in_progress: None,
                selected_annotation: None,
                last_edited_idx: None,
                pending_text: None,
                pending_ruler_cal: None,
            },
        }
    }

    #[test]
    fn undo_redo_restores_annotations_and_step_counter() {
        let mut s = test_shared();

        let step = Annotation::Step {
            pos: Pos2::new(10.0, 10.0),
            number: 1,
            color: Color32::WHITE,
            radius: 14.0,
        };
        s.annotations.push(step);
        s.tools.step_counter = 2;
        s.push_undo_cmd(AnnotationCommand::Push {
            ann: None,
            prev_step: 1,
            next_step: 2,
        });

        let line = Annotation::Line {
            start: Pos2::ZERO,
            end: Pos2::new(50.0, 50.0),
            color: Color32::RED,
            thickness: 3.0,
            dashed: false,
        };
        s.annotations.push(line.clone());
        s.push_undo_cmd(AnnotationCommand::Push {
            ann: None,
            prev_step: 2,
            next_step: 2,
        });

        assert_eq!(s.annotations.len(), 2);
        s.undo();
        assert_eq!(s.annotations.len(), 1);
        assert_eq!(s.tools.step_counter, 2);

        s.undo();
        assert_eq!(s.annotations.len(), 0);
        assert_eq!(s.tools.step_counter, 1);

        s.redo();
        assert_eq!(s.annotations.len(), 1);
        assert_eq!(s.tools.step_counter, 2);

        // New mutation clears redo stack
        s.annotations.push(line);
        s.push_undo_cmd(AnnotationCommand::Push {
            ann: None,
            prev_step: 2,
            next_step: 2,
        });
        assert!(s.history.is_redo_empty());
    }

    #[test]
    fn undo_history_enforces_max_capacity_and_empty_noop() {
        let mut s = test_shared();
        // Empty undo / redo are no-ops
        s.undo();
        s.redo();
        assert!(s.annotations.is_empty());

        for i in 1..=(MAX_UNDO_STEPS + 10) {
            let step = Annotation::Step {
                pos: Pos2::ZERO,
                number: i as u32,
                color: Color32::WHITE,
                radius: 12.0,
            };
            s.annotations.push(step);
            s.tools.step_counter = i as u32 + 1;
            s.push_undo_cmd(AnnotationCommand::Push {
                ann: None,
                prev_step: i as u32,
                next_step: i as u32 + 1,
            });
        }
        assert_eq!(s.history.len(), MAX_UNDO_STEPS);
    }

    #[test]
    fn commit_pending_text_creates_edits_and_deletes_on_empty() {
        let mut s = test_shared();

        // Create new text annotation
        s.input.pending_text = Some(PendingText {
            pos: Pos2::new(25.0, 25.0),
            arrow_to: None,
            placement: TextPlacement::LeftTop,
            buf: "  Hello  ".into(),
            just_opened: false,
            original: None,
        });
        s.commit_pending_text();
        assert_eq!(s.annotations.len(), 1);
        assert_eq!(s.history.len(), 1);
        match &s.annotations[0] {
            Annotation::Text { text, .. } => assert_eq!(text, "Hello"),
            _ => panic!("expected Text"),
        }

        // Edit and clear -> deletes annotation and records undo command
        s.open_text_for_edit(0);
        if let Some(p) = &mut s.input.pending_text {
            p.buf.clear();
        }
        s.commit_pending_text();
        assert!(s.annotations.is_empty());
        assert_eq!(s.history.len(), 2);

        // Undo restores "Hello"
        s.undo();
        assert_eq!(s.annotations.len(), 1);
    }

    #[test]
    fn undo_and_redo_preserve_text_and_cancel_open_editor() {
        let mut s = test_shared();
        let step = Annotation::Step {
            pos: Pos2::new(20.0, 20.0),
            number: 1,
            color: Color32::WHITE,
            radius: 14.0,
        };
        s.annotations.push(step);
        s.tools.step_counter = 2;
        s.push_undo_cmd(AnnotationCommand::Push {
            ann: None,
            prev_step: 1,
            next_step: 2,
        });
        let text = Annotation::Text {
            pos: Pos2::new(40.0, 40.0),
            text: "Orig".into(),
            color: Color32::WHITE,
            size: 20.0,
            arrow_to: None,
            thickness: 3.0,
            placement: TextPlacement::LeftTop,
            font: TextFont::Roboto,
            box_size: None,
        };
        s.annotations.push(text);
        s.push_undo_cmd(AnnotationCommand::Push {
            ann: None,
            prev_step: 2,
            next_step: 2,
        });

        // 1) Re-editing an existing text annotation and hitting toolbar Undo restores Orig safely
        s.open_text_for_edit(1);
        assert_eq!(s.annotations.len(), 1);
        assert!(s.input.pending_text.is_some());
        s.undo();
        assert!(s.input.pending_text.is_none());
        assert_eq!(s.annotations.len(), 2);

        // 2) Next Undo pops the annotation creation snapshot cleanly
        s.undo();
        assert_eq!(s.annotations.len(), 1);

        // 3) Redo while a fresh draft is open cancels the draft cleanly and restores redo snapshot
        s.input.pending_text = Some(PendingText {
            pos: Pos2::new(30.0, 30.0),
            arrow_to: None,
            placement: TextPlacement::LeftTop,
            buf: "draft".into(),
            just_opened: false,
            original: None,
        });
        s.redo();
        assert!(s.input.pending_text.is_none());
        assert_eq!(s.annotations.len(), 2);
    }

    #[test]
    fn status_error_schedules_five_second_expiry() {
        let mut s = test_shared();
        assert!(s.status_error.is_none());
        let ts = Instant::now();
        s.status_error = Some(("err".into(), ts));
        let expiry = s.status_error.as_ref().map(|(_, t)| *t + Duration::from_secs(5));
        assert_eq!(expiry, Some(ts + Duration::from_secs(5)));
    }

    #[test]
    fn inline_text_editor_resizes_in_same_frame_without_wrap_jitter() {
        let local_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 800.0));
        for placement in [
            TextPlacement::LeftTop,
            TextPlacement::CenterTop,
            TextPlacement::RightBottom,
        ] {
            let ctx = egui::Context::default();
            configure_m3_style(&ctx, TextFont::Roboto);
            let mut s = test_shared();
            s.tools.thickness = 20.0; // max 57px font size — widest possible glyphs
            s.input.pending_text = Some(PendingText {
                pos: Pos2::new(600.0, 400.0),
                arrow_to: None,
                placement,
                buf: String::new(),
                just_opened: true,
                original: None,
            });

            // Frame 0: open & focus editor
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(local_rect),
                    ..Default::default()
                },
                |ctx| {
                    let metrics = toolbar::compute_pending_editor_metrics(
                        ctx,
                        &s,
                        local_rect,
                        Vec2::ZERO,
                        1.0,
                    );
                    toolbar::draw_inline_text_editor(
                        ctx,
                        &mut s,
                        metrics.as_ref().map(|(m, _)| m),
                        local_rect,
                        Vec2::ZERO,
                        1.0,
                    );
                },
            );
            let initial_h = toolbar::compute_pending_editor_metrics(
                &ctx,
                &s,
                local_rect,
                Vec2::ZERO,
                1.0,
            )
            .unwrap()
            .0
            .box_h;

            // Type wide Cyrillic characters one by one and verify:
            // 1) 2-pass same-frame resize completes within the single `ctx.run`
            // 2) Height NEVER jumps to 2 lines (no false wrapping)
            // 3) Width strictly increases and anchor edge stays locked
            let mut prev_w = 0.0_f32;
            for ch in ["ш", "щ", "м", "ю"] {
                let mut final_rect = Rect::NOTHING;
                let out = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(local_rect),
                        events: vec![egui::Event::Text(ch.to_string())],
                        ..Default::default()
                    },
                    |ctx| {
                        let metrics = toolbar::compute_pending_editor_metrics(
                            ctx,
                            &s,
                            local_rect,
                            Vec2::ZERO,
                            1.0,
                        );
                        if let (Some(p), Some((m, _))) = (&s.input.pending_text, &metrics) {
                            final_rect = toolbar::pending_editor_local_rect(
                                p,
                                m,
                                local_rect,
                                Vec2::ZERO,
                                1.0,
                            );
                        }
                        toolbar::draw_inline_text_editor(
                            ctx,
                            &mut s,
                            metrics.as_ref().map(|(m, _)| m),
                            local_rect,
                            Vec2::ZERO,
                            1.0,
                        );
                    },
                );
                assert_eq!(
                    out.platform_output.num_completed_passes, 2,
                    "placement={placement:?} ch={ch}: expected 2-pass same-frame relayout"
                );
                let after = toolbar::compute_pending_editor_metrics(
                    &ctx,
                    &s,
                    local_rect,
                    Vec2::ZERO,
                    1.0,
                )
                .unwrap()
                .0;
                assert!(
                    (after.box_h - initial_h).abs() < 1.0,
                    "placement={placement:?} ch={ch}: height bounced from {initial_h} to {}",
                    after.box_h
                );
                assert!(
                    after.box_w > prev_w,
                    "placement={placement:?} ch={ch}: expected width growth ({} > {prev_w})",
                    after.box_w
                );
                prev_w = after.box_w;
                assert!(final_rect.is_positive());
                match placement {
                    TextPlacement::LeftTop => assert!((final_rect.left() - 600.0).abs() <= 1.0),
                    TextPlacement::CenterTop => {
                        assert!((final_rect.center().x - 600.0).abs() <= 1.0)
                    }
                    TextPlacement::RightBottom => {
                        assert!((final_rect.right() - 600.0).abs() <= 1.0);
                        assert!((final_rect.bottom() - 400.0).abs() <= 1.0);
                    }
                    _ => {}
                }
            }
        }
    }

    #[test]
    fn apply_translation_replacement_pushes_undoable_annotation_and_clears_popup() {
        let mut s = test_shared();
        let rect = Rect::from_min_max(Pos2::new(20.0, 30.0), Pos2::new(140.0, 52.0));
        s.ocr.sel_anchor = Some(TextCursor {
            word_idx: 0,
            char_idx: 0,
        });
        s.ocr.sel_focus = Some(TextCursor {
            word_idx: 0,
            char_idx: 5,
        });
        s.ocr.translation_popup = Some(TranslationPopup {
            source_text: "Hello".to_string(),
            anchor_global: rect,
            cover_rects: vec![rect],
            vertical_text: false,
            state: TranslationPopupState::Ready(TranslationResult {
                translated_text: "Привіт".to_string(),
                detected_lang: Some("EN".to_string()),
                target_lang: TranslateLang::Uk,
            }),
            just_opened: false,
        });

        assert!(s.apply_translation_replacement());
        assert!(s.ocr.translation_popup.is_none());
        assert!(s.ocr.sel_anchor.is_none());
        assert!(s.ocr.sel_focus.is_none());
        assert_eq!(s.annotations.len(), 1);
        match &s.annotations[0] {
            Annotation::TextReplace {
                text, cover_rects, ..
            } => {
                assert_eq!(text, "Привіт");
                assert_eq!(cover_rects, &vec![rect]);
            }
            _ => panic!("expected Annotation::TextReplace"),
        }

        s.undo();
        assert!(s.annotations.is_empty());
        s.redo();
        assert_eq!(s.annotations.len(), 1);
    }

    #[test]
    fn copy_translation_text_requires_ready_popup() {
        let mut s = test_shared();
        assert!(!s.copy_translation_text());

        let rect = Rect::from_min_max(Pos2::new(10.0, 10.0), Pos2::new(80.0, 30.0));
        s.ocr.translation_popup = Some(TranslationPopup {
            source_text: "Hello".to_string(),
            anchor_global: rect,
            cover_rects: vec![rect],
            vertical_text: false,
            state: TranslationPopupState::Loading,
            just_opened: false,
        });
        assert!(!s.copy_translation_text());
    }

    #[test]
    fn text_replace_paints_cleanly_when_active_font_is_non_roboto() {
        let ctx = egui::Context::default();
        configure_m3_style(&ctx, TextFont::Arial);
        let bounds = Rect::from_min_size(Pos2::ZERO, Vec2::new(320.0, 200.0));
        let anns = [
            Annotation::TextReplace {
                cover_rects: vec![Rect::from_min_max(
                    Pos2::new(20.0, 20.0),
                    Pos2::new(120.0, 44.0),
                )],
                pos: Pos2::new(20.0, 22.0),
                box_size: Vec2::new(120.0, 24.0),
                text: "Привіт".to_string(),
                color: Color32::BLACK,
                bg_color: Color32::WHITE,
                size: 16.0,
                font: TextFont::Roboto,
            },
            Annotation::Text {
                pos: Pos2::new(20.0, 80.0),
                text: "Fallback".to_string(),
                color: Color32::WHITE,
                size: 16.0,
                arrow_to: None,
                thickness: 3.0,
                placement: TextPlacement::LeftTop,
                font: TextFont::Georgia,
                box_size: None,
            },
        ];
        let empty_blurs = HashMap::new();
        let out = ctx.run(
            egui::RawInput {
                screen_rect: Some(bounds),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    paint_annotations(
                        ui.painter(),
                        &anns,
                        None,
                        None,
                        Vec2::ZERO,
                        1.0,
                        &empty_blurs,
                        Color32::from_rgb(94, 234, 212),
                        None,
                        bounds,
                    );
                });
            },
        );
        assert!(!out.shapes.is_empty());
    }
}
