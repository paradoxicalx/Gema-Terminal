//! Right slide-in drawers: 1:1 Lintas layout, vault switcher header subtitle,
//! Title Case cards, multi-line monospace text editors, and 2-step Remove confirm.

use std::collections::HashSet;
use std::fmt;

use gema_core::domain::{BackspaceMode, KeyType, PortForwardType, ProxyType};
use gema_core::snippets::parse_snippet_variables;
use gema_protocols::{SerialDataBits, SerialFlowControl, SerialParity, SerialStopBits};
use iced::widget::{
    button, column, container, row, space, svg, text, text_editor, text_input, Column, Row,
};
use iced::{Alignment, Background, Border, Color, Element, Font, Length};

use crate::icons;
use crate::os_badge;
use crate::state::{
    BrowserProfileDraft, ContextMenuItem, GemaApp, GroupDraft, HostDraft, IdentityDraft, KeyDraft,
    KeyDraftMode, Message, PfWizardStep, PortForwardDraft, SerialDraft, SnippetDraft,
};
use crate::theme::Palette;
use crate::views::{
    drawer_shell_ex, field_card_style, h_divider, modern_checkbox, modern_dropdown, modern_field,
    modern_input_resting, modern_input_with_icon, password_field_with_toggle, pill_btn,
    primary_action_btn, primary_action_btn_opt, toggle_row, toolbar_icon_btn,
    view_theme_preview_card, view_vault_switcher_panel, DRAWER_WIDTH, FONT_BOLD, FONT_MEDIUM,
    FONT_SEMIBOLD, PF_DRAWER_WIDTH,
};

#[derive(Debug, Clone, PartialEq, Eq)]
struct SelectOption {
    id: Option<String>,
    label: String,
}

impl fmt::Display for SelectOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OsOption {
    hint: Option<&'static str>,
    label: &'static str,
}

impl fmt::Display for OsOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label)
    }
}

const OS_OPTIONS: [OsOption; 36] = [
    OsOption {
        hint: None,
        label: "Auto / Detect from host",
    },
    OsOption {
        hint: Some("ubuntu"),
        label: "Ubuntu",
    },
    OsOption {
        hint: Some("debian"),
        label: "Debian",
    },
    OsOption {
        hint: Some("mikrotik"),
        label: "MikroTik RouterOS",
    },
    OsOption {
        hint: Some("cisco"),
        label: "Cisco IOS",
    },
    OsOption {
        hint: Some("centos"),
        label: "CentOS",
    },
    OsOption {
        hint: Some("redhat"),
        label: "Red Hat (RHEL)",
    },
    OsOption {
        hint: Some("fedora"),
        label: "Fedora",
    },
    OsOption {
        hint: Some("rocky"),
        label: "Rocky Linux",
    },
    OsOption {
        hint: Some("alma"),
        label: "AlmaLinux",
    },
    OsOption {
        hint: Some("arch"),
        label: "Arch Linux",
    },
    OsOption {
        hint: Some("alpine"),
        label: "Alpine Linux",
    },
    OsOption {
        hint: Some("opensuse"),
        label: "openSUSE",
    },
    OsOption {
        hint: Some("freebsd"),
        label: "FreeBSD",
    },
    OsOption {
        hint: Some("openbsd"),
        label: "OpenBSD",
    },
    OsOption {
        hint: Some("netbsd"),
        label: "NetBSD",
    },
    OsOption {
        hint: Some("windows"),
        label: "Windows",
    },
    OsOption {
        hint: Some("macos"),
        label: "macOS",
    },
    OsOption {
        hint: Some("raspbian"),
        label: "Raspberry Pi",
    },
    OsOption {
        hint: Some("juniper"),
        label: "Juniper Junos",
    },
    OsOption {
        hint: Some("vyos"),
        label: "VyOS",
    },
    OsOption {
        hint: Some("openwrt"),
        label: "OpenWrt",
    },
    OsOption {
        hint: Some("fortinet"),
        label: "Fortinet FortiGate",
    },
    OsOption {
        hint: Some("pfsense"),
        label: "pfSense",
    },
    OsOption {
        hint: Some("opnsense"),
        label: "OPNsense",
    },
    OsOption {
        hint: Some("proxmox"),
        label: "Proxmox VE",
    },
    OsOption {
        hint: Some("truenas"),
        label: "TrueNAS",
    },
    OsOption {
        hint: Some("synology"),
        label: "Synology DSM",
    },
    OsOption {
        hint: Some("qnap"),
        label: "QNAP QTS",
    },
    OsOption {
        hint: Some("kali"),
        label: "Kali Linux",
    },
    OsOption {
        hint: Some("nixos"),
        label: "NixOS",
    },
    OsOption {
        hint: Some("oracle"),
        label: "Oracle Linux",
    },
    OsOption {
        hint: Some("amazon"),
        label: "Amazon Linux / AWS",
    },
    OsOption {
        hint: Some("linux"),
        label: "Linux",
    },
    OsOption {
        hint: Some("network"),
        label: "Network Device",
    },
    OsOption {
        hint: Some("embedded"),
        label: "Embedded / Dropbear",
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BackspaceOption {
    mode: BackspaceMode,
    label: &'static str,
}

impl fmt::Display for BackspaceOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label)
    }
}

const BACKSPACE_OPTIONS: [BackspaceOption; 3] = [
    BackspaceOption {
        mode: BackspaceMode::Default,
        label: "Default (DEL 0x7F)",
    },
    BackspaceOption {
        mode: BackspaceMode::Ascii127,
        label: "ASCII 127 (0x7F)",
    },
    BackspaceOption {
        mode: BackspaceMode::CtrlH,
        label: "Ctrl+H (0x08)",
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BaudOption {
    rate: &'static str,
}

impl fmt::Display for BaudOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} bps", self.rate)
    }
}

const SERIAL_BAUD_RATES: [&str; 11] = [
    "1200", "2400", "4800", "9600", "19200", "38400", "57600", "115200", "230400", "460800",
    "921600",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ProxyOption {
    kind: Option<ProxyType>,
    label: &'static str,
}

impl fmt::Display for ProxyOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label)
    }
}

const PROXY_OPTIONS: [ProxyOption; 3] = [
    ProxyOption {
        kind: None,
        label: "None (Direct Connection)",
    },
    ProxyOption {
        kind: Some(ProxyType::Http),
        label: "HTTP CONNECT",
    },
    ProxyOption {
        kind: Some(ProxyType::Socks5),
        label: "SOCKS5",
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct KeyTypeOption {
    kind: KeyType,
    label: &'static str,
}

impl fmt::Display for KeyTypeOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label)
    }
}

const KEY_TYPE_OPTIONS: [KeyTypeOption; 5] = [
    KeyTypeOption {
        kind: KeyType::Ed25519,
        label: "Ed25519 (Recommended)",
    },
    KeyTypeOption {
        kind: KeyType::Rsa,
        label: "RSA 4096",
    },
    KeyTypeOption {
        kind: KeyType::Ecdsa,
        label: "ECDSA P-256",
    },
    KeyTypeOption {
        kind: KeyType::Ed25519Sk,
        label: "FIDO2 Ed25519-SK",
    },
    KeyTypeOption {
        kind: KeyType::EcdsaSk,
        label: "FIDO2 ECDSA-SK",
    },
];

pub(super) fn card_title<'a>(label: &'a str, palette: Palette) -> Element<'a, Message> {
    text(label)
        .size(13.5)
        .font(FONT_BOLD)
        .color(palette.fg)
        .into()
}

fn editor_style(
    palette: Palette,
) -> impl Fn(&iced::Theme, text_editor::Status) -> text_editor::Style {
    move |_, status| {
        let (bg, border_color) = match status {
            text_editor::Status::Focused { .. } => {
                (palette.input_focus_bg, palette.input_border_focus)
            }
            text_editor::Status::Hovered => (palette.input_bg, palette.input_border_hover),
            _ => (palette.input_bg, palette.input_border),
        };
        text_editor::Style {
            background: Background::Color(bg),
            border: Border {
                color: border_color,
                width: 1.0,
                radius: 8.0.into(),
            },
            placeholder: palette.fg_muted,
            value: palette.fg,
            selection: palette.accent,
        }
    }
}

pub(super) fn error_banner<'a>(
    err: Option<&'a str>,
    palette: Palette,
) -> Option<Element<'a, Message>> {
    err.map(|msg| {
        container(text(msg).size(12.0).color(palette.danger))
            .padding([8, 12])
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.danger_bg)),
                border: Border {
                    color: palette.danger,
                    width: 1.0,
                    radius: 8.0.into(),
                },
                ..container::Style::default()
            })
            .into()
    })
}

pub fn view_host_drawer<'a>(
    app: &'a GemaApp,
    palette: Palette,
    draft: &'a HostDraft,
) -> Element<'a, Message> {
    let title = if draft.editing_id.is_some() {
        "Host Details"
    } else {
        "New host"
    };

    let tag_vec: Vec<String> = draft
        .tags
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    let live_badge = os_badge::view_os_badge(
        draft.os_hint.as_deref(),
        &draft.label,
        &draft.address,
        &tag_vec,
        palette,
        (38.0, 19.0, 9.0),
    );

    let address_card = container(
        row![
            live_badge,
            column![
                text("IP or Hostname")
                    .size(11.5)
                    .font(FONT_MEDIUM)
                    .color(palette.fg_muted),
                modern_input_resting(
                    "10.0.0.10 or prod.example.com",
                    &draft.address,
                    palette,
                    false,
                    Message::HostDraftAddress,
                ),
            ]
            .spacing(4)
            .width(Length::Fill),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
    )
    .padding([14, 16])
    .width(Length::Fill)
    .style(field_card_style(palette));

    let mut group_opts = vec![SelectOption {
        id: None,
        label: "No group".to_string(),
    }];
    let mut vault_groups: Vec<_> = app
        .groups
        .iter()
        .filter(|g| g.vault_id == app.active_vault_id)
        .map(|g| SelectOption {
            id: Some(g.id.clone()),
            label: app.group_path_label(&g.id),
        })
        .collect();
    vault_groups.sort_by(|a, b| {
        a.label
            .to_ascii_lowercase()
            .cmp(&b.label.to_ascii_lowercase())
    });
    group_opts.extend(vault_groups);
    let selected_group = group_opts
        .iter()
        .find(|o| o.id == draft.group_id)
        .cloned()
        .or_else(|| group_opts.first().cloned());

    let selected_os = OS_OPTIONS
        .iter()
        .find(|o| o.hint == draft.os_hint.as_deref())
        .copied()
        .or(Some(OS_OPTIONS[0]));

    let selected_bs = BACKSPACE_OPTIONS
        .iter()
        .find(|b| b.mode == draft.backspace)
        .copied()
        .or(Some(BACKSPACE_OPTIONS[0]));

    // Interactive Tags chip box matching Lintas `.host-tags-chip-box`
    let mut chip_row = Row::new().spacing(6).align_y(Alignment::Center);
    for t in &tag_vec {
        let rem_name = t.clone();
        let pill = container(
            row![
                text(t.clone())
                    .size(12.0)
                    .font(FONT_MEDIUM)
                    .color(palette.fg),
                button(icons::icon(icons::CLOSE, 11.0, palette.fg_muted))
                    .padding(0)
                    .on_press(Message::HostDraftRemoveTagChip(rem_name))
                    .style(move |_, _| button::Style {
                        background: None,
                        ..button::Style::default()
                    }),
            ]
            .spacing(5)
            .align_y(Alignment::Center),
        )
        .padding([4, 8])
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.selected)),
            border: Border {
                width: 1.0,
                color: palette.border,
                radius: 999.0.into(),
            },
            ..container::Style::default()
        });
        chip_row = chip_row.push(pill);
    }
    let tag_add_row = row![
        text_input("Add tag (Enter)…", &draft.tag_input)
            .on_input(Message::HostDraftTagInputChanged)
            .on_submit(Message::HostDraftAddTagChip)
            .size(13.0)
            .padding([6, 4])
            .width(Length::Fill)
            .style(move |_, _| text_input::Style {
                background: Background::Color(Color::TRANSPARENT),
                border: Border::default(),
                icon: palette.fg_muted,
                placeholder: palette.placeholder,
                value: palette.fg,
                selection: palette.selection_bg,
            }),
        button(
            text("+ Add")
                .size(11.5)
                .font(FONT_SEMIBOLD)
                .color(palette.accent),
        )
        .padding([4, 8])
        .on_press(Message::HostDraftAddTagChip)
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
    .spacing(6)
    .align_y(Alignment::Center);

    let mut tags_inner = Column::new().spacing(6);
    if !tag_vec.is_empty() {
        tags_inner = tags_inner.push(iced::widget::scrollable(chip_row).direction(
            iced::widget::scrollable::Direction::Horizontal(
                iced::widget::scrollable::Scrollbar::hidden(),
            ),
        ));
    }
    tags_inner = tags_inner.push(tag_add_row);
    let tags_box = column![
        text("Tags")
            .size(12.0)
            .font(FONT_MEDIUM)
            .color(palette.fg_muted),
        container(tags_inner)
            .padding([6, 10])
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.input_resting_bg)),
                border: Border {
                    width: 1.0,
                    color: palette.input_border,
                    radius: 8.0.into(),
                },
                ..container::Style::default()
            }),
    ]
    .spacing(5);

    let general_card = container(
        column![
            card_title("General", palette),
            modern_field(
                "Label",
                false,
                "Production Web",
                &draft.label,
                palette,
                false,
                Message::HostDraftLabel,
            ),
            modern_dropdown(
                "OS / Device",
                OS_OPTIONS.to_vec(),
                selected_os,
                palette,
                |opt| Message::HostDraftOsHint(opt.hint.map(str::to_string)),
            ),
            modern_dropdown("Parent Group", group_opts, selected_group, palette, |opt| {
                Message::HostDraftGroup(opt.id)
            }),
            tags_box,
            modern_dropdown(
                "Backspace",
                BACKSPACE_OPTIONS.to_vec(),
                selected_bs,
                palette,
                |opt| Message::HostDraftBackspace(opt.mode),
            ),
            toggle_row(
                palette,
                "Pin to Favorites",
                None,
                draft.favorite,
                Message::HostDraftFavorite,
            ),
        ]
        .spacing(12),
    )
    .padding([14, 16])
    .width(Length::Fill)
    .style(field_card_style(palette));

    let share_btn = button(
        container(
            row![
                icons::icon(icons::USERS, 16.0, palette.accent),
                text("Share this host")
                    .size(14.0)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fixed(48.0))
    .padding([0, 14])
    .on_press(Message::OpenTeamSyncSettings)
    .style(move |_, status| button::Style {
        background: Some(Background::Color(
            if matches!(status, button::Status::Hovered) {
                palette.hover
            } else {
                palette.drawer_card_bg
            },
        )),
        text_color: palette.fg,
        border: Border {
            width: 1.0,
            color: palette.drawer_card_border,
            radius: 12.0.into(),
        },
        shadow: palette.shadow_field_card(),
        ..button::Style::default()
    });

    let mut identity_opts = vec![SelectOption {
        id: None,
        label: "None".to_string(),
    }];
    for ident in &app.identities {
        identity_opts.push(SelectOption {
            id: Some(ident.id.clone()),
            label: format!("{} ({})", ident.label, ident.username),
        });
    }
    let selected_identity = identity_opts
        .iter()
        .find(|o| o.id == draft.identity_id)
        .cloned()
        .or_else(|| identity_opts.first().cloned());

    let mut key_opts = vec![SelectOption {
        id: None,
        label: "None".to_string(),
    }];
    for key in &app.keys {
        key_opts.push(SelectOption {
            id: Some(key.id.clone()),
            label: key.label.clone(),
        });
    }
    let selected_key = key_opts
        .iter()
        .find(|o| o.id == draft.key_id)
        .cloned()
        .or_else(|| key_opts.first().cloned());

    let mut jump_opts = vec![SelectOption {
        id: None,
        label: "None (Direct)".to_string(),
    }];
    for h in &app.hosts {
        if h.vault_id == app.active_vault_id && draft.editing_id.as_deref() != Some(h.id.as_str()) {
            jump_opts.push(SelectOption {
                id: Some(h.id.clone()),
                label: h.label.clone(),
            });
        }
    }
    let selected_jump = jump_opts
        .iter()
        .find(|o| o.id == draft.jump_host_id)
        .cloned()
        .or_else(|| jump_opts.first().cloned());

    let mut snippet_opts = vec![SelectOption {
        id: None,
        label: "None".to_string(),
    }];
    for s in &app.snippets {
        if s.vault_id == app.active_vault_id {
            snippet_opts.push(SelectOption {
                id: Some(s.id.clone()),
                label: s.label.clone(),
            });
        }
    }
    let selected_snippet = snippet_opts
        .iter()
        .find(|o| o.id == draft.startup_snippet_id)
        .cloned()
        .or_else(|| snippet_opts.first().cloned());

    let ssh_port_inline = text_input("22", &draft.port)
        .on_input(Message::HostDraftPort)
        .size(13.5)
        .padding([4, 8])
        .width(Length::Fixed(68.0))
        .style(move |_, status| {
            let border_color = match status {
                text_input::Status::Focused { .. } => palette.input_border_focus,
                _ => palette.input_border,
            };
            text_input::Style {
                background: Background::Color(palette.input_resting_bg),
                border: Border {
                    width: 1.0,
                    color: border_color,
                    radius: 8.0.into(),
                },
                icon: palette.fg_muted,
                placeholder: palette.placeholder,
                value: palette.fg,
                selection: palette.selection_bg,
            }
        });

    let ssh_header_row = row![
        text("SSH on").size(13.5).font(FONT_BOLD).color(palette.fg),
        ssh_port_inline,
        text("port").size(13.5).font(FONT_BOLD).color(palette.fg),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let auth_configured = draft.identity_id.is_some() || draft.key_id.is_some();
    let cyan = Color::from_rgb8(0x38, 0xbd, 0xf8);
    let auth_toggle_row = button(
        container(
            row![
                icons::icon(icons::KEY, 15.0, cyan),
                text("SSH ID, Key, Certificate, FIDO2")
                    .size(13.0)
                    .font(FONT_MEDIUM)
                    .color(palette.fg)
                    .width(Length::Fill),
                text(if auth_configured {
                    "Configured"
                } else {
                    "None"
                })
                .size(12.0)
                .font(FONT_SEMIBOLD)
                .color(if auth_configured {
                    cyan
                } else {
                    palette.fg_muted
                }),
                icons::icon(
                    if draft.show_auth_section {
                        icons::CHEVRON_UP
                    } else {
                        icons::CHEVRON_DOWN
                    },
                    14.0,
                    palette.fg_muted,
                ),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .height(Length::Fill)
        .padding([0, 12])
        .width(Length::Fill)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fixed(42.0))
    .padding(0)
    .on_press(Message::HostDraftToggleAuthSection)
    .style(move |_, status| button::Style {
        background: Some(Background::Color(
            if matches!(status, button::Status::Hovered) {
                palette.hover
            } else {
                palette.input_resting_bg
            },
        )),
        border: Border {
            width: 1.0,
            color: palette.input_border,
            radius: 10.0.into(),
        },
        ..button::Style::default()
    });

    let mut ssh_col = column![
        ssh_header_row,
        h_divider(palette.drawer_card_border),
        text("Credentials")
            .size(12.0)
            .font(FONT_SEMIBOLD)
            .color(palette.fg_muted),
        column![
            text("Username")
                .size(12.0)
                .font(FONT_MEDIUM)
                .color(palette.fg_muted),
            modern_input_with_icon(
                icons::USER,
                "ubuntu",
                &draft.username,
                palette,
                false,
                Message::HostDraftUsername,
            ),
        ]
        .spacing(5),
        password_field_with_toggle(
            "Password",
            if draft.has_existing_password {
                "Stored in OS Keychain (leave blank to keep)"
            } else {
                "Optional password"
            },
            &draft.password,
            draft.show_password,
            palette,
            Message::HostDraftPassword,
            Message::HostDraftToggleShowPassword,
        ),
    ]
    .spacing(12);
    if draft.has_existing_password {
        ssh_col = ssh_col.push(modern_checkbox(
            draft.clear_password,
            "Remove saved password",
            palette,
            Message::HostDraftClearPassword,
        ));
    }
    ssh_col = ssh_col.push(auth_toggle_row);
    if draft.show_auth_section {
        ssh_col = ssh_col
            .push(modern_dropdown(
                "Identity",
                identity_opts,
                selected_identity,
                palette,
                |opt| Message::HostDraftIdentity(opt.id),
            ))
            .push(modern_dropdown(
                "SSH Key / Certificate / FIDO2",
                key_opts,
                selected_key,
                palette,
                |opt| Message::HostDraftKey(opt.id),
            ));
    }

    let selected_proxy = PROXY_OPTIONS
        .iter()
        .find(|p| p.kind == draft.proxy_type)
        .copied()
        .or(Some(PROXY_OPTIONS[0]));
    let proxy_label = draft
        .proxy_type
        .map(|p| match p {
            ProxyType::Http => "HTTP",
            ProxyType::Socks5 => "SOCKS5",
        })
        .unwrap_or("None");
    let proxy_row_btn = button(
        container(
            row![
                icons::icon(icons::NETWORK, 15.0, palette.fg_muted),
                text("Proxy")
                    .size(13.0)
                    .font(FONT_MEDIUM)
                    .color(palette.fg)
                    .width(Length::Fill),
                text(proxy_label)
                    .size(12.0)
                    .color(if draft.proxy_type.is_some() {
                        palette.accent
                    } else {
                        palette.fg_muted
                    }),
                icons::icon(
                    if draft.show_proxy_row {
                        icons::CHEVRON_UP
                    } else {
                        icons::CHEVRON_DOWN
                    },
                    14.0,
                    palette.fg_muted,
                ),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .height(Length::Fill)
        .padding([0, 12])
        .width(Length::Fill)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fixed(42.0))
    .padding(0)
    .on_press(Message::HostDraftToggleProxyRow)
    .style(move |_, status| button::Style {
        background: Some(Background::Color(
            if matches!(status, button::Status::Hovered) {
                palette.hover
            } else {
                palette.input_resting_bg
            },
        )),
        border: Border {
            width: 1.0,
            color: palette.input_border,
            radius: 10.0.into(),
        },
        ..button::Style::default()
    });

    let env_row_btn = button(
        container(
            row![
                icons::icon(icons::CODE, 15.0, palette.fg_muted),
                text("Environment Variable")
                    .size(13.0)
                    .font(FONT_MEDIUM)
                    .color(palette.fg)
                    .width(Length::Fill),
                text(if draft.env_vars.trim().is_empty() {
                    "None"
                } else {
                    "Configured"
                })
                .size(12.0)
                .color(palette.fg_muted),
                icons::icon(
                    if draft.show_env_row {
                        icons::CHEVRON_UP
                    } else {
                        icons::CHEVRON_DOWN
                    },
                    14.0,
                    palette.fg_muted,
                ),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .height(Length::Fill)
        .padding([0, 12])
        .width(Length::Fill)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fixed(42.0))
    .padding(0)
    .on_press(Message::HostDraftToggleEnvRow)
    .style(move |_, status| button::Style {
        background: Some(Background::Color(
            if matches!(status, button::Status::Hovered) {
                palette.hover
            } else {
                palette.input_resting_bg
            },
        )),
        border: Border {
            width: 1.0,
            color: palette.input_border,
            radius: 10.0.into(),
        },
        ..button::Style::default()
    });

    ssh_col = ssh_col
        .push(toggle_row(
            palette,
            "Agent Forwarding",
            None,
            draft.agent_forwarding,
            Message::HostDraftAgentForwarding,
        ))
        .push(modern_dropdown(
            "Startup snippet",
            snippet_opts,
            selected_snippet,
            palette,
            |opt| Message::HostDraftStartupSnippet(opt.id),
        ))
        .push(modern_dropdown(
            "Jump host",
            jump_opts,
            selected_jump,
            palette,
            |opt| Message::HostDraftJumpHost(opt.id),
        ))
        .push(proxy_row_btn);

    if draft.show_proxy_row {
        let mut p_inner = Column::new().spacing(10).push(modern_dropdown(
            "Proxy Type",
            PROXY_OPTIONS.to_vec(),
            selected_proxy,
            palette,
            |opt| Message::HostDraftProxyType(opt.kind),
        ));
        if draft.proxy_type.is_some() {
            p_inner = p_inner
                .push(
                    row![
                        container(modern_field(
                            "Proxy Host",
                            true,
                            "proxy.internal",
                            &draft.proxy_host,
                            palette,
                            false,
                            Message::HostDraftProxyHost,
                        ))
                        .width(Length::FillPortion(3)),
                        container(modern_field(
                            "Port",
                            false,
                            "1080",
                            &draft.proxy_port,
                            palette,
                            false,
                            Message::HostDraftProxyPort,
                        ))
                        .width(Length::FillPortion(1)),
                    ]
                    .spacing(10),
                )
                .push(modern_field(
                    "Proxy Username",
                    false,
                    "Optional",
                    &draft.proxy_username,
                    palette,
                    false,
                    Message::HostDraftProxyUsername,
                ))
                .push(password_field_with_toggle(
                    "Proxy Password",
                    if draft.has_existing_proxy_password {
                        "Stored in keychain"
                    } else {
                        "Optional"
                    },
                    &draft.proxy_password,
                    draft.show_proxy_password,
                    palette,
                    Message::HostDraftProxyPassword,
                    Message::HostDraftToggleShowProxyPassword,
                ));
            if draft.has_existing_proxy_password {
                p_inner = p_inner.push(modern_checkbox(
                    draft.clear_proxy_password,
                    "Remove saved proxy password",
                    palette,
                    Message::HostDraftClearProxyPassword,
                ));
            }
        }
        ssh_col = ssh_col.push(container(p_inner).padding(12).width(Length::Fill).style(
            move |_| container::Style {
                background: Some(Background::Color(palette.bg_input)),
                border: Border {
                    width: 1.0,
                    color: palette.border,
                    radius: 10.0.into(),
                },
                ..container::Style::default()
            },
        ));
    }

    ssh_col = ssh_col.push(env_row_btn);
    if draft.show_env_row {
        ssh_col = ssh_col.push(modern_field(
            "Environment Variables",
            false,
            "LANG=en_US.UTF-8, TERM=xterm-256color",
            &draft.env_vars,
            palette,
            false,
            Message::HostDraftEnvVarsChanged,
        ));
    }

    ssh_col = ssh_col
        .push(toggle_row(
            palette,
            "UTF-8",
            None,
            draft.utf8,
            Message::HostDraftToggleUtf8,
        ))
        .push(toggle_row(
            palette,
            "Mosh",
            Some("Low-latency UDP roaming shell"),
            draft.mosh_enabled,
            Message::HostDraftMoshEnabled,
        ))
        .push(
            column![
                text("Terminal Theme")
                    .size(12.0)
                    .font(FONT_MEDIUM)
                    .color(palette.fg_muted),
                view_theme_preview_card(
                    draft.theme.as_deref(),
                    app.resolve_inherited_group_theme(draft.group_id.as_deref())
                        .unwrap_or(app.settings.terminal_theme.as_str()),
                    draft.show_theme_picker,
                    palette,
                    Message::HostDraftToggleThemePicker,
                    Message::HostDraftTheme,
                ),
            ]
            .spacing(5),
        );

    let ssh_card = container(ssh_col)
        .padding([14, 16])
        .width(Length::Fill)
        .style(field_card_style(palette));

    let telnet_section: Element<'a, Message> = if !draft.telnet_enabled {
        button(
            container(
                row![
                    icons::icon(icons::PLUS, 16.0, palette.accent),
                    text("Add Telnet")
                        .size(14.0)
                        .font(FONT_SEMIBOLD)
                        .color(palette.fg),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fixed(48.0))
        .padding([0, 14])
        .on_press(Message::HostDraftTelnetEnabled(true))
        .style(move |_, status| button::Style {
            background: Some(Background::Color(
                if matches!(status, button::Status::Hovered) {
                    palette.hover
                } else {
                    Color::TRANSPARENT
                },
            )),
            border: Border {
                width: 1.5,
                color: palette.drawer_card_border,
                radius: 12.0.into(),
            },
            ..button::Style::default()
        })
        .into()
    } else {
        let telnet_port_inline = text_input("23", &draft.telnet_port)
            .on_input(Message::HostDraftTelnetPort)
            .size(13.5)
            .padding([4, 8])
            .width(Length::Fixed(64.0))
            .style(move |_, _| text_input::Style {
                background: Background::Color(palette.input_resting_bg),
                border: Border {
                    width: 1.0,
                    color: palette.input_border,
                    radius: 8.0.into(),
                },
                icon: palette.fg_muted,
                placeholder: palette.placeholder,
                value: palette.fg,
                selection: palette.selection_bg,
            });
        let remove_telnet = button(
            text("Remove")
                .size(12.0)
                .font(FONT_SEMIBOLD)
                .color(palette.danger),
        )
        .padding([4, 8])
        .on_press(Message::HostDraftTelnetEnabled(false))
        .style(move |_, status| button::Style {
            background: Some(Background::Color(
                if matches!(status, button::Status::Hovered) {
                    palette.danger_bg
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

        let mut telnet_col = column![
            row![
                text("Telnet on")
                    .size(13.5)
                    .font(FONT_BOLD)
                    .color(palette.fg),
                telnet_port_inline,
                text("port").size(13.5).font(FONT_BOLD).color(palette.fg),
                space::horizontal(),
                remove_telnet,
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            h_divider(palette.drawer_card_border),
            modern_field(
                "Telnet Username",
                false,
                "admin",
                &draft.telnet_username,
                palette,
                false,
                Message::HostDraftTelnetUsername,
            ),
            password_field_with_toggle(
                "Telnet Password",
                if draft.has_existing_telnet_password {
                    "Stored in keychain"
                } else {
                    "Optional"
                },
                &draft.telnet_password,
                draft.show_telnet_password,
                palette,
                Message::HostDraftTelnetPassword,
                Message::HostDraftToggleShowTelnetPassword,
            ),
        ]
        .spacing(12);
        if draft.has_existing_telnet_password {
            telnet_col = telnet_col.push(modern_checkbox(
                draft.clear_telnet_password,
                "Remove saved Telnet password",
                palette,
                Message::HostDraftClearTelnetPassword,
            ));
        }
        telnet_col = telnet_col.push(toggle_row(
            palette,
            "UTF-8",
            None,
            draft.utf8,
            Message::HostDraftToggleUtf8,
        ));
        container(telnet_col)
            .padding([14, 16])
            .width(Length::Fill)
            .style(field_card_style(palette))
            .into()
    };

    let mut body = Column::new()
        .spacing(12)
        .padding([12, 16])
        .push(address_card)
        .push(general_card)
        .push(share_btn)
        .push(ssh_card)
        .push(telnet_section);
    if let Some(err) = error_banner(draft.error.as_deref(), palette) {
        body = body.push(err);
    }

    let header_actions: Element<'a, Message> = {
        let mut r = Row::new().spacing(4).align_y(Alignment::Center);
        r = r.push(
            button(
                text("Save")
                    .size(12.5)
                    .font(FONT_SEMIBOLD)
                    .color(palette.accent),
            )
            .padding([5, 10])
            .on_press(Message::SaveHostDraft)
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
        );
        if let Some(ref id) = draft.editing_id {
            let more_items = vec![
                ContextMenuItem {
                    label: "Connect".to_string(),
                    icon: Some(icons::TERMINAL_PROMPT),
                    danger: false,
                    divider_before: false,
                    action: Box::new(Message::SaveAndConnectHostDraft),
                },
                ContextMenuItem {
                    label: if draft.telnet_enabled {
                        "Remove Telnet".to_string()
                    } else {
                        "Add Telnet".to_string()
                    },
                    icon: Some(icons::PLUG),
                    danger: false,
                    divider_before: false,
                    action: Box::new(Message::HostDraftTelnetEnabled(!draft.telnet_enabled)),
                },
                ContextMenuItem {
                    label: "Duplicate".to_string(),
                    icon: Some(icons::COPY),
                    danger: false,
                    divider_before: false,
                    action: Box::new(Message::DuplicateHost(id.clone())),
                },
                ContextMenuItem {
                    label: "Remove".to_string(),
                    icon: Some(icons::TRASH),
                    danger: true,
                    divider_before: true,
                    action: Box::new(Message::PromptRemoveHost(id.clone())),
                },
            ];
            r = r.push(toolbar_icon_btn(
                icons::MORE_HORIZONTAL,
                false,
                palette,
                Message::OpenContextMenu(more_items),
            ));
        }
        r.into()
    };

    let can_connect = !draft.address.trim().is_empty();
    let footer = primary_action_btn_opt(
        "Connect",
        palette,
        can_connect.then_some(Message::SaveAndConnectHostDraft),
    );

    drawer_shell_ex(
        title,
        Some(view_vault_switcher_panel(app, palette)),
        Some(header_actions),
        DRAWER_WIDTH,
        palette,
        body.into(),
        footer,
    )
}

pub fn view_group_drawer<'a>(
    app: &'a GemaApp,
    palette: Palette,
    draft: &'a GroupDraft,
) -> Element<'a, Message> {
    let title = if draft.editing_id.is_some() {
        "Group Details"
    } else {
        "New Group"
    };

    let excluded: HashSet<String> = draft
        .editing_id
        .as_deref()
        .map(|id| app.group_descendant_ids(id))
        .unwrap_or_default();

    let mut parent_opts = vec![SelectOption {
        id: None,
        label: "Top level (No parent)".to_string(),
    }];
    let mut valid_parents: Vec<_> = app
        .groups
        .iter()
        .filter(|g| g.vault_id == app.active_vault_id && !excluded.contains(&g.id))
        .map(|g| SelectOption {
            id: Some(g.id.clone()),
            label: app.group_path_label(&g.id),
        })
        .collect();
    valid_parents.sort_by(|a, b| {
        a.label
            .to_ascii_lowercase()
            .cmp(&b.label.to_ascii_lowercase())
    });
    parent_opts.extend(valid_parents);

    let selected_parent = parent_opts
        .iter()
        .find(|o| o.id == draft.parent_id)
        .cloned()
        .or_else(|| parent_opts.first().cloned());

    let mut ident_opts = vec![SelectOption {
        id: None,
        label: "None".to_string(),
    }];
    for i in &app.identities {
        ident_opts.push(SelectOption {
            id: Some(i.id.clone()),
            label: format!("{} ({})", i.label, i.username),
        });
    }
    let selected_ident = ident_opts
        .iter()
        .find(|o| o.id == draft.default_identity_id)
        .cloned()
        .or_else(|| ident_opts.first().cloned());

    let general_card = container(
        column![
            card_title("General", palette),
            column![
                text("Label")
                    .size(12.0)
                    .font(FONT_MEDIUM)
                    .color(palette.fg_muted),
                modern_input_with_icon(
                    icons::GRID,
                    "Production Cluster",
                    &draft.name,
                    palette,
                    false,
                    Message::GroupDraftName,
                ),
            ]
            .spacing(5),
            modern_dropdown(
                "Parent Group",
                parent_opts,
                selected_parent,
                palette,
                |opt| Message::GroupDraftParent(opt.id),
            ),
        ]
        .spacing(12),
    )
    .padding([14, 16])
    .width(Length::Fill)
    .style(field_card_style(palette));

    let defaults_card = container(
        column![
            card_title("Credentials & Defaults", palette),
            column![
                text("Default username")
                    .size(12.0)
                    .font(FONT_MEDIUM)
                    .color(palette.fg_muted),
                modern_input_with_icon(
                    icons::USER,
                    "e.g. root, ubuntu",
                    &draft.default_username,
                    palette,
                    false,
                    Message::GroupDraftDefaultUsername,
                ),
            ]
            .spacing(5),
            modern_field(
                "Default port",
                false,
                "22",
                &draft.default_port,
                palette,
                false,
                Message::GroupDraftDefaultPort,
            ),
            modern_dropdown(
                "Default identity",
                ident_opts,
                selected_ident,
                palette,
                |opt| Message::GroupDraftDefaultIdentity(opt.id),
            ),
        ]
        .spacing(12),
    )
    .padding([14, 16])
    .width(Length::Fill)
    .style(field_card_style(palette));

    let cyan = Color::from_rgb8(0x38, 0xbd, 0xf8);
    let theme_card = container(
        column![
            row![
                icons::icon(icons::PALETTE, 16.0, cyan),
                card_title("Group Terminal Theme", palette),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            text("Hosts in this group inherit this palette unless overridden.")
                .size(12.0)
                .color(palette.fg_muted),
            view_theme_preview_card(
                draft.theme.as_deref(),
                app.resolve_inherited_group_theme(draft.parent_id.as_deref())
                    .unwrap_or(app.settings.terminal_theme.as_str()),
                draft.show_theme_picker,
                palette,
                Message::GroupDraftToggleThemePicker,
                Message::GroupDraftTheme,
            ),
        ]
        .spacing(10),
    )
    .padding([14, 16])
    .width(Length::Fill)
    .style(field_card_style(palette));

    let mut body = Column::new()
        .spacing(12)
        .padding([12, 16])
        .push(general_card)
        .push(defaults_card)
        .push(theme_card);

    if let Some(err) = error_banner(draft.error.as_deref(), palette) {
        body = body.push(err);
    }

    let header_actions = draft.editing_id.as_ref().map(|id| {
        let items = vec![ContextMenuItem {
            label: "Remove".to_string(),
            icon: Some(icons::TRASH),
            danger: true,
            divider_before: false,
            action: Box::new(Message::PromptRemoveGroup(id.clone())),
        }];
        toolbar_icon_btn(
            icons::MORE_HORIZONTAL,
            false,
            palette,
            Message::OpenContextMenu(items),
        )
    });

    let footer = primary_action_btn("Done", palette, Message::SaveGroupDraft);

    drawer_shell_ex(
        title,
        Some(view_vault_switcher_panel(app, palette)),
        header_actions,
        DRAWER_WIDTH,
        palette,
        body.into(),
        footer,
    )
}

pub fn view_identity_drawer<'a>(
    app: &'a GemaApp,
    palette: Palette,
    draft: &'a IdentityDraft,
) -> Element<'a, Message> {
    let title = if draft.editing_id.is_some() {
        "Identity Details"
    } else {
        "New Identity"
    };

    let mut key_opts = vec![SelectOption {
        id: None,
        label: "None".to_string(),
    }];
    for k in &app.keys {
        key_opts.push(SelectOption {
            id: Some(k.id.clone()),
            label: k.label.clone(),
        });
    }
    let selected_key = key_opts
        .iter()
        .find(|o| o.id == draft.key_id)
        .cloned()
        .or_else(|| key_opts.first().cloned());

    let general_card = container(
        column![
            card_title("General", palette),
            column![
                text("Label")
                    .size(12.0)
                    .font(FONT_MEDIUM)
                    .color(palette.fg_muted),
                modern_input_with_icon(
                    icons::TAG,
                    "Production Root",
                    &draft.label,
                    palette,
                    false,
                    Message::IdentityDraftLabel,
                ),
            ]
            .spacing(5),
        ]
        .spacing(12),
    )
    .padding([14, 16])
    .width(Length::Fill)
    .style(field_card_style(palette));

    let mut creds_col = column![
        card_title("Credentials", palette),
        column![
            text("Username")
                .size(12.0)
                .font(FONT_MEDIUM)
                .color(palette.fg_muted),
            modern_input_with_icon(
                icons::USER,
                "deploy",
                &draft.username,
                palette,
                false,
                Message::IdentityDraftUsername,
            ),
        ]
        .spacing(5),
        password_field_with_toggle(
            "Password",
            if draft.has_existing_password {
                "Stored in keychain (leave blank to keep)"
            } else {
                "Optional password"
            },
            &draft.password,
            draft.show_password,
            palette,
            Message::IdentityDraftPassword,
            Message::IdentityDraftToggleShowPassword,
        ),
    ]
    .spacing(12);
    if draft.has_existing_password {
        creds_col = creds_col.push(modern_checkbox(
            draft.clear_password,
            "Remove saved password",
            palette,
            Message::IdentityDraftClearPassword,
        ));
    }
    if draft.show_key_selector || draft.key_id.is_some() {
        creds_col = creds_col.push(modern_dropdown(
            "SSH Key",
            key_opts,
            selected_key,
            palette,
            |opt| Message::IdentityDraftKey(opt.id),
        ));
    } else {
        creds_col = creds_col.push(
            button(
                row![
                    icons::icon(icons::PLUS, 14.0, palette.accent),
                    text("Attach SSH Key")
                        .size(12.5)
                        .font(FONT_MEDIUM)
                        .color(palette.accent),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([4, 2])
            .on_press(Message::IdentityDraftToggleKeySelector)
            .style(move |_, _| button::Style {
                background: None,
                ..button::Style::default()
            }),
        );
    }

    let creds_card = container(creds_col)
        .padding([14, 16])
        .width(Length::Fill)
        .style(field_card_style(palette));

    let mut body = Column::new()
        .spacing(12)
        .padding([12, 16])
        .push(general_card)
        .push(creds_card);

    if let Some(err) = error_banner(draft.error.as_deref(), palette) {
        body = body.push(err);
    }

    let header_actions = draft.editing_id.as_ref().map(|id| {
        let items = vec![ContextMenuItem {
            label: "Remove".to_string(),
            icon: Some(icons::TRASH),
            danger: true,
            divider_before: false,
            action: Box::new(Message::PromptRemoveIdentity(id.clone())),
        }];
        toolbar_icon_btn(
            icons::MORE_HORIZONTAL,
            false,
            palette,
            Message::OpenContextMenu(items),
        )
    });

    let footer = primary_action_btn(
        if draft.editing_id.is_some() {
            "Save identity"
        } else {
            "Create identity"
        },
        palette,
        Message::SaveIdentityDraft,
    );

    drawer_shell_ex(
        title,
        Some(view_vault_switcher_panel(app, palette)),
        header_actions,
        DRAWER_WIDTH,
        palette,
        body.into(),
        footer,
    )
}

const FIDO_KEY_TYPE_OPTIONS: [KeyTypeOption; 2] = [
    KeyTypeOption {
        kind: KeyType::EcdsaSk,
        label: "ECDSA-SK (FIDO2)",
    },
    KeyTypeOption {
        kind: KeyType::Ed25519Sk,
        label: "Ed25519-SK (FIDO2)",
    },
];

pub fn view_key_drawer<'a>(
    app: &'a GemaApp,
    palette: Palette,
    draft: &'a KeyDraft,
) -> Element<'a, Message> {
    let title = match draft.mode {
        KeyDraftMode::Import => "New Key",
        KeyDraftMode::Generate => "Generate key",
        KeyDraftMode::Fido2 => "Generate FIDO2 Key",
        KeyDraftMode::Edit => "SSH key details",
    };

    let mut body = Column::new().spacing(12).padding([12, 16]);
    let header_actions: Option<Element<'a, Message>>;
    let footer: Element<'a, Message>;

    match draft.mode {
        KeyDraftMode::Import => {
            header_actions = Some(toolbar_icon_btn(
                icons::MORE_HORIZONTAL,
                false,
                palette,
                Message::OpenContextMenu(vec![
                    ContextMenuItem {
                        label: "Generate key".to_string(),
                        icon: Some(icons::KEY),
                        danger: false,
                        divider_before: false,
                        action: Box::new(Message::KeyDraftModeChanged(KeyDraftMode::Generate)),
                    },
                    ContextMenuItem {
                        label: "Import from key file".to_string(),
                        icon: Some(icons::UPLOAD),
                        danger: false,
                        divider_before: false,
                        action: Box::new(Message::BrowseKeyFile),
                    },
                ]),
            ));

            let pem_editor = text_editor(&app.key_pem_editor)
                .placeholder("-----BEGIN OPENSSH PRIVATE KEY-----")
                .on_action(Message::KeyPemEditorAction)
                .font(Font::MONOSPACE)
                .size(12.0)
                .height(Length::Fixed(116.0))
                .style(editor_style(palette));

            let needs_pass = draft.pem_input.contains("ENCRYPTED")
                || !draft.passphrase.is_empty()
                || draft
                    .error
                    .as_deref()
                    .is_some_and(|e| e.to_ascii_lowercase().contains("passphrase"));

            let mut import_col = Column::new()
                .spacing(12)
                .push(modern_field(
                    "Label",
                    false,
                    "Workstation key",
                    &draft.label,
                    palette,
                    false,
                    Message::KeyDraftLabel,
                ))
                .push(
                    column![
                        row![
                            text("Private key *")
                                .size(12.0)
                                .font(FONT_MEDIUM)
                                .color(palette.accent),
                            space::horizontal(),
                            button(
                                row![
                                    icons::icon(icons::UPLOAD, 12.0, palette.accent),
                                    text("Browse file…")
                                        .size(11.5)
                                        .font(FONT_MEDIUM)
                                        .color(palette.accent),
                                ]
                                .spacing(4)
                                .align_y(Alignment::Center),
                            )
                            .padding([2, 6])
                            .on_press(Message::BrowseKeyFile)
                            .style(move |_, _| button::Style {
                                background: None,
                                ..button::Style::default()
                            }),
                        ]
                        .align_y(Alignment::Center),
                        container(pem_editor).style(move |_| container::Style {
                            border: Border {
                                width: 1.5,
                                color: palette.accent,
                                radius: 10.0.into(),
                            },
                            ..container::Style::default()
                        }),
                    ]
                    .spacing(5),
                )
                .push(modern_field(
                    "Public key",
                    false,
                    "ssh-ed25519 AAAA... (optional)",
                    &draft.pubkey_input,
                    palette,
                    false,
                    Message::KeyDraftPublicKey,
                ))
                .push(modern_field(
                    if draft.focus_certificate {
                        "Certificate *"
                    } else {
                        "Certificate"
                    },
                    false,
                    "ssh-ed25519-cert-v01@openssh.com AAAA... (optional)",
                    &draft.cert_input,
                    palette,
                    false,
                    Message::KeyDraftCertificate,
                ));

            if needs_pass {
                import_col = import_col.push(password_field_with_toggle(
                    "Passphrase",
                    "Enter key passphrase",
                    &draft.passphrase,
                    draft.show_passphrase,
                    palette,
                    Message::KeyDraftPassphrase,
                    Message::KeyDraftToggleShowPassphrase,
                ));
            }
            import_col = import_col.push(
                text("Private key material is stored encrypted in your OS Keychain.")
                    .size(11.5)
                    .color(palette.fg_muted),
            );

            body = body.push(
                container(import_col)
                    .padding([14, 16])
                    .width(Length::Fill)
                    .style(field_card_style(palette)),
            );
            footer = primary_action_btn("Import", palette, Message::SaveKeyDraft);
        }
        KeyDraftMode::Generate => {
            header_actions = Some(toolbar_icon_btn(
                icons::MORE_HORIZONTAL,
                false,
                palette,
                Message::OpenContextMenu(vec![ContextMenuItem {
                    label: "Import PEM / Certificate".to_string(),
                    icon: Some(icons::UPLOAD),
                    danger: false,
                    divider_before: false,
                    action: Box::new(Message::KeyDraftModeChanged(KeyDraftMode::Import)),
                }]),
            ));

            let selected_type = KEY_TYPE_OPTIONS
                .iter()
                .find(|o| o.kind == draft.key_type)
                .copied()
                .or(Some(KEY_TYPE_OPTIONS[0]));
            let is_fido = matches!(draft.key_type, KeyType::Ed25519Sk | KeyType::EcdsaSk);

            let mut gen_col = column![
                card_title("Key details", palette),
                column![
                    text("Label")
                        .size(12.0)
                        .font(FONT_MEDIUM)
                        .color(palette.fg_muted),
                    modern_input_with_icon(
                        icons::TAG,
                        "Ed25519 key",
                        &draft.label,
                        palette,
                        false,
                        Message::KeyDraftLabel,
                    ),
                ]
                .spacing(5),
                modern_dropdown(
                    "Type",
                    KEY_TYPE_OPTIONS.to_vec(),
                    selected_type,
                    palette,
                    |opt| Message::KeyDraftType(opt.kind),
                ),
                text("Ed25519 is recommended unless a server requires RSA.")
                    .size(11.5)
                    .color(palette.fg_muted),
                modern_field(
                    "Comment",
                    false,
                    "user@host",
                    &draft.comment,
                    palette,
                    false,
                    Message::KeyDraftComment,
                ),
                password_field_with_toggle(
                    "Passphrase",
                    "Optional encryption passphrase",
                    &draft.passphrase,
                    draft.show_passphrase,
                    palette,
                    Message::KeyDraftPassphrase,
                    Message::KeyDraftToggleShowPassphrase,
                ),
            ]
            .spacing(12);

            if is_fido {
                gen_col = gen_col.push(
                    text("FIDO2 security keys (-sk) use your hardware token at connect time.")
                        .size(11.5)
                        .color(palette.accent),
                );
            }

            body = body.push(
                container(gen_col)
                    .padding([14, 16])
                    .width(Length::Fill)
                    .style(field_card_style(palette)),
            );
            footer = primary_action_btn("Generate", palette, Message::SaveKeyDraft);
        }
        KeyDraftMode::Fido2 => {
            header_actions = Some(toolbar_icon_btn(
                icons::MORE_HORIZONTAL,
                false,
                palette,
                Message::OpenContextMenu(vec![
                    ContextMenuItem {
                        label: "Generate standard key".to_string(),
                        icon: Some(icons::KEY),
                        danger: false,
                        divider_before: false,
                        action: Box::new(Message::KeyDraftModeChanged(KeyDraftMode::Generate)),
                    },
                    ContextMenuItem {
                        label: "Import PEM key".to_string(),
                        icon: Some(icons::UPLOAD),
                        danger: false,
                        divider_before: false,
                        action: Box::new(Message::KeyDraftModeChanged(KeyDraftMode::Import)),
                    },
                ]),
            ));

            let selected_sk = FIDO_KEY_TYPE_OPTIONS
                .iter()
                .find(|o| o.kind == draft.key_type)
                .copied()
                .or(Some(FIDO_KEY_TYPE_OPTIONS[0]));

            let hero = column![
                container(icons::icon(icons::FIDO2, 24.0, palette.fg))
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
                        shadow: palette.shadow_card(),
                        ..container::Style::default()
                    }),
                text("Insert FIDO2 device")
                    .size(16.0)
                    .font(FONT_BOLD)
                    .color(palette.fg),
                text("Connect your FIDO2 hardware key to enroll.")
                    .size(13.0)
                    .color(palette.fg_muted),
            ]
            .spacing(8)
            .align_x(Alignment::Center)
            .width(Length::Fill);

            let fido_card = container(
                column![
                    column![
                        text("Label")
                            .size(12.0)
                            .font(FONT_MEDIUM)
                            .color(palette.fg_muted),
                        modern_input_with_icon(
                            icons::TAG,
                            "YubiKey 5C",
                            &draft.label,
                            palette,
                            false,
                            Message::KeyDraftLabel,
                        ),
                    ]
                    .spacing(5),
                    modern_dropdown(
                        "FIDO2 key type",
                        FIDO_KEY_TYPE_OPTIONS.to_vec(),
                        selected_sk,
                        palette,
                        |opt| Message::KeyDraftType(opt.kind),
                    ),
                ]
                .spacing(12),
            )
            .padding([14, 16])
            .width(Length::Fill)
            .style(field_card_style(palette));

            body = body.push(container(hero).padding([18, 8])).push(fido_card);
            footer = primary_action_btn("Generate FIDO2 Key", palette, Message::SaveKeyDraft);
        }
        KeyDraftMode::Edit => {
            header_actions = draft.editing_id.as_ref().map(|id| {
                let items = vec![
                    ContextMenuItem {
                        label: "Copy public key".to_string(),
                        icon: Some(icons::COPY),
                        danger: false,
                        divider_before: false,
                        action: Box::new(Message::CopyPublicKey(id.clone())),
                    },
                    ContextMenuItem {
                        label: "Remove".to_string(),
                        icon: Some(icons::TRASH),
                        danger: true,
                        divider_before: true,
                        action: Box::new(Message::PromptRemoveKey(id.clone())),
                    },
                ];
                toolbar_icon_btn(
                    icons::MORE_HORIZONTAL,
                    false,
                    palette,
                    Message::OpenContextMenu(items),
                )
            });

            let general_card = container(
                column![
                    card_title("General", palette),
                    column![
                        text("Label")
                            .size(12.0)
                            .font(FONT_MEDIUM)
                            .color(palette.fg_muted),
                        modern_input_with_icon(
                            icons::TAG,
                            "Workstation Ed25519",
                            &draft.label,
                            palette,
                            false,
                            Message::KeyDraftLabel,
                        ),
                    ]
                    .spacing(5),
                ]
                .spacing(12),
            )
            .padding([14, 16])
            .width(Length::Fill)
            .style(field_card_style(palette));

            let pub_box = container(
                text(&draft.public_key_preview)
                    .size(11.5)
                    .font(Font::MONOSPACE)
                    .color(palette.fg),
            )
            .padding(10)
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.bg_input)),
                border: Border {
                    color: palette.input_border,
                    width: 1.0,
                    radius: 8.0.into(),
                },
                ..container::Style::default()
            });

            let mut pub_col = column![card_title("Public key", palette), pub_box].spacing(10);
            if let Some(ref id) = draft.editing_id {
                pub_col = pub_col.push(
                    button(
                        row![
                            icons::icon(icons::COPY, 14.0, palette.accent),
                            text("Copy public key")
                                .size(12.5)
                                .font(FONT_SEMIBOLD)
                                .color(palette.accent),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                    .padding([4, 2])
                    .on_press(Message::CopyPublicKey(id.clone()))
                    .style(move |_, _| button::Style {
                        background: None,
                        ..button::Style::default()
                    }),
                );
            }

            let pass_card = container(
                column![
                    card_title("Passphrase", palette),
                    password_field_with_toggle(
                        "New passphrase",
                        "Leave blank to keep existing",
                        &draft.passphrase,
                        draft.show_passphrase,
                        palette,
                        Message::KeyDraftPassphrase,
                        Message::KeyDraftToggleShowPassphrase,
                    ),
                    modern_checkbox(
                        draft.clear_passphrase,
                        "Clear saved passphrase",
                        palette,
                        Message::KeyDraftClearPassphrase,
                    ),
                ]
                .spacing(12),
            )
            .padding([14, 16])
            .width(Length::Fill)
            .style(field_card_style(palette));

            let cert_card = container(
                column![
                    card_title("Certificate", palette),
                    modern_field(
                        "Signed by your SSH authority",
                        false,
                        "ssh-ed25519-cert-v01@openssh.com AAAA... (optional)",
                        &draft.cert_input,
                        palette,
                        false,
                        Message::KeyDraftCertificate,
                    ),
                ]
                .spacing(12),
            )
            .padding([14, 16])
            .width(Length::Fill)
            .style(field_card_style(palette));

            body = body
                .push(general_card)
                .push(
                    container(pub_col)
                        .padding([14, 16])
                        .width(Length::Fill)
                        .style(field_card_style(palette)),
                )
                .push(cert_card)
                .push(pass_card);
            footer = primary_action_btn("Save changes", palette, Message::SaveKeyDraft);
        }
    }

    if let Some(err) = error_banner(draft.error.as_deref(), palette) {
        body = body.push(err);
    }

    drawer_shell_ex(
        title,
        Some(view_vault_switcher_panel(app, palette)),
        header_actions,
        DRAWER_WIDTH,
        palette,
        body.into(),
        footer,
    )
}

pub fn view_snippet_drawer<'a>(
    app: &'a GemaApp,
    palette: Palette,
    draft: &'a SnippetDraft,
) -> Element<'a, Message> {
    let title = if draft.editing_id.is_some() {
        "Edit snippet"
    } else {
        "New snippet"
    };

    let general_card = container(
        column![
            card_title("General", palette),
            modern_field(
                "Label",
                true,
                "Check Disk Usage",
                &draft.label,
                palette,
                false,
                Message::SnippetDraftLabel,
            ),
            modern_field(
                "Tags",
                false,
                "ops, disk, debug",
                &draft.tags,
                palette,
                false,
                Message::SnippetDraftTags,
            ),
        ]
        .spacing(12),
    )
    .padding([14, 16])
    .width(Length::Fill)
    .style(field_card_style(palette));

    let cmd_editor = text_editor(&app.snippet_editor)
        .placeholder("df -h {{mount=/}} && du -sh /var/log")
        .on_action(Message::SnippetEditorAction)
        .font(Font::MONOSPACE)
        .size(12.5)
        .height(Length::Fixed(180.0))
        .style(editor_style(palette));

    let vars = parse_snippet_variables(&draft.text);
    let mut cmd_col = column![
        card_title("Command / Script", palette),
        cmd_editor,
        text("Use {{var}} or {{var=default}} placeholders to prompt for values when running.")
            .size(11.5)
            .color(palette.fg_muted),
    ]
    .spacing(10);

    if !vars.is_empty() {
        let mut var_row = Row::new().spacing(6);
        for v in vars {
            var_row = var_row.push(
                container(
                    text(v.name)
                        .size(11.0)
                        .font(Font::MONOSPACE)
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
            );
        }
        cmd_col = cmd_col.push(var_row);
    }

    let command_card = container(cmd_col)
        .padding([14, 16])
        .width(Length::Fill)
        .style(field_card_style(palette));

    let mut body = Column::new()
        .spacing(12)
        .padding([12, 16])
        .push(general_card)
        .push(command_card);

    if let Some(err) = error_banner(draft.error.as_deref(), palette) {
        body = body.push(err);
    }

    let header_actions = draft.editing_id.as_ref().map(|id| {
        let items = vec![
            ContextMenuItem {
                label: "Copy command".to_string(),
                icon: Some(icons::COPY),
                danger: false,
                divider_before: false,
                action: Box::new(Message::CopySnippet(id.clone())),
            },
            ContextMenuItem {
                label: "Remove".to_string(),
                icon: Some(icons::TRASH),
                danger: true,
                divider_before: true,
                action: Box::new(Message::PromptRemoveSnippet(id.clone())),
            },
        ];
        toolbar_icon_btn(
            icons::MORE_HORIZONTAL,
            false,
            palette,
            Message::OpenContextMenu(items),
        )
    });

    let footer = primary_action_btn(
        if draft.editing_id.is_some() {
            "Save snippet"
        } else {
            "Create snippet"
        },
        palette,
        Message::SaveSnippetDraft,
    );

    drawer_shell_ex(
        title,
        Some(view_vault_switcher_panel(app, palette)),
        header_actions,
        DRAWER_WIDTH,
        palette,
        body.into(),
        footer,
    )
}

fn port_forwarding_diagram<'a>(
    forward_type: PortForwardType,
    step: PfWizardStep,
    is_wizard: bool,
    palette: Palette,
) -> Element<'a, Message> {
    let highlight_client = !is_wizard
        || matches!(step, PfWizardStep::Bind | PfWizardStep::Type)
        || forward_type == PortForwardType::Local;
    let highlight_host = !is_wizard || matches!(step, PfWizardStep::Host | PfWizardStep::Type);
    let highlight_target = !is_wizard || matches!(step, PfWizardStep::Target | PfWizardStep::Type);

    let c_stroke = if highlight_client {
        "#38bdf8"
    } else {
        "#334155"
    };
    let h_stroke = if highlight_host { "#38bdf8" } else { "#334155" };
    let t_stroke = if highlight_target {
        "#10b981"
    } else {
        "#334155"
    };
    let line_ch = if highlight_client || highlight_host {
        "#38bdf8"
    } else {
        "#334155"
    };
    let line_ht = if highlight_host || highlight_target {
        "#10b981"
    } else {
        "#334155"
    };
    let ht_dash = match forward_type {
        PortForwardType::Remote => r##" stroke-dasharray="5 3""##,
        PortForwardType::Dynamic => r##" stroke-dasharray="4 4""##,
        PortForwardType::Local => "",
    };
    let host_led1 = if highlight_host { "#38bdf8" } else { "#64748b" };
    let host_led2 = if highlight_host { "#10b981" } else { "#64748b" };

    let svg_markup = format!(
        concat!(
            r##"<svg viewBox="0 0 340 150" fill="none" xmlns="http://www.w3.org/2000/svg">"##,
            r##"<line x1="65" y1="40" x2="140" y2="40" stroke="#475569" stroke-width="2" stroke-dasharray="4 3"/>"##,
            r##"<line x1="55" y1="55" x2="155" y2="105" stroke="{line_ch}" stroke-width="3" stroke-linecap="round"/>"##,
            r##"<line x1="185" y1="105" x2="275" y2="55" stroke="{line_ht}" stroke-width="3" stroke-linecap="round"{ht_dash}/>"##,
            r##"<line x1="195" y1="40" x2="265" y2="40" stroke="#475569" stroke-width="2" stroke-dasharray="4 3"/>"##,
            r##"<g transform="translate(25,20)"><rect x="0" y="0" width="44" height="44" rx="10" fill="#1e293b" stroke="{c_stroke}" stroke-width="1.5"/><path d="M12 18L18 22L12 26" stroke="{c_stroke}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><line x1="22" y1="26" x2="32" y2="26" stroke="{c_stroke}" stroke-width="2" stroke-linecap="round"/></g>"##,
            r##"<g transform="translate(150,16)"><rect x="0" y="0" width="36" height="48" rx="5" fill="#7f1d1d" stroke="#991b1b" stroke-width="1.5"/><line x1="0" y1="12" x2="36" y2="12" stroke="#991b1b" stroke-width="1"/><line x1="0" y1="24" x2="36" y2="24" stroke="#991b1b" stroke-width="1"/><line x1="0" y1="36" x2="36" y2="36" stroke="#991b1b" stroke-width="1"/><path d="M18 16C19.5 20 22 22 22 26C22 28.5 20 31 18 31C16 31 14 28.5 14 26C14 23 16.5 20.5 18 16Z" fill="#f97316"/><path d="M18 22C18.8 24 19.5 25 19.5 27C19.5 28.2 18.8 29.5 18 29.5C17.2 29.5 16.5 28.2 16.5 27C16.5 25.5 17.2 24.2 18 22Z" fill="#fef08a"/></g>"##,
            r##"<g transform="translate(270,18)"><rect x="0" y="0" width="38" height="46" rx="6" fill="#1e293b" stroke="{t_stroke}" stroke-width="1.5"/><line x1="6" y1="10" x2="32" y2="10" stroke="#475569" stroke-width="2" stroke-linecap="round"/><line x1="6" y1="18" x2="32" y2="18" stroke="#475569" stroke-width="2" stroke-linecap="round"/><line x1="6" y1="26" x2="32" y2="26" stroke="#475569" stroke-width="2" stroke-linecap="round"/><circle cx="28" cy="36" r="2.5" fill="#10b981"/><circle cx="20" cy="36" r="2.5" fill="#3b82f6"/></g>"##,
            r##"<g transform="translate(150,95)"><rect x="0" y="0" width="40" height="46" rx="6" fill="#1e293b" stroke="{h_stroke}" stroke-width="1.5"/><line x1="6" y1="10" x2="34" y2="10" stroke="#475569" stroke-width="2" stroke-linecap="round"/><line x1="6" y1="18" x2="34" y2="18" stroke="#475569" stroke-width="2" stroke-linecap="round"/><line x1="6" y1="26" x2="34" y2="26" stroke="#475569" stroke-width="2" stroke-linecap="round"/><circle cx="30" cy="36" r="2.5" fill="{host_led1}"/><circle cx="22" cy="36" r="2.5" fill="{host_led2}"/></g>"##,
            r##"</svg>"##
        ),
        line_ch = line_ch,
        line_ht = line_ht,
        ht_dash = ht_dash,
        c_stroke = c_stroke,
        t_stroke = t_stroke,
        h_stroke = h_stroke,
        host_led1 = host_led1,
        host_led2 = host_led2,
    );

    container(
        svg(svg::Handle::from_memory(svg_markup.into_bytes()))
            .width(Length::Fill)
            .height(Length::Fixed(148.0)),
    )
    .width(Length::Fill)
    .height(Length::Fixed(164.0))
    .padding(8)
    .center_x(Length::Fill)
    .center_y(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(Color::from_rgb8(0x0f, 0x13, 0x1d))),
        border: Border {
            width: 1.0,
            color: palette.drawer_card_border,
            radius: 12.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

pub fn view_port_forward_drawer<'a>(
    app: &'a GemaApp,
    palette: Palette,
    draft: &'a PortForwardDraft,
) -> Element<'a, Message> {
    let title = if draft.editing_id.is_some() {
        "Edit port forwarding"
    } else {
        "New port forwarding"
    };

    let diagram = port_forwarding_diagram(draft.forward_type, draft.step, draft.is_wizard, palette);
    let mut body = Column::new().spacing(12).padding([12, 16]).push(diagram);

    let mut host_opts = vec![SelectOption {
        id: None,
        label: "Select SSH host…".to_string(),
    }];
    for h in &app.hosts {
        if h.vault_id == app.active_vault_id {
            host_opts.push(SelectOption {
                id: Some(h.id.clone()),
                label: h.label.clone(),
            });
        }
    }
    let selected_host = host_opts
        .iter()
        .find(|o| o.id == draft.host_id)
        .cloned()
        .or_else(|| host_opts.first().cloned());

    let bind_label = match draft.forward_type {
        PortForwardType::Remote => "Remote bind address",
        PortForwardType::Local | PortForwardType::Dynamic => "Local bind address",
    };

    if draft.is_wizard && draft.editing_id.is_none() {
        let wizard_steps = if draft.forward_type == PortForwardType::Dynamic {
            vec![
                (PfWizardStep::Type, "1. Type"),
                (PfWizardStep::Bind, "2. Bind"),
                (PfWizardStep::Host, "3. Host"),
                (PfWizardStep::Label, "4. Label"),
            ]
        } else {
            vec![
                (PfWizardStep::Type, "1. Type"),
                (PfWizardStep::Bind, "2. Bind"),
                (PfWizardStep::Host, "3. Host"),
                (PfWizardStep::Target, "4. Target"),
                (PfWizardStep::Label, "5. Label"),
            ]
        };

        let mut step_row = Row::new().spacing(4).align_y(Alignment::Center);
        for (st, lbl) in &wizard_steps {
            let active = draft.step == *st;
            step_row = step_row.push(
                button(
                    text(*lbl)
                        .size(11.0)
                        .font(if active { FONT_SEMIBOLD } else { FONT_MEDIUM })
                        .color(if active {
                            Color::WHITE
                        } else {
                            palette.fg_muted
                        }),
                )
                .padding([4, 8])
                .on_press(Message::PortForwardDraftWizardStep(*st))
                .style(move |_, _| button::Style {
                    background: Some(Background::Color(if active {
                        palette.primary_blue
                    } else {
                        palette.bg_input
                    })),
                    border: Border {
                        radius: 6.0.into(),
                        ..Border::default()
                    },
                    ..button::Style::default()
                }),
            );
        }
        body = body.push(step_row);

        let step_card: Element<'a, Message> = match draft.step {
            PfWizardStep::Type => {
                let kind_btn = |kind: PortForwardType, name: &'a str, desc: &'a str| {
                    let selected = draft.forward_type == kind;
                    button(
                        column![
                            text(name)
                                .size(13.5)
                                .font(FONT_SEMIBOLD)
                                .color(if selected { palette.accent } else { palette.fg }),
                            text(desc).size(12.0).color(palette.fg_muted),
                        ]
                        .spacing(3),
                    )
                    .width(Length::Fill)
                    .padding([10, 12])
                    .on_press(Message::PortForwardDraftType(kind))
                    .style(move |_, s| button::Style {
                        background: Some(Background::Color(if selected {
                            palette.selected
                        } else if matches!(s, button::Status::Hovered) {
                            palette.hover
                        } else {
                            palette.bg_input
                        })),
                        border: Border {
                            width: 1.0,
                            color: if selected {
                                palette.accent
                            } else {
                                palette.border
                            },
                            radius: 9.0.into(),
                        },
                        ..button::Style::default()
                    })
                };
                container(
                    column![
                        card_title("Select tunnel direction", palette),
                        kind_btn(
                            PortForwardType::Local,
                            "Local (-L)",
                            "Forward a local port to a remote destination through SSH.",
                        ),
                        kind_btn(
                            PortForwardType::Remote,
                            "Remote (-R)",
                            "Expose a local service on the remote SSH server.",
                        ),
                        kind_btn(
                            PortForwardType::Dynamic,
                            "Dynamic (-D)",
                            "Open a local SOCKS5 proxy routed through the SSH server.",
                        ),
                        row![
                            space::horizontal(),
                            primary_action_btn(
                                "Next",
                                palette,
                                Message::PortForwardDraftWizardStep(PfWizardStep::Bind),
                            ),
                        ],
                    ]
                    .spacing(10),
                )
                .padding([14, 16])
                .width(Length::Fill)
                .style(field_card_style(palette))
                .into()
            }
            PfWizardStep::Bind => container(
                column![
                    card_title("Bind port configuration", palette),
                    row![
                        container(modern_field(
                            bind_label,
                            false,
                            "127.0.0.1",
                            &draft.bind_address,
                            palette,
                            false,
                            Message::PortForwardDraftBindAddress,
                        ))
                        .width(Length::FillPortion(2)),
                        container(modern_field(
                            "Port",
                            true,
                            "5432",
                            &draft.bind_port,
                            palette,
                            false,
                            Message::PortForwardDraftBindPort,
                        ))
                        .width(Length::FillPortion(1)),
                    ]
                    .spacing(10),
                    row![
                        pill_btn(
                            None,
                            "Back",
                            palette.bg_input,
                            palette.hover,
                            palette.fg,
                            palette.border,
                            Message::PortForwardDraftWizardStep(PfWizardStep::Type),
                        ),
                        space::horizontal(),
                        pill_btn(
                            None,
                            "Next",
                            palette.primary_btn,
                            palette.primary_btn_hover,
                            Color::WHITE,
                            palette.primary_btn,
                            Message::PortForwardDraftWizardStep(PfWizardStep::Host),
                        ),
                    ],
                ]
                .spacing(12),
            )
            .padding([14, 16])
            .width(Length::Fill)
            .style(field_card_style(palette))
            .into(),
            PfWizardStep::Host => {
                let h_q = draft.host_search.trim().to_ascii_lowercase();
                let mut host_list = Column::new().spacing(6);
                for h in app
                    .hosts
                    .iter()
                    .filter(|h| h.vault_id == app.active_vault_id)
                    .filter(|h| {
                        h_q.is_empty()
                            || h.label.to_ascii_lowercase().contains(&h_q)
                            || h.address.to_ascii_lowercase().contains(&h_q)
                    })
                    .take(6)
                {
                    let selected = draft.host_id.as_deref() == Some(h.id.as_str());
                    host_list = host_list.push(
                        button(
                            row![
                                os_badge::view_os_badge(
                                    h.os_hint.as_deref(),
                                    &h.label,
                                    &h.address,
                                    &h.tags,
                                    palette,
                                    (28.0, 16.0, 7.0),
                                ),
                                column![
                                    text(&h.label)
                                        .size(13.0)
                                        .font(FONT_SEMIBOLD)
                                        .color(palette.fg),
                                    text(&h.address).size(11.5).color(palette.fg_muted),
                                ]
                                .spacing(1),
                            ]
                            .spacing(10)
                            .align_y(Alignment::Center),
                        )
                        .width(Length::Fill)
                        .padding([8, 10])
                        .on_press(Message::PortForwardDraftHost(Some(h.id.clone())))
                        .style(move |_, s| button::Style {
                            background: Some(Background::Color(if selected {
                                palette.selected
                            } else if matches!(s, button::Status::Hovered) {
                                palette.hover
                            } else {
                                palette.bg_input
                            })),
                            border: Border {
                                width: 1.0,
                                color: if selected {
                                    palette.accent
                                } else {
                                    palette.border
                                },
                                radius: 8.0.into(),
                            },
                            ..button::Style::default()
                        }),
                    );
                }
                let next_step = if draft.forward_type == PortForwardType::Dynamic {
                    PfWizardStep::Label
                } else {
                    PfWizardStep::Target
                };
                container(
                    column![
                        card_title("Select intermediate SSH host", palette),
                        modern_input_with_icon(
                            icons::SEARCH,
                            "Filter hosts…",
                            &draft.host_search,
                            palette,
                            false,
                            Message::PortForwardDraftHostSearch,
                        ),
                        host_list,
                        row![
                            pill_btn(
                                None,
                                "Back",
                                palette.bg_input,
                                palette.hover,
                                palette.fg,
                                palette.border,
                                Message::PortForwardDraftWizardStep(PfWizardStep::Bind),
                            ),
                            space::horizontal(),
                            pill_btn(
                                None,
                                "Next",
                                palette.primary_btn,
                                palette.primary_btn_hover,
                                Color::WHITE,
                                palette.primary_btn,
                                Message::PortForwardDraftWizardStep(next_step),
                            ),
                        ],
                    ]
                    .spacing(10),
                )
                .padding([14, 16])
                .width(Length::Fill)
                .style(field_card_style(palette))
                .into()
            }
            PfWizardStep::Target => container(
                column![
                    card_title("Destination target", palette),
                    row![
                        container(modern_field(
                            "Target host",
                            true,
                            "127.0.0.1",
                            &draft.target_host,
                            palette,
                            false,
                            Message::PortForwardDraftTargetHost,
                        ))
                        .width(Length::FillPortion(2)),
                        container(modern_field(
                            "Target port",
                            true,
                            "5432",
                            &draft.target_port,
                            palette,
                            false,
                            Message::PortForwardDraftTargetPort,
                        ))
                        .width(Length::FillPortion(1)),
                    ]
                    .spacing(10),
                    row![
                        pill_btn(
                            None,
                            "Back",
                            palette.bg_input,
                            palette.hover,
                            palette.fg,
                            palette.border,
                            Message::PortForwardDraftWizardStep(PfWizardStep::Host),
                        ),
                        space::horizontal(),
                        pill_btn(
                            None,
                            "Next",
                            palette.primary_btn,
                            palette.primary_btn_hover,
                            Color::WHITE,
                            palette.primary_btn,
                            Message::PortForwardDraftWizardStep(PfWizardStep::Label),
                        ),
                    ],
                ]
                .spacing(12),
            )
            .padding([14, 16])
            .width(Length::Fill)
            .style(field_card_style(palette))
            .into(),
            PfWizardStep::Label => container(
                column![
                    card_title("Rule label & startup", palette),
                    modern_field(
                        "Label",
                        true,
                        "Postgres Tunnel",
                        &draft.label,
                        palette,
                        false,
                        Message::PortForwardDraftLabel,
                    ),
                    toggle_row(
                        palette,
                        "Auto-start tunnel",
                        Some("Open automatically when vault loads"),
                        draft.auto_start,
                        Message::PortForwardDraftAutoStart,
                    ),
                ]
                .spacing(12),
            )
            .padding([14, 16])
            .width(Length::Fill)
            .style(field_card_style(palette))
            .into(),
        };

        body = body.push(step_card);
    } else {
        let type_pill = |kind: PortForwardType, label: &'static str| {
            let active = draft.forward_type == kind;
            pill_btn(
                None,
                label,
                if active {
                    palette.primary_btn
                } else {
                    palette.bg_input
                },
                palette.hover,
                if active { Color::WHITE } else { palette.fg },
                palette.border,
                Message::PortForwardDraftType(kind),
            )
        };

        let mut config_col = column![
            card_title("Tunnel configuration", palette),
            row![
                type_pill(PortForwardType::Local, "Local (-L)"),
                type_pill(PortForwardType::Remote, "Remote (-R)"),
                type_pill(PortForwardType::Dynamic, "Dynamic (-D)"),
            ]
            .spacing(8),
            modern_field(
                "Label",
                true,
                "Postgres Tunnel",
                &draft.label,
                palette,
                false,
                Message::PortForwardDraftLabel,
            ),
            modern_dropdown("SSH Host", host_opts, selected_host, palette, |opt| {
                Message::PortForwardDraftHost(opt.id)
            }),
            row![
                container(modern_field(
                    bind_label,
                    false,
                    "127.0.0.1",
                    &draft.bind_address,
                    palette,
                    false,
                    Message::PortForwardDraftBindAddress,
                ))
                .width(Length::FillPortion(2)),
                container(modern_field(
                    "Port",
                    true,
                    "5432",
                    &draft.bind_port,
                    palette,
                    false,
                    Message::PortForwardDraftBindPort,
                ))
                .width(Length::FillPortion(1)),
            ]
            .spacing(10),
        ]
        .spacing(12);

        if draft.forward_type != PortForwardType::Dynamic {
            config_col = config_col.push(
                row![
                    container(modern_field(
                        "Target host",
                        true,
                        "127.0.0.1",
                        &draft.target_host,
                        palette,
                        false,
                        Message::PortForwardDraftTargetHost,
                    ))
                    .width(Length::FillPortion(2)),
                    container(modern_field(
                        "Target port",
                        true,
                        "5432",
                        &draft.target_port,
                        palette,
                        false,
                        Message::PortForwardDraftTargetPort,
                    ))
                    .width(Length::FillPortion(1)),
                ]
                .spacing(10),
            );
        }

        config_col = config_col.push(toggle_row(
            palette,
            "Auto-start tunnel",
            Some("Start when vault opens"),
            draft.auto_start,
            Message::PortForwardDraftAutoStart,
        ));

        body = body.push(
            container(config_col)
                .padding([14, 16])
                .width(Length::Fill)
                .style(field_card_style(palette)),
        );
    }

    if let Some(err) = error_banner(draft.error.as_deref(), palette) {
        body = body.push(err);
    }

    let header_actions: Option<Element<'a, Message>> = if let Some(ref id) = draft.editing_id {
        let items = vec![
            ContextMenuItem {
                label: "Duplicate".to_string(),
                icon: Some(icons::COPY),
                danger: false,
                divider_before: false,
                action: Box::new(Message::DuplicatePortForward(id.clone())),
            },
            ContextMenuItem {
                label: "Remove".to_string(),
                icon: Some(icons::TRASH),
                danger: true,
                divider_before: true,
                action: Box::new(Message::PromptRemovePortForward(id.clone())),
            },
        ];
        Some(toolbar_icon_btn(
            icons::MORE_HORIZONTAL,
            false,
            palette,
            Message::OpenContextMenu(items),
        ))
    } else {
        Some(
            button(
                text(if draft.is_wizard {
                    "Direct Form"
                } else {
                    "Wizard"
                })
                .size(12.0)
                .font(FONT_SEMIBOLD)
                .color(palette.accent),
            )
            .padding([4, 8])
            .on_press(Message::PortForwardDraftToggleWizard(!draft.is_wizard))
            .style(move |_, _| button::Style {
                background: None,
                ..button::Style::default()
            })
            .into(),
        )
    };

    let footer = primary_action_btn(
        if draft.editing_id.is_some() {
            "Save forwarding"
        } else {
            "Create forwarding"
        },
        palette,
        Message::SavePortForwardDraft,
    );

    drawer_shell_ex(
        title,
        Some(view_vault_switcher_panel(app, palette)),
        header_actions,
        PF_DRAWER_WIDTH,
        palette,
        body.into(),
        footer,
    )
}

pub fn view_serial_drawer<'a>(palette: Palette, draft: &'a SerialDraft) -> Element<'a, Message> {
    let port_opts: Vec<SelectOption> = draft
        .ports
        .iter()
        .map(|p| SelectOption {
            id: Some(p.path.clone()),
            label: if p.label.is_empty() {
                p.path.clone()
            } else {
                format!("{} ({})", p.path, p.label)
            },
        })
        .collect();
    let selected_port = port_opts
        .iter()
        .find(|o| o.id.as_deref() == Some(draft.path.as_str()))
        .cloned()
        .or_else(|| port_opts.first().cloned());

    let baud_opts: Vec<BaudOption> = SERIAL_BAUD_RATES
        .iter()
        .map(|rate| BaudOption { rate })
        .collect();
    let selected_baud = baud_opts
        .iter()
        .find(|b| b.rate == draft.baud_rate)
        .copied()
        .or(Some(BaudOption { rate: "115200" }));

    let mut device_col = Column::new()
        .spacing(12)
        .push(card_title("Serial Port", palette));
    if !port_opts.is_empty() {
        device_col = device_col.push(modern_dropdown(
            "Detected ports",
            port_opts,
            selected_port,
            palette,
            |opt| {
                if let Some(p) = opt.id {
                    Message::SerialDraftPortSelected(p)
                } else {
                    Message::RefreshSerialPorts
                }
            },
        ));
    }
    device_col = device_col.push(
        column![
            text("Device path")
                .size(12.0)
                .font(FONT_MEDIUM)
                .color(palette.fg_muted),
            modern_input_with_icon(
                icons::USB,
                "/dev/ttyUSB0 or COM3",
                &draft.path,
                palette,
                false,
                Message::SerialDraftPath,
            ),
        ]
        .spacing(5),
    );
    let device_card = container(device_col)
        .padding([14, 16])
        .width(Length::Fill)
        .style(field_card_style(palette));

    let params_card = container(
        column![
            card_title("Parameters", palette),
            modern_dropdown("Baud rate", baud_opts, selected_baud, palette, |opt| {
                Message::SerialDraftBaudRate(opt.rate.to_string())
            }),
            modern_dropdown(
                "Data bits",
                SerialDataBits::ALL.to_vec(),
                Some(draft.data_bits),
                palette,
                Message::SerialDraftDataBits,
            ),
            modern_dropdown(
                "Stop bits",
                SerialStopBits::ALL.to_vec(),
                Some(draft.stop_bits),
                palette,
                Message::SerialDraftStopBits,
            ),
            modern_dropdown(
                "Parity",
                SerialParity::ALL.to_vec(),
                Some(draft.parity),
                palette,
                Message::SerialDraftParity,
            ),
            modern_dropdown(
                "Flow control",
                SerialFlowControl::ALL.to_vec(),
                Some(draft.flow_control),
                palette,
                Message::SerialDraftFlowControl,
            ),
        ]
        .spacing(12),
    )
    .padding([14, 16])
    .width(Length::Fill)
    .style(field_card_style(palette));

    let mut body = Column::new()
        .spacing(12)
        .padding([12, 16])
        .push(device_card)
        .push(params_card);
    if let Some(err) = error_banner(draft.error.as_deref(), palette) {
        body = body.push(err);
    }

    let header_actions = container(toolbar_icon_btn(
        icons::REFRESH,
        false,
        palette,
        Message::RefreshSerialPorts,
    ));

    let footer = primary_action_btn("Connect", palette, Message::ConnectSerialDraft);

    drawer_shell_ex(
        "Serial connection",
        None,
        Some(header_actions.into()),
        DRAWER_WIDTH,
        palette,
        body.into(),
        footer,
    )
}

pub fn view_browser_profile_drawer<'a>(
    palette: Palette,
    draft: &'a BrowserProfileDraft,
) -> Element<'a, Message> {
    let title = if draft.editing_id.is_some() {
        "Browser Profile"
    } else if draft.attach_tab_id.is_some() {
        "Save Session as Browser Profile"
    } else {
        "New Browser Profile"
    };

    let general_card = container(
        column![
            card_title("General", palette),
            column![
                text("Profile Name")
                    .size(12.0)
                    .font(FONT_MEDIUM)
                    .color(palette.fg_muted),
                modern_input_with_icon(
                    icons::GLOBE,
                    "Facebook — Work account",
                    &draft.label,
                    palette,
                    false,
                    Message::BrowserProfileLabelChanged,
                ),
            ]
            .spacing(5),
            column![
                text("Start URL (optional)")
                    .size(12.0)
                    .font(FONT_MEDIUM)
                    .color(palette.fg_muted),
                modern_input_with_icon(
                    icons::LINK,
                    "https://facebook.com or http://127.0.0.1:8080",
                    &draft.url,
                    palette,
                    false,
                    Message::BrowserProfileUrlChanged,
                ),
            ]
            .spacing(5),
            column![
                text("Tags (comma separated)")
                    .size(12.0)
                    .font(FONT_MEDIUM)
                    .color(palette.fg_muted),
                modern_input_with_icon(
                    icons::TAG,
                    "social, admin, prod",
                    &draft.tags_input,
                    palette,
                    false,
                    Message::BrowserProfileTagsChanged,
                ),
            ]
            .spacing(5),
        ]
        .spacing(12),
    )
    .padding([14, 16])
    .width(Length::Fill)
    .style(field_card_style(palette));

    let security_card = container(
        column![
            card_title("Session & Security", palette),
            toggle_row(
                palette,
                "Ignore Self-Signed TLS Errors",
                Some("Accept self-signed certificates for homelab or local panels."),
                draft.ignore_tls_errors,
                Message::BrowserProfileIgnoreTlsChanged,
            ),
            row![
                icons::icon(icons::SHIELD_CHECK, 14.0, palette.ok),
                text("Cookies, cache & logins stay saved on disk separately from other browser profiles.")
                    .size(11.5)
                    .color(palette.fg_muted),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ]
        .spacing(10),
    )
    .padding([14, 16])
    .width(Length::Fill)
    .style(field_card_style(palette));

    let mut body = Column::new()
        .spacing(12)
        .padding([12, 16])
        .push(general_card)
        .push(security_card);
    if let Some(err) = error_banner(draft.error.as_deref(), palette) {
        body = body.push(err);
    }

    let header_actions = draft.editing_id.as_ref().map(|id| {
        let items = vec![
            ContextMenuItem {
                label: "Open in Browser Tab".to_string(),
                icon: Some(icons::GLOBE),
                danger: false,
                divider_before: false,
                action: Box::new(Message::OpenBrowserProfile(id.clone())),
            },
            ContextMenuItem {
                label: "Clear Cookies & Cache".to_string(),
                icon: Some(icons::REFRESH),
                danger: true,
                divider_before: true,
                action: Box::new(Message::ClearBrowserProfileData(id.clone())),
            },
            ContextMenuItem {
                label: "Delete Profile".to_string(),
                icon: Some(icons::TRASH),
                danger: true,
                divider_before: false,
                action: Box::new(Message::DeleteBrowserProfile(id.clone())),
            },
        ];
        toolbar_icon_btn(
            icons::MORE_HORIZONTAL,
            false,
            palette,
            Message::OpenContextMenu(items),
        )
    });

    let save_only_btn = button(
        container(
            text("Save")
                .size(13.5)
                .font(FONT_SEMIBOLD)
                .color(palette.fg),
        )
        .width(Length::Fill)
        .height(Length::Fixed(40.0))
        .center_x(Length::Fill)
        .center_y(Length::Fixed(40.0)),
    )
    .width(Length::Fill)
    .padding(0)
    .on_press(Message::SaveBrowserProfile { open_after: false })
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
            radius: 10.0.into(),
        },
        ..button::Style::default()
    });

    let footer = column![
        primary_action_btn(
            "Save & Open",
            palette,
            Message::SaveBrowserProfile { open_after: true },
        ),
        save_only_btn,
    ]
    .spacing(8)
    .width(Length::Fill)
    .into();

    drawer_shell_ex(
        title,
        None,
        header_actions,
        DRAWER_WIDTH,
        palette,
        body.into(),
        footer,
    )
}
