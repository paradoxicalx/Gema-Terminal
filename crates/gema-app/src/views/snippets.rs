//! Snippets screen & variable modal matching Lintas Terminal (`SnippetsScreen.tsx`).

use gema_core::domain::{HostsViewPref, Snippet};
use iced::widget::{
    button, column, container, mouse_area, pick_list, row, space, text, Column, Row,
};
use iced::{Alignment, Background, Border, Color, Element, Font, Length};

use crate::fit_text::fit_text;
use crate::icons;
use crate::snippet_batch::BatchMessage;
use crate::state::{ContextMenuItem, GemaApp, Message, SnippetRunModalState};
use crate::theme::Palette;
use crate::views::{
    clipped_col, dialog_shell, dropdown_menu_style, dropdown_style, ghost_btn, modern_field,
    modern_scrollable, responsive_grid, screen_toolbar, search_input_box, section_heading,
    toolbar_icon_btn, truncate_ellipsis, FONT_MEDIUM, FONT_SEMIBOLD, SIDEBAR_WIDTH,
};

#[derive(Debug, Clone, PartialEq, Eq)]
struct TagOption {
    value: Option<String>,
    label: String,
}

impl std::fmt::Display for TagOption {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

pub fn view_snippets_screen<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let all_tags = app.snippet_tags();
    let filtered = app.visible_snippets();
    let is_list = app.settings.hosts_view == HostsViewPref::List;
    let avail_w = (app.content_width() - SIDEBAR_WIDTH - 42.0).max(260.0);

    let view_icon = match app.settings.hosts_view {
        HostsViewPref::Grid => icons::GRID,
        HostsViewPref::List => icons::LIST,
    };

    let mut left_controls = Row::new()
        .spacing(8)
        .align_y(Alignment::Center)
        .push(ghost_btn(
            Some(icons::PLUS),
            "New snippet",
            palette,
            Message::OpenNewSnippetDrawer,
        ));

    if let Some(batch) = app.snippet_batch.as_ref().filter(|batch| !batch.shown) {
        let label = if batch.is_running() {
            "Show run"
        } else {
            "Last results"
        };
        left_controls = left_controls.push(ghost_btn(
            Some(icons::ACTIVITY),
            label,
            palette,
            Message::SnippetBatch(BatchMessage::Show),
        ));
    }

    if !all_tags.is_empty() {
        let mut opts = vec![TagOption {
            value: None,
            label: format!("All tags ({})", all_tags.len()),
        }];
        for tag in &all_tags {
            opts.push(TagOption {
                value: Some(tag.clone()),
                label: tag.clone(),
            });
        }
        let selected = opts
            .iter()
            .find(|o| o.value == app.snippet_tag_filter)
            .cloned()
            .or_else(|| opts.first().cloned());

        let tag_picker = pick_list(opts, selected, |opt| {
            Message::SnippetTagFilterChanged(opt.value)
        })
        .width(Length::Fixed(164.0))
        .text_size(12.5)
        .padding([7, 10])
        .style(dropdown_style(palette))
        .menu_style(dropdown_menu_style(palette));
        left_controls = left_controls.push(tag_picker);
    }

    let toolbar = screen_toolbar(
        palette,
        row![
            left_controls,
            space::horizontal(),
            search_input_box(
                "Filter snippets…",
                &app.snippet_search,
                220.0,
                palette,
                Message::SnippetSearchChanged,
            ),
            toolbar_icon_btn(view_icon, false, palette, Message::ToggleHostsView),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    );

    let mut content = Column::new()
        .spacing(12)
        .width(Length::Fill)
        .push(section_heading(palette, "Snippets"));

    if filtered.is_empty() {
        content = content.push(
            text(if app.snippets.is_empty() {
                "No snippets yet. Save reusable commands or shell scripts for one-click execution."
            } else {
                "No snippets match the active filter."
            })
            .size(13.0)
            .color(palette.fg_muted),
        );
    } else {
        let cards: Vec<Element<'a, Message>> = filtered
            .iter()
            .map(|s| view_snippet_card(s, is_list, palette))
            .collect();
        if is_list {
            let mut list_col = Column::new().spacing(8).width(Length::Fill);
            for card in cards {
                list_col = list_col.push(card);
            }
            content = content.push(list_col);
        } else {
            content = content.push(responsive_grid(avail_w, 260.0, 12.0, cards));
        }
    }

    column![
        toolbar,
        modern_scrollable(
            container(content).padding([16, 20]).width(Length::Fill),
            palette
        )
        .width(Length::Fill)
        .height(Length::Fill),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

fn view_snippet_card<'a>(
    snippet: &'a Snippet,
    is_list: bool,
    palette: Palette,
) -> Element<'a, Message> {
    let icon_badge = container(icons::icon(icons::BRACES, 18.0, Color::WHITE))
        .width(Length::Fixed(38.0))
        .height(Length::Fixed(38.0))
        .center_x(38.0)
        .center_y(38.0)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.badge_navy)),
            border: Border {
                radius: 9.0.into(),
                ..Border::default()
            },
            ..container::Style::default()
        });

    let first_line = snippet.text.lines().next().unwrap_or("").trim();

    let mut meta_col = Column::new()
        .spacing(2)
        .width(Length::Fill)
        .push(
            fit_text(&snippet.label)
                .size(13.5)
                .font(FONT_SEMIBOLD)
                .color(palette.fg),
        )
        .push(
            fit_text(first_line)
                .size(11.5)
                .font(Font::MONOSPACE)
                .color(palette.fg_muted),
        );

    if !snippet.tags.is_empty() {
        let mut tag_row = Row::new().spacing(5).align_y(Alignment::Center);
        for t in snippet.tags.iter().take(3) {
            tag_row = tag_row.push(
                container(
                    text(format!("#{}", truncate_ellipsis(t, 12)))
                        .size(10.5)
                        .font(FONT_MEDIUM)
                        .color(palette.accent)
                        .wrapping(text::Wrapping::None),
                )
                .padding([2, 6])
                .style(move |_| container::Style {
                    background: Some(Background::Color(palette.selected)),
                    border: Border {
                        radius: 5.0.into(),
                        ..Border::default()
                    },
                    ..container::Style::default()
                }),
            );
        }
        meta_col = meta_col.push(
            container(tag_row)
                .padding([2, 0])
                .width(Length::Fill)
                .clip(true),
        );
    }

    let play_btn = toolbar_icon_btn(
        icons::PLAY,
        false,
        palette,
        Message::RunSnippet(snippet.id.clone()),
    );
    let batch_btn = toolbar_icon_btn(
        icons::SERVER,
        false,
        palette,
        Message::SnippetBatch(BatchMessage::Open(snippet.id.clone())),
    );
    let copy_btn = toolbar_icon_btn(
        icons::COPY,
        false,
        palette,
        Message::CopySnippet(snippet.id.clone()),
    );

    let height = if is_list {
        52.0
    } else if snippet.tags.is_empty() {
        64.0
    } else {
        84.0
    };

    let card_btn = button(
        container(
            row![
                icon_badge,
                clipped_col(meta_col),
                row![play_btn, batch_btn, copy_btn]
                    .spacing(2)
                    .align_y(Alignment::Center),
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .width(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding([0, 12])
        .align_y(Alignment::Center)
        .clip(true),
    )
    .width(Length::Fill)
    .height(Length::Fixed(height))
    .padding(0)
    .on_press(Message::OpenEditSnippetDrawer(snippet.id.clone()))
    .style(move |_, status| {
        let hovered = matches!(status, button::Status::Hovered);
        button::Style {
            background: Some(Background::Color(if hovered {
                palette.hover
            } else {
                palette.bg_elev
            })),
            border: Border {
                width: 1.0,
                color: if hovered {
                    palette.fg_muted
                } else {
                    palette.border
                },
                radius: 10.0.into(),
            },
            shadow: palette.shadow_card(),
            ..button::Style::default()
        }
    });

    let menu_items = vec![
        ContextMenuItem {
            label: "Run in terminal".to_string(),
            icon: Some(icons::PLAY),
            danger: false,
            divider_before: false,
            action: Box::new(Message::RunSnippet(snippet.id.clone())),
        },
        ContextMenuItem {
            label: "Run on hosts…".to_string(),
            icon: Some(icons::SERVER),
            danger: false,
            divider_before: false,
            action: Box::new(Message::SnippetBatch(BatchMessage::Open(
                snippet.id.clone(),
            ))),
        },
        ContextMenuItem {
            label: "Copy command".to_string(),
            icon: Some(icons::COPY),
            danger: false,
            divider_before: false,
            action: Box::new(Message::CopySnippet(snippet.id.clone())),
        },
        ContextMenuItem {
            label: "Edit snippet".to_string(),
            icon: Some(icons::PENCIL),
            danger: false,
            divider_before: false,
            action: Box::new(Message::OpenEditSnippetDrawer(snippet.id.clone())),
        },
        ContextMenuItem {
            label: "Delete".to_string(),
            icon: Some(icons::TRASH),
            danger: true,
            divider_before: true,
            action: Box::new(Message::PromptRemoveSnippet(snippet.id.clone())),
        },
    ];

    mouse_area(card_btn)
        .on_right_press(Message::OpenContextMenu(menu_items))
        .into()
}

pub fn view_snippet_run_modal<'a>(
    modal: &'a SnippetRunModalState,
    palette: Palette,
) -> Element<'a, Message> {
    let mut body = Column::new().spacing(12).push(
        text(format!(
            "Fill placeholders for \"{}\" before running:",
            modal.label
        ))
        .size(13.0)
        .color(palette.fg_muted),
    );

    for (idx, var) in modal.vars.iter().enumerate() {
        let placeholder = if var.default_value.is_empty() {
            "Enter value…"
        } else {
            var.default_value.as_str()
        };
        body = body.push(modern_field(
            &var.name,
            var.default_value.is_empty(),
            placeholder,
            &var.value,
            palette,
            false,
            move |val| Message::SnippetVarChanged(idx, val),
        ));
    }

    let preview_box = container(
        text(modal.rendered_command())
            .size(12.0)
            .font(Font::MONOSPACE)
            .color(palette.fg),
    )
    .padding([10, 12])
    .width(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_input)),
        border: Border {
            width: 1.0,
            color: palette.border,
            radius: 8.0.into(),
        },
        ..container::Style::default()
    });
    body = body.push(
        column![
            text("Command preview")
                .size(12.0)
                .font(FONT_MEDIUM)
                .color(palette.fg_muted),
            preview_box,
        ]
        .spacing(5),
    );

    let run_btn = button(
        container(
            row![
                icons::icon(icons::PLAY, 14.0, Color::WHITE),
                text("Run")
                    .size(13.0)
                    .font(FONT_SEMIBOLD)
                    .color(Color::WHITE),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .height(Length::Fill)
        .align_y(Alignment::Center),
    )
    .height(Length::Fixed(34.0))
    .padding([0, 16])
    .on_press(Message::SubmitSnippetRun)
    .style(move |_, s| button::Style {
        background: Some(Background::Color(if matches!(s, button::Status::Hovered) {
            palette.primary_btn_hover
        } else {
            palette.primary_btn
        })),
        text_color: Color::WHITE,
        border: Border {
            radius: 7.0.into(),
            ..Border::default()
        },
        ..button::Style::default()
    });

    let actions = row![
        ghost_btn(None, "Cancel", palette, Message::CancelSnippetRun),
        run_btn,
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .into();

    dialog_shell(
        palette,
        "Run Snippet",
        460.0,
        body.into(),
        actions,
        Message::CancelSnippetRun,
    )
}
