//! Keychain screen matching Lintas Terminal (`KeychainScreen.tsx`).

use gema_core::domain::{HostsViewPref, Identity, KeyType, SshKey};
use iced::widget::{button, column, container, mouse_area, row, space, stack, text, Column};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding};

use crate::icons;
use crate::state::{ContextMenuItem, DrawerState, GemaApp, KeyDraftMode, Message};
use crate::theme::Palette;
use crate::views::{
    clipped_col, dropdown_menu_card, ghost_btn, modern_input_resting, modern_scrollable,
    responsive_grid, screen_toolbar, section_heading, split_action_btn, toolbar_icon_btn,
    truncate_visual_width, FONT_SEMIBOLD, SIDEBAR_WIDTH,
};

pub fn key_type_label(t: KeyType) -> &'static str {
    match t {
        KeyType::Ed25519 => "Ed25519",
        KeyType::Rsa => "RSA 4096",
        KeyType::Ecdsa => "ECDSA P-256",
        KeyType::Ed25519Sk => "Ed25519-SK (FIDO2)",
        KeyType::EcdsaSk => "ECDSA-SK (FIDO2)",
    }
}

pub fn view_keychain_screen<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let q = app.search_query.trim().to_ascii_lowercase();
    let shown_keys: Vec<&SshKey> = app
        .keys
        .iter()
        .filter(|k| q.is_empty() || k.label.to_ascii_lowercase().contains(&q))
        .collect();
    let shown_identities: Vec<&Identity> = app
        .identities
        .iter()
        .filter(|i| {
            q.is_empty()
                || i.label.to_ascii_lowercase().contains(&q)
                || i.username.to_ascii_lowercase().contains(&q)
        })
        .collect();

    let is_creating_key = matches!(
        &app.drawer,
        Some(DrawerState::Key(d)) if d.editing_id.is_none()
    );
    let is_creating_identity = matches!(
        &app.drawer,
        Some(DrawerState::Identity(d)) if d.editing_id.is_none()
    );
    let editing_key_id = match &app.drawer {
        Some(DrawerState::Key(d)) => d.editing_id.as_deref(),
        _ => None,
    };
    let editing_identity_id = match &app.drawer {
        Some(DrawerState::Identity(d)) => d.editing_id.as_deref(),
        _ => None,
    };

    let split_btn = split_action_btn(
        "New key",
        app.keychain_new_menu_open,
        palette,
        Message::OpenNewKeyDrawer(KeyDraftMode::Import),
        Message::ToggleKeychainNewMenu,
    );
    let cert_btn = ghost_btn(
        Some(icons::FILE_BADGE),
        "Certificate",
        palette,
        Message::OpenNewCertificateDrawer,
    );
    let fido2_btn = ghost_btn(
        Some(icons::FIDO2),
        "FIDO2",
        palette,
        Message::OpenNewKeyDrawer(KeyDraftMode::Fido2),
    );

    let mut right_tools = iced::widget::Row::new()
        .spacing(8)
        .align_y(Alignment::Center);
    if app.keychain_search_open || !app.search_query.trim().is_empty() {
        right_tools = right_tools.push(
            container(modern_input_resting(
                "Filter keys or identities…",
                &app.search_query,
                palette,
                false,
                Message::SearchChanged,
            ))
            .width(Length::Fixed(220.0)),
        );
    }
    right_tools = right_tools.push(toolbar_icon_btn(
        icons::SEARCH,
        app.keychain_search_open || !app.search_query.trim().is_empty(),
        palette,
        Message::ToggleKeychainSearch,
    ));
    let view_icon = match app.settings.hosts_view {
        HostsViewPref::Grid => icons::GRID,
        HostsViewPref::List => icons::LIST,
    };
    right_tools = right_tools.push(toolbar_icon_btn(
        view_icon,
        false,
        palette,
        Message::ToggleHostsView,
    ));

    let toolbar = screen_toolbar(
        palette,
        row![
            row![split_btn, cert_btn, fido2_btn]
                .spacing(8)
                .align_y(Alignment::Center),
            space::horizontal(),
            right_tools,
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    );

    let is_list = app.settings.hosts_view == HostsViewPref::List;
    let avail_w = (app.window_width - SIDEBAR_WIDTH - 42.0).max(260.0);

    let mut content = Column::new().spacing(12).width(Length::Fill);

    // Keys section
    content = content.push(section_heading(palette, "Keys"));
    if shown_keys.is_empty() {
        content = content.push(
            text(if q.is_empty() {
                "No keys yet. Add one with + New key above."
            } else {
                "No keys match this filter."
            })
            .size(13.0)
            .color(palette.fg_muted),
        );
    } else {
        let cards: Vec<Element<'a, Message>> = shown_keys
            .iter()
            .map(|k| view_key_card(k, editing_key_id == Some(k.id.as_str()), is_list, palette))
            .collect();
        if is_list {
            let mut list_col = Column::new().spacing(8).width(Length::Fill);
            for card in cards {
                list_col = list_col.push(card);
            }
            content = content.push(list_col);
        } else {
            content = content.push(responsive_grid(avail_w, 230.0, 12.0, cards));
        }
    }

    // Identities section
    content = content.push(
        container(section_heading(palette, "Identities")).padding(Padding {
            top: 10.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        }),
    );
    if shown_identities.is_empty() {
        content = content.push(
            text(if q.is_empty() {
                "No identities yet. Click + New key -> New Identity."
            } else {
                "No identities match this filter."
            })
            .size(13.0)
            .color(palette.fg_muted),
        );
    } else {
        let cards: Vec<Element<'a, Message>> = shown_identities
            .iter()
            .map(|i| {
                view_identity_card(
                    i,
                    editing_identity_id == Some(i.id.as_str()),
                    is_list,
                    palette,
                )
            })
            .collect();
        if is_list {
            let mut list_col = Column::new().spacing(8).width(Length::Fill);
            for card in cards {
                list_col = list_col.push(card);
            }
            content = content.push(list_col);
        } else {
            content = content.push(responsive_grid(avail_w, 230.0, 12.0, cards));
        }
    }

    let mut base = column![
        toolbar,
        modern_scrollable(
            container(content).padding([16, 20]).width(Length::Fill),
            palette
        )
        .width(Length::Fill)
        .height(Length::Fill),
    ]
    .width(Length::Fill)
    .height(Length::Fill);

    let _ = (is_creating_key, is_creating_identity);

    if app.keychain_new_menu_open {
        let menu = dropdown_menu_card(
            188.0,
            palette,
            vec![
                (
                    Some(icons::KEY),
                    "Generate key",
                    false,
                    Message::OpenNewKeyDrawer(KeyDraftMode::Generate),
                ),
                (
                    Some(icons::ID_CARD),
                    "New Identity",
                    false,
                    Message::OpenNewIdentityDrawer,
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
        .on_press(Message::CloseKeychainNewMenu);

        let wrapped = stack![base, backdrop]
            .width(Length::Fill)
            .height(Length::Fill);
        return wrapped.into();
    }

    base = base.width(Length::Fill);
    base.into()
}

fn view_key_card<'a>(
    key: &'a SshKey,
    selected: bool,
    is_list: bool,
    palette: Palette,
) -> Element<'a, Message> {
    let is_sk = matches!(key.key_type, KeyType::Ed25519Sk | KeyType::EcdsaSk);
    let badge_icon = if is_sk { icons::FIDO2 } else { icons::KEY };
    let icon_badge = container(icons::icon(badge_icon, 18.0, Color::WHITE))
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

    let title_units = if is_list { 90 } else { 36 };
    let label_str = truncate_visual_width(&key.label, title_units);
    let sub_str = key_type_label(key.key_type);
    let height = if is_list { 50.0 } else { 62.0 };

    let card_btn = button(
        container(
            row![
                icon_badge,
                clipped_col(
                    column![
                        text(label_str)
                            .size(13.5)
                            .font(FONT_SEMIBOLD)
                            .color(palette.fg)
                            .width(Length::Fill)
                            .wrapping(text::Wrapping::None),
                        text(sub_str)
                            .size(12.0)
                            .color(palette.fg_muted)
                            .width(Length::Fill)
                            .wrapping(text::Wrapping::None),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                ),
                toolbar_icon_btn(
                    icons::COPY,
                    false,
                    palette,
                    Message::CopyPublicKey(key.id.clone()),
                ),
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
    .on_press(Message::OpenEditKeyDrawer(key.id.clone()))
    .style(move |_, status| {
        let hovered = matches!(status, button::Status::Hovered);
        button::Style {
            background: Some(Background::Color(if selected {
                palette.selected
            } else if hovered {
                palette.hover
            } else {
                palette.bg_elev
            })),
            border: Border {
                width: if selected { 1.5 } else { 1.0 },
                color: if selected {
                    palette.accent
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

    let menu_items = vec![
        ContextMenuItem {
            label: "Copy public key".to_string(),
            icon: Some(icons::COPY),
            danger: false,
            divider_before: false,
            action: Box::new(Message::CopyPublicKey(key.id.clone())),
        },
        ContextMenuItem {
            label: "Edit".to_string(),
            icon: Some(icons::PENCIL),
            danger: false,
            divider_before: false,
            action: Box::new(Message::OpenEditKeyDrawer(key.id.clone())),
        },
        ContextMenuItem {
            label: "Remove".to_string(),
            icon: Some(icons::TRASH),
            danger: true,
            divider_before: true,
            action: Box::new(Message::PromptRemoveKey(key.id.clone())),
        },
    ];

    mouse_area(card_btn)
        .on_right_press(Message::OpenContextMenu(menu_items))
        .into()
}

fn identity_subtitle(i: &Identity) -> String {
    if i.has_password && !i.username.is_empty() {
        format!("Auth password · {}", i.username)
    } else if i.has_password {
        "Auth password".to_string()
    } else if i.key_id.is_some() && !i.username.is_empty() {
        format!("Auth key · {}", i.username)
    } else if !i.username.is_empty() {
        i.username.clone()
    } else {
        "Auth password".to_string()
    }
}

fn view_identity_card<'a>(
    ident: &'a Identity,
    selected: bool,
    is_list: bool,
    palette: Palette,
) -> Element<'a, Message> {
    let icon_badge = container(icons::icon(icons::USER, 18.0, Color::WHITE))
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

    let title_units = if is_list { 90 } else { 36 };
    let sub_units = if is_list { 100 } else { 38 };
    let title_str = truncate_visual_width(&ident.label, title_units);
    let sub_str = truncate_visual_width(&identity_subtitle(ident), sub_units);
    let height = if is_list { 50.0 } else { 62.0 };

    let card_btn = button(
        container(
            row![
                icon_badge,
                clipped_col(
                    column![
                        text(title_str)
                            .size(13.5)
                            .font(FONT_SEMIBOLD)
                            .color(palette.fg)
                            .width(Length::Fill)
                            .wrapping(text::Wrapping::None),
                        text(sub_str)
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
    .on_press(Message::OpenEditIdentityDrawer(ident.id.clone()))
    .style(move |_, status| {
        let hovered = matches!(status, button::Status::Hovered);
        button::Style {
            background: Some(Background::Color(if selected {
                palette.selected
            } else if hovered {
                palette.hover
            } else {
                palette.bg_elev
            })),
            border: Border {
                width: if selected { 1.5 } else { 1.0 },
                color: if selected {
                    palette.accent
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

    let menu_items = vec![
        ContextMenuItem {
            label: "Edit".to_string(),
            icon: Some(icons::PENCIL),
            danger: false,
            divider_before: false,
            action: Box::new(Message::OpenEditIdentityDrawer(ident.id.clone())),
        },
        ContextMenuItem {
            label: "Remove".to_string(),
            icon: Some(icons::TRASH),
            danger: true,
            divider_before: true,
            action: Box::new(Message::PromptRemoveIdentity(ident.id.clone())),
        },
    ];

    mouse_area(card_btn)
        .on_right_press(Message::OpenContextMenu(menu_items))
        .into()
}
