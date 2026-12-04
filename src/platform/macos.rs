use std::fs::{self, File, OpenOptions};
use std::os::unix::io::AsRawFd;
use std::path::PathBuf;

use image::RgbaImage;
use objc2::msg_send;
use objc2::runtime::AnyObject;
use raw_window_handle::RawWindowHandle;

use crate::capture::{CapturedScreen, WindowCandidate};

const NS_SCREEN_SAVER_WINDOW_LEVEL: isize = 1000;
const NS_OPENGL_CP_SURFACE_OPACITY: isize = 236;
const NS_WINDOW_SHARING_NONE: isize = 0;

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
    if let RawWindowHandle::AppKit(appkit) = raw_handle {
        // SAFETY: Called on main AppKit thread for a live `ns_view`; `ns_win` is null-checked before `setSharingType:`.
        unsafe {
            let ns_view = appkit.ns_view.as_ptr() as *mut AnyObject;
            let ns_win: *mut AnyObject = msg_send![ns_view, window];
            if !ns_win.is_null() {
                let _: () = msg_send![ns_win, setSharingType: NS_WINDOW_SHARING_NONE];
                return true;
            }
        }
    }
    false
}

pub(super) fn configure_overlay_window(
    raw_handle: RawWindowHandle,
    _physical_bounds: Option<(i32, i32, u32, u32)>,
    transparent: bool,
    _use_layered: bool,
) {
    if let RawWindowHandle::AppKit(appkit) = raw_handle {
        // SAFETY: Called on main AppKit thread right after window creation; pointers are null-checked before ObjC messaging.
        unsafe {
            let ns_view = appkit.ns_view.as_ptr() as *mut AnyObject;
            let ns_win: *mut AnyObject = msg_send![ns_view, window];
            if !ns_win.is_null() {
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

pub(super) fn copy_image_windows_multi_format(_img: &RgbaImage) -> Option<Result<(), String>> {
    None
}
