//! Remote Desktop section: saved VNC and RDP connections, separate from Hosts.

use std::fmt;

use gema_core::domain::{HostsViewPref, RemoteDesktop, RemoteProtocol};
use iced::widget::{button, column, container, mouse_area, row, space, text, Column};
use iced::{mouse, Alignment, Background, Border, Color, Element, Font, Length};

use super::drawers::{card_title, error_banner};
use crate::icons;
use crate::state::{ContextMenuItem, GemaApp, Message, RemoteDesktopDraft, RemoteDraftChange};
use crate::theme::Palette;
use crate::views::{
    clipped_col, drawer_shell_ex, field_card_style, ghost_btn, modern_checkbox, modern_dropdown,
    modern_field, modern_scrollable, password_field_with_toggle, pill_btn, primary_action_btn,
    responsive_grid, screen_toolbar, search_input_box, section_heading, toggle_row,
    toolbar_icon_btn, truncate_visual_width, DRAWER_WIDTH, FONT_BOLD, FONT_SEMIBOLD, SIDEBAR_WIDTH,
};

pub fn view_remote_desktop_screen<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let desktops = app.visible_remote_desktops();
    let is_list = app.settings.hosts_view == HostsViewPref::List;
    let avail_w = (app.window_width - SIDEBAR_WIDTH - 48.0).max(260.0);
    let view_icon = if is_list { icons::LIST } else { icons::GRID };

    let toolbar = screen_toolbar(
        palette,
        row![
            ghost_btn(
                Some(icons::PLUS),
                "New remote desktop",
                palette,
                Message::OpenNewRemoteDesktopDrawer,
            ),
            space::horizontal(),
            search_input_box(
                "Search",
                &app.remote_search,
                160.0,
                palette,
                Message::RemoteDesktopSearchChanged,
            ),
            toolbar_icon_btn(view_icon, false, palette, Message::ToggleHostsView),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    );

    let mut content = Column::new()
        .spacing(12)
        .width(Length::Fill)
        .push(section_heading(palette, "Remote Desktop"));

    if desktops.is_empty() {
        content = content.push(
            text(if app.remote_search.trim().is_empty() {
                "No remote desktops yet. Add a VNC or Windows Remote Desktop (RDP) connection above."
            } else {
                "No remote desktops match this search."
            })
            .size(13.0)
            .color(palette.fg_muted),
        );
    } else {
        let cards: Vec<Element<'a, Message>> = desktops
            .into_iter()
            .map(|d| view_remote_card(app, d, is_list, palette))
            .collect();
        content = content.push(if is_list {
            Column::with_children(cards)
                .spacing(8)
                .width(Length::Fill)
                .into()
        } else {
            responsive_grid(avail_w, 360.0, 12.0, cards)
        });
    }

    column![
        toolbar,
        modern_scrollable(
            container(content).padding([16, 24]).width(Length::Fill),
            palette
        )
        .width(Length::Fill)
        .height(Length::Fill),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// Second line of a card: where it connects and through what.
fn connection_summary(app: &GemaApp, desktop: &RemoteDesktop) -> String {
    let mut out = String::new();
    if let Some(user) = desktop.username.as_deref() {
        out.push_str(user);
        out.push('@');
    }
    out.push_str(&format!("{}:{}", desktop.address, desktop.effective_port()));
    if let Some(via) = desktop.via_host_id.as_deref() {
        match app.hosts.iter().find(|h| h.id == via) {
            Some(host) => out.push_str(&format!(" · via {}", host.label)),
            None => out.push_str(" · SSH host missing"),
        }
    }
    out
}

fn view_remote_card<'a>(
    app: &'a GemaApp,
    desktop: &'a RemoteDesktop,
    is_list: bool,
    palette: Palette,
) -> Element<'a, Message> {
    let badge = container(
        text(desktop.protocol.label())
            .size(11.5)
            .font(FONT_BOLD)
            .color(Color::WHITE),
    )
    .width(Length::Fixed(38.0))
    .height(Length::Fixed(38.0))
    .center_x(38.0)
    .center_y(38.0)
    .style(move |_| container::Style {
        background: Some(Background::Color(match desktop.protocol {
            RemoteProtocol::Vnc => palette.badge_navy,
            RemoteProtocol::Rdp => palette.primary_btn,
        })),
        border: Border {
            radius: 9.0.into(),
            ..Border::default()
        },
        ..container::Style::default()
    });

    let menu_item = |label: &str, icon, danger, action| ContextMenuItem {
        label: label.to_string(),
        icon: Some(icon),
        danger,
        divider_before: danger,
        action: Box::new(action),
    };
    let id = || desktop.id.clone();
    let menu_items = vec![
        menu_item(
            "Connect",
            icons::PLAY,
            false,
            Message::OpenRemoteDesktop(id()),
        ),
        menu_item(
            "Edit",
            icons::PENCIL,
            false,
            Message::OpenEditRemoteDesktopDrawer(id()),
        ),
        menu_item(
            "Duplicate",
            icons::COPY,
            false,
            Message::DuplicateRemoteDesktop(id()),
        ),
        menu_item(
            "Remove",
            icons::TRASH,
            true,
            Message::PromptRemoveRemoteDesktop(id()),
        ),
    ];

    let connect_btn = button(
        container(
            text("Connect")
                .size(12.0)
                .font(FONT_SEMIBOLD)
                .color(palette.fg),
        )
        .height(Length::Fill)
        .align_y(Alignment::Center),
    )
    .height(Length::Fixed(28.0))
    .padding([0, 10])
    .on_press(Message::OpenRemoteDesktop(id()))
    .style(move |_, s| button::Style {
        background: Some(Background::Color(if matches!(s, button::Status::Hovered) {
            palette.hover
        } else {
            palette.bg_input
        })),
        border: Border {
            width: 1.0,
            color: palette.border,
            radius: 6.0.into(),
        },
        ..button::Style::default()
    });

    let (height, label_units, sub_units) = if is_list {
        (52.0, 90, 120)
    } else {
        (66.0, 34, 38)
    };
    let card = container(
        row![
            badge,
            clipped_col(
                column![
                    text(truncate_visual_width(&desktop.label, label_units))
                        .size(13.5)
                        .font(FONT_SEMIBOLD)
                        .color(palette.fg)
                        .width(Length::Fill)
                        .wrapping(text::Wrapping::None),
                    text(truncate_visual_width(
                        &connection_summary(app, desktop),
                        sub_units
                    ))
                    .size(11.5)
                    .font(Font::MONOSPACE)
                    .color(palette.fg_muted)
                    .width(Length::Fill)
                    .wrapping(text::Wrapping::None),
                ]
                .spacing(2)
                .width(Length::Fill),
            ),
            row![
                connect_btn,
                toolbar_icon_btn(
                    icons::MORE_VERTICAL,
                    false,
                    palette,
                    Message::OpenContextMenu(menu_items.clone()),
                ),
            ]
            .spacing(4)
            .align_y(Alignment::Center),
        ]
        .spacing(12)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fixed(height))
    .padding([0, 12])
    .align_y(Alignment::Center)
    .clip(true)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_elev)),
        border: Border {
            width: 1.0,
            color: palette.border,
            radius: 10.0.into(),
        },
        shadow: palette.shadow_card(),
        ..container::Style::default()
    });

    mouse_area(card)
        .on_double_click(Message::OpenRemoteDesktop(id()))
        .on_right_press(Message::OpenContextMenu(menu_items))
        .interaction(mouse::Interaction::Pointer)
        .into()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ViaOption {
    id: Option<String>,
    label: String,
}

impl fmt::Display for ViaOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label)
    }
}

/// SSH hosts offered for tunnelling, plus the current choice even when it lives
/// in another vault or was deleted, so it is never dropped silently.
fn via_options(app: &GemaApp, current: Option<&str>) -> (Vec<ViaOption>, Option<ViaOption>) {
    let mut options = vec![ViaOption {
        id: None,
        label: "Connect directly".to_string(),
    }];
    options.extend(
        app.hosts
            .iter()
            .filter(|h| h.vault_id == app.active_vault_id || current == Some(h.id.as_str()))
            .map(|h| ViaOption {
                id: Some(h.id.clone()),
                label: h.label.clone(),
            }),
    );
    if current.is_some() && !options.iter().any(|o| o.id.as_deref() == current) {
        options.push(ViaOption {
            id: current.map(str::to_owned),
            label: "Missing SSH host (choose another)".to_string(),
        });
    }
    let selected = options.iter().find(|o| o.id.as_deref() == current).cloned();
    (options, selected)
}

pub fn view_remote_desktop_drawer<'a>(
    app: &'a GemaApp,
    palette: Palette,
    draft: &'a RemoteDesktopDraft,
) -> Element<'a, Message> {
    let edit = Message::RemoteDraft;
    let is_rdp = draft.protocol == RemoteProtocol::Rdp;
    let tunnelled = draft.via_host_id.is_some();

    let protocol_pill = |protocol: RemoteProtocol, label: &'static str| {
        let active = draft.protocol == protocol;
        pill_btn(
            None,
            label,
            if active {
                palette.primary_btn
            } else {
                palette.bg_input
            },
            if active {
                palette.primary_btn_hover
            } else {
                palette.hover
            },
            if active { Color::WHITE } else { palette.fg },
            palette.border,
            edit(RemoteDraftChange::Protocol(protocol)),
        )
    };
    let card = |content: Column<'a, Message>| {
        container(content.spacing(12))
            .padding([14, 16])
            .width(Length::Fill)
            .style(field_card_style(palette))
    };

    let connection = column![
        card_title("Connection", palette),
        row![
            protocol_pill(RemoteProtocol::Vnc, "VNC"),
            protocol_pill(RemoteProtocol::Rdp, "Windows (RDP)"),
        ]
        .spacing(8),
        modern_field(
            "Label",
            false,
            "Office desktop",
            &draft.label,
            palette,
            false,
            move |v| edit(RemoteDraftChange::Label(v)),
        ),
        row![
            container(modern_field(
                "Address",
                !tunnelled,
                if tunnelled {
                    "127.0.0.1"
                } else {
                    "192.168.1.20"
                },
                &draft.address,
                palette,
                false,
                move |v| edit(RemoteDraftChange::Address(v)),
            ))
            .width(Length::FillPortion(2)),
            container(modern_field(
                "Port",
                false,
                if is_rdp { "3389" } else { "5900" },
                &draft.port,
                palette,
                false,
                move |v| edit(RemoteDraftChange::Port(v)),
            ))
            .width(Length::FillPortion(1)),
        ]
        .spacing(10),
    ];

    let mut login = column![card_title("Login", palette)];
    if is_rdp {
        login = login
            .push(modern_field(
                "Username",
                true,
                "Administrator",
                &draft.username,
                palette,
                false,
                move |v| edit(RemoteDraftChange::Username(v)),
            ))
            .push(modern_field(
                "Domain",
                false,
                "Optional",
                &draft.domain,
                palette,
                false,
                move |v| edit(RemoteDraftChange::Domain(v)),
            ));
    }
    login = login.push(password_field_with_toggle(
        if is_rdp { "Password" } else { "VNC password" },
        if draft.has_existing_password && !draft.clear_password {
            "Stored in keychain"
        } else {
            "Asked when connecting if empty"
        },
        &draft.password,
        draft.show_password,
        palette,
        move |v| edit(RemoteDraftChange::Password(v)),
        edit(RemoteDraftChange::ToggleShowPassword),
    ));
    if draft.has_existing_password {
        login = login.push(modern_checkbox(
            draft.clear_password,
            "Remove saved password",
            palette,
            move |v| edit(RemoteDraftChange::ClearPassword(v)),
        ));
    }
    if is_rdp {
        login = login.push(toggle_row(
            palette,
            "Network Level Authentication",
            Some("Recommended. Turn off only for servers that do not support it."),
            draft.nla,
            move |v| edit(RemoteDraftChange::Nla(v)),
        ));
    }

    let (via_opts, via_selected) = via_options(app, draft.via_host_id.as_deref());
    let hint = match (tunnelled, draft.protocol) {
        (true, _) => "Encrypted by SSH. The address is where the desktop listens as seen from that SSH host; leave it empty if it runs on the same machine.",
        (false, RemoteProtocol::Vnc) => "VNC is not encrypted. Connect directly only on a trusted network; otherwise pick an SSH host.",
        (false, RemoteProtocol::Rdp) => "Encrypted with TLS. The server certificate is checked on every connection.",
    };
    let network = column![
        card_title("Network", palette),
        modern_dropdown(
            "Connect through SSH host",
            via_opts,
            via_selected,
            palette,
            move |opt| edit(RemoteDraftChange::ViaHost(opt.id)),
        ),
        text(hint).size(12.0).color(palette.fg_muted),
    ];

    let mut body = Column::new()
        .spacing(12)
        .padding([12, 16])
        .push(card(connection))
        .push(card(login))
        .push(card(network));
    if let Some(err) = error_banner(draft.error.as_deref(), palette) {
        body = body.push(err);
    }

    let header_actions = draft.editing_id.as_ref().map(|id| {
        toolbar_icon_btn(
            icons::MORE_HORIZONTAL,
            false,
            palette,
            Message::OpenContextMenu(vec![
                ContextMenuItem {
                    label: "Duplicate".to_string(),
                    icon: Some(icons::COPY),
                    danger: false,
                    divider_before: false,
                    action: Box::new(Message::DuplicateRemoteDesktop(id.clone())),
                },
                ContextMenuItem {
                    label: "Remove".to_string(),
                    icon: Some(icons::TRASH),
                    danger: true,
                    divider_before: true,
                    action: Box::new(Message::PromptRemoveRemoteDesktop(id.clone())),
                },
            ]),
        )
    });
    let footer = row![
        ghost_btn(None, "Save", palette, Message::SaveRemoteDesktopDraft),
        primary_action_btn(
            "Save and connect",
            palette,
            Message::SaveAndConnectRemoteDesktopDraft,
        ),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    drawer_shell_ex(
        if draft.editing_id.is_some() {
            "Edit remote desktop"
        } else {
            "New remote desktop"
        },
        None,
        header_actions,
        DRAWER_WIDTH,
        palette,
        body.into(),
        footer.into(),
    )
}
