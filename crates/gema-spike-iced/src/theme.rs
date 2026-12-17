//! Lintas-aligned Light & Dark visual tokens and terminal palette mapping.

use gema_term::CellColor;
use iced::Color;

const fn rgb_u8(r: u8, g: u8, b: u8) -> Color {
    Color::from_rgb(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0)
}

/// Active UI theme mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

/// UI color tokens mirroring `Lintas-Terminal/src/renderer/src/theme/tokens.css`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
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
    pub border: Color,
    pub hover: Color,
    pub selected: Color,
    pub accent: Color,
    pub primary_btn: Color,
    pub badge_navy: Color,
    pub ok: Color,
    pub warn: Color,
    pub danger: Color,
    pub drawer_bg: Color,
    pub drawer_header: Color,
    pub drawer_border: Color,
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
            border: rgb_u8(0x28, 0x2e, 0x3d),
            hover: rgb_u8(0x23, 0x28, 0x36),
            selected: rgb_u8(0x29, 0x30, 0x40),
            accent: rgb_u8(0x4c, 0x8d, 0xf6),
            primary_btn: rgb_u8(0x1b, 0x68, 0xff),
            badge_navy: rgb_u8(0x0b, 0x4a, 0x78),
            ok: rgb_u8(0x5c, 0xc7, 0x79),
            warn: rgb_u8(0xe6, 0xa2, 0x3c),
            danger: rgb_u8(0xf2, 0x69, 0x6d),
            drawer_bg: rgb_u8(0x1d, 0x20, 0x33),
            drawer_header: rgb_u8(0x1d, 0x20, 0x33),
            drawer_border: rgb_u8(0x2e, 0x32, 0x47),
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
            border: rgb_u8(0xe3, 0xe7, 0xef),
            hover: rgb_u8(0xed, 0xf0, 0xf6),
            selected: rgb_u8(0xe6, 0xeb, 0xf3),
            accent: rgb_u8(0x2f, 0x7c, 0xf6),
            primary_btn: rgb_u8(0x1b, 0x68, 0xff),
            badge_navy: rgb_u8(0x07, 0x3b, 0x61),
            ok: rgb_u8(0x2b, 0x8a, 0x3e),
            warn: rgb_u8(0xc7, 0x7c, 0x02),
            danger: rgb_u8(0xd9, 0x3d, 0x42),
            drawer_bg: rgb_u8(0xed, 0xf1, 0xf2),
            drawer_header: rgb_u8(0xf7, 0xf9, 0xfa),
            drawer_border: rgb_u8(0xd5, 0xdd, 0xe0),
            selection_bg: Color::from_rgba(
                0x2f as f32 / 255.0,
                0x7c as f32 / 255.0,
                0xf6 as f32 / 255.0,
                0.35,
            ),
            cursor: rgb_u8(0x7c, 0xaf, 0xff),
        }
    }
}

pub const TERMINAL_BG: Color = Palette::dark().bg;
pub const TERMINAL_FG: Color = Palette::dark().fg;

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
pub fn resolve_cell_color(color: CellColor, is_fg: bool) -> Color {
    match color {
        CellColor::DefaultFg => TERMINAL_FG,
        CellColor::DefaultBg => TERMINAL_BG,
        CellColor::Rgb(r, g, b) => Color::from_rgb8(r, g, b),
        CellColor::Indexed(idx) => resolve_indexed_color(idx, is_fg),
    }
}

fn resolve_indexed_color(idx: u8, _is_fg: bool) -> Color {
    match idx {
        0..=15 => {
            let [r, g, b] = ANSI_16[usize::from(idx)];
            Color::from_rgb8(r, g, b)
        }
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

        assert_ne!(light.bg, Color::WHITE);
        assert_ne!(light.bg, light.bg_elev);
        assert_ne!(light.bg_elev, light.fg);
        assert_ne!(light.bg_input, light.bg_elev);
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
}
