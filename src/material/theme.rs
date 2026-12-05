use egui::Color32;

#[derive(Debug, Clone, Copy)]
pub struct ThemeColors {
    pub surface: Color32,
    pub surface_container: Color32,
    pub surface_container_high: Color32,
    pub outline: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub on_accent: Color32,
    pub on_surface: Color32,
}

pub(super) const BG_STOPS: [(f32, Color32); 8] = [
    (0.00, Color32::from_rgb(18, 20, 26)),
    (0.16, Color32::from_rgb(14, 20, 36)),
    (0.28, Color32::from_rgb(15, 22, 38)), // default deep navy
    (0.42, Color32::from_rgb(24, 20, 44)),
    (0.56, Color32::from_rgb(12, 32, 38)),
    (0.70, Color32::from_rgb(16, 34, 24)),
    (0.85, Color32::from_rgb(36, 18, 30)),
    (1.00, Color32::from_rgb(10, 11, 14)),
];

pub(super) const COLOR_STOPS: [(f32, Color32); 10] = [
    (0.00, Color32::from_rgb(255, 255, 255)),
    (0.11, Color32::from_rgb(255, 59, 48)),
    (0.22, Color32::from_rgb(255, 149, 0)),
    (0.34, Color32::from_rgb(255, 214, 10)),
    (0.46, Color32::from_rgb(52, 199, 89)),
    (0.56, Color32::from_rgb(94, 234, 212)), // default light teal
    (0.70, Color32::from_rgb(10, 132, 255)),
    (0.81, Color32::from_rgb(175, 82, 222)),
    (0.91, Color32::from_rgb(255, 45, 85)),
    (1.00, Color32::from_rgb(18, 20, 26)),
];

impl ThemeColors {
    pub fn from_positions(bg_pos: f32, accent_pos: f32) -> Self {
        let surface = sample_stops(&BG_STOPS, bg_pos);
        let surface_container = lighten(surface, 10);
        let surface_container_high = lighten(surface, 24);
        let outline = lighten(surface, 48);
        let accent = sample_stops(&COLOR_STOPS, accent_pos);
        let lum = luminance(accent);
        let accent_hover = if lum > 235.0 {
            darken(accent, 22)
        } else {
            lighten(accent, 24)
        };
        let on_accent = if lum > 140.0 {
            Color32::from_rgb(8, 20, 30)
        } else {
            Color32::WHITE
        };
        Self {
            surface,
            surface_container,
            surface_container_high,
            outline,
            accent,
            accent_hover,
            on_accent,
            on_surface: Color32::from_rgb(232, 239, 250),
        }
    }
}

pub fn with_alpha(c: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha)
}

pub fn luminance(c: Color32) -> f32 {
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
            Color32::from_rgb(18, 20, 26)
        );
        assert_eq!(
            sample_stops(&COLOR_STOPS, f32::NAN),
            Color32::from_rgb(255, 255, 255)
        );

        let mid = lerp_color(Color32::BLACK, Color32::WHITE, 0.5);
        assert!((mid.r() as i32 - 128).abs() <= 1);
        assert_eq!(lerp_color(Color32::RED, Color32::BLUE, f32::NAN), Color32::RED);

        let white_theme = ThemeColors::from_positions(0.28, 0.0);
        assert_eq!(white_theme.accent, Color32::WHITE);
        assert_ne!(white_theme.accent_hover, Color32::WHITE);
        assert_eq!(white_theme.on_accent, Color32::from_rgb(8, 20, 30));

        let dark_theme = ThemeColors::from_positions(0.28, 1.0);
        assert_eq!(dark_theme.on_accent, Color32::WHITE);
    }
}
