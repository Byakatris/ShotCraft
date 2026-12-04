use std::path::{Path, PathBuf};

use image::RgbaImage;
use raw_window_handle::RawWindowHandle;

use crate::capture::{CapturedScreen, WindowCandidate};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "linux")]
use linux as imp;
#[cfg(target_os = "macos")]
use macos as imp;
#[cfg(target_os = "windows")]
use self::windows as imp;

/// Single-instance process guard (named Win32 mutex on Windows, lockfile on Unix).
pub struct SingleInstanceGuard {
    _inner: imp::SingleInstanceInner,
}

impl SingleInstanceGuard {
    pub fn acquire() -> Option<Self> {
        Self::try_acquire_named("ShotCraft_SingleInstance")
    }

    pub fn try_acquire_named(name: &str) -> Option<Self> {
        imp::SingleInstanceInner::acquire(name).map(|inner| Self { _inner: inner })
    }
}

pub fn is_launch_at_startup() -> bool {
    imp::is_launch_at_startup()
}

pub fn set_launch_at_startup(enabled: bool) -> Result<(), String> {
    imp::set_launch_at_startup(enabled)
}

pub fn cursor_position() -> Option<(i32, i32)> {
    imp::cursor_position()
}

pub fn is_shift_key_down() -> bool {
    imp::is_shift_key_down()
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn is_ctrl_key_down() -> bool {
    imp::is_ctrl_key_down()
}

pub fn monitor_work_area_and_scale(anchor_px: (i32, i32)) -> ((i32, i32, i32, i32), f32) {
    imp::monitor_work_area_and_scale(anchor_px)
}

pub fn exclude_window_from_capture(raw_handle: RawWindowHandle) -> bool {
    imp::exclude_window_from_capture(raw_handle)
}

pub fn configure_overlay_window(
    raw_handle: RawWindowHandle,
    physical_bounds: Option<(i32, i32, u32, u32)>,
    transparent: bool,
    use_layered: bool,
) {
    imp::configure_overlay_window(raw_handle, physical_bounds, transparent, use_layered);
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn apply_overlay_pos(raw_handle: RawWindowHandle, x: i32, y: i32, w: u32, h: u32) {
    imp::apply_overlay_pos(raw_handle, x, y, w, h);
}

pub fn set_window_foreground(raw_handle: RawWindowHandle) {
    imp::set_window_foreground(raw_handle);
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn ensure_layered_style(raw_handle: RawWindowHandle) {
    imp::ensure_layered_style(raw_handle);
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn configure_transparent_gl_context() {
    imp::configure_transparent_gl_context();
}

pub fn pick_folder_dialog() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("Select ShotCraft Save Folder")
        .pick_folder()
}

pub fn open_folder(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(dir).spawn();
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("explorer").arg(dir).spawn();
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
}

pub fn open_url(url: &str) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

pub fn list_platform_windows(screen: &CapturedScreen) -> Option<Vec<WindowCandidate>> {
    imp::list_platform_windows(screen)
}

pub fn capture_monitor_fast(x: i32, y: i32, w: u32, h: u32) -> Option<RgbaImage> {
    imp::capture_monitor_fast(x, y, w, h)
}

pub fn copy_image_windows_multi_format(img: &RgbaImage) -> Option<Result<(), String>> {
    imp::copy_image_windows_multi_format(img)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_instance_guard_blocks_duplicate_and_releases_on_drop() {
        let name = format!("ShotCraft_Test_Mutex_{}", std::process::id());
        let first = SingleInstanceGuard::try_acquire_named(&name);
        assert!(first.is_some());
        let second = SingleInstanceGuard::try_acquire_named(&name);
        assert!(second.is_none());
        drop(first);
        let third = SingleInstanceGuard::try_acquire_named(&name);
        assert!(third.is_some());
    }
}
