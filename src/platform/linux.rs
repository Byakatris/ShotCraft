use std::fs;
use std::path::PathBuf;

use image::RgbaImage;
use raw_window_handle::RawWindowHandle;

use crate::capture::{CapturedScreen, WindowCandidate};

fn desktop_autostart_path() -> Option<PathBuf> {
    dirs::config_dir().map(|c| c.join("autostart").join("shotcraft.desktop"))
}

pub(super) fn is_launch_at_startup() -> bool {
    desktop_autostart_path().is_some_and(|p| p.exists())
}

pub(super) fn set_launch_at_startup(enabled: bool) -> Result<(), String> {
    let Some(path) = desktop_autostart_path() else {
        return Err("Config directory unavailable".to_string());
    };
    if enabled {
        let exe = std::env::current_exe()
            .map_err(|e| format!("Failed to locate executable: {e}"))?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let escaped_exec = exe
            .to_string_lossy()
            .replace('"', "\\\"")
            .replace('%', "%%");
        let content = format!(
            "[Desktop Entry]\nType=Application\nName=ShotCraft\nExec=\"{escaped_exec}\"\nX-GNOME-Autostart-enabled=true\n"
        );
        fs::write(&path, content).map_err(|e| e.to_string())
    } else {
        let _ = fs::remove_file(path);
        Ok(())
    }
}

pub(super) fn cursor_position() -> Option<(i32, i32)> {
    if super::is_wayland_session() || !gtk::is_initialized() {
        return None;
    }
    let (tx, rx) = std::sync::mpsc::sync_channel::<Option<(i32, i32)>>(1);
    gtk::glib::MainContext::default().invoke(move || {
        use gtk::gdk::prelude::{DeviceExt, SeatExt};
        let pos = (|| {
            let display = gtk::gdk::Display::default()?;
            let seat = display.default_seat()?;
            let pointer = seat.pointer()?;
            let (_, x, y) = pointer.position();
            Some((x, y))
        })();
        let _ = tx.send(pos);
    });
    rx.recv_timeout(std::time::Duration::from_millis(250))
        .ok()
        .flatten()
}

pub(super) fn is_shift_key_down() -> bool {
    false
}

pub(super) fn is_ctrl_key_down() -> bool {
    false
}

pub(super) fn monitor_work_area_and_scale(_anchor_px: (i32, i32)) -> ((i32, i32, i32, i32), f32) {
    ((0, 0, 1920, 1080), 1.0)
}

pub(super) fn exclude_window_from_capture(_raw_handle: RawWindowHandle) -> bool {
    false
}

pub(super) fn configure_overlay_window(
    _raw_handle: RawWindowHandle,
    _physical_bounds: Option<(i32, i32, u32, u32)>,
    _transparent: bool,
    _mode: super::OverlayWinMode,
) {
}

pub(super) fn hide_window_immediately(_raw_handle: RawWindowHandle) {}

pub(super) fn configure_settings_window(
    _raw_handle: RawWindowHandle,
    _titlebar_rgb: (u8, u8, u8),
    _is_dark: bool,
) {}

pub(super) fn update_settings_window_theme(
    _raw_handle: RawWindowHandle,
    _titlebar_rgb: (u8, u8, u8),
    _is_dark: bool,
) {}

pub(super) fn resize_window_anchored_top(
    _raw_handle: RawWindowHandle,
    _logical_w: f64,
    _logical_h: f64,
) -> bool {
    false
}

pub(super) fn set_window_foreground(_raw_handle: RawWindowHandle) {}

pub(super) fn list_platform_windows(_screen: &CapturedScreen) -> Option<Vec<WindowCandidate>> {
    None
}

pub(super) fn capture_monitor_fast(_x: i32, _y: i32, _w: u32, _h: u32) -> Option<RgbaImage> {
    None
}

pub(super) fn capture_monitor_fallback(_x: i32, _y: i32, _w: u32, _h: u32) -> Option<RgbaImage> {
    None
}

pub(super) fn monitor_physical_size_mm(x: i32, y: i32, w: u32, h: u32) -> Option<(f32, f32)> {
    if !gtk::is_initialized() {
        return None;
    }
    let cx = x.saturating_add((w / 2) as i32);
    let cy = y.saturating_add((h / 2) as i32);
    let (tx, rx) = std::sync::mpsc::sync_channel::<Option<(f32, f32)>>(1);
    gtk::glib::MainContext::default().invoke(move || {
        use gtk::gdk::prelude::MonitorExt;
        let res = (|| {
            let display = gtk::gdk::Display::default()?;
            let count = display.n_monitors();
            for i in 0..count {
                let Some(mon) = display.monitor(i) else { continue };
                let geom = mon.geometry();
                let sf = mon.scale_factor().max(1);
                let gx0 = geom.x() * sf;
                let gy0 = geom.y() * sf;
                let gx1 = gx0 + geom.width() * sf;
                let gy1 = gy0 + geom.height() * sf;
                if cx >= gx0 && cx < gx1 && cy >= gy0 && cy < gy1 {
                    let w_mm = mon.width_mm();
                    let h_mm = mon.height_mm();
                    if w_mm > 0 && h_mm > 0 {
                        return super::orient_physical_mm(w_mm as f32, h_mm as f32, w, h);
                    }
                }
            }
            let mon = display.monitor_at_point(cx, cy)?;
            let w_mm = mon.width_mm();
            let h_mm = mon.height_mm();
            if w_mm > 0 && h_mm > 0 {
                super::orient_physical_mm(w_mm as f32, h_mm as f32, w, h)
            } else {
                None
            }
        })();
        let _ = tx.send(res);
    });
    rx.recv_timeout(std::time::Duration::from_millis(250))
        .ok()
        .flatten()
}
