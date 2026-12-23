use winaudio::Win32::Foundation::COLORREF;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

/// Follows the Windows app theme, the same one the taskbar widget uses.
pub fn current() -> Theme {
    Theme::from_mode(if crate::settings::light_theme() {
        ThemeMode::Light
    } else {
        ThemeMode::Dark
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgb(hex: u32) -> Self {
        Self {
            r: ((hex >> 16) & 0xFF) as u8,
            g: ((hex >> 8) & 0xFF) as u8,
            b: (hex & 0xFF) as u8,
            a: 255,
        }
    }

    pub const fn rgba(hex: u32) -> Self {
        Self {
            r: ((hex >> 24) & 0xFF) as u8,
            g: ((hex >> 16) & 0xFF) as u8,
            b: ((hex >> 8) & 0xFF) as u8,
            a: (hex & 0xFF) as u8,
        }
    }

    pub const fn colorref(self) -> COLORREF {
        COLORREF((self.r as u32) | ((self.g as u32) << 8) | ((self.b as u32) << 16))
    }

    pub fn alpha_f32(self) -> f32 {
        f32::from(self.a) / 255.0
    }
}

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
pub struct Theme {
    pub mode: ThemeMode,
    pub bg: Color,
    pub bg_elev: Color,
    pub bg_hover: Color,
    pub bg_recess: Color,
    pub bg_pill: Color,
    pub border: Color,
    pub border_strong: Color,
    pub check_border: Color,
    pub divider: Color,
    pub text: Color,
    pub text_sec: Color,
    pub text_muted: Color,
    pub inv_bg: Color,
    pub inv_text: Color,
    pub mute_hover_bg: Color,
    pub listen_popover_bg: Color,
    pub listen_default_bg: Color,
    pub listen_default_hover: Color,
    pub listen_default_border: Color,
    pub shadow_alpha: f32,
}

impl Theme {
    pub const fn from_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self {
                mode: ThemeMode::Dark,
                bg: Color::rgb(0x121212),
                bg_elev: Color::rgb(0x191919),
                bg_hover: Color::rgb(0x212121),
                bg_recess: Color::rgb(0x0C0C0C),
                bg_pill: Color::rgb(0x262626),
                border: Color::rgb(0x262626),
                border_strong: Color::rgb(0x383838),
                check_border: Color::rgb(0x555555),
                divider: Color::rgb(0x202020),
                text: Color::rgb(0xF5F5F5),
                text_sec: Color::rgb(0xA3A3A3),
                text_muted: Color::rgb(0x737373),
                inv_bg: Color::rgb(0xF5F5F5),
                inv_text: Color::rgb(0x0A0A0A),
                mute_hover_bg: Color::rgba(0x80808033),
                listen_popover_bg: Color::rgb(0x121212),
                listen_default_bg: Color::rgb(0x272727),
                listen_default_hover: Color::rgb(0x323232),
                listen_default_border: Color::rgb(0x383838),
                shadow_alpha: 0.45,
            },
            ThemeMode::Light => Self {
                mode: ThemeMode::Light,
                bg: Color::rgb(0xFFFFFF),
                bg_elev: Color::rgb(0xF7F7F7),
                bg_hover: Color::rgb(0xEFEFEF),
                bg_recess: Color::rgb(0xF0F0F0),
                bg_pill: Color::rgb(0xFFFFFF),
                border: Color::rgb(0xDEDEDE),
                border_strong: Color::rgb(0xC6C6C6),
                check_border: Color::rgb(0x9A9A9A),
                divider: Color::rgb(0xEAEAEA),
                text: Color::rgb(0x111111),
                text_sec: Color::rgb(0x525252),
                text_muted: Color::rgb(0x737373),
                inv_bg: Color::rgb(0x141414),
                inv_text: Color::rgb(0xFFFFFF),
                mute_hover_bg: Color::rgba(0x80808033),
                listen_popover_bg: Color::rgb(0xF5F5F5),
                listen_default_bg: Color::rgb(0xFFFFFF),
                listen_default_hover: Color::rgb(0xEFEFEF),
                listen_default_border: Color::rgb(0xDCDCDC),
                shadow_alpha: 0.16,
            },
        }
    }
}
