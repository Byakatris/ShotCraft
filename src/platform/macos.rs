use std::fs;
use std::path::PathBuf;

use image::RgbaImage;
use objc2::encode::{Encode, Encoding};
use objc2::msg_send;
use objc2::runtime::AnyObject;
use raw_window_handle::RawWindowHandle;

use crate::capture::{CapturedScreen, WindowCandidate};

const NS_SCREEN_SAVER_WINDOW_LEVEL: isize = 1000;
const NS_OPENGL_CP_SURFACE_OPACITY: isize = 236;
const NS_WINDOW_SHARING_NONE: usize = 0;
const NS_TITLEBAR_SEPARATOR_STYLE_NONE: isize = 1;
const NS_WINDOW_TOOLBAR_STYLE_UNIFIED_COMPACT: isize = 4;
const NS_VIEW_LAYER_CONTENTS_PLACEMENT_TOP_LEFT: isize = 11;

/// SAFETY: Caller must be on the main AppKit thread with a live `RawWindowHandle`.
unsafe fn ns_window_from_raw(raw_handle: RawWindowHandle) -> Option<(*mut AnyObject, *mut AnyObject)> {
    if let RawWindowHandle::AppKit(appkit) = raw_handle {
        let ns_view = appkit.ns_view.as_ptr() as *mut AnyObject;
        // SAFETY: `ns_view` is a live `NSView` owned by the caller's window on the main thread.
        let ns_win: *mut AnyObject = unsafe { msg_send![ns_view, window] };
        if !ns_win.is_null() {
            return Some((ns_view, ns_win));
        }
    }
    None
}

fn launch_agent_path() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join("Library/LaunchAgents/com.shotcraft.app.plist"))
}

pub(super) fn is_launch_at_startup() -> bool {
    launch_agent_path().is_some_and(|p| p.exists())
}

pub(super) fn set_launch_at_startup(enabled: bool) -> Result<(), String> {
    let Some(plist) = launch_agent_path() else {
        return Err("Home directory unavailable".to_string());
    };
    if enabled {
        let exe = std::env::current_exe()
            .map_err(|e| format!("Failed to locate executable: {e}"))?;
        if let Some(parent) = plist.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let exe_str = exe
            .to_string_lossy()
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let body = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <plist version=\"1.0\">\n\
             <dict>\n\
               <key>Label</key><string>com.shotcraft.app</string>\n\
               <key>ProgramArguments</key><array><string>{exe_str}</string></array>\n\
               <key>RunAtLoad</key><true/>\n\
             </dict>\n\
             </plist>\n"
        );
        fs::write(&plist, body).map_err(|e| e.to_string())
    } else {
        let _ = fs::remove_file(plist);
        Ok(())
    }
}

pub(super) fn cursor_position() -> Option<(i32, i32)> {
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: f64,
        y: f64,
    }
    // SAFETY: CoreGraphics / CoreFoundation C FFI functions linked on macOS.
    unsafe extern "C" {
        fn CGEventCreate(source: *const std::ffi::c_void) -> *const std::ffi::c_void;
        fn CGEventGetLocation(event: *const std::ffi::c_void) -> CGPoint;
        fn CFRelease(cf: *const std::ffi::c_void);
    }
    // SAFETY: `CGEventCreate(null)` returns null or an owned CGEventRef released after `CGEventGetLocation`.
    unsafe {
        let ev = CGEventCreate(std::ptr::null());
        if ev.is_null() {
            return None;
        }
        let pt = CGEventGetLocation(ev);
        CFRelease(ev);
        Some((pt.x.round() as i32, pt.y.round() as i32))
    }
}

pub(super) fn is_shift_key_down() -> bool {
    false
}

#[allow(dead_code)]
pub(super) fn is_ctrl_key_down() -> bool {
    false
}

pub(super) fn monitor_work_area_and_scale(_anchor_px: (i32, i32)) -> ((i32, i32, i32, i32), f32) {
    ((0, 0, 1920, 1080), 1.0)
}

pub(super) fn exclude_window_from_capture(raw_handle: RawWindowHandle) -> bool {
    // SAFETY: Called on main AppKit thread; `ns_window_from_raw` validates non-null `ns_win`.
    unsafe {
        if let Some((_, ns_win)) = ns_window_from_raw(raw_handle) {
            let _: () = msg_send![ns_win, setSharingType: NS_WINDOW_SHARING_NONE];
            return true;
        }
    }
    false
}

pub(super) fn hide_window_immediately(raw_handle: RawWindowHandle) {
    // SAFETY: Called on main AppKit thread; `ns_window_from_raw` validates non-null `ns_win`.
    unsafe {
        if let Some((_, ns_win)) = ns_window_from_raw(raw_handle) {
            let _: () = msg_send![ns_win, orderOut: std::ptr::null_mut::<AnyObject>()];
        }
    }
}

pub(super) fn configure_overlay_window(
    raw_handle: RawWindowHandle,
    _physical_bounds: Option<(i32, i32, u32, u32)>,
    transparent: bool,
    _mode: super::OverlayWinMode,
) {
    // SAFETY: Called on main AppKit thread right after window creation; pointers are null-checked before ObjC messaging.
    unsafe {
        if let Some((ns_view, ns_win)) = ns_window_from_raw(raw_handle) {
            let _: () = msg_send![ns_win, setLevel: NS_SCREEN_SAVER_WINDOW_LEVEL];
            if transparent {
                let _: () = msg_send![ns_win, setHasShadow: false];
                let _: () = msg_send![ns_win, setOpaque: false];
                if let Some(ns_color_cls) = objc2::runtime::AnyClass::get(c"NSColor") {
                    let clear: *mut AnyObject = msg_send![ns_color_cls, clearColor];
                    let _: () = msg_send![ns_win, setBackgroundColor: clear];
                }
                let layer: *mut AnyObject = msg_send![ns_view, layer];
                if !layer.is_null() {
                    let _: () = msg_send![layer, setOpaque: false];
                }
            }
        }
    }
}

pub(super) fn configure_settings_window(
    raw_handle: RawWindowHandle,
    titlebar_rgb: (u8, u8, u8),
    is_dark: bool,
) {
    // SAFETY: Called on main AppKit thread right after window creation; pointers & macOS 11+ selectors are checked before ObjC messaging.
    unsafe {
        if let Some((ns_view, ns_win)) = ns_window_from_raw(raw_handle) {
            let _: () = msg_send![ns_view, setLayerContentsPlacement: NS_VIEW_LAYER_CONTENTS_PLACEMENT_TOP_LEFT];
            let _: () = msg_send![ns_win, setTitlebarAppearsTransparent: true];
            let has_sep_style: bool =
                msg_send![ns_win, respondsToSelector: objc2::sel!(setTitlebarSeparatorStyle:)];
            if has_sep_style {
                let _: () =
                    msg_send![ns_win, setTitlebarSeparatorStyle: NS_TITLEBAR_SEPARATOR_STYLE_NONE];
            }
            if let (Some(ns_toolbar_cls), Some(ns_string_cls)) = (
                objc2::runtime::AnyClass::get(c"NSToolbar"),
                objc2::runtime::AnyClass::get(c"NSString"),
            ) {
                let ident: *mut AnyObject = msg_send![
                    ns_string_cls,
                    stringWithUTF8String: c"ShotCraftSettingsToolbar".as_ptr()
                ];
                if !ident.is_null() {
                    let alloc: *mut AnyObject = msg_send![ns_toolbar_cls, alloc];
                    if !alloc.is_null() {
                        let toolbar: *mut AnyObject = msg_send![alloc, initWithIdentifier: ident];
                        if !toolbar.is_null() {
                            let _: () = msg_send![toolbar, setShowsBaselineSeparator: false];
                            let _: () = msg_send![ns_win, setToolbar: toolbar];
                            let has_tb_style: bool =
                                msg_send![ns_win, respondsToSelector: objc2::sel!(setToolbarStyle:)];
                            if has_tb_style {
                                let _: () = msg_send![
                                    ns_win,
                                    setToolbarStyle: NS_WINDOW_TOOLBAR_STYLE_UNIFIED_COMPACT
                                ];
                            }
                            let _: () = msg_send![toolbar, release];
                        }
                    }
                }
            }
            update_settings_window_theme(raw_handle, titlebar_rgb, is_dark);
        }
    }
}

pub(super) fn update_settings_window_theme(
    raw_handle: RawWindowHandle,
    titlebar_rgb: (u8, u8, u8),
    is_dark: bool,
) {
    // SAFETY: Called on main AppKit thread; checks classes and selectors before ObjC messaging.
    unsafe {
        if let Some((_, ns_win)) = ns_window_from_raw(raw_handle) {
            if let Some(ns_color_cls) = objc2::runtime::AnyClass::get(c"NSColor") {
                let (r, g, b) = titlebar_rgb;
                let col: *mut AnyObject = msg_send![
                    ns_color_cls,
                    colorWithSRGBRed: (r as f64 / 255.0),
                    green: (g as f64 / 255.0),
                    blue: (b as f64 / 255.0),
                    alpha: 1.0_f64
                ];
                if !col.is_null() {
                    let _: () = msg_send![ns_win, setBackgroundColor: col];
                }
            }
            if let (Some(ns_app_cls), Some(ns_str_cls)) = (
                objc2::runtime::AnyClass::get(c"NSAppearance"),
                objc2::runtime::AnyClass::get(c"NSString"),
            ) {
                let has_app_sel: bool =
                    msg_send![ns_win, respondsToSelector: objc2::sel!(setAppearance:)];
                if has_app_sel {
                    let name_c = if is_dark {
                        c"NSAppearanceNameDarkAqua".as_ptr()
                    } else {
                        c"NSAppearanceNameAqua".as_ptr()
                    };
                    let ns_name: *mut AnyObject =
                        msg_send![ns_str_cls, stringWithUTF8String: name_c];
                    if !ns_name.is_null() {
                        let appearance: *mut AnyObject =
                            msg_send![ns_app_cls, appearanceNamed: ns_name];
                        if !appearance.is_null() {
                            let _: () = msg_send![ns_win, setAppearance: appearance];
                        }
                    }
                }
            }
        }
    }
}

pub(super) fn resize_window_anchored_top(
    raw_handle: RawWindowHandle,
    logical_w: f64,
    logical_h: f64,
) -> bool {
    if !logical_w.is_finite() || !logical_h.is_finite() || logical_w <= 0.0 || logical_h <= 0.0 {
        return false;
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NsPoint {
        x: f64,
        y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NsSize {
        width: f64,
        height: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NsRect {
        origin: NsPoint,
        size: NsSize,
    }
    // SAFETY: 64-bit Apple AppKit `CGPoint`/`CGSize`/`CGRect` layout and ObjC encodings match `NSPoint`/`NSSize`/`NSRect`.
    unsafe impl Encode for NsPoint {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }
    // SAFETY: Matches 64-bit Apple `CGSize` / `NSSize`.
    unsafe impl Encode for NsSize {
        const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
    }
    // SAFETY: Matches 64-bit Apple `CGRect` / `NSRect`.
    unsafe impl Encode for NsRect {
        const ENCODING: Encoding =
            Encoding::Struct("CGRect", &[NsPoint::ENCODING, NsSize::ENCODING]);
    }

    // SAFETY: Called on main AppKit thread; `ns_window_from_raw` validates non-null `ns_win`.
    unsafe {
        if let Some((_, ns_win)) = ns_window_from_raw(raw_handle) {
            let old_frame: NsRect = msg_send![ns_win, frame];
            let old_content: NsRect = msg_send![ns_win, contentRectForFrameRect: old_frame];
            if old_content.size.width > 0.0 && old_content.size.height > 0.0 {
                let delta_w = logical_w - old_content.size.width;
                let delta_h = logical_h - old_content.size.height;
                let new_frame = NsRect {
                    origin: NsPoint {
                        x: old_frame.origin.x,
                        y: old_frame.origin.y - delta_h,
                    },
                    size: NsSize {
                        width: old_frame.size.width + delta_w,
                        height: old_frame.size.height + delta_h,
                    },
                };
                if let Some(cat_cls) = objc2::runtime::AnyClass::get(c"CATransaction") {
                    let _: () = msg_send![cat_cls, begin];
                    let _: () = msg_send![cat_cls, setDisableActions: true];
                    let _: () = msg_send![ns_win, setFrame: new_frame, display: false];
                    let _: () = msg_send![cat_cls, commit];
                    let _: () = msg_send![cat_cls, flush];
                } else {
                    let _: () = msg_send![ns_win, setFrame: new_frame, display: false];
                }
                return true;
            }
        }
    }
    false
}

pub(super) fn set_window_foreground(_raw_handle: RawWindowHandle) {}

pub(super) fn configure_transparent_gl_context() {
    // SAFETY: Current OpenGL context is active on this thread; `ctx` is null-checked before `setValues:forParameter:`.
    unsafe {
        if let Some(cls) = objc2::runtime::AnyClass::get(c"NSOpenGLContext") {
            let ctx: *mut AnyObject = msg_send![cls, currentContext];
            if !ctx.is_null() {
                let zero: i32 = 0;
                let _: () = msg_send![
                    ctx,
                    setValues: &zero as *const i32,
                    forParameter: NS_OPENGL_CP_SURFACE_OPACITY
                ];
            }
        }
    }
}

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
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: f64,
        y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGSize {
        width: f64,
        height: f64,
    }
    // SAFETY: CoreGraphics C FFI functions linked on macOS.
    unsafe extern "C" {
        fn CGGetDisplaysWithPoint(
            point: CGPoint,
            max_displays: u32,
            displays: *mut u32,
            matching_count: *mut u32,
        ) -> i32;
        fn CGDisplayScreenSize(display: u32) -> CGSize;
    }
    let pt = CGPoint {
        x: f64::from(x) + f64::from(w) * 0.5,
        y: f64::from(y) + f64::from(h) * 0.5,
    };
    let mut display_id = 0u32;
    let mut count = 0u32;
    // SAFETY: Valid stack out-pointers for single display query.
    let err = unsafe { CGGetDisplaysWithPoint(pt, 1, &mut display_id, &mut count) };
    if err != 0 || count == 0 {
        return None;
    }
    // SAFETY: `display_id` is a valid CoreGraphics display ID returned by `CGGetDisplaysWithPoint`.
    let sz = unsafe { CGDisplayScreenSize(display_id) };
    super::orient_physical_mm(sz.width as f32, sz.height as f32, w, h)
}
