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

/// Single-instance process guard (named Win32 mutex on Windows, flock lockfile on Unix).
#[cfg(unix)]
struct UnixSingleInstance {
    _file: std::fs::File,
}

#[cfg(unix)]
impl UnixSingleInstance {
    fn acquire(name: &str) -> Option<Self> {
        use std::fs::OpenOptions;
        use std::os::unix::io::AsRawFd;
        const LOCK_EX: i32 = 2;
        const LOCK_NB: i32 = 4;
        // SAFETY: Standard BSD/POSIX `flock` C FFI import taking a valid open file descriptor and lock mode flags.
        unsafe extern "C" {
            fn flock(fd: i32, operation: i32) -> i32;
        }
        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let suffix = std::env::var("USER")
            .ok()
            .map(|u| {
                u.chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                    .collect::<String>()
            })
            .filter(|u| !u.is_empty());
        let lock_name = match suffix {
            Some(u) if dir == std::env::temp_dir() => format!("{name}_{u}.lock"),
            _ => format!("{name}.lock"),
        };
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(dir.join(lock_name))
            .ok()?;
        // SAFETY: `file` is a valid open `File` descriptor; `LOCK_EX | LOCK_NB` performs non-blocking exclusive advisory locking.
        let rc = unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) };
        if rc != 0 {
            return None;
        }
        Some(Self { _file: file })
    }
}

pub struct SingleInstanceGuard {
    #[cfg(unix)]
    _inner: UnixSingleInstance,
    #[cfg(not(unix))]
    _inner: imp::SingleInstanceInner,
}

impl SingleInstanceGuard {
    pub fn acquire() -> Option<Self> {
        Self::try_acquire_named("ShotCraft_SingleInstance")
    }

    pub fn try_acquire_named(name: &str) -> Option<Self> {
        #[cfg(unix)]
        {
            UnixSingleInstance::acquire(name).map(|inner| Self { _inner: inner })
        }
        #[cfg(not(unix))]
        {
            imp::SingleInstanceInner::acquire(name).map(|inner| Self { _inner: inner })
        }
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayWinMode {
    DComp,
    LayeredPerPixel,
    LayeredOpaque,
}

pub fn configure_overlay_window(
    raw_handle: RawWindowHandle,
    physical_bounds: Option<(i32, i32, u32, u32)>,
    transparent: bool,
    mode: OverlayWinMode,
) {
    imp::configure_overlay_window(raw_handle, physical_bounds, transparent, mode);
}

pub fn configure_settings_window(raw_handle: RawWindowHandle, titlebar_rgb: (u8, u8, u8)) {
    imp::configure_settings_window(raw_handle, titlebar_rgb);
}

pub fn is_wayland_session() -> bool {
    cfg!(target_os = "linux")
        && (std::env::var("XDG_SESSION_TYPE").ok().as_deref() == Some("wayland")
            || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()))
}

pub fn hide_window_immediately(raw_handle: RawWindowHandle) {
    imp::hide_window_immediately(raw_handle);
}

pub fn resize_window_anchored_top(
    raw_handle: RawWindowHandle,
    logical_w: f64,
    logical_h: f64,
) -> bool {
    imp::resize_window_anchored_top(raw_handle, logical_w, logical_h)
}

#[cfg(target_os = "windows")]
pub fn apply_overlay_pos(raw_handle: RawWindowHandle, x: i32, y: i32, w: u32, h: u32) {
    imp::apply_overlay_pos(raw_handle, x, y, w, h);
}

pub fn set_window_foreground(raw_handle: RawWindowHandle) {
    imp::set_window_foreground(raw_handle);
}

#[cfg(target_os = "windows")]
pub fn ensure_layered_style(raw_handle: RawWindowHandle) {
    imp::ensure_layered_style(raw_handle);
}

#[cfg(target_os = "windows")]
pub fn ensure_opaque_layered_style(raw_handle: RawWindowHandle) {
    imp::ensure_opaque_layered_style(raw_handle);
}

#[cfg(target_os = "macos")]
pub fn configure_transparent_gl_context() {
    imp::configure_transparent_gl_context();
}

pub fn pick_folder_dialog() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    if gtk::is_initialized() {
        let (tx, rx) = std::sync::mpsc::sync_channel::<Option<PathBuf>>(1);
        gtk::glib::MainContext::default().invoke(move || {
            let res = rfd::FileDialog::new()
                .set_title("Select ShotCraft Save Folder")
                .pick_folder();
            let _ = tx.send(res);
        });
        return rx.recv().ok().flatten();
    }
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

#[cfg(target_os = "windows")]
pub fn copy_image_windows_multi_format(img: &RgbaImage) -> Result<(), String> {
    imp::copy_image_windows_multi_format(img)
}

pub fn copy_text_to_clipboard(text: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        imp::copy_text_windows(text)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let mut cb = arboard::Clipboard::new().map_err(|e| format!("Clipboard error: {e}"))?;
        cb.set_text(text.to_string())
            .map_err(|e| format!("Clipboard write failed: {e}"))
    }
}

/// Lightweight local calendar date-time + Unix timestamp without `chrono`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalDateTime {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub unix_timestamp: i64,
}

impl LocalDateTime {
    pub fn now() -> Self {
        let unix_timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);

        #[cfg(unix)]
        {
            #[repr(C)]
            struct Tm {
                tm_sec: i32,
                tm_min: i32,
                tm_hour: i32,
                tm_mday: i32,
                tm_mon: i32,
                tm_year: i32,
                tm_wday: i32,
                tm_yday: i32,
                tm_isdst: i32,
                _pad: [isize; 8],
            }
            // SAFETY: Standard POSIX `localtime_r` C FFI taking a valid `time_t` pointer and zero-initialized padded `Tm`.
            unsafe extern "C" {
                fn localtime_r(timep: *const isize, result: *mut Tm) -> *mut Tm;
            }
            let t = unix_timestamp as isize;
            // SAFETY: `tm` is zeroed with extra trailing padding for BSD/GNU `tm_gmtoff`/`tm_zone` fields.
            let mut tm: Tm = unsafe { std::mem::zeroed() };
            // SAFETY: `t` and `tm` are valid stack allocations for the synchronous `localtime_r` call.
            let res = unsafe { localtime_r(&t, &mut tm) };
            if !res.is_null() {
                return Self {
                    year: tm.tm_year + 1900,
                    month: (tm.tm_mon + 1).clamp(1, 12) as u8,
                    day: tm.tm_mday.clamp(1, 31) as u8,
                    hour: tm.tm_hour.clamp(0, 23) as u8,
                    minute: tm.tm_min.clamp(0, 59) as u8,
                    second: tm.tm_sec.clamp(0, 60) as u8,
                    unix_timestamp,
                };
            }
        }

        #[cfg(target_os = "windows")]
        {
            #[repr(C)]
            struct SystemTimeWin {
                year: u16,
                month: u16,
                dow: u16,
                day: u16,
                hour: u16,
                minute: u16,
                second: u16,
                ms: u16,
            }
            #[link(name = "kernel32")]
            // SAFETY: Standard Win32 `GetLocalTime` taking a mutable `SYSTEMTIME` out-pointer.
            unsafe extern "system" {
                fn GetLocalTime(lp_system_time: *mut SystemTimeWin);
            }
            let mut st = SystemTimeWin {
                year: 0,
                month: 0,
                dow: 0,
                day: 0,
                hour: 0,
                minute: 0,
                second: 0,
                ms: 0,
            };
            // SAFETY: `st` is a valid stack `SYSTEMTIME` struct.
            unsafe {
                GetLocalTime(&mut st);
            }
            return Self {
                year: i32::from(st.year),
                month: st.month.clamp(1, 12) as u8,
                day: st.day.clamp(1, 31) as u8,
                hour: st.hour.clamp(0, 23) as u8,
                minute: st.minute.clamp(0, 59) as u8,
                second: st.second.clamp(0, 60) as u8,
                unix_timestamp,
            };
        }

        #[allow(unreachable_code)]
        Self {
            year: 1970,
            month: 1,
            day: 1,
            hour: 0,
            minute: 0,
            second: 0,
            unix_timestamp,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_datetime_now_returns_valid_calendar_and_unix_timestamp() {
        let now = LocalDateTime::now();
        assert!(now.year >= 2024);
        assert!((1..=12).contains(&now.month));
        assert!((1..=31).contains(&now.day));
        assert!(now.hour <= 23);
        assert!(now.minute <= 59);
        assert!(now.second <= 60);
        assert!(now.unix_timestamp > 1_700_000_000);
    }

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
