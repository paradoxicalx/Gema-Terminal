//! Hosts & Groups screen, floating split/tag popovers, remove preview dialog, and ImportModal.

use gema_core::domain::{Group, Host, HostsSortPref, HostsViewPref};
use gema_core::quick_connect::parse_quick_connect;
use iced::mouse;
use iced::widget::{
    button, column, container, mouse_area, row, space, stack, text, text_input, Column, Row,
};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding, Shadow, Vector};

use crate::icons;
use crate::os_badge;
use crate::state::{
    ContextMenuItem, GemaApp, ImportFormat, ImportModalState, ImportStep, LocalImportTarget,
    Message, RemoveConfirmModal,
};
use crate::theme::{Palette, ThemeMode};
use crate::views::{
    clipped_col, dialog_shell, ghost_btn, h_divider, modern_field, modern_input, modern_scrollable,
    responsive_grid, section_heading, toolbar_icon_btn, truncate_visual_width, v_divider_fixed,
    view_vault_switcher_chip, FONT_BOLD, FONT_MEDIUM, FONT_SEMIBOLD, SIDEBAR_WIDTH,
};

pub fn view_hosts_screen<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let quick_valid = parse_quick_connect(&app.search_query).is_some();

    let qc_input = text_input("Find a host or ssh user@hostname…", &app.search_query)
        .on_input(Message::SearchChanged)
        .on_submit(Message::QuickConnectSubmit)
        .size(13.5)
        .padding([0, 4])
        .width(Length::Fill)
        .style(move |_, _| text_input::Style {
            background: Background::Color(Color::TRANSPARENT),
            border: Border::default(),
            icon: palette.fg_muted,
            placeholder: palette.placeholder,
            value: palette.fg,
            selection: palette.selection_bg,
        });

    let connect_bg = if quick_valid {
        palette.accent
    } else {
        palette.border
    };
    let connect_fg = if quick_valid {
        Color::WHITE
    } else {
        palette.fg_muted
    };
    let connect_btn = button(
        container(
            text("Connect")
                .size(13.0)
                .font(FONT_MEDIUM)
                .color(connect_fg),
        )
        .height(Length::Fill)
        .align_y(Alignment::Center),
    )
    .height(Length::Fixed(32.0))
    .padding([0, 12])
    .on_press_maybe(quick_valid.then_some(Message::QuickConnectSubmit))
    .style(move |_, status| button::Style {
        background: Some(Background::Color(match status {
            button::Status::Hovered | button::Status::Pressed if quick_valid => {
                palette.primary_btn_hover
            }
            _ => connect_bg,
        })),
        text_color: connect_fg,
        border: Border {
            radius: 6.0.into(),
            ..Border::default()
        },
        ..button::Style::default()
    });

    let quick_bar = container(
        row![qc_input, connect_btn]
            .spacing(8)
            .align_y(Alignment::Center),
    )
    .height(Length::Fixed(40.0))
    .padding(Padding {
        top: 4.0,
        right: 6.0,
        bottom: 4.0,
        left: 12.0,
    })
    .width(Length::Fill)
    .align_y(Alignment::Center)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_input)),
        border: Border {
            width: 0.0,
            color: Color::TRANSPARENT,
            radius: 8.0.into(),
        },
        ..container::Style::default()
    });

    // Split button: [ + New host | ▾ ]
    let split_main = button(
        container(
            row![
                icons::icon(icons::PLUS, 16.0, palette.fg),
                text("New host")
                    .size(13.0)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .height(Length::Fill)
        .align_y(Alignment::Center),
    )
    .height(Length::Fixed(32.0))
    .padding([0, 12])
    .on_press(Message::OpenNewHostDrawer)
    .style(move |_, status| button::Style {
        background: Some(Background::Color(
            if matches!(status, button::Status::Hovered) {
                palette.hover
            } else {
                Color::TRANSPARENT
            },
        )),
        text_color: palette.fg,
        ..button::Style::default()
    });

    let split_chevron = button(
        container(icons::icon(
            if app.new_host_menu_open {
                icons::CHEVRON_UP
            } else {
                icons::CHEVRON_DOWN
            },
            14.0,
            palette.fg_muted,
        ))
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill),
    )
    .width(Length::Fixed(28.0))
    .height(Length::Fixed(32.0))
    .padding(0)
    .on_press(Message::ToggleNewHostMenu)
    .style(move |_, status| button::Style {
        background: Some(Background::Color(
            if app.new_host_menu_open || matches!(status, button::Status::Hovered) {
                palette.hover
            } else {
                Color::TRANSPARENT
            },
        )),
        ..button::Style::default()
    });

    let split_btn = container(
        row![
            split_main,
            v_divider_fixed(palette.border, 20.0),
            split_chevron,
        ]
        .align_y(Alignment::Center),
    )
    .height(Length::Fixed(32.0))
    .align_y(Alignment::Center)
    .clip(true)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_input)),
        border: Border {
            radius: 7.0.into(),
            ..Border::default()
        },
        ..container::Style::default()
    });

    let vault_chip = view_vault_switcher_chip(app, palette);
    let term_btn = ghost_btn(
        Some(icons::TERMINAL_PROMPT),
        "Terminal",
        palette,
        Message::OpenNewLocalTab,
    );
    let serial_btn = ghost_btn(
        Some(icons::SERIAL),
        "Serial",
        palette,
        Message::OpenSerialDrawer,
    );

    // Lintas shows the ACTIVE view mode icon (Grid => GRID, List => LIST).
    let view_icon = match app.settings.hosts_view {
        HostsViewPref::Grid => icons::GRID,
        HostsViewPref::List => icons::LIST,
    };
    let sort_icon = match app.settings.hosts_sort {
        HostsSortPref::Az => icons::SORT_AZ,
        HostsSortPref::Recent => icons::CLOCK,
    };
    let has_tag_filter = !app.tag_filters.is_empty() || app.tag_filter.is_some();
    let right_tools = row![
        toolbar_icon_btn(view_icon, false, palette, Message::ToggleHostsView),
        toolbar_icon_btn(
            icons::TAG,
            has_tag_filter || app.tag_popover_open,
            palette,
            Message::ToggleTagPopover,
        ),
        toolbar_icon_btn(sort_icon, false, palette, Message::ToggleHostsSort),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let toolbar = container(
        row![
            row![vault_chip, split_btn, term_btn, serial_btn]
                .spacing(8)
                .align_y(Alignment::Center),
            space::horizontal(),
            right_tools,
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding([10, 0])
    .width(Length::Fill);

    let hosts_header = column![
        container(column![quick_bar, toolbar].spacing(0))
            .width(Length::Fill)
            .padding(Padding {
                top: 10.0,
                right: 14.0,
                bottom: 0.0,
                left: 14.0,
            })
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.bg_elev)),
                ..container::Style::default()
            }),
        h_divider(palette.border),
    ]
    .width(Length::Fill);

    let searching = !app.search_query.trim().is_empty();
    let groups = app.visible_groups();
    let hosts = app.visible_hosts();
    let favorites: Vec<&Host> = hosts.iter().copied().filter(|h| h.favorite).collect();
    let is_list = app.settings.hosts_view == HostsViewPref::List;
    let avail_w = (app.window_width - SIDEBAR_WIDTH - 42.0).max(260.0);

    let mut sections = Column::new().spacing(0).width(Length::Fill);

    // Breadcrumb sits inside scrollable area matching Lintas, hidden while searching.
    if !searching {
        if let Some(ref gid) = app.selected_group_id {
            let trail = app.group_breadcrumb_trail(gid);
            let mut crumb_row = Row::new().spacing(4).align_y(Alignment::Center).push(
                button(
                    text("All hosts")
                        .size(13.0)
                        .font(FONT_MEDIUM)
                        .color(palette.fg_muted),
                )
                .padding([2, 4])
                .on_press(Message::SelectGroup(None))
                .style(move |_, status| button::Style {
                    background: Some(Background::Color(match status {
                        button::Status::Hovered => palette.hover,
                        _ => Color::TRANSPARENT,
                    })),
                    border: Border {
                        radius: 4.0.into(),
                        ..Border::default()
                    },
                    ..button::Style::default()
                }),
            );
            for (idx, (id, name)) in trail.iter().enumerate() {
                let is_last = idx + 1 == trail.len();
                crumb_row =
                    crumb_row.push(icons::icon(icons::CHEVRON_RIGHT, 14.0, palette.fg_muted));
                crumb_row = crumb_row.push(
                    button(
                        text(*name)
                            .size(13.0)
                            .font(if is_last { FONT_SEMIBOLD } else { FONT_MEDIUM })
                            .color(if is_last {
                                palette.fg
                            } else {
                                palette.fg_muted
                            }),
                    )
                    .padding([2, 4])
                    .on_press(Message::SelectGroup(Some((*id).to_string())))
                    .style(move |_, status| button::Style {
                        background: Some(Background::Color(match status {
                            button::Status::Hovered if !is_last => palette.hover,
                            _ => Color::TRANSPARENT,
                        })),
                        border: Border {
                            radius: 4.0.into(),
                            ..Border::default()
                        },
                        ..button::Style::default()
                    }),
                );
            }
            sections = sections.push(container(crumb_row).padding(Padding {
                top: 16.0,
                right: 0.0,
                bottom: 0.0,
                left: 0.0,
            }));
        }
    }

    if !favorites.is_empty() {
        sections = sections.push(container(section_heading(palette, "Favorites")).padding(
            Padding {
                top: 24.0,
                right: 0.0,
                bottom: 12.0,
                left: 0.0,
            },
        ));
        sections = sections.push(render_host_collection(
            app, &favorites, avail_w, is_list, palette,
        ));
    }

    if !groups.is_empty() {
        sections = sections.push(
            container(section_heading(palette, "Groups")).padding(Padding {
                top: 24.0,
                right: 0.0,
                bottom: 12.0,
                left: 0.0,
            }),
        );
        sections = sections.push(render_group_collection(
            app, &groups, avail_w, is_list, palette,
        ));
    }

    // Lintas always renders the Hosts section (keeping favorite hosts visible in Hosts too).
    sections = sections.push(
        container(section_heading(palette, "Hosts")).padding(Padding {
            top: 24.0,
            right: 0.0,
            bottom: 12.0,
            left: 0.0,
        }),
    );

    if hosts.is_empty() {
        let empty_msg = if app.hosts.is_empty() && app.groups.is_empty() {
            "No hosts yet. Click \"New host\" or enter user@host above to connect."
        } else if searching {
            "No saved host matches. Press Enter to connect directly."
        } else {
            "No hosts match your filter."
        };
        sections = sections.push(
            container(text(empty_msg).size(13.5).color(palette.fg_muted))
                .padding([12, 2])
                .width(Length::Fill),
        );
    } else {
        sections = sections.push(render_host_collection(
            app, &hosts, avail_w, is_list, palette,
        ));
    }

    let scroll = modern_scrollable(
        container(sections)
            .padding(Padding {
                top: 4.0,
                right: 20.0,
                bottom: 28.0,
                left: 20.0,
            })
            .width(Length::Fill),
        palette,
    )
    .height(Length::Fill);

    let base = column![hosts_header, scroll]
        .width(Length::Fill)
        .height(Length::Fill);

    let mut layers: Vec<Element<'_, Message>> = vec![base.into()];

    if app.new_host_menu_open {
        layers.push(view_new_host_dropdown_overlay(palette));
    }
    if app.tag_popover_open {
        layers.push(view_tag_filter_popover_overlay(app, palette));
    }

    stack(layers)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn view_new_host_dropdown_overlay<'a>(palette: Palette) -> Element<'a, Message> {
    let row_item = |icon_bytes: &'static [u8], label: &'a str, msg: Message| {
        button(
            container(
                row![
                    icons::icon(icon_bytes, 16.0, palette.fg_muted),
                    text(label).size(13.0).font(FONT_MEDIUM).color(palette.fg),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
            .padding([8, 12])
            .width(Length::Fill),
        )
        .width(Length::Fill)
        .padding(0)
        .on_press(msg)
        .style(move |_, status| button::Style {
            background: Some(Background::Color(
                if matches!(status, button::Status::Hovered) {
                    palette.hover
                } else {
                    Color::TRANSPARENT
                },
            )),
            border: Border {
                radius: 7.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        })
    };

    let menu_card = mouse_area(
        container(
            column![
                row_item(icons::GRID, "New Group", Message::OpenNewGroupDrawer),
                row_item(icons::DOWNLOAD, "Import", Message::OpenImportModal),
            ]
            .spacing(2)
            .width(Length::Fixed(190.0)),
        )
        .padding(6)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.dropdown_menu_bg)),
            border: Border {
                width: 1.0,
                color: palette.input_border,
                radius: 12.0.into(),
            },
            shadow: palette.shadow_popover(),
            ..container::Style::default()
        }),
    )
    .on_press(Message::NoOp);

    mouse_area(
        container(menu_card)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding {
                top: 98.0,
                left: 162.0,
                right: 16.0,
                bottom: 16.0,
            }),
    )
    .on_press(Message::CloseNewHostMenu)
    .into()
}

fn view_tag_filter_popover_overlay<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let tags = app.all_tags();
    let q = app.tag_search.trim().to_ascii_lowercase();
    let filtered: Vec<String> = tags
        .into_iter()
        .filter(|t| q.is_empty() || t.to_ascii_lowercase().contains(&q))
        .collect();

    let search_row = container(
        row![
            icons::icon(icons::SEARCH, 15.0, palette.fg_muted),
            text_input("Search tags", &app.tag_search)
                .on_input(Message::TagSearchChanged)
                .size(13.0)
                .padding([4, 2])
                .width(Length::Fill)
                .style(move |_, _| text_input::Style {
                    background: Background::Color(Color::TRANSPARENT),
                    border: Border::default(),
                    icon: palette.fg_muted,
                    placeholder: palette.placeholder,
                    value: palette.fg,
                    selection: palette.selection_bg,
                }),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .height(Length::Fixed(36.0))
    .padding([0, 10])
    .width(Length::Fill)
    .align_y(Alignment::Center)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_input)),
        border: Border {
            width: 1.0,
            color: palette.border,
            radius: 10.0.into(),
        },
        ..container::Style::default()
    });

    let mut list_col = Column::new().spacing(2).width(Length::Fill);
    if filtered.is_empty() {
        list_col = list_col.push(
            container(
                text(if app.all_tags().is_empty() {
                    "No tags created yet"
                } else {
                    "No matching tags"
                })
                .size(12.5)
                .color(palette.fg_muted),
            )
            .padding([12, 8])
            .width(Length::Fill)
            .center_x(Length::Fill),
        );
    } else {
        for tag in filtered {
            let checked =
                app.tag_filters.contains(&tag) || app.tag_filter.as_deref() == Some(tag.as_str());
            let circle = container(if checked {
                Element::from(icons::icon(icons::CHECK, 11.0, Color::WHITE))
            } else {
                Element::from(space::horizontal())
            })
            .width(Length::Fixed(18.0))
            .height(Length::Fixed(18.0))
            .center_x(18.0)
            .center_y(18.0)
            .style(move |_| container::Style {
                background: Some(Background::Color(if checked {
                    palette.primary_blue
                } else {
                    Color::TRANSPARENT
                })),
                border: Border {
                    width: 1.5,
                    color: if checked {
                        palette.primary_blue
                    } else {
                        palette.fg_muted
                    },
                    radius: 9.0.into(),
                },
                ..container::Style::default()
            });

            let tag_row = button(
                container(
                    row![
                        circle,
                        text(tag.clone())
                            .size(13.0)
                            .font(if checked { FONT_SEMIBOLD } else { FONT_MEDIUM })
                            .color(palette.fg)
                            .width(Length::Fill)
                            .wrapping(text::Wrapping::None),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .padding([6, 8])
                .width(Length::Fill),
            )
            .width(Length::Fill)
            .padding(0)
            .on_press(Message::ToggleTagFilter(tag))
            .style(move |_, status| button::Style {
                background: Some(Background::Color(
                    if matches!(status, button::Status::Hovered) {
                        palette.hover
                    } else {
                        Color::TRANSPARENT
                    },
                )),
                border: Border {
                    radius: 7.0.into(),
                    ..Border::default()
                },
                ..button::Style::default()
            });
            list_col = list_col.push(tag_row);
        }
    }

    let clear_btn = button(
        container(
            text("Clear selection")
                .size(12.5)
                .font(FONT_MEDIUM)
                .color(palette.fg_muted),
        )
        .padding([6, 8])
        .width(Length::Fill)
        .center_x(Length::Fill),
    )
    .width(Length::Fill)
    .padding(0)
    .on_press(Message::ClearTagFilters)
    .style(move |_, status| button::Style {
        background: Some(Background::Color(
            if matches!(status, button::Status::Hovered) {
                palette.hover
            } else {
                Color::TRANSPARENT
            },
        )),
        border: Border {
            radius: 7.0.into(),
            ..Border::default()
        },
        ..button::Style::default()
    });

    let popover_card = mouse_area(
        container(
            column![
                search_row,
                container(modern_scrollable(list_col, palette).width(Length::Fill))
                    .max_height(220.0)
                    .width(Length::Fill),
                h_divider(palette.border),
                clear_btn,
            ]
            .spacing(8)
            .width(Length::Fixed(248.0)),
        )
        .padding(12)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.dropdown_menu_bg)),
            border: Border {
                width: 1.0,
                color: palette.input_border,
                radius: 14.0.into(),
            },
            shadow: palette.shadow_popover(),
            ..container::Style::default()
        }),
    )
    .on_press(Message::NoOp);

    mouse_area(
        container(popover_card)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::End)
            .padding(Padding {
                top: 98.0,
                left: 16.0,
                right: 52.0,
                bottom: 16.0,
            }),
    )
    .on_press(Message::ToggleTagPopover)
    .into()
}

fn render_group_collection<'a>(
    app: &'a GemaApp,
    groups: &[&'a Group],
    avail_w: f32,
    is_list: bool,
    palette: Palette,
) -> Element<'a, Message> {
    if is_list {
        let mut col = Column::new().spacing(8).width(Length::Fill);
        for g in groups {
            col = col.push(view_group_card(app, g, true, palette));
        }
        return col.into();
    }
    let items: Vec<Element<'a, Message>> = groups
        .iter()
        .map(|g| view_group_card(app, g, false, palette))
        .collect();
    responsive_grid(avail_w, 230.0, 12.0, items)
}

fn render_host_collection<'a>(
    app: &'a GemaApp,
    hosts: &[&'a Host],
    avail_w: f32,
    is_list: bool,
    palette: Palette,
) -> Element<'a, Message> {
    if is_list {
        let mut col = Column::new().spacing(8).width(Length::Fill);
        for h in hosts {
            col = col.push(view_host_card(app, h, true, palette));
        }
        return col.into();
    }
    let items: Vec<Element<'a, Message>> = hosts
        .iter()
        .map(|h| view_host_card(app, h, false, palette))
        .collect();
    responsive_grid(avail_w, 230.0, 12.0, items)
}

fn view_group_card<'a>(
    app: &'a GemaApp,
    group: &'a Group,
    is_list: bool,
    palette: Palette,
) -> Element<'a, Message> {
    let badge_navy = palette.badge_navy;
    let badge = container(icons::icon(icons::GRID, 20.0, Color::WHITE))
        .width(Length::Fixed(40.0))
        .height(Length::Fixed(40.0))
        .center_x(Length::Fixed(40.0))
        .center_y(Length::Fixed(40.0))
        .style(move |_| container::Style {
            background: Some(Background::Color(badge_navy)),
            border: Border {
                radius: 10.0.into(),
                ..Border::default()
            },
            ..container::Style::default()
        });

    let count = app.host_count_deep(&group.id);
    let sub = if count == 1 {
        "1 Host".to_string()
    } else {
        format!("{count} Hosts")
    };

    let hovered = app.hovered_group_id.as_deref() == Some(group.id.as_str());
    let min_h = if is_list { 50.0 } else { 64.0 };

    let title_units = if is_list { 90 } else { 36 };
    let sub_units = if is_list { 100 } else { 38 };
    let mut card_row = row![
        badge,
        clipped_col(
            column![
                text(truncate_visual_width(&group.name, title_units))
                    .size(13.5)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg)
                    .width(Length::Fill)
                    .wrapping(text::Wrapping::None),
                text(truncate_visual_width(&sub, sub_units))
                    .size(12.0)
                    .color(palette.fg_muted)
                    .width(Length::Fill)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(2)
            .width(Length::Fill),
        ),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    if hovered {
        card_row = card_row.push(toolbar_icon_btn(
            icons::PENCIL,
            false,
            palette,
            Message::OpenEditGroupDrawer(group.id.clone()),
        ));
    }

    let card_container = container(card_row)
        .padding([0.0, 14.0])
        .width(Length::Fill)
        .height(Length::Fixed(min_h))
        .align_y(Alignment::Center)
        .clip(true)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg_elev)),
            text_color: Some(palette.fg),
            border: Border {
                color: if hovered {
                    palette.accent
                } else {
                    palette.border
                },
                width: if hovered { 1.5 } else { 1.0 },
                radius: 12.0.into(),
            },
            shadow: if hovered {
                Shadow {
                    color: Color::from_rgba(
                        palette.accent.r,
                        palette.accent.g,
                        palette.accent.b,
                        0.28,
                    ),
                    offset: Vector::new(0.0, 1.0),
                    blur_radius: 4.0,
                }
            } else {
                palette.shadow_card()
            },
            ..container::Style::default()
        });

    let ctx_items = vec![
        ContextMenuItem {
            label: "Open".to_string(),
            icon: Some(icons::GRID),
            danger: false,
            divider_before: false,
            action: Box::new(Message::SelectGroup(Some(group.id.clone()))),
        },
        ContextMenuItem {
            label: "Edit".to_string(),
            icon: Some(icons::PENCIL),
            danger: false,
            divider_before: false,
            action: Box::new(Message::OpenEditGroupDrawer(group.id.clone())),
        },
        ContextMenuItem {
            label: "Remove".to_string(),
            icon: Some(icons::TRASH),
            danger: true,
            divider_before: true,
            action: Box::new(Message::PromptRemoveGroup(group.id.clone())),
        },
    ];

    mouse_area(card_container)
        .on_enter(Message::HoverGroupCard(group.id.clone()))
        .on_exit(Message::LeaveGroupCard(group.id.clone()))
        .on_press(Message::SelectGroup(Some(group.id.clone())))
        .on_right_press(Message::OpenContextMenu(ctx_items))
        .interaction(mouse::Interaction::Pointer)
        .into()
}

fn view_host_card<'a>(
    app: &'a GemaApp,
    host: &'a Host,
    is_list: bool,
    palette: Palette,
) -> Element<'a, Message> {
    let badge = os_badge::view_os_badge(
        host.os_hint.as_deref(),
        &host.label,
        &host.address,
        &host.tags,
        palette,
        (40.0, 20.0, 10.0),
    );

    let mut parts = vec![if host.telnet_enabled {
        "telnet"
    } else if host.mosh_enabled {
        "mosh"
    } else {
        "ssh"
    }
    .to_string()];

    if let Some(ref user) = host.username {
        if !user.is_empty() {
            parts.push(user.clone());
        }
    } else if let Some(ref iid) = host.identity_id {
        if let Some(ident) = app.identities.iter().find(|i| i.id == *iid) {
            if !ident.username.is_empty() {
                parts.push(ident.username.clone());
            }
        }
    }
    if !host.tags.is_empty() {
        parts.push(host.tags.join(", "));
    }
    let title_units = if is_list { 90 } else { 36 };
    let sub_units = if is_list { 100 } else { 38 };
    let subtitle = truncate_visual_width(&parts.join(", "), sub_units);

    let selected = app.selected_host_id.as_deref() == Some(host.id.as_str());
    let hovered = app.hovered_host_id.as_deref() == Some(host.id.as_str());

    let mut right_icons = Row::new().spacing(4).align_y(Alignment::Center);
    if host.favorite {
        right_icons = right_icons.push(container(icons::icon(
            icons::STAR_FILLED,
            14.0,
            Color::from_rgb8(0xf5, 0x9e, 0x0b),
        )));
    }
    if hovered {
        right_icons = right_icons.push(toolbar_icon_btn(
            icons::PENCIL,
            false,
            palette,
            Message::OpenEditHostDrawer(host.id.clone()),
        ));
    }

    let min_h = if is_list { 50.0 } else { 64.0 };
    let highlighted = selected || hovered;

    let card_container = container(
        row![
            badge,
            clipped_col(
                column![
                    text(truncate_visual_width(&host.label, title_units))
                        .size(13.5)
                        .font(FONT_SEMIBOLD)
                        .color(palette.fg)
                        .width(Length::Fill)
                        .wrapping(text::Wrapping::None),
                    text(subtitle)
                        .size(12.0)
                        .color(palette.fg_muted)
                        .width(Length::Fill)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(2)
                .width(Length::Fill),
            ),
            right_icons,
        ]
        .spacing(12)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fixed(min_h))
    .padding([0.0, 14.0])
    .align_y(Alignment::Center)
    .clip(true)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_elev)),
        text_color: Some(palette.fg),
        border: Border {
            color: if highlighted {
                palette.accent
            } else {
                palette.border
            },
            width: if highlighted { 1.5 } else { 1.0 },
            radius: 12.0.into(),
        },
        shadow: if highlighted {
            Shadow {
                color: Color::from_rgba(palette.accent.r, palette.accent.g, palette.accent.b, 0.32),
                offset: Vector::new(0.0, 1.0),
                blur_radius: 5.0,
            }
        } else {
            palette.shadow_card()
        },
        ..container::Style::default()
    });

    let ctx_items = vec![
        ContextMenuItem {
            label: "Connect".to_string(),
            icon: Some(icons::TERMINAL_PROMPT),
            danger: false,
            divider_before: false,
            action: Box::new(Message::OpenHostTerminal(host.id.clone())),
        },
        ContextMenuItem {
            label: "Connect via SFTP".to_string(),
            icon: Some(icons::ARROWS_LR),
            danger: false,
            divider_before: false,
            action: Box::new(Message::OpenHostSftp(host.id.clone())),
        },
        ContextMenuItem {
            label: if host.favorite {
                "Remove from Favorites".to_string()
            } else {
                "Add to Favorites".to_string()
            },
            icon: Some(icons::STAR),
            danger: false,
            divider_before: true,
            action: Box::new(Message::ToggleHostFavorite(host.id.clone())),
        },
        ContextMenuItem {
            label: "Edit".to_string(),
            icon: Some(icons::PENCIL),
            danger: false,
            divider_before: false,
            action: Box::new(Message::OpenEditHostDrawer(host.id.clone())),
        },
        ContextMenuItem {
            label: "Duplicate".to_string(),
            icon: Some(icons::COPY),
            danger: false,
            divider_before: false,
            action: Box::new(Message::DuplicateHost(host.id.clone())),
        },
        ContextMenuItem {
            label: "Remove".to_string(),
            icon: Some(icons::TRASH),
            danger: true,
            divider_before: true,
            action: Box::new(Message::PromptRemoveHost(host.id.clone())),
        },
    ];

    mouse_area(card_container)
        .on_enter(Message::HoverHostCard(host.id.clone()))
        .on_exit(Message::LeaveHostCard(host.id.clone()))
        .on_press(Message::SelectHostCard(Some(host.id.clone())))
        .on_double_click(Message::OpenHostTerminal(host.id.clone()))
        .on_right_press(Message::OpenContextMenu(ctx_items))
        .interaction(mouse::Interaction::Pointer)
        .into()
}

pub fn view_remove_confirm_modal<'a>(
    app: &'a GemaApp,
    modal: &'a RemoveConfirmModal,
    palette: Palette,
) -> Element<'a, Message> {
    let (title, prompt, preview): (&str, &str, Element<'a, Message>) = match modal {
        RemoveConfirmModal::Host(id) => {
            if let Some(h) = app.hosts.iter().find(|h| &h.id == id) {
                let badge = os_badge::view_os_badge(
                    h.os_hint.as_deref(),
                    &h.label,
                    &h.address,
                    &h.tags,
                    palette,
                    (38.0, 19.0, 9.0),
                );
                let user_sub = h
                    .username
                    .as_deref()
                    .map(|u| format!("{u}@{}", h.address))
                    .unwrap_or_else(|| h.address.clone());
                let card = container(
                    row![
                        badge,
                        column![
                            text(&h.label)
                                .size(14.0)
                                .font(FONT_SEMIBOLD)
                                .color(palette.fg),
                            text(user_sub).size(12.5).color(palette.fg_muted),
                        ]
                        .spacing(2),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                )
                .padding([12, 14])
                .width(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(palette.bg_input)),
                    border: Border {
                        width: 1.0,
                        color: palette.border,
                        radius: 10.0.into(),
                    },
                    ..container::Style::default()
                });
                (
                    "Remove host",
                    "This host and its saved connection configuration will be permanently removed.",
                    card.into(),
                )
            } else {
                (
                    "Remove host",
                    "Remove selected host?",
                    space::horizontal().into(),
                )
            }
        }
        RemoveConfirmModal::Group(id) => {
            let group_name = app
                .groups
                .iter()
                .find(|g| &g.id == id)
                .map(|g| g.name.as_str())
                .unwrap_or("Group");
            let count = app.host_count_deep(id);
            let card = confirm_preview_card(
                icons::GRID,
                group_name.to_string(),
                format!("{count} Hosts inside"),
                palette,
            );
            (
                "Remove group",
                "Hosts inside this group will move up to the parent level.",
                card,
            )
        }
        RemoveConfirmModal::Key(id) => {
            let key = app.keys.iter().find(|k| &k.id == id);
            let label = key.map_or("SSH Key", |k| k.label.as_str()).to_string();
            let sub = key
                .map(|k| k.key_type.as_str().to_uppercase())
                .unwrap_or_else(|| "SSH private & public key".to_string());
            (
                "Remove SSH key",
                "This SSH key will be removed from your keychain and any identities referencing it.",
                confirm_preview_card(icons::KEY, label, sub, palette),
            )
        }
        RemoveConfirmModal::Identity(id) => {
            let ident = app.identities.iter().find(|i| &i.id == id);
            let label = ident.map_or("Identity", |i| i.label.as_str()).to_string();
            let sub = ident
                .map(|i| {
                    if i.username.is_empty() {
                        "Credential profile".to_string()
                    } else {
                        i.username.clone()
                    }
                })
                .unwrap_or_default();
            (
                "Remove identity",
                "This identity will be detached from hosts that reference it.",
                confirm_preview_card(icons::USER, label, sub, palette),
            )
        }
        RemoveConfirmModal::Snippet(id) => {
            let snippet = app.snippets.iter().find(|s| &s.id == id);
            let label = snippet.map_or("Snippet", |s| s.label.as_str()).to_string();
            let sub = snippet
                .map(|s| s.text.lines().next().unwrap_or("").trim().to_string())
                .unwrap_or_default();
            (
                "Remove snippet",
                "This command snippet will be permanently removed.",
                confirm_preview_card(icons::BRACES, label, sub, palette),
            )
        }
        RemoveConfirmModal::PortForward(id) => {
            let pf = app.port_forwards.iter().find(|p| &p.id == id);
            let label = pf
                .map_or("Port forwarding", |p| p.label.as_str())
                .to_string();
            let sub = pf
                .map(|p| format!("{}:{}", p.bind_address, p.bind_port))
                .unwrap_or_default();
            (
                "Remove port forwarding",
                "Active tunnels for this rule will be stopped and removed.",
                confirm_preview_card(icons::ARROWS_LR, label, sub, palette),
            )
        }
        RemoveConfirmModal::RemoteDesktop(id) => {
            let desktop = app.remote_desktops.iter().find(|d| &d.id == id);
            let label = desktop
                .map_or("Remote desktop", |d| d.label.as_str())
                .to_string();
            let sub = desktop
                .map(|d| {
                    format!(
                        "{} · {}:{}",
                        d.protocol.label(),
                        d.address,
                        d.effective_port()
                    )
                })
                .unwrap_or_default();
            (
                "Remove remote desktop",
                "This connection and its saved password will be permanently removed.",
                confirm_preview_card(icons::MONITOR, label, sub, palette),
            )
        }
    };

    let body = column![text(prompt).size(13.5).color(palette.fg_muted), preview,]
        .spacing(14)
        .into();

    let confirm_btn = button(
        container(
            text("Remove")
                .size(13.0)
                .font(FONT_SEMIBOLD)
                .color(Color::WHITE),
        )
        .height(Length::Fill)
        .align_y(Alignment::Center),
    )
    .height(Length::Fixed(34.0))
    .padding([0, 16])
    .on_press(Message::ConfirmRemoveModalDelete)
    .style(move |_, status| button::Style {
        background: Some(Background::Color(
            if matches!(status, button::Status::Hovered) {
                palette.danger_hover
            } else {
                Color::from_rgb8(0xf2, 0x5a, 0x5a)
            },
        )),
        text_color: Color::WHITE,
        border: Border {
            radius: 7.0.into(),
            ..Border::default()
        },
        ..button::Style::default()
    });

    let actions = row![
        ghost_btn(None, "Cancel", palette, Message::CancelRemoveConfirmModal),
        confirm_btn,
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .into();

    dialog_shell(
        palette,
        title,
        460.0,
        body,
        actions,
        Message::CancelRemoveConfirmModal,
    )
}

fn confirm_preview_card<'a>(
    icon_bytes: &'static [u8],
    title: String,
    subtitle: String,
    palette: Palette,
) -> Element<'a, Message> {
    container(
        row![
            container(icons::icon(icon_bytes, 18.0, Color::WHITE))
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
                }),
            column![
                text(title).size(14.0).font(FONT_SEMIBOLD).color(palette.fg),
                text(subtitle).size(12.5).color(palette.fg_muted),
            ]
            .spacing(2),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
    )
    .padding([12, 14])
    .width(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_input)),
        border: Border {
            width: 1.0,
            color: palette.border,
            radius: 10.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

pub fn view_import_modal<'a>(
    modal: &'a ImportModalState,
    palette: Palette,
) -> Element<'a, Message> {
    let dark = palette.mode == ThemeMode::Dark;
    let body: Element<'a, Message>;
    let actions: Element<'a, Message>;

    match modal.step {
        ImportStep::SelectFormat => {
            let hero = row![
                container(icons::icon(icons::UPLOAD, 30.0, Color::WHITE))
                    .width(Length::Fixed(64.0))
                    .height(Length::Fixed(64.0))
                    .center_x(64.0)
                    .center_y(64.0)
                    .style(move |_| container::Style {
                        background: Some(Background::Color(palette.primary_blue)),
                        border: Border {
                            radius: 16.0.into(),
                            ..Border::default()
                        },
                        shadow: Shadow {
                            color: Color::from_rgba(0.11, 0.41, 1.0, 0.35),
                            offset: Vector::new(0.0, 6.0),
                            blur_radius: 16.0,
                        },
                        ..container::Style::default()
                    }),
                column![
                    text("Import Hosts & Keys")
                        .size(20.0)
                        .font(FONT_BOLD)
                        .color(palette.fg),
                    text("Select a source format to preview and cherry-pick items into your active vault.")
                        .size(13.0)
                        .color(palette.fg_muted),
                ]
                .spacing(4)
                .width(Length::Fill),
            ]
            .spacing(16)
            .align_y(Alignment::Center);

            let mut tiles: Vec<Element<'a, Message>> = Vec::new();
            for fmt in ImportFormat::ALL_TILES {
                let (badge_bg, badge_fg, icon_bytes) = match fmt {
                    ImportFormat::SshConfig => (
                        Color::from_rgb8(0x1d, 0x72, 0xfe),
                        Color::WHITE,
                        icons::TERMINAL_PROMPT,
                    ),
                    ImportFormat::Termius => (
                        Color::from_rgb8(0x63, 0x66, 0xf1),
                        Color::WHITE,
                        icons::TERMINAL_PROMPT,
                    ),
                    ImportFormat::Tabby => (
                        Color::from_rgb8(0xf4, 0x3f, 0x5e),
                        Color::WHITE,
                        icons::SERVER,
                    ),
                    ImportFormat::Csv => (
                        Color::from_rgb8(0x10, 0xb9, 0x81),
                        Color::WHITE,
                        icons::FILE_TEXT,
                    ),
                    ImportFormat::Putty => (
                        Color::from_rgb8(0x0e, 0xa5, 0xe9),
                        Color::WHITE,
                        icons::LAPTOP,
                    ),
                    ImportFormat::MobaXterm => (
                        Color::from_rgb8(0x63, 0x66, 0xf1),
                        Color::WHITE,
                        icons::COLUMNS,
                    ),
                    ImportFormat::SecureCrt => (
                        Color::from_rgb8(0x8b, 0x5c, 0xf6),
                        Color::WHITE,
                        icons::LOCK,
                    ),
                    ImportFormat::AwsEc2 => (
                        Color::from_rgb8(0xf5, 0x9e, 0x0b),
                        Color::WHITE,
                        icons::SERVER,
                    ),
                    ImportFormat::DigitalOcean => (
                        Color::from_rgb8(0x00, 0x80, 0xff),
                        Color::WHITE,
                        icons::GLOBE,
                    ),
                    ImportFormat::Gcp => (
                        Color::from_rgb8(0x42, 0x85, 0xf4),
                        Color::WHITE,
                        icons::NETWORK,
                    ),
                    ImportFormat::Ansible => (
                        Color::from_rgb8(0xee, 0x00, 0x00),
                        Color::WHITE,
                        icons::BRACES,
                    ),
                    ImportFormat::LintasJson => {
                        (palette.primary_blue, Color::WHITE, icons::DOWNLOAD)
                    }
                };
                let tile = button(
                    container(
                        column![
                            container(icons::icon(icon_bytes, 20.0, badge_fg))
                                .width(Length::Fixed(42.0))
                                .height(Length::Fixed(42.0))
                                .center_x(42.0)
                                .center_y(42.0)
                                .style(move |_| container::Style {
                                    background: Some(Background::Color(badge_bg)),
                                    border: Border {
                                        radius: 12.0.into(),
                                        ..Border::default()
                                    },
                                    ..container::Style::default()
                                }),
                            text(fmt.label())
                                .size(12.0)
                                .font(FONT_SEMIBOLD)
                                .color(palette.fg)
                                .wrapping(text::Wrapping::None),
                        ]
                        .spacing(8)
                        .align_x(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .height(Length::Fixed(92.0))
                    .center_x(Length::Fill)
                    .center_y(Length::Fill),
                )
                .width(Length::Fill)
                .padding(0)
                .on_press(Message::ImportSelectFormat(fmt))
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
                                palette.accent
                            } else {
                                palette.border
                            },
                            radius: 14.0.into(),
                        },
                        shadow: palette.shadow_card(),
                        ..button::Style::default()
                    }
                });
                tiles.push(tile.into());
            }

            let mut select_col = Column::new().spacing(16).push(hero);

            if modal.detected_apps.termius.detected || modal.detected_apps.tabby.detected {
                let mut detected_cards = Column::new().spacing(8).width(Length::Fill);

                let detected_card = |badge_bg: Color,
                                     icon_bytes: &'static [u8],
                                     name: &'static str,
                                     desc: String,
                                     target: LocalImportTarget|
                 -> Element<'a, Message> {
                    let auto_btn = button(
                        container(
                            text("Auto-Import")
                                .size(12.5)
                                .font(FONT_SEMIBOLD)
                                .color(Color::WHITE),
                        )
                        .height(Length::Fill)
                        .align_y(Alignment::Center),
                    )
                    .height(Length::Fixed(32.0))
                    .padding([0, 14])
                    .on_press(Message::ImportAutoDetect(target))
                    .style(move |_, status| button::Style {
                        background: Some(Background::Color(
                            if matches!(status, button::Status::Hovered) {
                                palette.primary_btn_hover
                            } else {
                                palette.primary_blue
                            },
                        )),
                        border: Border {
                            radius: 8.0.into(),
                            ..Border::default()
                        },
                        ..button::Style::default()
                    });

                    container(
                        row![
                            container(icons::icon(icon_bytes, 20.0, Color::WHITE))
                                .width(Length::Fixed(40.0))
                                .height(Length::Fixed(40.0))
                                .center_x(40.0)
                                .center_y(40.0)
                                .style(move |_| container::Style {
                                    background: Some(Background::Color(badge_bg)),
                                    border: Border {
                                        radius: 10.0.into(),
                                        ..Border::default()
                                    },
                                    ..container::Style::default()
                                }),
                            column![
                                text(name).size(13.5).font(FONT_SEMIBOLD).color(palette.fg),
                                text(desc).size(12.0).color(palette.fg_muted),
                            ]
                            .spacing(2)
                            .width(Length::Fill),
                            auto_btn,
                        ]
                        .spacing(12)
                        .align_y(Alignment::Center),
                    )
                    .padding([10, 14])
                    .width(Length::Fill)
                    .style(move |_| container::Style {
                        background: Some(Background::Color(palette.bg_elev)),
                        border: Border {
                            width: 1.0,
                            color: palette.border,
                            radius: 12.0.into(),
                        },
                        shadow: palette.shadow_card(),
                        ..container::Style::default()
                    })
                    .into()
                };

                if modal.detected_apps.termius.detected {
                    detected_cards = detected_cards.push(detected_card(
                        Color::from_rgb8(0x63, 0x66, 0xf1),
                        icons::TERMINAL_PROMPT,
                        "Termius",
                        "Local database found (hosts, credentials & keys)".to_string(),
                        LocalImportTarget::Termius,
                    ));
                }
                if modal.detected_apps.tabby.detected {
                    let desc = match modal.detected_apps.tabby.host_count {
                        Some(n) => format!("{n} SSH profiles found"),
                        None => "Local config.yaml found".to_string(),
                    };
                    detected_cards = detected_cards.push(detected_card(
                        Color::from_rgb8(0xf4, 0x3f, 0x5e),
                        icons::SERVER,
                        "Tabby",
                        desc,
                        LocalImportTarget::Tabby,
                    ));
                }

                let detected_hdr = row![
                    text("Detected on this machine")
                        .size(12.5)
                        .font(FONT_SEMIBOLD)
                        .color(palette.accent)
                        .width(Length::Fill),
                    container(
                        text("DIRECT IMPORT")
                            .size(10.5)
                            .font(FONT_BOLD)
                            .color(palette.primary_blue),
                    )
                    .padding([2, 8])
                    .style(move |_| container::Style {
                        background: Some(Background::Color(Color::from_rgba(
                            0.11, 0.45, 1.0, 0.14
                        ))),
                        border: Border {
                            radius: 999.0.into(),
                            ..Border::default()
                        },
                        ..container::Style::default()
                    }),
                ]
                .align_y(Alignment::Center);

                select_col = select_col.push(
                    column![detected_hdr, detected_cards]
                        .spacing(8)
                        .width(Length::Fill),
                );
            }

            let grid = responsive_grid(600.0, 118.0, 10.0, tiles);
            select_col = select_col.push(grid);
            body = select_col.into();
            actions = row![
                ghost_btn(None, "Later", palette, Message::CloseImportModal),
                button(
                    text("Import Gema Backup")
                        .size(13.0)
                        .font(FONT_SEMIBOLD)
                        .color(palette.accent),
                )
                .padding([6, 10])
                .on_press(Message::ImportSelectFormat(ImportFormat::LintasJson))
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
            .spacing(12)
            .align_y(Alignment::Center)
            .into();
        }
        ImportStep::UploadFile => {
            let fmt = modal.format.unwrap_or(ImportFormat::SshConfig);
            let dropzone = container(
                column![
                    container(icons::icon(icons::UPLOAD, 28.0, palette.accent))
                        .width(Length::Fixed(54.0))
                        .height(Length::Fixed(54.0))
                        .center_x(54.0)
                        .center_y(54.0)
                        .style(move |_| container::Style {
                            background: Some(Background::Color(Color::from_rgba(
                                palette.accent.r,
                                palette.accent.g,
                                palette.accent.b,
                                0.14,
                            ))),
                            border: Border {
                                radius: 14.0.into(),
                                ..Border::default()
                            },
                            ..container::Style::default()
                        }),
                    text(fmt.badge_hint())
                        .size(13.5)
                        .font(FONT_SEMIBOLD)
                        .color(palette.fg),
                    button(
                        text("Browse local file…")
                            .size(13.0)
                            .font(FONT_SEMIBOLD)
                            .color(palette.accent),
                    )
                    .padding([6, 12])
                    .on_press(Message::ImportBrowseFile)
                    .style(move |_, status| button::Style {
                        background: Some(Background::Color(
                            if matches!(status, button::Status::Hovered) {
                                palette.hover
                            } else {
                                palette.bg_input
                            },
                        )),
                        border: Border {
                            width: 1.0,
                            color: palette.border,
                            radius: 8.0.into(),
                        },
                        ..button::Style::default()
                    }),
                ]
                .spacing(10)
                .align_x(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([24, 16])
            .center_x(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(if dark {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.02)
                } else {
                    palette.bg_input
                })),
                border: Border {
                    width: 1.5,
                    color: palette.input_border,
                    radius: 16.0.into(),
                },
                ..container::Style::default()
            });

            let mut col = Column::new().spacing(14);

            if fmt == ImportFormat::Termius && modal.detected_apps.termius.detected {
                let auto_btn = button(
                    container(
                        text("Auto-Import")
                            .size(12.5)
                            .font(FONT_SEMIBOLD)
                            .color(Color::WHITE),
                    )
                    .height(Length::Fill)
                    .align_y(Alignment::Center),
                )
                .height(Length::Fixed(30.0))
                .padding([0, 12])
                .on_press(Message::ImportAutoDetect(LocalImportTarget::Termius))
                .style(move |_, status| button::Style {
                    background: Some(Background::Color(
                        if matches!(status, button::Status::Hovered) {
                            palette.primary_btn_hover
                        } else {
                            palette.primary_blue
                        },
                    )),
                    border: Border {
                        radius: 7.0.into(),
                        ..Border::default()
                    },
                    ..button::Style::default()
                });
                col = col.push(
                    container(
                        row![
                            column![
                                text("Local Termius installation detected")
                                    .size(13.0)
                                    .font(FONT_SEMIBOLD)
                                    .color(palette.fg),
                                text("Import directly from your local Termius database in 1 click")
                                    .size(12.0)
                                    .color(palette.fg_muted),
                            ]
                            .spacing(2)
                            .width(Length::Fill),
                            auto_btn,
                        ]
                        .spacing(10)
                        .align_y(Alignment::Center),
                    )
                    .padding([10, 12])
                    .width(Length::Fill)
                    .style(move |_| container::Style {
                        background: Some(Background::Color(Color::from_rgba(
                            0.11, 0.45, 1.0, 0.09,
                        ))),
                        border: Border {
                            width: 1.0,
                            color: Color::from_rgba(0.11, 0.45, 1.0, 0.25),
                            radius: 10.0.into(),
                        },
                        ..container::Style::default()
                    }),
                );
            } else if fmt == ImportFormat::Tabby && modal.detected_apps.tabby.detected {
                let desc = match modal.detected_apps.tabby.host_count {
                    Some(n) => format!("Found {n} SSH profiles in ~/.config/tabby/config.yaml"),
                    None => "Import directly from your local config.yaml in 1 click".to_string(),
                };
                let auto_btn = button(
                    container(
                        text("Auto-Import")
                            .size(12.5)
                            .font(FONT_SEMIBOLD)
                            .color(Color::WHITE),
                    )
                    .height(Length::Fill)
                    .align_y(Alignment::Center),
                )
                .height(Length::Fixed(30.0))
                .padding([0, 12])
                .on_press(Message::ImportAutoDetect(LocalImportTarget::Tabby))
                .style(move |_, status| button::Style {
                    background: Some(Background::Color(
                        if matches!(status, button::Status::Hovered) {
                            palette.primary_btn_hover
                        } else {
                            palette.primary_blue
                        },
                    )),
                    border: Border {
                        radius: 7.0.into(),
                        ..Border::default()
                    },
                    ..button::Style::default()
                });
                col = col.push(
                    container(
                        row![
                            column![
                                text("Local Tabby installation detected")
                                    .size(13.0)
                                    .font(FONT_SEMIBOLD)
                                    .color(palette.fg),
                                text(desc).size(12.0).color(palette.fg_muted),
                            ]
                            .spacing(2)
                            .width(Length::Fill),
                            auto_btn,
                        ]
                        .spacing(10)
                        .align_y(Alignment::Center),
                    )
                    .padding([10, 12])
                    .width(Length::Fill)
                    .style(move |_| container::Style {
                        background: Some(Background::Color(Color::from_rgba(
                            0.11, 0.45, 1.0, 0.09,
                        ))),
                        border: Border {
                            width: 1.0,
                            color: Color::from_rgba(0.11, 0.45, 1.0, 0.25),
                            radius: 10.0.into(),
                        },
                        ..container::Style::default()
                    }),
                );
            }

            col = col.push(dropzone).push(modern_field(
                "Source File Path",
                true,
                match fmt {
                    ImportFormat::Termius => "/path/to/termius-export.json or .csv",
                    ImportFormat::Tabby => "~/.config/tabby/config.yaml",
                    _ => "~/.ssh/config or /path/to/export",
                },
                &modal.file_path,
                palette,
                false,
                Message::ImportFilePathChanged,
            ));

            if fmt == ImportFormat::LintasJson {
                col = col.push(modern_field(
                    "Archive Password (if encrypted)",
                    false,
                    "Leave empty for plain JSON export",
                    &modal.password,
                    palette,
                    true,
                    Message::ImportPasswordChanged,
                ));
            }

            if fmt == ImportFormat::Tabby && modal.needs_vault_passphrase {
                let amber = Color::from_rgb8(0xf5, 0x9e, 0x0b);
                let unlock_btn = button(
                    container(
                        text("Unlock")
                            .size(13.0)
                            .font(FONT_SEMIBOLD)
                            .color(Color::WHITE),
                    )
                    .height(Length::Fill)
                    .align_y(Alignment::Center),
                )
                .height(Length::Fixed(38.0))
                .padding([0, 14])
                .on_press(Message::ImportUnlockTabbyVault)
                .style(move |_, status| button::Style {
                    background: Some(Background::Color(
                        if matches!(status, button::Status::Hovered) {
                            palette.primary_btn_hover
                        } else {
                            palette.primary_blue
                        },
                    )),
                    border: Border {
                        radius: 8.0.into(),
                        ..Border::default()
                    },
                    ..button::Style::default()
                });

                let mut vault_col = Column::new()
                    .spacing(8)
                    .push(
                        row![
                            icons::icon(icons::LOCK, 15.0, amber),
                            text("Encrypted Tabby Vault Detected")
                                .size(13.0)
                                .font(FONT_SEMIBOLD)
                                .color(amber),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                    .push(
                        text("Enter your Tabby Master Passphrase to decrypt and extract saved passwords:")
                            .size(12.0)
                            .color(palette.fg_muted),
                    )
                    .push(
                        row![
                            container(modern_input(
                                "Master Passphrase",
                                &modal.vault_passphrase,
                                palette,
                                true,
                                Message::ImportVaultPassphraseChanged,
                            ))
                            .width(Length::Fill),
                            unlock_btn,
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    );
                if let Some(verr) = &modal.vault_error {
                    vault_col = vault_col.push(text(verr).size(12.0).color(palette.danger));
                }
                col = col.push(
                    container(vault_col)
                        .padding([12, 14])
                        .width(Length::Fill)
                        .style(move |_| container::Style {
                            background: Some(Background::Color(Color::from_rgba(
                                0.96, 0.62, 0.04, 0.08,
                            ))),
                            border: Border {
                                width: 1.0,
                                color: Color::from_rgba(0.96, 0.62, 0.04, 0.35),
                                radius: 10.0.into(),
                            },
                            ..container::Style::default()
                        }),
                );
            }
            if let Some(err) = &modal.error {
                col = col.push(
                    container(text(err).size(12.5).color(palette.danger))
                        .padding([8, 12])
                        .width(Length::Fill)
                        .style(move |_| container::Style {
                            background: Some(Background::Color(palette.danger_bg)),
                            border: Border {
                                width: 1.0,
                                color: palette.danger,
                                radius: 8.0.into(),
                            },
                            ..container::Style::default()
                        }),
                );
            }
            body = col.into();

            let continue_btn = button(
                container(
                    text("Continue")
                        .size(13.0)
                        .font(FONT_SEMIBOLD)
                        .color(Color::WHITE),
                )
                .height(Length::Fill)
                .align_y(Alignment::Center),
            )
            .height(Length::Fixed(34.0))
            .padding([0, 18])
            .on_press(Message::ImportParseFilePreview)
            .style(move |_, status| button::Style {
                background: Some(Background::Color(
                    if matches!(status, button::Status::Hovered) {
                        palette.primary_btn_hover
                    } else {
                        palette.primary_blue
                    },
                )),
                border: Border {
                    radius: 7.0.into(),
                    ..Border::default()
                },
                ..button::Style::default()
            });

            actions = row![
                ghost_btn(None, "Back", palette, Message::ImportBackStep),
                continue_btn,
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .into();
        }
        ImportStep::Preview => {
            let q = modal.filter.trim().to_ascii_lowercase();
            let matching_hosts: Vec<_> = modal
                .preview_hosts
                .iter()
                .filter(|h| {
                    q.is_empty()
                        || h.label.to_ascii_lowercase().contains(&q)
                        || h.address.to_ascii_lowercase().contains(&q)
                        || h.username
                            .as_deref()
                            .is_some_and(|u| u.to_ascii_lowercase().contains(&q))
                })
                .collect();
            let matching_keys: Vec<_> = modal
                .preview_keys
                .iter()
                .filter(|k| {
                    q.is_empty()
                        || k.label.to_ascii_lowercase().contains(&q)
                        || k.key_type.to_ascii_lowercase().contains(&q)
                })
                .collect();

            let selected_hosts = modal.preview_hosts.iter().filter(|h| h.selected).count();
            let selected_keys = modal.preview_keys.iter().filter(|k| k.selected).count();
            let selected_total = selected_hosts + selected_keys;
            let all_hosts_selected =
                !matching_hosts.is_empty() && matching_hosts.iter().all(|h| h.selected);
            let all_keys_selected =
                !matching_keys.is_empty() && matching_keys.iter().all(|k| k.selected);

            let filter_bar = modern_input(
                "Filter preview hosts & keys…",
                &modal.filter,
                palette,
                false,
                Message::ImportFilterChanged,
            );

            let select_all_btn = ghost_btn(
                Some(icons::CHECK),
                if all_hosts_selected && (matching_keys.is_empty() || all_keys_selected) {
                    "Deselect all"
                } else {
                    "Select all"
                },
                palette,
                Message::ImportSelectAllPreview(!all_hosts_selected),
            );

            let any_visible = !matching_hosts.is_empty() || !matching_keys.is_empty();
            let mut scroll_col = Column::new().spacing(12).width(Length::Fill);

            if !matching_hosts.is_empty() {
                let hosts_hdr = row![
                    button(
                        row![
                            icons::icon(
                                if modal.hosts_expanded {
                                    icons::CHEVRON_UP
                                } else {
                                    icons::CHEVRON_DOWN
                                },
                                14.0,
                                palette.fg_muted,
                            ),
                            icons::icon(icons::SERVER, 15.0, palette.accent),
                            text(format!(
                                "Hosts ({selected_hosts}/{})",
                                modal.preview_hosts.len()
                            ))
                            .size(12.5)
                            .font(FONT_SEMIBOLD)
                            .color(palette.fg),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                    .padding([3, 6])
                    .on_press(Message::ImportToggleHostsSection)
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
                    space::horizontal(),
                    ghost_btn(
                        None,
                        if all_hosts_selected {
                            "Deselect"
                        } else {
                            "Select all"
                        },
                        palette,
                        Message::ImportSelectAllPreview(!all_hosts_selected),
                    ),
                ]
                .align_y(Alignment::Center);

                scroll_col = scroll_col.push(hosts_hdr);

                if modal.hosts_expanded {
                    let mut list_col = Column::new().spacing(6).width(Length::Fill);
                    for item in matching_hosts {
                        let checked = item.selected;
                        let circle = container(if checked {
                            Element::from(icons::icon(icons::CHECK, 12.0, Color::WHITE))
                        } else {
                            Element::from(space::horizontal())
                        })
                        .width(Length::Fixed(20.0))
                        .height(Length::Fixed(20.0))
                        .center_x(20.0)
                        .center_y(20.0)
                        .style(move |_| container::Style {
                            background: Some(Background::Color(if checked {
                                palette.primary_blue
                            } else {
                                Color::TRANSPARENT
                            })),
                            border: Border {
                                width: 1.5,
                                color: if checked {
                                    palette.primary_blue
                                } else {
                                    palette.fg_muted
                                },
                                radius: 10.0.into(),
                            },
                            ..container::Style::default()
                        });

                        let badge = os_badge::view_os_badge(
                            item.os_hint.as_deref(),
                            &item.label,
                            &item.address,
                            &item.tags,
                            palette,
                            (36.0, 18.0, 8.0),
                        );
                        let sub = match &item.username {
                            Some(u) => format!("{u}@{}:{}", item.address, item.port),
                            None => format!("{}:{}", item.address, item.port),
                        };

                        let mut sub_row = Row::new()
                            .spacing(8)
                            .align_y(Alignment::Center)
                            .push(text(sub).size(12.0).color(palette.fg_muted));
                        if item.has_password {
                            let emerald = Color::from_rgb8(0x10, 0xb9, 0x81);
                            sub_row = sub_row.push(
                                container(
                                    row![
                                        icons::icon(icons::LOCK, 10.5, emerald),
                                        text("Password")
                                            .size(10.5)
                                            .font(FONT_SEMIBOLD)
                                            .color(emerald),
                                    ]
                                    .spacing(3)
                                    .align_y(Alignment::Center),
                                )
                                .padding([1, 6])
                                .style(move |_| container::Style {
                                    background: Some(Background::Color(Color::from_rgba(
                                        0.06, 0.72, 0.51, 0.12,
                                    ))),
                                    border: Border {
                                        radius: 4.0.into(),
                                        ..Border::default()
                                    },
                                    ..container::Style::default()
                                }),
                            );
                        }

                        let item_row = button(
                            container(
                                row![
                                    badge,
                                    column![
                                        text(&item.label)
                                            .size(13.5)
                                            .font(FONT_SEMIBOLD)
                                            .color(palette.fg),
                                        sub_row,
                                    ]
                                    .spacing(2)
                                    .width(Length::Fill),
                                    circle,
                                ]
                                .spacing(12)
                                .align_y(Alignment::Center),
                            )
                            .padding([10, 12])
                            .width(Length::Fill),
                        )
                        .width(Length::Fill)
                        .padding(0)
                        .on_press(Message::ImportTogglePreviewItem(item.id))
                        .style(move |_, status| button::Style {
                            background: Some(Background::Color(
                                if matches!(status, button::Status::Hovered) {
                                    palette.hover
                                } else {
                                    palette.bg_elev
                                },
                            )),
                            border: Border {
                                width: 1.0,
                                color: if checked {
                                    palette.accent
                                } else {
                                    palette.border
                                },
                                radius: 10.0.into(),
                            },
                            ..button::Style::default()
                        });
                        list_col = list_col.push(item_row);
                    }
                    scroll_col = scroll_col.push(list_col);
                }
            }

            if !matching_keys.is_empty() {
                let keys_hdr = row![
                    button(
                        row![
                            icons::icon(
                                if modal.keys_expanded {
                                    icons::CHEVRON_UP
                                } else {
                                    icons::CHEVRON_DOWN
                                },
                                14.0,
                                palette.fg_muted,
                            ),
                            icons::icon(icons::KEY, 15.0, palette.accent),
                            text(format!(
                                "Keys ({selected_keys}/{})",
                                modal.preview_keys.len()
                            ))
                            .size(12.5)
                            .font(FONT_SEMIBOLD)
                            .color(palette.fg),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                    .padding([3, 6])
                    .on_press(Message::ImportToggleKeysSection)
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
                    space::horizontal(),
                    ghost_btn(
                        None,
                        if all_keys_selected {
                            "Deselect"
                        } else {
                            "Select all"
                        },
                        palette,
                        Message::ImportSelectAllPreviewKeys(!all_keys_selected),
                    ),
                ]
                .align_y(Alignment::Center);

                scroll_col = scroll_col.push(keys_hdr);

                if modal.keys_expanded {
                    let mut key_col = Column::new().spacing(6).width(Length::Fill);
                    for k in matching_keys {
                        let checked = k.selected;
                        let circle = container(if checked {
                            Element::from(icons::icon(icons::CHECK, 12.0, Color::WHITE))
                        } else {
                            Element::from(space::horizontal())
                        })
                        .width(Length::Fixed(20.0))
                        .height(Length::Fixed(20.0))
                        .center_x(20.0)
                        .center_y(20.0)
                        .style(move |_| container::Style {
                            background: Some(Background::Color(if checked {
                                palette.primary_blue
                            } else {
                                Color::TRANSPARENT
                            })),
                            border: Border {
                                width: 1.5,
                                color: if checked {
                                    palette.primary_blue
                                } else {
                                    palette.fg_muted
                                },
                                radius: 10.0.into(),
                            },
                            ..container::Style::default()
                        });

                        let key_badge = container(icons::icon(icons::KEY, 16.0, Color::WHITE))
                            .width(Length::Fixed(36.0))
                            .height(Length::Fixed(36.0))
                            .center_x(36.0)
                            .center_y(36.0)
                            .style(move |_| container::Style {
                                background: Some(Background::Color(Color::from_rgb8(
                                    0x63, 0x66, 0xf1,
                                ))),
                                border: Border {
                                    radius: 9.0.into(),
                                    ..Border::default()
                                },
                                ..container::Style::default()
                            });

                        let k_row = button(
                            container(
                                row![
                                    key_badge,
                                    column![
                                        text(&k.label)
                                            .size(13.5)
                                            .font(FONT_SEMIBOLD)
                                            .color(palette.fg),
                                        text(&k.key_type).size(12.0).color(palette.fg_muted),
                                    ]
                                    .spacing(2)
                                    .width(Length::Fill),
                                    circle,
                                ]
                                .spacing(12)
                                .align_y(Alignment::Center),
                            )
                            .padding([10, 12])
                            .width(Length::Fill),
                        )
                        .width(Length::Fill)
                        .padding(0)
                        .on_press(Message::ImportTogglePreviewKey(k.id))
                        .style(move |_, status| button::Style {
                            background: Some(Background::Color(
                                if matches!(status, button::Status::Hovered) {
                                    palette.hover
                                } else {
                                    palette.bg_elev
                                },
                            )),
                            border: Border {
                                width: 1.0,
                                color: if checked {
                                    palette.accent
                                } else {
                                    palette.border
                                },
                                radius: 10.0.into(),
                            },
                            ..button::Style::default()
                        });
                        key_col = key_col.push(k_row);
                    }
                    scroll_col = scroll_col.push(key_col);
                }
            }

            if !any_visible {
                scroll_col = scroll_col.push(
                    text("No items found to import.")
                        .size(13.0)
                        .color(palette.fg_muted),
                );
            }

            body = column![
                row![filter_bar, select_all_btn]
                    .spacing(10)
                    .align_y(Alignment::Center),
                container(modern_scrollable(scroll_col, palette).width(Length::Fill))
                    .max_height(300.0)
                    .width(Length::Fill),
            ]
            .spacing(10)
            .into();

            let import_label = format!("Import ({selected_total})");
            let commit_btn = button(
                container(
                    text(import_label)
                        .size(13.0)
                        .font(FONT_SEMIBOLD)
                        .color(Color::WHITE),
                )
                .height(Length::Fill)
                .align_y(Alignment::Center),
            )
            .height(Length::Fixed(34.0))
            .padding([0, 18])
            .on_press(Message::ImportCommitSelected)
            .style(move |_, status| button::Style {
                background: Some(Background::Color(
                    if matches!(status, button::Status::Hovered) {
                        palette.primary_btn_hover
                    } else {
                        palette.primary_blue
                    },
                )),
                border: Border {
                    radius: 7.0.into(),
                    ..Border::default()
                },
                ..button::Style::default()
            });

            actions = row![
                ghost_btn(None, "Back", palette, Message::ImportBackStep),
                commit_btn,
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .into();
        }
    }

    dialog_shell(
        palette,
        "Import",
        670.0,
        body,
        actions,
        Message::CloseImportModal,
    )
}
