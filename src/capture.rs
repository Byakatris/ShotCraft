use egui::{Pos2, Rect, Vec2};
use image::RgbaImage;
use xcap::{Monitor, Window};

use crate::{diagnostics, platform};

/// Return `true` when `img` is empty or every pixel has zero RGB channels.
/// Exits on the very first non-black pixel (< 1 us on normal desktop frames).
pub fn is_image_all_black(img: &RgbaImage) -> bool {
    let raw = img.as_raw();
    if raw.len() < 4 {
        return true;
    }
    raw.as_chunks::<4>()
        .0
        .iter()
        .all(|px| px[0] == 0 && px[1] == 0 && px[2] == 0)
}

fn capture_monitor_with_fallback(
    x: i32,
    y: i32,
    raw_w: u32,
    raw_h: u32,
    xcap_capture: impl FnOnce() -> Result<RgbaImage, String>,
) -> Result<RgbaImage, String> {
    let mut black_candidate: Option<RgbaImage> = None;

    if let Some(fast) = platform::capture_monitor_fast(x, y, raw_w, raw_h) {
        if !is_image_all_black(&fast) {
            return Ok(fast);
        }
        black_candidate = Some(fast);
    }

    let xcap_err = match xcap_capture() {
        Ok(img) => {
            if !is_image_all_black(&img) {
                return Ok(img);
            }
            diagnostics::log_info(
                "capture.wgc",
                &format!(
                    "Primary/WGC capture returned all-black frame for ({x},{y} {raw_w}x{raw_h}); trying GDI fallback"
                ),
            );
            black_candidate = Some(img);
            None
        }
        Err(e) => Some(e),
    };

    if let Some(gdi) = platform::capture_monitor_fallback(x, y, raw_w, raw_h)
        && (!is_image_all_black(&gdi) || black_candidate.is_none())
    {
        diagnostics::log_info(
            "capture.gdi",
            &format!("Used Win32 GDI BitBlt fallback for ({x},{y} {raw_w}x{raw_h})"),
        );
        return Ok(gdi);
    }

    if let Some(black) = black_candidate {
        return Ok(black);
    }

    Err(xcap_err.unwrap_or_else(|| "Screen capture failed".to_string()))
}

pub struct CapturedScreen {
    pub image: RgbaImage,
    pub x: i32,
    pub y: i32,
    pub logical_width: f32,
    pub logical_height: f32,
    pub scale_factor: f32,
    pub physical_width: u32,
    pub physical_height: u32,
    pub physical_coords: bool,
    pub physical_size_mm: Option<(f32, f32)>,
}

#[derive(Debug, Clone)]
pub struct WindowCandidate {
    pub rect: Rect,
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenMetrics {
    pub logical_width: f32,
    pub logical_height: f32,
    pub scale_factor: f32,
    pub physical_width: u32,
    pub physical_height: u32,
    pub physical_coords: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VirtualBounds {
    pub min_x: i32,
    pub min_y: i32,
    pub logical_width: f32,
    pub logical_height: f32,
    pub scale_factor: f32,
    pub physical_width: u32,
    pub physical_height: u32,
    pub physical_coords: bool,
}

/// Pure helper computing logical/physical screen dimensions and coordinate convention.
pub fn compute_screen_metrics(
    raw_w: u32,
    raw_h: u32,
    img_w: u32,
    img_h: u32,
    reported_scale: f32,
    native_physical_coords: bool,
) -> ScreenMetrics {
    let raw_wf = raw_w.max(1) as f32;
    let raw_hf = raw_h.max(1) as f32;
    let rep_scale = reported_scale.max(1.0);

    // macOS reports logical points in Monitor::width/height while captured image is physical pixels.
    // Windows and Linux X11 report physical pixels in both Monitor::width/height and captured image.
    if raw_w > 0 && (img_w as f32) > raw_wf * 1.05 {
        let scale = (img_w as f32 / raw_wf).max(1.0);
        ScreenMetrics {
            logical_width: raw_wf,
            logical_height: raw_hf,
            scale_factor: scale,
            physical_width: img_w.max(1),
            physical_height: img_h.max(1),
            physical_coords: false,
        }
    } else {
        let phys_w = raw_w.max(img_w).max(1);
        let phys_h = raw_h.max(img_h).max(1);
        ScreenMetrics {
            logical_width: phys_w as f32 / rep_scale,
            logical_height: phys_h as f32 / rep_scale,
            scale_factor: rep_scale,
            physical_width: phys_w,
            physical_height: phys_h,
            physical_coords: native_physical_coords,
        }
    }
}

fn finalize_captured_screen(
    img: RgbaImage,
    x: i32,
    y: i32,
    raw_w: u32,
    raw_h: u32,
    reported_scale: f32,
    physical_size_mm: Option<(f32, f32)>,
) -> CapturedScreen {
    let native_physical = cfg!(any(target_os = "windows", target_os = "linux"));
    let metrics = compute_screen_metrics(
        raw_w,
        raw_h,
        img.width(),
        img.height(),
        reported_scale,
        native_physical,
    );

    CapturedScreen {
        image: img,
        x,
        y,
        logical_width: metrics.logical_width,
        logical_height: metrics.logical_height,
        scale_factor: metrics.scale_factor,
        physical_width: metrics.physical_width,
        physical_height: metrics.physical_height,
        physical_coords: metrics.physical_coords,
        physical_size_mm,
    }
}

fn capture_single_monitor(monitor: &Monitor) -> Result<CapturedScreen, String> {
    let x = monitor.x().map_err(|e| e.to_string())?;
    let y = monitor.y().map_err(|e| e.to_string())?;
    let raw_w = monitor.width().map_err(|e| e.to_string())?;
    let raw_h = monitor.height().map_err(|e| e.to_string())?;
    let reported_scale = monitor.scale_factor().unwrap_or(1.0).max(1.0);
    let physical_size_mm = platform::monitor_physical_size_mm(x, y, raw_w, raw_h);

    let img = capture_monitor_with_fallback(x, y, raw_w, raw_h, || {
        monitor
            .capture_image()
            .map_err(|e| format!("Screen capture failed (check Screen Recording permission): {e}"))
    })?;

    Ok(finalize_captured_screen(
        img,
        x,
        y,
        raw_w,
        raw_h,
        reported_scale,
        physical_size_mm,
    ))
}

/// Capture the monitor currently under the mouse cursor (falling back to primary monitor).
pub fn capture_primary_screen() -> Result<CapturedScreen, String> {
    let monitor = platform::cursor_position()
        .and_then(|(cx, cy)| Monitor::from_point(cx, cy).ok())
        .or_else(|| {
            let monitors = Monitor::all().ok()?;
            monitors
                .iter()
                .find(|m| m.is_primary().unwrap_or(false))
                .cloned()
                .or_else(|| monitors.into_iter().next())
        })
        .ok_or_else(|| "No monitors found".to_string())?;

    capture_single_monitor(&monitor)
}

/// Capture every connected monitor concurrently (one `CapturedScreen` per display).
pub fn capture_all_monitors() -> Result<Vec<CapturedScreen>, String> {
    let monitors = Monitor::all().map_err(|e| format!("Failed to list monitors: {e}"))?;
    if monitors.len() <= 1 {
        return match monitors.first() {
            Some(m) => Ok(vec![capture_single_monitor(m)?]),
            None => Ok(vec![capture_primary_screen()?]),
        };
    }

    struct MonitorMeta {
        x: i32,
        y: i32,
        raw_w: u32,
        raw_h: u32,
        reported_scale: f32,
        physical_size_mm: Option<(f32, f32)>,
    }

    let meta: Vec<MonitorMeta> = monitors
        .iter()
        .filter_map(|m| {
            let x = m.x().ok()?;
            let y = m.y().ok()?;
            let raw_w = m.width().ok()?;
            let raw_h = m.height().ok()?;
            let reported_scale = m.scale_factor().unwrap_or(1.0).max(1.0);
            let physical_size_mm = platform::monitor_physical_size_mm(x, y, raw_w, raw_h);
            Some(MonitorMeta {
                x,
                y,
                raw_w,
                raw_h,
                reported_scale,
                physical_size_mm,
            })
        })
        .collect();

    let mut caps = Vec::with_capacity(meta.len());
    std::thread::scope(|scope| {
        let handles: Vec<_> = meta
            .iter()
            .map(|m| {
                let (x, y, raw_w, raw_h, reported_scale, physical_size_mm) = (
                    m.x,
                    m.y,
                    m.raw_w,
                    m.raw_h,
                    m.reported_scale,
                    m.physical_size_mm,
                );
                scope.spawn(move || {
                    let img = capture_monitor_with_fallback(x, y, raw_w, raw_h, || {
                        let cx = x.saturating_add((raw_w / 2) as i32);
                        let cy = y.saturating_add((raw_h / 2) as i32);
                        Monitor::from_point(cx, cy)
                            .map_err(|e| e.to_string())?
                            .capture_image()
                            .map_err(|e| e.to_string())
                    })
                    .ok()?;
                    Some(finalize_captured_screen(
                        img,
                        x,
                        y,
                        raw_w,
                        raw_h,
                        reported_scale,
                        physical_size_mm,
                    ))
                })
            })
            .collect();
        for h in handles {
            if let Ok(Some(cap)) = h.join() {
                caps.push(cap);
            }
        }
    });

    if caps.is_empty() {
        caps.push(capture_primary_screen()?);
    }
    Ok(caps)
}

/// Enumerate connected monitors with 1x1 blank images (no screenshot taken) for live overlay drawing.
pub fn list_monitors_as_blank_screens() -> Result<Vec<CapturedScreen>, String> {
    let monitors = Monitor::all().map_err(|e| format!("Failed to list monitors: {e}"))?;
    let mut caps = Vec::with_capacity(monitors.len());
    let native_physical = cfg!(any(target_os = "windows", target_os = "linux"));
    for m in monitors {
        let Ok(x) = m.x() else { continue };
        let Ok(y) = m.y() else { continue };
        let Ok(rw) = m.width() else { continue };
        let Ok(rh) = m.height() else { continue };
        let reported_scale = m.scale_factor().unwrap_or(1.0).max(1.0);
        let (logical_width, logical_height, physical_width, physical_height, physical_coords) =
            if native_physical {
                (
                    rw as f32 / reported_scale,
                    rh as f32 / reported_scale,
                    rw.max(1),
                    rh.max(1),
                    true,
                )
            } else {
                (
                    rw as f32,
                    rh as f32,
                    ((rw as f32) * reported_scale).round().max(1.0) as u32,
                    ((rh as f32) * reported_scale).round().max(1.0) as u32,
                    false,
                )
            };
        let physical_size_mm = platform::monitor_physical_size_mm(x, y, rw, rh);
        caps.push(CapturedScreen {
            image: RgbaImage::new(1, 1),
            x,
            y,
            logical_width,
            logical_height,
            scale_factor: reported_scale,
            physical_width,
            physical_height,
            physical_coords,
            physical_size_mm,
        });
    }
    if caps.is_empty() {
        return Err("No monitors found".to_string());
    }
    Ok(caps)
}

/// Compute unified virtual-desktop bounds across all monitors using overflow-safe `i64` coordinate arithmetic.
pub fn compute_virtual_bounds(caps: &[CapturedScreen]) -> VirtualBounds {
    if caps.is_empty() {
        return VirtualBounds {
            min_x: 0,
            min_y: 0,
            logical_width: 1920.0,
            logical_height: 1080.0,
            scale_factor: 1.0,
            physical_width: 1920,
            physical_height: 1080,
            physical_coords: false,
        };
    }
    if caps.len() == 1 {
        let c = &caps[0];
        return VirtualBounds {
            min_x: c.x,
            min_y: c.y,
            logical_width: c.logical_width,
            logical_height: c.logical_height,
            scale_factor: c.scale_factor,
            physical_width: c.physical_width.max(1),
            physical_height: c.physical_height.max(1),
            physical_coords: c.physical_coords,
        };
    }

    let any_physical = caps.iter().any(|c| c.physical_coords);
    let unified_scale = caps.iter().map(|c| c.scale_factor).fold(1.0_f32, f32::max);
    let min_x = caps.iter().map(|c| c.x).min().unwrap_or(0);
    let min_y = caps.iter().map(|c| c.y).min().unwrap_or(0);
    let min_x64 = i64::from(min_x);
    let min_y64 = i64::from(min_y);

    if any_physical {
        let max_x = caps
            .iter()
            .map(|c| i64::from(c.x) + i64::from(c.physical_width))
            .max()
            .unwrap_or(1920);
        let max_y = caps
            .iter()
            .map(|c| i64::from(c.y) + i64::from(c.physical_height))
            .max()
            .unwrap_or(1080);
        let span_w = (max_x - min_x64).clamp(1, i64::from(u32::MAX));
        let span_h = (max_y - min_y64).clamp(1, i64::from(u32::MAX));
        let out_w = u32::try_from(span_w).unwrap_or(1);
        let out_h = u32::try_from(span_h).unwrap_or(1);
        let total_log_w = out_w as f32 / unified_scale;
        let total_log_h = out_h as f32 / unified_scale;
        VirtualBounds {
            min_x,
            min_y,
            logical_width: total_log_w,
            logical_height: total_log_h,
            scale_factor: unified_scale,
            physical_width: out_w,
            physical_height: out_h,
            physical_coords: true,
        }
    } else {
        let max_x = caps
            .iter()
            .map(|c| i64::from(c.x) + c.logical_width.round() as i64)
            .max()
            .unwrap_or(1920);
        let max_y = caps
            .iter()
            .map(|c| i64::from(c.y) + c.logical_height.round() as i64)
            .max()
            .unwrap_or(1080);
        let total_log_w = (max_x - min_x64).max(1) as f32;
        let total_log_h = (max_y - min_y64).max(1) as f32;
        let out_w = (total_log_w * unified_scale).round().max(1.0) as u32;
        let out_h = (total_log_h * unified_scale).round().max(1.0) as u32;
        VirtualBounds {
            min_x,
            min_y,
            logical_width: total_log_w,
            logical_height: total_log_h,
            scale_factor: unified_scale,
            physical_width: out_w,
            physical_height: out_h,
            physical_coords: false,
        }
    }
}

/// Map a monitor pane's origin into unified virtual-desktop logical coordinates.
pub fn pane_virtual_offset(screen: &CapturedScreen, virtual_screen: &CapturedScreen) -> Vec2 {
    let dx = i64::from(screen.x) - i64::from(virtual_screen.x);
    let dy = i64::from(screen.y) - i64::from(virtual_screen.y);
    if virtual_screen.physical_coords {
        Vec2::new(
            dx as f32 / virtual_screen.scale_factor,
            dy as f32 / virtual_screen.scale_factor,
        )
    } else {
        Vec2::new(dx as f32, dy as f32)
    }
}

/// Scale factor converting local egui pane points to unified virtual-desktop logical points.
pub fn pane_virtual_scale(screen: &CapturedScreen, virtual_screen: &CapturedScreen) -> f32 {
    if virtual_screen.physical_coords {
        (screen.scale_factor / virtual_screen.scale_factor).max(0.1)
    } else {
        1.0
    }
}

/// Compute unified virtual-desktop bounds without allocating a full-resolution composite image.
pub fn composite_monitors_metadata(caps: &[CapturedScreen]) -> CapturedScreen {
    compute_virtual_bounds(caps).into_metadata_screen()
}

impl VirtualBounds {
    fn into_metadata_screen(self) -> CapturedScreen {
        CapturedScreen {
            image: RgbaImage::new(1, 1),
            x: self.min_x,
            y: self.min_y,
            logical_width: self.logical_width,
            logical_height: self.logical_height,
            scale_factor: self.scale_factor,
            physical_width: self.physical_width,
            physical_height: self.physical_height,
            physical_coords: self.physical_coords,
            physical_size_mm: None,
        }
    }
}

impl CapturedScreen {
    pub fn metadata_only(&self) -> Self {
        Self {
            image: RgbaImage::new(1, 1),
            x: self.x,
            y: self.y,
            logical_width: self.logical_width,
            logical_height: self.logical_height,
            scale_factor: self.scale_factor,
            physical_width: self.physical_width,
            physical_height: self.physical_height,
            physical_coords: self.physical_coords,
            physical_size_mm: self.physical_size_mm,
        }
    }

    /// Physical screen pixels per centimeter `(x, y)` derived from OS/EDID physical size,
    /// falling back to `96 * scale_factor` DPI when unavailable.
    pub fn px_per_cm(&self) -> (f32, f32) {
        if let Some((w_mm, h_mm)) = self.physical_size_mm
            && w_mm > 1.0
            && h_mm > 1.0
        {
            return (
                self.physical_width.max(1) as f32 / (w_mm / 10.0),
                self.physical_height.max(1) as f32 / (h_mm / 10.0),
            );
        }
        let ppc = (96.0 * self.scale_factor.max(1.0)) / 2.54;
        (ppc, ppc)
    }
}

fn pane_placement_in_virtual(
    screen: &CapturedScreen,
    virtual_screen: &CapturedScreen,
) -> (u32, u32, i64, i64) {
    if virtual_screen.physical_coords {
        (
            screen.physical_width.max(1),
            screen.physical_height.max(1),
            i64::from(screen.x) - i64::from(virtual_screen.x),
            i64::from(screen.y) - i64::from(virtual_screen.y),
        )
    } else {
        (
            (screen.logical_width * virtual_screen.scale_factor)
                .round()
                .max(1.0) as u32,
            (screen.logical_height * virtual_screen.scale_factor)
                .round()
                .max(1.0) as u32,
            ((i64::from(screen.x) - i64::from(virtual_screen.x)) as f32 * virtual_screen.scale_factor)
                .round() as i64,
            ((i64::from(screen.y) - i64::from(virtual_screen.y)) as f32 * virtual_screen.scale_factor)
                .round() as i64,
        )
    }
}

/// Lazily crop only the exact `selection` pixel region from per-monitor captures without allocating a full multi-monitor canvas.
pub fn crop_monitors_region(
    screens: &[CapturedScreen],
    virtual_screen: &CapturedScreen,
    selection: Rect,
) -> RgbaImage {
    let vw = virtual_screen.physical_width.max(1) as i32;
    let vh = virtual_screen.physical_height.max(1) as i32;
    let sf = virtual_screen.scale_factor;

    let x0 = ((selection.min.x * sf).round() as i32).clamp(0, vw - 1);
    let x1 = ((selection.max.x * sf).round() as i32).clamp(x0 + 1, vw);
    let y0 = ((selection.min.y * sf).round() as i32).clamp(0, vh - 1);
    let y1 = ((selection.max.y * sf).round() as i32).clamp(y0 + 1, vh);

    let out_w = (x1 - x0) as u32;
    let out_h = (y1 - y0) as u32;
    let mut canvas = RgbaImage::from_pixel(out_w, out_h, image::Rgba([0, 0, 0, 255]));

    for s in screens {
        if s.image.width() <= 1 && s.image.height() <= 1 {
            continue;
        }
        let (target_w, target_h, dx, dy) = pane_placement_in_virtual(s, virtual_screen);
        let ix0 = dx.max(i64::from(x0));
        let iy0 = dy.max(i64::from(y0));
        let ix1 = (dx + i64::from(target_w)).min(i64::from(x1));
        let iy1 = (dy + i64::from(target_h)).min(i64::from(y1));
        if ix0 >= ix1 || iy0 >= iy1 {
            continue;
        }

        let dst_x = ix0 - i64::from(x0);
        let dst_y = iy0 - i64::from(y0);
        let crop_w = (ix1 - ix0) as u32;
        let crop_h = (iy1 - iy0) as u32;
        let src_x = (ix0 - dx) as u32;
        let src_y = (iy0 - dy) as u32;

        if s.image.width() == target_w && s.image.height() == target_h {
            let src_raw = s.image.as_raw();
            let dst_raw = canvas.as_mut();
            let src_stride = (s.image.width() as usize) * 4;
            let dst_stride = (out_w as usize) * 4;
            let copy_bytes = (crop_w as usize) * 4;
            for row in 0..(crop_h as usize) {
                let sy = (src_y as usize) + row;
                let dy = (dst_y as usize) + row;
                let s_off = sy * src_stride + (src_x as usize) * 4;
                let d_off = dy * dst_stride + (dst_x as usize) * 4;
                dst_raw[d_off..d_off + copy_bytes]
                    .copy_from_slice(&src_raw[s_off..s_off + copy_bytes]);
            }
        } else {
            let img_w = s.image.width().max(1);
            let img_h = s.image.height().max(1);
            let rx0 = ((u64::from(src_x) * u64::from(img_w)) / u64::from(target_w.max(1))) as u32;
            let ry0 = ((u64::from(src_y) * u64::from(img_h)) / u64::from(target_h.max(1))) as u32;
            let rx1 = ((u64::from(src_x + crop_w) * u64::from(img_w))
                .div_ceil(u64::from(target_w.max(1))) as u32)
                .clamp(rx0 + 1, img_w);
            let ry1 = ((u64::from(src_y + crop_h) * u64::from(img_h))
                .div_ceil(u64::from(target_h.max(1))) as u32)
                .clamp(ry0 + 1, img_h);
            let sub_src = image::imageops::crop_imm(&s.image, rx0, ry0, rx1 - rx0, ry1 - ry0);
            let resized = image::imageops::resize(
                &*sub_src,
                crop_w,
                crop_h,
                image::imageops::FilterType::Triangle,
            );
            let src_raw = resized.as_raw();
            let dst_raw = canvas.as_mut();
            let src_stride = (crop_w as usize) * 4;
            let dst_stride = (out_w as usize) * 4;
            for row in 0..(crop_h as usize) {
                let dy = (dst_y as usize) + row;
                let s_off = row * src_stride;
                let d_off = dy * dst_stride + (dst_x as usize) * 4;
                dst_raw[d_off..d_off + src_stride]
                    .copy_from_slice(&src_raw[s_off..s_off + src_stride]);
            }
        }
    }

    canvas
}

/// Composite all captured monitors into one unified virtual-desktop image.
#[cfg_attr(not(test), allow(dead_code))]
pub fn composite_monitors(caps: &[CapturedScreen]) -> CapturedScreen {
    if caps.len() == 1 {
        let c = &caps[0];
        return CapturedScreen {
            image: c.image.clone(),
            x: c.x,
            y: c.y,
            logical_width: c.logical_width,
            logical_height: c.logical_height,
            scale_factor: c.scale_factor,
            physical_width: c.physical_width,
            physical_height: c.physical_height,
            physical_coords: c.physical_coords,
            physical_size_mm: c.physical_size_mm,
        };
    }

    let bounds = compute_virtual_bounds(caps);
    let mut canvas = RgbaImage::from_pixel(
        bounds.physical_width,
        bounds.physical_height,
        image::Rgba([0, 0, 0, 255]),
    );

    let virt_meta = bounds.into_metadata_screen();

    for c in caps {
        let (target_w, target_h, dx, dy) = pane_placement_in_virtual(c, &virt_meta);
        if c.image.width() == target_w && c.image.height() == target_h {
            image::imageops::overlay(&mut canvas, &c.image, dx, dy);
        } else {
            let resized = image::imageops::resize(
                &c.image,
                target_w,
                target_h,
                image::imageops::FilterType::Triangle,
            );
            image::imageops::overlay(&mut canvas, &resized, dx, dy);
        }
    }

    CapturedScreen {
        image: canvas,
        x: bounds.min_x,
        y: bounds.min_y,
        logical_width: bounds.logical_width,
        logical_height: bounds.logical_height,
        scale_factor: bounds.scale_factor,
        physical_width: bounds.physical_width,
        physical_height: bounds.physical_height,
        physical_coords: bounds.physical_coords,
        physical_size_mm: None,
    }
}

/// Prepare virtual-screen metadata without duplicating multi-monitor buffers up front.
/// Single-monitor captures move their buffer directly into `virtual_screen`.
pub fn take_composite_virtual_screen(
    mut screens: Vec<CapturedScreen>,
) -> (CapturedScreen, Vec<CapturedScreen>) {
    if screens.len() == 1 {
        let mut single = screens.remove(0);
        let full_img = std::mem::replace(&mut single.image, RgbaImage::new(1, 1));
        let mut virtual_screen = single.metadata_only();
        virtual_screen.image = full_img;
        (virtual_screen, vec![single])
    } else {
        let virt_meta = composite_monitors_metadata(&screens);
        (virt_meta, screens)
    }
}

/// List visible application windows in front-to-back order mapped onto `screen` virtual coordinates.
pub fn list_windows_on_screen(screen: &CapturedScreen) -> Vec<WindowCandidate> {
    if let Some(win_list) = platform::list_platform_windows(screen) {
        return win_list;
    }

    let Ok(windows) = Window::all() else {
        return Vec::new();
    };
    let my_pid = std::process::id();
    let screen_rect = Rect::from_min_size(
        Pos2::ZERO,
        Vec2::new(screen.logical_width, screen.logical_height),
    );

    let mut entries: Vec<(i32, WindowCandidate)> = Vec::new();
    for w in windows {
        let is_own = w.pid().ok() == Some(my_pid);
        if w.is_minimized().unwrap_or(false) {
            continue;
        }
        let Ok(wx) = w.x() else { continue };
        let Ok(wy) = w.y() else { continue };
        let Ok(ww) = w.width() else { continue };
        let Ok(wh) = w.height() else { continue };
        if ww < 24 || wh < 24 {
            continue;
        }
        let app = w.app_name().unwrap_or_default();
        if app == "Window Server"
            || app == "Dock"
            || app == "Notification Center"
            || app == "Program Manager"
            || app == "Windows Input Experience"
        {
            continue;
        }

        let div = if screen.physical_coords {
            screen.scale_factor
        } else {
            1.0
        };
        let rect = Rect::from_min_size(
            Pos2::new((wx - screen.x) as f32 / div, (wy - screen.y) as f32 / div),
            Vec2::new(ww as f32 / div, wh as f32 / div),
        )
        .intersect(screen_rect);

        if rect.width() < 24.0 || rect.height() < 24.0 {
            continue;
        }

        let title = w.title().unwrap_or_default();
        if is_own
            && (title.is_empty()
                || matches!(
                    title.as_str(),
                    "ShotCraft Capture" | "ShotCraft Flash" | "ShotCraft Menu"
                ))
        {
            continue;
        }
        let label = if title.is_empty() {
            app
        } else if app.is_empty() {
            title
        } else {
            format!("{app} — {title}")
        };

        let z = w.z().unwrap_or(0);
        entries.push((z, WindowCandidate { rect, label }));
    }

    entries.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    entries.into_iter().map(|(_, c)| c).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_metrics_macos_retina_and_125_scaling() {
        let m = compute_screen_metrics(1440, 900, 2880, 1800, 2.0, false);
        assert_eq!(
            m,
            ScreenMetrics {
                logical_width: 1440.0,
                logical_height: 900.0,
                scale_factor: 2.0,
                physical_width: 2880,
                physical_height: 1800,
                physical_coords: false,
            }
        );

        let m125 = compute_screen_metrics(1920, 1080, 2400, 1350, 1.25, false);
        assert_eq!(
            m125,
            ScreenMetrics {
                logical_width: 1920.0,
                logical_height: 1080.0,
                scale_factor: 1.25,
                physical_width: 2400,
                physical_height: 1350,
                physical_coords: false,
            }
        );
    }

    #[test]
    fn screen_metrics_windows_hidpi() {
        let m = compute_screen_metrics(1920, 1080, 1920, 1080, 1.25, true);
        assert!((m.logical_width - 1536.0).abs() < 0.01);
        assert!((m.logical_height - 864.0).abs() < 0.01);
        assert_eq!(
            (m.scale_factor, m.physical_width, m.physical_height, m.physical_coords),
            (1.25, 1920, 1080, true)
        );

        let m2 = compute_screen_metrics(3840, 2160, 3840, 2160, 2.0, true);
        assert_eq!(
            m2,
            ScreenMetrics {
                logical_width: 1920.0,
                logical_height: 1080.0,
                scale_factor: 2.0,
                physical_width: 3840,
                physical_height: 2160,
                physical_coords: true,
            }
        );
    }

    #[test]
    fn negative_monitor_offsets_left_and_above_primary() {
        let left_above = CapturedScreen {
            image: RgbaImage::from_pixel(1920, 1080, image::Rgba([25, 50, 75, 255])),
            x: -1920,
            y: -1080,
            logical_width: 1920.0,
            logical_height: 1080.0,
            scale_factor: 1.0,
            physical_width: 1920,
            physical_height: 1080,
            physical_coords: true,
            physical_size_mm: None,
        };
        let primary = CapturedScreen {
            image: RgbaImage::from_pixel(3840, 2160, image::Rgba([10, 20, 30, 255])),
            x: 0,
            y: 0,
            logical_width: 1920.0,
            logical_height: 1080.0,
            scale_factor: 2.0,
            physical_width: 3840,
            physical_height: 2160,
            physical_coords: true,
            physical_size_mm: None,
        };

        let bounds = compute_virtual_bounds(&[left_above, primary]);
        assert_eq!(bounds.min_x, -1920);
        assert_eq!(bounds.min_y, -1080);
        assert_eq!(bounds.physical_width, 5760);
        assert_eq!(bounds.physical_height, 3240);
        assert_eq!(bounds.scale_factor, 2.0);
        assert!(bounds.physical_coords);

        let virt = composite_monitors_metadata(&[
            CapturedScreen {
                image: RgbaImage::new(1, 1),
                x: -1920,
                y: -1080,
                logical_width: 1920.0,
                logical_height: 1080.0,
                scale_factor: 1.0,
                physical_width: 1920,
                physical_height: 1080,
                physical_coords: true,
                physical_size_mm: None,
            },
            CapturedScreen {
                image: RgbaImage::new(1, 1),
                x: 0,
                y: 0,
                logical_width: 1920.0,
                logical_height: 1080.0,
                scale_factor: 2.0,
                physical_width: 3840,
                physical_height: 2160,
                physical_coords: true,
                physical_size_mm: None,
            },
        ]);
        let primary_meta = CapturedScreen {
            image: RgbaImage::new(1, 1),
            x: 0,
            y: 0,
            logical_width: 1920.0,
            logical_height: 1080.0,
            scale_factor: 2.0,
            physical_width: 3840,
            physical_height: 2160,
            physical_coords: true,
            physical_size_mm: None,
        };
        assert_eq!(pane_virtual_offset(&primary_meta, &virt), Vec2::new(960.0, 540.0));
        assert_eq!(pane_virtual_scale(&primary_meta, &virt), 1.0);
    }

    #[test]
    fn composite_windows_mixed_dpi_monitors_exact_alignment() {
        let m0 = CapturedScreen {
            image: RgbaImage::from_pixel(3840, 2160, image::Rgba([10, 20, 30, 255])),
            x: 0,
            y: 0,
            logical_width: 1920.0,
            logical_height: 1080.0,
            scale_factor: 2.0,
            physical_width: 3840,
            physical_height: 2160,
            physical_coords: true,
            physical_size_mm: None,
        };
        let m1 = CapturedScreen {
            image: RgbaImage::from_pixel(1920, 1080, image::Rgba([200, 100, 50, 255])),
            x: 3840,
            y: 0,
            logical_width: 1920.0,
            logical_height: 1080.0,
            scale_factor: 1.0,
            physical_width: 1920,
            physical_height: 1080,
            physical_coords: true,
            physical_size_mm: None,
        };

        let comp = composite_monitors(&[m0, m1]);
        assert_eq!(comp.image.width(), 5760);
        assert_eq!(comp.image.height(), 2160);
        assert!(comp.physical_coords);
        assert_eq!(*comp.image.get_pixel(100, 100), image::Rgba([10, 20, 30, 255]));
        assert_eq!(*comp.image.get_pixel(3900, 100), image::Rgba([200, 100, 50, 255]));
    }

    #[test]
    fn lazy_crop_monitors_region_matches_cross_monitor_composite() {
        let m0 = CapturedScreen {
            image: RgbaImage::from_pixel(3840, 2160, image::Rgba([10, 20, 30, 255])),
            x: 0,
            y: 0,
            logical_width: 1920.0,
            logical_height: 1080.0,
            scale_factor: 2.0,
            physical_width: 3840,
            physical_height: 2160,
            physical_coords: true,
            physical_size_mm: None,
        };
        let m1 = CapturedScreen {
            image: RgbaImage::from_pixel(1920, 1080, image::Rgba([200, 100, 50, 255])),
            x: 3840,
            y: 0,
            logical_width: 1920.0,
            logical_height: 1080.0,
            scale_factor: 1.0,
            physical_width: 1920,
            physical_height: 1080,
            physical_coords: true,
            physical_size_mm: None,
        };
        let screens = vec![m0, m1];
        let virt = composite_monitors_metadata(&screens);
        // Span boundary at physical x=3840 -> logical x=1920 (scale=2.0)
        let sel = Rect::from_min_max(Pos2::new(1900.0, 20.0), Pos2::new(1940.0, 60.0));
        let cropped = crop_monitors_region(&screens, &virt, sel);
        assert_eq!(cropped.width(), 80);
        assert_eq!(cropped.height(), 80);
        assert_eq!(*cropped.get_pixel(10, 10), image::Rgba([10, 20, 30, 255]));
        assert_eq!(*cropped.get_pixel(60, 10), image::Rgba([200, 100, 50, 255]));
    }

    #[test]
    fn pane_virtual_mapping_mixed_dpi() {
        let m1 = CapturedScreen {
            image: RgbaImage::new(1, 1),
            x: 3840,
            y: 0,
            logical_width: 1920.0,
            logical_height: 1080.0,
            scale_factor: 1.0,
            physical_width: 1920,
            physical_height: 1080,
            physical_coords: true,
            physical_size_mm: None,
        };
        let virt = CapturedScreen {
            image: RgbaImage::new(1, 1),
            x: 0,
            y: 0,
            logical_width: 2880.0,
            logical_height: 1080.0,
            scale_factor: 2.0,
            physical_width: 5760,
            physical_height: 2160,
            physical_coords: true,
            physical_size_mm: None,
        };
        let off = pane_virtual_offset(&m1, &virt);
        let scale = pane_virtual_scale(&m1, &virt);
        assert_eq!(off, Vec2::new(1920.0, 0.0));
        assert_eq!(scale, 0.5);
        let gp = off + Vec2::new(960.0, 540.0) * scale;
        assert_eq!(gp.x * virt.scale_factor, 4800.0);
        assert_eq!(gp.y * virt.scale_factor, 540.0);
    }

    #[test]
    fn composite_macos_dual_display_logical_coords() {
        let m0 = CapturedScreen {
            image: RgbaImage::from_pixel(2880, 1800, image::Rgba([10, 20, 30, 255])),
            x: 0,
            y: 0,
            logical_width: 1440.0,
            logical_height: 900.0,
            scale_factor: 2.0,
            physical_width: 2880,
            physical_height: 1800,
            physical_coords: false,
            physical_size_mm: None,
        };
        let m1 = CapturedScreen {
            image: RgbaImage::from_pixel(1920, 1080, image::Rgba([40, 80, 120, 255])),
            x: 1440,
            y: 0,
            logical_width: 1920.0,
            logical_height: 1080.0,
            scale_factor: 1.0,
            physical_width: 1920,
            physical_height: 1080,
            physical_coords: false,
            physical_size_mm: None,
        };
        let comp = composite_monitors(&[m0, m1]);
        assert!(!comp.physical_coords);
        assert_eq!(comp.scale_factor, 2.0);
        assert_eq!(comp.logical_width, 3360.0);
        assert_eq!(comp.logical_height, 1080.0);
        assert_eq!(comp.image.width(), 6720);
        assert_eq!(comp.image.height(), 2160);
    }

    #[test]
    fn is_image_all_black_detects_black_and_non_black_frames() {
        let empty = RgbaImage::new(0, 0);
        assert!(is_image_all_black(&empty));

        let black = RgbaImage::from_pixel(32, 32, image::Rgba([0, 0, 0, 255]));
        assert!(is_image_all_black(&black));

        let mut single_px = black;
        single_px.put_pixel(31, 31, image::Rgba([0, 1, 0, 255]));
        assert!(!is_image_all_black(&single_px));
    }

    #[test]
    fn windows_2560x1600_150_dpi_metrics_and_crop_accuracy() {
        let m = compute_screen_metrics(2560, 1600, 2560, 1600, 1.5, true);
        assert!((m.logical_width - (2560.0 / 1.5)).abs() < 0.01);
        assert!((m.logical_height - (1600.0 / 1.5)).abs() < 0.01);
        assert_eq!(m.physical_width, 2560);
        assert_eq!(m.physical_height, 1600);
        assert!(m.physical_coords);

        let mut img = RgbaImage::from_pixel(2560, 1600, image::Rgba([15, 25, 35, 255]));
        img.put_pixel(150, 300, image::Rgba([220, 110, 40, 255]));
        let screen = CapturedScreen {
            image: img,
            x: 0,
            y: 0,
            logical_width: m.logical_width,
            logical_height: m.logical_height,
            scale_factor: 1.5,
            physical_width: 2560,
            physical_height: 1600,
            physical_coords: true,
            physical_size_mm: None,
        };
        let virt = composite_monitors_metadata(std::slice::from_ref(&screen));
        // Logical rect [100..300, 200..400] at 150% DPI -> physical [150..450, 300..600] (300x300 px)
        let sel = Rect::from_min_max(Pos2::new(100.0, 200.0), Pos2::new(300.0, 400.0));
        let cropped = crop_monitors_region(&[screen], &virt, sel);
        assert_eq!(cropped.width(), 300);
        assert_eq!(cropped.height(), 300);
        assert_eq!(*cropped.get_pixel(0, 0), image::Rgba([220, 110, 40, 255]));
    }
}
