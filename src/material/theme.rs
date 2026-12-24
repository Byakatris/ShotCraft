use egui::{Color32, CornerRadius, Stroke};

#[derive(Debug, Clone, Copy)]
pub struct ThemeColors {
    pub is_dark: bool,
    pub surface: Color32,
    pub surface_container: Color32,
    pub surface_container_high: Color32,
    pub outline: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub on_accent: Color32,
    pub on_surface: Color32,
    pub error: Color32,
}

pub(super) const COLOR_STOPS: [(f32, Color32); 12] = [
    (0.00, Color32::from_rgb(255, 255, 255)),
    (0.035, Color32::from_rgb(255, 255, 255)),
    (0.12, Color32::from_rgb(255, 59, 48)),
    (0.22, Color32::from_rgb(255, 149, 0)),
    (0.34, Color32::from_rgb(255, 214, 10)),
    (0.46, Color32::from_rgb(52, 199, 89)),
    (0.56, Color32::from_rgb(94, 234, 212)), // default light teal
    (0.70, Color32::from_rgb(10, 132, 255)),
    (0.80, Color32::from_rgb(175, 82, 222)),
    (0.88, Color32::from_rgb(255, 45, 85)),
    (0.965, Color32::from_rgb(20, 20, 20)),
    (1.00, Color32::from_rgb(20, 20, 20)),
];

impl ThemeColors {
    /// Generates a Material 3 tonal palette from the accent color seed for Light or Dark mode.
    pub fn from_seed(dark_mode: bool, accent_pos: f32) -> Self {
        let pos = safe_clamp01(accent_pos);
        let seed = sample_stops(&COLOR_STOPS, pos);
        let (h, s, _) = rgb_to_hsl(seed);
        let chroma = (seed.r().max(seed.g()).max(seed.b())
            - seed.r().min(seed.g()).min(seed.b())) as f32
            / 255.0;
        let neutral = pos <= 0.04 || pos >= 0.96 || chroma < 0.14 || s < 0.08;

        let surf_s = if neutral { 0.0 } else { (s * 0.14).min(0.14) };
        let cont_s = if neutral { 0.0 } else { (s * 0.18).min(0.18) };
        let out_s = if neutral { 0.0 } else { (s * 0.16).min(0.16) };

        if dark_mode {
            let surface = hsl_to_rgb(h, surf_s, 0.085);
            let surface_container = hsl_to_rgb(h, cont_s, 0.13);
            let surface_container_high = hsl_to_rgb(h, cont_s, 0.185);
            let outline = hsl_to_rgb(h, out_s, 0.25);
            let on_surface = hsl_to_rgb(h, if neutral { 0.0 } else { (s * 0.08).min(0.08) }, 0.91);
            let accent = if neutral {
                hsl_to_rgb(0.0, 0.0, 0.88)
            } else {
                hsl_to_rgb(h, s.clamp(0.48, 0.86), 0.72)
            };
            let lum = luminance(accent);
            let accent_hover = if lum > 220.0 {
                darken(accent, 18)
            } else {
                lighten(accent, 18)
            };
            let on_accent = if lum > 135.0 {
                hsl_to_rgb(h, if neutral { 0.0 } else { (s * 0.45).min(0.45) }, 0.12)
            } else {
                Color32::WHITE
            };
            Self {
                is_dark: true,
                surface,
                surface_container,
                surface_container_high,
                outline,
                accent,
                accent_hover,
                on_accent,
                on_surface,
                error: Color32::from_rgb(255, 130, 130),
            }
        } else {
            let surface = hsl_to_rgb(h, surf_s, 0.90);
            let surface_container = hsl_to_rgb(h, cont_s, 0.855);
            let surface_container_high = hsl_to_rgb(h, cont_s, 0.815);
            let outline = hsl_to_rgb(h, out_s, 0.74);
            let on_surface = hsl_to_rgb(h, if neutral { 0.0 } else { (s * 0.12).min(0.12) }, 0.18);
            let accent = if neutral {
                hsl_to_rgb(0.0, 0.0, 0.26)
            } else {
                hsl_to_rgb(h, s.clamp(0.42, 0.78), 0.40)
            };
            let lum = luminance(accent);
            let accent_hover = darken(accent, 16);
            let on_accent = if !neutral && lum > 140.0 {
                hsl_to_rgb(h, 0.2, 0.12)
            } else {
                Color32::WHITE
            };
            Self {
                is_dark: false,
                surface,
                surface_container,
                surface_container_high,
                outline,
                accent,
                accent_hover,
                on_accent,
                on_surface,
                error: Color32::from_rgb(186, 26, 26),
            }
        }
    }

    pub fn hover_container(&self) -> Color32 {
        if self.is_dark {
            lighten(self.surface_container_high, 10)
        } else {
            darken(self.surface_container_high, 10)
        }
    }

    /// Syncs egui's built-in `Visuals` (tooltips, `TextEdit` caret/selection, scrollbars)
    /// to this Material 3 palette, skipping style writes when unchanged.
    pub fn apply_to_egui(&self, ctx: &egui::Context) {
        let key = (self.is_dark, self.accent, self.surface_container_high);
        let id = egui::Id::new("m3_applied_visuals_key");
        let cached = ctx.data(|d| d.get_temp::<(bool, Color32, Color32)>(id));
        if cached == Some(key) {
            return;
        }
        ctx.data_mut(|d| d.insert_temp(id, key));

        ctx.style_mut(|style| {
            let v = &mut style.visuals;
            v.dark_mode = self.is_dark;
            v.window_fill = self.surface_container_high;
            v.panel_fill = self.surface;
            v.window_stroke = Stroke::NONE;
            v.window_corner_radius = CornerRadius::same(12);
            v.override_text_color = Some(self.on_surface);
            v.selection.bg_fill = with_alpha(self.accent, 80);
            v.selection.stroke = Stroke::NONE;
            v.text_cursor.stroke = Stroke::new(1.5_f32, self.accent);
            v.widgets.noninteractive.bg_fill = self.surface_container_high;
            v.widgets.noninteractive.weak_bg_fill = self.surface_container_high;
            v.widgets.noninteractive.bg_stroke = Stroke::NONE;
            v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, self.on_surface);
            v.widgets.inactive.bg_fill = self.surface_container_high;
            v.widgets.inactive.weak_bg_fill = self.surface_container_high;
            v.widgets.inactive.bg_stroke = Stroke::NONE;
            v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, with_alpha(self.on_surface, 175));
            v.widgets.hovered.bg_fill = self.hover_container();
            v.widgets.hovered.weak_bg_fill = self.hover_container();
            v.widgets.hovered.bg_stroke = Stroke::NONE;
            v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, self.on_surface);
            v.widgets.active.bg_fill = self.accent;
            v.widgets.active.weak_bg_fill = self.accent;
            v.widgets.active.bg_stroke = Stroke::NONE;
            v.widgets.active.fg_stroke = Stroke::new(1.0_f32, self.on_accent);
            v.extreme_bg_color = self.surface_container;
            v.faint_bg_color = self.surface_container;
        });
    }
}

fn rgb_to_hsl(c: Color32) -> (f32, f32, f32) {
    let r = c.r() as f32 / 255.0;
    let g = c.g() as f32 / 255.0;
    let b = c.b() as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) * 0.5;
    let d = max - min;
    if d < 1e-5 {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 {
        d / (2.0 - max - min).max(1e-5)
    } else {
        d / (max + min).max(1e-5)
    };
    let mut h = if (max - r).abs() < 1e-5 {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if (max - g).abs() < 1e-5 {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h /= 6.0;
    (h.rem_euclid(1.0), s.clamp(0.0, 1.0), l.clamp(0.0, 1.0))
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> Color32 {
    let h = h.rem_euclid(1.0);
    let s = safe_clamp01(s);
    let l = safe_clamp01(l);
    if s < 1e-5 {
        let v = (l * 255.0).round() as u8;
        return Color32::from_rgb(v, v, v);
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let hue_to_rgb = |t: f32| -> f32 {
        let t = t.rem_euclid(1.0);
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    Color32::from_rgb(
        (hue_to_rgb(h + 1.0 / 3.0) * 255.0).round() as u8,
        (hue_to_rgb(h) * 255.0).round() as u8,
        (hue_to_rgb(h - 1.0 / 3.0) * 255.0).round() as u8,
    )
}

pub fn with_alpha(c: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha)
}

pub(crate) fn luminance(c: Color32) -> f32 {
    0.299 * c.r() as f32 + 0.587 * c.g() as f32 + 0.114 * c.b() as f32
}

pub(crate) fn safe_clamp01(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

pub(super) fn lighten(c: Color32, delta: u8) -> Color32 {
    Color32::from_rgb(
        c.r().saturating_add(delta),
        c.g().saturating_add(delta),
        c.b().saturating_add(delta),
    )
}

pub(super) fn darken(c: Color32, delta: u8) -> Color32 {
    Color32::from_rgb(
        c.r().saturating_sub(delta),
        c.g().saturating_sub(delta),
        c.b().saturating_sub(delta),
    )
}

pub(super) fn sample_stops(stops: &[(f32, Color32)], t: f32) -> Color32 {
    let t = safe_clamp01(t);
    for win in stops.windows(2) {
        let (t0, c0) = win[0];
        let (t1, c1) = win[1];
        if t <= t1 {
            let f = safe_clamp01((t - t0) / (t1 - t0).max(1e-5));
            return lerp_color(c0, c1, f);
        }
    }
    stops.last().map_or(Color32::WHITE, |s| s.1)
}

pub fn color_from_slider(t: f32) -> Color32 {
    sample_stops(&COLOR_STOPS, t)
}

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = safe_clamp01(t);
    let lerp = |x: u8, y: u8| -> u8 { (x as f32 + (y as f32 - x as f32) * t).round() as u8 };
    Color32::from_rgba_unmultiplied(
        lerp(a.r(), b.r()),
        lerp(a.g(), b.g()),
        lerp(a.b(), b.b()),
        lerp(a.a(), b.a()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_clamp01_handles_nan_and_inf() {
        assert_eq!(safe_clamp01(f32::NAN), 0.0);
        assert_eq!(safe_clamp01(f32::INFINITY), 0.0);
        assert_eq!(safe_clamp01(f32::NEG_INFINITY), 0.0);
        assert_eq!(safe_clamp01(-0.5), 0.0);
        assert_eq!(safe_clamp01(2.5), 1.0);
        assert_eq!(safe_clamp01(0.42), 0.42);
    }

    #[test]
    fn theme_colors_and_stops_edge_cases() {
        assert_eq!(
            sample_stops(&COLOR_STOPS, 0.0),
            Color32::from_rgb(255, 255, 255)
        );
        assert_eq!(
            sample_stops(&COLOR_STOPS, 1.0),
            Color32::from_rgb(20, 20, 20)
        );
        assert_eq!(
            sample_stops(&COLOR_STOPS, f32::NAN),
            Color32::from_rgb(255, 255, 255)
        );

        let mid = lerp_color(Color32::BLACK, Color32::WHITE, 0.5);
        assert!((mid.r() as i32 - 128).abs() <= 1);
        assert_eq!(lerp_color(Color32::RED, Color32::BLUE, f32::NAN), Color32::RED);

        let white_dark = ThemeColors::from_seed(true, 0.0);
        assert!(white_dark.is_dark);
        assert!(luminance(white_dark.surface) < 40.0);
        assert!(luminance(white_dark.on_surface) > 200.0);
        assert!(luminance(white_dark.on_accent) < 60.0);

        let black_light = ThemeColors::from_seed(false, 1.0);
        assert!(!black_light.is_dark);
        assert!(luminance(black_light.surface) > 200.0);
        assert!(luminance(black_light.on_surface) < 65.0);
        assert_eq!(black_light.on_accent, Color32::WHITE);

        let teal_light = ThemeColors::from_seed(false, 0.56);
        let teal_dark = ThemeColors::from_seed(true, 0.56);
        assert!(luminance(teal_light.surface) > luminance(teal_light.surface_container));
        assert!(luminance(teal_dark.surface) < luminance(teal_dark.surface_container));
        assert_ne!(teal_light.hover_container(), teal_light.surface_container_high);
        assert_ne!(teal_dark.hover_container(), teal_dark.surface_container_high);

        let is_gray = |c: Color32| c.r() == c.g() && c.g() == c.b();
        for pos in [0.0, 0.03, 0.97, 1.0] {
            for dark in [false, true] {
                let th = ThemeColors::from_seed(dark, pos);
                assert!(is_gray(th.surface), "surface not neutral for pos={pos} dark={dark}: {:?}", th.surface);
                assert!(is_gray(th.surface_container), "container not neutral for pos={pos} dark={dark}: {:?}", th.surface_container);
                assert!(is_gray(th.surface_container_high), "container_high not neutral for pos={pos} dark={dark}: {:?}", th.surface_container_high);
                assert!(is_gray(th.outline), "outline not neutral for pos={pos} dark={dark}: {:?}", th.outline);
                assert!(is_gray(th.accent), "accent not neutral for pos={pos} dark={dark}: {:?}", th.accent);
            }
        }
    }
}
