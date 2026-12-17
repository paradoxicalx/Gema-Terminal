//! Dual-pane SFTP browser: 1:1 Lintas host picker, 2-bar pane chrome, clickable folder breadcrumbs,
//! Compare directories, 4-column sortable table, shrink-wrapping Transfer Queue bar, Permissions switch matrix,
//! and IDE-like built-in file editor.

use std::collections::HashMap;
use std::path::Path;

use chrono::{Local, TimeZone};
use gema_sftp::{EntryKind, FileEntry, TransferDirection, TransferState};
use iced::widget::{
    button, column, container, mouse_area, row, scrollable, space, stack, text, text_editor,
    Column, Row,
};
use iced::{Alignment, Background, Border, Color, Element, Font, Length, Padding};

use crate::icons;
use crate::os_badge::view_os_badge;
use crate::session_bridge::SftpPaneSide;
use crate::state::{
    entry_kind_label, opposite_sftp_side, ContextMenuItem, GemaApp, Message, SftpModalState,
    SftpPaneMode, SftpPaneState, SftpSortColumn, SftpTransferItem,
};
use crate::theme::Palette;
use crate::views::{
    centered_icon, dialog_shell, dropdown_menu_card, editor_style, field_card_style, h_divider,
    modern_field, modern_input_resting, modern_toggler, pill_btn, search_input_box,
    toolbar_icon_btn, transparent_btn, truncate_ellipsis, v_divider, FONT_MEDIUM, FONT_SEMIBOLD,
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
    let raw = pane.current_path.as_str();
    let mut crumbs = Row::new().spacing(2).align_y(Alignment::Center);

    let root_btn = button(text("/").size(12.0).font(FONT_SEMIBOLD).color(palette.fg))
        .padding([2, 6])
        .on_press(Message::SftpNavigateTo(
            side,
            if is_local && raw.len() >= 2 && raw.as_bytes()[1] == b':' {
                format!("{}\\", &raw[..2])
            } else {
                "/".to_string()
            },
        ))
        .style(transparent_btn(palette));
    crumbs = crumbs.push(root_btn);

    let parts: Vec<&str> = raw.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
    let mut running = String::new();
    let max_parts = parts.len();
    for (idx, part) in parts.into_iter().enumerate() {
        running.push('/');
        running.push_str(part);
        let target = running.clone();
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
                    text(part.to_string())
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
        scrollable(log_col)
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
                text("Vaults").size(11.0).color(palette.fg_muted),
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
                text("No matching SSH hosts found. Add hosts under Vaults → Hosts.")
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
        .push(scrollable(body).width(Length::Fill).height(Length::Fill))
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
        rows_col = rows_col.push(
            container(
                text(if pane.filter.trim().is_empty() {
                    "Directory is empty"
                } else {
                    "No matching entries"
                })
                .size(12.5)
                .color(palette.fg_muted),
            )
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
                name_meta.width(Length::Fill),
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

    Column::new()
        .width(Length::Fill)
        .height(Length::Fill)
        .push(table_header)
        .push(h_divider(palette.border))
        .push(
            scrollable(rows_col)
                .width(Length::Fill)
                .height(Length::Fill),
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
            container(scrollable(list).width(Length::Fill).height(Length::Shrink),)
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
        SftpModalState::EditFile {
            filename,
            path,
            content,
            is_local,
            wrap_lines,
            font_size,
            show_find,
            find_query,
            find_match_index,
            dirty,
            error,
            ..
        } => {
            let full_text = content.text();
            let line_count = full_text.lines().count().max(1);
            let byte_count = full_text.len();
            let lang = detect_language(filename);

            let badge_bg = if *is_local {
                Color::from_rgba(0.11, 0.41, 1.0, 0.16)
            } else {
                Color::from_rgba(0.06, 0.72, 0.51, 0.16)
            };
            let badge_fg = if *is_local {
                Color::from_rgb(0.38, 0.65, 0.98)
            } else {
                Color::from_rgb(0.20, 0.83, 0.60)
            };

            let mut title_row = row![
                icons::icon(icons::FILE_TEXT, 18.0, palette.primary_blue),
                text(filename)
                    .size(14.5)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            if *dirty {
                title_row = title_row.push(
                    text("●")
                        .size(11.0)
                        .color(Color::from_rgb(0.96, 0.62, 0.04)),
                );
            }
            title_row = title_row.push(
                container(
                    text(if *is_local { "LOCAL" } else { "REMOTE SFTP" })
                        .size(10.0)
                        .font(FONT_SEMIBOLD)
                        .color(badge_fg),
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

            let header = container(
                row![
                    column![title_row, text(path).size(11.5).color(palette.fg_muted),]
                        .spacing(2)
                        .width(Length::Fill),
                    pill_btn(
                        Some(icons::SEARCH),
                        "Find",
                        if *show_find {
                            palette.selected
                        } else {
                            palette.bg_input
                        },
                        palette.hover,
                        if *show_find {
                            palette.primary_blue
                        } else {
                            palette.fg
                        },
                        palette.border,
                        Message::SftpEditorToggleFind,
                    ),
                    pill_btn(
                        Some(icons::WRAP_TEXT),
                        "Wrap",
                        if *wrap_lines {
                            palette.selected
                        } else {
                            palette.bg_input
                        },
                        palette.hover,
                        if *wrap_lines {
                            palette.primary_blue
                        } else {
                            palette.fg
                        },
                        palette.border,
                        Message::SftpEditorToggleWrap,
                    ),
                    pill_btn(
                        Some(icons::CODE),
                        "Format",
                        palette.bg_input,
                        palette.hover,
                        palette.fg,
                        palette.border,
                        Message::SftpEditorFormat,
                    ),
                    row![
                        toolbar_icon_btn(
                            icons::ZOOM_OUT,
                            false,
                            palette,
                            Message::SftpEditorZoom(-1.0),
                        ),
                        text(format!("{}px", *font_size as u32))
                            .size(11.5)
                            .font(Font::MONOSPACE)
                            .color(palette.fg_muted),
                        toolbar_icon_btn(
                            icons::ZOOM_IN,
                            false,
                            palette,
                            Message::SftpEditorZoom(1.0),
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
                        Message::SftpEditorRevert,
                    ),
                    pill_btn(
                        Some(icons::CHECK),
                        "Save",
                        palette.primary_btn,
                        palette.primary_btn_hover,
                        Color::WHITE,
                        Color::TRANSPARENT,
                        Message::SftpSubmitModal,
                    ),
                    toolbar_icon_btn(icons::CLOSE, false, palette, Message::SftpCancelModal),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([12, 18])
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.bg_elev)),
                ..container::Style::default()
            });

            let mut root_col = Column::new()
                .width(Length::Fill)
                .push(header)
                .push(h_divider(palette.border));

            if *show_find {
                let total_matches = if find_query.is_empty() {
                    0
                } else {
                    full_text
                        .to_ascii_lowercase()
                        .match_indices(&find_query.to_ascii_lowercase())
                        .count()
                };
                let match_label = if find_query.is_empty() {
                    "0 matches".to_string()
                } else if total_matches == 0 {
                    "0 of 0".to_string()
                } else {
                    format!(
                        "{} of {}",
                        (*find_match_index % total_matches) + 1,
                        total_matches
                    )
                };
                let find_bar = container(
                    row![
                        icons::icon(icons::SEARCH, 13.5, palette.fg_muted),
                        container(modern_input_resting(
                            "Find in file…",
                            find_query,
                            palette,
                            false,
                            Message::SftpEditorFindQuery,
                        ))
                        .width(Length::Fixed(240.0)),
                        text(match_label)
                            .size(11.5)
                            .font(Font::MONOSPACE)
                            .color(palette.fg_muted),
                        toolbar_icon_btn(
                            icons::CHEVRON_UP,
                            false,
                            palette,
                            Message::SftpEditorFindStep(-1),
                        ),
                        toolbar_icon_btn(
                            icons::CHEVRON_DOWN,
                            false,
                            palette,
                            Message::SftpEditorFindStep(1),
                        ),
                        space::horizontal(),
                        toolbar_icon_btn(
                            icons::CLOSE,
                            false,
                            palette,
                            Message::SftpEditorToggleFind,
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

            let gutter_nums: String = (1..=line_count)
                .map(|n| n.to_string())
                .collect::<Vec<_>>()
                .join("\n");

            let gutter = container(
                text(gutter_nums)
                    .font(Font::MONOSPACE)
                    .size(*font_size)
                    .color(Color::from_rgb(0.45, 0.50, 0.62)),
            )
            .width(Length::Fixed(48.0))
            .height(Length::Fill)
            .padding([10, 8])
            .align_x(iced::alignment::Horizontal::Right)
            .style(|_| container::Style {
                background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.25))),
                ..container::Style::default()
            });

            let code_surface_bg = Color::from_rgb(0.067, 0.075, 0.110);
            let editor = text_editor(content)
                .placeholder("Empty file")
                .font(Font::MONOSPACE)
                .size(*font_size)
                .height(Length::Fill)
                .padding([10, 12])
                .style(editor_style(palette))
                .on_action(Message::SftpEditorAction);

            let code_body = container(
                scrollable(
                    row![gutter, editor]
                        .width(Length::Fill)
                        .height(Length::Fill),
                )
                .width(Length::Fill)
                .height(Length::Fixed(460.0)),
            )
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(code_surface_bg)),
                ..container::Style::default()
            });

            root_col = root_col.push(code_body);

            if let Some(err) = error {
                root_col = root_col.push(
                    container(text(err).size(12.5).color(palette.danger))
                        .padding([6, 16])
                        .width(Length::Fill),
                );
            }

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
                        background: Some(Background::Color(Color::from_rgba(
                            0.11, 0.41, 1.0, 0.14
                        ))),
                        border: Border {
                            radius: 4.0.into(),
                            ..Border::default()
                        },
                        ..container::Style::default()
                    }),
                    text(format!(
                        "{line_count} lines · {}",
                        format_bytes(byte_count as u64)
                    ))
                    .size(11.5)
                    .font(Font::MONOSPACE)
                    .color(palette.fg_muted),
                    text("Spaces: 2").size(11.5).color(palette.fg_muted),
                    space::horizontal(),
                    text(if *wrap_lines {
                        "Wrap: On · Esc Close"
                    } else {
                        "Wrap: Off · Esc Close"
                    })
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

            container(root_col)
                .width(Length::Fixed(980.0))
                .style(move |_| container::Style {
                    background: Some(Background::Color(palette.dialog_bg)),
                    border: Border {
                        color: palette.border,
                        width: 1.0,
                        radius: 12.0.into(),
                    },
                    ..container::Style::default()
                })
                .into()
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

fn detect_language(filename: &str) -> &'static str {
    let ext = Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "rs" => "Rust",
        "ts" | "tsx" => "TypeScript",
        "js" | "jsx" => "JavaScript",
        "py" => "Python",
        "json" => "JSON",
        "toml" => "TOML",
        "yaml" | "yml" => "YAML",
        "md" => "Markdown",
        "sh" | "bash" | "zsh" => "Shell",
        "html" => "HTML",
        "css" => "CSS",
        "sql" => "SQL",
        "conf" | "ini" => "Config",
        _ => "Plain Text",
    }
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
