use std::fs::{self, File, OpenOptions};
use std::os::unix::io::AsRawFd;
use std::path::PathBuf;

use image::RgbaImage;
use raw_window_handle::RawWindowHandle;

use crate::capture::{CapturedScreen, WindowCandidate};

pub(super) struct SingleInstanceInner {
    _file: File,
}

impl SingleInstanceInner {
    pub(super) fn acquire(name: &str) -> Option<Self> {
        const LOCK_EX: i32 = 2;
        const LOCK_NB: i32 = 4;
        // SAFETY: Standard BSD/POSIX `flock` C FFI import taking a valid open file descriptor and lock mode flags.
        unsafe extern "C" {
            fn flock(fd: i32, operation: i32) -> i32;
        }
        let lock_path = std::env::temp_dir().join(format!("{name}.lock"));
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .ok()?;
        // SAFETY: `file` is a valid open `File` descriptor; `LOCK_EX | LOCK_NB` performs non-blocking exclusive advisory locking.
        let rc = unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) };
        if rc != 0 {
            return None;
        }
        Some(Self { _file: file })
    }
}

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
        let content = format!(
            "[Desktop Entry]\nType=Application\nName=ShotCraft\nExec={}\nX-GNOME-Autostart-enabled=true\n",
            exe.display()
        );
        fs::write(&path, content).map_err(|e| e.to_string())
    } else {
        let _ = fs::remove_file(path);
        Ok(())
    }
}

pub(super) fn cursor_position() -> Option<(i32, i32)> {
    if std::env::var("XDG_SESSION_TYPE").ok().as_deref() == Some("wayland") {
        return None;
    }
    use gtk::gdk::prelude::{DeviceExt, SeatExt};
    let display = gtk::gdk::Display::default()?;
    let seat = display.default_seat()?;
    let pointer = seat.pointer()?;
    let (_, x, y) = pointer.position();
    Some((x, y))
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
    _use_layered: bool,
) {
}

#[allow(dead_code)]
pub(super) fn apply_overlay_pos(
    _raw_handle: RawWindowHandle,
    _x: i32,
    _y: i32,
    _w: u32,
    _h: u32,
) {
}

pub(super) fn set_window_foreground(_raw_handle: RawWindowHandle) {}

#[allow(dead_code)]
pub(super) fn ensure_layered_style(_raw_handle: RawWindowHandle) {}

pub(super) fn configure_transparent_gl_context() {}

pub(super) fn list_platform_windows(_screen: &CapturedScreen) -> Option<Vec<WindowCandidate>> {
    None
}

pub(super) fn capture_monitor_fast(_x: i32, _y: i32, _w: u32, _h: u32) -> Option<RgbaImage> {
    None
}

pub(super) fn copy_image_windows_multi_format(_img: &RgbaImage) -> Option<Result<(), String>> {
    None
}
