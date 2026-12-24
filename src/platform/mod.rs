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
}

pub fn configure_overlay_window(
    raw_handle: RawWindowHandle,
    physical_bounds: Option<(i32, i32, u32, u32)>,
    transparent: bool,
    mode: OverlayWinMode,
) {
    imp::configure_overlay_window(raw_handle, physical_bounds, transparent, mode);
}

pub fn configure_settings_window(
    raw_handle: RawWindowHandle,
    titlebar_rgb: (u8, u8, u8),
    is_dark: bool,
) {
    imp::configure_settings_window(raw_handle, titlebar_rgb, is_dark);
}

pub fn update_settings_window_theme(
    raw_handle: RawWindowHandle,
    titlebar_rgb: (u8, u8, u8),
    is_dark: bool,
) {
    imp::update_settings_window_theme(raw_handle, titlebar_rgb, is_dark);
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
pub fn monitor_active_gpu_luid(x: i32, y: i32, w: u32, h: u32) -> Option<(u32, i32)> {
    imp::query_monitor_active_gpu_luid(x, y, w, h)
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

pub fn capture_monitor_fallback(x: i32, y: i32, w: u32, h: u32) -> Option<RgbaImage> {
    imp::capture_monitor_fallback(x, y, w, h)
}

pub fn monitor_physical_size_mm(x: i32, y: i32, w: u32, h: u32) -> Option<(f32, f32)> {
    imp::monitor_physical_size_mm(x, y, w, h)
}

/// Validate physical monitor dimensions (mm) and orient them to match portrait/landscape pixel orientation.
pub(super) fn orient_physical_mm(
    w_mm: f32,
    h_mm: f32,
    phys_w: u32,
    phys_h: u32,
) -> Option<(f32, f32)> {
    if !w_mm.is_finite()
        || !h_mm.is_finite()
        || !(50.0..=5000.0).contains(&w_mm)
        || !(50.0..=5000.0).contains(&h_mm)
    {
        return None;
    }
    if phys_w > 0
        && phys_h > 0
        && phys_w != phys_h
        && (w_mm - h_mm).abs() > 1.0
        && ((phys_w > phys_h) != (w_mm > h_mm))
    {
        Some((h_mm, w_mm))
    } else {
        Some((w_mm, h_mm))
    }
}

/// Parse exact physical display dimensions (mm) from a 128+ byte EDID block.
/// Prefers 12-bit millimeter values in Detailed Timing Descriptor #0, falling back to header cm bytes 21–22.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(super) fn parse_edid_physical_mm(edid: &[u8]) -> Option<(f32, f32)> {
    const HEADER: [u8; 8] = [0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00];
    if edid.len() < 128 || edid[..8] != HEADER {
        return None;
    }
    if edid[54] != 0 || edid[55] != 0 {
        let h_mm = u16::from(edid[66]) | (u16::from(edid[68] & 0xF0) << 4);
        let v_mm = u16::from(edid[67]) | (u16::from(edid[68] & 0x0F) << 8);
        if (50..=5000).contains(&h_mm) && (50..=5000).contains(&v_mm) {
            return Some((f32::from(h_mm), f32::from(v_mm)));
        }
    }
    let w_cm = edid[21];
    let h_cm = edid[22];
    if w_cm > 0 && h_cm > 0 {
        let w_mm = f32::from(w_cm) * 10.0;
        let h_mm = f32::from(h_cm) * 10.0;
        if (50.0..=5000.0).contains(&w_mm) && (50.0..=5000.0).contains(&h_mm) {
            return Some((w_mm, h_mm));
        }
    }
    None
}

/// Extract the HKLM registry `Device Parameters` subkey for EDID lookup from a Win32 `DISPLAYCONFIG` monitor device path.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(super) fn edid_registry_subkey_from_device_path(device_path: &str) -> Option<String> {
    let mut parts = device_path.split('#');
    let _prefix = parts.next()?;
    let hw_id = parts.next()?.trim();
    let instance_id = parts.next()?.trim();
    if hw_id.is_empty() || instance_id.is_empty() {
        return None;
    }
    Some(format!(
        "SYSTEM\\CurrentControlSet\\Enum\\DISPLAY\\{hw_id}\\{instance_id}\\Device Parameters"
    ))
}

/// Decode an IEEE 754 binary16 (FP16) value into `f32`.
#[cfg(any(target_os = "windows", test))]
pub(super) fn f16_to_f32(bits: u16) -> f32 {
    let sign = u32::from((bits >> 15) & 1);
    let exp = u32::from((bits >> 10) & 0x1F);
    let mant = u32::from(bits & 0x03FF);

    if exp == 0 {
        if mant == 0 {
            return f32::from_bits(sign << 31);
        }
        // Subnormal binary16: (-1)^sign * mant * 2^-24
        let v = (mant as f32) * f32::from_bits(0x3380_0000);
        return if sign != 0 { -v } else { v };
    }
    if exp == 31 {
        if mant == 0 {
            return if sign != 0 {
                f32::NEG_INFINITY
            } else {
                f32::INFINITY
            };
        }
        return f32::NAN;
    }

    f32::from_bits((sign << 31) | ((exp + 112) << 23) | (mant << 13))
}

/// Convert a linear light component in `[0.0, 1.0]` to sRGB `[0.0, 1.0]`.
#[cfg(any(target_os = "windows", test))]
pub(super) fn linear_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// Precompute a 65,536-entry LUT mapping FP16 scRGB values (scaled by `sdr_white_scale`) to sRGB `u8`.
#[cfg(any(target_os = "windows", test))]
pub(super) fn build_scrgb_f16_to_srgb_lut(sdr_white_scale: f32) -> Vec<u8> {
    let scale = if sdr_white_scale.is_finite() && sdr_white_scale > 0.0 {
        sdr_white_scale
    } else {
        1.0
    };
    let mut lut = vec![0u8; 65_536];
    // Negative FP16 values (0x8000..=0xFFFF) always clamp to 0; skip them entirely.
    for (bits, slot) in lut.iter_mut().take(0x8000).enumerate() {
        let v = f16_to_f32(bits as u16);
        *slot = if v.is_nan() || v <= 0.0 {
            0
        } else if v >= scale || v.is_infinite() {
            255
        } else {
            let srgb = linear_to_srgb((v / scale).clamp(0.0, 1.0));
            (srgb * 255.0 + 0.5).clamp(0.0, 255.0) as u8
        };
    }
    lut
}

/// Convert a `DXGI_FORMAT_R16G16B16A16_FLOAT` scRGB buffer into an opaque sRGB `RgbaImage`.
#[cfg(any(target_os = "windows", test))]
pub(super) fn convert_scrgb_f16_rows_to_rgba(
    src: &[u8],
    pitch: usize,
    w: u32,
    h: u32,
    sdr_white_scale: f32,
) -> Option<RgbaImage> {
    if w == 0 || h == 0 {
        return None;
    }
    let row_bytes = (w as usize).checked_mul(8)?;
    if pitch < row_bytes {
        return None;
    }
    let min_len = (h as usize)
        .saturating_sub(1)
        .checked_mul(pitch)?
        .checked_add(row_bytes)?;
    if src.len() < min_len {
        return None;
    }

    use std::sync::{Arc, Mutex, OnceLock};
    type LutCache = Mutex<Option<(u32, Arc<Vec<u8>>)>>;
    static CACHED_LUT: OnceLock<LutCache> = OnceLock::new();
    let scale = if sdr_white_scale.is_finite() && sdr_white_scale > 0.0 {
        sdr_white_scale
    } else {
        1.0
    };
    let key = scale.to_bits();
    let lut = {
        let mut guard = CACHED_LUT
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((cached_key, ref cached_lut)) = *guard
            && cached_key == key
        {
            Arc::clone(cached_lut)
        } else {
            let built = Arc::new(build_scrgb_f16_to_srgb_lut(scale));
            *guard = Some((key, Arc::clone(&built)));
            built
        }
    };
    let lut_ref: &[u8; 65_536] = lut.as_slice().try_into().ok()?;
    let dst_row_bytes = (w as usize) * 4;
    let mut out = vec![0u8; dst_row_bytes * (h as usize)];

    for row in 0..(h as usize) {
        let src_row = &src[row * pitch..row * pitch + row_bytes];
        let dst_row = &mut out[row * dst_row_bytes..(row + 1) * dst_row_bytes];
        for (s, d) in src_row
            .as_chunks::<8>()
            .0
            .iter()
            .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
        {
            let r = u16::from_le_bytes([s[0], s[1]]) as usize;
            let g = u16::from_le_bytes([s[2], s[3]]) as usize;
            let b = u16::from_le_bytes([s[4], s[5]]) as usize;
            d[0] = lut_ref[r];
            d[1] = lut_ref[g];
            d[2] = lut_ref[b];
            d[3] = 255;
        }
    }

    RgbaImage::from_raw(w, h, out)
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

    fn f32_to_f16_bits(v: f32) -> u16 {
        let bits = v.to_bits();
        let sign = ((bits >> 16) & 0x8000) as u16;
        let exp = ((bits >> 23) & 0xFF) as i32;
        let mant = bits & 0x7F_FFFF;
        if exp == 0 {
            return sign;
        }
        if exp == 255 {
            return sign | 0x7C00 | if mant != 0 { 0x0200 } else { 0 };
        }
        let new_exp = exp - 127 + 15;
        if new_exp >= 31 {
            return sign | 0x7C00;
        }
        if new_exp <= 0 {
            return sign;
        }
        let round_mant = (mant + 0x1000) >> 13;
        sign | ((new_exp as u16) << 10) | (round_mant as u16)
    }

    #[test]
    fn f16_to_f32_decodes_normals_subnormals_infs_and_nan() {
        assert_eq!(f16_to_f32(0x0000), 0.0);
        assert_eq!(f16_to_f32(0x8000).to_bits(), (-0.0_f32).to_bits());
        assert!((f16_to_f32(0x3800) - 0.5).abs() < 1e-6);
        assert!((f16_to_f32(0x3C00) - 1.0).abs() < 1e-6);
        assert!((f16_to_f32(0x4000) - 2.0).abs() < 1e-6);
        assert!((f16_to_f32(0x4200) - 3.0).abs() < 1e-6);
        assert!((f16_to_f32(0x0001) - 2.0_f32.powi(-24)).abs() < 1e-10);
        assert!(f16_to_f32(0x7C00).is_infinite() && f16_to_f32(0x7C00).is_sign_positive());
        assert!(f16_to_f32(0xFC00).is_infinite() && f16_to_f32(0xFC00).is_sign_negative());
        assert!(f16_to_f32(0x7E00).is_nan());
    }

    #[test]
    fn scrgb_lut_recovers_sdr_grays_under_hdr_white_scaling() {
        let lut_1x = build_scrgb_f16_to_srgb_lut(1.0);
        assert_eq!(lut_1x[0x0000], 0);
        assert_eq!(lut_1x[0x3C00], 255); // 1.0 -> 255

        let lut_2_5x = build_scrgb_f16_to_srgb_lut(2.5);
        // SDR white at 2.5x (200 nits) maps to 255
        assert_eq!(lut_2_5x[f32_to_f16_bits(2.5) as usize], 255);

        // #F0F0F0 (240): linear ~0.87137, scaled by 2.5 -> 2.1784
        let f0_bits = f32_to_f16_bits(0.87137 * 2.5) as usize;
        assert!((i16::from(lut_2_5x[f0_bits]) - 240).abs() <= 1);

        // #808080 (128): linear ~0.21586, scaled by 2.5 -> 0.53965
        let g80_bits = f32_to_f16_bits(0.21586 * 2.5) as usize;
        assert!((i16::from(lut_2_5x[g80_bits]) - 128).abs() <= 1);
    }

    #[test]
    fn convert_scrgb_f16_rows_to_rgba_handles_padded_pitch() {
        let w = 2u32;
        let h = 2u32;
        let pitch = (w as usize) * 8 + 16;
        let mut buf = vec![0u8; pitch * (h as usize)];

        let write_px = |dst: &mut [u8], r: f32, g: f32, b: f32, a: f32| {
            dst[0..2].copy_from_slice(&f32_to_f16_bits(r).to_le_bytes());
            dst[2..4].copy_from_slice(&f32_to_f16_bits(g).to_le_bytes());
            dst[4..6].copy_from_slice(&f32_to_f16_bits(b).to_le_bytes());
            dst[6..8].copy_from_slice(&f32_to_f16_bits(a).to_le_bytes());
        };

        // Row 0: (2.0, 0.0, 0.0), (0.0, 2.0, 0.0) at 2.0x SDR white scale
        write_px(&mut buf[0..8], 2.0, 0.0, 0.0, 1.0);
        write_px(&mut buf[8..16], 0.0, 2.0, 0.0, 1.0);
        // Row 1: (0.0, 0.0, 2.0), (0.21586 * 2.0, 0.21586 * 2.0, 0.21586 * 2.0)
        write_px(&mut buf[pitch..pitch + 8], 0.0, 0.0, 2.0, 1.0);
        write_px(
            &mut buf[pitch + 8..pitch + 16],
            0.21586 * 2.0,
            0.21586 * 2.0,
            0.21586 * 2.0,
            0.5,
        );

        let img = convert_scrgb_f16_rows_to_rgba(&buf, pitch, w, h, 2.0).expect("valid image");
        assert_eq!(img.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(img.get_pixel(1, 0).0, [0, 255, 0, 255]);
        assert_eq!(img.get_pixel(0, 1).0, [0, 0, 255, 255]);
        let gray = img.get_pixel(1, 1).0;
        assert!((i16::from(gray[0]) - 128).abs() <= 1);
        assert_eq!(gray[3], 255);
    }

    #[test]
    fn parse_edid_physical_mm_prefers_dtd_mm_and_falls_back_to_header_cm() {
        let mut edid = [0u8; 128];
        edid[..8].copy_from_slice(&[0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00]);
        edid[21] = 34; // 340 mm
        edid[22] = 19; // 190 mm
        // Without DTD pixel clock -> header cm fallback
        assert_eq!(parse_edid_physical_mm(&edid), Some((340.0, 190.0)));

        // With DTD #0 pixel clock and 344 x 194 mm (0x158 x 0x0C2)
        edid[54] = 0x02;
        edid[55] = 0x3A;
        edid[66] = 0x58;
        edid[67] = 0xC2;
        edid[68] = 0x10; // high nibbles: h=1, v=0
        assert_eq!(parse_edid_physical_mm(&edid), Some((344.0, 194.0)));

        // Invalid header rejected
        edid[0] = 0xFF;
        assert_eq!(parse_edid_physical_mm(&edid), None);
    }

    #[test]
    fn orient_physical_mm_swaps_for_portrait_and_rejects_invalid() {
        assert_eq!(orient_physical_mm(597.0, 336.0, 2560, 1440), Some((597.0, 336.0)));
        assert_eq!(orient_physical_mm(597.0, 336.0, 1440, 2560), Some((336.0, 597.0)));
        assert_eq!(orient_physical_mm(10.0, 336.0, 1920, 1080), None);
        assert_eq!(orient_physical_mm(f32::NAN, 336.0, 1920, 1080), None);
    }

    #[test]
    fn edid_registry_subkey_parses_win32_device_path() {
        let path = r"\\?\DISPLAY#DELA1B2#5&12345678&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
        assert_eq!(
            edid_registry_subkey_from_device_path(path).as_deref(),
            Some(r"SYSTEM\CurrentControlSet\Enum\DISPLAY\DELA1B2\5&12345678&0&UID4352\Device Parameters")
        );
        assert_eq!(edid_registry_subkey_from_device_path("invalid"), None);
    }
}
