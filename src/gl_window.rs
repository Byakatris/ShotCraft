use std::ffi::CString;
use std::num::NonZeroU32;
use std::panic::{self, AssertUnwindSafe};
use std::sync::Arc;

use glutin::config::{ColorBufferType, ConfigTemplateBuilder, GlConfig};
use glutin::context::{
    ContextApi, ContextAttributesBuilder, NotCurrentGlContext, PossiblyCurrentContext,
    PossiblyCurrentGlContext,
};
use glutin::display::{GetGlDisplay, GlDisplay};
use glutin::surface::{GlSurface, Surface, SurfaceAttributesBuilder, SwapInterval, WindowSurface};
use glutin_winit::DisplayBuilder;
use raw_window_handle::HasWindowHandle;
use winit::dpi::PhysicalSize;
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::window::{Window, WindowAttributes, WindowId};

use crate::diagnostics;

/// AppKit `NSScreenSaverWindowLevel` / `kCGScreenSaverWindowLevel` (1000) keeps capture overlays above menus and dock.
#[cfg(target_os = "macos")]
const NS_SCREEN_SAVER_WINDOW_LEVEL: isize = 1000;

/// AppKit `NSOpenGLContextParameterSurfaceOpacity` (236) controls whether the GL drawable composites with alpha.
#[cfg(target_os = "macos")]
const NS_OPENGL_CP_SURFACE_OPACITY: isize = 236;

#[derive(Clone, Copy)]
pub enum WindowChrome {
    Standard,
    Overlay {
        transparent: bool,
        #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
        physical_bounds: Option<(i32, i32, u32, u32)>,
    },
}

/// Rank candidate GL configurations so hardware-accelerated, double-buffered RGBA8 configs beat software/float fallbacks.
fn gl_config_score(
    hardware_accelerated: bool,
    supports_transparency: Option<bool>,
    alpha_size: u8,
    is_rgb8: bool,
    float_pixels: bool,
    num_samples: u8,
    transparent: bool,
) -> (u8, u8, u8, u8, u8, u8) {
    let hw = u8::from(hardware_accelerated);
    let transp = if transparent {
        match supports_transparency {
            Some(true) => 2,
            None => 1,
            Some(false) => 0,
        }
    } else {
        0
    };
    let alpha = if transparent {
        u8::from(alpha_size >= 8)
    } else {
        0
    };
    let non_float = u8::from(!float_pixels);
    let rgb8 = u8::from(is_rgb8);
    let samples = u8::MAX.saturating_sub(num_samples);
    (hw, transp, alpha, non_float, rgb8, samples)
}

/// Clamp RGB channels to `<= alpha` so `[B, G, R, A]` strictly satisfies Win32 `AC_SRC_ALPHA` premultiplied alpha.
#[cfg(any(target_os = "windows", test))]
fn clamp_premultiplied_bgra(pixels: &mut [u8]) {
    for px in pixels.as_chunks_mut::<4>().0 {
        let a = px[3];
        if px[0] > a {
            px[0] = a;
        }
        if px[1] > a {
            px[1] = a;
        }
        if px[2] > a {
            px[2] = a;
        }
    }
}

/// Shared OpenGL + egui window wrapper handling context creation, resizing, painting, and cleanup.
pub struct GlEguiWindow {
    pub window: Window,
    gl_context: PossiblyCurrentContext,
    gl_surface: Surface<WindowSurface>,
    gl: Arc<glow::Context>,
    pub egui_ctx: egui::Context,
    pub egui_state: egui_winit::State,
    egui_painter: egui_glow::Painter,
    #[cfg(target_os = "windows")]
    overlay_physical_bounds: Option<(i32, i32, u32, u32)>,
    #[cfg(target_os = "windows")]
    layered: Option<WindowsLayeredPresenter>,
    gl_error_logged: bool,
}

impl GlEguiWindow {
    pub fn open(
        event_loop: &ActiveEventLoop,
        win_attrs: WindowAttributes,
        chrome: WindowChrome,
        disable_vsync: bool,
        configure_ctx: impl FnOnce(&egui::Context),
    ) -> Result<Self, String> {
        let is_overlay = matches!(chrome, WindowChrome::Overlay { .. });
        let transparent = matches!(
            chrome,
            WindowChrome::Overlay {
                transparent: true,
                ..
            }
        );
        #[cfg(target_os = "windows")]
        let overlay_physical_bounds = match chrome {
            WindowChrome::Overlay {
                physical_bounds, ..
            } => physical_bounds,
            WindowChrome::Standard => None,
        };
        #[allow(unused_mut)]
        let mut win_attrs = if is_overlay {
            win_attrs.with_visible(false)
        } else {
            win_attrs
        };
        #[cfg(target_os = "windows")]
        if transparent {
            // Avoid winit's legacy DwmEnableBlurBehindWindow path; transparent overlays use WS_EX_LAYERED + UpdateLayeredWindow.
            win_attrs = win_attrs.with_transparent(false);
        }

        let gl_transparent = transparent && !cfg!(target_os = "windows");
        let mut template = ConfigTemplateBuilder::new()
            .with_single_buffering(false)
            .prefer_hardware_accelerated(Some(true));
        if gl_transparent {
            template = template.with_alpha_size(8).with_transparency(true);
        }

        let built = panic::catch_unwind(AssertUnwindSafe(|| {
            DisplayBuilder::new()
                .with_window_attributes(Some(win_attrs))
                .build(event_loop, template, |configs| {
                    configs
                        .reduce(|accum, config| {
                            let score_cfg = |c: &glutin::config::Config| {
                                let is_rgb8 = matches!(
                                    c.color_buffer_type(),
                                    Some(ColorBufferType::Rgb {
                                        r_size: 8,
                                        g_size: 8,
                                        b_size: 8
                                    })
                                );
                                gl_config_score(
                                    c.hardware_accelerated(),
                                    c.supports_transparency(),
                                    c.alpha_size(),
                                    is_rgb8,
                                    c.float_pixels(),
                                    c.num_samples(),
                                    gl_transparent,
                                )
                            };
                            if score_cfg(&config) > score_cfg(&accum) {
                                config
                            } else {
                                accum
                            }
                        })
                        .expect("No GL config found")
                })
        }));

        let (window, gl_config) = match built {
            Ok(Ok(pair)) => pair,
            Ok(Err(e)) => return Err(format!("Failed to create window: {e}")),
            Err(_) => return Err("No compatible OpenGL configuration found".to_string()),
        };

        let window = window.ok_or_else(|| "Window was not created".to_string())?;
        let raw_handle = window
            .window_handle()
            .map_err(|e| format!("Window handle error: {e}"))?
            .as_raw();

        #[cfg(target_os = "macos")]
        if let WindowChrome::Overlay { transparent, .. } = chrome {
            configure_macos_ns_window(raw_handle, transparent);
        }
        #[cfg(target_os = "windows")]
        if let WindowChrome::Overlay {
            transparent,
            physical_bounds,
        } = chrome
        {
            configure_windows_overlay_window(raw_handle, physical_bounds, transparent);
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let _ = chrome;

        let gl_display = gl_config.display();
        let context_attrs = ContextAttributesBuilder::new()
            .with_context_api(ContextApi::OpenGl(None))
            .build(Some(raw_handle));

        // SAFETY: `gl_display`, `gl_config`, and `context_attrs` are valid glutin objects tied to the live `raw_handle` window.
        let not_current = unsafe {
            gl_display
                .create_context(&gl_config, &context_attrs)
                .map_err(|e| format!("GL context error: {e}"))?
        };

        let size = window.inner_size();
        let w_nz = NonZeroU32::new(size.width.max(1)).ok_or("Invalid window width")?;
        let h_nz = NonZeroU32::new(size.height.max(1)).ok_or("Invalid window height")?;
        let attrs =
            SurfaceAttributesBuilder::<WindowSurface>::new().build(raw_handle, w_nz, h_nz);
        // SAFETY: `raw_handle` remains alive for the duration of `window` (`GlEguiWindow` owns `window` and drops `egui_painter` before `window`).
        let gl_surface = unsafe {
            gl_display
                .create_window_surface(&gl_config, &attrs)
                .map_err(|e| format!("GL surface error: {e}"))?
        };
        let gl_context = not_current
            .make_current(&gl_surface)
            .map_err(|e| format!("Make current error: {e}"))?;

        if disable_vsync {
            let _ = gl_surface.set_swap_interval(&gl_context, SwapInterval::DontWait);
        }

        #[cfg(target_os = "macos")]
        if transparent {
            configure_macos_transparent_gl_context();
        }

        // SAFETY: `gl_context` is current on this thread and `gl_display` stays valid while resolving OpenGL symbols.
        let gl = Arc::new(unsafe {
            glow::Context::from_loader_function(|s| {
                let Ok(c) = CString::new(s) else {
                    return std::ptr::null();
                };
                gl_display.get_proc_address(&c) as *const _
            })
        });

        #[cfg(target_os = "windows")]
        let layered = if transparent {
            Some(WindowsLayeredPresenter::new(
                &gl,
                size.width.max(1),
                size.height.max(1),
            )?)
        } else {
            None
        };

        #[cfg(target_os = "windows")]
        let should_swap_initial = layered.is_none();
        #[cfg(not(target_os = "windows"))]
        let should_swap_initial = true;

        if should_swap_initial {
            let initial_alpha = if transparent { 0.0 } else { 1.0 };
            // SAFETY: `gl_context` is current on this thread; `viewport`, `clear_color`, and `clear` operate on the active default framebuffer with no pointer arguments.
            unsafe {
                use glow::HasContext;
                gl.viewport(0, 0, size.width as i32, size.height as i32);
                gl.clear_color(0.0, 0.0, 0.0, initial_alpha);
                gl.clear(glow::COLOR_BUFFER_BIT);
            }
            let _ = gl_surface.swap_buffers(&gl_context);
        }

        let egui_ctx = egui::Context::default();
        configure_ctx(&egui_ctx);

        let egui_state = egui_winit::State::new(
            egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            None,
            None,
        );
        let egui_painter = egui_glow::Painter::new(gl.clone(), "", None, false)
            .map_err(|e| format!("egui_glow error: {e}"))?;

        Ok(Self {
            window,
            gl_context,
            gl_surface,
            gl,
            egui_ctx,
            egui_state,
            egui_painter,
            #[cfg(target_os = "windows")]
            overlay_physical_bounds,
            #[cfg(target_os = "windows")]
            layered,
            gl_error_logged: false,
        })
    }

    pub fn window_id(&self) -> WindowId {
        self.window.id()
    }

    pub fn make_current(&self) {
        let _ = self.gl_context.make_current(&self.gl_surface);
    }

    pub fn handle_resize(&mut self, width: u32, height: u32) {
        if let (Some(w), Some(h)) = (NonZeroU32::new(width), NonZeroU32::new(height)) {
            self.make_current();
            self.gl_surface.resize(&self.gl_context, w, h);
        }
    }

    pub fn sync_surface_size(&mut self) {
        let size = self.window.inner_size();
        self.handle_resize(size.width, size.height);
    }

    pub fn enforce_overlay_bounds(&mut self) {
        #[cfg(target_os = "windows")]
        if let Some((x, y, w, h)) = self.overlay_physical_bounds {
            let target_pos = winit::dpi::PhysicalPosition::new(x, y);
            let target_size = PhysicalSize::new(w.max(1), h.max(1));
            let pos_drifted = self.window.outer_position().ok() != Some(target_pos);
            let size_drifted = self.window.inner_size() != target_size;
            if (pos_drifted || size_drifted)
                && let Ok(handle) = self.window.window_handle()
                && let raw_window_handle::RawWindowHandle::Win32(win32) = handle.as_raw()
            {
                apply_windows_overlay_pos(win32.hwnd.get(), x, y, w, h);
            }
        }
        self.sync_surface_size();
    }

    pub fn on_window_event(&mut self, event: &WindowEvent) -> bool {
        match event {
            WindowEvent::Resized(PhysicalSize { width, height }) => {
                self.handle_resize(*width, *height);
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                self.sync_surface_size();
            }
            _ => {}
        }
        self.egui_state
            .on_window_event(&self.window, event)
            .repaint
    }

    pub fn take_egui_input(&mut self) -> egui::RawInput {
        self.egui_state.take_egui_input(&self.window)
    }

    pub fn paint_frame(&mut self, clear_rgba: [f32; 4], full_output: egui::FullOutput) -> bool {
        self.egui_state
            .handle_platform_output(&self.window, full_output.platform_output);

        let clipped = self
            .egui_ctx
            .tessellate(full_output.shapes, full_output.pixels_per_point);

        let size = self.window.inner_size();
        let w = size.width.max(1);
        let h = size.height.max(1);

        #[cfg(target_os = "windows")]
        if let Some(layered) = self.layered.as_mut() {
            if let Err(e) = layered.ensure_size(&self.gl, w, h) {
                if !self.gl_error_logged {
                    self.gl_error_logged = true;
                    diagnostics::log_error("gl_window.layered_resize", &e);
                }
            } else {
                // SAFETY: `self.gl_context` is current, `layered.fbo` is complete for `[w, h]`, and GL state calls take no pointer arguments.
                unsafe {
                    use glow::HasContext;
                    self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(layered.fbo));
                    self.gl.disable(glow::SCISSOR_TEST);
                    self.gl.color_mask(true, true, true, true);
                    self.gl.viewport(0, 0, w as i32, h as i32);
                    self.gl
                        .clear_color(clear_rgba[0], clear_rgba[1], clear_rgba[2], clear_rgba[3]);
                    self.gl.clear(glow::COLOR_BUFFER_BIT);
                }

                self.egui_painter.paint_and_update_textures(
                    [w, h],
                    full_output.pixels_per_point,
                    &clipped,
                    &full_output.textures_delta,
                );

                let (dst_x, dst_y) = self
                    .overlay_physical_bounds
                    .map(|(x, y, _, _)| (x, y))
                    .or_else(|| self.window.outer_position().ok().map(|p| (p.x, p.y)))
                    .unwrap_or((0, 0));

                if let Ok(handle) = self.window.window_handle()
                    && let raw_window_handle::RawWindowHandle::Win32(win32) = handle.as_raw()
                    && let Err(e) = layered.present(&self.gl, win32.hwnd.get(), dst_x, dst_y)
                    && !self.gl_error_logged
                {
                    self.gl_error_logged = true;
                    diagnostics::log_error("gl_window.layered_present", &e);
                }
            }

            return full_output
                .viewport_output
                .values()
                .any(|v| v.repaint_delay.is_zero());
        }

        // SAFETY: `self.gl_context` was made current for this window before `paint_frame`, and `disable`/`color_mask`/`viewport`/`clear_color`/`clear` are standard GL calls with no pointer arguments.
        unsafe {
            use glow::HasContext;
            self.gl.disable(glow::SCISSOR_TEST);
            self.gl.color_mask(true, true, true, true);
            self.gl.viewport(0, 0, w as i32, h as i32);
            self.gl
                .clear_color(clear_rgba[0], clear_rgba[1], clear_rgba[2], clear_rgba[3]);
            self.gl.clear(glow::COLOR_BUFFER_BIT);
        }

        self.egui_painter.paint_and_update_textures(
            [w, h],
            full_output.pixels_per_point,
            &clipped,
            &full_output.textures_delta,
        );
        if let Err(e) = self.gl_surface.swap_buffers(&self.gl_context)
            && !self.gl_error_logged
        {
            self.gl_error_logged = true;
            diagnostics::log_error("gl_window.swap_buffers", &format!("{e}"));
        }

        full_output
            .viewport_output
            .values()
            .any(|v| v.repaint_delay.is_zero())
    }
}

impl Drop for GlEguiWindow {
    fn drop(&mut self) {
        self.make_current();
        #[cfg(target_os = "windows")]
        if let Some(mut layered) = self.layered.take() {
            layered.destroy(&self.gl);
        }
        self.egui_painter.destroy();
    }
}

#[cfg(target_os = "macos")]
fn configure_macos_ns_window(raw_handle: raw_window_handle::RawWindowHandle, transparent: bool) {
    if let raw_window_handle::RawWindowHandle::AppKit(appkit) = raw_handle {
        // SAFETY: Called on the main AppKit thread right after window creation; `appkit.ns_view` is non-null, and every ObjC return pointer (`ns_win`, `layer`) is null-checked before messaging.
        unsafe {
            let ns_view = appkit.ns_view.as_ptr() as *mut objc2::runtime::AnyObject;
            let ns_win: *mut objc2::runtime::AnyObject = objc2::msg_send![ns_view, window];
            if !ns_win.is_null() {
                let _: () = objc2::msg_send![ns_win, setLevel: NS_SCREEN_SAVER_WINDOW_LEVEL];
                if transparent {
                    let _: () = objc2::msg_send![ns_win, setHasShadow: false];
                    let _: () = objc2::msg_send![ns_win, setOpaque: false];
                    if let Some(ns_color_cls) = objc2::runtime::AnyClass::get(c"NSColor") {
                        let clear: *mut objc2::runtime::AnyObject =
                            objc2::msg_send![ns_color_cls, clearColor];
                        let _: () = objc2::msg_send![ns_win, setBackgroundColor: clear];
                    }
                    let layer: *mut objc2::runtime::AnyObject = objc2::msg_send![ns_view, layer];
                    if !layer.is_null() {
                        let _: () = objc2::msg_send![layer, setOpaque: false];
                    }
                }
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn configure_macos_transparent_gl_context() {
    // SAFETY: Invoked on the thread where `gl_context` is current; `ctx` is null-checked and `&zero` points to a valid stack `i32` (`GLint`) for the synchronous `setValues:forParameter:` call.
    unsafe {
        if let Some(cls) = objc2::runtime::AnyClass::get(c"NSOpenGLContext") {
            let ctx: *mut objc2::runtime::AnyObject = objc2::msg_send![cls, currentContext];
            if !ctx.is_null() {
                let zero: i32 = 0;
                let _: () = objc2::msg_send![
                    ctx,
                    setValues: &zero as *const i32,
                    forParameter: NS_OPENGL_CP_SURFACE_OPACITY
                ];
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn apply_windows_overlay_pos(hwnd: isize, x: i32, y: i32, w: u32, h: u32) {
    #[link(name = "user32")]
    // SAFETY: Standard Win32 user32 `SetWindowPos` import with matching `system` ABI signature.
    unsafe extern "system" {
        fn SetWindowPos(
            hwnd: isize,
            hwnd_insert_after: isize,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            u_flags: u32,
        ) -> i32;
    }
    const HWND_TOPMOST: isize = -1;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const SWP_FRAMECHANGED: u32 = 0x0020;
    let cx = w.clamp(1, i32::MAX as u32) as i32;
    let cy = h.clamp(1, i32::MAX as u32) as i32;
    // SAFETY: `hwnd` is a live Win32 `HWND` owned by the current thread for `window`, and `SetWindowPos` takes only integer coordinates and flags.
    unsafe {
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y,
            cx,
            cy,
            SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

#[cfg(target_os = "windows")]
fn ensure_win_layered_exstyle(hwnd: isize) {
    #[link(name = "user32")]
    // SAFETY: Standard Win32 user32 `GetWindowLongPtrW` and `SetWindowLongPtrW` imports with matching `system` ABI signatures.
    unsafe extern "system" {
        fn GetWindowLongPtrW(hwnd: isize, n_index: i32) -> isize;
        fn SetWindowLongPtrW(hwnd: isize, n_index: i32, dw_new_long: isize) -> isize;
    }
    const GWL_EXSTYLE: i32 = -20;
    const WS_EX_LAYERED: isize = 0x0008_0000;
    // SAFETY: `hwnd` is a live Win32 `HWND` owned by the current thread; reading/updating `GWL_EXSTYLE` takes only integer values.
    unsafe {
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        if (ex_style & WS_EX_LAYERED) == 0 {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex_style | WS_EX_LAYERED);
        }
    }
}

#[cfg(target_os = "windows")]
fn configure_windows_overlay_window(
    raw_handle: raw_window_handle::RawWindowHandle,
    physical_bounds: Option<(i32, i32, u32, u32)>,
    transparent: bool,
) {
    if let raw_window_handle::RawWindowHandle::Win32(win32) = raw_handle {
        #[link(name = "dwmapi")]
        // SAFETY: Standard Win32 dwmapi `DwmSetWindowAttribute` import with matching `system` ABI signature.
        unsafe extern "system" {
            fn DwmSetWindowAttribute(
                hwnd: isize,
                dw_attribute: u32,
                pv_attribute: *const std::ffi::c_void,
                cb_attribute: u32,
            ) -> i32;
        }
        const DWMWA_TRANSITIONS_FORCEDISABLED: u32 = 3;
        let disable: u32 = 1;
        let hwnd = win32.hwnd.get();
        // SAFETY: `hwnd` is a live Win32 `HWND` and `&disable` points to a valid stack `u32` of size 4 bytes for the synchronous `DwmSetWindowAttribute` call.
        unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                (&disable as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            );
        }
        if transparent {
            ensure_win_layered_exstyle(hwnd);
        }
        if let Some((x, y, w, h)) = physical_bounds {
            apply_windows_overlay_pos(hwnd, x, y, w, h);
        }
    }
}

#[cfg(target_os = "windows")]
mod win_layered {
    use std::ffi::c_void;

    use glow::HasContext;

    use super::{clamp_premultiplied_bgra, ensure_win_layered_exstyle};

    #[repr(C)]
    struct BitmapInfoHeader {
        bi_size: u32,
        bi_width: i32,
        bi_height: i32,
        bi_planes: u16,
        bi_bit_count: u16,
        bi_compression: u32,
        bi_size_image: u32,
        bi_x_pels_per_meter: i32,
        bi_y_pels_per_meter: i32,
        bi_clr_used: u32,
        bi_clr_important: u32,
    }

    #[repr(C)]
    struct RgbQuad {
        rgb_blue: u8,
        rgb_green: u8,
        rgb_red: u8,
        rgb_reserved: u8,
    }

    #[repr(C)]
    struct BitmapInfo {
        bmi_header: BitmapInfoHeader,
        bmi_colors: [RgbQuad; 1],
    }

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct Size {
        cx: i32,
        cy: i32,
    }

    #[repr(C)]
    struct BlendFunction {
        blend_op: u8,
        blend_flags: u8,
        source_constant_alpha: u8,
        alpha_format: u8,
    }

    #[link(name = "gdi32")]
    // SAFETY: Standard Win32 gdi32 imports with matching `system` ABI signatures.
    unsafe extern "system" {
        fn CreateCompatibleDC(hdc: isize) -> isize;
        fn DeleteDC(hdc: isize) -> i32;
        fn SelectObject(hdc: isize, h: isize) -> isize;
        fn DeleteObject(ho: isize) -> i32;
        fn CreateDIBSection(
            hdc: isize,
            pbmi: *const BitmapInfo,
            usage: u32,
            ppv_bits: *mut *mut c_void,
            h_section: isize,
            offset: u32,
        ) -> isize;
    }

    #[link(name = "user32")]
    // SAFETY: Standard Win32 user32 `UpdateLayeredWindow` import with matching `system` ABI signature.
    unsafe extern "system" {
        fn UpdateLayeredWindow(
            hwnd: isize,
            hdc_dst: isize,
            ppt_dst: *const Point,
            psize: *const Size,
            hdc_src: isize,
            ppt_src: *const Point,
            cr_key: u32,
            pblend: *const BlendFunction,
            dw_flags: u32,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    // SAFETY: Standard Win32 kernel32 `GetLastError` import with matching `system` ABI signature.
    unsafe extern "system" {
        fn GetLastError() -> u32;
    }

    /// Offscreen GL_RGBA8 FBO paired with a 32-bit bottom-up DIBSection for native `UpdateLayeredWindow(ULW_ALPHA)`.
    pub(super) struct WindowsLayeredPresenter {
        pub(super) fbo: glow::Framebuffer,
        color_rb: glow::Renderbuffer,
        mem_dc: isize,
        dib_bmp: isize,
        old_bmp: isize,
        dib_bits: *mut u8,
        width: u32,
        height: u32,
    }

    fn create_dib_section(mem_dc: isize, width: u32, height: u32) -> Result<(isize, *mut u8), String> {
        let w = i32::try_from(width.max(1)).map_err(|_| "Layered width overflow".to_string())?;
        let h = i32::try_from(height.max(1)).map_err(|_| "Layered height overflow".to_string())?;
        let bmi = BitmapInfo {
            bmi_header: BitmapInfoHeader {
                bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                bi_width: w,
                // Positive bi_height = bottom-up DIB, matching OpenGL `glReadPixels` row order with zero flip.
                bi_height: h,
                bi_planes: 1,
                bi_bit_count: 32,
                bi_compression: 0, // BI_RGB
                bi_size_image: 0,
                bi_x_pels_per_meter: 0,
                bi_y_pels_per_meter: 0,
                bi_clr_used: 0,
                bi_clr_important: 0,
            },
            bmi_colors: [RgbQuad {
                rgb_blue: 0,
                rgb_green: 0,
                rgb_red: 0,
                rgb_reserved: 0,
            }],
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        // SAFETY: `mem_dc` is a valid compatible DC, `&bmi` points to an initialized `BitmapInfo`, and `&mut bits` receives the OS-allocated DIB buffer pointer.
        let bmp = unsafe { CreateDIBSection(mem_dc, &bmi, 0, &mut bits, 0, 0) };
        if bmp == 0 || bits.is_null() {
            // SAFETY: `GetLastError` is a thread-local Win32 call with no pointer arguments.
            let err = unsafe { GetLastError() };
            return Err(format!("CreateDIBSection({w}x{h}) failed: win32 error {err}"));
        }
        Ok((bmp, bits.cast::<u8>()))
    }

    impl WindowsLayeredPresenter {
        pub(super) fn new(gl: &glow::Context, width: u32, height: u32) -> Result<Self, String> {
            let w = width.max(1);
            let h = height.max(1);
            // SAFETY: `CreateCompatibleDC(0)` creates a memory DC compatible with the screen.
            let mem_dc = unsafe { CreateCompatibleDC(0) };
            if mem_dc == 0 {
                return Err("CreateCompatibleDC failed".to_string());
            }

            let (dib_bmp, dib_bits) = match create_dib_section(mem_dc, w, h) {
                Ok(pair) => pair,
                Err(e) => {
                    // SAFETY: `mem_dc` was just created non-null above.
                    unsafe {
                        DeleteDC(mem_dc);
                    }
                    return Err(e);
                }
            };
            // SAFETY: `mem_dc` and `dib_bmp` are valid GDI handles created above.
            let old_bmp = unsafe { SelectObject(mem_dc, dib_bmp) };

            // SAFETY: Current GL context is active on this thread; we allocate and attach a standard `RGBA8` renderbuffer to `fbo` and verify completeness.
            let gl_res = unsafe {
                let fbo = gl.create_framebuffer()?;
                let color_rb = match gl.create_renderbuffer() {
                    Ok(rb) => rb,
                    Err(e) => {
                        gl.delete_framebuffer(fbo);
                        return Err(e);
                    }
                };
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
                gl.bind_renderbuffer(glow::RENDERBUFFER, Some(color_rb));
                gl.renderbuffer_storage(glow::RENDERBUFFER, glow::RGBA8, w as i32, h as i32);
                gl.framebuffer_renderbuffer(
                    glow::FRAMEBUFFER,
                    glow::COLOR_ATTACHMENT0,
                    glow::RENDERBUFFER,
                    Some(color_rb),
                );
                let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
                gl.bind_renderbuffer(glow::RENDERBUFFER, None);
                gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                if status != glow::FRAMEBUFFER_COMPLETE {
                    gl.delete_renderbuffer(color_rb);
                    gl.delete_framebuffer(fbo);
                    Err(format!("Layered FBO incomplete: 0x{status:X}"))
                } else {
                    Ok((fbo, color_rb))
                }
            };

            let (fbo, color_rb) = match gl_res {
                Ok(pair) => pair,
                Err(e) => {
                    // SAFETY: `old_bmp`, `dib_bmp`, and `mem_dc` are valid GDI handles created above.
                    unsafe {
                        if old_bmp != 0 {
                            SelectObject(mem_dc, old_bmp);
                        }
                        DeleteObject(dib_bmp);
                        DeleteDC(mem_dc);
                    }
                    return Err(e);
                }
            };

            Ok(Self {
                fbo,
                color_rb,
                mem_dc,
                dib_bmp,
                old_bmp,
                dib_bits,
                width: w,
                height: h,
            })
        }

        pub(super) fn ensure_size(
            &mut self,
            gl: &glow::Context,
            width: u32,
            height: u32,
        ) -> Result<(), String> {
            let w = width.max(1);
            let h = height.max(1);
            if self.width == w && self.height == h {
                return Ok(());
            }
            let (new_bmp, new_bits) = create_dib_section(self.mem_dc, w, h)?;
            // SAFETY: `self.mem_dc` and `new_bmp` are valid GDI handles; we swap in `new_bmp` before deleting `self.dib_bmp`.
            unsafe {
                SelectObject(self.mem_dc, new_bmp);
                if self.dib_bmp != 0 {
                    DeleteObject(self.dib_bmp);
                }
            }
            self.dib_bmp = new_bmp;
            self.dib_bits = new_bits;
            self.width = w;
            self.height = h;

            // SAFETY: Current GL context is active; `self.color_rb` is a live GL renderbuffer resized to `[w, h]`.
            unsafe {
                gl.bind_renderbuffer(glow::RENDERBUFFER, Some(self.color_rb));
                gl.renderbuffer_storage(glow::RENDERBUFFER, glow::RGBA8, w as i32, h as i32);
                gl.bind_renderbuffer(glow::RENDERBUFFER, None);
            }
            Ok(())
        }

        pub(super) fn present(
            &mut self,
            gl: &glow::Context,
            hwnd: isize,
            dst_x: i32,
            dst_y: i32,
        ) -> Result<(), String> {
            ensure_win_layered_exstyle(hwnd);
            let byte_len = (self.width as usize)
                .checked_mul(self.height as usize)
                .and_then(|px| px.checked_mul(4))
                .ok_or_else(|| "Layered pixel buffer size overflow".to_string())?;
            // SAFETY: `self.dib_bits` points to the live `width * height * 4`-byte DIBSection owned by `self.dib_bmp` (still selected into `self.mem_dc`).
            let dib_slice = unsafe { std::slice::from_raw_parts_mut(self.dib_bits, byte_len) };

            // SAFETY: `self.fbo` is currently bound and complete at `[self.width, self.height]`; `read_pixels` writes exact `byte_len` BGRA bytes into `dib_slice`.
            unsafe {
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
                gl.pixel_store_i32(glow::PACK_ALIGNMENT, 4);
                gl.read_pixels(
                    0,
                    0,
                    self.width as i32,
                    self.height as i32,
                    glow::BGRA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelPackData::Slice(Some(dib_slice)),
                );
                gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            }

            clamp_premultiplied_bgra(dib_slice);

            let pt_dst = Point { x: dst_x, y: dst_y };
            let sz = Size {
                cx: self.width as i32,
                cy: self.height as i32,
            };
            let pt_src = Point { x: 0, y: 0 };
            let blend = BlendFunction {
                blend_op: 0,              // AC_SRC_OVER
                blend_flags: 0,
                source_constant_alpha: 255,
                alpha_format: 1,          // AC_SRC_ALPHA
            };
            const ULW_ALPHA: u32 = 2;
            // SAFETY: `hwnd` is a live `WS_EX_LAYERED` window, `self.mem_dc` holds the populated 32-bit DIBSection, and all struct pointers are valid for this synchronous Win32 call.
            let ok = unsafe {
                UpdateLayeredWindow(hwnd, 0, &pt_dst, &sz, self.mem_dc, &pt_src, 0, &blend, ULW_ALPHA)
            };
            if ok == 0 {
                // SAFETY: `GetLastError` is a thread-local Win32 call with no pointer arguments.
                let err = unsafe { GetLastError() };
                return Err(format!("UpdateLayeredWindow failed: win32 error {err}"));
            }
            Ok(())
        }

        pub(super) fn destroy(&mut self, gl: &glow::Context) {
            // SAFETY: Current GL context is active during `GlEguiWindow::drop`; FBO and renderbuffer are deleted once.
            unsafe {
                gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                gl.delete_renderbuffer(self.color_rb);
                gl.delete_framebuffer(self.fbo);
            }
            // SAFETY: Restoring `old_bmp` before deleting `dib_bmp` and `mem_dc` follows Win32 GDI teardown rules.
            unsafe {
                if self.old_bmp != 0 {
                    SelectObject(self.mem_dc, self.old_bmp);
                    self.old_bmp = 0;
                }
                if self.dib_bmp != 0 {
                    DeleteObject(self.dib_bmp);
                    self.dib_bmp = 0;
                }
                if self.mem_dc != 0 {
                    DeleteDC(self.mem_dc);
                    self.mem_dc = 0;
                }
            }
            self.dib_bits = std::ptr::null_mut();
        }
    }
}

#[cfg(target_os = "windows")]
use win_layered::WindowsLayeredPresenter;

#[cfg(test)]
mod tests {
    use super::{clamp_premultiplied_bgra, gl_config_score};

    #[test]
    fn gl_config_score_prefers_hardware_rgb8_non_float_and_low_msaa() {
        let hw_rgb8 = gl_config_score(true, Some(false), 8, true, false, 0, false);
        let sw_rgb8 = gl_config_score(false, Some(false), 8, true, false, 0, false);
        let hw_float = gl_config_score(true, Some(false), 8, true, true, 0, false);
        let hw_msaa4 = gl_config_score(true, Some(false), 8, true, false, 4, false);

        assert!(hw_rgb8 > sw_rgb8);
        assert!(hw_rgb8 > hw_float);
        assert!(hw_rgb8 > hw_msaa4);
    }

    #[test]
    fn gl_config_score_prefers_transparent_alpha8_when_requested() {
        let full_transp = gl_config_score(true, Some(true), 8, true, false, 0, true);
        let unknown_transp = gl_config_score(true, None, 8, true, false, 0, true);
        let no_transp = gl_config_score(true, Some(false), 8, true, false, 0, true);
        let no_alpha = gl_config_score(true, Some(true), 0, true, false, 0, true);

        assert!(full_transp > unknown_transp);
        assert!(unknown_transp > no_transp);
        assert!(full_transp > no_alpha);
    }

    #[test]
    fn clamp_premultiplied_bgra_enforces_rgb_le_alpha() {
        let mut buf = [
            255, 180, 90, 128, // RGB > alpha -> clamped to 128
            40, 80, 120, 200, // already valid -> unchanged
            0, 0, 0, 1,       // hit-testable transparent background -> unchanged
            10, 20, 30, 0,    // transparent with stray color -> clamped to 0
        ];
        clamp_premultiplied_bgra(&mut buf);
        assert_eq!(
            buf,
            [
                128, 128, 90, 128,
                40, 80, 120, 200,
                0, 0, 0, 1,
                0, 0, 0, 0,
            ]
        );
    }
}
