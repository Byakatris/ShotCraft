use global_hotkey::hotkey::{Code, HotKey, Modifiers};
#[cfg_attr(target_os = "windows", allow(unused_imports))]
use muda::accelerator::{Accelerator, Code as MudaCode, Modifiers as MudaModifiers};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeySlot {
    Fullscreen,
    Area,
    Window,
    LiveDraw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeySpec {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub super_key: bool,
    pub key: HotkeyCode,
}

macro_rules! define_hotkey_codes {
    ($(($variant:ident, $label:literal)),* $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        pub enum HotkeyCode {
            $($variant,)*
        }

        impl HotkeyCode {
            #[cfg(test)]
            pub const ALL: &'static [Self] = &[$(Self::$variant,)*];

            pub fn to_ghk(self) -> Code {
                match self {
                    $(Self::$variant => Code::$variant,)*
                }
            }

            #[cfg_attr(target_os = "windows", allow(dead_code))]
            pub fn to_muda(self) -> MudaCode {
                match self {
                    $(Self::$variant => MudaCode::$variant,)*
                }
            }

            pub fn from_winit(k: winit::keyboard::KeyCode) -> Option<Self> {
                use winit::keyboard::KeyCode as W;
                match k {
                    $(W::$variant => Some(Self::$variant),)*
                    _ => None,
                }
            }

            pub fn label(self) -> &'static str {
                match self {
                    $(Self::$variant => $label,)*
                }
            }

            pub fn from_label(s: &str) -> Option<Self> {
                match s.trim() {
                    $($label => Some(Self::$variant),)*
                    "PrtSc" | "PrtScr" => Some(Self::PrintScreen),
                    _ => None,
                }
            }

            pub fn allows_bare(self) -> bool {
                matches!(
                    self,
                    Self::PrintScreen
                        | Self::F1
                        | Self::F2
                        | Self::F3
                        | Self::F4
                        | Self::F5
                        | Self::F6
                        | Self::F7
                        | Self::F8
                        | Self::F9
                        | Self::F10
                        | Self::F11
                        | Self::F12
                )
            }

            #[cfg(test)]
            pub fn from_egui_key(k: egui::Key) -> Option<Self> {
                use egui::Key as K;
                Some(match k {
                    K::Num1 => Self::Digit1,
                    K::Num2 => Self::Digit2,
                    K::Num3 => Self::Digit3,
                    K::Num4 => Self::Digit4,
                    K::Num5 => Self::Digit5,
                    K::Num6 => Self::Digit6,
                    K::Num7 => Self::Digit7,
                    K::Num8 => Self::Digit8,
                    K::Num9 => Self::Digit9,
                    K::Num0 => Self::Digit0,
                    K::A => Self::KeyA,
                    K::B => Self::KeyB,
                    K::C => Self::KeyC,
                    K::D => Self::KeyD,
                    K::E => Self::KeyE,
                    K::F => Self::KeyF,
                    K::G => Self::KeyG,
                    K::H => Self::KeyH,
                    K::I => Self::KeyI,
                    K::J => Self::KeyJ,
                    K::K => Self::KeyK,
                    K::L => Self::KeyL,
                    K::M => Self::KeyM,
                    K::N => Self::KeyN,
                    K::O => Self::KeyO,
                    K::P => Self::KeyP,
                    K::Q => Self::KeyQ,
                    K::R => Self::KeyR,
                    K::S => Self::KeyS,
                    K::T => Self::KeyT,
                    K::U => Self::KeyU,
                    K::V => Self::KeyV,
                    K::W => Self::KeyW,
                    K::X => Self::KeyX,
                    K::Y => Self::KeyY,
                    K::Z => Self::KeyZ,
                    K::F1 => Self::F1,
                    K::F2 => Self::F2,
                    K::F3 => Self::F3,
                    K::F4 => Self::F4,
                    K::F5 => Self::F5,
                    K::F6 => Self::F6,
                    K::F7 => Self::F7,
                    K::F8 => Self::F8,
                    K::F9 => Self::F9,
                    K::F10 => Self::F10,
                    K::F11 => Self::F11,
                    K::F12 => Self::F12,
                    K::Insert => Self::Insert,
                    K::Home => Self::Home,
                    K::End => Self::End,
                    K::PageUp => Self::PageUp,
                    K::PageDown => Self::PageDown,
                    K::Space => Self::Space,
                    K::Tab => Self::Tab,
                    _ => return None,
                })
            }
        }
    };
}

define_hotkey_codes!(
    (Digit1, "1"),
    (Digit2, "2"),
    (Digit3, "3"),
    (Digit4, "4"),
    (Digit5, "5"),
    (Digit6, "6"),
    (Digit7, "7"),
    (Digit8, "8"),
    (Digit9, "9"),
    (Digit0, "0"),
    (KeyA, "A"),
    (KeyB, "B"),
    (KeyC, "C"),
    (KeyD, "D"),
    (KeyE, "E"),
    (KeyF, "F"),
    (KeyG, "G"),
    (KeyH, "H"),
    (KeyI, "I"),
    (KeyJ, "J"),
    (KeyK, "K"),
    (KeyL, "L"),
    (KeyM, "M"),
    (KeyN, "N"),
    (KeyO, "O"),
    (KeyP, "P"),
    (KeyQ, "Q"),
    (KeyR, "R"),
    (KeyS, "S"),
    (KeyT, "T"),
    (KeyU, "U"),
    (KeyV, "V"),
    (KeyW, "W"),
    (KeyX, "X"),
    (KeyY, "Y"),
    (KeyZ, "Z"),
    (PrintScreen, "PrintScreen"),
    (F1, "F1"),
    (F2, "F2"),
    (F3, "F3"),
    (F4, "F4"),
    (F5, "F5"),
    (F6, "F6"),
    (F7, "F7"),
    (F8, "F8"),
    (F9, "F9"),
    (F10, "F10"),
    (F11, "F11"),
    (F12, "F12"),
    (Insert, "Insert"),
    (Home, "Home"),
    (End, "End"),
    (PageUp, "PageUp"),
    (PageDown, "PageDown"),
    (Space, "Space"),
    (Tab, "Tab"),
    (Numpad0, "Num0"),
    (Numpad1, "Num1"),
    (Numpad2, "Num2"),
    (Numpad3, "Num3"),
    (Numpad4, "Num4"),
    (Numpad5, "Num5"),
    (Numpad6, "Num6"),
    (Numpad7, "Num7"),
    (Numpad8, "Num8"),
    (Numpad9, "Num9"),
);

impl HotkeySpec {
    pub fn opt_shift(key: HotkeyCode) -> Self {
        Self {
            ctrl: false,
            alt: true,
            shift: true,
            super_key: false,
            key,
        }
    }

    pub fn has_modifier(self) -> bool {
        self.ctrl || self.alt || self.shift || self.super_key
    }

    pub fn is_valid_hotkey(self) -> bool {
        self.has_modifier() || self.key.allows_bare()
    }

    fn map_mods<M: Default + std::ops::BitOrAssign>(
        self,
        ctrl: M,
        alt: M,
        shift: M,
        super_key: M,
    ) -> (M, bool) {
        let mut mods = M::default();
        let mut any = false;
        for (enabled, bit) in [
            (self.ctrl, ctrl),
            (self.alt, alt),
            (self.shift, shift),
            (self.super_key, super_key),
        ] {
            if enabled {
                mods |= bit;
                any = true;
            }
        }
        (mods, any)
    }

    pub fn to_hotkey(self) -> HotKey {
        let (mods, any) = self.map_mods(
            Modifiers::CONTROL,
            Modifiers::ALT,
            Modifiers::SHIFT,
            Modifiers::SUPER,
        );
        HotKey::new(any.then_some(mods), self.key.to_ghk())
    }

    #[cfg_attr(target_os = "windows", allow(dead_code))]
    pub fn to_accelerator(self) -> Accelerator {
        let (mods, any) = self.map_mods(
            MudaModifiers::CONTROL,
            MudaModifiers::ALT,
            MudaModifiers::SHIFT,
            MudaModifiers::SUPER,
        );
        Accelerator::new(any.then_some(mods), self.key.to_muda())
    }

    /// Clean ASCII-safe display so Roboto renders zero missing-glyph boxes.
    pub fn display(self) -> String {
        let mut parts: Vec<&str> = Vec::with_capacity(5);
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.alt {
            #[cfg(target_os = "macos")]
            parts.push("Opt");
            #[cfg(not(target_os = "macos"))]
            parts.push("Alt");
        }
        if self.shift {
            parts.push("Shift");
        }
        if self.super_key {
            #[cfg(target_os = "macos")]
            parts.push("Cmd");
            #[cfg(target_os = "windows")]
            parts.push("Win");
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            parts.push("Super");
        }
        parts.push(self.key.label());
        parts.join(" + ")
    }

    pub fn serialize(self) -> String {
        format!(
            "{},{},{},{},{}",
            self.ctrl as u8,
            self.alt as u8,
            self.shift as u8,
            self.super_key as u8,
            self.key.label()
        )
    }

    pub fn deserialize(s: &str) -> Option<Self> {
        let parts: Vec<&str> = s.trim().split(',').collect();
        if parts.len() != 5 {
            return None;
        }
        let parse_flag = |f: &str| match f {
            "0" => Some(false),
            "1" => Some(true),
            _ => None,
        };
        Some(Self {
            ctrl: parse_flag(parts[0])?,
            alt: parse_flag(parts[1])?,
            shift: parse_flag(parts[2])?,
            super_key: parse_flag(parts[3])?,
            key: HotkeyCode::from_label(parts[4])?,
        })
    }
}
