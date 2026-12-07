use global_hotkey::hotkey::HotKey;
use global_hotkey::GlobalHotKeyManager;
#[cfg(not(target_os = "windows"))]
use muda::{Menu, MenuItem, PredefinedMenuItem};
#[cfg(not(target_os = "linux"))]
use tray_icon::TrayIconBuilder;
use tray_icon::{Icon, TrayIcon};

use crate::diagnostics;
use crate::settings::{AppSettings, Strings};

pub const ID_CAPTURE_FULL: &str = "capture_full";
pub const ID_CAPTURE_AREA: &str = "capture_area";
pub const ID_CAPTURE_WINDOW: &str = "capture_window";
pub const ID_LIVE_DRAW: &str = "live_draw";
pub const ID_OPEN_FOLDER: &str = "open_folder";
pub const ID_SETTINGS: &str = "settings";
pub const ID_CHECK_UPDATES: &str = "check_updates";
pub const ID_QUIT: &str = "quit";

#[cfg(target_os = "linux")]
thread_local! {
    static LINUX_TRAY: std::cell::RefCell<Option<TrayIcon>> = const { std::cell::RefCell::new(None) };
}

pub struct TrayState {
    #[cfg_attr(target_os = "windows", allow(dead_code))]
    #[cfg(not(target_os = "linux"))]
    pub tray: TrayIcon,
    pub hotkey_manager: Option<GlobalHotKeyManager>,
    pub registered_hotkeys: Vec<HotKey>,
    pub hk_full_id: Option<u32>,
    pub hk_area_id: Option<u32>,
    pub hk_window_id: Option<u32>,
    pub hk_live_draw_id: Option<u32>,
    pub hk_failed: [bool; 4],
}

#[cfg(target_os = "linux")]
impl Drop for TrayState {
    fn drop(&mut self) {
        gtk::glib::MainContext::default().invoke(|| {
            LINUX_TRAY.with(|cell| {
                *cell.borrow_mut() = None;
            });
            gtk::main_quit();
        });
    }
}

impl TrayState {
    pub fn update_menu(
        &mut self,
        settings: &AppSettings,
        available_version: Option<&str>,
    ) -> Result<(), String> {
        #[cfg(target_os = "linux")]
        {
            let settings_clone = settings.clone();
            let ver_clone = available_version.map(str::to_owned);
            gtk::glib::MainContext::default().invoke(move || {
                LINUX_TRAY.with(|cell| {
                    if let Some(tray) = cell.borrow().as_ref()
                        && let Ok(menu) = build_menu(&settings_clone, ver_clone.as_deref())
                    {
                        tray.set_menu(Some(Box::new(menu)));
                    }
                });
            });
        }
        #[cfg(all(not(target_os = "windows"), not(target_os = "linux")))]
        {
            let menu = build_menu(settings, available_version)?;
            self.tray.set_menu(Some(Box::new(menu)));
        }
        #[cfg(target_os = "windows")]
        let _ = (settings, available_version);
        Ok(())
    }

    pub fn suspend_hotkeys(&mut self) {
        if let Some(mgr) = &self.hotkey_manager
            && !self.registered_hotkeys.is_empty()
        {
            let _ = mgr.unregister_all(&self.registered_hotkeys);
            self.registered_hotkeys.clear();
        }
        self.hk_full_id = None;
        self.hk_area_id = None;
        self.hk_window_id = None;
        self.hk_live_draw_id = None;
    }

    pub fn update_hotkeys(&mut self, settings: &AppSettings) {
        if let Some(mgr) = &self.hotkey_manager {
            if !self.registered_hotkeys.is_empty() {
                let _ = mgr.unregister_all(&self.registered_hotkeys);
                self.registered_hotkeys.clear();
            }
            let (registered, ids, failed) = register_hotkeys(mgr, settings);
            self.registered_hotkeys = registered;
            self.hk_full_id = ids[0];
            self.hk_area_id = ids[1];
            self.hk_window_id = ids[2];
            self.hk_live_draw_id = ids[3];
            self.hk_failed = failed;
        }
    }
}

fn register_hotkeys(
    mgr: &GlobalHotKeyManager,
    settings: &AppSettings,
) -> (Vec<HotKey>, [Option<u32>; 4], [bool; 4]) {
    let specs = [
        settings.hk_fullscreen.to_hotkey(),
        settings.hk_area.to_hotkey(),
        settings.hk_window.to_hotkey(),
        settings.hk_live_draw.to_hotkey(),
    ];
    let mut registered = Vec::with_capacity(4);
    let mut ids = [None; 4];
    let mut failed = [false; 4];
    for (idx, hk) in specs.into_iter().enumerate() {
        if let Err(e) = mgr.register(hk) {
            failed[idx] = true;
            diagnostics::log_error(
                "tray.hotkey",
                &format!("Could not register hotkey {}: {e}", hk.id()),
            );
        } else {
            ids[idx] = Some(hk.id());
            registered.push(hk);
        }
    }
    (registered, ids, failed)
}

pub fn build_tray(
    settings: &AppSettings,
    available_version: Option<&str>,
) -> Result<TrayState, String> {
    let icon = make_shotcraft_icon()?;
    #[cfg(target_os = "linux")]
    {
        let settings_clone = settings.clone();
        let ver_clone = available_version.map(str::to_owned);
        let (tx, rx) = std::sync::mpsc::sync_channel::<Result<(), String>>(1);
        std::thread::Builder::new()
            .name("shotcraft-gtk".to_string())
            .spawn(move || {
                if let Err(e) = gtk::init() {
                    let _ = tx.send(Err(format!("GTK initialization failed: {e}")));
                    return;
                }
                let res = (|| -> Result<TrayIcon, String> {
                    let menu = build_menu(&settings_clone, ver_clone.as_deref())?;
                    tray_icon::TrayIconBuilder::new()
                        .with_tooltip("ShotCraft")
                        .with_icon(icon)
                        .with_menu(Box::new(menu))
                        .with_menu_on_left_click(true)
                        .build()
                        .map_err(|e| format!("Failed to create tray icon: {e}"))
                })();
                match res {
                    Ok(tray) => {
                        LINUX_TRAY.with(|cell| {
                            *cell.borrow_mut() = Some(tray);
                        });
                        let _ = tx.send(Ok(()));
                        gtk::main();
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e));
                    }
                }
            })
            .map_err(|e| format!("Failed to spawn GTK thread: {e}"))?;

        rx.recv()
            .map_err(|_| "GTK tray thread exited unexpectedly".to_string())??;
    }

    #[cfg(not(target_os = "linux"))]
    let tray = {
        #[allow(unused_mut)]
        let mut tray_builder = TrayIconBuilder::new()
            .with_tooltip("ShotCraft")
            .with_icon(icon);
        #[cfg(not(target_os = "windows"))]
        {
            let menu = build_menu(settings, available_version)?;
            tray_builder = tray_builder
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(true);
        }
        #[cfg(target_os = "windows")]
        {
            let _ = available_version;
            tray_builder = tray_builder.with_menu_on_left_click(false);
        }
        #[cfg(target_os = "macos")]
        {
            tray_builder = tray_builder.with_icon_as_template(true);
        }
        tray_builder
            .build()
            .map_err(|e| format!("Failed to create tray icon: {e}"))?
    };

    let mut registered_hotkeys = Vec::new();
    let mut ids = [None; 4];
    let mut failed = [true; 4];
    let hotkey_manager = match GlobalHotKeyManager::new() {
        Ok(mgr) => {
            let (reg, reg_ids, reg_failed) = register_hotkeys(&mgr, settings);
            registered_hotkeys = reg;
            ids = reg_ids;
            failed = reg_failed;
            Some(mgr)
        }
        Err(e) => {
            #[cfg(target_os = "linux")]
            diagnostics::log_error(
                "tray.hotkey",
                &format!(
                    "Global hotkeys unavailable (Wayland requires X11/XWayland; tray menu remains active): {e}"
                ),
            );
            #[cfg(not(target_os = "linux"))]
            diagnostics::log_error(
                "tray.hotkey",
                &format!("GlobalHotKeyManager unavailable: {e}"),
            );
            None
        }
    };

    Ok(TrayState {
        #[cfg(not(target_os = "linux"))]
        tray,
        hotkey_manager,
        registered_hotkeys,
        hk_full_id: ids[0],
        hk_area_id: ids[1],
        hk_window_id: ids[2],
        hk_live_draw_id: ids[3],
        hk_failed: failed,
    })
}

pub fn format_update_menu_label(t: &Strings, available_version: Option<&str>) -> String {
    match available_version {
        Some(ver) => format!("{} (v{ver})", t.menu_update_available),
        None => t.menu_check_updates.to_string(),
    }
}

#[cfg(not(target_os = "windows"))]
fn build_menu(settings: &AppSettings, available_version: Option<&str>) -> Result<Menu, String> {
    let menu = Menu::new();
    let t = Strings::for_lang(settings.language);

    let item_full = MenuItem::with_id(
        ID_CAPTURE_FULL,
        t.menu_full,
        true,
        Some(settings.hk_fullscreen.to_accelerator()),
    );
    let item_area = MenuItem::with_id(
        ID_CAPTURE_AREA,
        t.menu_area,
        true,
        Some(settings.hk_area.to_accelerator()),
    );
    let item_win = MenuItem::with_id(
        ID_CAPTURE_WINDOW,
        t.menu_window,
        true,
        Some(settings.hk_window.to_accelerator()),
    );
    let item_live_draw = MenuItem::with_id(
        ID_LIVE_DRAW,
        t.menu_live_draw,
        true,
        Some(settings.hk_live_draw.to_accelerator()),
    );
    let item_open = MenuItem::with_id(ID_OPEN_FOLDER, t.menu_open_folder, true, None);
    let item_settings = MenuItem::with_id(ID_SETTINGS, t.menu_settings, true, None);
    let update_label = format_update_menu_label(t, available_version);
    let item_updates = MenuItem::with_id(ID_CHECK_UPDATES, update_label, true, None);
    let item_quit = MenuItem::with_id(ID_QUIT, t.menu_quit, true, None);

    menu.append(&item_full).map_err(|e| e.to_string())?;
    menu.append(&item_area).map_err(|e| e.to_string())?;
    menu.append(&item_win).map_err(|e| e.to_string())?;
    menu.append(&item_live_draw).map_err(|e| e.to_string())?;
    menu.append(&PredefinedMenuItem::separator())
        .map_err(|e| e.to_string())?;
    menu.append(&item_open).map_err(|e| e.to_string())?;
    menu.append(&item_settings).map_err(|e| e.to_string())?;
    menu.append(&item_updates).map_err(|e| e.to_string())?;
    menu.append(&PredefinedMenuItem::separator())
        .map_err(|e| e.to_string())?;
    menu.append(&item_quit).map_err(|e| e.to_string())?;

    Ok(menu)
}

#[cfg(not(target_os = "macos"))]
fn sdf_rounded_box(px: f32, py: f32, cx: f32, cy: f32, hx: f32, hy: f32, r: f32) -> f32 {
    let qx = (px - cx).abs() - (hx - r);
    let qy = (py - cy).abs() - (hy - r);
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

fn sdf_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let pax = px - ax;
    let pay = py - ay;
    let bax = bx - ax;
    let bay = by - ay;
    let len_sq = (bax * bax + bay * bay).max(1e-6);
    let h = ((pax * bax + pay * bay) / len_sq).clamp(0.0, 1.0);
    let dx = pax - bax * h;
    let dy = pay - bay * h;
    (dx * dx + dy * dy).sqrt()
}

fn blend_over(dst: &mut [u8; 4], src_rgb: [u8; 3], cov: f32) {
    let a = cov.clamp(0.0, 1.0);
    if a <= 0.001 {
        return;
    }
    let da = dst[3] as f32 / 255.0;
    let out_a = a + da * (1.0 - a);
    if out_a <= 1e-5 {
        return;
    }
    for i in 0..3 {
        let sc = src_rgb[i] as f32;
        let dc = dst[i] as f32;
        let out_c = (sc * a + dc * da * (1.0 - a)) / out_a;
        dst[i] = out_c.round().clamp(0.0, 255.0) as u8;
    }
    dst[3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
}

/// Generate a crisp 32x32 anti-aliased tray icon (64x64 SDF supersampled + 2x2 box downsampled).
pub(crate) fn make_shotcraft_icon_rgba() -> (Vec<u8>, u32) {
    const OUT_SIZE: usize = 32;
    const SS: usize = 64;

    #[cfg(target_os = "macos")]
    let fg_rgb: [u8; 3] = [0, 0, 0];
    #[cfg(not(target_os = "macos"))]
    let fg_rgb: [u8; 3] = [94, 234, 212];

    let mut hi = vec![[0u8; 4]; SS * SS];
    for sy in 0..SS {
        for sx in 0..SS {
            let px = (sx as f32 + 0.5) * 0.5; // [0..32] logical space
            let py = (sy as f32 + 0.5) * 0.5;
            let mut px_col = [0u8; 4];

            #[cfg(not(target_os = "macos"))]
            {
                let bg_d = sdf_rounded_box(px, py, 16.0, 16.0, 15.0, 15.0, 6.2);
                let bg_cov = (0.5 - bg_d).clamp(0.0, 1.0);
                blend_over(&mut px_col, [15, 22, 38], bg_cov);
            }

            // Rounded viewfinder corner brackets
            let brackets = [
                ((4.2, 10.0), (4.2, 4.2), (10.0, 4.2)),
                ((22.0, 4.2), (27.8, 4.2), (27.8, 10.0)),
                ((4.2, 22.0), (4.2, 27.8), (10.0, 27.8)),
                ((22.0, 27.8), (27.8, 27.8), (27.8, 22.0)),
            ];
            let mut fg_d = f32::INFINITY;
            for (a, b, c) in brackets {
                fg_d = fg_d.min(sdf_segment(px, py, a.0, a.1, b.0, b.1) - 1.15);
                fg_d = fg_d.min(sdf_segment(px, py, b.0, b.1, c.0, c.1) - 1.15);
            }

            // Clean rounded "S" (left)
            let s_segs = [
                ((14.2, 11.2), (9.8, 11.2)),
                ((9.8, 11.2), (9.8, 15.8)),
                ((9.8, 15.8), (14.2, 15.8)),
                ((14.2, 15.8), (14.2, 20.8)),
                ((14.2, 20.8), (9.8, 20.8)),
            ];
            for (a, b) in s_segs {
                fg_d = fg_d.min(sdf_segment(px, py, a.0, a.1, b.0, b.1) - 1.15);
            }

            // Clean rounded "C" (right)
            let c_segs = [
                ((22.2, 11.2), (17.8, 11.2)),
                ((17.8, 11.2), (17.8, 20.8)),
                ((17.8, 20.8), (22.2, 20.8)),
            ];
            for (a, b) in c_segs {
                fg_d = fg_d.min(sdf_segment(px, py, a.0, a.1, b.0, b.1) - 1.15);
            }

            let fg_cov = (0.45 - fg_d).clamp(0.0, 1.0);
            blend_over(&mut px_col, fg_rgb, fg_cov);
            hi[sy * SS + sx] = px_col;
        }
    }

    let mut rgba = Vec::with_capacity(OUT_SIZE * OUT_SIZE * 4);
    for y in 0..OUT_SIZE {
        for x in 0..OUT_SIZE {
            let mut sum = [0u32; 4];
            for dy in 0..2 {
                for dx in 0..2 {
                    let s = hi[(y * 2 + dy) * SS + (x * 2 + dx)];
                    for c in 0..4 {
                        sum[c] += u32::from(s[c]);
                    }
                }
            }
            for s in sum {
                rgba.push(((s + 2) / 4) as u8);
            }
        }
    }
    (rgba, OUT_SIZE as u32)
}

fn make_shotcraft_icon() -> Result<Icon, String> {
    let (rgba, size) = make_shotcraft_icon_rgba();
    Icon::from_rgba(rgba, size, size).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Language;

    #[test]
    fn tray_icon_rgba_has_valid_dimensions_and_opaque_monogram() {
        let (rgba, size) = make_shotcraft_icon_rgba();
        assert_eq!(size, 32);
        assert_eq!(rgba.len(), 32 * 32 * 4);
        let opaque = rgba.as_chunks::<4>().0.iter().filter(|px| px[3] == 255).count();
        assert!(opaque >= 60);
        // Outer corner pixel must be transparent
        assert_eq!(rgba[3], 0);
    }

    #[test]
    fn update_menu_label_reflects_available_version() {
        let t = Strings::for_lang(Language::En);
        assert_eq!(format_update_menu_label(t, None), t.menu_check_updates);
        let with_ver = format_update_menu_label(t, Some("0.7.0"));
        assert!(with_ver.contains("0.7.0") && with_ver.contains(t.menu_update_available));
    }
}
