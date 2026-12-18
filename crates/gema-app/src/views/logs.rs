//! Session Logs screen & single-header Log Viewer matching Lintas Terminal.

use chrono::{DateTime, Local};
use gema_core::domain::SessionLogType;
use iced::widget::{
    button, column, container, mouse_area, rich_text, row, space, span, text, Column, Row,
};
use iced::{Alignment, Background, Border, Color, Element, Font, Length};

use crate::icons;
use crate::os_badge;
use crate::state::{format_byte_count, GemaApp, LogViewMode, Message};
use crate::theme::{resolve_cell_color_with_theme, resolve_terminal_theme, Palette};
use crate::views::{
    clipped_col, ghost_btn, h_divider, modern_scrollable, screen_toolbar, search_input_box,
    segmented_control, toolbar_icon_btn, truncate_ellipsis, FONT_BOLD, FONT_MEDIUM, FONT_SEMIBOLD,
};

fn format_log_date(iso: &str) -> String {
    if let Ok(dt) = DateTime::parse_from_rfc3339(iso) {
        dt.with_timezone(&Local).format("%b %d, %Y").to_string()
    } else if iso.len() >= 10 {
        iso[..10].to_string()
    } else {
        iso.to_string()
    }
}

fn format_log_time_range(start_iso: &str, end_iso: Option<&str>) -> (String, bool) {
    let Ok(start) = DateTime::parse_from_rfc3339(start_iso) else {
        return (start_iso.to_string(), end_iso.is_none());
    };
    let start_local = start.with_timezone(&Local);
    let start_str = start_local.format("%H:%M").to_string();
    let Some(end_raw) = end_iso else {
        return (format!("{start_str} - Active"), true);
    };
    let Ok(end) = DateTime::parse_from_rfc3339(end_raw) else {
        return (start_str, false);
    };
    let end_local = end.with_timezone(&Local);
    let end_str = end_local.format("%H:%M").to_string();
    let days = (end_local.date_naive() - start_local.date_naive()).num_days();
    if days > 0 {
        (format!("{start_str} - {end_str} (+{days}d)"), false)
    } else {
        (format!("{start_str} - {end_str}"), false)
    }
}

fn format_duration_text(start_iso: &str, end_iso: Option<&str>) -> String {
    let (Ok(start), Some(Ok(end))) = (
        DateTime::parse_from_rfc3339(start_iso),
        end_iso.map(DateTime::parse_from_rfc3339),
    ) else {
        return "Active".to_string();
    };
    let secs = (end.signed_duration_since(start)).num_seconds().max(0);
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    }
}

fn protocol_badge_colors(proto: SessionLogType, palette: Palette) -> (Color, Color) {
    match proto {
        SessionLogType::Ssh => (palette.selected, palette.accent),
        SessionLogType::Local => (
            Color::from_rgba(0.66, 0.33, 0.97, 0.14),
            Color::from_rgb8(0xa8, 0x55, 0xf7),
        ),
        SessionLogType::Telnet => (Color::from_rgba(0.96, 0.62, 0.04, 0.14), palette.warn),
        SessionLogType::Serial => (Color::from_rgba(0.13, 0.77, 0.37, 0.14), palette.ok),
        SessionLogType::Mosh => (
            Color::from_rgba(0.02, 0.71, 0.83, 0.14),
            Color::from_rgb8(0x22, 0xd3, 0xee),
        ),
    }
}

pub fn view_logs_screen<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let filtered = app.visible_session_logs();

    let clear_btn: Element<'a, Message> = if app.logs_ui.confirm_clear {
        button(
            container(
                row![
                    icons::icon(icons::TRASH, 15.0, Color::WHITE),
                    text("Confirm Clear All Logs?")
                        .size(12.5)
                        .font(FONT_SEMIBOLD)
                        .color(Color::WHITE),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .height(Length::Fill)
            .align_y(Alignment::Center),
        )
        .height(Length::Fixed(32.0))
        .padding([0, 12])
        .on_press(Message::LogsClearUnsaved)
        .style(move |_, _| button::Style {
            background: Some(Background::Color(palette.danger)),
            text_color: Color::WHITE,
            border: Border {
                radius: 7.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        })
        .into()
    } else if app.session_logs.is_empty() {
        container(
            row![
                icons::icon(icons::TRASH, 15.0, palette.fg_muted),
                text("Clear History").size(12.5).color(palette.fg_muted),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .height(Length::Fixed(32.0))
        .padding([0, 12])
        .align_y(Alignment::Center)
        .into()
    } else {
        ghost_btn(
            Some(icons::TRASH),
            "Clear History",
            palette,
            Message::LogsArmClear,
        )
    };

    let proto_seg = segmented_control(
        palette,
        vec![
            (
                "ALL",
                None,
                app.logs_ui.protocol_filter.is_none(),
                Message::LogsProtocolFilterChanged(None),
            ),
            (
                "SSH",
                None,
                app.logs_ui.protocol_filter == Some(SessionLogType::Ssh),
                Message::LogsProtocolFilterChanged(Some(SessionLogType::Ssh)),
            ),
            (
                "LOCAL",
                None,
                app.logs_ui.protocol_filter == Some(SessionLogType::Local),
                Message::LogsProtocolFilterChanged(Some(SessionLogType::Local)),
            ),
            (
                "TELNET",
                None,
                app.logs_ui.protocol_filter == Some(SessionLogType::Telnet),
                Message::LogsProtocolFilterChanged(Some(SessionLogType::Telnet)),
            ),
            (
                "SERIAL",
                None,
                app.logs_ui.protocol_filter == Some(SessionLogType::Serial),
                Message::LogsProtocolFilterChanged(Some(SessionLogType::Serial)),
            ),
            (
                "MOSH",
                None,
                app.logs_ui.protocol_filter == Some(SessionLogType::Mosh),
                Message::LogsProtocolFilterChanged(Some(SessionLogType::Mosh)),
            ),
        ],
    );

    let toolbar = screen_toolbar(
        palette,
        row![
            clear_btn,
            proto_seg,
            space::horizontal(),
            search_input_box(
                "Filter session logs...",
                &app.logs_ui.search,
                220.0,
                palette,
                Message::LogsSearchChanged,
            ),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    );

    let count = filtered.len();
    let heading_row = row![
        text("Session Logs")
            .size(18.0)
            .font(FONT_BOLD)
            .color(palette.fg),
        space::horizontal(),
        text(format!(
            "{count} session{} recorded",
            if count == 1 { "" } else { "s" }
        ))
        .size(13.0)
        .color(palette.fg_muted),
    ]
    .align_y(Alignment::Center);

    let body_content: Element<'a, Message> = if filtered.is_empty() {
        container(
            column![
                icons::icon(icons::HISTORY, 32.0, palette.fg_muted),
                text(if app.session_logs.is_empty() {
                    "No session logs recorded yet."
                } else {
                    "No session logs match this filter."
                })
                .size(13.5)
                .color(palette.fg_muted),
            ]
            .spacing(10)
            .align_x(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([44, 24])
        .center_x(Length::Fill)
        .into()
    } else {
        let sort_label = if app.logs_ui.sort_desc {
            "Date ↓"
        } else {
            "Date ↑"
        };
        let date_header = button(
            text(sort_label)
                .size(12.0)
                .font(FONT_SEMIBOLD)
                .color(palette.fg_muted),
        )
        .padding([4, 6])
        .on_press(Message::LogsToggleSortOrder)
        .style(move |_, s| button::Style {
            background: Some(Background::Color(if matches!(s, button::Status::Hovered) {
                palette.hover
            } else {
                Color::TRANSPARENT
            })),
            border: Border {
                radius: 5.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        });

        let saved_header = button(
            row![
                icons::icon(
                    if app.logs_ui.saved_only {
                        icons::BOOKMARK_FILLED
                    } else {
                        icons::BOOKMARK
                    },
                    13.0,
                    if app.logs_ui.saved_only {
                        Color::from_rgb8(0xfb, 0xbf, 0x24)
                    } else {
                        palette.fg_muted
                    },
                ),
                text("Saved")
                    .size(12.0)
                    .font(FONT_SEMIBOLD)
                    .color(if app.logs_ui.saved_only {
                        Color::from_rgb8(0xfb, 0xbf, 0x24)
                    } else {
                        palette.fg_muted
                    }),
            ]
            .spacing(5)
            .align_y(Alignment::Center),
        )
        .padding([4, 6])
        .on_press(Message::LogsToggleSavedOnly)
        .style(move |_, s| button::Style {
            background: Some(Background::Color(if matches!(s, button::Status::Hovered) {
                palette.hover
            } else {
                Color::TRANSPARENT
            })),
            border: Border {
                radius: 5.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        });

        let table_header = container(
            row![
                container(date_header).width(Length::FillPortion(2)),
                container(
                    text("User")
                        .size(12.0)
                        .font(FONT_SEMIBOLD)
                        .color(palette.fg_muted),
                )
                .width(Length::FillPortion(3)),
                container(
                    text("Host")
                        .size(12.0)
                        .font(FONT_SEMIBOLD)
                        .color(palette.fg_muted),
                )
                .width(Length::FillPortion(4)),
                container(saved_header).width(Length::Fixed(104.0)),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        )
        .padding([10, 16])
        .width(Length::Fill);

        let mut rows_col = Column::new().width(Length::Fill);
        for log in filtered {
            let matched_host = log
                .host_id
                .as_deref()
                .and_then(|hid| app.hosts.iter().find(|h| h.id == hid));
            let recording = app.is_log_currently_recording(&log.id);
            let date_str = format_log_date(&log.started_at);
            let (time_range, is_active_time) =
                format_log_time_range(&log.started_at, log.ended_at.as_deref());

            let date_col = column![
                text(date_str)
                    .size(13.0)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg)
                    .wrapping(text::Wrapping::None),
                text(if recording {
                    format!("{time_range} (Live)")
                } else {
                    time_range
                })
                .size(11.5)
                .color(if recording || is_active_time {
                    palette.ok
                } else {
                    palette.fg_muted
                })
                .wrapping(text::Wrapping::None),
            ]
            .spacing(2);

            let username = matched_host.and_then(|h| h.username.as_deref()).unwrap_or(
                if log.session_type == SessionLogType::Local {
                    "user"
                } else {
                    "root"
                },
            );
            let (user_title, user_sub, avatar_char) = if let Some(ref email) = log.user_email {
                (
                    email.as_str(),
                    "Team Member".to_string(),
                    email
                        .chars()
                        .next()
                        .unwrap_or('U')
                        .to_ascii_uppercase()
                        .to_string(),
                )
            } else {
                let sub = if log.target_address == "local" {
                    "127.0.0.1 · Localhost".to_string()
                } else {
                    log.target_address.clone()
                };
                let label_char = username
                    .chars()
                    .next()
                    .unwrap_or('U')
                    .to_ascii_uppercase()
                    .to_string();
                (username, sub, label_char)
            };

            let avatar = container(
                text(avatar_char)
                    .size(13.0)
                    .font(FONT_BOLD)
                    .color(palette.fg),
            )
            .width(Length::Fixed(34.0))
            .height(Length::Fixed(34.0))
            .center_x(34.0)
            .center_y(34.0)
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.bg_input)),
                border: Border {
                    width: 1.0,
                    color: palette.border,
                    radius: 17.0.into(),
                },
                ..container::Style::default()
            });

            let user_col = row![
                avatar,
                clipped_col(
                    column![
                        text(truncate_ellipsis(user_title, 26))
                            .size(13.0)
                            .font(FONT_MEDIUM)
                            .color(palette.fg)
                            .width(Length::Fill)
                            .wrapping(text::Wrapping::None),
                        text(truncate_ellipsis(&user_sub, 28))
                            .size(11.5)
                            .color(palette.fg_muted)
                            .width(Length::Fill)
                            .wrapping(text::Wrapping::None),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                ),
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .width(Length::Fill);

            let host_badge: Element<'a, Message> = if let Some(h) = matched_host {
                os_badge::view_os_badge(
                    h.os_hint.as_deref(),
                    &h.label,
                    &h.address,
                    &h.tags,
                    palette,
                    (34.0, 18.0, 8.0),
                )
            } else {
                container(icons::icon(icons::TERMINAL_PROMPT, 16.0, Color::WHITE))
                    .width(Length::Fixed(34.0))
                    .height(Length::Fixed(34.0))
                    .center_x(34.0)
                    .center_y(34.0)
                    .style(move |_| container::Style {
                        background: Some(Background::Color(palette.badge_navy)),
                        border: Border {
                            radius: 8.0.into(),
                            ..Border::default()
                        },
                        ..container::Style::default()
                    })
                    .into()
            };

            let (p_bg, p_fg) = protocol_badge_colors(log.session_type, palette);
            let proto_pill = container(
                text(log.session_type.as_str().to_ascii_uppercase())
                    .size(10.0)
                    .font(FONT_SEMIBOLD)
                    .color(p_fg),
            )
            .padding([1, 6])
            .style(move |_| container::Style {
                background: Some(Background::Color(p_bg)),
                border: Border {
                    radius: 4.0.into(),
                    ..Border::default()
                },
                ..container::Style::default()
            });

            let host_col = row![
                host_badge,
                clipped_col(
                    column![
                        row![
                            text(truncate_ellipsis(&log.host_label, 28))
                                .size(13.5)
                                .font(FONT_SEMIBOLD)
                                .color(palette.fg)
                                .wrapping(text::Wrapping::None),
                            proto_pill,
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                        text(format!(
                            "{}, {} · {}",
                            log.session_type.as_str(),
                            username,
                            format_byte_count(log.byte_count)
                        ))
                        .size(11.5)
                        .color(palette.fg_muted)
                        .width(Length::Fill)
                        .wrapping(text::Wrapping::None),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                ),
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .width(Length::Fill);

            let bookmark_icon = if log.saved {
                icons::BOOKMARK_FILLED
            } else {
                icons::BOOKMARK
            };
            let bookmark_color = if log.saved {
                Color::from_rgb8(0xfb, 0xbf, 0x24)
            } else {
                palette.fg_muted
            };
            let bookmark_btn = button(
                container(icons::icon(bookmark_icon, 16.0, bookmark_color))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .center_x(Length::Fill)
                    .center_y(Length::Fill),
            )
            .width(Length::Fixed(32.0))
            .height(Length::Fixed(32.0))
            .padding(0)
            .on_press(Message::LogsToggleSaved(log.id.clone()))
            .style(move |_, s| button::Style {
                background: Some(Background::Color(if matches!(s, button::Status::Hovered) {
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

            let delete_btn = toolbar_icon_btn(
                icons::TRASH,
                false,
                palette,
                Message::LogsDelete(log.id.clone()),
            );

            let row_btn = button(
                container(
                    row![
                        container(date_col).width(Length::FillPortion(2)),
                        container(user_col).width(Length::FillPortion(3)),
                        container(host_col).width(Length::FillPortion(4)),
                        container(
                            row![bookmark_btn, delete_btn]
                                .spacing(6)
                                .align_y(Alignment::Center),
                        )
                        .width(Length::Fixed(104.0)),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([10, 16]),
            )
            .width(Length::Fill)
            .padding(0)
            .on_press(Message::OpenLogTab(log.id.clone()))
            .style(move |_, s| button::Style {
                background: Some(Background::Color(if matches!(s, button::Status::Hovered) {
                    palette.hover
                } else {
                    Color::TRANSPARENT
                })),
                ..button::Style::default()
            });

            rows_col = rows_col.push(h_divider(palette.border)).push(row_btn);
        }

        container(column![table_header, rows_col].width(Length::Fill))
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

    column![
        toolbar,
        modern_scrollable(
            container(
                column![heading_row, body_content]
                    .spacing(16)
                    .width(Length::Fill),
            )
            .padding([18, 22])
            .width(Length::Fill),
            palette,
        )
        .width(Length::Fill)
        .height(Length::Fill),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

pub fn view_log_viewer_tab<'a>(
    app: &'a GemaApp,
    tab_id: u64,
    palette: Palette,
) -> Element<'a, Message> {
    let Some(tab) = app.open_log_tabs.iter().find(|t| t.id == tab_id) else {
        return space::horizontal().into();
    };
    let entry = app.session_logs.iter().find(|l| l.id == tab.log_id);
    let matched_host = entry
        .and_then(|e| e.host_id.as_deref())
        .and_then(|hid| app.hosts.iter().find(|h| h.id == hid));

    let back_btn = toolbar_icon_btn(
        icons::ARROW_LEFT,
        false,
        palette,
        Message::ActivateTab(crate::state::ActiveTab::Vaults),
    );
    let badge: Element<'a, Message> = if let Some(h) = matched_host {
        os_badge::view_os_badge(
            h.os_hint.as_deref(),
            &h.label,
            &h.address,
            &h.tags,
            palette,
            (28.0, 16.0, 7.0),
        )
    } else {
        container(icons::icon(icons::TERMINAL_PROMPT, 15.0, Color::WHITE))
            .width(Length::Fixed(28.0))
            .height(Length::Fixed(28.0))
            .center_x(28.0)
            .center_y(28.0)
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.badge_navy)),
                border: Border {
                    radius: 7.0.into(),
                    ..Border::default()
                },
                ..container::Style::default()
            })
            .into()
    };

    let meta_sub = if let Some(e) = entry {
        format!(
            "{} · {} · {}",
            format_log_date(&e.started_at),
            format_duration_text(&e.started_at, e.ended_at.as_deref()),
            format_byte_count(e.byte_count)
        )
    } else {
        "Session transcript".to_string()
    };

    let mode_seg = segmented_control(
        palette,
        vec![
            (
                "Terminal",
                Some(icons::TERMINAL_PROMPT),
                app.logs_ui.view_mode == LogViewMode::Terminal,
                Message::LogsViewModeChanged(LogViewMode::Terminal),
            ),
            (
                "Clean Text",
                Some(icons::FILE_TEXT),
                app.logs_ui.view_mode == LogViewMode::Clean,
                Message::LogsViewModeChanged(LogViewMode::Clean),
            ),
        ],
    );

    let mut right_row = Row::new()
        .spacing(8)
        .align_y(Alignment::Center)
        .push(mode_seg);
    if app.logs_ui.view_mode != LogViewMode::Terminal {
        right_row = right_row.push(search_input_box(
            "Search log lines...",
            &app.logs_ui.content_filter,
            180.0,
            palette,
            Message::LogsContentFilterChanged,
        ));
    }
    right_row = right_row
        .push(ghost_btn(
            Some(icons::COPY),
            "Copy",
            palette,
            Message::LogsCopyContent,
        ))
        .push(ghost_btn(
            Some(icons::DOWNLOAD),
            "Export",
            palette,
            Message::LogsExportSelected,
        ))
        .push(toolbar_icon_btn(
            icons::CLOSE,
            false,
            palette,
            Message::CloseLogTab(tab_id),
        ));

    // Single-bar elevated viewer header matching LogViewerTabScreen.tsx
    let header = container(
        row![
            row![
                back_btn,
                badge,
                column![
                    text(truncate_ellipsis(&tab.title, 36))
                        .size(13.5)
                        .font(FONT_SEMIBOLD)
                        .color(palette.fg)
                        .wrapping(text::Wrapping::None),
                    text(meta_sub).size(11.5).color(palette.fg_muted),
                ]
                .spacing(1),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            space::horizontal(),
            right_row,
        ]
        .spacing(12)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fixed(52.0))
    .padding([0, 14])
    .align_y(Alignment::Center)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_elev)),
        ..container::Style::default()
    });

    let term_theme =
        resolve_terminal_theme(Some(app.settings.terminal_theme.as_str()), app.theme_mode);
    let term_bg = term_theme.background;
    let term_fg = term_theme.foreground;
    let font_size = app.settings.terminal_font_size.clamp(11, 20) as f32;

    let transcript_body: Element<'a, Message> = if let Some(ref err) = app.logs_ui.load_error {
        container(text(err).size(13.0).color(palette.danger))
            .padding(24)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    } else if app.logs_ui.view_mode == LogViewMode::Terminal {
        let mut lines_col = Column::new().spacing(2).width(Length::Fill);
        if app.logs_ui.terminal_lines.is_empty() {
            lines_col = lines_col.push(
                text("(Log file is empty)")
                    .size(font_size)
                    .font(Font::MONOSPACE)
                    .color(palette.fg_muted),
            );
        } else {
            for line_spans in &app.logs_ui.terminal_lines {
                if line_spans.is_empty() {
                    lines_col = lines_col.push(
                        text(" ")
                            .size(font_size)
                            .font(Font::MONOSPACE)
                            .color(term_fg),
                    );
                } else {
                    let rt_spans: Vec<iced::widget::text::Span<'a, Message, Font>> = line_spans
                        .iter()
                        .map(|s| {
                            let color = resolve_cell_color_with_theme(s.fg, term_theme);
                            span::<Message, Font>(s.text.as_str())
                                .font(if s.bold {
                                    Font {
                                        weight: iced::font::Weight::Bold,
                                        ..Font::MONOSPACE
                                    }
                                } else {
                                    Font::MONOSPACE
                                })
                                .color(color)
                        })
                        .collect();
                    lines_col = lines_col.push(rich_text(rt_spans).size(font_size));
                }
            }
        }
        mouse_area(
            modern_scrollable(
                container(lines_col).padding([8, 12]).width(Length::Fill),
                palette,
            )
            .width(Length::Fill)
            .height(Length::Fill),
        )
        .into()
    } else {
        let q = app.logs_ui.content_filter.trim().to_ascii_lowercase();
        let source = if app.logs_ui.view_mode == LogViewMode::Raw {
            &app.logs_ui.raw_content
        } else {
            &app.logs_ui.clean_content
        };
        let mut lines_col = Column::new().spacing(2).width(Length::Fill);
        let mut matched_any = false;
        for line in source.lines() {
            if !q.is_empty() && !line.to_ascii_lowercase().contains(&q) {
                continue;
            }
            matched_any = true;
            lines_col = lines_col.push(
                text(line)
                    .font(Font::MONOSPACE)
                    .size(font_size)
                    .color(term_fg),
            );
        }
        if !matched_any {
            lines_col = lines_col.push(
                text(if source.is_empty() {
                    "(Log file is empty)"
                } else {
                    "(No lines match current search filter)"
                })
                .size(13.0)
                .color(palette.fg_muted),
            );
        }
        modern_scrollable(
            container(lines_col).padding([14, 18]).width(Length::Fill),
            palette,
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    };

    column![
        header,
        h_divider(palette.border),
        container(transcript_body)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(term_bg)),
                ..container::Style::default()
            }),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}
