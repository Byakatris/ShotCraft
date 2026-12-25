pub mod fonts;
pub mod hotkey;
pub mod i18n;

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::annotations::Tool;
use crate::diagnostics;
use crate::export::ExportFormat;

pub use crate::translate::TranslateLang;
pub use fonts::TextFont;
pub use hotkey::{HotkeyCode, HotkeySlot, HotkeySpec};
pub use i18n::{Language, Strings};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolbarLayout {
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RulerUnit {
    Px,
    Mm,
    Cm,
    Inch,
}

impl RulerUnit {
    #[cfg(test)]
    pub fn code(self) -> &'static str {
        match self {
            Self::Px => "px",
            Self::Mm => "mm",
            Self::Cm => "cm",
            Self::Inch => "inch",
        }
    }

    pub fn from_code(s: &str) -> Self {
        match s.trim() {
            "mm" => Self::Mm,
            "cm" => Self::Cm,
            "inch" | "in" => Self::Inch,
            _ => Self::Px,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub schema_version: u32,
    #[serde(deserialize_with = "de_language")]
    pub language: Language,
    #[serde(deserialize_with = "de_translate_lang")]
    pub translate_lang: TranslateLang,
    pub save_dir: PathBuf,
    #[serde(deserialize_with = "de_export_format")]
    pub export_format: ExportFormat,
    pub jpeg_quality: u8,
    pub filename_template: String,
    pub hk_fullscreen: HotkeySpec,
    pub hk_area: HotkeySpec,
    pub hk_window: HotkeySpec,
    pub hk_live_draw: HotkeySpec,
    pub dark_mode: bool,
    pub accent_color_pos: f32,
    pub draw_color_pos: f32,
    pub draw_thickness: f32,
    pub snap_angle_deg: u16,
    #[serde(deserialize_with = "de_ruler_unit")]
    pub ruler_unit: RulerUnit,
    pub ruler_decimals: u8,
    #[serde(deserialize_with = "de_text_font")]
    pub text_font: TextFont,
    #[serde(deserialize_with = "de_toolbar_layout")]
    pub toolbar_layout: ToolbarLayout,
    #[serde(deserialize_with = "de_tool")]
    pub last_tool: Tool,
    pub update_etag: Option<String>,
    #[serde(default)]
    pub last_notified_version: Option<String>,
}

fn de_or_fallback<'de, D: serde::Deserializer<'de>, T: serde::Deserialize<'de>>(
    d: D,
    fallback: T,
) -> Result<T, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OrFallback<T> {
        Ok(T),
        Ignored(serde::de::IgnoredAny),
    }
    Ok(match OrFallback::<T>::deserialize(d) {
        Ok(OrFallback::Ok(v)) => v,
        Ok(OrFallback::Ignored(_)) | Err(_) => fallback,
    })
}
fn de_language<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Language, D::Error> {
    de_or_fallback(d, Language::En)
}
fn de_translate_lang<'de, D: serde::Deserializer<'de>>(d: D) -> Result<TranslateLang, D::Error> {
    de_or_fallback(d, TranslateLang::En)
}
fn de_export_format<'de, D: serde::Deserializer<'de>>(d: D) -> Result<ExportFormat, D::Error> {
    de_or_fallback(d, ExportFormat::Png)
}
fn de_text_font<'de, D: serde::Deserializer<'de>>(d: D) -> Result<TextFont, D::Error> {
    de_or_fallback(d, TextFont::Roboto)
}
fn de_toolbar_layout<'de, D: serde::Deserializer<'de>>(d: D) -> Result<ToolbarLayout, D::Error> {
    de_or_fallback(d, ToolbarLayout::Horizontal)
}
fn de_ruler_unit<'de, D: serde::Deserializer<'de>>(d: D) -> Result<RulerUnit, D::Error> {
    de_or_fallback(d, RulerUnit::Px)
}
fn de_tool<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Tool, D::Error> {
    de_or_fallback(d, Tool::Arrow)
}

const DEF_ACCENT_COLOR_POS: f32 = 0.56;
const DEF_DRAW_COLOR_POS: f32 = 0.56;
const DEF_DRAW_THICKNESS: f32 = 5.0;
const DEF_HK_FULLSCREEN: HotkeySpec = HotkeySpec::opt_shift(HotkeyCode::Digit1);
const DEF_HK_AREA: HotkeySpec = HotkeySpec::opt_shift(HotkeyCode::Digit2);
const DEF_HK_WINDOW: HotkeySpec = HotkeySpec::opt_shift(HotkeyCode::Digit3);
const DEF_HK_LIVE_DRAW: HotkeySpec = HotkeySpec::opt_shift(HotkeyCode::Digit4);

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            schema_version: 1,
            language: Language::En,
            translate_lang: TranslateLang::En,
            save_dir: default_desktop_dir(),
            export_format: ExportFormat::Png,
            jpeg_quality: 90,
            filename_template: "ShotCraft_{timestamp}".to_string(),
            hk_fullscreen: DEF_HK_FULLSCREEN,
            hk_area: DEF_HK_AREA,
            hk_window: DEF_HK_WINDOW,
            hk_live_draw: DEF_HK_LIVE_DRAW,
            dark_mode: true,
            accent_color_pos: DEF_ACCENT_COLOR_POS,
            draw_color_pos: DEF_DRAW_COLOR_POS,
            draw_thickness: DEF_DRAW_THICKNESS,
            snap_angle_deg: 90,
            ruler_unit: RulerUnit::Px,
            ruler_decimals: 1,
            text_font: TextFont::Roboto,
            toolbar_layout: ToolbarLayout::Horizontal,
            last_tool: Tool::Arrow,
            update_etag: None,
            last_notified_version: None,
        }
    }
}

pub fn default_desktop_dir() -> PathBuf {
    dirs::desktop_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn app_config_root() -> PathBuf {
    dirs::config_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn json_config_path() -> PathBuf {
    app_config_root().join("ShotCraft").join("settings.json")
}

fn legacy_config_path() -> PathBuf {
    app_config_root().join("ShotCraft").join("settings.conf")
}

fn parse_clamped_f32(raw: &str, min: f32, max: f32) -> Option<f32> {
    raw.trim()
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite())
        .map(|v| v.clamp(min, max))
}

#[cfg(test)]
fn sanitize_path_for_line(path: &std::path::Path) -> String {
    path.to_string_lossy()
        .chars()
        .filter(|&c| c != '\n' && c != '\r')
        .collect()
}

impl AppSettings {
    pub fn hotkey_mut(&mut self, slot: HotkeySlot) -> &mut HotkeySpec {
        match slot {
            HotkeySlot::Fullscreen => &mut self.hk_fullscreen,
            HotkeySlot::Area => &mut self.hk_area,
            HotkeySlot::Window => &mut self.hk_window,
            HotkeySlot::LiveDraw => &mut self.hk_live_draw,
        }
    }

    pub fn hotkey_conflict(&self, slot: HotkeySlot, spec: HotkeySpec) -> Option<HotkeySlot> {
        let pairs = [
            (HotkeySlot::Fullscreen, self.hk_fullscreen),
            (HotkeySlot::Area, self.hk_area),
            (HotkeySlot::Window, self.hk_window),
            (HotkeySlot::LiveDraw, self.hk_live_draw),
        ];
        pairs
            .into_iter()
            .find(|(s, existing)| *s != slot && *existing == spec)
            .map(|(s, _)| s)
    }

    fn sanitize(&mut self) {
        self.schema_version = self.schema_version.max(1);
        if self.save_dir.as_os_str().is_empty() {
            self.save_dir = default_desktop_dir();
        }
        self.jpeg_quality = self.jpeg_quality.clamp(60, 100);
        if self.filename_template.trim().is_empty() {
            self.filename_template = "ShotCraft_{timestamp}".to_string();
        }
        let clamp_unit = |v: f32, fallback: f32| {
            if v.is_finite() { v.clamp(0.0, 1.0) } else { fallback }
        };
        self.accent_color_pos = clamp_unit(self.accent_color_pos, DEF_ACCENT_COLOR_POS);
        self.draw_color_pos = clamp_unit(self.draw_color_pos, DEF_DRAW_COLOR_POS);
        self.draw_thickness = if self.draw_thickness.is_finite() {
            self.draw_thickness.clamp(1.5, 20.0)
        } else {
            DEF_DRAW_THICKNESS
        };
        self.snap_angle_deg = self.snap_angle_deg.clamp(1, 90);
        self.ruler_decimals = self.ruler_decimals.min(4);
        if !self.hk_fullscreen.is_valid_hotkey() {
            self.hk_fullscreen = DEF_HK_FULLSCREEN;
        }
        if !self.hk_area.is_valid_hotkey() {
            self.hk_area = DEF_HK_AREA;
        }
        if !self.hk_window.is_valid_hotkey() {
            self.hk_window = DEF_HK_WINDOW;
        }
        if !self.hk_live_draw.is_valid_hotkey() {
            self.hk_live_draw = DEF_HK_LIVE_DRAW;
        }
        self.deduplicate_hotkeys();
    }

    pub fn load() -> Self {
        let json_path = json_config_path();
        if let Ok(json_text) = fs::read_to_string(&json_path) {
            if let Ok(mut parsed) = serde_json::from_str::<Self>(&json_text) {
                parsed.sanitize();
                return parsed;
            }
            diagnostics::log_error("settings.load", "Failed to parse settings.json; checking fallback");
        }

        let legacy_content = fs::read_to_string(legacy_config_path())
            .or_else(|_| fs::read_to_string(app_config_root().join("LightCraft").join("settings.conf")));
        match legacy_content {
            Ok(text) => {
                let mut migrated = Self::parse_from_str(&text);
                migrated.sanitize();
                migrated.save();
                migrated
            }
            Err(_) => Self::default(),
        }
    }

    pub fn parse_from_str(content: &str) -> Self {
        let mut s = Self::default();
        for line in content.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            match k.trim() {
                "language" => {
                    s.language = Language::from_code(v);
                }
                "translate_lang" => {
                    s.translate_lang = TranslateLang::from_code(v);
                }
                "save_dir" => {
                    let clean = v.trim_matches(|c| c == '\r' || c == '\n');
                    if !clean.trim().is_empty() {
                        s.save_dir = PathBuf::from(clean);
                    }
                }
                "hk_fullscreen" => {
                    if let Some(hk) = HotkeySpec::deserialize(v).filter(|h| h.is_valid_hotkey()) {
                        s.hk_fullscreen = hk;
                    }
                }
                "hk_area" => {
                    if let Some(hk) = HotkeySpec::deserialize(v).filter(|h| h.is_valid_hotkey()) {
                        s.hk_area = hk;
                    }
                }
                "hk_window" => {
                    if let Some(hk) = HotkeySpec::deserialize(v).filter(|h| h.is_valid_hotkey()) {
                        s.hk_window = hk;
                    }
                }
                "hk_live_draw" => {
                    if let Some(hk) = HotkeySpec::deserialize(v).filter(|h| h.is_valid_hotkey()) {
                        s.hk_live_draw = hk;
                    }
                }
                "dark_mode" => {
                    match v.trim().to_ascii_lowercase().as_str() {
                        "true" | "1" => s.dark_mode = true,
                        "false" | "0" => s.dark_mode = false,
                        _ => {}
                    }
                }
                "accent_color_pos" => {
                    if let Some(p) = parse_clamped_f32(v, 0.0, 1.0) {
                        s.accent_color_pos = p;
                    }
                }
                "draw_color_pos" => {
                    if let Some(p) = parse_clamped_f32(v, 0.0, 1.0) {
                        s.draw_color_pos = p;
                    }
                }
                "draw_thickness" => {
                    if let Some(t) = parse_clamped_f32(v, 1.5, 20.0) {
                        s.draw_thickness = t;
                    }
                }
                "snap_angle_deg" => {
                    if let Ok(deg) = v.trim().parse::<u16>() {
                        s.snap_angle_deg = deg.clamp(1, 90);
                    }
                }
                "ruler_unit" => {
                    s.ruler_unit = RulerUnit::from_code(v);
                }
                "ruler_decimals" => {
                    if let Ok(dec) = v.trim().parse::<u8>() {
                        s.ruler_decimals = dec.min(4);
                    }
                }
                "text_font" => {
                    s.text_font = TextFont::from_code(v);
                }
                "toolbar_layout" => {
                    s.toolbar_layout = if v.trim() == "vertical" {
                        ToolbarLayout::Vertical
                    } else {
                        ToolbarLayout::Horizontal
                    };
                }
                "last_tool" => {
                    s.last_tool = Tool::from_code(v);
                }
                _ => {}
            }
        }
        s.deduplicate_hotkeys();
        s
    }

    fn deduplicate_hotkeys(&mut self) {
        let fallback_pool = [
            DEF_HK_FULLSCREEN,
            DEF_HK_AREA,
            DEF_HK_WINDOW,
            DEF_HK_LIVE_DRAW,
            HotkeySpec::opt_shift(HotkeyCode::Digit5),
            HotkeySpec::opt_shift(HotkeyCode::Digit6),
            HotkeySpec::opt_shift(HotkeyCode::Digit7),
            HotkeySpec::opt_shift(HotkeyCode::Digit8),
        ];
        if self.hotkey_conflict(HotkeySlot::Area, self.hk_area).is_some()
            && let Some(&cand) = fallback_pool
                .iter()
                .find(|&&c| self.hotkey_conflict(HotkeySlot::Area, c).is_none())
        {
            self.hk_area = cand;
        }
        if self.hotkey_conflict(HotkeySlot::Window, self.hk_window).is_some()
            && let Some(&cand) = fallback_pool
                .iter()
                .find(|&&c| self.hotkey_conflict(HotkeySlot::Window, c).is_none())
        {
            self.hk_window = cand;
        }
        if self
            .hotkey_conflict(HotkeySlot::LiveDraw, self.hk_live_draw)
            .is_some()
            && let Some(&cand) = fallback_pool
                .iter()
                .find(|&&c| self.hotkey_conflict(HotkeySlot::LiveDraw, c).is_none())
        {
            self.hk_live_draw = cand;
        }
    }

    #[cfg(test)]
    pub fn serialize_to_string(&self) -> String {
        let layout_str = match self.toolbar_layout {
            ToolbarLayout::Horizontal => "horizontal",
            ToolbarLayout::Vertical => "vertical",
        };
        format!(
            "language={}\ntranslate_lang={}\nsave_dir={}\nhk_fullscreen={}\nhk_area={}\nhk_window={}\nhk_live_draw={}\ndark_mode={}\naccent_color_pos={:.3}\ndraw_color_pos={:.3}\ndraw_thickness={:.2}\nsnap_angle_deg={}\nruler_unit={}\nruler_decimals={}\ntext_font={}\ntoolbar_layout={}\nlast_tool={}\n",
            self.language.code(),
            self.translate_lang.code(),
            sanitize_path_for_line(&self.save_dir),
            self.hk_fullscreen.serialize(),
            self.hk_area.serialize(),
            self.hk_window.serialize(),
            self.hk_live_draw.serialize(),
            self.dark_mode,
            self.accent_color_pos,
            self.draw_color_pos,
            self.draw_thickness,
            self.snap_angle_deg,
            self.ruler_unit.code(),
            self.ruler_decimals,
            self.text_font.code(),
            layout_str,
            self.last_tool.code(),
        )
    }

    pub fn save(&self) {
        let path = json_config_path();
        if let Some(parent) = path.parent()
            && let Err(e) = fs::create_dir_all(parent)
        {
            diagnostics::log_error("settings.save", &format!("mkdir failed: {e}"));
            return;
        }
        let data = match serde_json::to_string_pretty(self) {
            Ok(s) => s,
            Err(e) => {
                diagnostics::log_error("settings.save", &format!("json encode failed: {e}"));
                return;
            }
        };
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        if let Err(e) = fs::write(&tmp, &data) {
            diagnostics::log_error("settings.save", &format!("write tmp failed: {e}"));
            return;
        }
        if let Err(rename_err) = fs::rename(&tmp, &path) {
            let _ = fs::remove_file(&tmp);
            if let Err(write_err) = fs::write(&path, &data) {
                diagnostics::log_error(
                    "settings.save",
                    &format!("rename ({rename_err}) & fallback write ({write_err}) failed"),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_roundtrip_and_fallback() {
        assert_eq!(Language::ALL.len(), 10);
        for lang in Language::ALL {
            assert_eq!(Language::from_code(lang.code()), lang);
            let s = Strings::for_lang(lang);
            assert!(!s.settings_title.is_empty());
            assert!(!s.err_save_failed.is_empty());
            assert!(!s.update_installed.is_empty());
            assert!(!s.hotkey_unsupported_key.is_empty());
            for tpl in [
                s.tool_pen,
                s.tool_marker,
                s.tool_line,
                s.tool_arrow,
                s.tool_ellipse,
                s.tool_rect,
                s.tool_blur,
                s.tool_ruler,
                s.act_undo,
                s.act_redo,
                s.act_copy,
                s.act_save,
                s.hotkey_need_modifier,
            ] {
                assert!(
                    tpl.contains("{MOD}"),
                    "missing {{MOD}} placeholder in {:?}: {tpl}",
                    lang
                );
                assert!(!Strings::with_mod(tpl).contains("{MOD}"));
            }
        }
        assert_eq!(Language::from_code("zh"), Language::En);
        assert_eq!(Language::from_code("unknown"), Language::En);
    }

    #[test]
    fn hotkey_codes_and_spec_roundtrip() {
        assert_eq!(HotkeyCode::ALL.len(), 66);
        for &code in HotkeyCode::ALL {
            assert_eq!(HotkeyCode::from_label(code.label()), Some(code));
            let _ = code.to_ghk();
            let _ = code.to_muda();
        }
        assert_eq!(HotkeyCode::from_winit(winit::keyboard::KeyCode::KeyQ), Some(HotkeyCode::KeyQ));
        assert_eq!(HotkeyCode::from_winit(winit::keyboard::KeyCode::F1), Some(HotkeyCode::F1));
        assert_eq!(HotkeyCode::from_winit(winit::keyboard::KeyCode::Space), Some(HotkeyCode::Space));
        assert_eq!(HotkeyCode::from_winit(winit::keyboard::KeyCode::CapsLock), None);

        let spec = HotkeySpec {
            ctrl: true,
            alt: true,
            shift: true,
            super_key: true,
            key: HotkeyCode::KeyS,
        };
        let s = spec.serialize();
        assert_eq!(HotkeySpec::deserialize(&s), Some(spec));
        assert!(spec.has_modifier());
        assert!(spec.display().contains("Ctrl"));
        assert!(spec.display().ends_with(" + S"));
        let _ = spec.to_hotkey();
        let _ = spec.to_accelerator();

        let bare = HotkeySpec {
            ctrl: false,
            alt: false,
            shift: false,
            super_key: false,
            key: HotkeyCode::Digit1,
        };
        assert!(!bare.has_modifier());
        assert_eq!(bare.display(), "1");

        assert!(HotkeySpec::deserialize("1,0,1,0").is_none());
        assert!(HotkeySpec::deserialize("2,0,1,0,A").is_none());
        assert!(HotkeySpec::deserialize("1,0,1,0,UNKNOWN").is_none());
    }

    #[test]
    fn text_fonts_unique_and_complete() {
        assert_eq!(TextFont::ALL.len(), TextFont::COUNT);
        for (i, tf) in TextFont::ALL.iter().enumerate() {
            assert_eq!(TextFont::from_code(tf.code()), *tf);
            for other in &TextFont::ALL[i + 1..] {
                assert_ne!(tf.code(), other.code());
                assert_ne!(tf.egui_family(), other.egui_family());
            }
        }
        assert_eq!(TextFont::from_code("missing_font"), TextFont::Roboto);
    }

    #[test]
    fn settings_serialize_parse_roundtrip_and_edge_cases() {
        let s = AppSettings {
            language: Language::Uk,
            translate_lang: TranslateLang::De,
            save_dir: PathBuf::from("/tmp/shotcraft shots/sub=1"),
            dark_mode: false,
            accent_color_pos: 0.125,
            draw_color_pos: 0.5,
            draw_thickness: 12.5,
            snap_angle_deg: 45,
            text_font: TextFont::CourierNew,
            toolbar_layout: ToolbarLayout::Vertical,
            last_tool: Tool::Blur,
            ..Default::default()
        };

        let serialized = s.serialize_to_string();
        let parsed = AppSettings::parse_from_str(&serialized);
        assert_eq!(parsed.language, s.language);
        assert_eq!(parsed.translate_lang, TranslateLang::De);
        assert!(!parsed.dark_mode);
        assert_eq!(parsed.save_dir, s.save_dir);
        assert_eq!(parsed.snap_angle_deg, 45);
        assert_eq!(parsed.text_font, TextFont::CourierNew);
        assert_eq!(parsed.toolbar_layout, ToolbarLayout::Vertical);
        assert_eq!(parsed.last_tool, Tool::Blur);
        assert!((parsed.draw_thickness - 12.5).abs() < 0.01);

        // NaN, infinity, bare modifier-less hotkeys, duplicate hotkeys, CRLF, legacy key ignored
        let edge = AppSettings::parse_from_str(
            "unknown_key=123\r\nbg_color_pos=NaN\r\naccent_color_pos=inf\r\ndraw_thickness=999.0\r\nsnap_angle_deg=0\r\nsave_dir=   \r\nhk_fullscreen=0,0,0,0,A\r\nhk_area=0,1,1,0,1\r\nbad_line\r\n",
        );
        assert_eq!(edge.accent_color_pos, AppSettings::default().accent_color_pos);
        assert_eq!(edge.draw_thickness, 20.0);
        assert_eq!(edge.snap_angle_deg, 1);
        assert_eq!(edge.save_dir, AppSettings::default().save_dir);
        assert!(edge.hk_fullscreen.has_modifier());
        assert_ne!(edge.hk_fullscreen, edge.hk_area);
    }

    #[test]
    fn hotkey_conflict_detection() {
        let s = AppSettings::default();
        assert_eq!(
            s.hotkey_conflict(HotkeySlot::Area, s.hk_fullscreen),
            Some(HotkeySlot::Fullscreen)
        );
        assert_eq!(
            s.hotkey_conflict(HotkeySlot::Fullscreen, s.hk_fullscreen),
            None
        );
        let unique = HotkeySpec::opt_shift(HotkeyCode::KeyZ);
        assert_eq!(s.hotkey_conflict(HotkeySlot::Area, unique), None);
    }

    #[test]
    fn hotkeys_support_printscreen_and_function_keys() {
        let prt = HotkeySpec {
            ctrl: false,
            alt: false,
            shift: false,
            super_key: false,
            key: HotkeyCode::PrintScreen,
        };
        assert!(prt.key.allows_bare());
        assert!(prt.is_valid_hotkey());
        assert_eq!(HotkeySpec::deserialize(&prt.serialize()), Some(prt));

        let f9 = HotkeySpec {
            ctrl: false,
            alt: false,
            shift: false,
            super_key: false,
            key: HotkeyCode::F9,
        };
        assert!(f9.is_valid_hotkey());
        assert_eq!(HotkeyCode::from_label("PrtSc"), Some(HotkeyCode::PrintScreen));
        assert_eq!(
            HotkeyCode::from_winit(winit::keyboard::KeyCode::PrintScreen),
            Some(HotkeyCode::PrintScreen)
        );
    }

    #[test]
    fn settings_json_roundtrip_and_missing_field_defaults() {
        let partial_json = r#"{"language":"uk","export_format":"webp"}"#;
        let mut parsed: AppSettings = serde_json::from_str(partial_json).unwrap();
        parsed.sanitize();
        assert_eq!(parsed.language, Language::Uk);
        assert_eq!(parsed.translate_lang, TranslateLang::En);
        assert_eq!(parsed.export_format, ExportFormat::Webp);
        assert_eq!(parsed.jpeg_quality, 90);
        assert_eq!(parsed.ruler_unit, RulerUnit::Px);
        assert_eq!(parsed.ruler_decimals, 1);
        assert_eq!(parsed.schema_version, 1);
        assert!(parsed.dark_mode);

        parsed.dark_mode = false;
        parsed.translate_lang = TranslateLang::Uk;
        let full_json = serde_json::to_string_pretty(&parsed).unwrap();
        let roundtrip: AppSettings = serde_json::from_str(&full_json).unwrap();
        assert_eq!(roundtrip, parsed);
        assert!(!roundtrip.dark_mode);
        assert_eq!(roundtrip.translate_lang, TranslateLang::Uk);

        let mut clamped: AppSettings = serde_json::from_str(r#"{"ruler_decimals":99}"#).unwrap();
        clamped.sanitize();
        assert_eq!(clamped.ruler_decimals, 4);
    }
}
