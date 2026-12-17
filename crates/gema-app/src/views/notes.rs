//! Vault Markdown Notes master-detail workspace matching Lintas Terminal (`NotesScreen.tsx`).

use iced::widget::{
    button, column, container, markdown, row, scrollable, space, text, text_editor, text_input,
    Column, Row,
};
use iced::{Alignment, Background, Border, Color, Element, Font, Length};

use crate::icons;
use crate::state::{GemaApp, Message, NotesViewMode};
use crate::theme::Palette;
use crate::views::{
    editor_style, ghost_btn, h_divider, search_input_box, segmented_control, toolbar_icon_btn,
    truncate_ellipsis, v_divider, FONT_MEDIUM, FONT_SEMIBOLD,
};

pub fn view_notes_screen<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let filtered = app.filtered_notes();
    let all_tags = app.note_tags();

    // Master pane header: [ Search notes... ] [ + New note ]
    let new_btn = ghost_btn(Some(icons::PLUS), "New note", palette, Message::NotesNew);
    let mut master_header = Column::new().spacing(8).padding(12).push(
        row![
            search_input_box(
                "Search notes...",
                &app.notes_ui.search,
                182.0,
                palette,
                Message::NotesSearchChanged,
            ),
            new_btn,
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    );

    if !all_tags.is_empty() {
        let mut chip_row = Row::new().spacing(5).align_y(Alignment::Center);
        chip_row = chip_row.push(tag_chip(
            "All",
            app.notes_ui.tag_filter.is_none(),
            palette,
            Message::NotesTagFilterChanged(None),
        ));
        for tag in &all_tags {
            let active = app.notes_ui.tag_filter.as_deref() == Some(tag.as_str());
            let next_tag = if active { None } else { Some(tag.clone()) };
            chip_row = chip_row.push(tag_chip(
                format!("#{tag}"),
                active,
                palette,
                Message::NotesTagFilterChanged(next_tag),
            ));
        }
        master_header = master_header.push(
            scrollable(chip_row)
                .direction(scrollable::Direction::Horizontal(
                    scrollable::Scrollbar::new().width(0).scroller_width(0),
                ))
                .width(Length::Fill),
        );
    }

    let mut list_col = Column::new()
        .spacing(6)
        .padding([8, 10])
        .width(Length::Fill);
    if filtered.is_empty() {
        list_col = list_col.push(
            container(
                text(if app.notes.is_empty() {
                    "No notes yet"
                } else {
                    "No notes found"
                })
                .size(13.0)
                .color(palette.fg_muted),
            )
            .padding([18, 12]),
        );
    } else {
        for note in filtered {
            let is_active = app.notes_ui.selected_id.as_deref() == Some(note.id.as_str());
            let title_text = if note.title.trim().is_empty() {
                "Untitled note".to_string()
            } else {
                truncate_ellipsis(&note.title, 34)
            };
            let cleaned_preview: String = note
                .content
                .chars()
                .map(|c| match c {
                    '#' | '*' | '`' | '>' | '\n' | '\r' => ' ',
                    other => other,
                })
                .collect();
            let trimmed_preview = cleaned_preview
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let preview_str = if trimmed_preview.is_empty() {
                "Empty note".to_string()
            } else {
                truncate_ellipsis(&trimmed_preview, 72)
            };
            let short_date = format_short_date(&note.updated_at);

            let mut meta_row = Row::new()
                .spacing(8)
                .align_y(Alignment::Center)
                .push(text(short_date).size(11.0).color(palette.fg_muted));
            if !note.tags.is_empty() {
                let mut t_row = Row::new().spacing(4).align_y(Alignment::Center);
                for tag in note.tags.iter().take(2) {
                    t_row = t_row.push(
                        container(
                            text(format!("#{tag}"))
                                .size(10.5)
                                .font(FONT_MEDIUM)
                                .color(palette.accent),
                        )
                        .padding([1, 6])
                        .style(move |_| container::Style {
                            background: Some(Background::Color(palette.selected)),
                            border: Border {
                                radius: 4.0.into(),
                                ..Border::default()
                            },
                            ..container::Style::default()
                        }),
                    );
                }
                meta_row = meta_row.push(space::horizontal()).push(t_row);
            }

            let card = button(
                container(
                    column![
                        text(title_text)
                            .size(13.5)
                            .font(FONT_SEMIBOLD)
                            .color(palette.fg)
                            .wrapping(text::Wrapping::None),
                        text(preview_str)
                            .size(12.0)
                            .color(palette.fg_muted)
                            .wrapping(text::Wrapping::None),
                        meta_row,
                    ]
                    .spacing(4)
                    .width(Length::Fill),
                )
                .padding([10, 12])
                .width(Length::Fill),
            )
            .width(Length::Fill)
            .padding(0)
            .on_press(Message::NotesSelect(note.id.clone()))
            .style(move |_, status| {
                let hovered = matches!(status, button::Status::Hovered);
                button::Style {
                    background: Some(Background::Color(if is_active {
                        palette.selected
                    } else if hovered {
                        palette.hover
                    } else {
                        palette.bg_input
                    })),
                    border: Border {
                        width: 1.0,
                        color: if is_active {
                            palette.accent
                        } else {
                            palette.border
                        },
                        radius: 8.0.into(),
                    },
                    ..button::Style::default()
                }
            });

            list_col = list_col.push(card);
        }
    }

    let master_pane = container(
        column![
            master_header,
            h_divider(palette.border),
            scrollable(list_col)
                .width(Length::Fill)
                .height(Length::Fill),
        ]
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .width(Length::Fixed(320.0))
    .height(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_elev)),
        ..container::Style::default()
    });

    // Right detail pane
    let detail_pane: Element<'a, Message> = if !app.notes_ui.is_editing {
        container(
            column![
                container(icons::icon(icons::FILE_TEXT, 28.0, palette.fg_muted))
                    .width(Length::Fixed(56.0))
                    .height(Length::Fixed(56.0))
                    .center_x(56.0)
                    .center_y(56.0)
                    .style(move |_| container::Style {
                        background: Some(Background::Color(palette.bg_elev)),
                        border: Border {
                            width: 1.0,
                            color: palette.border,
                            radius: 14.0.into(),
                        },
                        ..container::Style::default()
                    }),
                text("Select a note to edit or create a new one")
                    .size(14.5)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg),
                text("Keep runbooks, incident notes, and server Markdown snippets alongside your vault.")
                    .size(12.5)
                    .color(palette.fg_muted),
                container(ghost_btn(
                    Some(icons::PLUS),
                    "New note",
                    palette,
                    Message::NotesNew,
                ))
                .padding([6, 0]),
            ]
            .spacing(10)
            .align_x(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg)),
            ..container::Style::default()
        })
        .into()
    } else {
        let title_input = text_input("Note title", &app.notes_ui.title)
            .on_input(Message::NotesTitleChanged)
            .size(16.0)
            .font(FONT_SEMIBOLD)
            .padding([4, 6])
            .width(Length::Fill)
            .style(move |_, _| text_input::Style {
                background: Background::Color(Color::TRANSPARENT),
                border: Border::default(),
                icon: palette.fg_muted,
                placeholder: palette.placeholder,
                value: palette.fg,
                selection: palette.selection_bg,
            });

        let mode_seg = segmented_control(
            palette,
            vec![
                (
                    "Write",
                    None,
                    app.notes_ui.view_mode == NotesViewMode::Edit,
                    Message::NotesViewModeChanged(NotesViewMode::Edit),
                ),
                (
                    "Preview",
                    None,
                    app.notes_ui.view_mode == NotesViewMode::Preview,
                    Message::NotesViewModeChanged(NotesViewMode::Preview),
                ),
                (
                    "Split",
                    None,
                    app.notes_ui.view_mode == NotesViewMode::Split,
                    Message::NotesViewModeChanged(NotesViewMode::Split),
                ),
            ],
        );

        let save_btn = button(
            container(
                text(if app.notes_ui.dirty { "Save*" } else { "Saved" })
                    .size(12.5)
                    .font(FONT_SEMIBOLD)
                    .color(if app.notes_ui.dirty {
                        Color::WHITE
                    } else {
                        palette.fg_muted
                    }),
            )
            .height(Length::Fill)
            .align_y(Alignment::Center),
        )
        .height(Length::Fixed(30.0))
        .padding([0, 12])
        .on_press(Message::NotesSave)
        .style(move |_, status| button::Style {
            background: Some(Background::Color(if app.notes_ui.dirty {
                if matches!(status, button::Status::Hovered) {
                    palette.primary_btn_hover
                } else {
                    palette.primary_btn
                }
            } else if matches!(status, button::Status::Hovered) {
                palette.hover
            } else {
                palette.bg_input
            })),
            border: Border {
                radius: 7.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        });

        let mut toolbar_actions = Row::new()
            .spacing(8)
            .align_y(Alignment::Center)
            .push(mode_seg)
            .push(toolbar_icon_btn(
                icons::COPY,
                false,
                palette,
                Message::NotesCopyContent,
            ))
            .push(save_btn);

        if let Some(ref note_id) = app.notes_ui.selected_id {
            let delete_btn: Element<'a, Message> = if app.notes_ui.confirm_delete {
                button(
                    container(
                        text("Confirm Delete")
                            .size(12.0)
                            .font(FONT_SEMIBOLD)
                            .color(Color::WHITE),
                    )
                    .height(Length::Fill)
                    .align_y(Alignment::Center),
                )
                .height(Length::Fixed(30.0))
                .padding([0, 10])
                .on_press(Message::NotesDelete(note_id.clone()))
                .style(move |_, _| button::Style {
                    background: Some(Background::Color(palette.danger)),
                    text_color: Color::WHITE,
                    border: Border {
                        radius: 6.0.into(),
                        ..Border::default()
                    },
                    ..button::Style::default()
                })
                .into()
            } else {
                toolbar_icon_btn(icons::TRASH, false, palette, Message::NotesArmDelete)
            };
            toolbar_actions = toolbar_actions.push(delete_btn);
        }

        let top_bar = container(
            row![title_input, toolbar_actions]
                .spacing(12)
                .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fixed(52.0))
        .padding([0, 16])
        .align_y(Alignment::Center)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg_elev)),
            ..container::Style::default()
        });

        let tags_input = text_input(
            "Tags (comma separated: ops, runbook)",
            &app.notes_ui.tags_input,
        )
        .on_input(Message::NotesTagsChanged)
        .size(12.0)
        .padding([4, 8])
        .width(Length::Fill)
        .style(move |_, _| text_input::Style {
            background: Background::Color(palette.bg_input),
            border: Border {
                width: 1.0,
                color: palette.border,
                radius: 6.0.into(),
            },
            icon: palette.fg_muted,
            placeholder: palette.placeholder,
            value: palette.fg,
            selection: palette.selection_bg,
        });
        let meta_bar = container(
            row![icons::icon(icons::TAG, 13.0, palette.fg_muted), tags_input,]
                .spacing(8)
                .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([8, 16])
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg)),
            ..container::Style::default()
        });

        let editor_widget = container(
            text_editor(&app.notes_ui.editor)
                .placeholder("Write Markdown notes here…")
                .on_action(Message::NotesEditorAction)
                .font(Font::MONOSPACE)
                .size(13.5)
                .height(Length::Fill)
                .style(editor_style(palette)),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(14);

        let preview_content: Element<'a, Message> = if app.notes_ui.preview_items.is_empty() {
            container(
                text("Markdown preview will appear here.")
                    .size(13.5)
                    .color(palette.fg_muted),
            )
            .padding(24)
            .into()
        } else {
            let md = markdown::view(
                &app.notes_ui.preview_items,
                markdown::Settings::with_text_size(14, app.theme()),
            )
            .map(Message::NotesLinkClicked);
            scrollable(container(md).padding([18, 24]).width(Length::Fill))
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        };

        let body: Element<'a, Message> = match app.notes_ui.view_mode {
            NotesViewMode::Edit => editor_widget.into(),
            NotesViewMode::Preview => preview_content,
            NotesViewMode::Split => row![
                container(editor_widget).width(Length::FillPortion(1)),
                v_divider(palette.border),
                container(preview_content).width(Length::FillPortion(1)),
            ]
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
        };

        column![
            top_bar,
            h_divider(palette.border),
            meta_bar,
            h_divider(palette.border),
            container(body)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(palette.bg)),
                    ..container::Style::default()
                }),
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    };

    row![master_pane, v_divider(palette.border), detail_pane]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn tag_chip<'a>(
    label: impl Into<String>,
    active: bool,
    palette: Palette,
    on_press: Message,
) -> Element<'a, Message> {
    let text_str: String = label.into();
    let fg = if active {
        Color::WHITE
    } else {
        palette.fg_muted
    };
    button(
        text(text_str)
            .size(11.5)
            .font(FONT_MEDIUM)
            .color(fg)
            .wrapping(text::Wrapping::None),
    )
    .padding([3, 9])
    .on_press(on_press)
    .style(move |_, status| button::Style {
        background: Some(Background::Color(if active {
            palette.primary_blue
        } else if matches!(status, button::Status::Hovered) {
            palette.hover
        } else {
            palette.bg_input
        })),
        border: Border {
            radius: 12.0.into(),
            ..Border::default()
        },
        ..button::Style::default()
    })
    .into()
}

fn format_short_date(raw: &str) -> String {
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(raw) {
        dt.with_timezone(&chrono::Local)
            .format("%b %d, %Y")
            .to_string()
    } else if raw.len() >= 10 {
        raw[..10].to_string()
    } else {
        raw.to_string()
    }
}
