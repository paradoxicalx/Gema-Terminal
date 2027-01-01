//! Settings screen: 240px Preferences sidebar + centered 720px layout across all 10 tabs.

use std::fmt;

use gema_core::domain::{AiAgentMode, AiProvider, CursorStylePref, ThemePreference};
use gema_crypto::sync_crypto::public_key_fingerprint;
use gema_storage::CloudProvider;
use iced::widget::{button, column, container, rich_text, row, space, span, text, Column, Row};
use iced::{Alignment, Background, Border, Color, Element, Font, Length, Padding};

use crate::fit_text::fit_text;
use crate::frames::ends_row;
use crate::icons;
use crate::input::{shortcut_hint, LISTED_SHORTCUTS};
use crate::paths::resolve_data_dir;
use crate::state::{ActiveTab, GemaApp, Message, SettingsSection, SyncAuthMode, VaultSection};
use crate::terminal_font::{available_presets, PRESET_FAMILIES};
use crate::theme::{resolve_terminal_theme, Palette, TERMINAL_THEMES};
use crate::vault_backup::BackupMessage;
use crate::views::app_lock::view_lock_settings;
use crate::views::{
    card_style, field_card_style, ghost_btn, h_divider, modern_dropdown, modern_field,
    modern_input, modern_scrollable, pill_btn, segmented_control, toggle_row, v_divider, FONT_BOLD,
    FONT_MEDIUM, FONT_SEMIBOLD,
};

const SETTINGS_NAV_WIDTH: f32 = 240.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FontPresetOption(&'static str);

impl fmt::Display for FontPresetOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)?;
        if self.0 == PRESET_FAMILIES[0] {
            f.write_str(" (included)")?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AiProviderOption {
    provider: AiProvider,
    label: String,
}

impl fmt::Display for AiProviderOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AiModeOption {
    mode: AiAgentMode,
    label: String,
}

impl fmt::Display for AiModeOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label)
    }
}

const VERSION_LABEL: &str = if cfg!(windows) {
    concat!("Version ", env!("CARGO_PKG_VERSION"), " (Windows beta)")
} else if cfg!(target_os = "macos") {
    concat!("Version ", env!("CARGO_PKG_VERSION"), " (macOS beta)")
} else {
    concat!("Version ", env!("CARGO_PKG_VERSION"))
};

pub fn view_settings_screen<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let mut nav = Column::new()
        .spacing(4)
        .padding([20, 12])
        .push(
            container(
                row![
                    text("Preferences")
                        .size(15.0)
                        .font(FONT_BOLD)
                        .color(palette.fg),
                    space::horizontal(),
                    button(
                        row![
                            icons::icon(icons::ARROW_LEFT, 13.0, palette.fg_muted),
                            text("Workspace").size(12.0).color(palette.fg_muted),
                        ]
                        .spacing(4)
                        .align_y(Alignment::Center),
                    )
                    .padding([4, 8])
                    .on_press(Message::ActivateTab(ActiveTab::Vaults))
                    .style(move |_, status| button::Style {
                        background: Some(Background::Color(
                            if matches!(status, button::Status::Hovered) {
                                palette.hover
                            } else {
                                Color::TRANSPARENT
                            },
                        )),
                        border: Border {
                            radius: 6.0.into(),
                            ..Border::default()
                        },
                        ..button::Style::default()
                    }),
                ]
                .align_y(Alignment::Center),
            )
            .padding(Padding {
                top: 2.0,
                right: 6.0,
                bottom: 14.0,
                left: 10.0,
            })
            .width(Length::Fill),
        )
        .push(h_divider(palette.border))
        .push(space::vertical().height(Length::Fixed(8.0)));

    for section in SettingsSection::ALL {
        let active = app.active_settings_section == section;
        let icon_bytes = match section {
            SettingsSection::Terminal => icons::TERMINAL_PROMPT,
            SettingsSection::Ai => icons::SPARKLES,
            SettingsSection::Connection => icons::NETWORK,
            SettingsSection::Keychain => icons::KEY,
            SettingsSection::Shortcuts => icons::KEYBOARD,
            SettingsSection::Logs => icons::CLOCK,
            SettingsSection::Theme => icons::PALETTE,
            SettingsSection::Data => icons::HARD_DRIVE,
            SettingsSection::Sync => icons::USERS,
            SettingsSection::About => icons::INFO,
        };
        let icon_col = if active {
            palette.accent
        } else {
            palette.fg_muted
        };
        nav = nav.push(
            button(
                container(
                    row![
                        icons::icon(icon_bytes, 16.0, icon_col),
                        text(section.label())
                            .size(13.5)
                            .font(if active { FONT_SEMIBOLD } else { FONT_MEDIUM })
                            .color(if active {
                                palette.accent
                            } else {
                                palette.fg_muted
                            }),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .height(Length::Fill)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .height(Length::Fixed(38.0))
            .padding([0, 12])
            .on_press(Message::SelectSettingsSection(section))
            .style(move |_, status| button::Style {
                background: Some(Background::Color(if active {
                    palette.selected
                } else if matches!(status, button::Status::Hovered) {
                    palette.hover
                } else {
                    Color::TRANSPARENT
                })),
                border: Border {
                    radius: 8.0.into(),
                    ..Border::default()
                },
                ..button::Style::default()
            }),
        );
    }

    let sidebar = container(modern_scrollable(nav, palette).height(Length::Fill))
        .width(Length::Fixed(SETTINGS_NAV_WIDTH))
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg_sidebar)),
            ..container::Style::default()
        });

    let panel: Element<'a, Message> = match app.active_settings_section {
        SettingsSection::Terminal => view_terminal_settings(app, palette),
        SettingsSection::Ai => view_ai_settings(app, palette),
        SettingsSection::Connection => view_connection_settings(app, palette),
        SettingsSection::Keychain => column![
            view_keychain_settings(app, palette),
            view_lock_settings(app, palette),
        ]
        .spacing(16)
        .into(),
        SettingsSection::Shortcuts => view_shortcuts_settings(palette),
        SettingsSection::Logs => view_logs_settings(app, palette),
        SettingsSection::Theme => view_theme_settings(app, palette),
        SettingsSection::Data => view_data_settings(app, palette),
        SettingsSection::Sync => view_sync_settings(app, palette),
        SettingsSection::About => view_about_settings(app, palette),
    };

    let page_header = column![
        text(app.active_settings_section.label())
            .size(24.0)
            .font(FONT_BOLD)
            .color(palette.fg),
        text(app.active_settings_section.subtitle())
            .size(13.5)
            .color(palette.fg_muted),
    ]
    .spacing(4);

    let centered_col = container(
        Column::new()
            .spacing(22)
            .width(Length::Fill)
            .max_width(720.0)
            .push(page_header)
            .push(panel)
            .push(space::vertical().height(Length::Fixed(16.0))),
    )
    .width(Length::Fill)
    .center_x(Length::Fill)
    .padding([32, 48]);

    let body = modern_scrollable(centered_col, palette)
        .width(Length::Fill)
        .height(Length::Fill);

    row![sidebar, v_divider(palette.border), body]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

pub(crate) fn section_card<'a>(
    palette: Palette,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    container(content)
        .width(Length::Fill)
        .padding(20)
        .style(card_style(palette))
        .into()
}

#[allow(clippy::too_many_arguments)]
fn path_picker_field<'a>(
    label: &'a str,
    required: bool,
    placeholder: &'a str,
    value: &'a str,
    browse_label: &'a str,
    palette: Palette,
    on_input: impl Fn(String) -> Message + 'a,
    on_browse: Message,
) -> Element<'a, Message> {
    let mut label_row = Row::new().spacing(3).align_y(Alignment::Center).push(
        text(label)
            .size(12.0)
            .font(FONT_MEDIUM)
            .color(palette.fg_muted),
    );
    if required {
        label_row = label_row.push(
            text("*")
                .size(12.0)
                .font(FONT_SEMIBOLD)
                .color(palette.accent),
        );
    }
    column![
        label_row,
        row![
            container(modern_input(placeholder, value, palette, false, on_input))
                .width(Length::Fill),
            ghost_btn(Some(icons::FOLDER), browse_label, palette, on_browse),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    ]
    .spacing(5)
    .width(Length::Fill)
    .into()
}

pub(crate) fn card_heading<'a>(title: &'a str, palette: Palette) -> Element<'a, Message> {
    text(title)
        .size(14.0)
        .font(FONT_SEMIBOLD)
        .color(palette.fg)
        .into()
}

fn view_theme_settings<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let preview_card = |title: &'static str,
                        desc: &'static str,
                        pref: ThemePreference,
                        icon_bytes: &'static [u8],
                        win_bg: Color,
                        side_bg: Color,
                        card_bg: Color|
     -> Element<'a, Message> {
        let selected = app.settings.theme == pref;
        let mockup = container(
            row![
                container(space::vertical().height(Length::Fixed(48.0)))
                    .width(Length::Fixed(30.0))
                    .style(move |_| container::Style {
                        background: Some(Background::Color(side_bg)),
                        border: Border {
                            radius: 5.0.into(),
                            ..Border::default()
                        },
                        ..container::Style::default()
                    }),
                container(
                    column![
                        container(space::horizontal())
                            .width(Length::Fill)
                            .height(Length::Fixed(12.0))
                            .style(move |_| container::Style {
                                background: Some(Background::Color(palette.primary_blue)),
                                border: Border {
                                    radius: 3.0.into(),
                                    ..Border::default()
                                },
                                ..container::Style::default()
                            }),
                        container(space::horizontal())
                            .width(Length::Fill)
                            .height(Length::Fill)
                            .style(move |_| container::Style {
                                background: Some(Background::Color(card_bg)),
                                border: Border {
                                    radius: 4.0.into(),
                                    ..Border::default()
                                },
                                ..container::Style::default()
                            }),
                    ]
                    .spacing(5),
                )
                .width(Length::Fill)
                .height(Length::Fixed(48.0)),
            ]
            .spacing(6),
        )
        .padding(8)
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(win_bg)),
            border: Border {
                color: palette.border,
                width: 1.0,
                radius: 8.0.into(),
            },
            ..container::Style::default()
        });

        button(
            column![
                mockup,
                row![
                    icons::icon(
                        icon_bytes,
                        15.0,
                        if selected {
                            palette.accent
                        } else {
                            palette.fg_muted
                        },
                    ),
                    text(title).size(13.5).font(FONT_SEMIBOLD).color(palette.fg),
                    space::horizontal(),
                    if selected {
                        icons::icon(icons::CHECK, 14.0, palette.accent)
                    } else {
                        space::horizontal().width(Length::Fixed(14.0)).into()
                    },
                ]
                .spacing(6)
                .align_y(Alignment::Center),
                text(desc).size(11.5).color(palette.fg_muted),
            ]
            .spacing(8),
        )
        .padding(12)
        .width(Length::FillPortion(1))
        .on_press(Message::SetThemePreference(pref))
        .style(move |_, status| button::Style {
            background: Some(Background::Color(if selected {
                palette.selected
            } else if matches!(status, button::Status::Hovered) {
                palette.hover
            } else {
                palette.bg_input
            })),
            border: Border {
                color: if selected {
                    palette.primary_blue
                } else {
                    palette.border
                },
                width: if selected { 2.0 } else { 1.0 },
                radius: 12.0.into(),
            },
            ..button::Style::default()
        })
        .into()
    };

    let appearance_card = section_card(
        palette,
        column![
            card_heading("Application Appearance", palette),
            row![
                preview_card(
                    "System",
                    "Follow OS theme automatically",
                    ThemePreference::Auto,
                    icons::LAPTOP,
                    Color::from_rgb8(0x1e, 0x24, 0x33),
                    Color::from_rgb8(0x2b, 0x32, 0x45),
                    Color::from_rgb8(0x36, 0x3e, 0x54),
                ),
                preview_card(
                    "Light",
                    "Crisp bright daylight theme",
                    ThemePreference::Light,
                    icons::SUN,
                    Color::from_rgb8(0xed, 0xf1, 0xf2),
                    Color::from_rgb8(0xe2, 0xe8, 0xf0),
                    Color::WHITE,
                ),
                preview_card(
                    "Dark",
                    "Deep contrast for low-light focus",
                    ThemePreference::Dark,
                    icons::MOON,
                    Color::from_rgb8(0x13, 0x16, 0x22),
                    Color::from_rgb8(0x18, 0x1c, 0x26),
                    Color::from_rgb8(0x23, 0x27, 0x38),
                ),
            ]
            .spacing(12)
            .width(Length::Fill),
        ]
        .spacing(12),
    );

    let default_palette_card = view_terminal_palette_card("Default Terminal Palette", app, palette);

    column![appearance_card, default_palette_card]
        .spacing(18)
        .width(Length::Fill)
        .into()
}

fn view_terminal_palette_card<'a>(
    heading: &'a str,
    app: &'a GemaApp,
    palette: Palette,
) -> Element<'a, Message> {
    let auto_selected = app
        .settings
        .terminal_theme
        .trim()
        .eq_ignore_ascii_case("auto");
    let resolved_global =
        resolve_terminal_theme(Some(&app.settings.terminal_theme), app.theme_mode);
    let mut palette_grid = Column::new().spacing(8).width(Length::Fill);
    let columns = if app.content_width() < 1000.0 { 2 } else { 3 };
    for chunk in TERMINAL_THEMES.chunks(columns) {
        let mut r = Row::new().spacing(8).width(Length::Fill);
        for t in chunk {
            let active = !auto_selected && resolved_global.id == t.id;
            let card_btn = button(
                column![
                    row![
                        fit_text(t.name)
                            .size(12.5)
                            .font(FONT_SEMIBOLD)
                            .color(t.foreground),
                        container(
                            text(if t.is_dark { "DARK" } else { "LIGHT" })
                                .size(9.5)
                                .font(FONT_BOLD)
                                .color(t.foreground),
                        )
                        .padding([2, 5])
                        .style(move |_| container::Style {
                            background: Some(Background::Color(Color::from_rgba(
                                1.0, 1.0, 1.0, 0.12
                            ))),
                            border: Border {
                                radius: 4.0.into(),
                                ..Border::default()
                            },
                            ..container::Style::default()
                        }),
                        if active {
                            icons::icon(icons::CHECK, 13.0, palette.primary_blue)
                        } else {
                            space::horizontal().width(Length::Fixed(13.0)).into()
                        },
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                    row![
                        swatch_dot(t.ansi[1]),
                        swatch_dot(t.ansi[2]),
                        swatch_dot(t.ansi[3]),
                        swatch_dot(t.ansi[4]),
                        swatch_dot(t.ansi[5]),
                        swatch_dot(t.ansi[6]),
                    ]
                    .spacing(5),
                ]
                .spacing(8),
            )
            .padding([11, 13])
            .width(Length::FillPortion(1))
            .on_press(Message::SetTerminalTheme(t.id.to_string()))
            .style(move |_, status| button::Style {
                background: Some(Background::Color(t.background)),
                border: Border {
                    color: if active {
                        palette.primary_blue
                    } else if matches!(status, button::Status::Hovered) {
                        palette.input_border_hover
                    } else {
                        palette.border
                    },
                    width: if active { 2.0 } else { 1.0 },
                    radius: 10.0.into(),
                },
                ..button::Style::default()
            });
            r = r.push(card_btn);
        }
        for _ in chunk.len()..columns {
            r = r.push(space::horizontal().width(Length::FillPortion(1)));
        }
        palette_grid = palette_grid.push(r);
    }

    section_card(
        palette,
        column![
            row![
                card_heading(heading, palette),
                space::horizontal(),
                pill_btn(
                    None,
                    "Auto (Follow UI)",
                    if auto_selected {
                        palette.primary_blue
                    } else {
                        palette.bg_input
                    },
                    if auto_selected {
                        palette.primary_btn_hover
                    } else {
                        palette.hover
                    },
                    if auto_selected {
                        Color::WHITE
                    } else {
                        palette.fg
                    },
                    palette.border,
                    Message::SetTerminalTheme("auto".to_string()),
                ),
            ]
            .align_y(Alignment::Center),
            palette_grid,
        ]
        .spacing(12),
    )
}

fn view_terminal_settings<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let preview = resolve_terminal_theme(Some(&app.settings.terminal_theme), app.theme_mode);
    let font_size = app.settings.terminal_font_size.clamp(10, 24) as f32;
    let terminal_font = app.terminal_font.regular();

    let dot = |color: Color| {
        container(space::horizontal())
            .width(Length::Fixed(10.0))
            .height(Length::Fixed(10.0))
            .style(move |_| container::Style {
                background: Some(Background::Color(color)),
                border: Border {
                    radius: 5.0.into(),
                    ..Border::default()
                },
                ..container::Style::default()
            })
    };

    let cursor_glyph: Element<'a, Message> = match app.settings.cursor_style {
        CursorStylePref::Block => container(space::horizontal())
            .width(Length::Fixed(8.0))
            .height(Length::Fixed(font_size))
            .style(move |_| container::Style {
                background: Some(Background::Color(preview.ansi[4])),
                ..container::Style::default()
            })
            .into(),
        CursorStylePref::Bar => container(space::horizontal())
            .width(Length::Fixed(2.0))
            .height(Length::Fixed(font_size))
            .style(move |_| container::Style {
                background: Some(Background::Color(preview.ansi[4])),
                ..container::Style::default()
            })
            .into(),
        CursorStylePref::Underline => container(
            container(space::horizontal())
                .width(Length::Fixed(8.0))
                .height(Length::Fixed(2.0))
                .style(move |_| container::Style {
                    background: Some(Background::Color(preview.ansi[4])),
                    ..container::Style::default()
                }),
        )
        .height(Length::Fixed(font_size))
        .align_y(Alignment::End)
        .into(),
    };

    let live_preview = container(
        column![
            row![
                dot(preview.ansi[1]),
                dot(preview.ansi[3]),
                dot(preview.ansi[2]),
                text(format!(
                    "preview — {} {}px",
                    app.terminal_font.name(),
                    app.settings.terminal_font_size
                ))
                .size(11.0)
                .color(preview.ansi[8]),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
            rich_text::<(), Message, iced::Theme, iced::Renderer>([
                span::<(), Font>("user@gema").color(preview.ansi[2]),
                span::<(), Font>(":").color(preview.foreground),
                span::<(), Font>("~/project").color(preview.ansi[4]),
                span::<(), Font>("$ ls -la").color(preview.foreground),
            ])
            .font(terminal_font)
            .size(font_size),
            text("drwxr-xr-x  4 user team 4096 Oct 30 12:00 .")
                .font(terminal_font)
                .size(font_size)
                .color(preview.ansi[8]),
            rich_text::<(), Message, iced::Theme, iced::Renderer>([
                span::<(), Font>("drwxr-xr-x").color(preview.ansi[6]),
                span::<(), Font>("  2 user team 4096 ").color(preview.foreground),
                span::<(), Font>("src/").color(preview.ansi[3]),
            ])
            .font(terminal_font)
            .size(font_size),
            rich_text::<(), Message, iced::Theme, iced::Renderer>([
                span::<(), Font>("-rw-r--r--").color(preview.ansi[5]),
                span::<(), Font>("  1 user team  256 README.md").color(preview.foreground),
            ])
            .font(terminal_font)
            .size(font_size),
            row![
                rich_text::<(), Message, iced::Theme, iced::Renderer>([
                    span::<(), Font>("user@gema").color(preview.ansi[2]),
                    span::<(), Font>(":").color(preview.foreground),
                    span::<(), Font>("~/project").color(preview.ansi[4]),
                    span::<(), Font>("$ ").color(preview.foreground),
                ])
                .font(terminal_font)
                .size(font_size),
                cursor_glyph,
            ]
            .spacing(2)
            .align_y(Alignment::Center),
        ]
        .spacing(4),
    )
    .width(Length::Fill)
    .padding([16, 20])
    .style(move |_| container::Style {
        background: Some(Background::Color(preview.background)),
        border: Border {
            width: 1.0,
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.1),
            radius: 12.0.into(),
        },
        shadow: palette.shadow_card(),
        ..container::Style::default()
    });

    // Card 1: Typography & Font
    let presets: Vec<_> = available_presets()
        .iter()
        .copied()
        .map(FontPresetOption)
        .collect();
    let selected_preset = presets
        .iter()
        .copied()
        .find(|preset| preset.0 == app.terminal_font.name());
    let lh_seg = segmented_control(
        palette,
        vec![
            (
                "1",
                None,
                (app.settings.terminal_line_height - 1.0).abs() < 0.05,
                Message::SetTerminalLineHeight(1.0),
            ),
            (
                "1.1",
                None,
                (app.settings.terminal_line_height - 1.1).abs() < 0.05,
                Message::SetTerminalLineHeight(1.1),
            ),
            (
                "1.2",
                None,
                (app.settings.terminal_line_height - 1.2).abs() < 0.05,
                Message::SetTerminalLineHeight(1.2),
            ),
            (
                "1.3",
                None,
                (app.settings.terminal_line_height - 1.3).abs() < 0.05,
                Message::SetTerminalLineHeight(1.3),
            ),
            (
                "1.5",
                None,
                (app.settings.terminal_line_height - 1.5).abs() < 0.05,
                Message::SetTerminalLineHeight(1.5),
            ),
        ],
    );

    let typography_card = section_card(
        palette,
        column![
            card_heading("Typography & Font", palette),
            modern_dropdown("Font preset", presets, selected_preset, palette, |opt| {
                Message::SetTerminalFontPreset(format!("{}, monospace", opt.0))
            },),
            modern_field(
                "Font family",
                false,
                "JetBrains Mono, Menlo, Consolas, monospace",
                &app.data_draft.font_family_input,
                palette,
                false,
                Message::SettingsFontFamilyInput,
            ),
            row![
                column![
                    text("Font size")
                        .size(13.5)
                        .font(FONT_MEDIUM)
                        .color(palette.fg),
                    text(format!(
                        "{} px (between 10 and 26)",
                        app.settings.terminal_font_size
                    ))
                    .size(12.0)
                    .color(palette.fg_muted),
                ]
                .spacing(2)
                .width(Length::Fill),
                row![
                    pill_btn(
                        None,
                        "-",
                        palette.bg_input,
                        palette.hover,
                        palette.fg,
                        palette.border,
                        Message::AdjustFontSize(-1),
                    ),
                    text(format!("{} px", app.settings.terminal_font_size))
                        .size(13.0)
                        .font(FONT_SEMIBOLD)
                        .color(palette.fg),
                    pill_btn(
                        None,
                        "+",
                        palette.bg_input,
                        palette.hover,
                        palette.fg,
                        palette.border,
                        Message::AdjustFontSize(1),
                    ),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .align_y(Alignment::Center),
            row![
                column![
                    text("Line height")
                        .size(13.5)
                        .font(FONT_MEDIUM)
                        .color(palette.fg),
                    text("Vertical spacing between terminal text lines")
                        .size(12.0)
                        .color(palette.fg_muted),
                ]
                .spacing(2)
                .width(Length::Fill),
                lh_seg,
            ]
            .align_y(Alignment::Center),
        ]
        .spacing(14),
    );

    // Card 2: Cursor & Display
    let cursor_seg = segmented_control(
        palette,
        vec![
            (
                "Block",
                None,
                app.settings.cursor_style == CursorStylePref::Block,
                Message::SetCursorStyle(CursorStylePref::Block),
            ),
            (
                "Bar",
                None,
                app.settings.cursor_style == CursorStylePref::Bar,
                Message::SetCursorStyle(CursorStylePref::Bar),
            ),
            (
                "Underline",
                None,
                app.settings.cursor_style == CursorStylePref::Underline,
                Message::SetCursorStyle(CursorStylePref::Underline),
            ),
        ],
    );
    let cursor_card = section_card(
        palette,
        column![
            card_heading("Cursor & Display", palette),
            row![
                column![
                    text("Cursor style")
                        .size(13.5)
                        .font(FONT_MEDIUM)
                        .color(palette.fg),
                    text("Shape of the active cursor in terminal sessions")
                        .size(12.0)
                        .color(palette.fg_muted),
                ]
                .spacing(2)
                .width(Length::Fill),
                cursor_seg,
            ]
            .align_y(Alignment::Center),
            toggle_row(
                palette,
                "Blinking cursor",
                Some("Pulse the terminal cursor when focused"),
                app.settings.cursor_blink,
                Message::SetCursorBlink,
            ),
        ]
        .spacing(14),
    );

    // Card 3: Color Themes
    let palette_card = view_terminal_palette_card("Terminal Color Themes", app, palette);

    // Card 4: Terminal Behavior
    let history_count = app.settings.command_history.len();
    let behavior_card = section_card(
        palette,
        column![
            card_heading("Terminal Behavior", palette),
            modern_field(
                "Scrollback lines (500 - 100000)",
                false,
                "10000",
                &app.data_draft.scrollback_input,
                palette,
                false,
                Message::SettingsScrollbackInput,
            ),
            toggle_row(
                palette,
                "Copy on select",
                Some("Automatically copy highlighted text to the system clipboard"),
                app.settings.copy_on_select,
                Message::SetCopyOnSelect,
            ),
            toggle_row(
                palette,
                "Visual bell",
                Some("Flash alerts when a terminal bell character is received"),
                app.settings.bell,
                Message::SetBell,
            ),
            toggle_row(
                palette,
                "Reconnect automatically",
                Some("Try again when a connection is lost, for about half an hour"),
                app.settings.auto_reconnect,
                Message::SetAutoReconnect,
            ),
            toggle_row(
                palette,
                "Reopen tabs from last time",
                Some("They connect when you open them. Programs that ran there are not restarted"),
                app.settings.restore_tabs,
                Message::SetRestoreTabs,
            ),
            toggle_row(
                palette,
                "Tell when a long command ends",
                Some("Only for terminals that are not in view, after 10 seconds or more"),
                app.settings.notify_commands,
                Message::SetNotifyCommands,
            ),
            toggle_row(
                palette,
                "Terminal autocomplete",
                Some("Show interactive CLI command, snippet, and history suggestions while typing"),
                app.settings.terminal_autocomplete,
                Message::SetTerminalAutocomplete,
            ),
            toggle_row(
                palette,
                "Save command history",
                Some("Record executed commands locally (skips alt-screen & secret prompts)"),
                app.settings.save_command_history,
                Message::SetSaveCommandHistory,
            ),
            h_divider(palette.border),
            row![
                column![
                    text("Clear command history")
                        .size(13.5)
                        .font(FONT_MEDIUM)
                        .color(palette.fg),
                    text(if history_count > 0 {
                        format!(
                            "{history_count} command{} saved in local history",
                            if history_count == 1 { "" } else { "s" }
                        )
                    } else {
                        "No commands stored in history".to_string()
                    })
                    .size(12.0)
                    .color(palette.fg_muted),
                ]
                .spacing(2)
                .width(Length::Fill),
                pill_btn(
                    Some(icons::TRASH),
                    "Clear command history",
                    palette.danger_bg,
                    palette.hover,
                    palette.danger,
                    palette.danger,
                    Message::ClearCommandHistory,
                ),
            ]
            .align_y(Alignment::Center),
            row![
                space::horizontal(),
                pill_btn(
                    None,
                    "Save terminal settings",
                    palette.primary_blue,
                    palette.primary_btn_hover,
                    Color::WHITE,
                    Color::TRANSPARENT,
                    Message::CommitTerminalSettings,
                ),
            ],
        ]
        .spacing(14),
    );

    column![
        live_preview,
        typography_card,
        cursor_card,
        palette_card,
        behavior_card
    ]
    .spacing(18)
    .width(Length::Fill)
    .into()
}

fn swatch_dot<'a>(color: Color) -> Element<'a, Message> {
    container(space::horizontal().width(Length::Fixed(11.0)))
        .width(Length::Fixed(11.0))
        .height(Length::Fixed(11.0))
        .style(move |_| container::Style {
            background: Some(Background::Color(color)),
            border: Border {
                width: 1.0,
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.25),
                radius: 6.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn view_connection_settings<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    section_card(
        palette,
        column![
            card_heading("Network & Timeouts", palette),
            modern_field(
                "Keepalive interval (seconds)",
                false,
                "30",
                &app.data_draft.keepalive_input,
                palette,
                false,
                Message::SettingsKeepaliveInput,
            ),
            text("Seconds between keepalive packets; 0 turns keepalive off.")
                .size(12.0)
                .color(palette.fg_muted),
            modern_field(
                "Connection timeout (seconds)",
                false,
                "20",
                &app.data_draft.timeout_input,
                palette,
                false,
                Message::SettingsTimeoutInput,
            ),
            toggle_row(
                palette,
                "Confirm before quitting with active sessions",
                Some("Ask before closing Gema Terminal while SSH or local sessions are running"),
                app.data_draft.confirm_before_quit,
                Message::SetConfirmBeforeQuit,
            ),
            row![
                space::horizontal(),
                pill_btn(
                    None,
                    "Save connection settings",
                    palette.primary_blue,
                    palette.primary_btn_hover,
                    Color::WHITE,
                    Color::TRANSPARENT,
                    Message::CommitTerminalSettings,
                ),
            ],
        ]
        .spacing(12),
    )
}

fn view_keychain_settings<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let available = app.secrets_available;
    let banner_bg = if available {
        Color::from_rgba(0.06, 0.73, 0.51, 0.10)
    } else {
        palette.danger_bg
    };
    let banner_border = if available {
        Color::from_rgba(0.06, 0.73, 0.51, 0.30)
    } else {
        palette.danger
    };
    let status_banner = container(
        row![
            icons::icon(
                icons::SHIELD_CHECK,
                22.0,
                if available { palette.ok } else { palette.danger },
            ),
            column![
                text(if available {
                    "OS Keychain Active & Encrypted"
                } else {
                    "OS Keychain Unavailable"
                })
                .size(14.0)
                .font(FONT_SEMIBOLD)
                .color(palette.fg),
                text(if available {
                    "Passwords, SSH key passphrases, AI keys, and sync tokens are encrypted in your operating system keychain and wrapped in zeroize::Zeroizing in memory."
                } else {
                    "The OS keychain is unavailable on this machine. Gema Terminal will prompt at connect time and never stores secrets in plaintext."
                })
                .size(12.5)
                .color(palette.fg_muted),
            ]
            .spacing(3),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
    )
    .padding(14)
    .width(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(banner_bg)),
        border: Border {
            width: 1.0,
            color: banner_border,
            radius: 10.0.into(),
        },
        ..container::Style::default()
    });

    section_card(
        palette,
        column![
            card_heading("Security & Encryption", palette),
            status_banner,
            path_picker_field(
                "Default folder for key import",
                false,
                "~/.ssh",
                &app.data_draft.key_import_dir_input,
                "Browse…",
                palette,
                Message::SettingsKeyImportDirInput,
                Message::BrowseKeyImportDir,
            ),
            text("Directory suggested when browsing for private key files.")
                .size(12.0)
                .color(palette.fg_muted),
            ends_row(
                row![
                    ghost_btn(
                        Some(icons::KEY),
                        "Manage Keychain",
                        palette,
                        Message::SelectSection(VaultSection::Keychain),
                    ),
                    ghost_btn(
                        Some(icons::FINGERPRINT),
                        "Inspect Known Hosts",
                        palette,
                        Message::SelectSection(VaultSection::KnownHosts),
                    ),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                pill_btn(
                    None,
                    "Save keychain settings",
                    palette.primary_blue,
                    palette.primary_btn_hover,
                    Color::WHITE,
                    Color::TRANSPARENT,
                    Message::CommitTerminalSettings,
                ),
                10.0,
            ),
        ]
        .spacing(14),
    )
}

fn view_logs_settings<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let card_rec = section_card(
        palette,
        column![
            card_heading("Session Recording", palette),
            toggle_row(
                palette,
                "Enable session logging",
                Some("Automatically record SSH, Telnet, Serial, Mosh, and local sessions (0700/0600)"),
                app.settings.log_sessions,
                Message::SetLogSessions,
            ),
        ]
        .spacing(12),
    );

    let card_retention = section_card(
        palette,
        column![
            card_heading("Log Retention & Storage Caps", palette),
            modern_field(
                "Log retention period (days)",
                false,
                "30",
                &app.data_draft.log_retention_input,
                palette,
                false,
                Message::SettingsLogRetentionInput,
            ),
            text("Automatically cleans up unsaved logs older than this threshold. Bookmarked logs are preserved.")
                .size(12.0)
                .color(palette.fg_muted),
            modern_field(
                "Max file size per session (MB)",
                false,
                "10",
                &app.data_draft.max_log_size_input,
                palette,
                false,
                Message::SettingsMaxLogSizeInput,
            ),
            row![
                space::horizontal(),
                pill_btn(
                    None,
                    "Save retention settings",
                    palette.primary_blue,
                    palette.primary_btn_hover,
                    Color::WHITE,
                    Color::TRANSPARENT,
                    Message::CommitTerminalSettings,
                ),
            ],
        ]
        .spacing(12),
    );

    let logs_path_str = app.logs_dir.to_string_lossy().to_string();
    let card_storage = section_card(
        palette,
        column![
            card_heading("Storage Maintenance", palette),
            container(
                column![
                    text("Session Log Directory (0700)")
                        .size(11.5)
                        .color(palette.fg_muted),
                    text(logs_path_str)
                        .size(12.0)
                        .font(Font::MONOSPACE)
                        .color(palette.fg),
                    text(format!("{} recorded sessions", app.session_logs.len()))
                        .size(11.5)
                        .color(palette.fg_muted),
                ]
                .spacing(3),
            )
            .padding(12)
            .width(Length::Fill)
            .style(field_card_style(palette)),
            row![
                ghost_btn(
                    Some(icons::HISTORY),
                    "Prune expired logs now",
                    palette,
                    Message::LogsPruneOld,
                ),
                pill_btn(
                    Some(icons::TRASH),
                    "Clear unsaved logs",
                    palette.danger_bg,
                    palette.hover,
                    palette.danger,
                    palette.danger,
                    Message::LogsClearUnsaved,
                ),
                space::horizontal(),
                ghost_btn(
                    None,
                    "Open Session Logs",
                    palette,
                    Message::SelectSection(VaultSection::Logs),
                ),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        ]
        .spacing(12),
    );

    column![card_rec, card_retention, card_storage]
        .spacing(18)
        .width(Length::Fill)
        .into()
}

fn view_shortcuts_settings<'a>(palette: Palette) -> Element<'a, Message> {
    let header = container(
        row![
            text("ACTION")
                .size(11.5)
                .font(FONT_SEMIBOLD)
                .color(palette.fg_muted)
                .width(Length::Fill),
            text("SHORTCUT")
                .size(11.5)
                .font(FONT_SEMIBOLD)
                .color(palette.fg_muted),
        ]
        .align_y(Alignment::Center),
    )
    .padding([11, 16])
    .width(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_input)),
        ..container::Style::default()
    });

    let mut table = Column::new().width(Length::Fill).push(header);
    for (action, hint) in LISTED_SHORTCUTS {
        let keys = shortcut_hint(hint, cfg!(target_os = "macos"));
        let kbd_pill = container(
            text(keys)
                .size(12.0)
                .font(Font::MONOSPACE)
                .color(palette.fg),
        )
        .padding([4, 9])
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg_input)),
            border: Border {
                color: palette.border,
                width: 1.0,
                radius: 6.0.into(),
            },
            ..container::Style::default()
        });

        table = table.push(h_divider(palette.border)).push(
            container(
                row![
                    text(action)
                        .size(13.5)
                        .font(FONT_MEDIUM)
                        .color(palette.fg)
                        .width(Length::Fill),
                    kbd_pill,
                ]
                .align_y(Alignment::Center),
            )
            .padding([11, 16])
            .width(Length::Fill),
        );
    }

    container(table)
        .width(Length::Fill)
        .clip(true)
        .style(card_style(palette))
        .into()
}

fn view_about_settings<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let hero_card = section_card(
        palette,
        column![
            row![
                container(icons::icon(icons::TERMINAL_PROMPT, 26.0, Color::WHITE))
                    .width(Length::Fixed(52.0))
                    .height(Length::Fixed(52.0))
                    .center_x(52.0)
                    .center_y(52.0)
                    .style(move |_| container::Style {
                        background: Some(Background::Color(palette.primary_blue)),
                        border: Border {
                            radius: 13.0.into(),
                            ..Border::default()
                        },
                        ..container::Style::default()
                    }),
                column![
                    text("Gema Terminal")
                        .size(20.0)
                        .font(FONT_BOLD)
                        .color(palette.fg),
                    container(
                        text(VERSION_LABEL)
                            .size(11.5)
                            .font(FONT_SEMIBOLD)
                            .color(palette.accent),
                    )
                    .padding([2, 8])
                    .style(move |_| container::Style {
                        background: Some(Background::Color(palette.selected)),
                        border: Border {
                            radius: 6.0.into(),
                            ..Border::default()
                        },
                        ..container::Style::default()
                    }),
                ]
                .spacing(4),
            ]
            .spacing(14)
            .align_y(Alignment::Center),
            text("A fast, native Rust desktop SSH and multi-protocol terminal client. Hosts, SFTP, port forwarding, snippets and notes in one place, with optional end-to-end encrypted sync to your self-hosted team server.")
                .size(13.0)
                .color(palette.fg_muted),
            text("Includes the fonts Open Sans (© The Open Sans Project Authors) and Noto Sans Mono (© The Noto Project Authors) under the SIL Open Font License 1.1, openfontlicense.org.")
                .size(11.5)
                .color(palette.fg_muted),
            row![
                ghost_btn(
                    Some(icons::COPY),
                    "Copy system info",
                    palette,
                    Message::CopySystemInfo,
                ),
            ]
            .spacing(10),
        ]
        .spacing(14),
    );

    let status_pill = |label: &'static str, ok: bool| {
        container(text(label).size(11.5).font(FONT_SEMIBOLD).color(if ok {
            palette.ok
        } else {
            palette.warn
        }))
        .padding([3, 10])
        .style(move |_| container::Style {
            background: Some(Background::Color(if ok {
                Color::from_rgba(0.06, 0.73, 0.51, 0.14)
            } else {
                Color::from_rgba(0.96, 0.62, 0.04, 0.14)
            })),
            border: Border {
                radius: 12.0.into(),
                ..Border::default()
            },
            ..container::Style::default()
        })
    };

    let team_connected = app.team_config.is_some();
    let status_card = section_card(
        palette,
        column![
            card_heading("Status", palette),
            row![
                column![
                    text("OS Keychain")
                        .size(13.5)
                        .font(FONT_MEDIUM)
                        .color(palette.fg),
                    text(if app.secrets_available {
                        "Saved passwords, keys and passphrases are encrypted with your OS keychain."
                    } else {
                        "Prompts at connect time instead of storing plaintext credentials."
                    })
                    .size(12.0)
                    .color(palette.fg_muted),
                ]
                .spacing(2)
                .width(Length::Fill),
                status_pill(
                    if app.secrets_available {
                        "Active"
                    } else {
                        "Unavailable"
                    },
                    app.secrets_available,
                ),
            ]
            .align_y(Alignment::Center),
            h_divider(palette.border),
            row![
                column![
                    text("Team Sync")
                        .size(13.5)
                        .font(FONT_MEDIUM)
                        .color(palette.fg),
                    text(if let Some(ref cfg) = app.team_config {
                        format!("Connected to {} as {}", cfg.server_url, cfg.email)
                    } else {
                        "Local-only Vault mode (zero background telemetry).".to_string()
                    })
                    .size(12.0)
                    .color(palette.fg_muted),
                ]
                .spacing(2)
                .width(Length::Fill),
                status_pill(
                    if team_connected {
                        "Connected"
                    } else {
                        "Offline"
                    },
                    team_connected,
                ),
            ]
            .align_y(Alignment::Center),
        ]
        .spacing(12),
    );

    let data_dir = resolve_data_dir().to_string_lossy().to_string();
    let detail_row = |k: &'static str, v: String| {
        row![
            text(k)
                .size(13.0)
                .color(palette.fg_muted)
                .width(Length::FillPortion(2)),
            text(v)
                .size(12.5)
                .font(Font::MONOSPACE)
                .color(palette.fg)
                .width(Length::FillPortion(5)),
        ]
        .align_y(Alignment::Center)
    };
    let details_card = section_card(
        palette,
        column![
            card_heading("Runtime Environment", palette),
            detail_row(
                "Platform",
                format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH),
            ),
            h_divider(palette.border),
            detail_row(
                "Renderer",
                "Iced 0.14 (wgpu) + alacritty_terminal 0.26".to_string()
            ),
            h_divider(palette.border),
            detail_row("Data folder", data_dir),
        ]
        .spacing(10),
    );

    let footnote = text(
        "Built with zero Electron/Chromium runtime and zero analytics or background telemetry.",
    )
    .size(12.0)
    .color(palette.fg_muted);

    let update_card = crate::updates::view_card(app, palette);
    column![hero_card, update_card, status_card, details_card, footnote]
        .spacing(18)
        .width(Length::Fill)
        .into()
}

fn view_backup_card<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let send = Message::Backup;
    let backups = &app.backups;
    let mut card = Column::new()
        .spacing(12)
        .push(card_heading("AUTOMATIC BACKUPS", palette))
        .push(toggle_row(
            palette,
            "Back up the vault once a day",
            Some("When something changed. The last 10 are kept on this computer, without passwords, private keys and settings."),
            app.settings.auto_backup,
            move |on| send(BackupMessage::Enabled(on)),
        ));
    for file in &backups.files {
        let asks = backups.asks_restore.as_ref() == Some(&file.path);
        let label = column![
            text(file.label()).size(13.0).color(palette.fg),
            text(format!("{} KB", file.bytes.div_ceil(1024)))
                .size(11.5)
                .color(palette.fg_muted),
        ]
        .width(Length::Fill);
        let buttons = if asks {
            row![
                ghost_btn(
                    None,
                    "Cancel",
                    palette,
                    send(BackupMessage::AskRestore(None))
                ),
                pill_btn(
                    None,
                    "Restore now",
                    palette.primary_blue,
                    palette.primary_btn_hover,
                    Color::WHITE,
                    Color::TRANSPARENT,
                    send(BackupMessage::Restore(file.path.clone())),
                ),
            ]
        } else {
            row![ghost_btn(
                None,
                "Restore",
                palette,
                send(BackupMessage::AskRestore(Some(file.path.clone()))),
            )]
        };
        card = card.push(h_divider(palette.border)).push(
            row![label, buttons.spacing(8)]
                .spacing(10)
                .align_y(Alignment::Center),
        );
        if asks {
            card = card.push(
                text("Entries from this backup come back and replace the same entries of today. Newer entries stay. Hosts that were deleted come back without their password, and deleted keys have to be added again. The vault of today is backed up first.")
                    .size(12.5)
                    .color(palette.fg_muted),
            );
        }
    }
    let label = if backups.busy {
        "One moment…"
    } else {
        "Back up now"
    };
    card = card.push(row![ghost_btn(
        None,
        label,
        palette,
        send(BackupMessage::Now)
    )]);
    section_card(palette, card)
}

fn view_data_settings<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let mut export_col = Column::new()
        .spacing(12)
        .push(card_heading("EXPORT DATA", palette))
        .push(
            text("Save hosts, groups, keys, identities, known hosts, and settings to a Gema Vault backup file (.gema.json, 0600).")
                .size(13.0)
                .color(palette.fg_muted),
        )
        .push(path_picker_field(
            "Destination file path",
            true,
            "~/gema-backup.gema.json",
            &app.data_draft.export_path,
            "Browse…",
            palette,
            Message::DataExportPath,
            Message::BrowseDataExportPath,
        ))
        .push(toggle_row(
            palette,
            "Include passwords and keys",
            Some("Encrypt secrets with scrypt + AES-256-GCM"),
            app.data_draft.export_include_secrets,
            Message::DataExportIncludeSecrets,
        ));

    if app.data_draft.export_include_secrets {
        export_col = export_col
            .push(modern_field(
                "Export password (minimum 8 characters)",
                true,
                "Needed to import the file later",
                &app.data_draft.export_password,
                palette,
                true,
                Message::DataExportPassword,
            ))
            .push(modern_field(
                "Confirm password",
                true,
                "Re-enter archive password",
                &app.data_draft.export_confirm,
                palette,
                true,
                Message::DataExportConfirm,
            ));
    }

    export_col = export_col.push(row![pill_btn(
        None,
        "Export Backup",
        palette.primary_blue,
        palette.primary_btn_hover,
        Color::WHITE,
        Color::TRANSPARENT,
        Message::RunExportLintasJson,
    ),]);

    let export_card = section_card(palette, export_col);

    let import_card = section_card(
        palette,
        column![
            card_heading("IMPORT DATA", palette),
            text("Restore or merge a Gema Vault backup (.gema.json / .json), or read hosts and keys from ~/.ssh/config and ~/.ssh/known_hosts. A backup without passwords removes the saved passwords of the entries in it.")
                .size(13.0)
                .color(palette.fg_muted),
            path_picker_field(
                "Backup file path",
                true,
                "~/gema-backup.gema.json",
                &app.data_draft.import_path,
                "Browse…",
                palette,
                Message::DataImportPath,
                Message::BrowseDataImportPath,
            ),
            modern_field(
                "Archive password (optional for plain export)",
                false,
                "Enter archive password",
                &app.data_draft.import_password,
                palette,
                true,
                Message::DataImportPassword,
            ),
            row![
                ghost_btn(
                    None,
                    "Import Backup",
                    palette,
                    Message::RunImportLintasJson,
                ),
                ghost_btn(
                    None,
                    "Import from ~/.ssh",
                    palette,
                    Message::RunImportSshDir,
                ),
            ]
            .spacing(10),
        ]
        .spacing(12),
    );

    let cloud_provider_picker = modern_dropdown(
        "Inventory Provider",
        CloudProvider::ALL.to_vec(),
        Some(app.cloud_import.provider),
        palette,
        Message::CloudImportProviderChanged,
    );
    let cloud_path = path_picker_field(
        "Inventory / JSON export file path",
        true,
        app.cloud_import.provider.default_file_hint(),
        &app.cloud_import.file_path,
        "Browse…",
        palette,
        Message::CloudImportPathChanged,
        Message::BrowseCloudImportPath,
    );
    let mut cloud_col = Column::new()
        .spacing(12)
        .push(card_heading("CLOUD & ANSIBLE INVENTORY IMPORT", palette))
        .push(
            text("Import hosts and groups into the active Vault from Ansible, AWS EC2, DigitalOcean, or GCP Compute.")
                .size(13.0)
                .color(palette.fg_muted),
        )
        .push(cloud_provider_picker)
        .push(cloud_path)
        .push(pill_btn(
            None,
            if app.cloud_import.busy {
                "Importing…"
            } else {
                "Import Inventory File"
            },
            palette.primary_blue,
            palette.primary_btn_hover,
            Color::WHITE,
            Color::TRANSPARENT,
            Message::RunCloudFileImport,
        ));

    if matches!(
        app.cloud_import.provider,
        CloudProvider::DigitalOcean | CloudProvider::Gcp
    ) {
        cloud_col = cloud_col
            .push(
                text("OPTIONAL LIVE HTTPS API FETCH (Bearer token kept in memory only)")
                    .size(11.0)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg_muted),
            )
            .push(modern_field(
                "Bearer API Token",
                false,
                "Cleared automatically after import; never stored in SQLite",
                &app.cloud_import.api_token,
                palette,
                true,
                Message::CloudImportTokenChanged,
            ));
        if app.cloud_import.provider == CloudProvider::Gcp {
            cloud_col = cloud_col
                .push(modern_field(
                    "GCP Project ID",
                    true,
                    "e.g. my-prod-project",
                    &app.cloud_import.gcp_project,
                    palette,
                    false,
                    Message::CloudImportProjectChanged,
                ))
                .push(modern_field(
                    "GCP Zone",
                    true,
                    "e.g. asia-southeast2-a",
                    &app.cloud_import.gcp_zone,
                    palette,
                    false,
                    Message::CloudImportZoneChanged,
                ));
        }
        cloud_col = cloud_col.push(ghost_btn(
            None,
            if app.cloud_import.busy {
                "Fetching…"
            } else {
                "Fetch & Import via HTTPS API"
            },
            palette,
            Message::RunCloudApiImport,
        ));
    }

    if let Some((ok, msg)) = &app.cloud_import.status {
        cloud_col = cloud_col.push(text(msg.as_str()).size(12.5).color(if *ok {
            palette.ok
        } else {
            palette.danger
        }));
    }

    let cloud_card = section_card(palette, cloud_col);

    column![
        view_backup_card(app, palette),
        export_card,
        import_card,
        cloud_card
    ]
    .spacing(18)
    .width(Length::Fill)
    .into()
}

fn view_ai_settings<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let provider_opts: Vec<AiProviderOption> = AiProvider::ALL
        .into_iter()
        .map(|provider| AiProviderOption {
            provider,
            label: provider.label().to_string(),
        })
        .collect();
    let selected_provider = provider_opts
        .iter()
        .find(|o| o.provider == app.ai_draft.provider)
        .cloned();
    let provider_picker = modern_dropdown(
        "AI Provider",
        provider_opts,
        selected_provider,
        palette,
        |o| Message::AiProviderChanged(o.provider),
    );

    let key_placeholder = if app.ai_draft.has_saved_key {
        "Saved securely in OS Keychain — enter new key to replace"
    } else if app.ai_draft.provider.requires_api_key() {
        "Enter API key (stored in OS Keychain only)"
    } else {
        "Optional API key"
    };

    let mut provider_col = Column::new()
        .spacing(14)
        .push(card_heading("Provider & Model", palette))
        .push(provider_picker)
        .push(modern_field(
            "Endpoint Base URL",
            true,
            app.ai_draft.provider.default_base_url(),
            &app.ai_draft.base_url,
            palette,
            false,
            Message::AiBaseUrlChanged,
        ))
        .push(modern_field(
            "Model Name",
            true,
            app.ai_draft.provider.default_model(),
            &app.ai_draft.model,
            palette,
            false,
            Message::AiModelChanged,
        ))
        .push(modern_field(
            "API Key (OS Keychain only — never written to SQLite)",
            app.ai_draft.provider.requires_api_key() && !app.ai_draft.has_saved_key,
            key_placeholder,
            &app.ai_draft.api_key_input,
            palette,
            true,
            Message::AiApiKeyInputChanged,
        ))
        .push(modern_field(
            "Temperature (0.0 - 2.0)",
            false,
            "0.4",
            &app.ai_draft.temperature_input,
            palette,
            false,
            Message::AiTemperatureChanged,
        ));

    let mut btn_row = Row::new()
        .spacing(10)
        .align_y(Alignment::Center)
        .push(pill_btn(
            None,
            "Save AI Settings",
            palette.primary_blue,
            palette.primary_btn_hover,
            Color::WHITE,
            Color::TRANSPARENT,
            Message::SaveAiSettings,
        ))
        .push(ghost_btn(
            None,
            if app.ai_draft.testing {
                "Testing…"
            } else {
                "Test Connection"
            },
            palette,
            Message::TestAiConnection,
        ));
    if app.ai_draft.has_saved_key {
        btn_row = btn_row.push(pill_btn(
            None,
            "Clear Key",
            palette.danger_bg,
            palette.hover,
            palette.danger,
            palette.danger,
            Message::ClearAiApiKey,
        ));
    }
    provider_col = provider_col.push(btn_row);

    if let Some((ok, msg)) = &app.ai_draft.test_status {
        provider_col = provider_col.push(text(msg.as_str()).size(12.5).color(if *ok {
            palette.ok
        } else {
            palette.danger
        }));
    }

    let mode_opts: Vec<AiModeOption> = AiAgentMode::ALL
        .into_iter()
        .map(|mode| AiModeOption {
            mode,
            label: mode.label().to_string(),
        })
        .collect();
    let selected_mode = mode_opts
        .iter()
        .find(|o| o.mode == app.ai_draft.agent_mode)
        .cloned();

    let autopilot_seg = segmented_control(
        palette,
        vec![
            (
                "15 min",
                None,
                app.data_draft.autopilot_minutes == 15,
                Message::SettingsAutopilotMinutes(15),
            ),
            (
                "30 min",
                None,
                app.data_draft.autopilot_minutes == 30,
                Message::SettingsAutopilotMinutes(30),
            ),
            (
                "60 min",
                None,
                app.data_draft.autopilot_minutes == 60,
                Message::SettingsAutopilotMinutes(60),
            ),
        ],
    );

    let agent_card = section_card(
        palette,
        column![
            card_heading("Terminal Agent & Autopilot Safety", palette),
            modern_dropdown(
                "Agent mode (Critical commands always fail closed & require double-confirm)",
                mode_opts,
                selected_mode,
                palette,
                |o| Message::AiAgentModeChanged(o.mode),
            ),
            row![
                column![
                    text("Default Autopilot session length")
                        .size(13.5)
                        .font(FONT_MEDIUM)
                        .color(palette.fg),
                    text("Turns off automatically when tab closes or after 3 consecutive failures")
                        .size(12.0)
                        .color(palette.fg_muted),
                ]
                .spacing(2)
                .width(Length::Fill),
                autopilot_seg,
            ]
            .align_y(Alignment::Center),
            modern_field(
                "Custom System Instructions (optional)",
                false,
                "e.g. Prefer concise answers for Ubuntu 24.04",
                &app.ai_draft.system_prompt,
                palette,
                false,
                Message::AiSystemPromptChanged,
            ),
        ]
        .spacing(14),
    );

    let mut root = Column::new()
        .spacing(18)
        .width(Length::Fill)
        .push(section_card(palette, provider_col))
        .push(agent_card);

    if app.hermes.is_installed() || !app.hermes.sessions.is_empty() {
        let mut hermes_col = Column::new()
            .spacing(12)
            .push(
                row![
                    card_heading("Hermes Sessions (~/.hermes/state.db)", palette),
                    space::horizontal(),
                    ghost_btn(
                        Some(icons::REFRESH),
                        "Refresh",
                        palette,
                        Message::HermesRefresh,
                    ),
                ]
                .align_y(Alignment::Center),
            )
            .push(
                text(format!(
                    "{} session(s) indexed in local read-only Hermes store",
                    app.hermes.sessions.len()
                ))
                .size(12.5)
                .color(palette.fg_muted),
            );
        for s in app.hermes.sessions.iter().take(6) {
            hermes_col = hermes_col.push(
                container(
                    row![
                        text(&s.title)
                            .size(12.5)
                            .font(FONT_MEDIUM)
                            .color(palette.fg)
                            .width(Length::Fill),
                        text(format!("{} msgs", s.message_count))
                            .size(11.5)
                            .color(palette.fg_muted),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .padding([8, 12])
                .style(field_card_style(palette)),
            );
        }
        root = root.push(section_card(palette, hermes_col));
    }

    root.into()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SyncShareVaultOption {
    id: String,
    label: String,
}

impl fmt::Display for SyncShareVaultOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SyncShareMemberOption {
    id: String,
    label: String,
}

impl fmt::Display for SyncShareMemberOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SyncShareRoleOption {
    role: &'static str,
    label: &'static str,
}

impl fmt::Display for SyncShareRoleOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label)
    }
}

fn view_sync_settings<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let Some(cfg) = &app.team_config else {
        let is_login = app.sync_ui.auth_mode == SyncAuthMode::Login;
        let auth_seg = segmented_control(
            palette,
            vec![
                (
                    "Sign In",
                    None,
                    is_login,
                    Message::SyncAuthModeChanged(SyncAuthMode::Login),
                ),
                (
                    "Create Account & Team",
                    None,
                    !is_login,
                    Message::SyncAuthModeChanged(SyncAuthMode::Register),
                ),
            ],
        );

        let mut col = Column::new()
            .spacing(14)
            .push(
                row![
                    container(icons::icon(icons::SHIELD_CHECK, 22.0, palette.accent))
                        .width(Length::Fixed(42.0))
                        .height(Length::Fixed(42.0))
                        .center_x(42.0)
                        .center_y(42.0)
                        .style(move |_| container::Style {
                            background: Some(Background::Color(palette.selected)),
                            border: Border {
                                radius: 10.0.into(),
                                ..Border::default()
                            },
                            ..container::Style::default()
                        }),
                    column![
                        text("Zero-Knowledge E2EE Team Sync")
                            .size(16.0)
                            .font(FONT_BOLD)
                            .color(palette.fg),
                        text("Bearer tokens and X25519 keys stay strictly in OS Keychain.")
                            .size(12.5)
                            .color(palette.fg_muted),
                    ]
                    .spacing(2),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            )
            .push(auth_seg)
            .push(modern_field(
                "Team Sync Server URL",
                true,
                "https://sync.example.com or http://127.0.0.1:8080",
                &app.sync_ui.server_url,
                palette,
                false,
                Message::SyncServerUrlChanged,
            ))
            .push(modern_field(
                "Account Email",
                true,
                "you@company.com",
                &app.sync_ui.email,
                palette,
                false,
                Message::SyncEmailChanged,
            ))
            .push(modern_field(
                "Master Password",
                true,
                "Derives auth hash + X25519 key backup locally",
                &app.sync_ui.password,
                palette,
                true,
                Message::SyncPasswordChanged,
            ));

        if !is_login {
            col = col.push(modern_field(
                "Initial Team Name",
                true,
                "e.g. Platform Ops",
                &app.sync_ui.team_name,
                palette,
                false,
                Message::SyncTeamNameChanged,
            ));
        }

        let submit_label = if app.sync_ui.busy {
            "Working…"
        } else if is_login {
            "Sign In & Unlock E2EE Keys"
        } else {
            "Create Account & Generate X25519 Identity"
        };
        col = col.push(pill_btn(
            None,
            submit_label,
            palette.primary_blue,
            palette.primary_btn_hover,
            Color::WHITE,
            Color::TRANSPARENT,
            Message::SyncSubmitAuth,
        ));

        if let Some((ok, msg)) = &app.sync_ui.status {
            col = col.push(text(msg.as_str()).size(12.5).color(if *ok {
                palette.ok
            } else {
                palette.danger
            }));
        }

        return section_card(palette, col);
    };

    // Connected View: Card 1 — Connection Status
    let fp = app
        .team_public_key_fingerprint()
        .unwrap_or_else(|| "Unavailable".to_string());
    let team_label = cfg
        .team_name
        .as_deref()
        .unwrap_or(cfg.team_id.as_deref().unwrap_or("No Team"));
    let role_label = cfg.team_role.as_deref().unwrap_or("member");

    let mut status_col = Column::new()
        .spacing(12)
        .push(
            row![
                container(
                    row![
                        icons::icon(icons::CHECK_CIRCLE, 14.0, palette.ok),
                        text("Connected")
                            .size(12.0)
                            .font(FONT_SEMIBOLD)
                            .color(palette.ok),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([4, 10])
                .style(move |_| container::Style {
                    background: Some(Background::Color(Color::from_rgba(0.06, 0.73, 0.51, 0.14))),
                    border: Border {
                        radius: 12.0.into(),
                        ..Border::default()
                    },
                    ..container::Style::default()
                }),
                space::horizontal(),
                pill_btn(
                    None,
                    "Sign Out",
                    palette.danger_bg,
                    palette.hover,
                    palette.danger,
                    palette.danger,
                    Message::SyncSignOut,
                ),
            ]
            .align_y(Alignment::Center),
        )
        .push(
            row![
                column![
                    text("Server Address").size(11.5).color(palette.fg_muted),
                    text(&cfg.server_url)
                        .size(13.0)
                        .font(FONT_MEDIUM)
                        .color(palette.fg),
                ]
                .spacing(2)
                .width(Length::FillPortion(1)),
                column![
                    text("Account").size(11.5).color(palette.fg_muted),
                    text(&cfg.email)
                        .size(13.0)
                        .font(FONT_MEDIUM)
                        .color(palette.fg),
                ]
                .spacing(2)
                .width(Length::FillPortion(1)),
            ]
            .spacing(16),
        )
        .push(
            row![
                column![
                    text("Team & Role").size(11.5).color(palette.fg_muted),
                    text(format!("{team_label} ({role_label})"))
                        .size(13.0)
                        .font(FONT_MEDIUM)
                        .color(palette.fg),
                ]
                .spacing(2)
                .width(Length::FillPortion(1)),
                column![
                    text("Security").size(11.5).color(palette.fg_muted),
                    text(if app.sync_ws_active() {
                        "Zero-Knowledge E2EE · Live Push Active"
                    } else {
                        "Zero-Knowledge E2EE"
                    })
                    .size(13.0)
                    .font(FONT_MEDIUM)
                    .color(palette.ok),
                ]
                .spacing(2)
                .width(Length::FillPortion(1)),
            ]
            .spacing(16),
        )
        .push(
            row![
                pill_btn(
                    Some(icons::REFRESH),
                    if app.sync_ui.busy {
                        "Syncing…"
                    } else {
                        "Sync Vaults Now"
                    },
                    palette.primary_blue,
                    palette.primary_btn_hover,
                    Color::WHITE,
                    Color::TRANSPARENT,
                    Message::SyncNowAll,
                ),
                ghost_btn(
                    None,
                    "Refresh Account",
                    palette,
                    Message::SyncRefreshAccount,
                ),
            ]
            .spacing(10),
        );

    if let Some((ok, msg)) = &app.sync_ui.status {
        status_col = status_col.push(text(msg.as_str()).size(12.5).color(if *ok {
            palette.ok
        } else {
            palette.danger
        }));
    }

    // Card 2: Shared Vaults + Team Members & Key Sharing
    let mut vaults_col = Column::new().spacing(12).push(
        row![
            icons::icon(icons::BUILDING, 16.0, palette.accent),
            card_heading(team_label, palette),
            container(
                text(role_label.to_ascii_uppercase())
                    .size(10.5)
                    .font(FONT_SEMIBOLD)
                    .color(palette.accent),
            )
            .padding([2, 8])
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.selected)),
                border: Border {
                    radius: 6.0.into(),
                    ..Border::default()
                },
                ..container::Style::default()
            }),
            space::horizontal(),
            ghost_btn(
                None,
                "Generate Invite",
                palette,
                Message::SyncGenerateInvite,
            ),
            ghost_btn(None, "Load Members", palette, Message::SyncLoadMembers,),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    );

    if let Some(code) = &app.sync_ui.generated_invite_code {
        vaults_col = vaults_col.push(
            container(
                row![
                    text("Invite code:").size(12.5).color(palette.fg_muted),
                    text(code.as_str())
                        .size(13.5)
                        .font(Font::MONOSPACE)
                        .color(palette.ok),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding([10, 12])
            .width(Length::Fill)
            .style(field_card_style(palette)),
        );
    }

    for v in &app.team_vaults {
        let is_active = app.active_vault_id.as_deref() == Some(v.id.as_str());
        let sync_note = match &v.last_sync_at {
            Some(ts) => format!("v{} · synced {}", v.last_version, ts),
            None => format!("v{} · never synced", v.last_version),
        };
        vaults_col = vaults_col.push(
            container(
                row![
                    column![
                        text(format!("{} ({})", v.name, v.role))
                            .size(13.5)
                            .font(FONT_SEMIBOLD)
                            .color(palette.fg),
                        text(sync_note).size(11.5).color(palette.fg_muted),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                    pill_btn(
                        None,
                        if is_active { "Active" } else { "Switch" },
                        if is_active {
                            palette.selected
                        } else {
                            palette.bg_input
                        },
                        palette.hover,
                        palette.fg,
                        palette.border,
                        Message::SelectActiveVault(Some(v.id.clone())),
                    ),
                    ghost_btn(None, "Sync", palette, Message::SyncNowVault(v.id.clone()),),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding([10, 12])
            .style(field_card_style(palette)),
        );
    }

    if !app.sync_ui.members.is_empty() {
        vaults_col = vaults_col.push(
            text("Team Members")
                .size(12.5)
                .font(FONT_SEMIBOLD)
                .color(palette.fg_muted),
        );
        for m in &app.sync_ui.members {
            let member_fp =
                public_key_fingerprint(&m.public_key).unwrap_or_else(|_| "invalid-key".to_string());
            vaults_col = vaults_col.push(
                container(
                    row![column![
                        text(&m.email)
                            .size(13.0)
                            .font(FONT_MEDIUM)
                            .color(palette.fg),
                        text(format!("{} · {}", m.role, member_fp))
                            .size(11.5)
                            .font(Font::MONOSPACE)
                            .color(palette.fg_muted),
                    ]
                    .spacing(2)
                    .width(Length::Fill),]
                    .align_y(Alignment::Center),
                )
                .padding([8, 12])
                .style(field_card_style(palette)),
            );
        }
    }

    vaults_col = vaults_col
        .push(h_divider(palette.border))
        .push(
            row![
                container(modern_field(
                    "New Encrypted Vault",
                    false,
                    "e.g. Production Infrastructure",
                    &app.sync_ui.new_vault_name,
                    palette,
                    false,
                    Message::SyncNewVaultNameChanged,
                ))
                .width(Length::Fill),
                container(pill_btn(
                    None,
                    "Create Vault",
                    palette.primary_blue,
                    palette.primary_btn_hover,
                    Color::WHITE,
                    Color::TRANSPARENT,
                    Message::SyncCreateVault,
                ))
                .padding(Padding {
                    top: 20.0,
                    right: 0.0,
                    bottom: 0.0,
                    left: 0.0,
                }),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .push(
            row![
                container(modern_field(
                    "Join Another Team",
                    false,
                    "Paste invite code",
                    &app.sync_ui.invite_code_input,
                    palette,
                    false,
                    Message::SyncInviteCodeInputChanged,
                ))
                .width(Length::Fill),
                container(ghost_btn(None, "Join Team", palette, Message::SyncJoinTeam,)).padding(
                    Padding {
                        top: 20.0,
                        right: 0.0,
                        bottom: 0.0,
                        left: 0.0,
                    }
                ),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        );

    let vault_opts: Vec<SyncShareVaultOption> = app
        .team_vaults
        .iter()
        .map(|v| SyncShareVaultOption {
            id: v.id.clone(),
            label: format!("{} ({})", v.name, v.role),
        })
        .collect();
    let selected_share_vault = app
        .sync_ui
        .share_vault_id
        .as_ref()
        .and_then(|id| vault_opts.iter().find(|o| &o.id == id))
        .cloned();
    let member_opts: Vec<SyncShareMemberOption> = app
        .sync_ui
        .members
        .iter()
        .map(|m| SyncShareMemberOption {
            id: m.id.clone(),
            label: format!("{} ({})", m.email, m.role),
        })
        .collect();
    let selected_share_member = app
        .sync_ui
        .share_member_id
        .as_ref()
        .and_then(|id| member_opts.iter().find(|o| &o.id == id))
        .cloned();
    let role_opts = vec![
        SyncShareRoleOption {
            role: "editor",
            label: "Editor (read & write)",
        },
        SyncShareRoleOption {
            role: "viewer",
            label: "Viewer (read only)",
        },
        SyncShareRoleOption {
            role: "admin",
            label: "Admin (manage access)",
        },
    ];
    let selected_role = role_opts
        .iter()
        .find(|r| r.role == app.sync_ui.share_role)
        .cloned();

    // Card 3: Account Security & X25519 Key Sharing
    let security_card = section_card(
        palette,
        column![
            row![
                icons::icon(icons::LOCK, 16.0, palette.accent),
                card_heading("Account Security & Key Sharing", palette),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            container(
                column![
                    text("X25519 Device Key Fingerprint")
                        .size(11.5)
                        .color(palette.fg_muted),
                    text(fp).size(12.5).font(Font::MONOSPACE).color(palette.fg),
                ]
                .spacing(3),
            )
            .padding(12)
            .width(Length::Fill)
            .style(field_card_style(palette)),
            modern_dropdown(
                "Target Shared Vault",
                vault_opts,
                selected_share_vault,
                palette,
                |o| Message::SyncShareVaultChanged(Some(o.id)),
            ),
            modern_dropdown(
                "Recipient Team Member",
                member_opts,
                selected_share_member,
                palette,
                |o| Message::SyncShareMemberChanged(Some(o.id)),
            ),
            modern_dropdown("Vault Role", role_opts, selected_role, palette, |o| {
                Message::SyncShareRoleChanged(o.role.to_string())
            },),
            pill_btn(
                None,
                "Wrap & Share Vault Key (X25519)",
                palette.primary_blue,
                palette.primary_btn_hover,
                Color::WHITE,
                Color::TRANSPARENT,
                Message::SyncShareVaultKey,
            ),
        ]
        .spacing(12),
    );

    column![
        section_card(palette, status_col),
        section_card(palette, vaults_col),
        security_card,
    ]
    .spacing(18)
    .width(Length::Fill)
    .into()
}
