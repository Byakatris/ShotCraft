use std::ffi::c_void;
use std::io::Cursor;
use std::mem::{size_of, zeroed};
use std::ptr::copy_nonoverlapping;
use std::time::Duration;

use egui::{Pos2, Rect, Vec2};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ImageEncoder, RgbaImage};
use raw_window_handle::RawWindowHandle;
use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SDR_WHITE_LEVEL, DISPLAYCONFIG_SOURCE_DEVICE_NAME, DisplayConfigGetDeviceInfo,
    GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use windows::Win32::Foundation::{
    COLORREF, CloseHandle, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER,
    ERROR_SUCCESS, GetLastError, GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, POINT, RECT,
};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_TRANSITIONS_FORCEDISABLED,
    DwmGetWindowAttribute, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, IDXGIAdapter,
    IDXGIFactory1, IDXGIOutput1, IDXGIOutput5,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFOHEADER, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcessId};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetClassNameW, GetCursorPos, GetWindowLongPtrW, GetWindowRect,
    GetWindowTextW, GetWindowThreadProcessId, HWND_TOPMOST, IsIconic, IsWindowVisible, LWA_ALPHA,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SetForegroundWindow, SetLayeredWindowAttributes,
    SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, WDA_EXCLUDEFROMCAPTURE,
    WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, w};

use crate::capture::{CapturedScreen, WindowCandidate};

const RUN_SUBKEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE_NAME: PCWSTR = w!("ShotCraft");
const CF_DIB_FORMAT: u32 = 8;

pub(super) struct SingleInstanceInner {
    handle: HANDLE,
}

impl SingleInstanceInner {
    pub(super) fn acquire(name: &str) -> Option<Self> {
        let wide_name = HSTRING::from(format!("Local\\{name}"));
        // SAFETY: `wide_name` is a NUL-terminated HSTRING passed by value to `CreateMutexW`.
        let handle = unsafe { CreateMutexW(None, false, &wide_name) }.ok()?;
        // SAFETY: `GetLastError` reads the thread-local Win32 error immediately after `CreateMutexW`.
        let err = unsafe { GetLastError() };
        if err == ERROR_ALREADY_EXISTS {
            // SAFETY: `handle` is a valid duplicate mutex handle returned by `CreateMutexW`.
            unsafe {
                let _ = CloseHandle(handle);
            }
            return None;
        }
        Some(Self { handle })
    }
}

impl Drop for SingleInstanceInner {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            // SAFETY: `self.handle` is owned exclusively by this guard and closed once in `Drop`.
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

pub(super) fn is_launch_at_startup() -> bool {
    let mut hkey = HKEY::default();
    // SAFETY: Valid predefined root `HKEY_CURRENT_USER`, NUL-terminated `RUN_SUBKEY`, and stack out-pointer `&mut hkey`.
    let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, Some(0), KEY_QUERY_VALUE, &mut hkey) };
    if rc != ERROR_SUCCESS {
        return false;
    }
    // SAFETY: `hkey` was opened cleanly; querying presence with null data buffer checks existence only.
    let q = unsafe { RegQueryValueExW(hkey, RUN_VALUE_NAME, None, None, None, None) };
    // SAFETY: `hkey` is a valid opened registry key closed unconditionally here.
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    q == ERROR_SUCCESS
}

pub(super) fn set_launch_at_startup(enabled: bool) -> Result<(), String> {
    if enabled {
        let exe = std::env::current_exe()
            .map_err(|e| format!("Failed to locate executable: {e}"))?;
        let quoted = format!("\"{}\"", exe.display());
        let wide: Vec<u16> = quoted.encode_utf16().chain(std::iter::once(0)).collect();
        let mut bytes = Vec::with_capacity(wide.len() * 2);
        for unit in wide {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }

        let mut hkey = HKEY::default();
        // SAFETY: Valid `HKEY_CURRENT_USER`, NUL-terminated `RUN_SUBKEY`, and stack out-pointer `&mut hkey`.
        let rc = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                RUN_SUBKEY,
                Some(0),
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut hkey,
                None,
            )
        };
        if rc != ERROR_SUCCESS {
            return Err(format!("Failed to open Run key: {:?}", rc));
        }
        // SAFETY: `hkey` is open with `KEY_SET_VALUE` and `bytes` is a NUL-terminated UTF-16LE buffer.
        let set_rc = unsafe { RegSetValueExW(hkey, RUN_VALUE_NAME, Some(0), REG_SZ, Some(&bytes)) };
        // SAFETY: Close valid registry key handle.
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        if set_rc != ERROR_SUCCESS {
            return Err(format!("Failed to write startup entry: {:?}", set_rc));
        }
        Ok(())
    } else {
        let mut hkey = HKEY::default();
        // SAFETY: Valid `HKEY_CURRENT_USER`, NUL-terminated `RUN_SUBKEY`, and stack out-pointer `&mut hkey`.
        let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, Some(0), KEY_SET_VALUE, &mut hkey) };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        if rc != ERROR_SUCCESS {
            return Err(format!("Failed to open Run key: {:?}", rc));
        }
        // SAFETY: `hkey` is valid with `KEY_SET_VALUE` and `RUN_VALUE_NAME` is NUL-terminated.
        let del_rc = unsafe { RegDeleteValueW(hkey, RUN_VALUE_NAME) };
        // SAFETY: Close valid registry key handle.
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        if del_rc != ERROR_SUCCESS && del_rc != ERROR_FILE_NOT_FOUND {
            return Err(format!("Failed to delete startup entry: {:?}", del_rc));
        }
        Ok(())
    }
}

pub(super) fn cursor_position() -> Option<(i32, i32)> {
    let mut pt = POINT::default();
    // SAFETY: `&mut pt` points to valid initialized stack `POINT`.
    unsafe { GetCursorPos(&mut pt) }.ok().map(|()| (pt.x, pt.y))
}

pub(super) fn is_shift_key_down() -> bool {
    // SAFETY: `GetAsyncKeyState` accepts a Win32 virtual-key code with no pointers.
    let state = unsafe { GetAsyncKeyState(i32::from(VK_SHIFT.0)) } as u16;
    (state & 0x8000) != 0
}

pub(super) fn is_ctrl_key_down() -> bool {
    // SAFETY: `GetAsyncKeyState` accepts a Win32 virtual-key code with no pointers.
    let state = unsafe { GetAsyncKeyState(i32::from(VK_CONTROL.0)) } as u16;
    (state & 0x8000) != 0
}

pub(super) fn monitor_work_area_and_scale(anchor_px: (i32, i32)) -> ((i32, i32, i32, i32), f32) {
    let pt = POINT {
        x: anchor_px.0,
        y: anchor_px.1,
    };
    let mut work = (0, 0, 1920, 1080);
    let mut scale = 1.0_f32;
    // SAFETY: `MonitorFromPoint` returns a valid `HMONITOR` or invalid handle checked before querying monitor info / DPI.
    unsafe {
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        if !hmon.is_invalid() {
            let mut mi = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..zeroed()
            };
            if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                work = (
                    mi.rcWork.left,
                    mi.rcWork.top,
                    mi.rcWork.right,
                    mi.rcWork.bottom,
                );
            }
            let mut dpi_x = 96u32;
            let mut dpi_y = 96u32;
            if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok()
                && dpi_x > 0
            {
                scale = (dpi_x as f32 / 96.0).max(1.0);
            }
        }
    }
    (work, scale)
}

fn hwnd_from_raw(raw_handle: RawWindowHandle) -> Option<HWND> {
    match raw_handle {
        RawWindowHandle::Win32(win32) => Some(HWND(win32.hwnd.get() as *mut c_void)),
        _ => None,
    }
}

pub(super) fn exclude_window_from_capture(raw_handle: RawWindowHandle) -> bool {
    let Some(hwnd) = hwnd_from_raw(raw_handle) else {
        return false;
    };
    // SAFETY: `hwnd` is a valid live Win32 window handle; `WDA_EXCLUDEFROMCAPTURE` excludes it cleanly on Win10 2004+/Win11.
    unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) }.is_ok()
}

fn ensure_layered_hwnd(hwnd: HWND) {
    // SAFETY: `hwnd` is a live Win32 `HWND` owned by the UI thread; reading/updating `GWL_EXSTYLE` uses integer flags only.
    unsafe {
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let layered = WS_EX_LAYERED.0 as isize;
        if (ex_style & layered) == 0 {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex_style | layered);
        }
    }
}

fn ensure_opaque_layered_hwnd(hwnd: HWND) {
    ensure_layered_hwnd(hwnd);
    // SAFETY: `hwnd` has `WS_EX_LAYERED`; setting `LWA_ALPHA` = 255 keeps it fully opaque while forcing DWM composition and preventing WGL Exclusive Fullscreen promotion.
    unsafe {
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
    }
}

fn apply_overlay_pos_hwnd(hwnd: HWND, x: i32, y: i32, w: u32, h: u32) {
    let cx = w.clamp(1, i32::MAX as u32) as i32;
    let cy = h.clamp(1, i32::MAX as u32) as i32;
    // SAFETY: `hwnd` is a live Win32 window handle; `SetWindowPos` receives integer coordinates/flags only.
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            cx,
            cy,
            SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

pub(super) fn configure_overlay_window(
    raw_handle: RawWindowHandle,
    physical_bounds: Option<(i32, i32, u32, u32)>,
    _transparent: bool,
    mode: super::OverlayWinMode,
) {
    let Some(hwnd) = hwnd_from_raw(raw_handle) else {
        return;
    };
    let disable: u32 = 1;
    // SAFETY: `hwnd` is live and `&disable` points to a valid stack `u32` of size 4 bytes.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&disable as *const u32).cast(),
            size_of::<u32>() as u32,
        );
    }
    match mode {
        super::OverlayWinMode::DComp => {}
        super::OverlayWinMode::LayeredPerPixel => ensure_layered_hwnd(hwnd),
        super::OverlayWinMode::LayeredOpaque => ensure_opaque_layered_hwnd(hwnd),
    }
    if let Some((x, y, w, h)) = physical_bounds {
        apply_overlay_pos_hwnd(hwnd, x, y, w, h);
    }
}

pub(super) fn apply_overlay_pos(raw_handle: RawWindowHandle, x: i32, y: i32, w: u32, h: u32) {
    if let Some(hwnd) = hwnd_from_raw(raw_handle) {
        apply_overlay_pos_hwnd(hwnd, x, y, w, h);
    }
}

pub(super) fn set_window_foreground(raw_handle: RawWindowHandle) {
    if let Some(hwnd) = hwnd_from_raw(raw_handle) {
        // SAFETY: `hwnd` is a valid live Win32 window handle owned by the current thread.
        unsafe {
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

pub(super) fn ensure_layered_style(raw_handle: RawWindowHandle) {
    if let Some(hwnd) = hwnd_from_raw(raw_handle) {
        ensure_layered_hwnd(hwnd);
    }
}

pub(super) fn ensure_opaque_layered_style(raw_handle: RawWindowHandle) {
    if let Some(hwnd) = hwnd_from_raw(raw_handle) {
        ensure_opaque_layered_hwnd(hwnd);
    }
}

struct WindowEnumCtx {
    my_pid: u32,
    screen_x: i32,
    screen_y: i32,
    div: f32,
    screen_rect: Rect,
    results: Vec<WindowCandidate>,
}

fn utf16_slice_to_string(buf: &[u16], len: i32) -> String {
    if len <= 0 {
        return String::new();
    }
    let n = (len as usize).min(buf.len());
    String::from_utf16_lossy(&buf[..n]).trim().to_string()
}

unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` points to stack-pinned `WindowEnumCtx` living for the entire synchronous `EnumWindows` call.
    let ctx = unsafe { &mut *(lparam.0 as *mut WindowEnumCtx) };

    // SAFETY: Querying visibility and minimized state of enumerated `hwnd`.
    let visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
    // SAFETY: Querying iconic state of enumerated `hwnd`.
    let iconic = unsafe { IsIconic(hwnd) }.as_bool();
    if !visible || iconic {
        return BOOL(1);
    }

    let mut pid = 0u32;
    // SAFETY: Reading owning process ID of `hwnd`.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }

    // SAFETY: Reading extended window style integer flags.
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    if (ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0)) != 0 {
        return BOOL(1);
    }

    let mut cloaked = 0u32;
    // SAFETY: Querying `DWMWA_CLOAKED` into stack `u32` (4 bytes).
    if unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            size_of::<u32>() as u32,
        )
    }
    .is_ok()
        && cloaked != 0
    {
        return BOOL(1);
    }

    let mut class_buf = [0u16; 128];
    // SAFETY: `class_buf` is valid writable UTF-16 buffer for `GetClassNameW`.
    let class_len = unsafe { GetClassNameW(hwnd, &mut class_buf) };
    let class_name = utf16_slice_to_string(&class_buf, class_len);
    if matches!(
        class_name.as_str(),
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "Windows.UI.Core.CoreWindow"
    ) {
        return BOOL(1);
    }

    let mut wr = RECT::default();
    // SAFETY: `DWMWA_EXTENDED_FRAME_BOUNDS` writes exact visible DWM frame bounds (without 7px resize shadow borders).
    let got_rect = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut wr as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        )
    }
    .is_ok()
        || unsafe { GetWindowRect(hwnd, &mut wr) }.is_ok();
    if !got_rect {
        return BOOL(1);
    }

    let ww = wr.right - wr.left;
    let wh = wr.bottom - wr.top;
    if ww < 24 || wh < 24 {
        return BOOL(1);
    }

    let rect = Rect::from_min_size(
        Pos2::new(
            (wr.left - ctx.screen_x) as f32 / ctx.div,
            (wr.top - ctx.screen_y) as f32 / ctx.div,
        ),
        Vec2::new(ww as f32 / ctx.div, wh as f32 / ctx.div),
    )
    .intersect(ctx.screen_rect);

    if rect.width() < 24.0 || rect.height() < 24.0 {
        return BOOL(1);
    }

    let mut title_buf = [0u16; 256];
    // SAFETY: `title_buf` is valid writable UTF-16 buffer for `GetWindowTextW`.
    let title_len = unsafe { GetWindowTextW(hwnd, &mut title_buf) };
    let title = utf16_slice_to_string(&title_buf, title_len);
    if title.is_empty()
        || (pid == ctx.my_pid
            && matches!(
                title.as_str(),
                "ShotCraft Capture" | "ShotCraft Flash" | "ShotCraft Menu"
            ))
        || matches!(
            title.as_str(),
            "Program Manager" | "Windows Input Experience" | "Microsoft Text Input Application"
        )
    {
        return BOOL(1);
    }

    ctx.results.push(WindowCandidate { rect, label: title });
    BOOL(1)
}

pub(super) fn list_platform_windows(screen: &CapturedScreen) -> Option<Vec<WindowCandidate>> {
    // SAFETY: `GetCurrentProcessId` takes no pointers and returns current PID.
    let my_pid = unsafe { GetCurrentProcessId() };
    let div = if screen.physical_coords {
        screen.scale_factor.max(1.0)
    } else {
        1.0
    };
    let screen_rect = Rect::from_min_size(
        Pos2::ZERO,
        Vec2::new(screen.logical_width, screen.logical_height),
    );
    let mut ctx = WindowEnumCtx {
        my_pid,
        screen_x: screen.x,
        screen_y: screen.y,
        div,
        screen_rect,
        results: Vec::new(),
    };
    // SAFETY: Synchronous `EnumWindows` visits top-level windows in Z-order passing pinned `&mut ctx`.
    unsafe {
        let _ = EnumWindows(
            Some(enum_windows_proc),
            LPARAM((&mut ctx as *mut WindowEnumCtx) as isize),
        );
    }
    if ctx.results.is_empty() {
        None
    } else {
        Some(ctx.results)
    }
}

fn wide_cstr_slice(buf: &[u16]) -> &[u16] {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    &buf[..end]
}

unsafe fn query_monitor_sdr_white_scale(device_name: &[u16; 32]) -> f32 {
    let mut paths: Vec<DISPLAYCONFIG_PATH_INFO> = Vec::new();
    let mut modes: Vec<DISPLAYCONFIG_MODE_INFO> = Vec::new();
    let mut ok = false;

    for _ in 0..3 {
        let mut path_count = 0u32;
        let mut mode_count = 0u32;
        // SAFETY: `GetDisplayConfigBufferSizes` writes path and mode counts to stack variables.
        let rc = unsafe {
            GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
        };
        if rc != ERROR_SUCCESS {
            return 1.0;
        }
        paths.resize(path_count as usize, DISPLAYCONFIG_PATH_INFO::default());
        modes.resize(mode_count as usize, DISPLAYCONFIG_MODE_INFO::default());
        // SAFETY: `paths` and `modes` are sized to at least `path_count` and `mode_count`.
        let qrc = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut path_count,
                paths.as_mut_ptr(),
                &mut mode_count,
                modes.as_mut_ptr(),
                None,
            )
        };
        if qrc == ERROR_SUCCESS {
            paths.truncate(path_count as usize);
            ok = true;
            break;
        }
        if qrc != ERROR_INSUFFICIENT_BUFFER {
            return 1.0;
        }
    }

    if !ok {
        return 1.0;
    }

    let target_name = wide_cstr_slice(device_name);
    for path in &paths {
        let mut src_name = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                adapterId: path.sourceInfo.adapterId,
                id: path.sourceInfo.id,
            },
            ..Default::default()
        };
        // SAFETY: `src_name` has properly initialized header size/type/ids.
        if unsafe { DisplayConfigGetDeviceInfo(&mut src_name.header) } != ERROR_SUCCESS.0 as i32 {
            continue;
        }
        if wide_cstr_slice(&src_name.viewGdiDeviceName) != target_name {
            continue;
        }

        let mut sdr = DISPLAYCONFIG_SDR_WHITE_LEVEL {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
                size: size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32,
                adapterId: path.targetInfo.adapterId,
                id: path.targetInfo.id,
            },
            SDRWhiteLevel: 0,
        };
        // SAFETY: `sdr` has properly initialized header size/type/target ids.
        if unsafe { DisplayConfigGetDeviceInfo(&mut sdr.header) } == ERROR_SUCCESS.0 as i32
            && sdr.SDRWhiteLevel >= 1000
        {
            return (sdr.SDRWhiteLevel as f32 / 1000.0).max(1.0);
        }
    }

    1.0
}

pub(super) fn capture_monitor_fast(x: i32, y: i32, w: u32, h: u32) -> Option<RgbaImage> {
    if w == 0 || h == 0 {
        return None;
    }
    // SAFETY: Creates standard DXGI factory/device/output duplication to grab a single presented BGRA8 or scRGB FP16 frame and maps a staging texture cleanly.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut adapter_idx = 0u32;
        while let Ok(adapter) = factory.EnumAdapters1(adapter_idx) {
            adapter_idx += 1;
            let mut output_idx = 0u32;
            while let Ok(output) = adapter.EnumOutputs(output_idx) {
                output_idx += 1;
                let Ok(desc) = output.GetDesc() else {
                    continue;
                };
                let coords = desc.DesktopCoordinates;
                if coords.left != x
                    || coords.top != y
                    || (coords.right - coords.left) != w as i32
                    || (coords.bottom - coords.top) != h as i32
                {
                    continue;
                }

                let adapter_base: IDXGIAdapter = adapter.cast().ok()?;
                let mut device = None;
                let mut context = None;
                if D3D11CreateDevice(
                    Some(&adapter_base),
                    D3D_DRIVER_TYPE_UNKNOWN,
                    Default::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
                .is_err()
                {
                    return None;
                }
                let device = device?;
                let context = context?;
                let supported_formats = [
                    DXGI_FORMAT_R16G16B16A16_FLOAT,
                    DXGI_FORMAT_B8G8R8A8_UNORM,
                ];
                let dupl = if let Ok(output5) = output.cast::<IDXGIOutput5>() {
                    output5
                        .DuplicateOutput1(&device, 0, &supported_formats)
                        .or_else(|_| output.cast::<IDXGIOutput1>()?.DuplicateOutput(&device))
                        .ok()?
                } else {
                    let output1: IDXGIOutput1 = output.cast().ok()?;
                    output1.DuplicateOutput(&device).ok()?
                };

                let mut captured: Option<RgbaImage> = None;
                for _attempt in 0..4 {
                    let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
                    let mut res = None;
                    if let Err(err) = dupl.AcquireNextFrame(50, &mut frame_info, &mut res) {
                        if err.code() == DXGI_ERROR_WAIT_TIMEOUT {
                            continue;
                        }
                        break;
                    }
                    let ready = frame_info.LastPresentTime != 0 || frame_info.AccumulatedFrames > 0;
                    let identity_rotation = output.GetDesc().is_ok_and(|d| {
                        d.Rotation == windows::Win32::Graphics::Dxgi::Common::DXGI_MODE_ROTATION_IDENTITY
                    });
                    if identity_rotation
                        && ready
                        && let Some(res) = res
                        && let Ok(tex) = res.cast::<ID3D11Texture2D>()
                    {
                        let mut tex_desc = D3D11_TEXTURE2D_DESC::default();
                        tex.GetDesc(&mut tex_desc);
                        if tex_desc.Width == w
                            && tex_desc.Height == h
                            && (tex_desc.Format == DXGI_FORMAT_B8G8R8A8_UNORM
                                || tex_desc.Format == DXGI_FORMAT_R16G16B16A16_FLOAT)
                        {
                            let mut staging_desc = tex_desc;
                            staging_desc.Usage = D3D11_USAGE_STAGING;
                            staging_desc.BindFlags = 0;
                            staging_desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                            staging_desc.MiscFlags = 0;
                            staging_desc.MipLevels = 1;
                            staging_desc.ArraySize = 1;
                            let mut staging = None;
                            if device
                                .CreateTexture2D(&staging_desc, None, Some(&mut staging))
                                .is_ok()
                                && let Some(staging) = staging
                            {
                                context.CopyResource(&staging, &tex);
                                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                                if context
                                    .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                                    .is_ok()
                                {
                                    let pitch = mapped.RowPitch as usize;
                                    if tex_desc.Format == DXGI_FORMAT_B8G8R8A8_UNORM {
                                        let row_bytes = (w as usize) * 4;
                                        if !mapped.pData.is_null() && pitch >= row_bytes {
                                            let mut out = vec![0u8; row_bytes * (h as usize)];
                                            for row in 0..(h as usize) {
                                                let src_row = std::slice::from_raw_parts(
                                                    (mapped.pData as *const u8).add(row * pitch),
                                                    row_bytes,
                                                );
                                                let dst_row =
                                                    &mut out[row * row_bytes..(row + 1) * row_bytes];
                                                for (s, d) in src_row
                                                    .as_chunks::<4>()
                                                    .0
                                                    .iter()
                                                    .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
                                                {
                                                    d[0] = s[2];
                                                    d[1] = s[1];
                                                    d[2] = s[0];
                                                    d[3] = 255;
                                                }
                                            }
                                            captured = RgbaImage::from_raw(w, h, out);
                                        }
                                    } else if tex_desc.Format == DXGI_FORMAT_R16G16B16A16_FLOAT {
                                        let row_bytes = (w as usize) * 8;
                                        if !mapped.pData.is_null() && pitch >= row_bytes {
                                            let sdr_scale =
                                                query_monitor_sdr_white_scale(&desc.DeviceName);
                                            let total_len =
                                                (h as usize).saturating_sub(1) * pitch + row_bytes;
                                            let mapped_bytes = std::slice::from_raw_parts(
                                                mapped.pData as *const u8,
                                                total_len,
                                            );
                                            captured = super::convert_scrgb_f16_rows_to_rgba(
                                                mapped_bytes,
                                                pitch,
                                                w,
                                                h,
                                                sdr_scale,
                                            );
                                        }
                                    }
                                    context.Unmap(&staging, 0);
                                }
                            }
                        }
                    }
                    let _ = dupl.ReleaseFrame();
                    if captured.is_some() {
                        return captured;
                    }
                }
                return None;
            }
        }
    }
    None
}

unsafe fn alloc_global_bytes(data: &[u8]) -> Result<HGLOBAL, String> {
    // SAFETY: Caller invokes clipboard routines synchronously on a non-empty byte buffer; returned `HGLOBAL` is unlocked cleanly before handover or freed on failure.
    unsafe {
        let hmem = GlobalAlloc(GMEM_MOVEABLE, data.len())
            .map_err(|e| format!("GlobalAlloc failed: {e}"))?;
        let ptr = GlobalLock(hmem) as *mut u8;
        if ptr.is_null() {
            let _ = GlobalFree(Some(hmem));
            return Err("GlobalLock returned null".to_string());
        }
        copy_nonoverlapping(data.as_ptr(), ptr, data.len());
        let _ = GlobalUnlock(hmem);
        Ok(hmem)
    }
}

pub(super) fn hide_window_immediately(_raw_handle: RawWindowHandle) {}

pub(super) fn configure_settings_window(_raw_handle: RawWindowHandle, _titlebar_rgb: (u8, u8, u8)) {}

pub(super) fn resize_window_anchored_top(
    _raw_handle: RawWindowHandle,
    _logical_w: f64,
    _logical_h: f64,
) -> bool {
    false
}

pub(super) fn copy_image_windows_multi_format(img: &RgbaImage) -> Result<(), String> {
    let w = img.width();
    let h = img.height();
    if w == 0 || h == 0 {
        return Err("Cannot copy empty image".to_string());
    }

    let hdr_size = size_of::<BITMAPINFOHEADER>();
    let row_bytes = (w as usize) * 4;
    let dib_len = hdr_size
        .checked_add(
            row_bytes
                .checked_mul(h as usize)
                .ok_or_else(|| "Clipboard DIB size overflow".to_string())?,
        )
        .ok_or_else(|| "Clipboard DIB size overflow".to_string())?;

    // Encode RGB8 PNG in parallel with zero-copy GlobalAlloc DIB construction.
    let mut png_res: Result<Vec<u8>, String> = Err("PNG worker panicked".to_string());
    let mut dib_res: Result<HGLOBAL, String> = Err("DIB not built".to_string());

    std::thread::scope(|scope| {
        let png_handle = scope.spawn(|| {
            let rgb = crate::export::rgba_to_rgb(img.as_raw());
            let mut png_bytes = Vec::new();
            let encoder = PngEncoder::new_with_quality(
                Cursor::new(&mut png_bytes),
                CompressionType::Fast,
                FilterType::Up,
            );
            encoder
                .write_image(&rgb, w, h, image::ExtendedColorType::Rgb8)
                .map_err(|e| format!("PNG clipboard encode failed: {e}"))?;
            Ok(png_bytes)
        });

        dib_res = (|| unsafe {
            let hmem = GlobalAlloc(GMEM_MOVEABLE, dib_len)
                .map_err(|e| format!("GlobalAlloc failed: {e}"))?;
            let ptr = GlobalLock(hmem) as *mut u8;
            if ptr.is_null() {
                let _ = GlobalFree(Some(hmem));
                return Err("GlobalLock returned null".to_string());
            }
            let hdr = BITMAPINFOHEADER {
                biSize: hdr_size as u32,
                biWidth: w as i32,
                biHeight: h as i32, // positive = bottom-up
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: (row_bytes * (h as usize)) as u32,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            };
            copy_nonoverlapping(
                (&hdr as *const BITMAPINFOHEADER).cast::<u8>(),
                ptr,
                hdr_size,
            );
            let dib_pixels = std::slice::from_raw_parts_mut(ptr.add(hdr_size), row_bytes * (h as usize));
            let src = img.as_raw();
            for y in 0..(h as usize) {
                let src_y = (h as usize) - 1 - y;
                let src_row = &src[src_y * row_bytes..(src_y + 1) * row_bytes];
                let dst_row = &mut dib_pixels[y * row_bytes..(y + 1) * row_bytes];
                for (s, d) in src_row
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
                {
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                    d[3] = s[3];
                }
            }
            let _ = GlobalUnlock(hmem);
            Ok(hmem)
        })();

        if let Ok(r) = png_handle.join() {
            png_res = r;
        }
    });

    let h_dib = dib_res?;
    let png_bytes = match png_res {
        Ok(b) => b,
        Err(e) => {
            // SAFETY: `h_dib` was allocated above and not yet handed to `SetClipboardData`.
            unsafe {
                let _ = GlobalFree(Some(h_dib));
            }
            return Err(e);
        }
    };

    // Open clipboard with retry in case another app/clipboard history briefly holds the lock
    let mut opened = false;
    for attempt in 0..5 {
        // SAFETY: `OpenClipboard(None)` opens the Win32 clipboard for the current task.
        if unsafe { OpenClipboard(None) }.is_ok() {
            opened = true;
            break;
        }
        if attempt < 4 {
            std::thread::sleep(Duration::from_millis(15));
        }
    }
    if !opened {
        // SAFETY: `h_dib` was not handed to `SetClipboardData`.
        unsafe {
            let _ = GlobalFree(Some(h_dib));
        }
        return Err("Clipboard is busy (OpenClipboard failed after retries)".to_string());
    }

    // SAFETY: Clipboard is exclusively open on this thread and closed in all paths below.
    unsafe {
        if let Err(e) = EmptyClipboard() {
            let _ = GlobalFree(Some(h_dib));
            let _ = CloseClipboard();
            return Err(format!("EmptyClipboard failed: {e}"));
        }

        if let Err(e) = SetClipboardData(CF_DIB_FORMAT, Some(HANDLE(h_dib.0))) {
            let _ = GlobalFree(Some(h_dib));
            let _ = CloseClipboard();
            return Err(format!("SetClipboardData(CF_DIB) failed: {e}"));
        }

        let png_fmt = RegisterClipboardFormatW(w!("PNG"));
        if png_fmt != 0
            && let Ok(h_png) = alloc_global_bytes(&png_bytes)
            && SetClipboardData(png_fmt, Some(HANDLE(h_png.0))).is_err()
        {
            let _ = GlobalFree(Some(h_png));
        }

        let _ = CloseClipboard();
        Ok(())
    }
}

pub(super) fn copy_text_windows(text: &str) -> Result<(), String> {
    const CF_UNICODETEXT_FORMAT: u32 = 13;
    let utf16: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `utf16` is a contiguous `u16` slice reinterpreted as little-endian bytes for Win32 `CF_UNICODETEXT`.
    let bytes = unsafe {
        std::slice::from_raw_parts(utf16.as_ptr().cast::<u8>(), utf16.len() * size_of::<u16>())
    };
    // SAFETY: `bytes` is a valid slice of null-terminated UTF-16 code units.
    let h_text = unsafe { alloc_global_bytes(bytes) }?;

    let mut opened = false;
    for attempt in 0..5 {
        // SAFETY: `OpenClipboard(None)` opens the Win32 clipboard for the current task.
        if unsafe { OpenClipboard(None) }.is_ok() {
            opened = true;
            break;
        }
        if attempt < 4 {
            std::thread::sleep(Duration::from_millis(15));
        }
    }
    if !opened {
        // SAFETY: `h_text` was not handed to `SetClipboardData`.
        unsafe {
            let _ = GlobalFree(Some(h_text));
        }
        return Err("Clipboard is busy (OpenClipboard failed after retries)".to_string());
    }

    // SAFETY: Clipboard is exclusively open on this thread and closed in all paths below.
    unsafe {
        if let Err(e) = EmptyClipboard() {
            let _ = GlobalFree(Some(h_text));
            let _ = CloseClipboard();
            return Err(format!("EmptyClipboard failed: {e}"));
        }
        if let Err(e) = SetClipboardData(CF_UNICODETEXT_FORMAT, Some(HANDLE(h_text.0))) {
            let _ = GlobalFree(Some(h_text));
            let _ = CloseClipboard();
            return Err(format!("SetClipboardData(CF_UNICODETEXT) failed: {e}"));
        }
        let _ = CloseClipboard();
        Ok(())
    }
}
