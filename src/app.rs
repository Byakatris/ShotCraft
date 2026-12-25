use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use global_hotkey::{GlobalHotKeyEvent, HotKeyState};
use muda::MenuEvent;
use tray_icon::TrayIconEvent;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::window::WindowId;

use crate::annotations::{render_export, Annotation};
use crate::capture::{
    capture_all_monitors, capture_primary_screen, composite_monitors_metadata,
    list_monitors_as_blank_screens, list_windows_on_screen, CapturedScreen,
};
use crate::diagnostics;
use crate::export::{copy_to_clipboard, copy_to_clipboard_async, reserve_save_slot, save_to_dir_async, spawn_background_export};
use crate::material::ThemeColors;
use crate::overlay::{CaptureFlashWindow, OverlayConfig, OverlayOutcome, OverlayWindow};
use crate::platform;
use crate::settings::{AppSettings, Strings};
use crate::settings_ui::{SettingsOutcome, SettingsWindow};
use crate::tray::{self, build_tray, TrayState};
use crate::tray_menu::{TrayMenuAction, TrayMenuOutcome, TrayMenuWindow};
use crate::updater;

pub enum AppEvent {
    Menu(MenuEvent),
    Tray(TrayIconEvent),
    HotKey(GlobalHotKeyEvent),
    FolderPicked(Option<PathBuf>),
    UpdateCheckFinished {
        result: Result<updater::UpdateCheckResult, String>,
        manual: bool,
    },
    OcrDone,
    TranslationDone,
    UpdateDownloadProgress {
        version: String,
        progress: f32,
    },
    UpdateInstallFinished(Result<updater::InstallAction, String>),
    TriggerUpdateCheck,
    TriggerUpdateInstall,
    OpenSettings,
    ResetSaveDirToDesktop,
}

#[derive(Clone, Copy)]
enum PendingCaptureKind {
    Fullscreen { copy: bool, save: bool },
    Area,
    Window,
    LiveBlurRefresh,
}

struct PendingLiveCapture {
    kind: PendingCaptureKind,
    annotations: Vec<Annotation>,
    step_counter: u32,
    live_virt: Option<CapturedScreen>,
    ready_at: Instant,
}

pub(crate) fn remap_live_annotations(
    anns: &mut [Annotation],
    live_virt: &CapturedScreen,
    screen: &CapturedScreen,
) {
    if anns.is_empty() {
        return;
    }
    if live_virt.physical_coords && screen.physical_coords {
        let scale_ratio = live_virt.scale_factor / screen.scale_factor.max(0.1);
        let shift_x = (live_virt.x - screen.x) as f32 / screen.scale_factor.max(0.1);
        let shift_y = (live_virt.y - screen.y) as f32 / screen.scale_factor.max(0.1);
        for ann in anns {
            if (scale_ratio - 1.0).abs() > 1e-3 {
                ann.scale_coords(scale_ratio);
            }
            ann.translate(egui::Vec2::new(shift_x, shift_y));
        }
    } else {
        let delta = egui::Vec2::new(
            (live_virt.x - screen.x) as f32,
            (live_virt.y - screen.y) as f32,
        );
        for ann in anns {
            ann.translate(delta);
        }
    }
}

pub(crate) fn should_ignore_background_update(state: &updater::UpdateState, manual: bool) -> bool {
    !manual
        && matches!(
            state,
            updater::UpdateState::Downloading { .. } | updater::UpdateState::Installed(_)
        )
}

pub struct ShotCraftApp {
    settings: AppSettings,
    event_proxy: EventLoopProxy<AppEvent>,
    tray: Option<TrayState>,
    overlay: Option<OverlayWindow>,
    flash: Option<CaptureFlashWindow>,
    settings_win: Option<SettingsWindow>,
    tray_menu: Option<TrayMenuWindow>,
    tray_menu_closed_at: Option<Instant>,
    pending_tray_capture: Option<(PendingCaptureKind, Instant)>,
    pending_live_capture: Option<PendingLiveCapture>,
    update_state: updater::UpdateState,
    available_release: Option<updater::ReleaseInfo>,
    next_auto_update_check: Option<Instant>,
    hotkeys_suspended: bool,
}

impl ShotCraftApp {
    pub fn new(event_proxy: EventLoopProxy<AppEvent>) -> Self {
        Self {
            settings: AppSettings::load(),
            event_proxy,
            tray: None,
            overlay: None,
            flash: None,
            settings_win: None,
            tray_menu: None,
            tray_menu_closed_at: None,
            pending_tray_capture: None,
            pending_live_capture: None,
            update_state: updater::UpdateState::Idle,
            available_release: None,
            next_auto_update_check: None,
            hotkeys_suspended: false,
        }
    }

    fn available_version(&self) -> Option<&str> {
        self.available_release.as_ref().map(|r| r.version.as_str())
    }

    fn report_capture_error(&self, err: &str) {
        let t = Strings::for_lang(self.settings.language);
        #[cfg(target_os = "macos")]
        {
            diagnostics::show_action_error_dialog(
                "capture.permission",
                t.screen_recording_title,
                t.screen_recording_body,
                err,
                t.screen_recording_open_settings,
                t.update_close,
                || {
                    platform::open_url(
                        "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
                    );
                },
            );
        }
        #[cfg(not(target_os = "macos"))]
        {
            diagnostics::notify_error("ShotCraft", &format!("{}: {err}", t.err_capture_failed));
        }
    }

    fn report_save_error(&self, err: &str, fallback_img: Option<Arc<image::RgbaImage>>) {
        let t = Strings::for_lang(self.settings.language);
        let proxy = self.event_proxy.clone();
        let fmt = self.settings.export_format;
        let quality = self.settings.jpeg_quality;
        let tmpl = self.settings.filename_template.clone();
        let err_prefix = t.err_save_failed;
        diagnostics::show_action_error_dialog(
            "export.save",
            t.save_failed_title,
            t.save_failed_body,
            err,
            t.save_use_desktop,
            t.update_close,
            move || {
                let desktop = crate::settings::default_desktop_dir();
                if let Some(img) = fallback_img
                    && let Err(e2) = save_to_dir_async(img, &desktop, fmt, quality, &tmpl)
                {
                    diagnostics::notify_error("ShotCraft", &format!("{err_prefix}: {e2}"));
                }
                let _ = proxy.send_event(AppEvent::ResetSaveDirToDesktop);
            },
        );
    }

    fn sync_update_state(&mut self, state: updater::UpdateState) {
        self.update_state = state.clone();
        if let Some(settings_win) = &mut self.settings_win {
            settings_win.set_update_state(state);
        }
    }

    fn refresh_tray_menu(&mut self) {
        let ver = self.available_version().map(str::to_owned);
        if let Some(tray) = &mut self.tray
            && let Err(e) = tray.update_menu(&self.settings, ver.as_deref())
        {
            diagnostics::log_error("tray.menu", &e);
        }
    }

    fn refresh_tray_hotkeys(&mut self) {
        self.hotkeys_suspended = false;
        self.refresh_tray_menu();
        if let Some(tray) = &mut self.tray {
            tray.update_hotkeys(&self.settings);
            let failed = tray.hk_failed;
            if let Some(win) = &mut self.settings_win {
                win.set_hotkey_failures(failed);
            }
        }
    }

    fn sync_hotkey_suspension(&mut self) {
        let should_suspend = self
            .settings_win
            .as_ref()
            .is_some_and(SettingsWindow::is_recording_hotkey);
        if should_suspend && !self.hotkeys_suspended {
            if let Some(tray) = &mut self.tray {
                tray.suspend_hotkeys();
                self.hotkeys_suspended = true;
            }
        } else if !should_suspend && self.hotkeys_suspended {
            self.hotkeys_suspended = false;
            if let Some(tray) = &mut self.tray {
                tray.update_hotkeys(&self.settings);
                if let Some(win) = &mut self.settings_win {
                    win.set_hotkey_failures(tray.hk_failed);
                }
            }
        }
    }

    fn spawn_update_check(&mut self, manual: bool) {
        if matches!(
            self.update_state,
            updater::UpdateState::Checking | updater::UpdateState::Downloading { .. }
        ) {
            return;
        }
        self.sync_update_state(updater::UpdateState::Checking);
        let cached_etag = if manual {
            None
        } else {
            self.settings.update_etag.clone()
        };
        let proxy = self.event_proxy.clone();
        std::thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                updater::check_for_updates(cached_etag.as_deref()).map_err(String::from)
            }))
            .unwrap_or_else(|_| Err("Update check worker panicked".to_string()));
            let _ = proxy.send_event(AppEvent::UpdateCheckFinished { result, manual });
        });
    }

    fn spawn_update_install(&mut self) {
        if matches!(self.update_state, updater::UpdateState::Downloading { .. }) {
            return;
        }
        let Some(info) = self.available_release.clone() else {
            self.spawn_update_check(true);
            return;
        };
        let version = info.version.clone();
        self.sync_update_state(updater::UpdateState::Downloading {
            version: version.clone(),
            progress: 0.0,
        });
        let proxy = self.event_proxy.clone();
        std::thread::spawn(move || {
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                updater::download_and_install(&info, |downloaded, total| {
                    let progress = total
                        .filter(|&t| t > 0)
                        .map_or(0.0, |t| (downloaded as f32 / t as f32).clamp(0.0, 1.0));
                    let _ = proxy.send_event(AppEvent::UpdateDownloadProgress {
                        version: version.clone(),
                        progress,
                    });
                })
                .map_err(String::from)
            }))
            .unwrap_or_else(|_| Err("Update install worker panicked".to_string()));
            let _ = proxy.send_event(AppEvent::UpdateInstallFinished(res));
        });
    }

    fn schedule_live_draw_capture(&mut self, kind: PendingCaptureKind) -> bool {
        let is_live = self.overlay.as_ref().is_some_and(OverlayWindow::is_live_draw);
        if !is_live {
            return false;
        }
        self.save_overlay_tool_prefs();

        let all_excluded = self
            .overlay
            .as_ref()
            .is_some_and(OverlayWindow::all_excluded_from_capture);

        if matches!(kind, PendingCaptureKind::LiveBlurRefresh) {
            if let Some(ov) = self.overlay.as_ref() {
                if !all_excluded {
                    ov.hide_all();
                }
                let delay = if all_excluded {
                    Duration::ZERO
                } else {
                    Duration::from_millis(90)
                };
                self.pending_live_capture = Some(PendingLiveCapture {
                    kind,
                    annotations: Vec::new(),
                    step_counter: 1,
                    live_virt: None,
                    ready_at: Instant::now() + delay,
                });
                return true;
            }
            return false;
        }

        if let Some(ov) = self.overlay.as_mut() {
            let (annotations, step_counter, live_virt) = ov.take_live_draw_state();
            ov.hide_all();
            let delay = if all_excluded {
                Duration::ZERO
            } else {
                Duration::from_millis(90)
            };
            self.pending_live_capture = Some(PendingLiveCapture {
                kind,
                annotations,
                step_counter,
                live_virt: Some(live_virt),
                ready_at: Instant::now() + delay,
            });
        }
        self.overlay = None;
        true
    }

    fn dismiss_tray_menu(&mut self) -> bool {
        if let Some(menu) = self.tray_menu.take() {
            self.tray_menu_closed_at = Some(Instant::now());
            menu.is_excluded_from_capture()
        } else {
            true
        }
    }

    fn capture_instant_fullscreen(&mut self, event_loop: &ActiveEventLoop) {
        self.dismiss_tray_menu();
        if self.pending_live_capture.is_some() {
            return;
        }
        if self.schedule_live_draw_capture(PendingCaptureKind::Fullscreen {
            copy: true,
            save: true,
        }) {
            return;
        }
        if self.overlay.is_some() {
            return;
        }
        self.finish_fullscreen_capture(event_loop, None, true, true);
    }

    fn finish_fullscreen_capture(
        &mut self,
        event_loop: &ActiveEventLoop,
        live_state: Option<(Vec<Annotation>, CapturedScreen)>,
        do_copy: bool,
        do_save: bool,
    ) {
        let t = Strings::for_lang(self.settings.language);
        match capture_primary_screen() {
            Ok(mut screen) => {
                let mut clean_bg: Option<Arc<image::RgbaImage>> = None;
                let screen_img = if let Some((mut anns, live_virt)) = live_state
                    && !anns.is_empty()
                {
                    let bg = Arc::new(std::mem::replace(
                        &mut screen.image,
                        image::RgbaImage::new(1, 1),
                    ));
                    remap_live_annotations(&mut anns, &live_virt, &screen);
                    let sel = egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::Vec2::new(screen.logical_width, screen.logical_height),
                    );
                    let rendered = render_export(&bg, sel, screen.scale_factor, &anns);
                    clean_bg = Some(bg);
                    Arc::new(rendered)
                } else {
                    Arc::new(std::mem::replace(
                        &mut screen.image,
                        image::RgbaImage::new(1, 1),
                    ))
                };

                if do_copy {
                    copy_to_clipboard_async(Arc::clone(&screen_img), t.err_copy_failed);
                }
                let mut saved_ok = false;
                if do_save {
                    match save_to_dir_async(
                        Arc::clone(&screen_img),
                        &self.settings.save_dir,
                        self.settings.export_format,
                        self.settings.jpeg_quality,
                        &self.settings.filename_template,
                    ) {
                        Ok(path) => {
                            saved_ok = true;
                            println!("Fullscreen saved: {}", path.display());
                        }
                        Err(e) => {
                            self.report_save_error(&e, Some(Arc::clone(&screen_img)));
                        }
                    }
                }
                let badge = match (do_copy, saved_ok) {
                    (true, true) => Some(t.flash_copied_saved.to_string()),
                    (true, false) => Some(t.flash_copied.to_string()),
                    (false, true) => Some(t.flash_saved.to_string()),
                    (false, false) => None,
                };
                let theme = ThemeColors::from_seed(
                    self.settings.dark_mode,
                    self.settings.accent_color_pos,
                );
                match CaptureFlashWindow::open(
                    event_loop,
                    &screen,
                    &screen_img,
                    clean_bg.as_ref(),
                    theme,
                    badge,
                ) {
                    Ok(win) => self.flash = Some(win),
                    Err(e) => diagnostics::log_error("CaptureFlashWindow::open", &e),
                }
            }
            Err(e) => {
                self.report_capture_error(&e);
            }
        }
    }

    fn overlay_config(
        &self,
        screens: Vec<CapturedScreen>,
        windows: Vec<crate::capture::WindowCandidate>,
        window_select_mode: bool,
        live_draw: bool,
        initial_annotations: Vec<Annotation>,
        initial_step_counter: u32,
    ) -> OverlayConfig {
        let theme = ThemeColors::from_seed(
            self.settings.dark_mode,
            self.settings.accent_color_pos,
        );
        OverlayConfig {
            screens,
            windows,
            window_select_mode,
            live_draw,
            lang: self.settings.language,
            translate_lang: self.settings.translate_lang,
            theme,
            initial_color_pos: self.settings.draw_color_pos,
            initial_thickness: self.settings.draw_thickness,
            snap_angle_deg: self.settings.snap_angle_deg,
            ruler_unit: self.settings.ruler_unit,
            ruler_decimals: self.settings.ruler_decimals,
            text_font: self.settings.text_font,
            toolbar_layout: self.settings.toolbar_layout,
            initial_tool: self.settings.last_tool,
            initial_annotations,
            initial_step_counter,
            event_proxy: self.event_proxy.clone(),
        }
    }

    fn start_overlay_capture(&mut self, event_loop: &ActiveEventLoop, window_select_mode: bool) {
        if self.pending_live_capture.is_some() {
            return;
        }
        let kind = if window_select_mode {
            PendingCaptureKind::Window
        } else {
            PendingCaptureKind::Area
        };
        if self.schedule_live_draw_capture(kind) {
            return;
        }
        if self.overlay.is_some() {
            return;
        }
        self.open_overlay_capture(event_loop, window_select_mode, Vec::new(), 1);
    }

    fn open_overlay_capture(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_select_mode: bool,
        initial_anns: Vec<Annotation>,
        initial_step: u32,
    ) {
        match capture_all_monitors() {
            Ok(screens) => {
                let virt = composite_monitors_metadata(&screens);
                let windows = list_windows_on_screen(&virt);
                let cfg = self.overlay_config(
                    screens,
                    windows,
                    window_select_mode,
                    false,
                    initial_anns,
                    initial_step,
                );
                match OverlayWindow::open(event_loop, cfg) {
                    Ok(win) => self.overlay = Some(win),
                    Err(e) => diagnostics::notify_error("ShotCraft", &e),
                }
            }
            Err(e) => {
                self.report_capture_error(&e);
            }
        }
    }

    fn save_overlay_tool_prefs(&mut self) {
        if let Some(overlay) = &self.overlay {
            let new_color = overlay.color_pos();
            let new_thick = overlay.thickness();
            let new_tool = overlay.active_tool();
            if (self.settings.draw_color_pos - new_color).abs() > 1e-4
                || (self.settings.draw_thickness - new_thick).abs() > 1e-4
                || self.settings.last_tool != new_tool
            {
                self.settings.draw_color_pos = new_color;
                self.settings.draw_thickness = new_thick;
                self.settings.last_tool = new_tool;
                self.settings.save();
            }
        }
    }

    fn start_live_draw(&mut self, event_loop: &ActiveEventLoop) {
        if self.pending_live_capture.is_some() {
            return;
        }
        if let Some(overlay) = &self.overlay {
            if overlay.is_live_draw() {
                self.save_overlay_tool_prefs();
                self.overlay = None;
            }
            return;
        }
        match list_monitors_as_blank_screens() {
            Ok(screens) => {
                let cfg = self.overlay_config(screens, Vec::new(), false, true, Vec::new(), 1);
                match OverlayWindow::open(event_loop, cfg) {
                    Ok(win) => self.overlay = Some(win),
                    Err(e) => diagnostics::notify_error("ShotCraft", &e),
                }
            }
            Err(e) => diagnostics::notify_error("ShotCraft", &e),
        }
    }

    fn open_settings(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(win) = &self.settings_win {
            win.focus();
            return;
        }
        match SettingsWindow::open(
            event_loop,
            self.settings.language,
            self.settings.export_format,
            self.settings.dark_mode,
            self.settings.accent_color_pos,
            self.event_proxy.clone(),
            self.update_state.clone(),
        ) {
            Ok(mut win) => {
                if let Some(tray) = &self.tray {
                    win.set_hotkey_failures(tray.hk_failed);
                }
                self.settings_win = Some(win);
            }
            Err(e) => diagnostics::notify_error("ShotCraft", &e),
        }
    }

    fn execute_tray_action(
        &mut self,
        event_loop: &ActiveEventLoop,
        action: TrayMenuAction,
        menu_excluded_from_capture: bool,
    ) {
        let delay = if menu_excluded_from_capture {
            Duration::ZERO
        } else {
            Duration::from_millis(60)
        };

        if matches!(
            action,
            TrayMenuAction::CaptureFull
                | TrayMenuAction::CaptureArea
                | TrayMenuAction::CaptureWindow
        ) && self.overlay.as_ref().is_some_and(|o| !o.is_live_draw())
        {
            self.save_overlay_tool_prefs();
            self.overlay = None;
        }

        match action {
            TrayMenuAction::CaptureFull => {
                self.pending_tray_capture = Some((
                    PendingCaptureKind::Fullscreen {
                        copy: true,
                        save: true,
                    },
                    Instant::now() + delay,
                ));
            }
            TrayMenuAction::CaptureArea => {
                self.pending_tray_capture =
                    Some((PendingCaptureKind::Area, Instant::now() + delay));
            }
            TrayMenuAction::CaptureWindow => {
                self.pending_tray_capture =
                    Some((PendingCaptureKind::Window, Instant::now() + delay));
            }
            TrayMenuAction::LiveDraw => self.start_live_draw(event_loop),
            TrayMenuAction::OpenFolder => platform::open_folder(&self.settings.save_dir),
            TrayMenuAction::Settings => self.open_settings(event_loop),
            TrayMenuAction::CheckUpdates => {
                if self.available_release.is_some() {
                    self.spawn_update_install();
                } else {
                    self.spawn_update_check(true);
                }
            }
            TrayMenuAction::Quit => {
                if let Some(win) = &mut self.settings_win {
                    win.flush_pending_saves(&mut self.settings);
                }
                self.save_overlay_tool_prefs();
                event_loop.exit();
            }
        }
    }
}

impl ApplicationHandler<AppEvent> for ShotCraftApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        event_loop.set_control_flow(ControlFlow::Wait);
        if self.tray.is_none() {
            self.next_auto_update_check = Some(Instant::now() + Duration::from_secs(12));
            match build_tray(&self.settings, self.available_version()) {
                Ok(state) => {
                    if let Some(win) = &mut self.settings_win {
                        win.set_hotkey_failures(state.hk_failed);
                    }
                    if !platform::is_wayland_session() && state.hk_failed.iter().any(|&f| f) {
                        let t = Strings::for_lang(self.settings.language);
                        let labels = [t.hk_full, t.hk_area, t.hk_window, t.hk_live_draw];
                        let failed_names: Vec<&str> = state
                            .hk_failed
                            .iter()
                            .enumerate()
                            .filter_map(|(i, &failed)| failed.then_some(labels[i]))
                            .collect();
                        let detail = failed_names.join(", ");
                        let proxy = self.event_proxy.clone();
                        diagnostics::show_action_error_dialog(
                            "hotkeys.startup",
                            t.hotkey_startup_conflict_title,
                            t.hotkey_startup_conflict_body,
                            &detail,
                            t.hotkey_open_settings,
                            t.update_close,
                            move || {
                                let _ = proxy.send_event(AppEvent::OpenSettings);
                            },
                        );
                    }
                    self.tray = Some(state);
                }
                Err(e) => {
                    diagnostics::notify_error("ShotCraft Tray Error", &e);
                    event_loop.exit();
                }
            }
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: AppEvent) {
        match event {
            AppEvent::FolderPicked(dir) => {
                if let Some(settings_win) = &mut self.settings_win {
                    settings_win.on_folder_picked(dir, &mut self.settings);
                } else if let Some(d) = dir {
                    self.settings.save_dir = d;
                    self.settings.save();
                }
            }
            AppEvent::TriggerUpdateCheck => {
                self.spawn_update_check(true);
            }
            AppEvent::TriggerUpdateInstall => {
                self.spawn_update_install();
            }
            AppEvent::OpenSettings => {
                self.open_settings(event_loop);
            }
            AppEvent::ResetSaveDirToDesktop => {
                self.settings.save_dir = crate::settings::default_desktop_dir();
                self.settings.save();
                if let Some(win) = &self.settings_win {
                    win.focus();
                }
            }
            AppEvent::UpdateDownloadProgress { version, progress } => {
                if matches!(self.update_state, updater::UpdateState::Downloading { .. }) {
                    self.sync_update_state(updater::UpdateState::Downloading { version, progress });
                }
            }
            AppEvent::UpdateCheckFinished { result, manual } => {
                if should_ignore_background_update(&self.update_state, manual) {
                    return;
                }
                let t = Strings::for_lang(self.settings.language);
                match result {
                    Ok(updater::UpdateCheckResult::NotModified) => {
                        if let Some(info) = self.available_release.clone() {
                            self.sync_update_state(updater::UpdateState::Available(info));
                        } else if matches!(self.update_state, updater::UpdateState::Checking) {
                            self.sync_update_state(updater::UpdateState::UpToDate);
                        }
                    }
                    Ok(updater::UpdateCheckResult::Available { info, .. }) => {
                        diagnostics::log_info(
                            "updater",
                            &format!("Update available: v{}", info.version),
                        );
                        self.available_release = Some(info.clone());
                        self.sync_update_state(updater::UpdateState::Available(info.clone()));
                        self.refresh_tray_menu();
                        if manual {
                            if self.settings_win.is_none() {
                                self.open_settings(event_loop);
                            }
                        } else if self.settings.last_notified_version.as_deref()
                            != Some(info.version.as_str())
                        {
                            self.settings.last_notified_version = Some(info.version.clone());
                            self.settings.save();
                            let title = format!("{} v{}", t.update_notify_title, info.version);
                            let proxy = self.event_proxy.clone();
                            diagnostics::show_action_info_dialog(
                                "updater.available",
                                &title,
                                t.update_notify_body,
                                t.update_install,
                                t.update_later,
                                move || {
                                    let _ = proxy.send_event(AppEvent::TriggerUpdateInstall);
                                },
                            );
                        }
                    }
                    Ok(updater::UpdateCheckResult::UpToDate { etag }) => {
                        if etag.is_some() && etag != self.settings.update_etag {
                            self.settings.update_etag = etag;
                            self.settings.save();
                        }
                        self.available_release = None;
                        self.sync_update_state(updater::UpdateState::UpToDate);
                        self.refresh_tray_menu();
                        if manual && self.settings_win.is_none() {
                            diagnostics::notify_info(
                                "ShotCraft",
                                &format!("v{} — {}", env!("CARGO_PKG_VERSION"), t.update_up_to_date),
                            );
                        }
                    }
                    Err(err) => {
                        diagnostics::log_error("updater.check", &err);
                        if manual {
                            self.sync_update_state(updater::UpdateState::Failed(err.clone()));
                            if let Some(win) = &self.settings_win {
                                win.focus();
                            } else {
                                diagnostics::show_update_failed_dialog(
                                    t.update_failed_title,
                                    t.update_failed_body,
                                    &err,
                                    t.update_open_github,
                                    t.update_close,
                                    updater::RELEASES_PAGE_URL,
                                );
                            }
                        } else if matches!(self.update_state, updater::UpdateState::Checking) {
                            self.sync_update_state(updater::UpdateState::Idle);
                        }
                    }
                }
            }
            AppEvent::UpdateInstallFinished(result) => match result {
                Ok(updater::InstallAction::ExitToComplete(ver)) => {
                    diagnostics::log_info(
                        "updater",
                        &format!("Applying v{ver} update and restarting"),
                    );
                    self.sync_update_state(updater::UpdateState::Installed(ver));
                    if let Some(win) = &mut self.settings_win {
                        win.flush_pending_saves(&mut self.settings);
                    }
                    self.save_overlay_tool_prefs();
                    self.overlay = None;
                    self.settings_win = None;
                    event_loop.exit();
                }
                Ok(updater::InstallAction::OpenedManual(ver)) => {
                    diagnostics::log_info(
                        "updater",
                        &format!("Opened installer for v{ver}"),
                    );
                    self.sync_update_state(updater::UpdateState::OpenedManual(ver));
                }
                Err(err) => {
                    let t = Strings::for_lang(self.settings.language);
                    let url = self
                        .available_release
                        .as_ref()
                        .map_or(updater::RELEASES_PAGE_URL, |r| r.html_url.as_str())
                        .to_string();
                    self.sync_update_state(updater::UpdateState::Failed(err.clone()));
                    if let Some(win) = &self.settings_win {
                        win.focus();
                    } else {
                        diagnostics::show_update_failed_dialog(
                            t.update_failed_title,
                            t.update_failed_body,
                            &err,
                            t.update_open_github,
                            t.update_close,
                            &url,
                        );
                    }
                }
            },
            AppEvent::OcrDone => {
                if let Some(overlay) = &mut self.overlay {
                    overlay.poll_ocr_and_redraw();
                }
            }
            AppEvent::TranslationDone => {
                if let Some(overlay) = &mut self.overlay {
                    overlay.poll_translation_and_redraw();
                }
            }
            AppEvent::Menu(ev) => {
                let action = match ev.id.0.as_str() {
                    tray::ID_CAPTURE_FULL => Some(TrayMenuAction::CaptureFull),
                    tray::ID_CAPTURE_AREA => Some(TrayMenuAction::CaptureArea),
                    tray::ID_CAPTURE_WINDOW => Some(TrayMenuAction::CaptureWindow),
                    tray::ID_LIVE_DRAW => Some(TrayMenuAction::LiveDraw),
                    tray::ID_OPEN_FOLDER => Some(TrayMenuAction::OpenFolder),
                    tray::ID_SETTINGS => Some(TrayMenuAction::Settings),
                    tray::ID_CHECK_UPDATES => Some(TrayMenuAction::CheckUpdates),
                    tray::ID_QUIT => Some(TrayMenuAction::Quit),
                    _ => None,
                };
                if let Some(action) = action {
                    self.execute_tray_action(event_loop, action, true);
                }
            }
            AppEvent::Tray(ev) => {
                #[cfg(target_os = "windows")]
                if let TrayIconEvent::Click {
                    button,
                    button_state: tray_icon::MouseButtonState::Up,
                    position,
                    rect,
                    ..
                } = ev
                    && matches!(
                        button,
                        tray_icon::MouseButton::Left | tray_icon::MouseButton::Right
                    )
                {
                    if self.tray_menu.is_some() {
                        self.tray_menu = None;
                        self.tray_menu_closed_at = Some(Instant::now());
                    } else if self
                        .tray_menu_closed_at
                        .is_some_and(|t| t.elapsed() < Duration::from_millis(220))
                    {
                    } else {
                        let anchor = if rect.size.width > 0 && rect.size.height > 0 {
                            (
                                (rect.position.x + rect.size.width as f64 * 0.5).round() as i32,
                                (rect.position.y + rect.size.height as f64 * 0.5).round() as i32,
                            )
                        } else {
                            (position.x.round() as i32, position.y.round() as i32)
                        };
                        let avail_ver = self.available_version().map(str::to_owned);
                        match TrayMenuWindow::open(
                            event_loop,
                            anchor,
                            &self.settings,
                            avail_ver.as_deref(),
                        ) {
                            Ok(win) => self.tray_menu = Some(win),
                            Err(e) => diagnostics::log_error("tray_menu.open", &e),
                        }
                    }
                }
                #[cfg(not(target_os = "windows"))]
                let _ = ev;
            }
            AppEvent::HotKey(ev) => {
                let Some(tray) = &self.tray else { return };
                if ev.state == HotKeyState::Pressed {
                    let id = Some(ev.id);
                    let hk_full = tray.hk_full_id;
                    let hk_area = tray.hk_area_id;
                    let hk_win = tray.hk_window_id;
                    let hk_live = tray.hk_live_draw_id;
                    if id == hk_full {
                        let excluded = self.dismiss_tray_menu();
                        if excluded {
                            self.capture_instant_fullscreen(event_loop);
                        } else {
                            self.pending_tray_capture = Some((
                                PendingCaptureKind::Fullscreen {
                                    copy: true,
                                    save: true,
                                },
                                Instant::now() + Duration::from_millis(60),
                            ));
                        }
                    } else if id == hk_area {
                        let excluded = self.dismiss_tray_menu();
                        if excluded {
                            self.start_overlay_capture(event_loop, false);
                        } else {
                            self.pending_tray_capture = Some((
                                PendingCaptureKind::Area,
                                Instant::now() + Duration::from_millis(60),
                            ));
                        }
                    } else if id == hk_win {
                        let excluded = self.dismiss_tray_menu();
                        if excluded {
                            self.start_overlay_capture(event_loop, true);
                        } else {
                            self.pending_tray_capture = Some((
                                PendingCaptureKind::Window,
                                Instant::now() + Duration::from_millis(60),
                            ));
                        }
                    } else if id == hk_live {
                        self.dismiss_tray_menu();
                        self.start_live_draw(event_loop);
                    }
                }
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if let Some((kind, ready_at)) = self.pending_tray_capture {
            if Instant::now() >= ready_at {
                self.pending_tray_capture = None;
                match kind {
                    PendingCaptureKind::Fullscreen { .. } => {
                        self.capture_instant_fullscreen(event_loop);
                    }
                    PendingCaptureKind::Area => self.start_overlay_capture(event_loop, false),
                    PendingCaptureKind::Window => self.start_overlay_capture(event_loop, true),
                    PendingCaptureKind::LiveBlurRefresh => {}
                }
            } else {
                event_loop.set_control_flow(ControlFlow::WaitUntil(ready_at));
                return;
            }
        }

        if let Some(ready_at) = self.pending_live_capture.as_ref().map(|p| p.ready_at) {
            if Instant::now() >= ready_at {
                if let Some(pending) = self.pending_live_capture.take() {
                    match pending.kind {
                        PendingCaptureKind::Fullscreen { copy, save } => {
                            let live_state = pending
                                .live_virt
                                .map(|virt| (pending.annotations, virt));
                            self.finish_fullscreen_capture(event_loop, live_state, copy, save);
                        }
                        PendingCaptureKind::Area => {
                            self.open_overlay_capture(
                                event_loop,
                                false,
                                pending.annotations,
                                pending.step_counter,
                            );
                        }
                        PendingCaptureKind::Window => {
                            self.open_overlay_capture(
                                event_loop,
                                true,
                                pending.annotations,
                                pending.step_counter,
                            );
                        }
                        PendingCaptureKind::LiveBlurRefresh => {
                            if self.overlay.is_some() {
                                let t = Strings::for_lang(self.settings.language);
                                match capture_all_monitors() {
                                    Ok(screens) => {
                                        let virt = composite_monitors_metadata(&screens);
                                        let windows = list_windows_on_screen(&virt);
                                        if let Some(ov) = &mut self.overlay {
                                            ov.set_live_background(screens, windows);
                                            if !ov.all_excluded_from_capture() {
                                                ov.show_all();
                                            }
                                        }
                                    }
                                    Err(e) => {
                                        let msg = format!("{}: {e}", t.err_capture_failed);
                                        if let Some(ov) = &mut self.overlay {
                                            ov.on_live_background_failed(msg.clone());
                                            if !ov.all_excluded_from_capture() {
                                                ov.show_all();
                                            }
                                        }
                                        diagnostics::notify_error("ShotCraft", &msg);
                                    }
                                }
                            }
                        }
                    }
                }
            } else {
                event_loop.set_control_flow(ControlFlow::WaitUntil(ready_at));
                return;
            }
        }

        let mut wake_until: Option<Instant> = None;
        let now = Instant::now();
        if let Some(overlay) = &mut self.overlay
            && let Some(ov_wake) = overlay.next_wakeup_at()
        {
            let next_tick = if now >= ov_wake {
                overlay.on_wakeup_tick(now);
                overlay.next_wakeup_at()
            } else {
                Some(ov_wake)
            };
            if let Some(t) = next_tick {
                wake_until = Some(t);
            }
        }
        if let Some(settings_win) = &mut self.settings_win
            && let Some(warn_expiry) = settings_win.next_wakeup_at()
        {
            let next_tick = if now >= warn_expiry {
                settings_win.on_wakeup_tick();
                settings_win.next_wakeup_at()
            } else {
                Some(warn_expiry)
            };
            if let Some(t) = next_tick {
                wake_until = Some(wake_until.map_or(t, |w| w.min(t)));
            }
        }
        if let Some(check_at) = self.next_auto_update_check {
            if now >= check_at {
                if self.overlay.is_some() {
                    self.next_auto_update_check = Some(now + Duration::from_secs(60));
                } else {
                    self.next_auto_update_check = Some(now + Duration::from_secs(6 * 60 * 60));
                    self.spawn_update_check(false);
                }
            }
            if let Some(t) = self.next_auto_update_check {
                wake_until = Some(wake_until.map_or(t, |w| w.min(t)));
            }
        }
        if let Some(tray_menu) = &mut self.tray_menu
            && let Some(menu_wake) = tray_menu.next_wakeup_at()
        {
            let next_tick = if now >= menu_wake {
                tray_menu.on_wakeup_tick();
                tray_menu.next_wakeup_at()
            } else {
                Some(menu_wake)
            };
            if let Some(t) = next_tick {
                wake_until = Some(wake_until.map_or(t, |w| w.min(t)));
            }
        }
        if let Some(flash) = &mut self.flash
            && let Some(flash_wake) = flash.next_wakeup_at()
        {
            let next_tick = if now >= flash_wake {
                flash.on_wakeup_tick(now);
                flash.next_wakeup_at()
            } else {
                Some(flash_wake)
            };
            if let Some(t) = next_tick {
                wake_until = Some(wake_until.map_or(t, |w| w.min(t)));
            }
        }
        if let Some(deadline) = wake_until {
            event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        if let Some(tray_menu) = &mut self.tray_menu
            && tray_menu.window_id() == window_id
        {
            match tray_menu.handle_window_event(&event) {
                TrayMenuOutcome::KeepOpen => {}
                TrayMenuOutcome::Close => {
                    self.tray_menu = None;
                    self.tray_menu_closed_at = Some(Instant::now());
                }
                TrayMenuOutcome::Action(action) => {
                    let excluded = tray_menu.is_excluded_from_capture();
                    self.tray_menu = None;
                    self.tray_menu_closed_at = Some(Instant::now());
                    self.execute_tray_action(event_loop, action, excluded);
                }
            }
            return;
        }

        if let Some(flash) = &mut self.flash
            && flash.window_id() == window_id
        {
            if flash.handle_window_event(&event) {
                self.flash = None;
            }
            return;
        }

        if let Some(overlay) = &mut self.overlay
            && overlay.has_window_id(window_id)
        {
            match overlay.handle_window_event(window_id, &event) {
                OverlayOutcome::KeepOpen => {}
                OverlayOutcome::Close => {
                    self.pending_live_capture = None;
                    self.save_overlay_tool_prefs();
                    self.overlay = None;
                }
                OverlayOutcome::CopyAndClose => {
                    self.pending_live_capture = None;
                    self.save_overlay_tool_prefs();
                    if let Some(mut ov) = self.overlay.take() {
                        ov.hide_all();
                        let job = ov.take_export_job();
                        drop(ov);
                        if let Some(job) = job {
                            spawn_background_export(move || {
                                let img = job.render();
                                if let Err(e) = copy_to_clipboard(&img) {
                                    let prefix = Strings::for_lang(job.lang).err_copy_failed;
                                    diagnostics::notify_error("ShotCraft", &format!("{prefix}: {e}"));
                                }
                            });
                        }
                    }
                }
                OverlayOutcome::SaveAndClose => {
                    let staged_res = reserve_save_slot(
                        &self.settings.save_dir,
                        self.settings.export_format,
                        self.settings.jpeg_quality,
                        &self.settings.filename_template,
                    );
                    match staged_res {
                        Ok(staged) => {
                            println!("Saved screenshot: {}", staged.final_path().display());
                            self.pending_live_capture = None;
                            self.save_overlay_tool_prefs();
                            if let Some(mut ov) = self.overlay.take() {
                                ov.hide_all();
                                let job = ov.take_export_job();
                                drop(ov);
                                if let Some(job) = job {
                                    spawn_background_export(move || {
                                        let img = job.render();
                                        if let Err(e) = staged.finish_with_image(&img) {
                                            let prefix = Strings::for_lang(job.lang).err_save_failed;
                                            diagnostics::notify_error(
                                                "ShotCraft Save Failed",
                                                &format!("{prefix}: {e}"),
                                            );
                                        }
                                    });
                                }
                            }
                        }
                        Err(e) => {
                            let fallback_img = if let Some(mut ov) = self.overlay.take() {
                                ov.hide_all();
                                let job = ov.take_export_job();
                                drop(ov);
                                job.map(|j| Arc::new(j.render()))
                            } else {
                                None
                            };
                            self.pending_live_capture = None;
                            self.save_overlay_tool_prefs();
                            self.report_save_error(&e, fallback_img);
                        }
                    }
                }
                OverlayOutcome::LiveCopy => {
                    self.schedule_live_draw_capture(PendingCaptureKind::Fullscreen {
                        copy: true,
                        save: false,
                    });
                }
                OverlayOutcome::LiveSave => {
                    self.schedule_live_draw_capture(PendingCaptureKind::Fullscreen {
                        copy: false,
                        save: true,
                    });
                }
                OverlayOutcome::CaptureLiveBlurBackground => {
                    self.schedule_live_draw_capture(PendingCaptureKind::LiveBlurRefresh);
                }
            }
            return;
        }

        if let Some(settings_win) = &mut self.settings_win
            && settings_win.window_id() == window_id
        {
            match settings_win.handle_window_event(&event, &mut self.settings) {
                SettingsOutcome::KeepOpen | SettingsOutcome::PrefsChanged => {}
                SettingsOutcome::TrayMenuChanged => self.refresh_tray_menu(),
                SettingsOutcome::HotkeysChanged => self.refresh_tray_hotkeys(),
                SettingsOutcome::Close => {
                    self.settings_win = None;
                }
            }
            self.sync_hotkey_suspension();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbaImage;

    #[test]
    fn remap_live_annotations_scales_and_translates_across_dpi() {
        let live_virt = CapturedScreen {
            image: RgbaImage::new(1, 1),
            x: 0,
            y: 0,
            logical_width: 2880.0,
            logical_height: 1080.0,
            scale_factor: 2.0,
            physical_width: 5760,
            physical_height: 2160,
            physical_coords: true,
            physical_size_mm: None,
        };
        let screen = CapturedScreen {
            image: RgbaImage::new(1, 1),
            x: 3840,
            y: 0,
            logical_width: 1920.0,
            logical_height: 1080.0,
            scale_factor: 1.0,
            physical_width: 1920,
            physical_height: 1080,
            physical_coords: true,
            physical_size_mm: None,
        };
        let mut anns = vec![Annotation::Line {
            start: egui::Pos2::new(2000.0, 100.0),
            end: egui::Pos2::new(2100.0, 200.0),
            color: egui::Color32::RED,
            thickness: 3.0,
            dashed: false,
        }];
        remap_live_annotations(&mut anns, &live_virt, &screen);
        match &anns[0] {
            Annotation::Line {
                start,
                end,
                thickness,
                ..
            } => {
                assert!((start.x - 160.0).abs() < 0.01);
                assert!((start.y - 200.0).abs() < 0.01);
                assert!((end.x - 360.0).abs() < 0.01);
                assert!((thickness - 6.0).abs() < 0.01);
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn background_update_check_never_clobbers_active_download() {
        assert!(should_ignore_background_update(
            &updater::UpdateState::Downloading {
                version: "0.7.0".into(),
                progress: 0.4,
            },
            false
        ));
        assert!(should_ignore_background_update(
            &updater::UpdateState::Installed("0.7.0".into()),
            false
        ));
        assert!(!should_ignore_background_update(
            &updater::UpdateState::Downloading {
                version: "0.7.0".into(),
                progress: 0.4,
            },
            true
        ));
        assert!(!should_ignore_background_update(
            &updater::UpdateState::Idle,
            false
        ));
    }
}
