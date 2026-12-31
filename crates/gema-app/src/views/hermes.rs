//! Hermes Agent dashboard, session manager, skills grid, and quick CLI/TUI launcher.

use std::time::{SystemTime, UNIX_EPOCH};

use gema_ai::hermes::{hermes_install, HermesLaunchMode, HermesSession};
use iced::widget::{button, column, container, row, space, text, Column, Row};
use iced::{Alignment, Background, Border, Color, Element, Font, Length};

use crate::fit_text::fit_text;
use crate::frames::ends_row;
use crate::icons;
use crate::state::{GemaApp, HermesTab, Message};
use crate::theme::Palette;
use crate::views::{
    card_style, centered_icon, clipped_col, h_divider, modern_scrollable, pill_btn,
    responsive_grid, screen_toolbar, search_input_box, segmented_control, toolbar_icon_btn,
    transparent_btn, FONT_BOLD, FONT_MEDIUM, FONT_SEMIBOLD, SIDEBAR_WIDTH,
};

pub fn view_hermes_screen<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let installed = app.hermes.is_installed();
    let status = app.hermes.status.as_ref();

    let pill_color = if installed {
        Color::from_rgb8(0x10, 0xb9, 0x81)
    } else {
        palette.fg_muted
    };
    let pill_label = match status {
        Some(st) if st.installed => st.version.as_deref().unwrap_or("Installed"),
        Some(_) => "Not Installed",
        None if app.hermes.loading => "Checking…",
        None => "Unknown",
    };

    let status_pill = container(
        row![
            container(space::horizontal())
                .width(Length::Fixed(6.0))
                .height(Length::Fixed(6.0))
                .style(move |_| container::Style {
                    background: Some(Background::Color(pill_color)),
                    border: Border {
                        radius: 3.0.into(),
                        ..Border::default()
                    },
                    ..container::Style::default()
                }),
            text(pill_label)
                .size(11.0)
                .font(FONT_BOLD)
                .color(pill_color),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .height(Length::Fixed(22.0))
    .padding([0, 8])
    .align_y(Alignment::Center)
    .style(move |_| container::Style {
        background: Some(Background::Color(if installed {
            Color::from_rgba(0.06, 0.72, 0.51, 0.12)
        } else {
            palette.bg_input
        })),
        border: Border {
            color: if installed {
                Color::from_rgba(0.06, 0.72, 0.51, 0.30)
            } else {
                palette.border
            },
            width: 1.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    });

    let sessions_label = format!("Sessions ({})", app.hermes.sessions.len());
    let skills_label = format!("Skills ({})", app.hermes.skills.len());
    let tabs = segmented_control(
        palette,
        vec![
            (
                "Overview".to_string(),
                None,
                app.hermes.active_tab == HermesTab::Overview,
                Message::HermesTabChanged(HermesTab::Overview),
            ),
            (
                sessions_label,
                None,
                app.hermes.active_tab == HermesTab::Sessions,
                Message::HermesTabChanged(HermesTab::Sessions),
            ),
            (
                skills_label,
                None,
                app.hermes.active_tab == HermesTab::Skills,
                Message::HermesTabChanged(HermesTab::Skills),
            ),
        ],
    );

    let compact_launch =
        |label: &'static str, primary: bool, mode: HermesLaunchMode| -> Element<'a, Message> {
            button(
                container(
                    row![
                        icons::icon(
                            icons::TERMINAL_PROMPT,
                            12.5,
                            if primary { Color::WHITE } else { palette.fg },
                        ),
                        text(label).size(11.5).font(FONT_BOLD).color(if primary {
                            Color::WHITE
                        } else {
                            palette.fg
                        }),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .height(Length::Fill)
                .align_y(Alignment::Center),
            )
            .height(Length::Fixed(28.0))
            .padding([0, 10])
            .on_press(Message::HermesLaunch(mode, None, None))
            .style(move |_, status| button::Style {
                background: Some(Background::Color(if primary {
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
                    color: if primary {
                        Color::TRANSPARENT
                    } else {
                        palette.border
                    },
                    width: 1.0,
                    radius: 7.0.into(),
                },
                ..button::Style::default()
            })
            .into()
        };

    let mut right_actions =
        Row::new()
            .spacing(8)
            .align_y(Alignment::Center)
            .push(toolbar_icon_btn(
                icons::REFRESH,
                app.hermes.loading,
                palette,
                Message::HermesRefresh,
            ));
    if installed {
        right_actions = right_actions
            .push(compact_launch("Launch TUI", true, HermesLaunchMode::Tui))
            .push(compact_launch("Launch CLI", false, HermesLaunchMode::Cli));
    }

    let toolbar = screen_toolbar(
        palette,
        ends_row(
            row![
                icons::icon(icons::BOT, 19.0, palette.accent),
                text("Hermes Agent")
                    .size(15.5)
                    .font(FONT_BOLD)
                    .color(palette.fg),
                status_pill,
                tabs,
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            row![right_actions,].spacing(8).align_y(Alignment::Center),
            8.0,
        ),
    );

    let body: Element<'a, Message> = if !installed && !app.hermes.loading {
        let install = hermes_install(cfg!(windows));
        let empty_card = container(
            column![
                icons::icon(icons::BOT, 44.0, palette.fg_muted),
                text("Hermes Agent is not installed")
                    .size(15.0)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg),
                text("Install Hermes Agent to launch its interactive TUI/CLI, browse conversation lineage, and inspect installed skills.")
                    .size(13.0)
                    .align_x(Alignment::Center)
                    .color(palette.fg_muted),
                text(install.hint)
                    .size(13.0)
                    .align_x(Alignment::Center)
                    .color(palette.fg_muted),
                container(
                    text(install.command)
                        .size(12.5)
                        .font(Font::MONOSPACE)
                        .color(palette.fg),
                )
                .padding([10, 18])
                .style(move |_| container::Style {
                    background: Some(Background::Color(palette.bg_input)),
                    border: Border {
                        color: palette.border,
                        width: 1.0,
                        radius: 8.0.into(),
                    },
                    ..container::Style::default()
                }),
                pill_btn(
                    Some(icons::REFRESH),
                    "Check Again",
                    palette.primary_btn,
                    palette.primary_btn_hover,
                    Color::WHITE,
                    Color::TRANSPARENT,
                    Message::HermesRefresh,
                ),
            ]
            .spacing(12)
            .width(Length::Fill)
            .align_x(Alignment::Center),
        )
        .padding([48, 24])
        .width(Length::Fill)
        .style(card_style(palette));

        modern_scrollable(container(empty_card).padding([32, 20]), palette)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    } else if !installed && app.hermes.loading {
        container(
            text("Checking Hermes Agent status…")
                .size(13.5)
                .color(palette.fg_muted),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .into()
    } else {
        match app.hermes.active_tab {
            HermesTab::Overview => view_overview_tab(app, palette),
            HermesTab::Sessions => view_sessions_tab(app, palette),
            HermesTab::Skills => view_skills_tab(app, palette),
        }
    };

    column![toolbar, h_divider(palette.border), body]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn view_overview_tab<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let avail_w = (app.content_width() - SIDEBAR_WIDTH - 40.0).max(260.0);

    let action_card = |icon_bytes: &'static [u8],
                       accent: Color,
                       title: &'static str,
                       desc: &'static str,
                       cta: &'static str,
                       primary_cta: bool,
                       mode: HermesLaunchMode|
     -> Element<'a, Message> {
        let tinted_bg = Color::from_rgba(accent.r, accent.g, accent.b, 0.12);
        let badge = container(icons::icon(icon_bytes, 22.0, accent))
            .width(Length::Fixed(40.0))
            .height(Length::Fixed(40.0))
            .center_x(Length::Fixed(40.0))
            .center_y(Length::Fixed(40.0))
            .style(move |_| container::Style {
                background: Some(Background::Color(tinted_bg)),
                border: Border {
                    radius: 10.0.into(),
                    ..Border::default()
                },
                ..container::Style::default()
            });

        let cta_btn = button(
            text(cta)
                .size(12.0)
                .font(FONT_SEMIBOLD)
                .color(if primary_cta {
                    Color::WHITE
                } else {
                    palette.fg
                }),
        )
        .padding([6, 12])
        .on_press(Message::HermesLaunch(mode, None, None))
        .style(move |_, status| button::Style {
            background: Some(Background::Color(if primary_cta {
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
                color: if primary_cta {
                    Color::TRANSPARENT
                } else {
                    palette.border
                },
                width: 1.0,
                radius: 7.0.into(),
            },
            ..button::Style::default()
        });

        container(
            column![
                badge,
                text(title).size(14.5).font(FONT_SEMIBOLD).color(palette.fg),
                text(desc).size(12.5).color(palette.fg_muted),
                space::vertical().height(Length::Fill),
                cta_btn,
            ]
            .spacing(8),
        )
        .padding(16)
        .height(Length::Fixed(196.0))
        .width(Length::Fill)
        .style(card_style(palette))
        .into()
    };

    let launcher_cards = vec![
        action_card(
            icons::TERMINAL_PROMPT,
            Color::from_rgb8(0x3b, 0x82, 0xf6),
            "Hermes TUI",
            "Interactive modern Terminal UI with live streaming and tool calls",
            "Open TUI",
            true,
            HermesLaunchMode::Tui,
        ),
        action_card(
            icons::TERMINAL_PROMPT,
            Color::from_rgb8(0x10, 0xb9, 0x81),
            "Hermes CLI",
            "Classic REPL session for quick commands and scripts",
            "Open CLI",
            false,
            HermesLaunchMode::Cli,
        ),
        action_card(
            icons::PLAY,
            Color::from_rgb8(0xf5, 0x9e, 0x0b),
            "Resume Recent",
            "Continue your most recent active conversation lineage",
            "Resume Recent",
            false,
            HermesLaunchMode::Continue,
        ),
        action_card(
            icons::SPARKLES,
            Color::from_rgb8(0x8b, 0x5c, 0xf6),
            "Safe Console",
            "Interactive administrative console with command confirmation",
            "Safe Console",
            false,
            HermesLaunchMode::Console,
        ),
        action_card(
            icons::ACTIVITY,
            Color::from_rgb8(0xec, 0x48, 0x99),
            "Hermes Doctor",
            "Verify Python/binary dependencies, models, and credentials",
            "Run Diagnostics",
            false,
            HermesLaunchMode::Doctor,
        ),
        action_card(
            icons::WRENCH,
            Color::from_rgb8(0x0e, 0xa5, 0xe9),
            "Setup Wizard",
            "Configure default model, providers, and gateway fallbacks",
            "Run Setup",
            false,
            HermesLaunchMode::Setup,
        ),
    ];

    let launcher_grid = responsive_grid(avail_w, 250.0, 12.0, launcher_cards);

    let st = app.hermes.status.as_ref();
    let gw_running = st.is_some_and(|s| s.gateway_running);
    let gw_val = match st {
        Some(s) if s.gateway_running => format!("Running (PID {})", s.gateway_pid.unwrap_or(0)),
        _ => "Stopped".to_string(),
    };
    let gw_col = if gw_running {
        Color::from_rgb8(0x10, 0xb9, 0x81)
    } else {
        palette.fg_muted
    };

    let status_card = |icon_bytes: &'static [u8],
                       title: &'static str,
                       val_row: Element<'a, Message>,
                       sub: String|
     -> Element<'a, Message> {
        container(
            column![
                row![
                    icons::icon(icon_bytes, 14.0, palette.fg_muted),
                    text(title)
                        .size(11.5)
                        .font(FONT_MEDIUM)
                        .color(palette.fg_muted),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
                val_row,
                text(sub).size(11.5).color(palette.fg_muted),
            ]
            .spacing(4),
        )
        .padding(14)
        .width(Length::FillPortion(1))
        .clip(true)
        .style(card_style(palette))
        .into()
    };

    let stats_row = row![
        status_card(
            icons::CPU,
            "Active Model",
            text(
                st.and_then(|s| s.model.clone())
                    .unwrap_or_else(|| "hermes (default)".to_string()),
            )
            .size(15.0)
            .font(FONT_SEMIBOLD)
            .color(palette.fg)
            .into(),
            st.and_then(|s| s.provider.clone())
                .unwrap_or_else(|| "default provider".to_string()),
        ),
        status_card(
            icons::ACTIVITY,
            "Gateway Service",
            row![
                icons::icon(
                    if gw_running {
                        icons::CHECK_CIRCLE
                    } else {
                        icons::X_CIRCLE
                    },
                    16.0,
                    gw_col,
                ),
                text(gw_val).size(15.0).font(FONT_SEMIBOLD).color(gw_col),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .into(),
            "Messaging & background hooks".to_string(),
        ),
        status_card(
            icons::HISTORY,
            "Sessions Recorded",
            text(app.hermes.sessions.len().to_string())
                .size(15.0)
                .font(FONT_SEMIBOLD)
                .color(palette.fg)
                .into(),
            format!(
                "{} active un-ended session(s)",
                st.map_or(0, |s| s.active_sessions_count)
            ),
        ),
        status_card(
            icons::SPARKLES,
            "Installed Skills",
            text(app.hermes.skills.len().to_string())
                .size(15.0)
                .font(FONT_SEMIBOLD)
                .color(palette.fg)
                .into(),
            "Tool calling & automation packs".to_string(),
        ),
    ]
    .spacing(12)
    .width(Length::Fill);

    let mut page = Column::new()
        .spacing(14)
        .padding([12, 20])
        .push(
            text("Quick Actions")
                .size(14.0)
                .font(FONT_SEMIBOLD)
                .color(palette.fg),
        )
        .push(launcher_grid)
        .push(
            text("System & Model Status")
                .size(14.0)
                .font(FONT_SEMIBOLD)
                .color(palette.fg),
        )
        .push(stats_row);

    if !app.hermes.sessions.is_empty() {
        let mut recent_col = Column::new().spacing(5);
        for sess in app.hermes.sessions.iter().take(6) {
            recent_col = recent_col.push(view_session_row(sess, palette));
        }

        page = page
            .push(
                row![
                    text("Recent Conversations")
                        .size(14.0)
                        .font(FONT_SEMIBOLD)
                        .color(palette.fg),
                    space::horizontal(),
                    button(
                        text(format!("View all {} sessions →", app.hermes.sessions.len()))
                            .size(12.5)
                            .font(FONT_MEDIUM)
                            .color(palette.accent),
                    )
                    .padding([4, 8])
                    .on_press(Message::HermesTabChanged(HermesTab::Sessions))
                    .style(transparent_btn(palette)),
                ]
                .align_y(Alignment::Center),
            )
            .push(recent_col);
    }

    modern_scrollable(page, palette)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn view_sessions_tab<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let filtered = app.hermes.filtered_sessions();

    let filter_bar = row![
        search_input_box(
            "Search past Hermes sessions by title, ID, or model…",
            &app.hermes.search,
            460.0,
            palette,
            Message::HermesSearchChanged,
        ),
        space::horizontal(),
        text(format!(
            "Showing {} of {} sessions",
            filtered.len(),
            app.hermes.sessions.len()
        ))
        .size(12.0)
        .color(palette.fg_muted),
    ]
    .align_y(Alignment::Center);

    let mut list = Column::new().spacing(5);
    if filtered.is_empty() {
        list = list.push(
            container(
                text("No matching Hermes sessions found")
                    .size(13.0)
                    .color(palette.fg_muted),
            )
            .padding([36, 0])
            .width(Length::Fill)
            .center_x(Length::Fill),
        );
    } else {
        for sess in filtered {
            list = list.push(view_session_row(sess, palette));
        }
    }

    modern_scrollable(
        column![filter_bar, list]
            .spacing(12)
            .padding([12, 20])
            .width(Length::Fill),
        palette,
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

fn view_skills_tab<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let avail_w = (app.content_width() - SIDEBAR_WIDTH - 40.0).max(240.0);
    let violet = Color::from_rgb8(0x8b, 0x5c, 0xf6);

    let grid_el: Element<'a, Message> = if app.hermes.skills.is_empty() {
        text("No Hermes skill directories found under ~/.hermes/skills.")
            .size(13.0)
            .color(palette.fg_muted)
            .into()
    } else {
        let cards: Vec<Element<'a, Message>> = app
            .hermes
            .skills
            .iter()
            .map(|skill| {
                container(
                    row![
                        icons::icon(icons::SPARKLES, 16.0, violet),
                        fit_text(skill)
                            .size(13.0)
                            .font(Font::MONOSPACE)
                            .color(palette.fg),
                    ]
                    .spacing(9)
                    .align_y(Alignment::Center)
                    .width(Length::Fill),
                )
                .padding([10, 14])
                .width(Length::Fill)
                .clip(true)
                .style(move |_| container::Style {
                    background: Some(Background::Color(palette.bg_elev)),
                    border: Border {
                        color: palette.border,
                        width: 1.0,
                        radius: 8.0.into(),
                    },
                    ..container::Style::default()
                })
                .into()
            })
            .collect();
        responsive_grid(avail_w, 200.0, 10.0, cards)
    };

    modern_scrollable(
        column![
            text(format!(
                "Installed Hermes Skills ({})",
                app.hermes.skills.len()
            ))
            .size(14.0)
            .font(FONT_SEMIBOLD)
            .color(palette.fg),
            text("Capabilities and toolsets available in your Hermes environment.")
                .size(12.5)
                .color(palette.fg_muted),
            grid_el,
        ]
        .spacing(10)
        .padding([12, 20]),
        palette,
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

fn format_relative_time(started_at: f64) -> String {
    if started_at <= 0.0 {
        return "Unknown".to_string();
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(started_at);
    let diff = (now - started_at).max(0.0) as u64;
    if diff < 60 {
        "Just now".to_string()
    } else if diff < 3600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86_400 {
        format!("{}h ago", diff / 3600)
    } else if diff < 172_800 {
        "Yesterday".to_string()
    } else {
        format!("{}d ago", diff / 86_400)
    }
}

fn view_session_row<'a>(sess: &'a HermesSession, palette: Palette) -> Element<'a, Message> {
    let mut top = Row::new().spacing(8).align_y(Alignment::Center).push(
        text(&sess.title)
            .size(13.0)
            .font(FONT_SEMIBOLD)
            .color(palette.fg)
            .wrapping(text::Wrapping::None),
    );

    if let Some(ref model) = sess.model {
        top = top.push(
            container(
                text(model)
                    .size(10.5)
                    .font(FONT_MEDIUM)
                    .color(palette.fg_muted),
            )
            .height(Length::Fixed(18.0))
            .padding([0, 6])
            .align_y(Alignment::Center)
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.bg_input)),
                border: Border {
                    color: palette.border,
                    width: 1.0,
                    radius: 4.0.into(),
                },
                ..container::Style::default()
            }),
        );
    }

    let rel_time = format_relative_time(sess.started_at);
    top = top
        .push(space::horizontal())
        .push(
            row![
                icons::icon(icons::CLOCK, 11.0, palette.fg_muted),
                text(rel_time).size(11.0).color(palette.fg_muted),
            ]
            .spacing(4)
            .align_y(Alignment::Center),
        )
        .push(
            button(
                text("Resume")
                    .size(11.0)
                    .font(FONT_SEMIBOLD)
                    .color(palette.accent),
            )
            .padding([2, 8])
            .on_press(Message::HermesLaunch(
                HermesLaunchMode::Resume,
                Some(sess.id.clone()),
                Some(sess.title.clone()),
            ))
            .style(transparent_btn(palette)),
        )
        .push(
            button(centered_icon(icons::TRASH, 13.0, palette.fg_muted))
                .width(Length::Fixed(26.0))
                .height(Length::Fixed(26.0))
                .padding(0)
                .on_press(Message::HermesDeleteSession(sess.id.clone()))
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
                }),
        );

    let mut meta = Row::new()
        .spacing(6)
        .align_y(Alignment::Center)
        .push(
            button(
                text(&sess.id)
                    .size(11.0)
                    .font(Font::MONOSPACE)
                    .color(palette.fg_muted),
            )
            .padding([0, 2])
            .on_press(Message::HermesCopySessionId(sess.id.clone()))
            .style(transparent_btn(palette)),
        )
        .push(text("•").size(11.0).color(palette.fg_muted))
        .push(
            text(format!("{} msgs", sess.message_count))
                .size(11.0)
                .color(palette.fg_muted),
        );
    if sess.tool_call_count > 0 {
        meta = meta
            .push(text("•").size(11.0).color(palette.fg_muted))
            .push(
                text(format!("{} tools", sess.tool_call_count))
                    .size(11.0)
                    .color(palette.fg_muted),
            );
    }
    if let Some(ref cwd) = sess.cwd {
        meta = meta
            .push(text("•").size(11.0).color(palette.fg_muted))
            .push(text(cwd).size(11.0).color(palette.fg_muted));
    }

    button(clipped_col(
        column![top, meta].spacing(3).width(Length::Fill),
    ))
    .width(Length::Fill)
    .padding([8, 14])
    .on_press(Message::HermesSessionRowClick(
        sess.id.clone(),
        sess.title.clone(),
    ))
    .style(move |_, status| button::Style {
        background: Some(Background::Color(
            if matches!(status, button::Status::Hovered) {
                palette.hover
            } else {
                palette.bg_elev
            },
        )),
        border: Border {
            color: palette.border,
            width: 1.0,
            radius: 8.0.into(),
        },
        ..button::Style::default()
    })
    .into()
}
