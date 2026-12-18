//! Port Forwarding screen matching Lintas Terminal (`PortForwardingScreen.tsx`).

use gema_core::domain::{HostsViewPref, PortForward, PortForwardType};
use iced::widget::{button, column, container, mouse_area, row, space, stack, text, Column, Row};
use iced::{Alignment, Background, Border, Color, Element, Font, Length, Padding};

use crate::icons;
use crate::state::{ContextMenuItem, GemaApp, Message, PfSortPref};
use crate::theme::Palette;
use crate::views::{
    clipped_col, dropdown_menu_card, modern_scrollable, responsive_grid, screen_toolbar,
    search_input_box, section_heading, split_action_btn, toolbar_icon_btn, truncate_visual_width,
    FONT_BOLD, FONT_SEMIBOLD, SIDEBAR_WIDTH,
};

pub fn view_port_forwarding_screen<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let forwards = app.visible_port_forwards();
    let is_list = app.settings.hosts_view == HostsViewPref::List;
    let avail_w = (app.window_width - SIDEBAR_WIDTH - 48.0).max(260.0);

    let split_btn = split_action_btn(
        "New forwarding",
        app.pf_new_menu_open,
        palette,
        Message::OpenNewPortForwardDrawer(None),
        Message::TogglePfNewMenu,
    );
    let view_icon = match app.settings.hosts_view {
        HostsViewPref::Grid => icons::GRID,
        HostsViewPref::List => icons::LIST,
    };

    let toolbar = screen_toolbar(
        palette,
        row![
            split_btn,
            space::horizontal(),
            search_input_box(
                "Search",
                &app.pf_search,
                160.0,
                palette,
                Message::PortForwardSearchChanged,
            ),
            toolbar_icon_btn(view_icon, false, palette, Message::ToggleHostsView),
            toolbar_icon_btn(
                icons::CALENDAR,
                app.pf_sort_menu_open,
                palette,
                Message::TogglePfSortMenu,
            ),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    );

    let mut content = Column::new()
        .spacing(12)
        .width(Length::Fill)
        .push(section_heading(palette, "Port Forwarding"));

    if forwards.is_empty() {
        content = content.push(
            text(if app.pf_search.trim().is_empty() {
                "No port forwarding rules yet. Create a Local (-L), Remote (-R), or Dynamic (-D) tunnel above."
            } else {
                "No port forwarding rules match this filter."
            })
            .size(13.0)
            .color(palette.fg_muted),
        );
    } else {
        let cards: Vec<Element<'a, Message>> = forwards
            .iter()
            .map(|pf| view_pf_card(app, pf, is_list, palette))
            .collect();
        if is_list {
            let mut list_col = Column::new().spacing(8).width(Length::Fill);
            for c in cards {
                list_col = list_col.push(c);
            }
            content = content.push(list_col);
        } else {
            content = content.push(responsive_grid(avail_w, 360.0, 12.0, cards));
        }
    }

    let base = column![
        toolbar,
        modern_scrollable(
            container(content).padding([16, 24]).width(Length::Fill),
            palette
        )
        .width(Length::Fill)
        .height(Length::Fill),
    ]
    .width(Length::Fill)
    .height(Length::Fill);

    if app.pf_new_menu_open {
        let menu = dropdown_menu_card(
            188.0,
            palette,
            vec![
                (
                    None,
                    "Local (-L)",
                    false,
                    Message::OpenNewPortForwardDrawer(Some(PortForwardType::Local)),
                ),
                (
                    None,
                    "Remote (-R)",
                    false,
                    Message::OpenNewPortForwardDrawer(Some(PortForwardType::Remote)),
                ),
                (
                    None,
                    "Dynamic (-D)",
                    false,
                    Message::OpenNewPortForwardDrawer(Some(PortForwardType::Dynamic)),
                ),
            ],
        );
        let backdrop = mouse_area(
            container(container(menu).padding(Padding {
                top: 48.0,
                left: 14.0,
                right: 0.0,
                bottom: 0.0,
            }))
            .width(Length::Fill)
            .height(Length::Fill),
        )
        .on_press(Message::ClosePfMenus);
        return stack![base, backdrop]
            .width(Length::Fill)
            .height(Length::Fill)
            .into();
    }

    if app.pf_sort_menu_open {
        let menu = dropdown_menu_card(
            185.0,
            palette,
            vec![
                (
                    None,
                    PfSortPref::Az.as_str(),
                    app.pf_sort == PfSortPref::Az,
                    Message::SetPfSort(PfSortPref::Az),
                ),
                (
                    None,
                    PfSortPref::Za.as_str(),
                    app.pf_sort == PfSortPref::Za,
                    Message::SetPfSort(PfSortPref::Za),
                ),
                (
                    None,
                    PfSortPref::Newest.as_str(),
                    app.pf_sort == PfSortPref::Newest,
                    Message::SetPfSort(PfSortPref::Newest),
                ),
                (
                    None,
                    PfSortPref::Oldest.as_str(),
                    app.pf_sort == PfSortPref::Oldest,
                    Message::SetPfSort(PfSortPref::Oldest),
                ),
            ],
        );
        let backdrop = mouse_area(
            container(
                container(menu)
                    .width(Length::Fill)
                    .align_x(Alignment::End)
                    .padding(Padding {
                        top: 48.0,
                        right: 14.0,
                        left: 0.0,
                        bottom: 0.0,
                    }),
            )
            .width(Length::Fill)
            .height(Length::Fill),
        )
        .on_press(Message::ClosePfMenus);
        return stack![base, backdrop]
            .width(Length::Fill)
            .height(Length::Fill)
            .into();
    }

    base.into()
}

fn view_pf_card<'a>(
    app: &'a GemaApp,
    pf: &'a PortForward,
    is_list: bool,
    palette: Palette,
) -> Element<'a, Message> {
    let is_active = app.is_port_forward_active(&pf.id);
    let pending = app.port_forward_pending.contains(&pf.id);

    let type_letter = match pf.forward_type {
        PortForwardType::Local => "L",
        PortForwardType::Remote => "R",
        PortForwardType::Dynamic => "D",
    };

    let host_label = app
        .hosts
        .iter()
        .find(|h| h.id == pf.host_id)
        .map(|h| h.label.as_str())
        .unwrap_or("Unknown host");

    let mapping = match pf.forward_type {
        PortForwardType::Dynamic => {
            format!(
                "SOCKS5 · {}:{} · {}",
                pf.bind_address, pf.bind_port, host_label
            )
        }
        PortForwardType::Local | PortForwardType::Remote => {
            let target_h = pf.target_host.as_deref().unwrap_or("127.0.0.1");
            let target_p = pf.target_port.unwrap_or(pf.bind_port);
            format!(
                "{}:{} -> {}:{} · {}",
                pf.bind_address, pf.bind_port, target_h, target_p, host_label
            )
        }
    };

    let badge_bg = if is_active {
        palette.ok
    } else {
        palette.badge_navy
    };
    let badge = container(
        text(type_letter)
            .size(18.0)
            .font(FONT_BOLD)
            .color(Color::WHITE),
    )
    .width(Length::Fixed(38.0))
    .height(Length::Fixed(38.0))
    .center_x(38.0)
    .center_y(38.0)
    .style(move |_| container::Style {
        background: Some(Background::Color(badge_bg)),
        border: Border {
            radius: 9.0.into(),
            ..Border::default()
        },
        ..container::Style::default()
    });

    let toggle_label = if pending {
        "…"
    } else if is_active {
        "Stop"
    } else {
        "Start"
    };
    let toggle_bg = if is_active {
        Color::from_rgba(0.13, 0.77, 0.37, 0.14)
    } else {
        palette.bg_input
    };
    let toggle_fg = if is_active { palette.ok } else { palette.fg };
    let toggle_btn = button(
        container(
            text(toggle_label)
                .size(12.0)
                .font(FONT_SEMIBOLD)
                .color(toggle_fg),
        )
        .height(Length::Fill)
        .align_y(Alignment::Center),
    )
    .height(Length::Fixed(28.0))
    .padding([0, 10])
    .on_press_maybe((!pending).then(|| Message::TogglePortForward(pf.id.clone())))
    .style(move |_, s| button::Style {
        background: Some(Background::Color(
            if matches!(s, button::Status::Hovered) && !is_active {
                palette.hover
            } else {
                toggle_bg
            },
        )),
        border: Border {
            width: 1.0,
            color: if is_active {
                palette.ok
            } else {
                palette.border
            },
            radius: 6.0.into(),
        },
        ..button::Style::default()
    });

    let local_browser_url = (pf.forward_type == PortForwardType::Local).then(|| {
        let host = match pf.bind_address.trim() {
            "" | "0.0.0.0" | "::" => "127.0.0.1",
            other => other,
        };
        format!("http://{host}:{}", pf.bind_port)
    });

    let mut menu_items = vec![
        ContextMenuItem {
            label: if is_active {
                "Stop tunnel".to_string()
            } else {
                "Start tunnel".to_string()
            },
            icon: Some(icons::PLAY),
            danger: false,
            divider_before: false,
            action: Box::new(Message::TogglePortForward(pf.id.clone())),
        },
        ContextMenuItem {
            label: "Edit".to_string(),
            icon: Some(icons::PENCIL),
            danger: false,
            divider_before: false,
            action: Box::new(Message::OpenEditPortForwardDrawer(pf.id.clone())),
        },
        ContextMenuItem {
            label: "Duplicate".to_string(),
            icon: Some(icons::COPY),
            danger: false,
            divider_before: false,
            action: Box::new(Message::DuplicatePortForward(pf.id.clone())),
        },
        ContextMenuItem {
            label: "Remove".to_string(),
            icon: Some(icons::TRASH),
            danger: true,
            divider_before: true,
            action: Box::new(Message::PromptRemovePortForward(pf.id.clone())),
        },
    ];
    if let Some(url) = &local_browser_url {
        menu_items.insert(
            1,
            ContextMenuItem {
                label: "Open in Gema Browser".to_string(),
                icon: Some(icons::GLOBE),
                danger: false,
                divider_before: false,
                action: Box::new(Message::BrowserOpenUrl(url.clone())),
            },
        );
    }

    let open_browser_btn = (is_active)
        .then(|| local_browser_url.clone())
        .flatten()
        .map(|url| {
            button(
                container(
                    row![
                        icons::icon(icons::GLOBE, 12.0, palette.accent),
                        text("Open")
                            .size(11.5)
                            .font(FONT_SEMIBOLD)
                            .color(palette.accent),
                    ]
                    .spacing(4)
                    .align_y(Alignment::Center),
                )
                .height(Length::Fill)
                .align_y(Alignment::Center),
            )
            .height(Length::Fixed(28.0))
            .padding([0, 9])
            .on_press(Message::BrowserOpenUrl(url))
            .style(move |_, s| button::Style {
                background: Some(Background::Color(if matches!(s, button::Status::Hovered) {
                    Color::from_rgba(palette.accent.r, palette.accent.g, palette.accent.b, 0.20)
                } else {
                    Color::from_rgba(palette.accent.r, palette.accent.g, palette.accent.b, 0.10)
                })),
                border: Border {
                    width: 1.0,
                    color: palette.accent,
                    radius: 6.0.into(),
                },
                ..button::Style::default()
            })
        });

    let more_btn = toolbar_icon_btn(
        icons::MORE_VERTICAL,
        false,
        palette,
        Message::OpenContextMenu(menu_items.clone()),
    );

    let mut action_row = Row::new().spacing(4).align_y(Alignment::Center);
    if let Some(open_btn) = open_browser_btn {
        action_row = action_row.push(open_btn);
    }
    action_row = action_row.push(toggle_btn).push(more_btn);

    let height = if is_list { 52.0 } else { 66.0 };
    let label_units = if is_list { 90 } else { 42 };
    let map_units = if is_list { 120 } else { 46 };
    let card_btn = button(
        container(
            row![
                badge,
                clipped_col(
                    column![
                        text(truncate_visual_width(&pf.label, label_units))
                            .size(13.5)
                            .font(FONT_SEMIBOLD)
                            .color(palette.fg)
                            .width(Length::Fill)
                            .wrapping(text::Wrapping::None),
                        text(truncate_visual_width(&mapping, map_units))
                            .size(11.5)
                            .font(Font::MONOSPACE)
                            .color(palette.fg_muted)
                            .width(Length::Fill)
                            .wrapping(text::Wrapping::None),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                ),
                action_row,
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
    .on_press(Message::OpenEditPortForwardDrawer(pf.id.clone()))
    .style(move |_, s| {
        let hovered = matches!(s, button::Status::Hovered);
        button::Style {
            background: Some(Background::Color(if hovered {
                palette.hover
            } else {
                palette.bg_elev
            })),
            border: Border {
                width: 1.0,
                color: if is_active {
                    palette.ok
                } else if hovered {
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

    mouse_area(card_btn)
        .on_right_press(Message::OpenContextMenu(menu_items))
        .into()
}
