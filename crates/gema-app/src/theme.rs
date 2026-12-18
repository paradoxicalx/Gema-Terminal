//! Lintas-aligned Light & Dark visual tokens and terminal palette mapping.

use gema_core::domain::ThemePreference;
use gema_term::CellColor;
use iced::{Color, Shadow, Vector};

const fn rgb_u8(r: u8, g: u8, b: u8) -> Color {
    Color::from_rgb(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0)
}

/// Active UI theme mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

impl ThemeMode {
    /// Resolves [`ThemePreference::Auto`] deterministically (`Dark`) for unit tests
    /// and headless baselines, or calls OS detection via [`Self::detect_system`].
    pub fn from_preference(pref: ThemePreference) -> Self {
        match pref {
            ThemePreference::Light => Self::Light,
            ThemePreference::Dark => Self::Dark,
            ThemePreference::Auto => Self::detect_system(),
        }
    }

    /// Best-effort OS color-scheme detection (`Light` vs `Dark`), defaulting to `Dark`.
    pub fn detect_system() -> Self {
        #[cfg(test)]
        {
            Self::Dark
        }
        #[cfg(all(target_os = "linux", not(test)))]
        {
            let color_scheme = read_gsettings("color-scheme");
            let gtk_theme = std::env::var("GTK_THEME")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .or_else(|| read_gsettings("gtk-theme"));
            Self::detect_system_from(color_scheme.as_deref(), gtk_theme.as_deref())
        }
        #[cfg(all(not(target_os = "linux"), not(test)))]
        {
            let gtk_theme = std::env::var("GTK_THEME").ok();
            Self::detect_system_from(None, gtk_theme.as_deref())
        }
    }

    /// Pure helper for resolving OS theme strings without touching process env or external binaries.
    pub fn detect_system_from(color_scheme: Option<&str>, gtk_theme: Option<&str>) -> Self {
        if let Some(cs) = color_scheme {
            let lower = cs.trim().to_ascii_lowercase();
            if lower.contains("dark") {
                return Self::Dark;
            }
            if lower.contains("light") {
                return Self::Light;
            }
        }
        if let Some(gtk) = gtk_theme {
            let lower = gtk.trim().to_ascii_lowercase();
            if lower.contains(":dark") || lower.contains("-dark") || lower.contains("dark") {
                return Self::Dark;
            }
            if lower.contains("light") {
                return Self::Light;
            }
        }
        Self::Dark
    }
}

#[cfg(all(target_os = "linux", not(test)))]
fn read_gsettings(key: &str) -> Option<String> {
    let output = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", key])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let val = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if val.is_empty() {
        None
    } else {
        Some(val)
    }
}

/// UI color tokens mirroring `Lintas-Terminal/src/renderer/src/theme/tokens.css`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub mode: ThemeMode,
    pub bg: Color,
    pub bg_elev: Color,
    pub bg_sidebar: Color,
    pub bg_input: Color,
    pub titlebar_bg: Color,
    pub titlebar_fg: Color,
    pub titlebar_tab: Color,
    pub titlebar_tab_active: Color,
    pub fg: Color,
    pub fg_muted: Color,
    pub placeholder: Color,
    pub border: Color,
    pub hover: Color,
    pub selected: Color,
    pub accent: Color,
    pub primary_btn: Color,
    pub primary_blue: Color,
    pub badge_navy: Color,
    pub ok: Color,
    pub warn: Color,
    pub danger: Color,
    pub danger_bg: Color,
    pub danger_hover: Color,
    pub drawer_bg: Color,
    pub drawer_header: Color,
    pub drawer_card_bg: Color,
    pub drawer_card_border: Color,
    pub drawer_border: Color,
    pub input_bg: Color,
    pub input_resting_bg: Color,
    pub input_focus_bg: Color,
    pub input_border: Color,
    pub input_border_hover: Color,
    pub input_border_focus: Color,
    pub toggle_off_bg: Color,
    pub dialog_bg: Color,
    pub dialog_header_bg: Color,
    pub primary_btn_hover: Color,
    pub primary_btn_disabled_bg: Color,
    pub primary_btn_disabled_fg: Color,
    pub dropdown_menu_bg: Color,
    pub dropdown_selected_bg: Color,
    pub dropdown_selected_text: Color,
    pub selection_bg: Color,
    pub cursor: Color,
}

impl Palette {
    pub const fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self::dark(),
            ThemeMode::Light => Self::light(),
        }
    }

    pub const fn dark() -> Self {
        Self {
            mode: ThemeMode::Dark,
            bg: rgb_u8(0x14, 0x17, 0x20),
            bg_elev: rgb_u8(0x1e, 0x22, 0x2d),
            bg_sidebar: rgb_u8(0x18, 0x1c, 0x26),
            bg_input: rgb_u8(0x25, 0x2a, 0x37),
            titlebar_bg: rgb_u8(0x10, 0x13, 0x1a),
            titlebar_fg: rgb_u8(0xdf, 0xe3, 0xea),
            titlebar_tab: rgb_u8(0x1e, 0x22, 0x2d),
            titlebar_tab_active: rgb_u8(0x2c, 0x32, 0x42),
            fg: rgb_u8(0xe3, 0xe6, 0xec),
            fg_muted: rgb_u8(0x8e, 0x96, 0xa8),
            placeholder: rgb_u8(0x8d, 0x91, 0xa5),
            border: rgb_u8(0x28, 0x2e, 0x3d),
            hover: rgb_u8(0x23, 0x28, 0x36),
            selected: rgb_u8(0x29, 0x30, 0x40),
            accent: rgb_u8(0x4c, 0x8d, 0xf6),
            primary_btn: rgb_u8(0x1d, 0x72, 0xfe),
            primary_blue: rgb_u8(0x1b, 0x68, 0xff),
            badge_navy: rgb_u8(0x0b, 0x4a, 0x78),
            ok: rgb_u8(0x5c, 0xc7, 0x79),
            warn: rgb_u8(0xe6, 0xa2, 0x3c),
            danger: rgb_u8(0xf2, 0x69, 0x6d),
            danger_bg: rgb_u8(0x3a, 0x1f, 0x22),
            danger_hover: rgb_u8(0xe0, 0x52, 0x56),
            drawer_bg: rgb_u8(0x1d, 0x20, 0x33),
            drawer_header: rgb_u8(0x1d, 0x20, 0x33),
            drawer_card_bg: rgb_u8(0x28, 0x2b, 0x3d),
            drawer_card_border: rgb_u8(0x36, 0x3a, 0x4e),
            drawer_border: rgb_u8(0x2e, 0x32, 0x47),
            input_bg: rgb_u8(0x23, 0x26, 0x36),
            input_resting_bg: rgb_u8(0x23, 0x26, 0x36),
            input_focus_bg: rgb_u8(0x25, 0x29, 0x3a),
            input_border: rgb_u8(0x3e, 0x42, 0x57),
            input_border_hover: rgb_u8(0x4f, 0x54, 0x6e),
            input_border_focus: rgb_u8(0x1d, 0x72, 0xfe),
            toggle_off_bg: rgb_u8(0x33, 0x3a, 0x4d),
            dialog_bg: rgb_u8(0x1b, 0x1f, 0x2b),
            dialog_header_bg: rgb_u8(0x18, 0x1b, 0x28),
            primary_btn_hover: rgb_u8(0x17, 0x65, 0xe3),
            primary_btn_disabled_bg: rgb_u8(0x32, 0x36, 0x4a),
            primary_btn_disabled_fg: rgb_u8(0x5a, 0x5d, 0x6b),
            dropdown_menu_bg: rgb_u8(0x28, 0x2b, 0x3d),
            dropdown_selected_bg: rgb_u8(0x32, 0x36, 0x4c),
            dropdown_selected_text: rgb_u8(0x38, 0xbd, 0xf8),
            selection_bg: Color::from_rgba(
                0x1b as f32 / 255.0,
                0x68 as f32 / 255.0,
                0xff as f32 / 255.0,
                0.38,
            ),
            cursor: rgb_u8(0x7c, 0xaf, 0xff),
        }
    }

    pub const fn light() -> Self {
        Self {
            mode: ThemeMode::Light,
            bg: rgb_u8(0xef, 0xf2, 0xf6),
            bg_elev: rgb_u8(0xff, 0xff, 0xff),
            bg_sidebar: rgb_u8(0xff, 0xff, 0xff),
            bg_input: rgb_u8(0xee, 0xf1, 0xf6),
            titlebar_bg: rgb_u8(0x1e, 0x22, 0x2d),
            titlebar_fg: rgb_u8(0xe6, 0xe8, 0xee),
            titlebar_tab: rgb_u8(0x2b, 0x30, 0x3c),
            titlebar_tab_active: rgb_u8(0x39, 0x3f, 0x4f),
            fg: rgb_u8(0x1c, 0x22, 0x30),
            fg_muted: rgb_u8(0x76, 0x80, 0x94),
            placeholder: rgb_u8(0x94, 0xa3, 0xb8),
            border: rgb_u8(0xe3, 0xe7, 0xef),
            hover: rgb_u8(0xed, 0xf0, 0xf6),
            selected: rgb_u8(0xe6, 0xeb, 0xf3),
            accent: rgb_u8(0x2f, 0x7c, 0xf6),
            primary_btn: rgb_u8(0x1d, 0x72, 0xfe),
            primary_blue: rgb_u8(0x1b, 0x68, 0xff),
            badge_navy: rgb_u8(0x07, 0x3b, 0x61),
            ok: rgb_u8(0x2b, 0x8a, 0x3e),
            warn: rgb_u8(0xc7, 0x7c, 0x02),
            danger: rgb_u8(0xd9, 0x3d, 0x42),
            danger_bg: rgb_u8(0xfd, 0xec, 0xec),
            danger_hover: rgb_u8(0xc4, 0x2b, 0x30),
            drawer_bg: rgb_u8(0xed, 0xf1, 0xf2),
            drawer_header: rgb_u8(0xf7, 0xf9, 0xfa),
            drawer_card_bg: rgb_u8(0xf7, 0xf9, 0xfa),
            drawer_card_border: rgb_u8(0xd5, 0xdd, 0xe0),
            drawer_border: rgb_u8(0xd5, 0xdd, 0xe0),
            input_bg: rgb_u8(0xff, 0xff, 0xff),
            input_resting_bg: rgb_u8(0xf7, 0xf9, 0xfa),
            input_focus_bg: rgb_u8(0xff, 0xff, 0xff),
            input_border: rgb_u8(0xd8, 0xde, 0xe1),
            input_border_hover: rgb_u8(0xcb, 0xd5, 0xe1),
            input_border_focus: rgb_u8(0x1d, 0x72, 0xfe),
            toggle_off_bg: rgb_u8(0xcb, 0xd5, 0xe1),
            dialog_bg: rgb_u8(0xf7, 0xf9, 0xfa),
            dialog_header_bg: rgb_u8(0x25, 0x29, 0x3a),
            primary_btn_hover: rgb_u8(0x17, 0x65, 0xe3),
            primary_btn_disabled_bg: rgb_u8(0xe6, 0xeb, 0xed),
            primary_btn_disabled_fg: rgb_u8(0xa6, 0xc1, 0xd8),
            dropdown_menu_bg: rgb_u8(0xff, 0xff, 0xff),
            dropdown_selected_bg: rgb_u8(0xe8, 0xef, 0xfd),
            dropdown_selected_text: rgb_u8(0x1d, 0x72, 0xfe),
            selection_bg: Color::from_rgba(
                0x2f as f32 / 255.0,
                0x7c as f32 / 255.0,
                0xf6 as f32 / 255.0,
                0.35,
            ),
            cursor: rgb_u8(0x7c, 0xaf, 0xff),
        }
    }

    pub const fn shadow_card(&self) -> Shadow {
        match self.mode {
            ThemeMode::Light => Shadow {
                color: Color::from_rgba(16.0 / 255.0, 24.0 / 255.0, 40.0 / 255.0, 0.06),
                offset: Vector::new(0.0, 1.0),
                blur_radius: 3.0,
            },
            ThemeMode::Dark => Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.35),
                offset: Vector::new(0.0, 1.0),
                blur_radius: 3.0,
            },
        }
    }

    pub const fn shadow_field_card(&self) -> Shadow {
        match self.mode {
            ThemeMode::Light => Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.04),
                offset: Vector::new(0.0, 2.0),
                blur_radius: 8.0,
            },
            ThemeMode::Dark => Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.20),
                offset: Vector::new(0.0, 4.0),
                blur_radius: 16.0,
            },
        }
    }

    pub const fn shadow_drawer(&self) -> Shadow {
        match self.mode {
            ThemeMode::Light => Shadow {
                color: Color::from_rgba(16.0 / 255.0, 24.0 / 255.0, 40.0 / 255.0, 0.16),
                offset: Vector::new(-4.0, 0.0),
                blur_radius: 28.0,
            },
            ThemeMode::Dark => Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.45),
                offset: Vector::new(-6.0, 0.0),
                blur_radius: 28.0,
            },
        }
    }

    pub const fn shadow_popover(&self) -> Shadow {
        match self.mode {
            ThemeMode::Light => Shadow {
                color: Color::from_rgba(16.0 / 255.0, 24.0 / 255.0, 40.0 / 255.0, 0.16),
                offset: Vector::new(0.0, 10.0),
                blur_radius: 28.0,
            },
            ThemeMode::Dark => Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.36),
                offset: Vector::new(0.0, 10.0),
                blur_radius: 28.0,
            },
        }
    }

    pub const fn shadow_dialog(&self) -> Shadow {
        match self.mode {
            ThemeMode::Light => Shadow {
                color: Color::from_rgba(15.0 / 255.0, 23.0 / 255.0, 42.0 / 255.0, 0.25),
                offset: Vector::new(0.0, 20.0),
                blur_radius: 40.0,
            },
            ThemeMode::Dark => Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.50),
                offset: Vector::new(0.0, 20.0),
                blur_radius: 40.0,
            },
        }
    }
}

#[cfg(test)]
pub const TERMINAL_BG: Color = Palette::dark().bg;
#[cfg(test)]
pub const TERMINAL_FG: Color = Palette::dark().fg;

/// Terminal color palette definition compatible with `.lintas.json` theme IDs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerminalThemeDef {
    pub id: &'static str,
    pub name: &'static str,
    pub is_dark: bool,
    pub background: Color,
    pub foreground: Color,
    pub cursor: Color,
    pub selection_bg: Color,
    pub ansi: [Color; 16],
}

const fn hex_rgba(r: u8, g: u8, b: u8, a: f32) -> Color {
    Color::from_rgba(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, a)
}

#[allow(clippy::too_many_arguments)]
const fn make_theme(
    id: &'static str,
    name: &'static str,
    is_dark: bool,
    bg: [u8; 3],
    fg: [u8; 3],
    cursor: [u8; 3],
    sel: [u8; 3],
    ansi: [[u8; 3]; 16],
) -> TerminalThemeDef {
    TerminalThemeDef {
        id,
        name,
        is_dark,
        background: rgb_u8(bg[0], bg[1], bg[2]),
        foreground: rgb_u8(fg[0], fg[1], fg[2]),
        cursor: rgb_u8(cursor[0], cursor[1], cursor[2]),
        selection_bg: hex_rgba(sel[0], sel[1], sel[2], 0.55),
        ansi: [
            rgb_u8(ansi[0][0], ansi[0][1], ansi[0][2]),
            rgb_u8(ansi[1][0], ansi[1][1], ansi[1][2]),
            rgb_u8(ansi[2][0], ansi[2][1], ansi[2][2]),
            rgb_u8(ansi[3][0], ansi[3][1], ansi[3][2]),
            rgb_u8(ansi[4][0], ansi[4][1], ansi[4][2]),
            rgb_u8(ansi[5][0], ansi[5][1], ansi[5][2]),
            rgb_u8(ansi[6][0], ansi[6][1], ansi[6][2]),
            rgb_u8(ansi[7][0], ansi[7][1], ansi[7][2]),
            rgb_u8(ansi[8][0], ansi[8][1], ansi[8][2]),
            rgb_u8(ansi[9][0], ansi[9][1], ansi[9][2]),
            rgb_u8(ansi[10][0], ansi[10][1], ansi[10][2]),
            rgb_u8(ansi[11][0], ansi[11][1], ansi[11][2]),
            rgb_u8(ansi[12][0], ansi[12][1], ansi[12][2]),
            rgb_u8(ansi[13][0], ansi[13][1], ansi[13][2]),
            rgb_u8(ansi[14][0], ansi[14][1], ansi[14][2]),
            rgb_u8(ansi[15][0], ansi[15][1], ansi[15][2]),
        ],
    }
}

pub const TERMINAL_THEMES: &[TerminalThemeDef] = &[
    make_theme(
        "termius-dark",
        "Gema Dark",
        true,
        [0x1e, 0x22, 0x2d],
        [0xe3, 0xe6, 0xec],
        [0x5b, 0x9b, 0xff],
        [0x32, 0x41, 0x5c],
        [
            [0x1e, 0x22, 0x2d],
            [0xf2, 0x69, 0x6d],
            [0x5c, 0xc7, 0x79],
            [0xe6, 0xc0, 0x62],
            [0x5b, 0x9b, 0xff],
            [0xcf, 0x7a, 0xe3],
            [0x4f, 0xc4, 0xd6],
            [0xc9, 0xce, 0xd8],
            [0x68, 0x70, 0x86],
            [0xff, 0x8a, 0x8d],
            [0x7f, 0xdc, 0x97],
            [0xf5, 0xd2, 0x7e],
            [0x82, 0xb4, 0xff],
            [0xe0, 0x9b, 0xf0],
            [0x76, 0xdb, 0xe9],
            [0xff, 0xff, 0xff],
        ],
    ),
    make_theme(
        "termius-deep-dark",
        "Gema Deep Dark",
        true,
        [0x14, 0x17, 0x20],
        [0xe3, 0xe6, 0xec],
        [0x5b, 0x9b, 0xff],
        [0x2c, 0x3b, 0x55],
        [
            [0x1e, 0x22, 0x2d],
            [0xf2, 0x69, 0x6d],
            [0x5c, 0xc7, 0x79],
            [0xe6, 0xc0, 0x62],
            [0x5b, 0x9b, 0xff],
            [0xcf, 0x7a, 0xe3],
            [0x4f, 0xc4, 0xd6],
            [0xc9, 0xce, 0xd8],
            [0x5c, 0x63, 0x74],
            [0xff, 0x8a, 0x8d],
            [0x7f, 0xdc, 0x97],
            [0xf5, 0xd2, 0x7e],
            [0x82, 0xb4, 0xff],
            [0xe0, 0x9b, 0xf0],
            [0x76, 0xdb, 0xe9],
            [0xff, 0xff, 0xff],
        ],
    ),
    make_theme(
        "termius-light",
        "Gema Light",
        false,
        [0xf6, 0xf8, 0xfa],
        [0x24, 0x29, 0x2f],
        [0x09, 0x69, 0xda],
        [0x93, 0xc5, 0xfd],
        [
            [0x24, 0x29, 0x2f],
            [0xcf, 0x22, 0x2e],
            [0x1a, 0x7f, 0x37],
            [0x9a, 0x67, 0x00],
            [0x09, 0x69, 0xda],
            [0x82, 0x50, 0xdf],
            [0x1b, 0x7c, 0x83],
            [0x6e, 0x77, 0x81],
            [0x57, 0x60, 0x6a],
            [0xa4, 0x0e, 0x26],
            [0x11, 0x63, 0x29],
            [0x63, 0x3c, 0x01],
            [0x05, 0x50, 0xae],
            [0x66, 0x39, 0xba],
            [0x11, 0x4b, 0x5f],
            [0x24, 0x29, 0x2f],
        ],
    ),
    make_theme(
        "dracula",
        "Dracula",
        true,
        [0x28, 0x2a, 0x36],
        [0xf8, 0xf8, 0xf2],
        [0xf8, 0xf8, 0xf2],
        [0x44, 0x47, 0x5a],
        [
            [0x21, 0x22, 0x2c],
            [0xff, 0x55, 0x55],
            [0x50, 0xfa, 0x7b],
            [0xf1, 0xfa, 0x8c],
            [0xbd, 0x93, 0xf9],
            [0xff, 0x79, 0xc6],
            [0x8b, 0xe9, 0xfd],
            [0xf8, 0xf8, 0xf2],
            [0x62, 0x72, 0xa4],
            [0xff, 0x6e, 0x6e],
            [0x69, 0xff, 0x94],
            [0xff, 0xff, 0xa5],
            [0xd6, 0xac, 0xff],
            [0xff, 0x92, 0xdf],
            [0xa4, 0xff, 0xff],
            [0xff, 0xff, 0xff],
        ],
    ),
    make_theme(
        "nord-dark",
        "Nord Dark",
        true,
        [0x2e, 0x34, 0x40],
        [0xd8, 0xde, 0xe9],
        [0xd8, 0xde, 0xe9],
        [0x43, 0x4c, 0x5e],
        [
            [0x3b, 0x42, 0x52],
            [0xbf, 0x61, 0x6a],
            [0xa3, 0xbe, 0x8c],
            [0xeb, 0xcb, 0x8b],
            [0x81, 0xa1, 0xc1],
            [0xb4, 0x8e, 0xad],
            [0x88, 0xc0, 0xd0],
            [0xe5, 0xe9, 0xf0],
            [0x4c, 0x56, 0x6a],
            [0xd0, 0x87, 0x70],
            [0xa3, 0xbe, 0x8c],
            [0xeb, 0xcb, 0x8b],
            [0x88, 0xc0, 0xd0],
            [0xb4, 0x8e, 0xad],
            [0x8f, 0xbc, 0xbb],
            [0xec, 0xef, 0xf4],
        ],
    ),
    make_theme(
        "nord-light",
        "Nord Light",
        false,
        [0xec, 0xef, 0xf4],
        [0x2e, 0x34, 0x40],
        [0x2e, 0x34, 0x40],
        [0x88, 0xc0, 0xd0],
        [
            [0x3b, 0x42, 0x52],
            [0xbf, 0x61, 0x6a],
            [0xa3, 0xbe, 0x8c],
            [0xeb, 0xcb, 0x8b],
            [0x5e, 0x81, 0xac],
            [0xb4, 0x8e, 0xad],
            [0x88, 0xc0, 0xd0],
            [0x4c, 0x56, 0x6a],
            [0x4c, 0x56, 0x6a],
            [0xd0, 0x87, 0x70],
            [0x8f, 0xbc, 0xbb],
            [0xeb, 0xcb, 0x8b],
            [0x81, 0xa1, 0xc1],
            [0xb4, 0x8e, 0xad],
            [0x88, 0xc0, 0xd0],
            [0x2e, 0x34, 0x40],
        ],
    ),
    make_theme(
        "one-dark",
        "One Dark",
        true,
        [0x28, 0x2c, 0x34],
        [0xab, 0xb2, 0xbf],
        [0x52, 0x8b, 0xff],
        [0x3e, 0x44, 0x51],
        [
            [0x1e, 0x21, 0x27],
            [0xe0, 0x6c, 0x75],
            [0x98, 0xc3, 0x79],
            [0xe5, 0xc0, 0x7b],
            [0x61, 0xaf, 0xef],
            [0xc6, 0x78, 0xdd],
            [0x56, 0xb6, 0xc2],
            [0xab, 0xb2, 0xbf],
            [0x5c, 0x63, 0x70],
            [0xbe, 0x50, 0x46],
            [0x98, 0xc3, 0x79],
            [0xd1, 0x9a, 0x66],
            [0x61, 0xaf, 0xef],
            [0xc6, 0x78, 0xdd],
            [0x56, 0xb6, 0xc2],
            [0xff, 0xff, 0xff],
        ],
    ),
    make_theme(
        "monokai",
        "Monokai",
        true,
        [0x27, 0x28, 0x22],
        [0xf8, 0xf8, 0xf2],
        [0xf8, 0xf8, 0xf0],
        [0x49, 0x48, 0x3e],
        [
            [0x27, 0x28, 0x22],
            [0xf9, 0x26, 0x72],
            [0xa6, 0xe2, 0x2e],
            [0xf4, 0xbf, 0x75],
            [0x66, 0xd9, 0xef],
            [0xae, 0x81, 0xff],
            [0xa1, 0xef, 0xe4],
            [0xf8, 0xf8, 0xf2],
            [0x75, 0x71, 0x5e],
            [0xf9, 0x26, 0x72],
            [0xa6, 0xe2, 0x2e],
            [0xe6, 0xdb, 0x74],
            [0x66, 0xd9, 0xef],
            [0xae, 0x81, 0xff],
            [0xa1, 0xef, 0xe4],
            [0xf9, 0xf8, 0xf5],
        ],
    ),
    make_theme(
        "solarized-dark",
        "Solarized Dark",
        true,
        [0x00, 0x2b, 0x36],
        [0x83, 0x94, 0x96],
        [0x93, 0xa1, 0xa1],
        [0x07, 0x36, 0x42],
        [
            [0x07, 0x36, 0x42],
            [0xdc, 0x32, 0x2f],
            [0x85, 0x99, 0x00],
            [0xb5, 0x89, 0x00],
            [0x26, 0x8b, 0xd2],
            [0xd3, 0x36, 0x82],
            [0x2a, 0xa1, 0x98],
            [0xee, 0xe8, 0xd5],
            [0x00, 0x2b, 0x36],
            [0xcb, 0x4b, 0x16],
            [0x58, 0x6e, 0x75],
            [0x65, 0x7b, 0x83],
            [0x83, 0x94, 0x96],
            [0x6c, 0x71, 0xc4],
            [0x93, 0xa1, 0xa1],
            [0xfd, 0xf6, 0xe3],
        ],
    ),
    make_theme(
        "solarized-light",
        "Solarized Light",
        false,
        [0xfd, 0xf6, 0xe3],
        [0x65, 0x7b, 0x83],
        [0x58, 0x6e, 0x75],
        [0xd3, 0xc8, 0xa5],
        [
            [0x07, 0x36, 0x42],
            [0xdc, 0x32, 0x2f],
            [0x85, 0x99, 0x00],
            [0xb5, 0x89, 0x00],
            [0x26, 0x8b, 0xd2],
            [0xd3, 0x36, 0x82],
            [0x2a, 0xa1, 0x98],
            [0x93, 0xa1, 0xa1],
            [0x00, 0x2b, 0x36],
            [0xcb, 0x4b, 0x16],
            [0x58, 0x6e, 0x75],
            [0x65, 0x7b, 0x83],
            [0x83, 0x94, 0x96],
            [0x6c, 0x71, 0xc4],
            [0x93, 0xa1, 0xa1],
            [0xee, 0xe8, 0xd5],
        ],
    ),
    make_theme(
        "tokyo-night",
        "Tokyo Night",
        true,
        [0x1a, 0x1b, 0x26],
        [0xc0, 0xca, 0xf5],
        [0xc0, 0xca, 0xf5],
        [0x28, 0x34, 0x57],
        [
            [0x15, 0x16, 0x1e],
            [0xf7, 0x76, 0x8e],
            [0x9e, 0xce, 0x6a],
            [0xe0, 0xaf, 0x68],
            [0x7a, 0xa2, 0xf7],
            [0xbb, 0x9a, 0xf7],
            [0x7d, 0xcf, 0xff],
            [0xa9, 0xb1, 0xd6],
            [0x41, 0x48, 0x68],
            [0xf7, 0x76, 0x8e],
            [0x9e, 0xce, 0x6a],
            [0xe0, 0xaf, 0x68],
            [0x7a, 0xa2, 0xf7],
            [0xbb, 0x9a, 0xf7],
            [0x7d, 0xcf, 0xff],
            [0xc0, 0xca, 0xf5],
        ],
    ),
    make_theme(
        "catppuccin-mocha",
        "Catppuccin Mocha",
        true,
        [0x1e, 0x1e, 0x2e],
        [0xcd, 0xd6, 0xf4],
        [0xf5, 0xe0, 0xdc],
        [0x45, 0x47, 0x5a],
        [
            [0x45, 0x47, 0x5a],
            [0xf3, 0x8b, 0xa8],
            [0xa6, 0xe3, 0xa1],
            [0xf9, 0xe2, 0xaf],
            [0x89, 0xb4, 0xfa],
            [0xf5, 0xc2, 0xe7],
            [0x94, 0xe2, 0xd5],
            [0xba, 0xc2, 0xde],
            [0x58, 0x5b, 0x70],
            [0xf3, 0x8b, 0xa8],
            [0xa6, 0xe3, 0xa1],
            [0xf9, 0xe2, 0xaf],
            [0x89, 0xb4, 0xfa],
            [0xf5, 0xc2, 0xe7],
            [0x94, 0xe2, 0xd5],
            [0xa6, 0xad, 0xc8],
        ],
    ),
    make_theme(
        "gruvbox-dark",
        "Gruvbox Dark",
        true,
        [0x28, 0x28, 0x28],
        [0xeb, 0xdb, 0xb2],
        [0xeb, 0xdb, 0xb2],
        [0x50, 0x49, 0x45],
        [
            [0x28, 0x28, 0x28],
            [0xcc, 0x24, 0x1d],
            [0x98, 0x97, 0x1a],
            [0xd7, 0x99, 0x21],
            [0x45, 0x85, 0x88],
            [0xb1, 0x62, 0x86],
            [0x68, 0x9d, 0x6a],
            [0xa8, 0x99, 0x84],
            [0x92, 0x83, 0x74],
            [0xfb, 0x49, 0x34],
            [0xb8, 0xbb, 0x26],
            [0xfa, 0xbd, 0x2f],
            [0x83, 0xa5, 0x98],
            [0xd3, 0x86, 0x9b],
            [0x8e, 0xc0, 0x7c],
            [0xeb, 0xdb, 0xb2],
        ],
    ),
    make_theme(
        "ayu-dark",
        "Ayu Dark",
        true,
        [0x0f, 0x14, 0x19],
        [0xe6, 0xe1, 0xcf],
        [0xf2, 0x97, 0x18],
        [0x25, 0x33, 0x40],
        [
            [0x00, 0x00, 0x00],
            [0xff, 0x33, 0x33],
            [0xb8, 0xcc, 0x52],
            [0xe7, 0xc5, 0x47],
            [0x36, 0xa3, 0xd9],
            [0xf0, 0x71, 0x78],
            [0x95, 0xe6, 0xcb],
            [0xff, 0xff, 0xff],
            [0x32, 0x32, 0x32],
            [0xff, 0x65, 0x65],
            [0xea, 0xfe, 0x84],
            [0xff, 0xf7, 0x79],
            [0x68, 0xd5, 0xff],
            [0xff, 0xa3, 0xaa],
            [0xc7, 0xff, 0xfd],
            [0xff, 0xff, 0xff],
        ],
    ),
    make_theme(
        "cyberpunk",
        "Cyberpunk",
        true,
        [0x12, 0x0b, 0x18],
        [0x00, 0xff, 0x9f],
        [0x00, 0xff, 0x9f],
        [0x37, 0x20, 0x4f],
        [
            [0x12, 0x0b, 0x18],
            [0xff, 0x00, 0x55],
            [0x00, 0xff, 0x9f],
            [0xff, 0xe6, 0x00],
            [0x00, 0xb8, 0xff],
            [0xd6, 0x00, 0xff],
            [0x00, 0xf0, 0xff],
            [0xe0, 0xe0, 0xe0],
            [0x50, 0x38, 0x6b],
            [0xff, 0x33, 0x77],
            [0x33, 0xff, 0xb2],
            [0xff, 0xeb, 0x33],
            [0x33, 0xc6, 0xff],
            [0xde, 0x33, 0xff],
            [0x33, 0xf3, 0xff],
            [0xff, 0xff, 0xff],
        ],
    ),
    make_theme(
        "grass",
        "Grass",
        true,
        [0x13, 0x2a, 0x13],
        [0xe0, 0xf0, 0xe0],
        [0x55, 0xcc, 0x55],
        [0x28, 0x50, 0x28],
        [
            [0x13, 0x2a, 0x13],
            [0xe0, 0x55, 0x55],
            [0x55, 0xdd, 0x55],
            [0xdd, 0xcc, 0x55],
            [0x55, 0xaa, 0xdd],
            [0xcc, 0x66, 0xdd],
            [0x55, 0xdd, 0xcc],
            [0xe0, 0xf0, 0xe0],
            [0x28, 0x50, 0x28],
            [0xff, 0x77, 0x77],
            [0x77, 0xff, 0x77],
            [0xff, 0xee, 0x77],
            [0x77, 0xcc, 0xff],
            [0xee, 0x88, 0xff],
            [0x77, 0xff, 0xee],
            [0xff, 0xff, 0xff],
        ],
    ),
    make_theme(
        "man-page",
        "Man Page",
        false,
        [0xfe, 0xf6, 0xc9],
        [0x22, 0x22, 0x22],
        [0x22, 0x22, 0x22],
        [0xd8, 0xc9, 0x82],
        [
            [0x22, 0x22, 0x22],
            [0xcc, 0x33, 0x33],
            [0x22, 0x88, 0x33],
            [0xaa, 0x88, 0x00],
            [0x22, 0x55, 0xaa],
            [0x88, 0x33, 0x99],
            [0x22, 0x88, 0x99],
            [0x66, 0x66, 0x66],
            [0x44, 0x44, 0x44],
            [0xee, 0x44, 0x44],
            [0x33, 0xaa, 0x44],
            [0xcc, 0xaa, 0x00],
            [0x33, 0x77, 0xcc],
            [0xaa, 0x44, 0xbb],
            [0x33, 0xaa, 0xcc],
            [0x00, 0x00, 0x00],
        ],
    ),
    make_theme(
        "novel",
        "Novel",
        false,
        [0xdf, 0xdb, 0xc3],
        [0x3b, 0x23, 0x22],
        [0x3b, 0x23, 0x22],
        [0xb8, 0xb2, 0x90],
        [
            [0x3b, 0x23, 0x22],
            [0xcc, 0x44, 0x33],
            [0x33, 0x88, 0x44],
            [0x99, 0x77, 0x22],
            [0x33, 0x55, 0x88],
            [0x77, 0x33, 0x66],
            [0x33, 0x77, 0x77],
            [0x55, 0x55, 0x55],
            [0x66, 0x55, 0x55],
            [0xee, 0x55, 0x44],
            [0x44, 0xaa, 0x55],
            [0xbb, 0x99, 0x33],
            [0x44, 0x77, 0xaa],
            [0x99, 0x44, 0x88],
            [0x44, 0x99, 0x99],
            [0x11, 0x11, 0x11],
        ],
    ),
    make_theme(
        "ocean",
        "Ocean",
        true,
        [0x1d, 0x3b, 0x8a],
        [0xff, 0xff, 0xff],
        [0x64, 0xb5, 0xf6],
        [0x2c, 0x55, 0xb8],
        [
            [0x12, 0x26, 0x59],
            [0xef, 0x53, 0x50],
            [0x66, 0xbb, 0x6a],
            [0xff, 0xee, 0x58],
            [0x42, 0xa5, 0xf5],
            [0xab, 0x47, 0xbc],
            [0x26, 0xc6, 0xda],
            [0xff, 0xff, 0xff],
            [0x29, 0x4b, 0xa0],
            [0xff, 0x79, 0x61],
            [0x98, 0xee, 0x99],
            [0xff, 0xff, 0x8b],
            [0x80, 0xd6, 0xff],
            [0xdf, 0x78, 0xef],
            [0x6f, 0xf9, 0xff],
            [0xff, 0xff, 0xff],
        ],
    ),
    make_theme(
        "pro",
        "Pro",
        true,
        [0x00, 0x00, 0x00],
        [0xf2, 0xf2, 0xf2],
        [0xff, 0xff, 0xff],
        [0x33, 0x33, 0x33],
        [
            [0x00, 0x00, 0x00],
            [0xe0, 0x6c, 0x75],
            [0x98, 0xc3, 0x79],
            [0xe5, 0xc0, 0x7b],
            [0x61, 0xaf, 0xef],
            [0xc6, 0x78, 0xdd],
            [0x56, 0xb6, 0xc2],
            [0xf2, 0xf2, 0xf2],
            [0x5c, 0x63, 0x70],
            [0xff, 0x7b, 0x86],
            [0xb1, 0xe3, 0x8f],
            [0xf5, 0xd5, 0x90],
            [0x7f, 0xc1, 0xff],
            [0xdc, 0x8e, 0xf3],
            [0x6f, 0xd5, 0xe1],
            [0xff, 0xff, 0xff],
        ],
    ),
    make_theme(
        "red-sands",
        "Red Sands",
        true,
        [0x7a, 0x25, 0x1e],
        [0xd7, 0xc9, 0xa8],
        [0xff, 0xff, 0xff],
        [0x99, 0x35, 0x2c],
        [
            [0x45, 0x14, 0x10],
            [0xff, 0x6b, 0x6b],
            [0x69, 0xdb, 0x7c],
            [0xff, 0xd4, 0x3b],
            [0x74, 0xc0, 0xfc],
            [0xda, 0x77, 0xf2],
            [0x66, 0xd9, 0xe8],
            [0xd7, 0xc9, 0xa8],
            [0x8c, 0x2e, 0x26],
            [0xff, 0x87, 0x87],
            [0x8c, 0xe9, 0x9a],
            [0xff, 0xe0, 0x66],
            [0x91, 0xa7, 0xff],
            [0xe5, 0x99, 0xf7],
            [0x99, 0xe9, 0xf2],
            [0xff, 0xff, 0xff],
        ],
    ),
    make_theme(
        "silver-aerogel",
        "Silver Aerogel",
        true,
        [0x2a, 0x2c, 0x33],
        [0xd8, 0xde, 0xe9],
        [0x88, 0xc0, 0xd0],
        [0x43, 0x4c, 0x5e],
        [
            [0x1f, 0x21, 0x27],
            [0xbf, 0x61, 0x6a],
            [0xa3, 0xbe, 0x8c],
            [0xeb, 0xcb, 0x8b],
            [0x81, 0xa1, 0xc1],
            [0xb4, 0x8e, 0xad],
            [0x88, 0xc0, 0xd0],
            [0xe5, 0xe9, 0xf0],
            [0x4c, 0x56, 0x6a],
            [0xd0, 0x87, 0x70],
            [0xb8, 0xd6, 0x9f],
            [0xfa, 0xe3, 0xa0],
            [0x9d, 0xc6, 0xe0],
            [0xc9, 0xa5, 0xc5],
            [0x9b, 0xe2, 0xf5],
            [0xec, 0xef, 0xf4],
        ],
    ),
];

/// Resolves a `.lintas.json`-compatible terminal theme preset with auto Light/Dark fallback.
pub fn resolve_terminal_theme(
    theme_id: Option<&str>,
    ui_mode: ThemeMode,
) -> &'static TerminalThemeDef {
    let default_id = match ui_mode {
        ThemeMode::Light => "termius-light",
        ThemeMode::Dark => "termius-dark",
    };
    let lookup_id = match theme_id.map(str::trim) {
        None | Some("") | Some("auto") => default_id,
        Some(other) => other,
    };
    TERMINAL_THEMES
        .iter()
        .find(|t| t.id.eq_ignore_ascii_case(lookup_id) || t.name.eq_ignore_ascii_case(lookup_id))
        .or_else(|| TERMINAL_THEMES.iter().find(|t| t.id == default_id))
        .unwrap_or(&TERMINAL_THEMES[0])
}

/// Converts a terminal [`CellColor`] using an explicit [`TerminalThemeDef`].
pub fn resolve_cell_color_with_theme(color: CellColor, theme: &TerminalThemeDef) -> Color {
    match color {
        CellColor::DefaultFg => theme.foreground,
        CellColor::DefaultBg => theme.background,
        CellColor::Rgb(r, g, b) => Color::from_rgb8(r, g, b),
        CellColor::Indexed(idx) => match idx {
            0..=15 => theme.ansi[usize::from(idx)],
            _ => resolve_indexed_color(idx, true),
        },
    }
}

#[cfg(test)]
const ANSI_16: [[u8; 3]; 16] = [
    [0x1d, 0x22, 0x33], // 0: Black
    [0xe0, 0x6c, 0x75], // 1: Red
    [0x98, 0xc3, 0x79], // 2: Green
    [0xe5, 0xc0, 0x7b], // 3: Yellow
    [0x61, 0xaf, 0xef], // 4: Blue
    [0xc6, 0x78, 0xdd], // 5: Magenta
    [0x56, 0xb6, 0xc2], // 6: Cyan
    [0xdc, 0xdf, 0xe4], // 7: White
    [0x5c, 0x63, 0x70], // 8: Bright Black
    [0xf4, 0x87, 0x8e], // 9: Bright Red
    [0xb5, 0xe8, 0x90], // 10: Bright Green
    [0xf2, 0xd4, 0x90], // 11: Bright Yellow
    [0x80, 0xc3, 0xff], // 12: Bright Blue
    [0xdc, 0x96, 0xf2], // 13: Bright Magenta
    [0x76, 0xd4, 0xdf], // 14: Bright Cyan
    [0xff, 0xff, 0xff], // 15: Bright White
];

/// Converts a terminal [`CellColor`] into an [`iced::Color`].
#[cfg(test)]
pub fn resolve_cell_color(color: CellColor, is_fg: bool) -> Color {
    match color {
        CellColor::DefaultFg => TERMINAL_FG,
        CellColor::DefaultBg => TERMINAL_BG,
        CellColor::Rgb(r, g, b) => Color::from_rgb8(r, g, b),
        CellColor::Indexed(idx) => match idx {
            0..=15 => {
                let [r, g, b] = ANSI_16[usize::from(idx)];
                Color::from_rgb8(r, g, b)
            }
            _ => resolve_indexed_color(idx, is_fg),
        },
    }
}

fn resolve_indexed_color(idx: u8, _is_fg: bool) -> Color {
    match idx {
        0..=15 => TERMINAL_THEMES[0].ansi[usize::from(idx)],
        16..=231 => {
            let offset = idx - 16;
            let r_idx = offset / 36;
            let g_idx = (offset % 36) / 6;
            let b_idx = offset % 6;
            Color::from_rgb8(
                cube_channel(r_idx),
                cube_channel(g_idx),
                cube_channel(b_idx),
            )
        }
        232..=255 => {
            let level = 8 + (idx - 232) * 10;
            Color::from_rgb8(level, level, level)
        }
    }
}

fn cube_channel(step: u8) -> u8 {
    if step == 0 {
        0
    } else {
        55 + step * 40
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palettes_preserve_surface_contrast_and_never_blend() {
        let dark = Palette::dark();
        let light = Palette::light();

        assert_ne!(dark.bg, Color::BLACK);
        assert_ne!(dark.bg, dark.bg_elev);
        assert_ne!(dark.bg_elev, dark.fg);
        assert_ne!(dark.input_bg, dark.drawer_card_bg);
        assert_ne!(dark.input_border, dark.input_border_focus);

        assert_ne!(light.bg, Color::WHITE);
        assert_ne!(light.bg, light.bg_elev);
        assert_ne!(light.bg_elev, light.fg);
        assert_ne!(light.bg_input, light.bg_elev);
        assert_ne!(light.input_bg, light.drawer_card_bg);
        assert_ne!(light.input_border, light.input_border_focus);
    }

    #[test]
    fn maps_default_and_rgb_colors() {
        assert_eq!(resolve_cell_color(CellColor::DefaultFg, true), TERMINAL_FG);
        assert_eq!(resolve_cell_color(CellColor::DefaultBg, false), TERMINAL_BG);
        assert_eq!(
            resolve_cell_color(CellColor::Rgb(255, 128, 64), true),
            Color::from_rgb8(255, 128, 64)
        );
    }

    #[test]
    fn maps_ansi_and_256_color_palette() {
        assert_eq!(
            resolve_cell_color(CellColor::Indexed(1), true),
            Color::from_rgb8(0xe0, 0x6c, 0x75)
        );
        assert_eq!(
            resolve_cell_color(CellColor::Indexed(16), true),
            Color::from_rgb8(0, 0, 0)
        );
        assert_eq!(
            resolve_cell_color(CellColor::Indexed(21), true),
            Color::from_rgb8(0, 0, 255)
        );
        assert_eq!(
            resolve_cell_color(CellColor::Indexed(196), true),
            Color::from_rgb8(255, 0, 0)
        );
        assert_eq!(
            resolve_cell_color(CellColor::Indexed(232), true),
            Color::from_rgb8(8, 8, 8)
        );
        assert_eq!(
            resolve_cell_color(CellColor::Indexed(255), true),
            Color::from_rgb8(238, 238, 238)
        );
    }

    #[test]
    fn resolves_all_22_terminal_themes_with_auto_fallback_and_contrast() {
        assert_eq!(TERMINAL_THEMES.len(), 22);
        for theme in TERMINAL_THEMES {
            assert_ne!(theme.background, theme.foreground, "{}", theme.id);
        }
        assert_eq!(
            resolve_terminal_theme(Some("auto"), ThemeMode::Light).id,
            "termius-light"
        );
        assert_eq!(
            resolve_terminal_theme(Some("auto"), ThemeMode::Dark).id,
            "termius-dark"
        );
        assert_eq!(
            resolve_terminal_theme(Some("dracula"), ThemeMode::Light).id,
            "dracula"
        );
        assert_eq!(
            resolve_terminal_theme(Some("unknown-id"), ThemeMode::Dark).id,
            "termius-dark"
        );
    }

    #[test]
    fn wave1_palette_shadows_and_auto_theme_contrast() {
        let light = Palette::light();
        let dark = Palette::dark();
        assert_ne!(light.input_resting_bg, light.input_focus_bg);
        assert_ne!(light.danger, light.danger_hover);
        assert!(light.shadow_card().color.a < dark.shadow_card().color.a);
        assert_eq!(
            ThemeMode::from_preference(ThemePreference::Light),
            ThemeMode::Light
        );
        assert_eq!(
            ThemeMode::from_preference(ThemePreference::Dark),
            ThemeMode::Dark
        );
    }

    #[test]
    fn detect_system_from_prefers_color_scheme_and_dark_default() {
        assert_eq!(
            ThemeMode::detect_system_from(Some("'prefer-dark'"), Some("Adwaita")),
            ThemeMode::Dark
        );
        assert_eq!(
            ThemeMode::detect_system_from(Some("'prefer-dark'"), Some("Yaru-light")),
            ThemeMode::Dark
        );
        assert_eq!(
            ThemeMode::detect_system_from(Some("'prefer-light'"), Some("Adwaita:dark")),
            ThemeMode::Light
        );
        assert_eq!(
            ThemeMode::detect_system_from(Some("'default'"), Some("Adwaita")),
            ThemeMode::Dark
        );
        assert_eq!(
            ThemeMode::detect_system_from(None, Some("Adwaita")),
            ThemeMode::Dark
        );
        assert_eq!(
            ThemeMode::detect_system_from(None, Some("Yaru-light")),
            ThemeMode::Light
        );
        assert_eq!(
            ThemeMode::detect_system_from(None, Some("Adwaita:dark")),
            ThemeMode::Dark
        );
        assert_eq!(ThemeMode::detect_system_from(None, None), ThemeMode::Dark);
    }

    #[test]
    fn resolve_terminal_theme_matches_display_names_and_ids_even_in_light_mode() {
        assert_eq!(
            resolve_terminal_theme(Some("Gema Dark"), ThemeMode::Light).id,
            "termius-dark"
        );
        assert_eq!(
            resolve_terminal_theme(Some("gema dark"), ThemeMode::Light).id,
            "termius-dark"
        );
        assert_eq!(
            resolve_terminal_theme(Some("Dracula"), ThemeMode::Light).id,
            "dracula"
        );
        assert_eq!(
            resolve_terminal_theme(Some("termius-dark"), ThemeMode::Light).id,
            "termius-dark"
        );
    }
}
