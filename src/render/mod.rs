pub mod marker_gl;
#[cfg(target_os = "windows")]
mod win_present;

use std::ffi::CString;
use std::num::NonZeroU32;
use std::panic::{self, AssertUnwindSafe};
#[cfg(target_os = "windows")]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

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

use crate::annotations::ROBOTO_FONT_BYTES;
use crate::{diagnostics, platform};

pub use marker_gl::MarkerGlState;

#[cfg(target_os = "windows")]
static DCOMP_SUPPORTED: AtomicBool = AtomicBool::new(true);

static CACHED_BASE_FONTS: OnceLock<egui::FontDefinitions> = OnceLock::new();

/// Shared base `FontDefinitions` backed by a process-wide cached Roboto `FontDefinitions`.
pub fn cached_base_font_definitions() -> egui::FontDefinitions {
    CACHED_BASE_FONTS
        .get_or_init(|| {
            let font_data = Arc::new(egui::FontData::from_static(ROBOTO_FONT_BYTES));
            let mut fonts = egui::FontDefinitions::default();
            fonts.font_data.insert("roboto_m3".to_owned(), font_data);
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, "roboto_m3".to_owned());
            let roboto_fam = egui::FontFamily::Name(
                crate::settings::TextFont::Roboto.egui_family().into(),
            );
            fonts
                .families
                .entry(roboto_fam)
                .or_default()
                .push("roboto_m3".to_owned());
            fonts
        })
        .clone()
}

pub fn configure_egui_dark_fonts(ctx: &egui::Context) {
    ctx.set_fonts(cached_base_font_definitions());
    let mut style = (*ctx.style()).clone();
    style.visuals.dark_mode = true;
    ctx.set_style(style);
}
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
#[allow(clippy::too_many_arguments)]
fn gl_config_score(
    hardware_accelerated: bool,
    supports_transparency: Option<bool>,
    alpha_size: u8,
    is_rgb8: bool,
    float_pixels: bool,
    num_samples: u8,
    depth_size: u8,
    stencil_size: u8,
    transparent: bool,
) -> (u8, u8, u8, u8, u8, u8, u8, u8) {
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
    let no_depth = u8::MAX.saturating_sub(depth_size);
    let no_stencil = u8::MAX.saturating_sub(stencil_size);
    (hw, transp, alpha, non_float, rgb8, samples, no_depth, no_stencil)
}

/// Shared OpenGL + egui window wrapper handling context creation, resizing, painting, and cleanup.
/// `window` is declared last so GL/presenter resources drop before the OS window handle is destroyed.
pub struct GlEguiWindow {
    gl_context: PossiblyCurrentContext,
    gl_surface: Surface<WindowSurface>,
    gl: Arc<glow::Context>,
    pub egui_ctx: egui::Context,
    pub egui_state: egui_winit::State,
    egui_painter: egui_glow::Painter,
    pub marker_gl: Arc<Mutex<MarkerGlState>>,
    native_textures: Vec<glow::Texture>,
    #[cfg(target_os = "windows")]
    overlay_physical_bounds: Option<(i32, i32, u32, u32)>,
    #[cfg(target_os = "windows")]
    win_presenter: Option<win_present::WindowsTransparentPresenter>,
    last_surface_size: (u32, u32),
    gl_error_logged: bool,
    pub window: Window,
    #[cfg(target_os = "windows")]
    _gl_host_window: Option<Window>,
}

impl GlEguiWindow {
    pub fn open(
        event_loop: &ActiveEventLoop,
        win_attrs: WindowAttributes,
        chrome: WindowChrome,
        disable_vsync: bool,
        configure_ctx: impl FnOnce(&egui::Context),
    ) -> Result<Self, String> {
        #[cfg(target_os = "windows")]
        {
            let overlay_bounds = match chrome {
                WindowChrome::Overlay {
                    physical_bounds, ..
                } => Some(physical_bounds),
                WindowChrome::Standard => None,
            };
            if let Some(physical_bounds) = overlay_bounds
                && DCOMP_SUPPORTED.load(Ordering::Relaxed)
                && win_present::should_try_dcomp_for_monitor(physical_bounds)
            {
                match Self::open_inner(
                    event_loop,
                    win_attrs.clone(),
                    chrome,
                    disable_vsync,
                    true,
                ) {
                    Ok(win) => {
                        configure_ctx(&win.egui_ctx);
                        return Ok(win);
                    }
                    Err(e) => {
                        diagnostics::log_info(
                            "render.dcomp",
                            &format!("DirectComposition unavailable ({e}); using universal layered presenter"),
                        );
                    }
                }
            }
            let win = Self::open_inner(event_loop, win_attrs, chrome, disable_vsync, false)?;
            configure_ctx(&win.egui_ctx);
            Ok(win)
        }
        #[cfg(not(target_os = "windows"))]
        {
            let win = Self::open_inner(event_loop, win_attrs, chrome, disable_vsync, false)?;
            configure_ctx(&win.egui_ctx);
            Ok(win)
        }
    }

    fn open_inner(
        event_loop: &ActiveEventLoop,
        win_attrs: WindowAttributes,
        chrome: WindowChrome,
        disable_vsync: bool,
        try_dcomp: bool,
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
        #[cfg(not(target_os = "windows"))]
        let _ = try_dcomp;

        #[allow(unused_mut)]
        let mut win_attrs = if is_overlay {
            win_attrs.with_visible(false)
        } else {
            win_attrs
        };
        #[cfg(target_os = "windows")]
        if is_overlay {
            use winit::platform::windows::WindowAttributesExtWindows;
            // Route all Windows overlays through DirectComposition (`WS_EX_NOREDIRECTIONBITMAP`) or
            // `WS_EX_LAYERED` so exact-monitor borderless HWNDs never trigger WGL Exclusive Fullscreen blackouts.
            win_attrs = win_attrs
                .with_transparent(false)
                .with_no_redirection_bitmap(try_dcomp);
        }

        let gl_transparent = transparent && !cfg!(target_os = "windows");
        let use_offscreen_gl_host = cfg!(target_os = "windows") && is_overlay && !try_dcomp;
        let mut template = ConfigTemplateBuilder::new()
            .with_depth_size(0)
            .with_stencil_size(0)
            .with_single_buffering(false)
            .prefer_hardware_accelerated(Some(true));
        if gl_transparent {
            template = template.with_alpha_size(8).with_transparency(true);
        }

        let pick_gl_config = |configs: Box<dyn Iterator<Item = glutin::config::Config> + '_>| {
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
                            c.depth_size(),
                            c.stencil_size(),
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
        };

        #[cfg(target_os = "windows")]
        let (window, gl_host_window, gl_config) = if use_offscreen_gl_host {
            use winit::platform::windows::WindowAttributesExtWindows;
            let overlay_win = event_loop
                .create_window(win_attrs)
                .map_err(|e| format!("Failed to create overlay window: {e}"))?;
            let host_attrs = WindowAttributes::default()
                .with_title("ShotCraft GL Host")
                .with_visible(false)
                .with_decorations(false)
                .with_resizable(false)
                .with_inner_size(PhysicalSize::new(1, 1))
                .with_skip_taskbar(true)
                .with_undecorated_shadow(false);
            let built_host = panic::catch_unwind(AssertUnwindSafe(|| {
                DisplayBuilder::new()
                    .with_window_attributes(Some(host_attrs))
                    .build(event_loop, template, pick_gl_config)
            }));
            let (host_win, gl_config) = match built_host {
                Ok(Ok(pair)) => pair,
                Ok(Err(e)) => return Err(format!("Failed to create GL host window: {e}")),
                Err(_) => return Err("No compatible OpenGL configuration found".to_string()),
            };
            let host_win = host_win.ok_or_else(|| "GL host window was not created".to_string())?;
            (overlay_win, Some(host_win), gl_config)
        } else {
            let built = panic::catch_unwind(AssertUnwindSafe(|| {
                DisplayBuilder::new()
                    .with_window_attributes(Some(win_attrs))
                    .build(event_loop, template, pick_gl_config)
            }));
            let (window, gl_config) = match built {
                Ok(Ok(pair)) => pair,
                Ok(Err(e)) => return Err(format!("Failed to create window: {e}")),
                Err(_) => return Err("No compatible OpenGL configuration found".to_string()),
            };
            let window = window.ok_or_else(|| "Window was not created".to_string())?;
            (window, None, gl_config)
        };

        #[cfg(not(target_os = "windows"))]
        let (window, gl_config) = {
            let _ = use_offscreen_gl_host;
            let built = panic::catch_unwind(AssertUnwindSafe(|| {
                DisplayBuilder::new()
                    .with_window_attributes(Some(win_attrs))
                    .build(event_loop, template, pick_gl_config)
            }));
            let (window, gl_config) = match built {
                Ok(Ok(pair)) => pair,
                Ok(Err(e)) => return Err(format!("Failed to create window: {e}")),
                Err(_) => return Err("No compatible OpenGL configuration found".to_string()),
            };
            let window = window.ok_or_else(|| "Window was not created".to_string())?;
            (window, gl_config)
        };

        let raw_handle = window
            .window_handle()
            .map_err(|e| format!("Window handle error: {e}"))?
            .as_raw();
        #[cfg(target_os = "windows")]
        let gl_handle = match gl_host_window.as_ref() {
            Some(host) => host
                .window_handle()
                .map_err(|e| format!("GL host handle error: {e}"))?
                .as_raw(),
            None => raw_handle,
        };
        #[cfg(not(target_os = "windows"))]
        let gl_handle = raw_handle;

        if let WindowChrome::Overlay {
            transparent,
            physical_bounds,
        } = chrome
        {
            let win_mode = if try_dcomp {
                platform::OverlayWinMode::DComp
            } else {
                platform::OverlayWinMode::LayeredPerPixel
            };
            platform::configure_overlay_window(raw_handle, physical_bounds, transparent, win_mode);
        }

        let gl_display = gl_config.display();
        let context_attrs = ContextAttributesBuilder::new()
            .with_context_api(ContextApi::OpenGl(None))
            .build(Some(gl_handle));

        // SAFETY: `gl_display`, `gl_config`, and `context_attrs` are valid glutin objects tied to live `gl_handle`.
        let not_current = unsafe {
            gl_display
                .create_context(&gl_config, &context_attrs)
                .map_err(|e| format!("GL context error: {e}"))?
        };

        let size = window.inner_size();
        #[cfg(target_os = "windows")]
        let surface_size = if gl_host_window.is_some() {
            PhysicalSize::new(1, 1)
        } else {
            size
        };
        #[cfg(not(target_os = "windows"))]
        let surface_size = size;
        let w_nz = NonZeroU32::new(surface_size.width.max(1)).ok_or("Invalid window width")?;
        let h_nz = NonZeroU32::new(surface_size.height.max(1)).ok_or("Invalid window height")?;
        let attrs = SurfaceAttributesBuilder::<WindowSurface>::new().build(gl_handle, w_nz, h_nz);
        // SAFETY: `gl_handle` stays alive while `GlEguiWindow` owns `window`/`_gl_host_window` and tears down GL objects before dropping them.
        let gl_surface = unsafe {
            gl_display
                .create_window_surface(&gl_config, &attrs)
                .map_err(|e| format!("GL surface error: {e}"))?
        };
        let gl_context = not_current
            .make_current(&gl_surface)
            .map_err(|e| format!("Make current error: {e}"))?;

        let swap_interval = if disable_vsync {
            SwapInterval::DontWait
        } else {
            SwapInterval::Wait(NonZeroU32::MIN)
        };
        let _ = gl_surface.set_swap_interval(&gl_context, swap_interval);

        #[cfg(target_os = "macos")]
        if transparent {
            platform::configure_transparent_gl_context();
        }

        // SAFETY: `gl_context` is current on this thread while resolving OpenGL proc addresses.
        let gl = Arc::new(unsafe {
            glow::Context::from_loader_function(|s| {
                let Ok(c) = CString::new(s) else {
                    return std::ptr::null();
                };
                gl_display.get_proc_address(&c) as *const _
            })
        });

        #[cfg(target_os = "windows")]
        let win_presenter = if is_overlay && try_dcomp {
            let dcomp = win_present::WindowsDCompPresenter::new(
                &gl,
                &gl_surface,
                raw_handle,
                size.width.max(1),
                size.height.max(1),
                disable_vsync,
                overlay_physical_bounds,
            )?;
            Some(win_present::WindowsTransparentPresenter::DComp(dcomp))
        } else if is_overlay {
            let layered = win_present::WindowsLayeredPresenter::new(
                &gl,
                size.width.max(1),
                size.height.max(1),
                !transparent,
            )?;
            Some(win_present::WindowsTransparentPresenter::Layered(layered))
        } else {
            None
        };

        #[cfg(target_os = "windows")]
        let should_swap_initial = win_presenter.is_none();
        #[cfg(not(target_os = "windows"))]
        let should_swap_initial = true;

        if should_swap_initial {
            let initial_alpha = if transparent { 0.0 } else { 1.0 };
            // SAFETY: `gl_context` is current; clearing active default framebuffer.
            unsafe {
                use glow::HasContext;
                gl.viewport(0, 0, size.width as i32, size.height as i32);
                gl.clear_color(0.0, 0.0, 0.0, initial_alpha);
                gl.clear(glow::COLOR_BUFFER_BIT);
            }
            let _ = gl_surface.swap_buffers(&gl_context);
        }

        let egui_ctx = egui::Context::default();
        let egui_state = egui_winit::State::new(
            egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            None,
            None,
        );
        let egui_painter = match egui_glow::Painter::new(gl.clone(), "", None, false) {
            Ok(p) => p,
            Err(e) => {
                #[cfg(target_os = "windows")]
                if let Some(mut presenter) = win_presenter {
                    presenter.destroy(&gl);
                }
                return Err(format!("egui_glow error: {e}"));
            }
        };
        let marker_gl = Arc::new(Mutex::new(MarkerGlState::new()));

        Ok(Self {
            gl_context,
            gl_surface,
            gl,
            egui_ctx,
            egui_state,
            egui_painter,
            marker_gl,
            native_textures: Vec::new(),
            #[cfg(target_os = "windows")]
            overlay_physical_bounds,
            #[cfg(target_os = "windows")]
            win_presenter,
            last_surface_size: (w_nz.get(), h_nz.get()),
            gl_error_logged: false,
            window,
            #[cfg(target_os = "windows")]
            _gl_host_window: gl_host_window,
        })
    }

    pub fn is_dcomp(&self) -> bool {
        #[cfg(target_os = "windows")]
        {
            self.win_presenter
                .as_ref()
                .is_some_and(win_present::WindowsTransparentPresenter::is_dcomp)
        }
        #[cfg(not(target_os = "windows"))]
        {
            false
        }
    }

    pub fn exclude_from_capture(&self) -> bool {
        if let Ok(handle) = self.window.window_handle() {
            return platform::exclude_window_from_capture(handle.as_raw());
        }
        false
    }

    pub fn window_id(&self) -> WindowId {
        self.window.id()
    }

    pub fn monitor_frame_interval(&self) -> std::time::Duration {
        self.window
            .current_monitor()
            .and_then(|m| m.refresh_rate_millihertz())
            .filter(|&hz| hz > 0)
            .map_or(std::time::Duration::from_millis(16), |mhz| {
                std::time::Duration::from_micros(1_000_000_000 / u64::from(mhz))
                    .clamp(std::time::Duration::from_millis(1), std::time::Duration::from_millis(16))
            })
    }

    pub fn make_current(&self) {
        let _ = self.gl_context.make_current(&self.gl_surface);
    }

    /// Upload an `RgbaImage` directly to an OpenGL texture without `egui::ColorImage` copying.
    pub fn upload_rgba_texture(&mut self, img: &image::RgbaImage) -> Result<egui::TextureId, String> {
        use glow::HasContext;

        self.make_current();
        let (w, h, raw): (i32, i32, &[u8]) = if img.width() == 0 || img.height() == 0 {
            (1, 1, &[0, 0, 0, 255])
        } else {
            (
                img.width().min(i32::MAX as u32) as i32,
                img.height().min(i32::MAX as u32) as i32,
                img.as_raw(),
            )
        };

        let sv = egui_glow::ShaderVersion::get(&self.gl);
        let srgb_textures = sv == egui_glow::ShaderVersion::Es300
            || self
                .gl
                .supported_extensions()
                .iter()
                .any(|ext| ext.contains("sRGB"));
        let internal_format = if srgb_textures {
            glow::SRGB8_ALPHA8 as i32
        } else {
            glow::RGBA8 as i32
        };

        // SAFETY: `self.gl_context` is current; `raw` has exact `w * h * 4` tightly-packed RGBA8 bytes.
        let tex = unsafe {
            let tex = self
                .gl
                .create_texture()
                .map_err(|e| format!("gl.create_texture failed: {e}"))?;
            self.gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::LINEAR as i32,
            );
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::LINEAR as i32,
            );
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );
            self.gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
            self.gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                internal_format,
                w,
                h,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(raw)),
            );
            self.gl.bind_texture(glow::TEXTURE_2D, None);
            tex
        };
        self.native_textures.push(tex);
        Ok(self.egui_painter.register_native_texture(tex))
    }

    pub fn handle_resize(&mut self, width: u32, height: u32) {
        self.resize_surface_inner(width, height, true);
    }

    pub fn sync_surface_size(&mut self) {
        let size = self.window.inner_size();
        self.resize_surface_inner(size.width, size.height, true);
    }

    /// Resize the GL surface when the GL context is already current on this thread.
    pub fn sync_surface_size_current(&mut self) {
        let size = self.window.inner_size();
        self.resize_surface_inner(size.width, size.height, false);
    }

    fn resize_surface_inner(&mut self, width: u32, height: u32, ensure_current: bool) {
        #[cfg(target_os = "windows")]
        if self._gl_host_window.is_some() {
            return;
        }
        if let (Some(w), Some(h)) = (NonZeroU32::new(width), NonZeroU32::new(height)) {
            let next = (w.get(), h.get());
            if next == self.last_surface_size {
                return;
            }
            self.last_surface_size = next;
            if ensure_current {
                self.make_current();
            }
            self.gl_surface.resize(&self.gl_context, w, h);
        }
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
            {
                platform::apply_overlay_pos(handle.as_raw(), x, y, w, h);
            }
        }
        self.sync_surface_size();
    }

    /// Show an overlay window, preserving `WS_EX_LAYERED` when needed and enforcing bounds.
    pub fn show_overlay(&mut self) {
        self.window.set_visible(true);
        #[cfg(target_os = "windows")]
        if let Ok(handle) = self.window.window_handle()
            && self
                .win_presenter
                .as_ref()
                .is_some_and(|p| !p.is_dcomp())
        {
            platform::ensure_layered_style(handle.as_raw());
        }
        self.enforce_overlay_bounds();
    }

    /// Bring this window to the foreground for focus & click-outside dismissal.
    pub fn set_foreground(&self) {
        if let Ok(handle) = self.window.window_handle() {
            platform::set_window_foreground(handle.as_raw());
        }
        self.window.focus_window();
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

    pub fn paint_frame(
        &mut self,
        clear_rgba: [f32; 4],
        full_output: egui::FullOutput,
    ) -> Option<std::time::Duration> {
        self.egui_state
            .handle_platform_output(&self.window, full_output.platform_output);

        let repaint_delay = full_output
            .viewport_output
            .values()
            .map(|v| v.repaint_delay)
            .filter(|d| *d < std::time::Duration::from_secs(3600))
            .min();

        let clipped = self
            .egui_ctx
            .tessellate(full_output.shapes, full_output.pixels_per_point);

        let size = self.window.inner_size();
        let w = size.width.max(1);
        let h = size.height.max(1);

        #[cfg(target_os = "windows")]
        if let Some(presenter) = self.win_presenter.as_mut() {
            if let Err(e) = presenter.ensure_size(&self.gl, w, h) {
                if !self.gl_error_logged {
                    self.gl_error_logged = true;
                    diagnostics::log_error("render.win_resize", &e);
                }
            } else {
                let target_fbo = presenter.render_fbo();
                // SAFETY: `self.gl_context` is current, `target_fbo` is complete for `[w, h]`.
                unsafe {
                    use glow::HasContext;
                    self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(target_fbo));
                    self.gl.disable(glow::SCISSOR_TEST);
                    self.gl.color_mask(true, true, true, true);
                    self.gl.viewport(0, 0, w as i32, h as i32);
                    self.gl
                        .clear_color(clear_rgba[0], clear_rgba[1], clear_rgba[2], clear_rgba[3]);
                    self.gl.clear(glow::COLOR_BUFFER_BIT);
                }

                if let Ok(mut mg) = self.marker_gl.lock() {
                    mg.set_target_fbo(Some(target_fbo));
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
                    && let Err(e) = presenter.present(&self.gl, handle.as_raw(), dst_x, dst_y)
                {
                    if presenter.is_dcomp() {
                        DCOMP_SUPPORTED.store(false, Ordering::Relaxed);
                    }
                    if !self.gl_error_logged {
                        self.gl_error_logged = true;
                        diagnostics::log_error("render.win_present", &e);
                    }
                }
            }

            return repaint_delay;
        }

        // SAFETY: `self.gl_context` was made current for this window before `paint_frame`.
        unsafe {
            use glow::HasContext;
            self.gl.disable(glow::SCISSOR_TEST);
            self.gl.color_mask(true, true, true, true);
            self.gl.viewport(0, 0, w as i32, h as i32);
            self.gl
                .clear_color(clear_rgba[0], clear_rgba[1], clear_rgba[2], clear_rgba[3]);
            self.gl.clear(glow::COLOR_BUFFER_BIT);
        }

        if let Ok(mut mg) = self.marker_gl.lock() {
            mg.set_target_fbo(None);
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
            diagnostics::log_error("render.swap_buffers", &format!("{e}"));
        }

        repaint_delay
    }
}

impl Drop for GlEguiWindow {
    fn drop(&mut self) {
        use glow::HasContext;
        self.make_current();
        for tex in self.native_textures.drain(..) {
            // SAFETY: Textures were created in `self.gl` and are no longer rendered after Drop.
            unsafe { self.gl.delete_texture(tex) };
        }
        if let Ok(mut mg) = self.marker_gl.lock() {
            mg.destroy(&self.gl);
        }
        #[cfg(target_os = "windows")]
        if let Some(mut presenter) = self.win_presenter.take() {
            presenter.destroy(&self.gl);
        }
        self.egui_painter.destroy();
        let _ = self.gl_context.make_not_current_in_place();
    }
}

#[cfg(test)]
mod tests {
    use super::gl_config_score;

    #[test]
    fn gl_config_score_prefers_hardware_rgb8_non_float_and_low_msaa() {
        let hw_rgb8 = gl_config_score(true, Some(false), 8, true, false, 0, 0, 0, false);
        let sw_rgb8 = gl_config_score(false, Some(false), 8, true, false, 0, 0, 0, false);
        let hw_float = gl_config_score(true, Some(false), 8, true, true, 0, 0, 0, false);
        let hw_msaa4 = gl_config_score(true, Some(false), 8, true, false, 4, 0, 0, false);
        let hw_depth24 = gl_config_score(true, Some(false), 8, true, false, 0, 24, 8, false);

        assert!(hw_rgb8 > sw_rgb8);
        assert!(hw_rgb8 > hw_float);
        assert!(hw_rgb8 > hw_msaa4);
        assert!(hw_rgb8 > hw_depth24);
    }

    #[test]
    fn gl_config_score_prefers_transparent_alpha8_when_requested() {
        let full_transp = gl_config_score(true, Some(true), 8, true, false, 0, 0, 0, true);
        let unknown_transp = gl_config_score(true, None, 8, true, false, 0, 0, 0, true);
        let no_transp = gl_config_score(true, Some(false), 8, true, false, 0, 0, 0, true);
        let no_alpha = gl_config_score(true, Some(true), 0, true, false, 0, 0, 0, true);

        assert!(full_transp > unknown_transp);
        assert!(unknown_transp > no_transp);
        assert!(full_transp > no_alpha);
    }
}
