//! Fuzzy Command Palette modal (`Ctrl+K` / `Ctrl+Shift+P` or `Cmd+K` / `Cmd+Shift+P`).

use iced::widget::{
    button, column, container, mouse_area, row, text, text_input, Column, Id as WidgetId,
};
use iced::{Alignment, Background, Border, Color, Element, Length};

use crate::icons;
use crate::state::{GemaApp, Message, PaletteAction, PaletteEntry, COMMAND_PALETTE_INPUT_ID};
use crate::theme::{Palette, ThemeMode};
use crate::views::{modern_scrollable, FONT_MEDIUM, FONT_SEMIBOLD};

pub fn view_command_palette<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let entries = app.filtered_palette_entries();
    let selected_idx = if entries.is_empty() {
        0
    } else {
        app.command_palette.selected_index.min(entries.len() - 1)
    };

    let search_input = text_input(
        "Type a command or search hosts, snippets, actions...",
        &app.command_palette.query,
    )
    .id(WidgetId::new(COMMAND_PALETTE_INPUT_ID))
    .on_input(Message::CommandPaletteQueryChanged)
    .on_submit(Message::CommandPaletteConfirm)
    .size(15.0)
    .padding([4, 2])
    .width(Length::Fill)
    .style(move |_, _| text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border::default(),
        icon: palette.fg_muted,
        placeholder: palette.fg_muted,
        value: palette.fg,
        selection: palette.selection_bg,
    });

    let esc_bg = if palette.mode == ThemeMode::Light {
        palette.bg_input
    } else {
        Color::from_rgba(1.0, 1.0, 1.0, 0.08)
    };
    let esc_kbd = container(
        text("ESC")
            .size(11.0)
            .font(FONT_MEDIUM)
            .color(palette.fg_muted),
    )
    .padding([2, 6])
    .style(move |_| container::Style {
        background: Some(Background::Color(esc_bg)),
        border: Border {
            width: if palette.mode == ThemeMode::Light {
                1.0
            } else {
                0.0
            },
            color: palette.border,
            radius: 4.0.into(),
        },
        ..container::Style::default()
    });

    let header = container(
        row![
            container(icons::icon(icons::SEARCH, 18.0, palette.fg_muted))
                .style(|_| container::Style::default()),
            search_input,
            esc_kbd,
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .padding([12, 16])
    .width(Length::Fill);

    let mut list_col = Column::new().spacing(2).padding(8).width(Length::Fill);
    if entries.is_empty() {
        let q = app.command_palette.query.trim();
        let empty_msg = if q.is_empty() {
            "No commands or items found".to_string()
        } else {
            format!("No commands or items found for \"{q}\"")
        };
        list_col = list_col.push(
            container(text(empty_msg).size(13.5).color(palette.fg_muted))
                .center_x(Length::Fill)
                .padding(24),
        );
    } else {
        for (idx, entry) in entries.into_iter().enumerate() {
            list_col = list_col.push(view_palette_row(palette, entry, idx == selected_idx));
        }
    }

    let results = modern_scrollable(list_col, palette)
        .width(Length::Fill)
        .height(Length::Shrink);

    let header_divider = container(iced::widget::space::horizontal())
        .width(Length::Fill)
        .height(Length::Fixed(1.0))
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.border)),
            ..container::Style::default()
        });

    let card_bg = if palette.mode == ThemeMode::Dark {
        Color::from_rgb8(0x1e, 0x22, 0x35)
    } else {
        palette.bg_elev
    };
    let card = mouse_area(
        container(
            column![
                header,
                header_divider,
                container(results).max_height(440.0).width(Length::Fill),
            ]
            .spacing(0),
        )
        .max_width(560.0)
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(card_bg)),
            border: Border {
                width: 1.0,
                color: palette.border,
                radius: 12.0.into(),
            },
            shadow: palette.shadow_dialog(),
            ..container::Style::default()
        }),
    )
    .on_press(Message::NoOp);

    mouse_area(
        container(container(card).padding([72, 24]).center_x(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.55))),
                ..container::Style::default()
            }),
    )
    .on_press(Message::CloseCommandPalette)
    .into()
}

fn palette_icon(action: &PaletteAction) -> &'static [u8] {
    match action {
        PaletteAction::NewLocalTerminal => icons::TERMINAL_PROMPT,
        PaletteAction::ToggleBroadcast | PaletteAction::SetBroadcastScope(_) => icons::RADIO,
        PaletteAction::SplitVertical => icons::COLUMNS,
        PaletteAction::SplitHorizontal => icons::ROWS,
        PaletteAction::ToggleTerminalDrawer => icons::PANEL_RIGHT,
        PaletteAction::ToggleTheme | PaletteAction::ApplyTerminalTheme(_) => icons::PALETTE,
        PaletteAction::OpenSection(s) => s.icon_bytes(),
        PaletteAction::OpenSftp => icons::ARROWS_LR,
        PaletteAction::Lock => icons::LOCK,
        PaletteAction::OpenSettings
        | PaletteAction::OpenAiSettings
        | PaletteAction::OpenTeamSyncSettings
        | PaletteAction::OpenDataImportSettings => icons::SETTINGS,
        PaletteAction::ConnectHost(_) => icons::SERVER,
        PaletteAction::RunSnippet(_) => icons::BRACES,
        PaletteAction::OpenNewHostDrawer => icons::PLUS,
        PaletteAction::OpenSerialDrawer => icons::SERIAL,
        PaletteAction::OpenNewNote => icons::NOTEBOOK,
        PaletteAction::ToggleAiPanel => icons::SPARKLES,
        PaletteAction::SyncTeamVaults => icons::REFRESH,
    }
}

fn view_palette_row<'a>(
    palette: Palette,
    entry: PaletteEntry,
    active: bool,
) -> Element<'a, Message> {
    let icon_color = if active {
        Color::WHITE
    } else {
        palette.fg_muted
    };
    let title_color = if active { Color::WHITE } else { palette.fg };
    let subtitle_color = if active {
        Color::from_rgba(1.0, 1.0, 1.0, 0.9)
    } else {
        palette.fg_muted
    };

    let cat_chip = container(
        text(entry.category.to_ascii_uppercase())
            .size(10.5)
            .font(FONT_SEMIBOLD)
            .color(if active {
                Color::WHITE
            } else {
                palette.fg_muted
            }),
    )
    .padding([2, 6])
    .style(move |_| {
        if active {
            container::Style {
                background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.2))),
                border: Border {
                    radius: 4.0.into(),
                    ..Border::default()
                },
                ..container::Style::default()
            }
        } else {
            container::Style {
                background: Some(Background::Color(palette.bg_input)),
                border: Border {
                    width: 1.0,
                    color: palette.border,
                    radius: 4.0.into(),
                },
                ..container::Style::default()
            }
        }
    });

    let body = row![
        icons::icon(palette_icon(&entry.action), 16.0, icon_color),
        column![
            text(entry.title)
                .size(13.5)
                .font(FONT_MEDIUM)
                .color(title_color),
            text(entry.subtitle).size(11.5).color(subtitle_color),
        ]
        .spacing(2)
        .width(Length::Fill),
        cat_chip,
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    button(container(body).padding([8, 12]).width(Length::Fill))
        .width(Length::Fill)
        .padding(0)
        .style(move |_, status| {
            let bg = if active {
                palette.primary_blue
            } else if matches!(status, button::Status::Hovered) {
                palette.hover
            } else {
                Color::TRANSPARENT
            };
            button::Style {
                background: Some(Background::Color(bg)),
                border: Border {
                    radius: 8.0.into(),
                    ..Border::default()
                },
                ..button::Style::default()
            }
        })
        .on_press(Message::CommandPaletteRun(entry.action))
        .into()
}
