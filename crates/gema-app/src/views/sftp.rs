//! Dual-pane SFTP browser: 1:1 Lintas host picker, 2-bar pane chrome, clickable folder breadcrumbs,
//! Compare directories, 4-column sortable table, shrink-wrapping Transfer Queue bar, Permissions switch matrix,
//! and IDE-like built-in file editor.

use std::collections::HashMap;
use std::path::Path;

use chrono::{Local, TimeZone};
use gema_sftp::{EntryKind, FileEntry, TransferDirection, TransferState};
use iced::keyboard::{self, key};
use iced::widget::{
    button, canvas, column, container, mouse_area, row, scrollable, space, stack, text,
    text_editor, Column, Row,
};
use iced::{
    mouse, window, Alignment, Background, Border, Color, Element, Font, Length, Padding, Point,
    Rectangle, Size, Task,
};

use crate::code_editor::{CodeEditor, EditorContent, LineNumbers, MONOSPACE_ADVANCE};
use crate::icons;
use crate::input::{editor_shortcut, match_editor_shortcut, EditorCommand};
use crate::os_badge::view_os_badge;
use crate::session_bridge::SftpPaneSide;
use crate::sftp_editor::{text_columns, SftpEditorDoc};
use crate::state::{
    entry_kind_label, opposite_sftp_side, ContextMenuItem, GemaApp, Message, SftpModalState,
    SftpPaneMode, SftpPaneState, SftpSortColumn, SftpTransferItem,
};
use crate::theme::{Palette, ThemeMode};
use crate::views::code_highlight::{CodeHighlightSettings, CodeLanguage};
use crate::views::{
    centered_icon, dialog_shell, dropdown_menu_card, field_card_style, h_divider, modern_field,
    modern_scrollable, modern_scrollable_horizontal, modern_toggler, pill_btn, resting_text_input,
    search_input_box, toolbar_icon_btn, transparent_btn, truncate_ellipsis, v_divider, FONT_MEDIUM,
    FONT_SEMIBOLD,
};

pub fn view_sftp_screen<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let panes = row![
        view_sftp_pane(app, palette, SftpPaneSide::Left),
        v_divider(palette.border),
        view_sftp_pane(app, palette, SftpPaneSide::Right),
    ]
    .width(Length::Fill)
    .height(Length::Fill);

    let mut root = Column::new()
        .width(Length::Fill)
        .height(Length::Fill)
        .push(container(panes).width(Length::Fill).height(Length::Fill));

    if !app.sftp.transfers.is_empty() {
        root = root
            .push(h_divider(palette.border))
            .push(view_transfer_bar(app, palette));
    }

    root.into()
}

fn view_sftp_pane<'a>(
    app: &'a GemaApp,
    palette: Palette,
    side: SftpPaneSide,
) -> Element<'a, Message> {
    let pane = app.sftp.pane(side);
    let opposite_pane = app.sftp.pane(opposite_sftp_side(side));

    if matches!(pane.mode, SftpPaneMode::Disconnected) || pane.host_picker_open {
        return container(view_host_picker(
            app,
            palette,
            side,
            pane.host_picker_open && !matches!(pane.mode, SftpPaneMode::Disconnected),
        ))
        .width(Length::FillPortion(1))
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg_elev)),
            ..container::Style::default()
        })
        .into();
    }

    if let SftpPaneMode::Connecting { host_label, .. } = &pane.mode {
        return container(view_connecting_pane(palette, side, host_label, pane))
            .width(Length::FillPortion(1))
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.bg)),
                ..container::Style::default()
            })
            .into();
    }

    let (target_icon, target_label) = match &pane.mode {
        SftpPaneMode::Local => (icons::HARD_DRIVE, "Local".to_string()),
        SftpPaneMode::Remote { host_label, .. } => (icons::SERVER, host_label.clone()),
        SftpPaneMode::Disconnected | SftpPaneMode::Connecting { .. } => unreachable!(),
    };

    let host_btn = button(
        container(
            row![
                icons::icon(target_icon, 14.0, palette.primary_blue),
                text(truncate_ellipsis(&target_label, 22))
                    .size(12.5)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg)
                    .wrapping(text::Wrapping::None),
                icons::icon(icons::CHEVRON_DOWN, 13.0, palette.fg_muted),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .height(Length::Fill)
        .align_y(Alignment::Center),
    )
    .height(Length::Fixed(32.0))
    .padding([0, 10])
    .on_press(Message::SftpToggleHostPicker(side, true))
    .style(move |_, status| button::Style {
        background: Some(Background::Color(
            if matches!(status, button::Status::Hovered) {
                palette.hover
            } else {
                palette.bg_input
            },
        )),
        text_color: palette.fg,
        border: Border {
            color: palette.border,
            width: 1.0,
            radius: 7.0.into(),
        },
        ..button::Style::default()
    });

    let search_box = search_input_box("Search files…", &pane.filter, 190.0, palette, move |q| {
        Message::SftpFilterChanged(side, q)
    });

    let hidden_active = pane.show_hidden;
    let hidden_btn = button(
        container(
            row![
                icons::icon(
                    if hidden_active {
                        icons::EYE
                    } else {
                        icons::EYE_OFF
                    },
                    13.5,
                    if hidden_active {
                        palette.primary_blue
                    } else {
                        palette.fg_muted
                    },
                ),
                text(".*")
                    .size(11.5)
                    .font(FONT_SEMIBOLD)
                    .color(if hidden_active {
                        palette.primary_blue
                    } else {
                        palette.fg_muted
                    }),
            ]
            .spacing(4)
            .align_y(Alignment::Center),
        )
        .height(Length::Fill)
        .align_y(Alignment::Center),
    )
    .height(Length::Fixed(28.0))
    .padding([0, 7])
    .on_press(Message::SftpToggleHidden(side))
    .style(move |_, status| button::Style {
        background: Some(Background::Color(if hidden_active {
            Color::from_rgba(0.11, 0.41, 1.0, 0.14)
        } else if matches!(status, button::Status::Hovered) {
            palette.hover
        } else {
            Color::TRANSPARENT
        })),
        border: Border {
            color: if hidden_active {
                Color::from_rgba(0.11, 0.41, 1.0, 0.35)
            } else {
                Color::TRANSPARENT
            },
            width: if hidden_active { 1.0 } else { 0.0 },
            radius: 6.0.into(),
        },
        ..button::Style::default()
    });

    let compare_active = app.sftp.compare_mode;
    let compare_btn = button(centered_icon(
        icons::GIT_COMPARE,
        14.0,
        if compare_active {
            palette.primary_blue
        } else {
            palette.fg_muted
        },
    ))
    .width(Length::Fixed(28.0))
    .height(Length::Fixed(28.0))
    .padding(0)
    .on_press(Message::SftpToggleCompare)
    .style(move |_, status| button::Style {
        background: Some(Background::Color(if compare_active {
            Color::from_rgba(0.11, 0.41, 1.0, 0.14)
        } else if matches!(status, button::Status::Hovered) {
            palette.hover
        } else {
            Color::TRANSPARENT
        })),
        border: Border {
            radius: 6.0.into(),
            ..Border::default()
        },
        ..button::Style::default()
    });

    let refresh_btn = button(centered_icon(
        icons::REFRESH,
        14.0,
        if pane.loading {
            palette.primary_blue
        } else {
            palette.fg_muted
        },
    ))
    .width(Length::Fixed(28.0))
    .height(Length::Fixed(28.0))
    .padding(0)
    .on_press(Message::SftpRefresh(side))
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
    });

    let actions_btn = button(
        container(
            row![
                text("Actions")
                    .size(12.5)
                    .font(FONT_MEDIUM)
                    .color(palette.fg),
                icons::icon(icons::CHEVRON_DOWN, 12.0, palette.fg_muted),
            ]
            .spacing(5)
            .align_y(Alignment::Center),
        )
        .height(Length::Fill)
        .align_y(Alignment::Center),
    )
    .height(Length::Fixed(30.0))
    .padding([0, 10])
    .on_press(Message::SftpToggleActionsMenu(side))
    .style(move |_, status| button::Style {
        background: Some(Background::Color(
            if pane.actions_menu_open || matches!(status, button::Status::Hovered) {
                palette.hover
            } else {
                palette.bg_input
            },
        )),
        text_color: palette.fg,
        border: Border {
            color: palette.border,
            width: 1.0,
            radius: 7.0.into(),
        },
        ..button::Style::default()
    });

    let row1_header = container(
        row![
            host_btn,
            search_box,
            space::horizontal(),
            hidden_btn,
            compare_btn,
            refresh_btn,
            actions_btn,
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fixed(44.0))
    .padding([6, 12])
    .align_y(Alignment::Center)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_elev)),
        ..container::Style::default()
    });

    let row2_breadcrumbs = view_breadcrumbs_bar(app, palette, side, pane);

    let table_body: Element<'a, Message> =
        view_entries_table(app, palette, side, pane, opposite_pane);

    let base = container(
        Column::new()
            .width(Length::Fill)
            .height(Length::Fill)
            .push(row1_header)
            .push(h_divider(palette.border))
            .push(row2_breadcrumbs)
            .push(h_divider(palette.border))
            .push(table_body),
    )
    .width(Length::Fill)
    .height(Length::Fill);

    if pane.actions_menu_open {
        let selected = pane.selected_entry();
        let can_transfer = selected.is_some_and(|e| e.kind == EntryKind::File)
            && ((pane.mode == SftpPaneMode::Local
                && matches!(opposite_pane.mode, SftpPaneMode::Remote { .. }))
                || (matches!(pane.mode, SftpPaneMode::Remote { .. })
                    && opposite_pane.mode == SftpPaneMode::Local));
        let transfer_label = if pane.mode == SftpPaneMode::Local {
            "Upload to Remote"
        } else {
            "Download to Local"
        };

        let mut items: Vec<(Option<&'static [u8]>, &str, bool, Message)> = Vec::new();
        if let Some(entry) = selected {
            items.push((
                Some(if entry.kind == EntryKind::Dir {
                    icons::FOLDER
                } else {
                    icons::FILE_TEXT
                }),
                if entry.kind == EntryKind::Dir {
                    "Open"
                } else {
                    "Edit in Gema"
                },
                false,
                Message::SftpActivateEntry(side, entry.clone()),
            ));
            if can_transfer {
                items.push((
                    Some(if pane.mode == SftpPaneMode::Local {
                        icons::UPLOAD
                    } else {
                        icons::DOWNLOAD
                    }),
                    transfer_label,
                    false,
                    Message::SftpStartTransfer(side),
                ));
            }
            items.push((
                Some(icons::PENCIL),
                "Rename",
                false,
                Message::SftpOpenRename(side, entry.clone()),
            ));
            items.push((
                Some(icons::LOCK),
                "Edit Permissions",
                false,
                Message::SftpOpenChmod(side, entry.clone()),
            ));
            items.push((
                Some(icons::TRASH),
                "Delete",
                true,
                Message::SftpOpenDelete(side, entry.clone()),
            ));
        }
        items.push((
            Some(icons::REFRESH),
            "Refresh",
            false,
            Message::SftpRefresh(side),
        ));
        items.push((
            Some(icons::FOLDER_PLUS),
            "New Folder",
            false,
            Message::SftpOpenNewFolder(side),
        ));
        items.push((
            Some(if pane.show_hidden {
                icons::EYE_OFF
            } else {
                icons::EYE
            }),
            if pane.show_hidden {
                "Hide Hidden Files"
            } else {
                "Show Hidden Files"
            },
            false,
            Message::SftpToggleHidden(side),
        ));
        items.push((
            Some(icons::CHECK_CIRCLE),
            "Select All",
            false,
            Message::SftpSelectAll(side),
        ));
        if matches!(pane.mode, SftpPaneMode::Remote { .. }) {
            items.push((
                Some(icons::CLOSE),
                "Close Connection",
                true,
                Message::SftpDisconnect(side),
            ));
        }

        let menu = dropdown_menu_card(215.0, palette, items);
        let backdrop = mouse_area(
            container(space::horizontal())
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .on_press(Message::SftpCloseMenus);

        let overlay = container(
            row![
                space::horizontal(),
                container(menu).padding(Padding {
                    top: 42.0,
                    right: 12.0,
                    bottom: 0.0,
                    left: 0.0,
                }),
            ]
            .width(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill);

        return stack![base, backdrop, overlay]
            .width(Length::FillPortion(1))
            .height(Length::Fill)
            .into();
    }

    if pane.bookmarks_menu_open {
        let bookmarks = app.sftp.current_bookmarks(side);
        let mut menu_col = Column::new().spacing(2);
        if bookmarks.is_empty() {
            menu_col = menu_col.push(
                container(
                    row![
                        icons::icon(icons::BOOKMARK, 13.0, palette.fg_muted),
                        text("No bookmarks saved")
                            .size(12.5)
                            .color(palette.fg_muted),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding([7, 10])
                .width(Length::Fill),
            );
        } else {
            for p in bookmarks {
                let target = p.clone();
                menu_col = menu_col.push(
                    button(
                        row![
                            icons::icon(icons::FOLDER, 13.0, palette.primary_blue),
                            text(truncate_ellipsis(p, 28))
                                .size(12.5)
                                .color(palette.fg)
                                .wrapping(text::Wrapping::None),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([7, 10])
                    .on_press(Message::SftpNavigateTo(side, target))
                    .style(transparent_btn(palette)),
                );
            }
        }
        let menu = container(menu_col)
            .width(Length::Fixed(240.0))
            .padding(5)
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.drawer_bg)),
                border: Border {
                    color: palette.border,
                    width: 1.0,
                    radius: 10.0.into(),
                },
                ..container::Style::default()
            });
        let backdrop = mouse_area(
            container(space::horizontal())
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .on_press(Message::SftpCloseMenus);
        let overlay = container(
            row![
                space::horizontal(),
                container(menu).padding(Padding {
                    top: 76.0,
                    right: 12.0,
                    bottom: 0.0,
                    left: 0.0,
                }),
            ]
            .width(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill);

        return stack![base, backdrop, overlay]
            .width(Length::FillPortion(1))
            .height(Length::Fill)
            .into();
    }

    container(base)
        .width(Length::FillPortion(1))
        .height(Length::Fill)
        .into()
}

/// The label and the folder of a button in the path bar.
type Crumb = (String, String);

/// Splits a path into its root and the folders below it.
fn breadcrumbs(path: &str, local: bool) -> (Crumb, Vec<Crumb>) {
    let bytes = path.as_bytes();
    let drive = local && bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    let share = local && path.starts_with(r"\\");
    let root = if drive {
        path[..2].to_string()
    } else if share {
        let names: Vec<_> = path[2..].split('\\').take(2).collect();
        format!(r"\\{}", names.join(r"\"))
    } else {
        String::new()
    };
    let windows = drive || share;
    let separator = if windows { '\\' } else { '/' };
    let is_separator = |c: char| c == '/' || (windows && c == '\\');

    let mut running = root.clone();
    let crumbs = path[root.len()..]
        .split(is_separator)
        .filter(|name| !name.is_empty())
        .map(|name| {
            running.push(separator);
            running.push_str(name);
            (name.to_string(), running.clone())
        })
        .collect();
    let target = format!("{root}{separator}");
    let label = if windows { root } else { target.clone() };
    ((label, target), crumbs)
}

fn view_breadcrumbs_bar<'a>(
    app: &'a GemaApp,
    palette: Palette,
    side: SftpPaneSide,
    pane: &'a SftpPaneState,
) -> Element<'a, Message> {
    let can_back = !pane.history_back.is_empty();
    let can_forward = !pane.history_forward.is_empty();

    let mut back_btn = button(centered_icon(
        icons::CHEVRON_LEFT,
        14.0,
        if can_back {
            palette.fg
        } else {
            Color::from_rgba(
                palette.fg_muted.r,
                palette.fg_muted.g,
                palette.fg_muted.b,
                0.4,
            )
        },
    ))
    .width(Length::Fixed(24.0))
    .height(Length::Fixed(24.0))
    .padding(0)
    .style(transparent_btn(palette));
    if can_back {
        back_btn = back_btn.on_press(Message::SftpNavigateBack(side));
    }

    let mut fwd_btn = button(centered_icon(
        icons::CHEVRON_RIGHT,
        14.0,
        if can_forward {
            palette.fg
        } else {
            Color::from_rgba(
                palette.fg_muted.r,
                palette.fg_muted.g,
                palette.fg_muted.b,
                0.4,
            )
        },
    ))
    .width(Length::Fixed(24.0))
    .height(Length::Fixed(24.0))
    .padding(0)
    .style(transparent_btn(palette));
    if can_forward {
        fwd_btn = fwd_btn.on_press(Message::SftpNavigateForward(side));
    }

    let is_local = pane.mode == SftpPaneMode::Local;
    let ((root, root_target), parts) = breadcrumbs(&pane.current_path, is_local);
    let mut crumbs = Row::new().spacing(2).align_y(Alignment::Center);

    let root_btn = button(text(root).size(12.0).font(FONT_SEMIBOLD).color(palette.fg))
        .padding([2, 6])
        .on_press(Message::SftpNavigateTo(side, root_target))
        .style(transparent_btn(palette));
    crumbs = crumbs.push(root_btn);

    let max_parts = parts.len();
    for (idx, (part, target)) in parts.into_iter().enumerate() {
        crumbs = crumbs.push(icons::icon(
            icons::CHEVRON_RIGHT,
            11.0,
            Color::from_rgba(
                palette.fg_muted.r,
                palette.fg_muted.g,
                palette.fg_muted.b,
                0.5,
            ),
        ));
        let is_last = idx + 1 == max_parts;
        crumbs = crumbs.push(
            button(
                row![
                    icons::icon(icons::FOLDER, 12.0, palette.primary_blue),
                    text(part)
                        .size(12.0)
                        .font(FONT_MEDIUM)
                        .color(if is_last {
                            palette.fg
                        } else {
                            palette.fg_muted
                        })
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            )
            .padding([2, 6])
            .on_press(Message::SftpNavigateTo(side, target))
            .style(transparent_btn(palette)),
        );
    }

    let bookmarked = app.sftp.is_bookmarked(side);
    let star_btn = button(centered_icon(
        if bookmarked {
            icons::STAR_FILLED
        } else {
            icons::STAR
        },
        13.5,
        if bookmarked {
            Color::from_rgb(0.96, 0.62, 0.04)
        } else {
            palette.fg_muted
        },
    ))
    .width(Length::Fixed(24.0))
    .height(Length::Fixed(24.0))
    .padding(0)
    .on_press(Message::SftpToggleBookmarkCurrent(side))
    .style(transparent_btn(palette));

    let bookmarks_btn = button(centered_icon(
        if bookmarked || !app.sftp.current_bookmarks(side).is_empty() {
            icons::BOOKMARK_FILLED
        } else {
            icons::BOOKMARK
        },
        13.5,
        if pane.bookmarks_menu_open {
            palette.primary_blue
        } else {
            palette.fg_muted
        },
    ))
    .width(Length::Fixed(24.0))
    .height(Length::Fixed(24.0))
    .padding(0)
    .on_press(Message::SftpToggleBookmarksMenu(side))
    .style(transparent_btn(palette));

    container(
        row![
            back_btn,
            fwd_btn,
            scrollable(crumbs)
                .direction(scrollable::Direction::Horizontal(
                    scrollable::Scrollbar::hidden()
                ))
                .width(Length::Fill),
            star_btn,
            bookmarks_btn,
        ]
        .spacing(4)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fixed(32.0))
    .padding([4, 12])
    .align_y(Alignment::Center)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg)),
        ..container::Style::default()
    })
    .into()
}

fn view_connecting_pane<'a>(
    palette: Palette,
    side: SftpPaneSide,
    host_label: &'a str,
    pane: &'a SftpPaneState,
) -> Element<'a, Message> {
    let steps = ["Connecting", "Host Key", "Auth", "SFTP"];
    let cur_step = pane.connect_step.min(steps.len() - 1);

    let mut stepper = Row::new().spacing(0).align_y(Alignment::Center);
    for (i, label) in steps.iter().enumerate() {
        let done = i < cur_step;
        let active = i == cur_step;
        let node_color = if done {
            Color::from_rgb(0.06, 0.72, 0.51)
        } else if active {
            Color::from_rgb(0.11, 0.45, 1.0)
        } else {
            palette.bg_input
        };
        let node_icon: Element<'a, Message> = if done {
            centered_icon(icons::CHECK, 12.0, Color::WHITE)
        } else if active {
            centered_icon(icons::REFRESH, 12.0, Color::WHITE)
        } else {
            container(space::horizontal())
                .width(Length::Fixed(6.0))
                .height(Length::Fixed(6.0))
                .style(move |_| container::Style {
                    background: Some(Background::Color(palette.fg_muted)),
                    border: Border {
                        radius: 3.0.into(),
                        ..Border::default()
                    },
                    ..container::Style::default()
                })
                .into()
        };

        let circle = container(node_icon)
            .width(Length::Fixed(24.0))
            .height(Length::Fixed(24.0))
            .center_x(Length::Fixed(24.0))
            .center_y(Length::Fixed(24.0))
            .style(move |_| container::Style {
                background: Some(Background::Color(node_color)),
                border: Border {
                    width: if done || active { 0.0 } else { 1.5 },
                    color: palette.border,
                    radius: 12.0.into(),
                },
                ..container::Style::default()
            });

        stepper = stepper.push(
            column![
                circle,
                text(*label)
                    .size(11.0)
                    .font(if active { FONT_SEMIBOLD } else { FONT_MEDIUM })
                    .color(if done || active {
                        palette.fg
                    } else {
                        palette.fg_muted
                    }),
            ]
            .spacing(6)
            .align_x(Alignment::Center),
        );

        if i + 1 < steps.len() {
            let line_col = if done {
                Color::from_rgb(0.06, 0.72, 0.51)
            } else {
                palette.border
            };
            stepper = stepper.push(
                container(space::horizontal())
                    .width(Length::Fixed(42.0))
                    .height(Length::Fixed(2.0))
                    .style(move |_| container::Style {
                        background: Some(Background::Color(line_col)),
                        ..container::Style::default()
                    }),
            );
        }
    }

    let mut log_col = Column::new().spacing(4).width(Length::Fill);
    for line in &pane.connection_logs {
        log_col = log_col.push(
            row![
                text("➜")
                    .size(11.5)
                    .font(Font::MONOSPACE)
                    .color(palette.accent),
                text(line)
                    .size(11.5)
                    .font(Font::MONOSPACE)
                    .color(palette.fg_muted),
            ]
            .spacing(8),
        );
    }

    let console = container(
        modern_scrollable(log_col, palette)
            .width(Length::Fill)
            .height(Length::Fixed(120.0)),
    )
    .width(Length::Fixed(420.0))
    .padding([12, 14])
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_elev)),
        border: Border {
            color: palette.border,
            width: 1.0,
            radius: 10.0.into(),
        },
        ..container::Style::default()
    });

    container(
        column![
            text(format!("Connecting to {host_label}"))
                .size(15.5)
                .font(FONT_SEMIBOLD)
                .color(palette.fg),
            stepper,
            console,
            pill_btn(
                None,
                "Cancel",
                palette.bg_input,
                palette.hover,
                palette.fg,
                palette.border,
                Message::SftpCancelConnect(side),
            ),
        ]
        .spacing(16)
        .align_x(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .center_x(Length::Fill)
    .center_y(Length::Fill)
    .padding(24)
    .into()
}

fn view_host_picker<'a>(
    app: &'a GemaApp,
    palette: Palette,
    side: SftpPaneSide,
    allow_back: bool,
) -> Element<'a, Message> {
    let pane = app.sftp.pane(side);

    let mut hdr = Row::new().spacing(10).align_y(Alignment::Center);
    if allow_back {
        hdr = hdr.push(
            button(centered_icon(icons::ARROW_LEFT, 16.0, palette.fg))
                .width(Length::Fixed(30.0))
                .height(Length::Fixed(30.0))
                .padding(0)
                .on_press(Message::SftpToggleHostPicker(side, false))
                .style(transparent_btn(palette)),
        );
    }
    hdr = hdr
        .push(
            column![
                text("Select Host")
                    .size(14.5)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg),
                text("Workspace").size(11.0).color(palette.fg_muted),
            ]
            .spacing(1)
            .width(Length::Fill),
        )
        .push(pill_btn(
            Some(icons::HARD_DRIVE),
            "Local",
            palette.primary_blue,
            palette.primary_btn_hover,
            Color::WHITE,
            Color::TRANSPARENT,
            Message::SftpSelectLocal(side),
        ));

    let header_bar = container(hdr)
        .width(Length::Fill)
        .padding([10, 16])
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg_elev)),
            ..container::Style::default()
        });

    let search_bar = container(search_input_box(
        "Search",
        &pane.host_picker_search,
        360.0,
        palette,
        move |q| Message::SftpHostPickerSearch(side, q),
    ))
    .width(Length::Fill)
    .padding([8, 16]);

    let q = pane.host_picker_search.trim().to_ascii_lowercase();
    let mut body = Column::new()
        .spacing(8)
        .padding([12, 16])
        .width(Length::Fill);

    if let Some(gid) = &pane.host_picker_group_id {
        let group_name = app
            .groups
            .iter()
            .find(|g| &g.id == gid)
            .map(|g| g.name.as_str())
            .unwrap_or("Group");
        body = body.push(
            button(
                row![
                    icons::icon(icons::ARROW_LEFT, 13.0, palette.primary_blue),
                    text(format!("All Groups / {group_name}"))
                        .size(12.0)
                        .font(FONT_MEDIUM)
                        .color(palette.primary_blue),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([4, 8])
            .on_press(Message::SftpHostPickerSelectGroup(side, None))
            .style(transparent_btn(palette)),
        );
    } else if q.is_empty() && !app.groups.is_empty() {
        body = body.push(
            text("GROUPS")
                .size(11.0)
                .font(FONT_SEMIBOLD)
                .color(palette.fg_muted),
        );
        for grp in &app.groups {
            let host_count = app
                .hosts
                .iter()
                .filter(|h| h.group_id.as_deref() == Some(grp.id.as_str()))
                .count();
            let gid = grp.id.clone();
            let icon_tile = container(centered_icon(icons::GRID, 16.0, palette.primary_blue))
                .width(Length::Fixed(34.0))
                .height(Length::Fixed(34.0))
                .style(move |_| container::Style {
                    background: Some(Background::Color(Color::from_rgba(0.11, 0.41, 1.0, 0.14))),
                    border: Border {
                        radius: 8.0.into(),
                        ..Border::default()
                    },
                    ..container::Style::default()
                });

            body = body.push(
                button(
                    row![
                        icon_tile,
                        column![
                            text(&grp.name)
                                .size(13.0)
                                .font(FONT_SEMIBOLD)
                                .color(palette.fg),
                            text(format!("{host_count} Hosts"))
                                .size(11.0)
                                .color(palette.fg_muted),
                        ]
                        .spacing(1)
                        .width(Length::Fill),
                        icons::icon(icons::CHEVRON_RIGHT, 14.0, palette.fg_muted),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([6, 8])
                .on_press(Message::SftpHostPickerSelectGroup(side, Some(gid)))
                .style(transparent_btn(palette)),
            );
        }
    }

    body = body.push(
        text("HOSTS")
            .size(11.0)
            .font(FONT_SEMIBOLD)
            .color(palette.fg_muted),
    );

    let hosts: Vec<_> = app
        .hosts
        .iter()
        .filter(|h| {
            if let Some(gid) = &pane.host_picker_group_id {
                if h.group_id.as_deref() != Some(gid.as_str()) {
                    return false;
                }
            }
            if q.is_empty() {
                return true;
            }
            h.label.to_ascii_lowercase().contains(&q)
                || h.address.to_ascii_lowercase().contains(&q)
                || h.tags.iter().any(|t| t.to_ascii_lowercase().contains(&q))
        })
        .collect();

    if hosts.is_empty() {
        body = body.push(
            container(
                text("No matching SSH hosts found. Add hosts under Workspace → Hosts.")
                    .size(12.5)
                    .color(palette.fg_muted),
            )
            .padding([12, 4]),
        );
    } else {
        for host in hosts {
            let host_id = host.id.clone();
            let badge = view_os_badge(
                host.os_hint.as_deref(),
                &host.label,
                &host.address,
                &host.tags,
                palette,
                (32.0, 18.0, 8.0),
            );
            let mut sub_parts = vec![
                "ssh".to_string(),
                host.username.as_deref().unwrap_or("default").to_string(),
            ];
            if !host.tags.is_empty() {
                sub_parts.push(host.tags.join(", "));
            }
            let sub = sub_parts.join(", ");

            body = body.push(
                button(
                    row![
                        badge,
                        column![
                            text(&host.label)
                                .size(13.5)
                                .font(FONT_SEMIBOLD)
                                .color(palette.fg)
                                .wrapping(text::Wrapping::None),
                            text(truncate_ellipsis(&sub, 42))
                                .size(11.0)
                                .color(palette.fg_muted)
                                .wrapping(text::Wrapping::None),
                        ]
                        .spacing(1)
                        .width(Length::Fill),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([6, 8])
                .on_press(Message::SftpConnectHost(side, host_id))
                .style(transparent_btn(palette)),
            );
        }
    }

    Column::new()
        .width(Length::Fill)
        .height(Length::Fill)
        .push(header_bar)
        .push(h_divider(palette.border))
        .push(search_bar)
        .push(h_divider(palette.border))
        .push(
            modern_scrollable(body, palette)
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .into()
}

fn sort_header_btn<'a>(
    label: &str,
    column: SftpSortColumn,
    active_col: SftpSortColumn,
    sort_asc: bool,
    right_align: bool,
    palette: Palette,
    side: SftpPaneSide,
) -> Element<'a, Message> {
    let active = active_col == column;
    let mut row_el = Row::new().spacing(4).align_y(Alignment::Center);
    if right_align {
        row_el = row_el.push(space::horizontal());
    }
    row_el = row_el.push(
        text(label.to_string())
            .size(10.5)
            .font(FONT_SEMIBOLD)
            .color(if active { palette.fg } else { palette.fg_muted }),
    );
    if active {
        row_el = row_el.push(icons::icon(
            if sort_asc {
                icons::CHEVRON_UP
            } else {
                icons::CHEVRON_DOWN
            },
            11.0,
            palette.fg_muted,
        ));
    }

    button(row_el)
        .width(Length::Fill)
        .padding([5, 6])
        .on_press(Message::SftpToggleSort(side, column))
        .style(transparent_btn(palette))
        .into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CompareMark {
    Unique,
    SizeDiffers,
}

fn entry_file_icon<'a>(entry: &FileEntry, palette: Palette) -> Element<'a, Message> {
    match entry.kind {
        EntryKind::Dir => icons::icon(icons::FOLDER, 15.0, palette.primary_blue),
        EntryKind::Symlink => icons::icon(icons::LINK, 14.0, palette.accent),
        EntryKind::File | EntryKind::Other => {
            let ext = Path::new(&entry.name)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            match ext.as_str() {
                "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "go" | "json" | "toml" | "yaml"
                | "yml" | "sh" | "bash" | "html" | "css" => {
                    icons::icon(icons::FILE_CODE, 14.0, Color::from_rgb(0.22, 0.74, 0.97))
                }
                "md" | "txt" | "log" | "conf" | "ini" | "env" => {
                    icons::icon(icons::FILE_TEXT, 14.0, palette.fg_muted)
                }
                _ => icons::icon(icons::FILE, 14.0, palette.fg_muted),
            }
        }
    }
}

fn view_entries_table<'a>(
    app: &'a GemaApp,
    palette: Palette,
    side: SftpPaneSide,
    pane: &'a SftpPaneState,
    opposite_pane: &'a SftpPaneState,
) -> Element<'a, Message> {
    let entries = pane.visible_entries();

    let mut opposite_map: HashMap<&str, (u64, EntryKind)> = HashMap::new();
    let compare_ready = app.sftp.compare_mode
        && matches!(pane.mode, SftpPaneMode::Local | SftpPaneMode::Remote { .. })
        && matches!(
            opposite_pane.mode,
            SftpPaneMode::Local | SftpPaneMode::Remote { .. }
        );
    if compare_ready {
        for oe in opposite_pane.visible_entries() {
            opposite_map.insert(oe.name.as_str(), (oe.size, oe.kind));
        }
    }

    let table_header = container(
        row![
            container(sort_header_btn(
                "NAME",
                SftpSortColumn::Name,
                pane.sort_column,
                pane.sort_asc,
                false,
                palette,
                side,
            ))
            .width(Length::Fill),
            container(sort_header_btn(
                "DATE MODIFIED",
                SftpSortColumn::Modified,
                pane.sort_column,
                pane.sort_asc,
                false,
                palette,
                side,
            ))
            .width(Length::Fixed(140.0)),
            container(sort_header_btn(
                "SIZE",
                SftpSortColumn::Size,
                pane.sort_column,
                pane.sort_asc,
                true,
                palette,
                side,
            ))
            .width(Length::Fixed(82.0)),
            container(sort_header_btn(
                "KIND",
                SftpSortColumn::Kind,
                pane.sort_column,
                pane.sort_asc,
                false,
                palette,
                side,
            ))
            .width(Length::Fixed(68.0)),
        ]
        .spacing(4)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fixed(28.0))
    .padding([0, 8])
    .align_y(Alignment::Center)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_elev)),
        ..container::Style::default()
    });

    let mut rows_col = Column::new().spacing(0).width(Length::Fill);

    if let Some(err) = &pane.error {
        rows_col = rows_col.push(
            container(text(err).size(12.5).color(palette.danger))
                .padding([8, 12])
                .width(Length::Fill),
        );
    }

    let has_parent = pane.current_path.len() > 1
        && !(pane.current_path.len() == 3 && pane.current_path.ends_with(":\\"));
    if has_parent {
        let parent_row = button(
            row![
                icons::icon(icons::FOLDER, 15.0, palette.primary_blue),
                text("..")
                    .size(12.5)
                    .font(FONT_MEDIUM)
                    .color(palette.fg)
                    .width(Length::Fill),
                text("—")
                    .size(11.5)
                    .color(palette.fg_muted)
                    .width(Length::Fixed(140.0)),
                text("").size(11.5).width(Length::Fixed(82.0)),
                text("folder")
                    .size(11.5)
                    .color(palette.fg_muted)
                    .width(Length::Fixed(68.0)),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([7, 12])
        .on_press(Message::SftpNavigateUp(side))
        .style(transparent_btn(palette));

        rows_col = rows_col
            .push(parent_row)
            .push(h_divider(Color::from_rgba(1.0, 1.0, 1.0, 0.04)));
    }

    let row_divider_color = if palette.mode == crate::theme::ThemeMode::Dark {
        Color::from_rgba(1.0, 1.0, 1.0, 0.04)
    } else {
        Color::from_rgba(0.0, 0.0, 0.0, 0.05)
    };

    if entries.is_empty() && !pane.loading {
        let hidden_count = if !pane.show_hidden && pane.filter.trim().is_empty() {
            pane.entries
                .iter()
                .filter(|e| e.name.starts_with('.'))
                .count()
        } else {
            0
        };
        let empty_content: Element<'a, Message> = if hidden_count > 0 {
            column![
                text(format!(
                    "Directory has {hidden_count} hidden item(s) (e.g. .env)"
                ))
                .size(12.5)
                .color(palette.fg_muted),
                pill_btn(
                    Some(icons::EYE),
                    "Show Hidden Files",
                    palette.bg_input,
                    palette.hover,
                    palette.primary_blue,
                    palette.border,
                    Message::SftpToggleHidden(side),
                ),
            ]
            .spacing(10)
            .align_x(Alignment::Center)
            .into()
        } else {
            text(if pane.filter.trim().is_empty() {
                "Directory is empty"
            } else {
                "No matching entries"
            })
            .size(12.5)
            .color(palette.fg_muted)
            .into()
        };
        rows_col = rows_col.push(
            container(empty_content)
                .padding(24)
                .width(Length::Fill)
                .center_x(Length::Fill),
        );
    } else {
        let can_transfer_opposite = (pane.mode == SftpPaneMode::Local
            && matches!(opposite_pane.mode, SftpPaneMode::Remote { .. }))
            || (matches!(pane.mode, SftpPaneMode::Remote { .. })
                && opposite_pane.mode == SftpPaneMode::Local);

        for entry in entries {
            let is_selected = pane.selected_path.as_deref() == Some(entry.path.as_str())
                || pane.selected_paths.contains(&entry.path);
            let compare_mark = if compare_ready {
                match opposite_map.get(entry.name.as_str()) {
                    None => Some(CompareMark::Unique),
                    Some((opp_size, opp_kind))
                        if *opp_kind != entry.kind
                            || (entry.kind == EntryKind::File && *opp_size != entry.size) =>
                    {
                        Some(CompareMark::SizeDiffers)
                    }
                    _ => None,
                }
            } else {
                None
            };

            let rwx = entry.mode.map(format_rwx).unwrap_or_default();
            let modified_str = entry
                .modified_epoch
                .map(format_epoch)
                .unwrap_or_else(|| "—".to_string());
            let size_str = if entry.kind == EntryKind::Dir {
                "—".to_string()
            } else {
                format_bytes(entry.size)
            };
            let kind_str = entry_kind_label(entry);

            let mut name_meta = Column::new().spacing(1).push(
                text(truncate_ellipsis(&entry.name, 40))
                    .size(12.0)
                    .font(FONT_MEDIUM)
                    .color(palette.fg)
                    .wrapping(text::Wrapping::None),
            );
            if !rwx.is_empty() {
                name_meta = name_meta.push(
                    text(rwx)
                        .size(9.5)
                        .font(Font::MONOSPACE)
                        .color(palette.fg_muted)
                        .wrapping(text::Wrapping::None),
                );
            }

            let mut name_cell = row![
                entry_file_icon(entry, palette),
                container(name_meta.width(Length::Fill))
                    .width(Length::Fill)
                    .clip(true),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .width(Length::Fill);

            if let Some(mark) = compare_mark {
                let (tag, fg_col, bg_col) = match mark {
                    CompareMark::Unique => (
                        "Only here",
                        Color::from_rgb(0.20, 0.83, 0.60),
                        Color::from_rgba(0.06, 0.72, 0.51, 0.16),
                    ),
                    CompareMark::SizeDiffers => (
                        "Size differs",
                        Color::from_rgb(0.98, 0.75, 0.14),
                        Color::from_rgba(0.96, 0.62, 0.04, 0.16),
                    ),
                };
                name_cell = name_cell.push(
                    container(text(tag).size(9.5).font(FONT_SEMIBOLD).color(fg_col))
                        .padding([1, 6])
                        .style(move |_| container::Style {
                            background: Some(Background::Color(bg_col)),
                            border: Border {
                                radius: 4.0.into(),
                                ..Border::default()
                            },
                            ..container::Style::default()
                        }),
                );
            }

            let row_bg_idle = if is_selected {
                palette.selected
            } else {
                match compare_mark {
                    Some(CompareMark::Unique) => Color::from_rgba(0.06, 0.72, 0.51, 0.07),
                    Some(CompareMark::SizeDiffers) => Color::from_rgba(0.96, 0.62, 0.04, 0.08),
                    None => Color::TRANSPARENT,
                }
            };

            let row_btn = button(
                row![
                    name_cell,
                    text(modified_str)
                        .size(11.5)
                        .color(palette.fg_muted)
                        .width(Length::Fixed(140.0))
                        .wrapping(text::Wrapping::None),
                    container(
                        text(size_str)
                            .size(11.5)
                            .font(Font::MONOSPACE)
                            .color(palette.fg_muted)
                            .wrapping(text::Wrapping::None),
                    )
                    .width(Length::Fixed(82.0))
                    .align_x(iced::alignment::Horizontal::Right),
                    container(
                        text(kind_str)
                            .size(11.5)
                            .color(palette.fg_muted)
                            .wrapping(text::Wrapping::None),
                    )
                    .width(Length::Fixed(68.0))
                    .padding(Padding {
                        top: 0.0,
                        right: 0.0,
                        bottom: 0.0,
                        left: 8.0,
                    }),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([5, 12])
            .on_press(Message::SftpRowClick(side, entry.clone()))
            .style(move |_, status| button::Style {
                background: Some(Background::Color(if is_selected {
                    palette.selected
                } else if matches!(status, button::Status::Hovered) {
                    palette.hover
                } else {
                    row_bg_idle
                })),
                text_color: palette.fg,
                border: Border::default(),
                ..button::Style::default()
            });

            let mut ctx_items = vec![ContextMenuItem {
                label: if entry.kind == EntryKind::Dir {
                    "Open".into()
                } else {
                    "Edit in Gema".into()
                },
                icon: Some(if entry.kind == EntryKind::Dir {
                    icons::FOLDER
                } else {
                    icons::FILE_TEXT
                }),
                divider_before: false,
                danger: false,
                action: Box::new(Message::SftpActivateEntry(side, entry.clone())),
            }];
            if can_transfer_opposite && entry.kind == EntryKind::File {
                ctx_items.push(ContextMenuItem {
                    label: if pane.mode == SftpPaneMode::Local {
                        "Upload to Remote".into()
                    } else {
                        "Download to Local".into()
                    },
                    icon: Some(if pane.mode == SftpPaneMode::Local {
                        icons::UPLOAD
                    } else {
                        icons::DOWNLOAD
                    }),
                    divider_before: false,
                    danger: false,
                    action: Box::new(Message::SftpStartTransfer(side)),
                });
            }
            ctx_items.extend([
                ContextMenuItem {
                    label: "Rename".into(),
                    icon: Some(icons::PENCIL),
                    divider_before: true,
                    danger: false,
                    action: Box::new(Message::SftpOpenRename(side, entry.clone())),
                },
                ContextMenuItem {
                    label: "Edit Permissions".into(),
                    icon: Some(icons::LOCK),
                    divider_before: false,
                    danger: false,
                    action: Box::new(Message::SftpOpenChmod(side, entry.clone())),
                },
                ContextMenuItem {
                    label: "New Folder".into(),
                    icon: Some(icons::FOLDER_PLUS),
                    divider_before: true,
                    danger: false,
                    action: Box::new(Message::SftpOpenNewFolder(side)),
                },
                ContextMenuItem {
                    label: "Refresh".into(),
                    icon: Some(icons::REFRESH),
                    divider_before: false,
                    danger: false,
                    action: Box::new(Message::SftpRefresh(side)),
                },
                ContextMenuItem {
                    label: if pane.show_hidden {
                        "Hide Hidden Files".into()
                    } else {
                        "Show Hidden Files".into()
                    },
                    icon: Some(if pane.show_hidden {
                        icons::EYE_OFF
                    } else {
                        icons::EYE
                    }),
                    divider_before: false,
                    danger: false,
                    action: Box::new(Message::SftpToggleHidden(side)),
                },
                ContextMenuItem {
                    label: "Delete".into(),
                    icon: Some(icons::TRASH),
                    divider_before: true,
                    danger: true,
                    action: Box::new(Message::SftpOpenDelete(side, entry.clone())),
                },
            ]);

            rows_col = rows_col
                .push(mouse_area(row_btn).on_right_press(Message::OpenContextMenu(ctx_items)))
                .push(h_divider(row_divider_color));
        }
    }

    let empty_area_ctx_items = vec![
        ContextMenuItem {
            label: "New Folder".into(),
            icon: Some(icons::FOLDER_PLUS),
            divider_before: false,
            danger: false,
            action: Box::new(Message::SftpOpenNewFolder(side)),
        },
        ContextMenuItem {
            label: "Refresh".into(),
            icon: Some(icons::REFRESH),
            divider_before: false,
            danger: false,
            action: Box::new(Message::SftpRefresh(side)),
        },
        ContextMenuItem {
            label: if pane.show_hidden {
                "Hide Hidden Files".into()
            } else {
                "Show Hidden Files".into()
            },
            icon: Some(if pane.show_hidden {
                icons::EYE_OFF
            } else {
                icons::EYE
            }),
            divider_before: true,
            danger: false,
            action: Box::new(Message::SftpToggleHidden(side)),
        },
    ];

    Column::new()
        .width(Length::Fill)
        .height(Length::Fill)
        .push(table_header)
        .push(h_divider(palette.border))
        .push(
            mouse_area(
                modern_scrollable(rows_col, palette)
                    .width(Length::Fill)
                    .height(Length::Fill),
            )
            .on_right_press(Message::OpenContextMenu(empty_area_ctx_items)),
        )
        .into()
}

fn view_transfer_bar<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let has_finished = app.sftp.transfers.iter().any(|t| {
        matches!(
            t.progress.state,
            TransferState::Completed | TransferState::Failed | TransferState::Cancelled
        )
    });

    let mut header = row![
        text(format!("Transfers ({})", app.sftp.transfers.len()))
            .size(12.0)
            .font(FONT_SEMIBOLD)
            .color(palette.fg),
        space::horizontal(),
    ]
    .align_y(Alignment::Center);

    if has_finished {
        header = header.push(
            button(
                row![
                    icons::icon(icons::TRASH, 11.5, palette.fg_muted),
                    text("Clear finished").size(11.0).color(palette.fg_muted),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            )
            .padding([3, 8])
            .on_press(Message::SftpClearFinishedTransfers)
            .style(transparent_btn(palette)),
        );
    }

    let mut list = Column::new().spacing(4);
    for item in &app.sftp.transfers {
        list = list.push(view_transfer_row(palette, item));
    }

    container(
        column![
            header,
            container(
                modern_scrollable(list, palette)
                    .width(Length::Fill)
                    .height(Length::Shrink),
            )
            .max_height(112.0)
            .width(Length::Fill),
        ]
        .spacing(6),
    )
    .width(Length::Fill)
    .padding([8, 16])
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_elev)),
        ..container::Style::default()
    })
    .into()
}

fn view_transfer_row<'a>(palette: Palette, item: &'a SftpTransferItem) -> Element<'a, Message> {
    let p = &item.progress;
    let (dir_icon, dir_color) = match p.direction {
        TransferDirection::Upload => (icons::ARROW_UP, palette.accent),
        TransferDirection::Download => (icons::DOWNLOAD, palette.ok),
    };
    let ratio = if p.total_bytes > 0 {
        (p.bytes_transferred as f32 / p.total_bytes as f32).clamp(0.0, 1.0)
    } else if p.state == TransferState::Completed {
        1.0
    } else {
        0.0
    };
    let pct = (ratio * 100.0).round() as u32;
    let bar_fill_pct = (pct as u16).max(if p.state == TransferState::Completed {
        100
    } else {
        2
    });
    let bar_color = match p.state {
        TransferState::Completed => palette.ok,
        TransferState::Failed => palette.danger,
        TransferState::Cancelled => palette.warn,
        _ => palette.accent,
    };

    let bar_track = container(
        row![
            container(space::horizontal())
                .width(Length::FillPortion(bar_fill_pct))
                .height(Length::Fixed(6.0))
                .style(move |_| container::Style {
                    background: Some(Background::Color(bar_color)),
                    border: Border {
                        radius: 3.0.into(),
                        ..Border::default()
                    },
                    ..container::Style::default()
                }),
            space::horizontal().width(Length::FillPortion(
                100u16.saturating_sub(bar_fill_pct).max(1)
            )),
        ]
        .width(Length::Fill),
    )
    .width(Length::Fixed(100.0))
    .height(Length::Fixed(6.0))
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_input)),
        border: Border {
            radius: 3.0.into(),
            ..Border::default()
        },
        ..container::Style::default()
    });

    let bytes_progress = text(format!(
        "{} / {}",
        format_bytes(p.bytes_transferred),
        format_bytes(p.total_bytes)
    ))
    .size(11.0)
    .color(palette.fg_muted);

    let speed_str = if p.state == TransferState::Transferring {
        format!("{}/s", format_bytes(p.speed_bytes_per_sec))
    } else {
        String::new()
    };

    let mut row_el = row![
        icons::icon(dir_icon, 14.0, dir_color),
        text(truncate_ellipsis(&p.filename, 30))
            .size(12.0)
            .font(FONT_MEDIUM)
            .color(palette.fg)
            .wrapping(text::Wrapping::None),
        bytes_progress,
        space::horizontal(),
        text(speed_str)
            .size(11.0)
            .font(Font::MONOSPACE)
            .color(palette.fg_muted)
            .width(Length::Fixed(70.0)),
        bar_track,
        text(format!("{pct}%"))
            .size(11.0)
            .font(FONT_SEMIBOLD)
            .color(palette.fg)
            .width(Length::Fixed(36.0)),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    match p.state {
        TransferState::Queued | TransferState::Transferring => {
            row_el = row_el.push(toolbar_icon_btn(
                icons::CLOSE,
                false,
                palette,
                Message::SftpCancelTransfer(p.id.clone()),
            ));
        }
        TransferState::Completed => {
            row_el = row_el.push(
                row![
                    icons::icon(icons::CHECK_CIRCLE, 13.0, palette.ok),
                    text("Completed").size(11.0).color(palette.ok),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            );
        }
        TransferState::Failed => {
            row_el = row_el.push(
                row![
                    icons::icon(icons::X_CIRCLE, 13.0, palette.danger),
                    text("Failed").size(11.0).color(palette.danger),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            );
        }
        TransferState::Cancelled => {
            row_el = row_el.push(
                row![
                    icons::icon(icons::X_CIRCLE, 13.0, palette.fg_muted),
                    text("Cancelled").size(11.0).color(palette.fg_muted),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            );
        }
    }

    container(row_el).padding([4, 8]).width(Length::Fill).into()
}

pub fn view_sftp_modal<'a>(palette: Palette, modal: &'a SftpModalState) -> Element<'a, Message> {
    let dialog_box: Element<'a, Message> = match modal {
        SftpModalState::NewFolder { name, error, .. } => {
            let mut body = Column::new().spacing(12).push(modern_field(
                "Folder Name",
                true,
                "e.g. releases",
                name,
                palette,
                false,
                Message::SftpModalInputChanged,
            ));
            if let Some(err) = error {
                body = body.push(text(err).size(12.5).color(palette.danger));
            }
            let actions = row![
                pill_btn(
                    None,
                    "Cancel",
                    palette.bg_input,
                    palette.hover,
                    palette.fg,
                    palette.border,
                    Message::SftpCancelModal,
                ),
                pill_btn(
                    None,
                    "Create",
                    palette.primary_btn,
                    palette.primary_btn_hover,
                    Color::WHITE,
                    Color::TRANSPARENT,
                    Message::SftpSubmitModal,
                ),
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .into();
            dialog_shell(
                palette,
                "New Folder",
                420.0,
                body.into(),
                actions,
                Message::SftpCancelModal,
            )
        }
        SftpModalState::Rename {
            new_name, error, ..
        } => {
            let mut body = Column::new().spacing(12).push(modern_field(
                "New Name",
                true,
                "Enter name",
                new_name,
                palette,
                false,
                Message::SftpModalInputChanged,
            ));
            if let Some(err) = error {
                body = body.push(text(err).size(12.5).color(palette.danger));
            }
            let actions = row![
                pill_btn(
                    None,
                    "Cancel",
                    palette.bg_input,
                    palette.hover,
                    palette.fg,
                    palette.border,
                    Message::SftpCancelModal,
                ),
                pill_btn(
                    None,
                    "Rename",
                    palette.primary_btn,
                    palette.primary_btn_hover,
                    Color::WHITE,
                    Color::TRANSPARENT,
                    Message::SftpSubmitModal,
                ),
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .into();
            dialog_shell(
                palette,
                "Rename Entry",
                420.0,
                body.into(),
                actions,
                Message::SftpCancelModal,
            )
        }
        SftpModalState::Chmod {
            path,
            mode_input,
            owner_label,
            group_label,
            error,
            ..
        } => {
            let parsed_mode = u32::from_str_radix(mode_input.trim(), 8).ok();
            let preview = parsed_mode
                .map(format_rwx)
                .unwrap_or_else(|| "Invalid octal mode".to_string());
            let bits = parsed_mode.unwrap_or(0) & 0o777;

            let hdr_row = row![
                text("File Access")
                    .size(12.0)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg_muted)
                    .width(Length::FillPortion(14)),
                text("Read")
                    .size(12.0)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg_muted)
                    .width(Length::FillPortion(10)),
                text("Write")
                    .size(12.0)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg_muted)
                    .width(Length::FillPortion(10)),
                text("Execute")
                    .size(12.0)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg_muted)
                    .width(Length::FillPortion(10)),
            ]
            .spacing(8)
            .align_y(Alignment::Center);

            let perm_row = |group: &'static str, r_bit: u32, w_bit: u32, x_bit: u32| {
                row![
                    text(group)
                        .size(13.0)
                        .font(FONT_MEDIUM)
                        .color(palette.fg)
                        .width(Length::FillPortion(14)),
                    container(modern_toggler(bits & r_bit != 0, "", palette, move |_| {
                        Message::SftpToggleChmodBit(r_bit)
                    },))
                    .width(Length::FillPortion(10)),
                    container(modern_toggler(bits & w_bit != 0, "", palette, move |_| {
                        Message::SftpToggleChmodBit(w_bit)
                    },))
                    .width(Length::FillPortion(10)),
                    container(modern_toggler(bits & x_bit != 0, "", palette, move |_| {
                        Message::SftpToggleChmodBit(x_bit)
                    },))
                    .width(Length::FillPortion(10)),
                ]
                .spacing(8)
                .align_y(Alignment::Center)
            };

            let matrix_col = column![
                hdr_row,
                h_divider(palette.border),
                perm_row("Owner", 0o400, 0o200, 0o100),
                h_divider(palette.border),
                perm_row("Groups", 0o040, 0o020, 0o010),
                h_divider(palette.border),
                perm_row("Others", 0o004, 0o002, 0o001),
            ]
            .spacing(10);

            let ownership_col = column![
                text("Ownership")
                    .size(12.5)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg_muted),
                row![
                    text("User")
                        .size(13.0)
                        .color(palette.fg_muted)
                        .width(Length::Fixed(80.0)),
                    text(owner_label)
                        .size(13.0)
                        .font(FONT_MEDIUM)
                        .color(palette.primary_blue),
                ]
                .align_y(Alignment::Center),
                row![
                    text("Group")
                        .size(13.0)
                        .color(palette.fg_muted)
                        .width(Length::Fixed(80.0)),
                    text(group_label)
                        .size(13.0)
                        .font(FONT_MEDIUM)
                        .color(palette.primary_blue),
                ]
                .align_y(Alignment::Center),
            ]
            .spacing(6);

            let mut body = Column::new()
                .spacing(16)
                .push(
                    text(path)
                        .size(13.5)
                        .font(Font::MONOSPACE)
                        .color(palette.fg),
                )
                .push(matrix_col)
                .push(
                    row![
                        container(modern_field(
                            "Octal Mode (chmod)",
                            false,
                            "e.g. 644 or 755",
                            mode_input,
                            palette,
                            false,
                            Message::SftpModalInputChanged,
                        ))
                        .width(Length::FillPortion(1)),
                        container(
                            column![
                                text("Symbolic")
                                    .size(12.0)
                                    .font(FONT_MEDIUM)
                                    .color(palette.fg_muted),
                                container(
                                    text(preview)
                                        .size(13.0)
                                        .font(Font::MONOSPACE)
                                        .color(palette.fg),
                                )
                                .padding([9, 12])
                                .width(Length::Fill)
                                .style(field_card_style(palette)),
                            ]
                            .spacing(5),
                        )
                        .width(Length::FillPortion(1)),
                    ]
                    .spacing(10),
                )
                .push(ownership_col);

            if let Some(err) = error {
                body = body.push(text(err).size(12.5).color(palette.danger));
            }

            let actions = row![
                pill_btn(
                    None,
                    "Cancel",
                    palette.bg_input,
                    palette.hover,
                    palette.fg,
                    palette.border,
                    Message::SftpCancelModal,
                ),
                pill_btn(
                    None,
                    "Save",
                    palette.primary_btn,
                    palette.primary_btn_hover,
                    Color::WHITE,
                    Color::TRANSPARENT,
                    Message::SftpSubmitModal,
                ),
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .into();

            dialog_shell(
                palette,
                "Edit permissions",
                460.0,
                body.into(),
                actions,
                Message::SftpCancelModal,
            )
        }
        SftpModalState::DeleteConfirm { entry, .. } => {
            let body = column![
                text(format!(
                    "Delete {} \"{}\"?",
                    if entry.kind == EntryKind::Dir {
                        "folder"
                    } else {
                        "file"
                    },
                    entry.name
                ))
                .size(13.5)
                .color(palette.fg),
                text("This action removes the entry immediately and cannot be undone.")
                    .size(12.5)
                    .color(palette.fg_muted),
            ]
            .spacing(8)
            .into();
            let actions = row![
                pill_btn(
                    None,
                    "Cancel",
                    palette.bg_input,
                    palette.hover,
                    palette.fg,
                    palette.border,
                    Message::SftpCancelModal,
                ),
                pill_btn(
                    Some(icons::TRASH),
                    "Delete",
                    palette.danger,
                    palette.danger_hover,
                    Color::WHITE,
                    Color::TRANSPARENT,
                    Message::SftpSubmitModal,
                ),
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .into();
            dialog_shell(
                palette,
                "Confirm Delete",
                430.0,
                body,
                actions,
                Message::SftpCancelModal,
            )
        }
    };

    container(dialog_box)
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .style(|_| container::Style {
            background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.62))),
            ..container::Style::default()
        })
        .into()
}

fn sftp_code_editor_style(palette: Palette) -> text_editor::Style {
    let code_bg = if palette.mode == ThemeMode::Dark {
        Color::from_rgb8(0x13, 0x16, 0x22)
    } else {
        Color::WHITE
    };
    text_editor::Style {
        background: Background::Color(code_bg),
        border: Border::default(),
        placeholder: palette.fg_muted,
        value: palette.fg,
        selection: palette.accent,
    }
}

pub fn view_sftp_editor_window<'a>(
    editor: &'a SftpEditorDoc,
    palette: Palette,
) -> Element<'a, Message> {
    let win_id = editor.window_id;
    let line_count = editor.line_count.max(1);
    let byte_count = editor.byte_count;
    let lang_kind = CodeLanguage::from_filename(&editor.filename);
    let lang = lang_kind.display_name();
    let cursor_pos = editor.content.cursor().position;

    let badge_bg = if editor.is_local {
        Color::from_rgba(0.11, 0.41, 1.0, 0.16)
    } else {
        Color::from_rgba(0.06, 0.72, 0.51, 0.16)
    };
    let badge_fg = if editor.is_local {
        Color::from_rgb(0.38, 0.65, 0.98)
    } else {
        Color::from_rgb(0.20, 0.83, 0.60)
    };

    let (stacked_header, max_name_chars, max_path_chars) =
        editor_header_char_limits(editor.window_width, editor.is_local);
    let display_filename = truncate_middle_ellipsis(&editor.filename, max_name_chars);
    let full_path = match &editor.server {
        Some(server) => format!("{}: {}", server.label, editor.path),
        None => editor.path.clone(),
    };
    let display_path = truncate_middle_ellipsis(&full_path, max_path_chars);

    let mut title_row = row![
        icons::icon(icons::FILE_TEXT, 18.0, palette.primary_blue),
        text(display_filename)
            .size(14.5)
            .font(FONT_SEMIBOLD)
            .color(palette.fg)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    if editor.dirty {
        title_row = title_row.push(
            text("●")
                .size(11.0)
                .color(Color::from_rgb(0.96, 0.62, 0.04)),
        );
    }
    title_row = title_row.push(
        container(
            text(if editor.is_local {
                "LOCAL"
            } else {
                "REMOTE SFTP"
            })
            .size(10.0)
            .font(FONT_SEMIBOLD)
            .color(badge_fg)
            .wrapping(text::Wrapping::None),
        )
        .padding([2, 7])
        .style(move |_| container::Style {
            background: Some(Background::Color(badge_bg)),
            border: Border {
                radius: 4.0.into(),
                ..Border::default()
            },
            ..container::Style::default()
        }),
    );

    let info_block = container(
        column![
            title_row,
            text(display_path)
                .size(11.5)
                .color(palette.fg_muted)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(2)
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .clip(true);

    let controls_row = row![
        pill_btn(
            Some(icons::SEARCH),
            "Find",
            if editor.show_find {
                palette.selected
            } else {
                palette.bg_input
            },
            palette.hover,
            if editor.show_find {
                palette.primary_blue
            } else {
                palette.fg
            },
            palette.border,
            Message::SftpEditorToggleFind(win_id),
        ),
        pill_btn(
            Some(icons::WRAP_TEXT),
            "Wrap",
            if editor.wrap_lines {
                palette.selected
            } else {
                palette.bg_input
            },
            palette.hover,
            if editor.wrap_lines {
                palette.primary_blue
            } else {
                palette.fg
            },
            palette.border,
            Message::SftpEditorCommand(win_id, EditorCommand::ToggleWrap),
        ),
        pill_btn(
            Some(icons::CODE),
            "Format",
            palette.bg_input,
            palette.hover,
            palette.fg,
            palette.border,
            Message::SftpEditorCommand(win_id, EditorCommand::Format),
        ),
        row![
            toolbar_icon_btn(
                icons::ZOOM_OUT,
                false,
                palette,
                Message::SftpEditorZoom(win_id, -1.0),
            ),
            text(format!("{}px", editor.font_size as u32))
                .size(11.5)
                .font(Font::MONOSPACE)
                .color(palette.fg_muted),
            toolbar_icon_btn(
                icons::ZOOM_IN,
                false,
                palette,
                Message::SftpEditorZoom(win_id, 1.0),
            ),
        ]
        .spacing(4)
        .align_y(Alignment::Center),
        pill_btn(
            Some(icons::HISTORY),
            "Revert",
            palette.bg_input,
            palette.hover,
            palette.fg_muted,
            palette.border,
            Message::SftpEditorCommand(win_id, EditorCommand::Revert),
        ),
        pill_btn(
            Some(icons::CHECK),
            "Save",
            palette.primary_btn,
            palette.primary_btn_hover,
            Color::WHITE,
            Color::TRANSPARENT,
            Message::SftpEditorCommand(win_id, EditorCommand::Save),
        ),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    let header_body: Element<'a, Message> = if stacked_header {
        column![
            info_block,
            row![space::horizontal(), controls_row].align_y(Alignment::Center),
        ]
        .spacing(8)
        .width(Length::Fill)
        .into()
    } else {
        row![info_block, controls_row]
            .spacing(12)
            .align_y(Alignment::Center)
            .into()
    };

    let header = container(header_body)
        .width(Length::Fill)
        .padding([10, 16])
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg_elev)),
            ..container::Style::default()
        });

    let mut root_col = Column::new()
        .width(Length::Fill)
        .height(Length::Fill)
        .push(header)
        .push(h_divider(palette.border));

    if editor.show_find {
        let total_matches = if editor.find_query.is_empty() {
            0
        } else {
            editor.find_matches.len()
        };
        let match_label = if editor.find_query.is_empty() {
            "0 matches".to_string()
        } else if total_matches == 0 {
            "0 of 0".to_string()
        } else {
            format!(
                "{} of {}",
                (editor.find_match_index % total_matches) + 1,
                total_matches
            )
        };
        let find_bar = container(
            row![
                icons::icon(icons::SEARCH, 13.5, palette.fg_muted),
                container(
                    resting_text_input(
                        "Find in file…",
                        &editor.find_query,
                        palette,
                        false,
                        move |q| Message::SftpEditorFindQuery(win_id, q),
                    )
                    .id(editor_find_id(win_id))
                    .on_submit(Message::SftpEditorFindStep(win_id, 1)),
                )
                .width(Length::Fixed(240.0)),
                text(match_label)
                    .size(11.5)
                    .font(Font::MONOSPACE)
                    .color(palette.fg_muted),
                toolbar_icon_btn(
                    icons::CHEVRON_UP,
                    false,
                    palette,
                    Message::SftpEditorFindStep(win_id, -1),
                ),
                toolbar_icon_btn(
                    icons::CHEVRON_DOWN,
                    false,
                    palette,
                    Message::SftpEditorFindStep(win_id, 1),
                ),
                space::horizontal(),
                toolbar_icon_btn(
                    icons::CLOSE,
                    false,
                    palette,
                    Message::SftpEditorToggleFind(win_id),
                ),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([8, 16])
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg_sidebar)),
            ..container::Style::default()
        });
        root_col = root_col.push(find_bar).push(h_divider(palette.border));
    }

    let metrics = compute_editor_layout_metrics_from_cols(
        editor.longest_line_cols,
        line_count,
        editor.font_size,
        editor.window_width,
        editor.wrap_lines,
    );
    let is_dark = palette.mode == ThemeMode::Dark;
    let code_bg = if is_dark {
        Color::from_rgb8(0x13, 0x16, 0x22)
    } else {
        Color::WHITE
    };
    let gutter_bg = if is_dark {
        Color::from_rgb8(0x0F, 0x12, 0x1D)
    } else {
        Color::from_rgb8(0xF8, 0xFA, 0xFC)
    };
    let line_numbers = LineNumbers {
        content: &editor.content,
        font_size: editor.font_size,
        line_height: metrics.line_height,
        color: palette.fg_muted,
        current_color: palette.fg,
    };

    let gutter = mouse_area(
        container(line_numbers)
            .width(Length::Fixed(metrics.gutter_width))
            .height(Length::Fill)
            .clip(true)
            .padding(Padding {
                top: 12.0,
                right: 10.0,
                bottom: 12.0,
                left: 8.0,
            })
            .style(move |_| container::Style {
                background: Some(Background::Color(gutter_bg)),
                ..container::Style::default()
            }),
    )
    .on_scroll(move |delta| {
        let lines = match delta {
            mouse::ScrollDelta::Lines { y, .. } => {
                if y.abs() > 0.0 {
                    (y.signum() * -(y.abs() * 4.0).max(1.0)).round() as i32
                } else {
                    0
                }
            }
            mouse::ScrollDelta::Pixels { y, .. } => (-y / 4.0).round() as i32,
        };
        if lines == 0 {
            Message::NoOp
        } else {
            Message::SftpEditorAction(win_id, text_editor::Action::Scroll { lines })
        }
    });

    let editor_widget = CodeEditor {
        id: editor_text_id(win_id),
        content: &editor.content,
        font_size: editor.font_size,
        line_height: metrics.line_height,
        width: if editor.wrap_lines {
            Length::Fill
        } else {
            Length::Fixed(metrics.editor_content_width)
        },
        wrap: editor.wrap_lines,
        highlight: CodeHighlightSettings {
            language: lang_kind,
            dark: is_dark,
        },
        style: sftp_code_editor_style(palette),
        placeholder: "Empty file",
        accepts_keys: !editor.confirms_close,
        on_key: Box::new(move |press| editor_key_binding(press, win_id)),
        on_action: Box::new(move |action| Message::SftpEditorAction(win_id, action)),
        on_menu: Box::new(move |position| Message::SftpEditorOpenMenu(win_id, position)),
    };

    let code_area: Element<'a, Message> = if editor.wrap_lines {
        container(editor_widget)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding {
                top: 12.0,
                right: 16.0,
                bottom: 12.0,
                left: 12.0,
            })
            .into()
    } else {
        let code_wrap = container(editor_widget)
            .width(Length::Fixed(metrics.editor_content_width + 28.0))
            .height(Length::Fill)
            .padding(Padding {
                top: 12.0,
                right: 16.0,
                bottom: 12.0,
                left: 12.0,
            });
        modern_scrollable_horizontal(code_wrap, palette)
            .id(editor_scroll_id(win_id))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    };

    let v_scrollbar = canvas(EditorVerticalScrollbar {
        window_id: win_id,
        content: &editor.content,
        is_dark,
    })
    .width(Length::Fixed(10.0))
    .height(Length::Fill);

    let editor_row = row![gutter, v_divider(palette.border), code_area, v_scrollbar]
        .width(Length::Fill)
        .height(Length::Fill);

    let code_body = container(editor_row)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(code_bg)),
            ..container::Style::default()
        });

    root_col = root_col.push(code_body);

    if let Some(ref err) = editor.error {
        root_col = root_col.push(
            container(text(err).size(12.5).color(palette.danger))
                .padding([6, 16])
                .width(Length::Fill),
        );
    }

    let is_macos = cfg!(target_os = "macos");
    let status_text = if !editor.saving.is_empty() {
        "Saving…".to_string()
    } else if let Some(note) = editor.status_note.as_ref().filter(|_| editor.dirty) {
        format!("Unsaved changes · {note}")
    } else if editor.dirty {
        "Unsaved changes".to_string()
    } else if let Some(ref note) = editor.status_note {
        note.clone()
    } else {
        "Up to date".to_string()
    };
    let status_color = if editor.dirty {
        Color::from_rgb(0.96, 0.62, 0.04)
    } else {
        palette.fg_muted
    };

    let footer = container(
        row![
            container(
                text(lang)
                    .size(11.0)
                    .font(FONT_SEMIBOLD)
                    .color(palette.primary_blue),
            )
            .padding([2, 8])
            .style(move |_| container::Style {
                background: Some(Background::Color(Color::from_rgba(0.11, 0.41, 1.0, 0.14))),
                border: Border {
                    radius: 4.0.into(),
                    ..Border::default()
                },
                ..container::Style::default()
            }),
            text(format!(
                "Ln {}, Col {}",
                cursor_pos.line + 1,
                cursor_pos.column + 1
            ))
            .size(11.5)
            .font(Font::MONOSPACE)
            .color(palette.fg_muted),
            text(format!(
                "{line_count} lines · {}",
                format_bytes(byte_count as u64)
            ))
            .size(11.5)
            .font(Font::MONOSPACE)
            .color(palette.fg_muted),
            text(status_text).size(11.5).color(status_color),
            space::horizontal(),
            text(format!(
                "Wrap: {} · {} Save · {} Find · {} Format",
                if editor.wrap_lines { "On" } else { "Off" },
                editor_shortcut(EditorCommand::Save, is_macos).unwrap_or_default(),
                editor_shortcut(EditorCommand::Find, is_macos).unwrap_or_default(),
                editor_shortcut(EditorCommand::Format, is_macos).unwrap_or_default(),
            ))
            .size(11.0)
            .color(palette.fg_muted),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([8, 16])
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_elev)),
        ..container::Style::default()
    });

    root_col = root_col.push(h_divider(palette.border)).push(footer);

    let page = container(root_col)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg)),
            ..container::Style::default()
        });
    let on_top = if editor.confirms_close {
        Some(view_unsaved_changes_dialog(editor, palette))
    } else {
        editor
            .menu
            .map(|position| view_editor_menu(editor, palette, position))
    };
    // Always a stack, so that the editor keeps its focus when something opens.
    stack![page].push(on_top).into()
}

/// Turns a key press in the text area into an edit or a command.
fn editor_key_binding(
    press: text_editor::KeyPress,
    win_id: window::Id,
) -> Option<text_editor::Binding<Message>> {
    use text_editor::Binding;

    let run = |command| Some(Binding::Custom(Message::SftpEditorCommand(win_id, command)));
    let command = match_editor_shortcut(
        &press.key,
        &press.modified_key,
        press.physical_key,
        press.modifiers,
        cfg!(target_os = "macos"),
    );
    match command {
        // The window handles these, also while the search field has the keyboard.
        Some(EditorCommand::Save | EditorCommand::Find) => return None,
        Some(EditorCommand::Indent) => {
            return Some(Binding::Custom(Message::SftpEditorPressTab(win_id)))
        }
        Some(command) => return run(command),
        None => {}
    }
    if press.modifiers.is_empty() && press.modified_key == keyboard::Key::Named(key::Named::Enter) {
        return Some(Binding::Custom(Message::SftpEditorAutoIndentEnter(win_id)));
    }
    match Binding::from_key_press(press)? {
        Binding::Copy => run(EditorCommand::Copy),
        Binding::Cut => run(EditorCommand::Cut),
        Binding::Paste => run(EditorCommand::Paste),
        // Escape closes the menu or the search; typing goes on in the text.
        Binding::Unfocus => None,
        binding => Some(binding),
    }
}

/// The right-click menu of the editor, in groups.
const EDITOR_MENU: [&[(&str, EditorCommand)]; 6] = [
    &[("Undo", EditorCommand::Undo), ("Redo", EditorCommand::Redo)],
    &[
        ("Cut", EditorCommand::Cut),
        ("Copy", EditorCommand::Copy),
        ("Paste", EditorCommand::Paste),
        ("Select All", EditorCommand::SelectAll),
    ],
    &[
        ("Toggle Comment", EditorCommand::ToggleComment),
        ("Indent Lines", EditorCommand::Indent),
        ("Outdent Lines", EditorCommand::Outdent),
    ],
    &[
        ("Move Line Up", EditorCommand::MoveLineUp),
        ("Move Line Down", EditorCommand::MoveLineDown),
        ("Duplicate Line", EditorCommand::DuplicateLine),
        ("Delete Line", EditorCommand::DeleteLine),
    ],
    &[
        ("Find", EditorCommand::Find),
        ("Format Document", EditorCommand::Format),
        ("Word Wrap", EditorCommand::ToggleWrap),
    ],
    &[
        ("Save", EditorCommand::Save),
        ("Revert to Saved", EditorCommand::Revert),
    ],
];
const EDITOR_MENU_WIDTH: f32 = 264.0;
const EDITOR_MENU_ROW: f32 = 27.0;
const EDITOR_MENU_DIVIDER: f32 = 9.0;

fn editor_menu_height() -> f32 {
    let rows: usize = EDITOR_MENU.iter().map(|group| group.len()).sum();
    rows as f32 * EDITOR_MENU_ROW + (EDITOR_MENU.len() - 1) as f32 * EDITOR_MENU_DIVIDER + 12.0
}

/// Where a menu of `size` fits inside `window` when it is opened at `click`. A
/// window that is too low gets a lower menu, which then scrolls.
fn menu_area(click: Point, size: Size, window: Size) -> Rectangle {
    const MARGIN: f32 = 8.0;
    let width = size.width.min(window.width - 2.0 * MARGIN).max(0.0);
    let height = size.height.min(window.height - 2.0 * MARGIN).max(0.0);
    Rectangle {
        x: click.x.min(window.width - width - MARGIN).max(MARGIN),
        y: click.y.min(window.height - height - MARGIN).max(MARGIN),
        width,
        height,
    }
}

fn view_editor_menu<'a>(
    editor: &'a SftpEditorDoc,
    palette: Palette,
    position: Point,
) -> Element<'a, Message> {
    let win_id = editor.window_id;
    let is_macos = cfg!(target_os = "macos");
    let mut list = Column::new().width(Length::Fill);
    for (index, group) in EDITOR_MENU.iter().enumerate() {
        if index > 0 {
            list = list.push(
                container(h_divider(palette.border))
                    .padding([0, 6])
                    .height(Length::Fixed(EDITOR_MENU_DIVIDER))
                    .align_y(Alignment::Center),
            );
        }
        for (label, command) in *group {
            let enabled = editor.can_run(*command);
            let fg = if enabled {
                palette.fg
            } else {
                Color {
                    a: 0.45,
                    ..palette.fg_muted
                }
            };
            let checked = *command == EditorCommand::ToggleWrap && editor.wrap_lines;
            let mut line = row![text(*label)
                .size(13.0)
                .font(FONT_MEDIUM)
                .color(fg)
                .wrapping(text::Wrapping::None)]
            .spacing(8)
            .align_y(Alignment::Center);
            if checked {
                line = line.push(icons::icon(icons::CHECK, 13.0, palette.primary_blue));
            }
            line = line.push(space::horizontal());
            if let Some(keys) = editor_shortcut(*command, is_macos) {
                line = line.push(
                    text(keys)
                        .size(11.5)
                        .color(if enabled { palette.fg_muted } else { fg })
                        .wrapping(text::Wrapping::None),
                );
            }
            list = list.push(
                button(container(line).center_y(Length::Fill))
                    .width(Length::Fill)
                    .height(Length::Fixed(EDITOR_MENU_ROW))
                    .padding([0, 10])
                    .on_press_maybe(enabled.then_some(Message::SftpEditorCommand(win_id, *command)))
                    .style(move |_, status| button::Style {
                        background: Some(Background::Color(
                            if matches!(status, button::Status::Hovered) {
                                palette.hover
                            } else {
                                Color::TRANSPARENT
                            },
                        )),
                        text_color: fg,
                        border: Border {
                            radius: 6.0.into(),
                            ..Border::default()
                        },
                        ..button::Style::default()
                    }),
            );
        }
    }

    let area = menu_area(
        position,
        Size::new(EDITOR_MENU_WIDTH, editor_menu_height()),
        Size::new(editor.window_width, editor.window_height),
    );
    let menu_box = mouse_area(
        container(modern_scrollable(list, palette))
            .width(Length::Fixed(area.width))
            .height(Length::Fixed(area.height))
            .padding(6)
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.dropdown_menu_bg)),
                border: Border {
                    width: 1.0,
                    color: palette.input_border,
                    radius: 10.0.into(),
                },
                shadow: palette.shadow_popover(),
                ..container::Style::default()
            }),
    )
    .on_press(Message::NoOp)
    .on_right_press(Message::NoOp);

    mouse_area(
        container(menu_box)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding {
                top: area.y,
                left: area.x,
                ..Padding::ZERO
            }),
    )
    .on_press(Message::SftpEditorCloseMenu(win_id))
    .on_right_press(Message::SftpEditorCloseMenu(win_id))
    .on_scroll(|_| Message::NoOp)
    .into()
}

fn view_unsaved_changes_dialog<'a>(
    editor: &'a SftpEditorDoc,
    palette: Palette,
) -> Element<'a, Message> {
    let win_id = editor.window_id;
    let name = truncate_middle_ellipsis(&editor.filename, 40);
    let body = text(format!(
        "\u{201c}{name}\u{201d} has changes that are not saved. They are lost if you close without saving."
    ))
    .size(13.5)
    .color(palette.fg);
    let actions = row![
        pill_btn(
            None,
            "Cancel",
            palette.bg_input,
            palette.hover,
            palette.fg,
            palette.border,
            Message::SftpEditorCancelClose(win_id),
        ),
        pill_btn(
            None,
            "Don't Save",
            palette.danger_bg,
            palette.hover,
            palette.danger,
            Color::TRANSPARENT,
            Message::SftpEditorClose(win_id),
        ),
        pill_btn(
            None,
            "Save and Close",
            palette.primary_btn,
            palette.primary_btn_hover,
            Color::WHITE,
            Color::TRANSPARENT,
            Message::SftpEditorSaveAndClose(win_id),
        ),
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    dialog_shell(
        palette,
        "Unsaved Changes",
        460.0,
        body.into(),
        actions.into(),
        Message::SftpEditorCancelClose(win_id),
    )
}

struct EditorVerticalScrollbar<'a> {
    window_id: window::Id,
    content: &'a EditorContent,
    is_dark: bool,
}

impl EditorVerticalScrollbar<'_> {
    /// How many lines the view can scroll by, or `None` when all are in view.
    fn scrollable_lines(&self) -> Option<f32> {
        let hidden = self.content.line_count() as f32 - self.content.visible_lines().count;
        (hidden > 0.01).then_some(hidden)
    }

    fn line_for_y(&self, bounds: Rectangle, y: f32) -> usize {
        let track_h = (bounds.height - 8.0).max(20.0);
        let ratio = ((y - 4.0) / track_h).clamp(0.0, 1.0);
        // Rounded up, so that the end of the bar is the end of the text.
        (ratio * self.scrollable_lines().unwrap_or(0.0)).ceil() as usize
    }
}

impl canvas::Program<Message> for EditorVerticalScrollbar<'_> {
    type State = bool;

    fn update(
        &self,
        dragging: &mut Self::State,
        event: &iced::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        if self.scrollable_lines().is_none() || bounds.height <= 0.0 {
            *dragging = false;
            return None;
        }
        match event {
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let pos = cursor.position_in(bounds)?;
                *dragging = true;
                let target = self.line_for_y(bounds, pos.y);
                Some(
                    canvas::Action::publish(Message::SftpEditorScrollToLine(
                        self.window_id,
                        target,
                    ))
                    .and_capture(),
                )
            }
            iced::Event::Mouse(mouse::Event::CursorMoved { .. }) if *dragging => {
                let pos = cursor.position_from(bounds.position())?;
                let target = self.line_for_y(bounds, pos.y);
                Some(canvas::Action::publish(Message::SftpEditorScrollToLine(
                    self.window_id,
                    target,
                )))
            }
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) if *dragging => {
                *dragging = false;
                Some(canvas::Action::capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        dragging: &Self::State,
        renderer: &iced::Renderer,
        _theme: &iced::Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let Some(max_top) = self.scrollable_lines().filter(|_| bounds.height > 8.0) else {
            return Vec::new();
        };
        let view = self.content.visible_lines();
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let track_h = (bounds.height - 8.0).max(20.0);
        let share = view.count / (max_top + view.count);
        let thumb_h = (share * track_h).clamp(24.0, track_h.max(24.0));
        let frac = (view.top / max_top).clamp(0.0, 1.0);
        let thumb_y = 4.0 + frac * (track_h - thumb_h);
        let thumb_w = 5.0;
        let thumb_x = (bounds.width - thumb_w - 2.0).max(0.0);

        let hovered = cursor.is_over(bounds);
        let alpha = if *dragging {
            if self.is_dark {
                0.52
            } else {
                0.56
            }
        } else if hovered {
            if self.is_dark {
                0.38
            } else {
                0.42
            }
        } else {
            0.22
        };
        let thumb_color = if self.is_dark {
            Color::from_rgba(1.0, 1.0, 1.0, alpha)
        } else {
            Color::from_rgba(0.11, 0.13, 0.19, alpha)
        };
        let path = canvas::Path::rounded_rectangle(
            Point::new(thumb_x, thumb_y),
            Size::new(thumb_w, thumb_h),
            2.5.into(),
        );
        frame.fill(&path, thumb_color);
        vec![frame.into_geometry()]
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct EditorLayoutMetrics {
    line_height: f32,
    gutter_width: f32,
    viewport_code_width: f32,
    editor_content_width: f32,
}

#[cfg(test)]
fn visual_line_columns(line: &str) -> usize {
    let mut cols = 0usize;
    for ch in line.chars() {
        if ch == '\t' {
            cols += 4 - (cols % 4);
        } else {
            cols += 1;
        }
    }
    cols
}

pub(crate) fn editor_find_id(window: window::Id) -> iced::widget::Id {
    format!("editor-find-{window}").into()
}

pub(crate) fn editor_text_id(window: window::Id) -> iced::widget::Id {
    format!("editor-text-{window}").into()
}

fn editor_scroll_id(window: window::Id) -> iced::widget::Id {
    format!("editor-scroll-{window}").into()
}

/// Lines that are not wrapped can hide the current match on the right.
pub(crate) fn scroll_sideways_to_match(editor: &SftpEditorDoc) -> Task<Message> {
    let Some(found) = editor.find_matches.get(editor.find_match_index) else {
        return Task::none();
    };
    let Some(line) = editor
        .content
        .line(found.line)
        .filter(|_| !editor.wrap_lines)
    else {
        return Task::none();
    };
    let view = compute_editor_layout_metrics_from_cols(
        editor.longest_line_cols,
        editor.line_count,
        editor.font_size,
        editor.window_width,
        editor.wrap_lines,
    )
    .viewport_code_width;
    let right_of =
        |end| text_columns(&line.text[..end]) as f32 * editor.font_size * MONOSPACE_ADVANCE;
    let (left, right) = (right_of(found.start), right_of(found.end));
    let x = if right <= view {
        0.0
    } else {
        (left + right - view) / 2.0
    };
    iced::widget::operation::scroll_to(
        editor_scroll_id(editor.window_id),
        scrollable::AbsoluteOffset {
            x: Some(x),
            y: None,
        },
    )
}

fn compute_editor_layout_metrics_from_cols(
    longest_line_cols: usize,
    line_count: usize,
    font_size: f32,
    window_width: f32,
    wrap_lines: bool,
) -> EditorLayoutMetrics {
    let line_height = (font_size * 1.45).round();
    let digits = line_count.max(1).to_string().len().max(2);
    let gutter_width = ((digits as f32) * (font_size * 0.65) + 24.0).max(48.0);
    let viewport_code_width = (window_width - gutter_width - 1.0 - 10.0 - 28.0).max(240.0);
    let natural_width = (longest_line_cols as f32) * (font_size * 0.64) + 56.0;
    let editor_content_width = if wrap_lines {
        viewport_code_width
    } else {
        natural_width.max(viewport_code_width)
    };
    EditorLayoutMetrics {
        line_height,
        gutter_width,
        viewport_code_width,
        editor_content_width,
    }
}

fn truncate_middle_ellipsis(value: &str, max_chars: usize) -> String {
    let total = value.chars().count();
    if total <= max_chars {
        return value.to_string();
    }
    if max_chars <= 3 {
        return truncate_ellipsis(value, max_chars);
    }
    let tail = (max_chars / 3)
        .clamp(4, 14)
        .min(max_chars.saturating_sub(2));
    let head = max_chars.saturating_sub(tail + 1);
    let prefix: String = value.chars().take(head).collect();
    let suffix: String = value.chars().skip(total - tail).collect();
    format!("{prefix}…{suffix}")
}

fn editor_header_char_limits(window_width: f32, is_local: bool) -> (bool, usize, usize) {
    let stacked = window_width < 760.0;
    let avail_title_w = if stacked {
        (window_width - 32.0).max(200.0)
    } else {
        (window_width - 575.0).max(120.0)
    };
    let badge_reserve = if is_local { 108.0 } else { 142.0 };
    let max_name_chars = ((avail_title_w - badge_reserve).max(64.0) / 8.4)
        .floor()
        .max(8.0) as usize;
    let max_path_chars = (avail_title_w / 6.7).floor().max(14.0) as usize;
    (stacked, max_name_chars, max_path_chars)
}

#[allow(dead_code)]
fn detect_language(filename: &str) -> &'static str {
    CodeLanguage::from_filename(filename).display_name()
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn format_epoch(epoch_secs: u64) -> String {
    let Ok(secs) = i64::try_from(epoch_secs) else {
        return "—".to_string();
    };
    match Local.timestamp_opt(secs, 0).single() {
        Some(dt) => dt.format("%m/%d/%Y, %I:%M %p").to_string(),
        None => "—".to_string(),
    }
}

fn format_rwx(mode: u32) -> String {
    let m = mode & 0o777;
    let mut s = String::with_capacity(9);
    for shift in [6, 3, 0] {
        let bits = (m >> shift) & 0o7;
        s.push(if bits & 4 != 0 { 'r' } else { '-' });
        s.push(if bits & 2 != 0 { 'w' } else { '-' });
        s.push(if bits & 1 != 0 { 'x' } else { '-' });
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breadcrumbs_lead_to_the_folders_they_name() {
        let show = |path, local| {
            let (root, crumbs) = breadcrumbs(path, local);
            let crumbs: Vec<_> = crumbs.iter().map(|c| format!("{}={}", c.0, c.1)).collect();
            (format!("{}={}", root.0, root.1), crumbs.join(" "))
        };
        for (path, local, root, crumbs) in [
            (r"C:\a\b", true, r"C:=C:\", r"a=C:\a b=C:\a\b"),
            (r"C:\", true, r"C:=C:\", ""),
            (r"\\srv\s\a", true, r"\\srv\s=\\srv\s\", r"a=\\srv\s\a"),
            ("/a/b", true, "/=/", "a=/a b=/a/b"),
            ("/", false, "/=/", ""),
            // A server may use these characters in names.
            (r"/C:\x/b", false, "/=/", r"C:\x=/C:\x b=/C:\x/b"),
        ] {
            assert_eq!(show(path, local), (root.to_string(), crumbs.to_string()));
        }
    }

    #[test]
    fn sftp_editor_code_style_has_visible_fg_contrast_and_window_layout_avoids_scrollable_wrap() {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let palette = Palette::for_mode(mode);
            let st = sftp_code_editor_style(palette);
            assert_ne!(st.background, Background::Color(st.value));
            assert_eq!(st.value, palette.fg);
            assert!((st.border.width - 0.0).abs() < f32::EPSILON);
        }
    }

    #[test]
    fn unwrapped_long_lines_expand_editor_width_for_horizontal_scrollbar() {
        let long_cols = visual_line_columns(&"a".repeat(220));
        let unwrapped = compute_editor_layout_metrics_from_cols(long_cols, 1, 13.5, 920.0, false);
        assert!(unwrapped.editor_content_width > unwrapped.viewport_code_width);

        let wrapped = compute_editor_layout_metrics_from_cols(long_cols, 1, 13.5, 920.0, true);
        assert!((wrapped.editor_content_width - wrapped.viewport_code_width).abs() < 0.01);

        let short_unwrapped = compute_editor_layout_metrics_from_cols(5, 1, 13.5, 920.0, false);
        assert!(
            (short_unwrapped.editor_content_width - short_unwrapped.viewport_code_width).abs()
                < 0.01
        );
    }

    #[test]
    fn the_editor_menu_stays_inside_the_window() {
        let size = Size::new(EDITOR_MENU_WIDTH, editor_menu_height());
        let window = Size::new(920.0, 680.0);
        let free = menu_area(Point::new(100.0, 50.0), size, window);
        assert_eq!((free.x, free.y), (100.0, 50.0));
        assert_eq!(free.size(), size);
        let corner = menu_area(Point::new(915.0, 675.0), size, window);
        assert_eq!(corner.x + corner.width, 912.0);
        assert_eq!(corner.y + corner.height, 672.0);
        // The smallest editor window is lower than the menu.
        let small = menu_area(Point::new(300.0, 300.0), size, Size::new(560.0, 380.0));
        assert_eq!((small.y, small.height), (8.0, 364.0));
    }

    #[test]
    fn truncate_middle_ellipsis_preserves_extension_and_utf8_boundaries() {
        let long_oauth = "client_secret_123860577045-07pf6u44de8ol9haofl4bfhvj6jccagu.apps.googleusercontent.com.json";
        let shortened = truncate_middle_ellipsis(long_oauth, 28);
        assert_eq!(shortened.chars().count(), 28);
        assert!(shortened.starts_with("client_secret_"));
        assert!(shortened.ends_with(".com.json"));
        assert!(shortened.contains('…'));

        assert_eq!(truncate_middle_ellipsis("short.rs", 28), "short.rs");

        let utf8 = "konfigurasi_🚀_server_produksi_utama_café.toml";
        let utf8_short = truncate_middle_ellipsis(utf8, 20);
        assert_eq!(utf8_short.chars().count(), 20);
        assert!(utf8_short.ends_with(".toml"));
    }

    #[test]
    fn editor_header_char_limits_adapts_for_wide_and_narrow_windows() {
        let (stacked_wide, name_wide, path_wide) = editor_header_char_limits(920.0, true);
        assert!(!stacked_wide);
        assert!((18..=36).contains(&name_wide));
        assert!((40..=60).contains(&path_wide));

        let (stacked_narrow, name_narrow, path_narrow) = editor_header_char_limits(640.0, false);
        assert!(stacked_narrow);
        assert!(name_narrow >= 40);
        assert!(path_narrow >= 70);
    }
}
