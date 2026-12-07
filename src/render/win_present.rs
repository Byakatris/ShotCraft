use std::ffi::{CString, c_void};
use std::mem::{size_of, zeroed};
use std::ptr::null_mut;

use glow::HasContext;
use glutin::display::{GlDisplay, GetGlDisplay};
use glutin::surface::{Surface, WindowSurface};
use raw_window_handle::RawWindowHandle;
use windows::Win32::Foundation::{HANDLE, HWND, POINT, SIZE};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIAdapter, IDXGIDevice, IDXGIFactory2, IDXGISwapChain1,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, HDC, HGDIOBJ, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{ULW_ALPHA, UpdateLayeredWindow};
use windows::core::{BOOL, Interface};

use crate::platform;

/// Clamp RGB channels to `<= alpha` so `[B, G, R, A]` strictly satisfies Win32 `AC_SRC_ALPHA` premultiplied alpha.
pub(super) fn clamp_premultiplied_bgra(pixels: &mut [u8]) {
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

const WGL_ACCESS_WRITE_DISCARD_NV: u32 = 0x0002;

struct WglDxInteropProcs {
    open_device: unsafe extern "system" fn(*mut c_void) -> HANDLE,
    close_device: unsafe extern "system" fn(HANDLE) -> BOOL,
    register_object:
        unsafe extern "system" fn(HANDLE, *mut c_void, u32, u32, u32) -> HANDLE,
    unregister_object: unsafe extern "system" fn(HANDLE, HANDLE) -> BOOL,
    lock_objects: unsafe extern "system" fn(HANDLE, i32, *mut HANDLE) -> BOOL,
    unlock_objects: unsafe extern "system" fn(HANDLE, i32, *mut HANDLE) -> BOOL,
}

impl WglDxInteropProcs {
    fn resolve(gl_surface: &Surface<WindowSurface>) -> Result<Self, String> {
        let gl_display = gl_surface.display();
        let get_proc = |name: &str| -> Result<*const c_void, String> {
            let cs = CString::new(name).map_err(|_| "Invalid proc name".to_string())?;
            let ptr = gl_display.get_proc_address(&cs);
            if ptr.is_null() {
                Err(format!("Missing WGL_NV_DX_interop2 proc: {name}"))
            } else {
                Ok(ptr)
            }
        };

        // SAFETY: Validated non-null WGL_NV_DX_interop2 entrypoints from current WGL display; signatures follow NV_DX_interop2 specification.
        unsafe {
            Ok(Self {
                open_device: std::mem::transmute::<
                    *const c_void,
                    unsafe extern "system" fn(*mut c_void) -> HANDLE,
                >(get_proc("wglDXOpenDeviceNV")?),
                close_device: std::mem::transmute::<
                    *const c_void,
                    unsafe extern "system" fn(HANDLE) -> BOOL,
                >(get_proc("wglDXCloseDeviceNV")?),
                register_object: std::mem::transmute::<
                    *const c_void,
                    unsafe extern "system" fn(HANDLE, *mut c_void, u32, u32, u32) -> HANDLE,
                >(get_proc("wglDXRegisterObjectNV")?),
                unregister_object: std::mem::transmute::<
                    *const c_void,
                    unsafe extern "system" fn(HANDLE, HANDLE) -> BOOL,
                >(get_proc("wglDXUnregisterObjectNV")?),
                lock_objects: std::mem::transmute::<
                    *const c_void,
                    unsafe extern "system" fn(HANDLE, i32, *mut HANDLE) -> BOOL,
                >(get_proc("wglDXLockObjectsNV")?),
                unlock_objects: std::mem::transmute::<
                    *const c_void,
                    unsafe extern "system" fn(HANDLE, i32, *mut HANDLE) -> BOOL,
                >(get_proc("wglDXUnlockObjectsNV")?),
            })
        }
    }
}

pub(super) struct WindowsDCompPresenter {
    render_fbo: glow::Framebuffer,
    render_rb: glow::Renderbuffer,
    interop_fbo: glow::Framebuffer,
    interop_rb: glow::Renderbuffer,
    procs: WglDxInteropProcs,
    d3d_device: ID3D11Device,
    d3d_ctx: ID3D11DeviceContext,
    swap_chain: IDXGISwapChain1,
    _dcomp_device: IDCompositionDevice,
    _dcomp_target: IDCompositionTarget,
    _dcomp_visual: IDCompositionVisual,
    dx_interop_dev: HANDLE,
    dx_obj_handle: HANDLE,
    shared_tex: ID3D11Texture2D,
    sync_interval: u32,
    interop_attached: bool,
    width: u32,
    height: u32,
}

impl WindowsDCompPresenter {
    fn create_shared_texture(
        device: &ID3D11Device,
        w: u32,
        h: u32,
    ) -> Result<ID3D11Texture2D, String> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w.max(1),
            Height: h.max(1),
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut tex = None;
        // SAFETY: `device` is a live D3D11 device and `&desc` specifies a valid 2D BGRA8 texture.
        unsafe {
            device
                .CreateTexture2D(&desc, None, Some(&mut tex))
                .map_err(|e| format!("D3D11 CreateTexture2D failed: {e}"))?;
        }
        tex.ok_or_else(|| "D3D11 CreateTexture2D returned None".to_string())
    }

    pub(super) fn new(
        gl: &glow::Context,
        gl_surface: &Surface<WindowSurface>,
        raw_handle: RawWindowHandle,
        width: u32,
        height: u32,
        disable_vsync: bool,
    ) -> Result<Self, String> {
        let hwnd = match raw_handle {
            RawWindowHandle::Win32(w32) => HWND(w32.hwnd.get() as *mut c_void),
            _ => return Err("Expected Win32 handle".to_string()),
        };
        let procs = WglDxInteropProcs::resolve(gl_surface)?;

        let w = width.max(1);
        let h = height.max(1);

        // SAFETY: Initializes hardware D3D11 device + DXGI composition swapchain + DirectComposition tree bound to `hwnd` and links shared BGRA texture via WGL_NV_DX_interop2.
        unsafe {
            let mut d3d_dev = None;
            let mut d3d_ctx = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d3d_dev),
                None,
                Some(&mut d3d_ctx),
            )
            .map_err(|e| format!("D3D11CreateDevice failed: {e}"))?;
            let d3d_device = d3d_dev.ok_or("D3D11 device missing")?;
            let d3d_ctx = d3d_ctx.ok_or("D3D11 context missing")?;

            let dxgi_device: IDXGIDevice = d3d_device
                .cast()
                .map_err(|e| format!("IDXGIDevice cast failed: {e}"))?;
            let adapter: IDXGIAdapter = dxgi_device
                .GetAdapter()
                .map_err(|e| format!("GetAdapter failed: {e}"))?;
            let factory: IDXGIFactory2 = adapter
                .GetParent()
                .map_err(|e| format!("GetParent(IDXGIFactory2) failed: {e}"))?;

            let sc_desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: w,
                Height: h,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                Stereo: BOOL(0),
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                Flags: 0,
            };
            let swap_chain = factory
                .CreateSwapChainForComposition(&d3d_device, &sc_desc, None)
                .map_err(|e| format!("CreateSwapChainForComposition failed: {e}"))?;

            let dcomp_device: IDCompositionDevice = DCompositionCreateDevice(&dxgi_device)
                .map_err(|e| format!("DCompositionCreateDevice failed: {e}"))?;
            let dcomp_target = dcomp_device
                .CreateTargetForHwnd(hwnd, true)
                .map_err(|e| format!("CreateTargetForHwnd failed: {e}"))?;
            let dcomp_visual = dcomp_device
                .CreateVisual()
                .map_err(|e| format!("CreateVisual failed: {e}"))?;
            dcomp_visual
                .SetContent(&swap_chain)
                .map_err(|e| format!("Visual SetContent failed: {e}"))?;
            dcomp_target
                .SetRoot(&dcomp_visual)
                .map_err(|e| format!("Target SetRoot failed: {e}"))?;
            dcomp_device
                .Commit()
                .map_err(|e| format!("DComposition Commit failed: {e}"))?;

            let dx_interop_dev = (procs.open_device)(d3d_device.as_raw());
            if dx_interop_dev.is_invalid() {
                return Err("wglDXOpenDeviceNV failed (GPU/driver lacks interop)".to_string());
            }

            let shared_tex = match Self::create_shared_texture(&d3d_device, w, h) {
                Ok(t) => t,
                Err(e) => {
                    let _ = (procs.close_device)(dx_interop_dev);
                    return Err(e);
                }
            };

            let (render_fbo, render_rb, interop_fbo, interop_rb) = (|| {
                let rf = gl.create_framebuffer()?;
                let rrb = gl.create_renderbuffer()?;
                let inf = gl.create_framebuffer()?;
                let inrb = gl.create_renderbuffer()?;
                Ok::<_, String>((rf, rrb, inf, inrb))
            })()
            .inspect_err(|_| {
                let _ = (procs.close_device)(dx_interop_dev);
            })?;

            gl.bind_renderbuffer(glow::RENDERBUFFER, Some(render_rb));
            gl.renderbuffer_storage(glow::RENDERBUFFER, glow::RGBA8, w as i32, h as i32);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(render_fbo));
            gl.framebuffer_renderbuffer(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::RENDERBUFFER,
                Some(render_rb),
            );
            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.bind_renderbuffer(glow::RENDERBUFFER, None);
            if status != glow::FRAMEBUFFER_COMPLETE {
                gl.delete_framebuffer(render_fbo);
                gl.delete_renderbuffer(render_rb);
                gl.delete_framebuffer(interop_fbo);
                gl.delete_renderbuffer(interop_rb);
                let _ = (procs.close_device)(dx_interop_dev);
                return Err(format!("DComp render FBO incomplete: 0x{status:X}"));
            }

            let dx_obj_handle = (procs.register_object)(
                dx_interop_dev,
                shared_tex.as_raw(),
                interop_rb.0.get(),
                glow::RENDERBUFFER,
                WGL_ACCESS_WRITE_DISCARD_NV,
            );
            if dx_obj_handle.is_invalid() {
                gl.delete_framebuffer(render_fbo);
                gl.delete_renderbuffer(render_rb);
                gl.delete_framebuffer(interop_fbo);
                gl.delete_renderbuffer(interop_rb);
                let _ = (procs.close_device)(dx_interop_dev);
                return Err("wglDXRegisterObjectNV failed".to_string());
            }

            Ok(Self {
                render_fbo,
                render_rb,
                interop_fbo,
                interop_rb,
                procs,
                d3d_device,
                d3d_ctx,
                swap_chain,
                _dcomp_device: dcomp_device,
                _dcomp_target: dcomp_target,
                _dcomp_visual: dcomp_visual,
                dx_interop_dev,
                dx_obj_handle,
                shared_tex,
                sync_interval: if disable_vsync { 0 } else { 1 },
                interop_attached: false,
                width: w,
                height: h,
            })
        }
    }

    fn render_fbo(&self) -> glow::Framebuffer {
        self.render_fbo
    }

    fn ensure_size(&mut self, gl: &glow::Context, width: u32, height: u32) -> Result<(), String> {
        let w = width.max(1);
        let h = height.max(1);
        if self.width == w && self.height == h && !self.dx_obj_handle.is_invalid() {
            return Ok(());
        }

        // SAFETY: Unregisters old D3D11 interop handle, resizes swapchain + renderbuffer, and registers new shared texture.
        unsafe {
            if !self.dx_obj_handle.is_invalid() {
                let _ = (self.procs.unregister_object)(self.dx_interop_dev, self.dx_obj_handle);
                self.dx_obj_handle = HANDLE::default();
            }

            gl.bind_renderbuffer(glow::RENDERBUFFER, Some(self.render_rb));
            gl.renderbuffer_storage(glow::RENDERBUFFER, glow::RGBA8, w as i32, h as i32);
            gl.bind_renderbuffer(glow::RENDERBUFFER, None);

            self.swap_chain
                .ResizeBuffers(2, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, Default::default())
                .map_err(|e| format!("DComp ResizeBuffers failed: {e}"))?;

            let new_tex = Self::create_shared_texture(&self.d3d_device, w, h)?;
            let new_obj = (self.procs.register_object)(
                self.dx_interop_dev,
                new_tex.as_raw(),
                self.interop_rb.0.get(),
                glow::RENDERBUFFER,
                WGL_ACCESS_WRITE_DISCARD_NV,
            );
            if new_obj.is_invalid() {
                return Err("wglDXRegisterObjectNV failed on resize".to_string());
            }

            self.shared_tex = new_tex;
            self.dx_obj_handle = new_obj;
            self.interop_attached = false;
            self.width = w;
            self.height = h;
        }
        Ok(())
    }

    fn present(&mut self, gl: &glow::Context) -> Result<(), String> {
        if self.dx_obj_handle.is_invalid() {
            return Err("DComp interop object handle invalid".to_string());
        }
        let w = self.width as i32;
        let h = self.height as i32;

        // SAFETY: Locks `dx_obj_handle`, blits `render_fbo` with vertical Y-flip into `interop_fbo` on GPU, unlocks, copies into swapchain backbuffer, presents and commits.
        unsafe {
            let mut h_obj = self.dx_obj_handle;
            if !(self.procs.lock_objects)(self.dx_interop_dev, 1, &mut h_obj).as_bool() {
                return Err("wglDXLockObjectsNV failed".to_string());
            }

            gl.disable(glow::SCISSOR_TEST);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(self.render_fbo));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(self.interop_fbo));
            if !self.interop_attached {
                gl.framebuffer_renderbuffer(
                    glow::DRAW_FRAMEBUFFER,
                    glow::COLOR_ATTACHMENT0,
                    glow::RENDERBUFFER,
                    Some(self.interop_rb),
                );
                self.interop_attached = true;
            }
            gl.blit_framebuffer(
                0,
                0,
                w,
                h,
                0,
                h,
                w,
                0,
                glow::COLOR_BUFFER_BIT,
                glow::NEAREST,
            );
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);

            let _ = (self.procs.unlock_objects)(self.dx_interop_dev, 1, &mut h_obj);

            let backbuf: ID3D11Texture2D = self
                .swap_chain
                .GetBuffer(0)
                .map_err(|e| format!("SwapChain GetBuffer(0) failed: {e}"))?;
            self.d3d_ctx.CopyResource(&backbuf, &self.shared_tex);
            self.swap_chain
                .Present(self.sync_interval, Default::default())
                .ok()
                .map_err(|e| format!("DComp Present failed: {e}"))?;
        }
        Ok(())
    }

    fn destroy(&mut self, gl: &glow::Context) {
        // SAFETY: Current GL context is active during `GlEguiWindow::drop`; unregisters DX interop before deleting GL and D3D handles.
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            if !self.dx_interop_dev.is_invalid() {
                if !self.dx_obj_handle.is_invalid() {
                    let _ = (self.procs.unregister_object)(self.dx_interop_dev, self.dx_obj_handle);
                    self.dx_obj_handle = HANDLE::default();
                }
                let _ = (self.procs.close_device)(self.dx_interop_dev);
                self.dx_interop_dev = HANDLE::default();
            }
            gl.delete_framebuffer(self.render_fbo);
            gl.delete_renderbuffer(self.render_rb);
            gl.delete_framebuffer(self.interop_fbo);
            gl.delete_renderbuffer(self.interop_rb);
        }
    }
}

/// Offscreen GL_RGBA8 FBO paired with a 32-bit bottom-up DIBSection for native `UpdateLayeredWindow(ULW_ALPHA)`.
pub(super) struct WindowsLayeredPresenter {
    fbo: glow::Framebuffer,
    color_rb: glow::Renderbuffer,
    mem_dc: HDC,
    dib_bmp: HGDIOBJ,
    old_bmp: HGDIOBJ,
    dib_bits: *mut u8,
    width: u32,
    height: u32,
}

fn create_dib_section(mem_dc: HDC, width: u32, height: u32) -> Result<(HGDIOBJ, *mut u8), String> {
    let w = i32::try_from(width.max(1)).map_err(|_| "Layered width overflow".to_string())?;
    let h = i32::try_from(height.max(1)).map_err(|_| "Layered height overflow".to_string())?;
    let mut bmi: BITMAPINFO = unsafe { zeroed() };
    bmi.bmiHeader = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w,
        biHeight: h, // positive = bottom-up DIB, matching glReadPixels row order
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        ..Default::default()
    };
    let mut bits: *mut c_void = null_mut();
    // SAFETY: `mem_dc` is a valid compatible DC, `&bmi` points to initialized `BITMAPINFO`, and `&mut bits` receives OS DIB buffer.
    let bmp = unsafe { CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) }
        .map_err(|e| format!("CreateDIBSection({w}x{h}) failed: {e}"))?;
    if bits.is_null() {
        // SAFETY: `bmp` is valid HBITMAP created above when `bits` came back null.
        unsafe {
            let _ = DeleteObject(HGDIOBJ(bmp.0));
        }
        return Err(format!("CreateDIBSection({w}x{h}) returned null buffer"));
    }
    Ok((HGDIOBJ(bmp.0), bits.cast::<u8>()))
}

impl WindowsLayeredPresenter {
    pub(super) fn new(gl: &glow::Context, width: u32, height: u32) -> Result<Self, String> {
        let w = width.max(1);
        let h = height.max(1);
        // SAFETY: `CreateCompatibleDC(None)` creates a memory DC compatible with the screen.
        let mem_dc = unsafe { CreateCompatibleDC(None) };
        if mem_dc.is_invalid() {
            return Err("CreateCompatibleDC failed".to_string());
        }

        let (dib_bmp, dib_bits) = match create_dib_section(mem_dc, w, h) {
            Ok(pair) => pair,
            Err(e) => {
                // SAFETY: `mem_dc` was created cleanly above.
                unsafe {
                    let _ = DeleteDC(mem_dc);
                }
                return Err(e);
            }
        };
        // SAFETY: `mem_dc` and `dib_bmp` are valid GDI handles created above.
        let old_bmp = unsafe { SelectObject(mem_dc, dib_bmp) };

        // SAFETY: Current GL context is active; allocating RGBA8 renderbuffer attached to `fbo`.
        let gl_res: Result<(glow::Framebuffer, glow::Renderbuffer), String> = (|| unsafe {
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
        })();

        let (fbo, color_rb) = match gl_res {
            Ok(pair) => pair,
            Err(e) => {
                // SAFETY: Clean up GDI handles on GL init error.
                unsafe {
                    if !old_bmp.is_invalid() {
                        SelectObject(mem_dc, old_bmp);
                    }
                    let _ = DeleteObject(dib_bmp);
                    let _ = DeleteDC(mem_dc);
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

    fn render_fbo(&self) -> glow::Framebuffer {
        self.fbo
    }

    fn ensure_size(&mut self, gl: &glow::Context, width: u32, height: u32) -> Result<(), String> {
        let w = width.max(1);
        let h = height.max(1);
        if self.width == w && self.height == h && !self.dib_bmp.is_invalid() {
            return Ok(());
        }
        let (new_bmp, new_bits) = create_dib_section(self.mem_dc, w, h)?;
        // SAFETY: Swaps new DIB into `mem_dc` before deleting old DIB.
        unsafe {
            SelectObject(self.mem_dc, new_bmp);
            if !self.dib_bmp.is_invalid() {
                let _ = DeleteObject(self.dib_bmp);
            }
        }
        self.dib_bmp = new_bmp;
        self.dib_bits = new_bits;
        self.width = w;
        self.height = h;

        // SAFETY: Current GL context is active; resizes GL renderbuffer.
        unsafe {
            gl.bind_renderbuffer(glow::RENDERBUFFER, Some(self.color_rb));
            gl.renderbuffer_storage(glow::RENDERBUFFER, glow::RGBA8, w as i32, h as i32);
            gl.bind_renderbuffer(glow::RENDERBUFFER, None);
        }
        Ok(())
    }

    fn present(
        &mut self,
        gl: &glow::Context,
        raw_handle: RawWindowHandle,
        dst_x: i32,
        dst_y: i32,
    ) -> Result<(), String> {
        platform::ensure_layered_style(raw_handle);
        let hwnd = match raw_handle {
            RawWindowHandle::Win32(w32) => HWND(w32.hwnd.get() as *mut c_void),
            _ => return Err("Expected Win32 handle".to_string()),
        };

        let byte_len = (self.width as usize)
            .checked_mul(self.height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| "Layered pixel buffer size overflow".to_string())?;
        // SAFETY: `self.dib_bits` points to the live `byte_len` DIBSection owned by `self.dib_bmp`.
        let dib_slice = unsafe { std::slice::from_raw_parts_mut(self.dib_bits, byte_len) };

        // SAFETY: `self.fbo` is bound and complete at `[self.width, self.height]`.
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

        let pt_dst = POINT { x: dst_x, y: dst_y };
        let sz = SIZE {
            cx: self.width as i32,
            cy: self.height as i32,
        };
        let pt_src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: 0, // AC_SRC_OVER
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: 1, // AC_SRC_ALPHA
        };
        // SAFETY: `hwnd` is a live `WS_EX_LAYERED` window and `mem_dc` holds the populated 32-bit DIBSection.
        unsafe {
            UpdateLayeredWindow(
                hwnd,
                None,
                Some(&pt_dst),
                Some(&sz),
                Some(self.mem_dc),
                Some(&pt_src),
                Default::default(),
                Some(&blend),
                ULW_ALPHA,
            )
            .map_err(|e| format!("UpdateLayeredWindow failed: {e}"))?;
        }
        Ok(())
    }

    fn destroy(&mut self, gl: &glow::Context) {
        // SAFETY: Current GL context is active; cleans up GL and GDI resources once.
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.delete_renderbuffer(self.color_rb);
            gl.delete_framebuffer(self.fbo);
            if !self.old_bmp.is_invalid() {
                SelectObject(self.mem_dc, self.old_bmp);
                self.old_bmp = HGDIOBJ::default();
            }
            if !self.dib_bmp.is_invalid() {
                let _ = DeleteObject(self.dib_bmp);
                self.dib_bmp = HGDIOBJ::default();
            }
            if !self.mem_dc.is_invalid() {
                let _ = DeleteDC(self.mem_dc);
                self.mem_dc = HDC::default();
            }
        }
        self.dib_bits = null_mut();
    }
}

pub(super) enum WindowsTransparentPresenter {
    DComp(WindowsDCompPresenter),
    Layered(WindowsLayeredPresenter),
}

impl WindowsTransparentPresenter {
    pub(super) fn is_dcomp(&self) -> bool {
        matches!(self, Self::DComp(_))
    }

    pub(super) fn render_fbo(&self) -> glow::Framebuffer {
        match self {
            Self::DComp(d) => d.render_fbo(),
            Self::Layered(l) => l.render_fbo(),
        }
    }

    pub(super) fn ensure_size(
        &mut self,
        gl: &glow::Context,
        w: u32,
        h: u32,
    ) -> Result<(), String> {
        match self {
            Self::DComp(d) => d.ensure_size(gl, w, h),
            Self::Layered(l) => l.ensure_size(gl, w, h),
        }
    }

    pub(super) fn present(
        &mut self,
        gl: &glow::Context,
        raw_handle: RawWindowHandle,
        dst_x: i32,
        dst_y: i32,
    ) -> Result<(), String> {
        match self {
            Self::DComp(d) => d.present(gl),
            Self::Layered(l) => l.present(gl, raw_handle, dst_x, dst_y),
        }
    }

    pub(super) fn destroy(&mut self, gl: &glow::Context) {
        match self {
            Self::DComp(d) => d.destroy(gl),
            Self::Layered(l) => l.destroy(gl),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::clamp_premultiplied_bgra;

    #[test]
    fn clamp_premultiplied_bgra_enforces_rgb_le_alpha() {
        let mut buf = [
            255, 180, 90, 128,
            40, 80, 120, 200,
            0, 0, 0, 1,
            10, 20, 30, 0,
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
