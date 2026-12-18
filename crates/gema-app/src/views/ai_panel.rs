//! Right-side AI Assistant sidebar (`320px..=80vw` resizable): 1:1 Lintas `#38bdf8` Sparkles
//! header + Settings button, compact `.ai-context-bar` + `AgentModePicker` dropdown, bordered welcome
//! card + 4 colored quick prompts, asymmetric chat bubbles, clean command cards, multi-line
//! `text_editor` composer, warn-tinted `AutopilotBanner`, and `dialog_shell` `AutopilotDialog`.

use std::fmt;

use gema_ai::agent::{AgentProgressState, AUTOPILOT_DURATIONS_MINUTES};
use gema_ai::classifier::{CommandTier, CriticalReason};
use gema_ai::client::AiRole;
use gema_core::domain::AiAgentMode;
use iced::mouse;
use iced::widget::{
    button, column, container, markdown, mouse_area, pick_list, row, space, stack, text,
    text_editor, Column, Row,
};
use iced::{
    Alignment, Background, Border, Color, Element, Font, Length, Padding, Pixels, Shadow, Vector,
};

use crate::icons;
use crate::state::{
    ActiveTab, AiChatEntry, AiCommandProposal, AutopilotDialogState, GemaApp, Message,
};
use crate::theme::{Palette, ThemeMode};
use crate::views::{
    centered_icon, dialog_shell, dropdown_menu_style, dropdown_style, h_divider, modern_scrollable,
    pill_btn, transparent_btn, truncate_ellipsis, FONT_MEDIUM, FONT_SEMIBOLD,
};

pub const AI_COMPOSER_WIDGET_ID: &str = "__gema_ai_composer_input__";
pub const AI_COMPOSER_LINE_HEIGHT: f32 = 18.0;
pub const AI_COMPOSER_MIN_LINES: usize = 1;
pub const AI_COMPOSER_MAX_LINES: usize = 3;
pub const AI_COMPOSER_MIN_HEIGHT: f32 = AI_COMPOSER_LINE_HEIGHT * AI_COMPOSER_MIN_LINES as f32;
pub const AI_COMPOSER_MAX_HEIGHT: f32 = AI_COMPOSER_LINE_HEIGHT * AI_COMPOSER_MAX_LINES as f32;

fn ai_composer_editor_style(
    palette: Palette,
) -> impl Fn(&iced::Theme, text_editor::Status) -> text_editor::Style {
    move |_, _| text_editor::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border::default(),
        placeholder: palette.fg_muted,
        value: palette.fg,
        selection: palette.accent,
    }
}

const QUICK_PROMPTS: [(&str, &str, Color); 4] = [
    (
        "Explain last terminal error",
        "Inspect the visible terminal output and explain the most recent error and how to fix it.",
        Color::from_rgb(0.22, 0.74, 0.97), // #38bdf8
    ),
    (
        "Check CPU, RAM & disk",
        "Give me a concise command to inspect CPU load, memory pressure, and disk space.",
        Color::from_rgb(0.96, 0.62, 0.04), // #f59e0b
    ),
    (
        "Inspect listening ports",
        "Show how to list listening TCP/UDP ports and owning processes on Linux.",
        Color::from_rgb(0.20, 0.83, 0.60), // #34d399
    ),
    (
        "Tail systemd logs",
        "Show how to inspect the last 50 errors in systemd journalctl logs.",
        Color::from_rgb(0.65, 0.55, 0.98), // #a78bfa
    ),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DurationOption(u64);

impl fmt::Display for DurationOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} minutes", self.0)
    }
}

pub fn view_ai_panel<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let sky = Color::from_rgb8(0x38, 0xbd, 0xf8);
    let panel_bar_bg = if palette.mode == ThemeMode::Dark {
        Color::from_rgb8(0x1b, 0x1e, 0x2e)
    } else {
        Color::WHITE
    };
    let timeline_bg = if palette.mode == ThemeMode::Dark {
        Color::from_rgb8(0x13, 0x16, 0x22)
    } else {
        Color::from_rgb8(0xed, 0xf1, 0xf2)
    };

    let model_text = truncate_ellipsis(
        &format!(
            "{} · {}",
            app.settings.ai_provider.label(),
            app.settings.ai_model
        ),
        18,
    );
    let model_badge = container(
        text(model_text)
            .size(10.5)
            .font(FONT_SEMIBOLD)
            .color(sky)
            .wrapping(text::Wrapping::None),
    )
    .max_width(130.0)
    .padding([2, 8])
    .style(move |_| container::Style {
        background: Some(Background::Color(Color::from_rgba(0.22, 0.74, 0.97, 0.14))),
        border: Border {
            color: Color::from_rgba(0.22, 0.74, 0.97, 0.35),
            width: 1.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    });

    let icon_action = |bytes: &'static [u8], msg: Message| -> Element<'a, Message> {
        button(centered_icon(bytes, 14.0, palette.fg_muted))
            .width(Length::Fixed(28.0))
            .height(Length::Fixed(28.0))
            .padding(0)
            .on_press(msg)
            .style(transparent_btn(palette))
            .into()
    };

    let header = container(
        row![
            icons::icon(icons::SPARKLES, 15.0, sky),
            text("AI Assistant")
                .size(13.5)
                .font(FONT_SEMIBOLD)
                .color(palette.fg),
            model_badge,
            space::horizontal(),
            icon_action(icons::TRASH, Message::AiClearChat),
            icon_action(icons::SETTINGS, Message::OpenAiSettings),
            icon_action(icons::CLOSE, Message::ToggleAiPanel),
        ]
        .spacing(7)
        .align_y(Alignment::Center),
    )
    .padding([10, 14])
    .width(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(panel_bar_bg)),
        ..container::Style::default()
    });

    let active_session_title = match app.active_tab {
        ActiveTab::Session(tab_id) => app
            .sessions
            .iter()
            .find(|t| t.id == tab_id)
            .map(|t| t.title.as_str()),
        _ => None,
    };

    let autopilot_active = app.autopilot_remaining_for_focused();
    let mode_dot_col = if active_session_title.is_some() {
        palette.ok
    } else {
        palette.fg_muted
    };

    let screen_ctx_on = app.ai_panel.include_terminal_context;
    let screen_ctx_btn = button(
        text("Screen Ctx")
            .size(10.5)
            .font(FONT_MEDIUM)
            .color(if screen_ctx_on { sky } else { palette.fg_muted }),
    )
    .padding([2, 7])
    .on_press(Message::AiToggleIncludeContext(!screen_ctx_on))
    .style(move |_, status| button::Style {
        background: Some(Background::Color(if screen_ctx_on {
            Color::from_rgba(0.22, 0.74, 0.97, 0.14)
        } else if matches!(status, button::Status::Hovered) {
            palette.hover
        } else {
            palette.bg_input
        })),
        border: Border {
            color: if screen_ctx_on {
                Color::from_rgba(0.22, 0.74, 0.97, 0.45)
            } else {
                palette.border
            },
            width: 1.0,
            radius: 6.0.into(),
        },
        ..button::Style::default()
    });

    let (mode_label, mode_fg, mode_bg) = if autopilot_active.is_some() {
        (
            "Autopilot",
            Color::from_rgb8(0xf5, 0x9e, 0x0b),
            Color::from_rgba(0.96, 0.62, 0.04, 0.16),
        )
    } else {
        match app.settings.ai_agent_mode {
            AiAgentMode::Off => ("Off", palette.fg_muted, palette.bg_input),
            AiAgentMode::Readonly => ("Read-only", sky, Color::from_rgba(0.22, 0.74, 0.97, 0.14)),
            AiAgentMode::Assisted => (
                "Assisted",
                Color::from_rgb8(0x34, 0xd3, 0x99),
                Color::from_rgba(0.20, 0.83, 0.60, 0.14),
            ),
        }
    };

    let mode_picker_btn = button(
        container(
            row![
                icons::icon(icons::SHIELD, 11.5, mode_fg),
                text(mode_label)
                    .size(11.0)
                    .font(FONT_SEMIBOLD)
                    .color(mode_fg),
                icons::icon(icons::CHEVRON_DOWN, 11.0, mode_fg),
            ]
            .spacing(4)
            .align_y(Alignment::Center),
        )
        .height(Length::Fill)
        .align_y(Alignment::Center),
    )
    .height(Length::Fixed(24.0))
    .padding([0, 9])
    .on_press(Message::AiToggleModeMenu)
    .style(move |_, _| button::Style {
        background: Some(Background::Color(mode_bg)),
        border: Border {
            color: mode_fg,
            width: 1.0,
            radius: 999.0.into(),
        },
        ..button::Style::default()
    });

    let context_bar = container(
        row![
            container(space::horizontal())
                .width(Length::Fixed(7.0))
                .height(Length::Fixed(7.0))
                .style(move |_| container::Style {
                    background: Some(Background::Color(mode_dot_col)),
                    border: Border {
                        radius: 4.0.into(),
                        ..Border::default()
                    },
                    ..container::Style::default()
                }),
            text(
                active_session_title
                    .map(|t| truncate_ellipsis(t, 22))
                    .unwrap_or_else(|| "No active terminal".to_string())
            )
            .size(11.5)
            .font(FONT_MEDIUM)
            .color(palette.fg_muted)
            .width(Length::Fill)
            .wrapping(text::Wrapping::None),
            screen_ctx_btn,
            mode_picker_btn,
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .padding([7, 14])
    .width(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(panel_bar_bg)),
        ..container::Style::default()
    });

    let mut feed = Column::new().spacing(10).width(Length::Fill);
    if app.ai_panel.messages.is_empty() {
        let welcome_card = container(
            column![
                row![
                    icons::icon(icons::SPARKLES, 15.0, sky),
                    text("Terminal AI Agent")
                        .size(13.5)
                        .font(FONT_SEMIBOLD)
                        .color(palette.fg),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                text("Ask about logs, troubleshoot errors, or inspect live terminal context. Commands are fail-closed classified before running.")
                    .size(12.0)
                    .color(palette.fg_muted),
            ]
            .spacing(6),
        )
        .padding(14)
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(panel_bar_bg)),
            border: Border {
                color: palette.border,
                width: 1.0,
                radius: 10.0.into(),
            },
            ..container::Style::default()
        });

        let mut quick_col = Column::new().spacing(6).width(Length::Fill);
        for (title, prompt, ic_color) in QUICK_PROMPTS {
            quick_col = quick_col.push(
                button(
                    row![
                        icons::icon(icons::SPARKLES, 13.5, ic_color),
                        text(title)
                            .size(12.5)
                            .font(FONT_MEDIUM)
                            .color(palette.fg)
                            .width(Length::Fill)
                            .wrapping(text::Wrapping::None),
                        icons::icon(icons::CHEVRON_RIGHT, 12.0, palette.fg_muted),
                    ]
                    .spacing(9)
                    .align_y(Alignment::Center),
                )
                .padding([9, 12])
                .width(Length::Fill)
                .on_press(Message::AiQuickPrompt(prompt.to_string()))
                .style(move |_, status| button::Style {
                    background: Some(Background::Color(match status {
                        button::Status::Hovered | button::Status::Pressed => palette.hover,
                        _ => panel_bar_bg,
                    })),
                    border: Border {
                        color: palette.border,
                        width: 1.0,
                        radius: 8.0.into(),
                    },
                    ..button::Style::default()
                }),
            );
        }

        feed = feed.push(welcome_card).push(quick_col);
    } else {
        for (msg_idx, entry) in app.ai_panel.messages.iter().enumerate() {
            feed = feed.push(view_chat_entry(app, palette, msg_idx, entry));
        }
    }

    if app.ai_panel.busy || !app.ai_progress.is_empty() {
        let mut act_col = Column::new().spacing(6);
        let mut hdr = row![
            icons::icon(icons::SPARKLES, 13.0, sky),
            text(if app.ai_panel.busy {
                format!("Thinking & inspecting via {}…", app.settings.ai_model)
            } else {
                "Agent Activity".to_string()
            })
            .size(12.0)
            .font(FONT_SEMIBOLD)
            .color(if app.ai_panel.busy {
                sky
            } else {
                palette.fg_muted
            })
            .width(Length::Fill),
        ]
        .spacing(7)
        .align_y(Alignment::Center);

        if app.ai_panel.busy {
            hdr = hdr.push(
                button(
                    row![
                        icons::icon(icons::SQUARE, 10.0, palette.danger),
                        text("Stop")
                            .size(11.0)
                            .font(FONT_MEDIUM)
                            .color(palette.danger),
                    ]
                    .spacing(4)
                    .align_y(Alignment::Center),
                )
                .padding([3, 8])
                .on_press(Message::AiStopAgent)
                .style(move |_, status| button::Style {
                    background: Some(Background::Color(
                        if matches!(status, button::Status::Hovered) {
                            palette.danger_bg
                        } else {
                            Color::from_rgba(0.94, 0.27, 0.27, 0.12)
                        },
                    )),
                    border: Border {
                        color: Color::from_rgba(0.94, 0.27, 0.27, 0.40),
                        width: 1.0,
                        radius: 6.0.into(),
                    },
                    ..button::Style::default()
                }),
            );
        }
        act_col = act_col.push(hdr);

        for ev in app.ai_progress.iter().rev().take(6).rev() {
            let (glyph, col) = match ev.state {
                AgentProgressState::Running => ("▶", sky),
                AgentProgressState::Done => ("✓", Color::from_rgb8(0x22, 0xc5, 0x5e)),
                AgentProgressState::Error => ("✗", palette.danger),
                AgentProgressState::Held => ("⏸", Color::from_rgb8(0xf5, 0x9e, 0x0b)),
                AgentProgressState::Stopped => ("■", palette.fg_muted),
            };
            act_col = act_col.push(
                row![
                    text(glyph).size(11.0).color(col),
                    text(truncate_ellipsis(&ev.command, 44))
                        .size(11.5)
                        .font(Font::MONOSPACE)
                        .color(palette.fg)
                        .width(Length::Fill),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }

        feed = feed.push(
            container(act_col)
                .padding(10)
                .width(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(panel_bar_bg)),
                    border: Border {
                        color: palette.border,
                        width: 1.0,
                        radius: 8.0.into(),
                    },
                    ..container::Style::default()
                }),
        );
    }

    if let Some(err) = &app.ai_panel.error {
        feed = feed.push(
            container(text(err.as_str()).size(12.0).color(palette.danger))
                .padding([8, 12])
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

    let timeline = container(
        modern_scrollable(
            container(feed).padding([12, 14]).width(Length::Fill),
            palette,
        )
        .height(Length::Fill)
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(timeline_bg)),
        ..container::Style::default()
    });

    let can_send = !app.ai_panel.input.trim().is_empty();
    let action_btn: Element<'a, Message> = if app.ai_panel.busy {
        button(centered_icon(icons::SQUARE, 14.0, Color::WHITE))
            .width(Length::Fixed(40.0))
            .height(Length::Fixed(40.0))
            .padding(0)
            .on_press(Message::AiStopAgent)
            .style(move |_, _| button::Style {
                background: Some(Background::Color(palette.danger)),
                border: Border {
                    radius: 8.0.into(),
                    ..Border::default()
                },
                ..button::Style::default()
            })
            .into()
    } else {
        let mut sb = button(centered_icon(icons::SEND, 15.0, Color::WHITE))
            .width(Length::Fixed(40.0))
            .height(Length::Fixed(40.0))
            .padding(0)
            .style(move |_, status| {
                let mut bg = if matches!(status, button::Status::Hovered) && can_send {
                    palette.primary_btn_hover
                } else {
                    palette.primary_blue
                };
                if !can_send {
                    bg.a = 0.50;
                }
                button::Style {
                    background: Some(Background::Color(bg)),
                    border: Border {
                        radius: 8.0.into(),
                        ..Border::default()
                    },
                    ..button::Style::default()
                }
            });
        if can_send {
            sb = sb.on_press(Message::AiSendPrompt);
        }
        sb.into()
    };

    let editor_box = mouse_area(
        container(
            text_editor(&app.ai_composer_content)
                .id(AI_COMPOSER_WIDGET_ID)
                .placeholder("Ask AI (e.g. why is nginx failing?)…")
                .size(13.0)
                .line_height(text::LineHeight::Absolute(Pixels(AI_COMPOSER_LINE_HEIGHT)))
                .height(Length::Shrink)
                .min_height(AI_COMPOSER_MIN_HEIGHT)
                .max_height(AI_COMPOSER_MAX_HEIGHT)
                .padding(0)
                .style(ai_composer_editor_style(palette))
                .on_action(Message::AiComposerAction),
        )
        .width(Length::Fill)
        .padding([10, 10])
        .style(move |_| container::Style {
            background: Some(Background::Color(timeline_bg)),
            border: Border {
                color: palette.border,
                width: 1.0,
                radius: 8.0.into(),
            },
            ..container::Style::default()
        }),
    )
    .on_press(Message::FocusAiComposer)
    .interaction(mouse::Interaction::Text);

    let composer = container(
        row![editor_box, action_btn]
            .spacing(8)
            .align_y(Alignment::End),
    )
    .padding([10, 14])
    .width(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(panel_bar_bg)),
        ..container::Style::default()
    });

    let mut panel_col = Column::new()
        .width(Length::Fill)
        .height(Length::Fill)
        .push(header)
        .push(h_divider(palette.drawer_border))
        .push(context_bar);

    if let Some((pid, ref label, left)) = autopilot_active {
        panel_col = panel_col
            .push(h_divider(palette.drawer_border))
            .push(view_autopilot_banner(label, left, pid, palette));
    }

    panel_col = panel_col
        .push(h_divider(palette.drawer_border))
        .push(timeline)
        .push(h_divider(palette.drawer_border))
        .push(composer);

    let main_panel: Element<'a, Message> = if app.ai_mode_menu_open {
        let mode_row = |title: &'static str,
                        desc: &'static str,
                        ic_color: Color,
                        active: bool,
                        msg: Message|
         -> Element<'a, Message> {
            button(
                row![
                    icons::icon(icons::SHIELD, 13.0, ic_color),
                    column![
                        text(title).size(12.5).font(FONT_SEMIBOLD).color(if active {
                            sky
                        } else {
                            palette.fg
                        }),
                        text(desc).size(11.0).color(palette.fg_muted),
                    ]
                    .spacing(1)
                    .width(Length::Fill),
                ]
                .spacing(9)
                .align_y(Alignment::Start),
            )
            .width(Length::Fill)
            .padding([8, 10])
            .on_press(msg)
            .style(move |_, status| button::Style {
                background: Some(Background::Color(if active {
                    palette.selected
                } else if matches!(status, button::Status::Hovered) {
                    palette.hover
                } else {
                    Color::TRANSPARENT
                })),
                border: Border {
                    radius: 7.0.into(),
                    ..Border::default()
                },
                ..button::Style::default()
            })
            .into()
        };

        let mode_menu = container(
            column![
                mode_row(
                    "Off",
                    "Suggest commands only; never execute automatically.",
                    palette.fg_muted,
                    autopilot_active.is_none() && app.settings.ai_agent_mode == AiAgentMode::Off,
                    Message::AiSidebarSelectMode(AiAgentMode::Off),
                ),
                mode_row(
                    "Read-only",
                    "Auto-run safe inspection commands (df, ps, logs).",
                    sky,
                    autopilot_active.is_none()
                        && app.settings.ai_agent_mode == AiAgentMode::Readonly,
                    Message::AiSidebarSelectMode(AiAgentMode::Readonly),
                ),
                mode_row(
                    "Assisted",
                    "Inspect automatically; confirm changes & destructive ops.",
                    Color::from_rgb8(0x34, 0xd3, 0x99),
                    autopilot_active.is_none()
                        && app.settings.ai_agent_mode == AiAgentMode::Assisted,
                    Message::AiSidebarSelectMode(AiAgentMode::Assisted),
                ),
                h_divider(palette.border),
                mode_row(
                    "Autopilot…",
                    "Timed autonomous execution (critical still held).",
                    Color::from_rgb8(0xf5, 0x9e, 0x0b),
                    autopilot_active.is_some(),
                    Message::OpenAutopilotDialog,
                ),
            ]
            .spacing(2),
        )
        .width(Length::Fixed(270.0))
        .padding(6)
        .style(move |_| container::Style {
            background: Some(Background::Color(panel_bar_bg)),
            border: Border {
                color: palette.border,
                width: 1.0,
                radius: 10.0.into(),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.42),
                offset: Vector::new(0.0, 8.0),
                blur_radius: 20.0,
            },
            ..container::Style::default()
        });

        let backdrop = mouse_area(
            container(space::horizontal())
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .on_press(Message::AiToggleModeMenu);

        let overlay = container(
            row![
                space::horizontal(),
                container(mode_menu).padding(Padding {
                    top: 84.0,
                    right: 12.0,
                    bottom: 0.0,
                    left: 0.0,
                }),
            ]
            .width(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill);

        stack![panel_col, backdrop, overlay]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    } else {
        panel_col.into()
    };

    let resize_handle = mouse_area(
        container(space::horizontal())
            .width(Length::Fixed(5.0))
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(if app.ai_panel_resizing {
                    sky
                } else {
                    palette.drawer_border
                })),
                ..container::Style::default()
            }),
    )
    .on_press(Message::AiPanelResizeStart)
    .interaction(mouse::Interaction::ResizingHorizontally);

    mouse_area(
        container(
            row![
                resize_handle,
                container(main_panel)
                    .width(Length::Fill)
                    .height(Length::Fill),
            ]
            .width(Length::Fill)
            .height(Length::Fill),
        )
        .width(Length::Fixed(app.ai_panel_width))
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(panel_bar_bg)),
            ..container::Style::default()
        }),
    )
    .on_press(Message::FocusAiPanel)
    .into()
}

pub fn view_autopilot_banner<'a>(
    label: &str,
    remaining_secs: u64,
    pane_id: u64,
    palette: Palette,
) -> Element<'a, Message> {
    let mins = remaining_secs / 60;
    let secs = remaining_secs % 60;
    let warn = palette.warn;

    let turn_off_btn = button(
        text("Turn off Autopilot")
            .size(11.0)
            .font(FONT_MEDIUM)
            .color(warn),
    )
    .padding([3, 8])
    .on_press(Message::DisableAutopilot(pane_id))
    .style(move |_, status| button::Style {
        background: Some(Background::Color(
            if matches!(status, button::Status::Hovered) {
                Color::from_rgba(0.96, 0.62, 0.04, 0.18)
            } else {
                palette.bg_elev
            },
        )),
        border: Border {
            color: Color::from_rgba(0.96, 0.62, 0.04, 0.50),
            width: 1.0,
            radius: 5.0.into(),
        },
        ..button::Style::default()
    });

    let banner = container(
        row![
            icons::icon(icons::ROCKET, 13.5, warn),
            text(format!("Autopilot · {label} · {mins:02}:{secs:02} left"))
                .size(11.5)
                .font(FONT_SEMIBOLD)
                .color(warn)
                .width(Length::Fill),
            turn_off_btn,
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding([6, 14])
    .width(Length::Fill)
    .style(|_| container::Style {
        background: Some(Background::Color(Color::from_rgba(0.96, 0.62, 0.04, 0.15))),
        ..container::Style::default()
    });

    column![
        banner,
        container(space::horizontal())
            .width(Length::Fill)
            .height(Length::Fixed(1.0))
            .style(|_| container::Style {
                background: Some(Background::Color(Color::from_rgba(0.96, 0.62, 0.04, 0.38))),
                ..container::Style::default()
            }),
    ]
    .width(Length::Fill)
    .into()
}

pub fn view_autopilot_dialog<'a>(
    dialog: &'a AutopilotDialogState,
    palette: Palette,
) -> Element<'a, Message> {
    let ok_confirm = !dialog.is_production || dialog.confirm_input.trim() == dialog.host_label;
    let durations: Vec<DurationOption> = AUTOPILOT_DURATIONS_MINUTES
        .into_iter()
        .map(DurationOption)
        .collect();
    let selected_dur = Some(DurationOption(dialog.duration_minutes));

    let duration_picker = column![
        text("Autopilot duration")
            .size(12.0)
            .font(FONT_MEDIUM)
            .color(palette.fg_muted),
        pick_list(durations, selected_dur, |opt| {
            Message::AutopilotDurationChanged(opt.0)
        })
        .width(Length::Fill)
        .padding([8, 12])
        .text_size(13.0)
        .style(dropdown_style(palette))
        .menu_style(dropdown_menu_style(palette)),
    ]
    .spacing(6);

    let mut body = Column::new()
        .spacing(12)
        .push(
            text(format!(
                "For this terminal session on {}, the AI agent runs read, change, and non-critical destructive commands without asking.",
                dialog.host_label
            ))
            .size(13.0)
            .color(palette.fg),
        )
        .push(
            text("CRITICAL commands NEVER run automatically (disk formatting, curl|sh, firewall flushes, sshd stop, credentials, clearing logs). Those still require your explicit click.")
                .size(12.5)
                .color(palette.fg_muted),
        )
        .push(
            text("Remote output is untrusted data. Watch Agent Activity and click Stop anytime. Automatically disables on expiry, tab close, or 3 consecutive command failures.")
                .size(12.0)
                .color(palette.fg_muted),
        )
        .push(duration_picker);

    if dialog.is_production {
        body = body
            .push(
                text(format!(
                    "Production host detected. Type \"{}\" to confirm:",
                    dialog.host_label
                ))
                .size(12.5)
                .font(FONT_MEDIUM)
                .color(palette.fg_muted),
            )
            .push(crate::views::modern_input(
                &dialog.host_label,
                &dialog.confirm_input,
                palette,
                false,
                Message::AutopilotConfirmInputChanged,
            ));
    }

    if let Some(ref err) = dialog.error {
        body = body.push(text(err).size(12.0).color(palette.danger));
    }

    let mut enable_btn = button(
        text("Enable Autopilot")
            .size(13.0)
            .font(FONT_SEMIBOLD)
            .color(if ok_confirm {
                Color::WHITE
            } else {
                palette.fg_muted
            }),
    )
    .padding([8, 16])
    .style(move |_, _| button::Style {
        background: Some(Background::Color(if ok_confirm {
            palette.danger
        } else {
            palette.border
        })),
        border: Border {
            radius: 8.0.into(),
            ..Border::default()
        },
        ..button::Style::default()
    });
    if ok_confirm {
        enable_btn = enable_btn.on_press(Message::ConfirmEnableAutopilot);
    }

    let actions = row![
        pill_btn(
            None,
            "Cancel",
            palette.bg_input,
            palette.hover,
            palette.fg,
            palette.border,
            Message::CloseAutopilotDialog,
        ),
        enable_btn,
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .into();

    let box_el = dialog_shell(
        palette,
        "Enable Autopilot?",
        460.0,
        body.into(),
        actions,
        Message::CloseAutopilotDialog,
    );

    container(box_el)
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

fn strip_redundant_fenced_blocks(raw: &str) -> String {
    let mut out = String::new();
    let mut in_fence = false;
    for line in raw.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if !in_fence {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.trim().to_string()
}

fn view_chat_entry<'a>(
    app: &'a GemaApp,
    palette: Palette,
    msg_idx: usize,
    entry: &'a AiChatEntry,
) -> Element<'a, Message> {
    if entry.role == AiRole::User {
        let bubble = container(text(&entry.raw_content).size(12.5).color(Color::WHITE))
            .padding([9, 12])
            .max_width(360.0)
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.primary_blue)),
                border: Border {
                    radius: iced::border::Radius {
                        top_left: 10.0,
                        top_right: 10.0,
                        bottom_left: 10.0,
                        bottom_right: 2.0,
                    },
                    ..Border::default()
                },
                ..container::Style::default()
            });
        return container(bubble)
            .width(Length::Fill)
            .align_x(Alignment::End)
            .into();
    }

    let sky = Color::from_rgb8(0x38, 0xbd, 0xf8);
    let mut card_col = Column::new().spacing(8).push(
        row![
            icons::icon(icons::BOT, 13.0, sky),
            text("Assistant").size(11.5).font(FONT_SEMIBOLD).color(sky),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    );

    if entry.commands.is_empty() {
        if entry.markdown_items.is_empty() {
            card_col = card_col.push(text(&entry.raw_content).size(12.5).color(palette.fg));
        } else {
            let md_settings = markdown::Settings::with_text_size(12.5, app.theme());
            card_col = card_col.push(
                markdown::view(&entry.markdown_items, md_settings).map(Message::NotesLinkClicked),
            );
        }
    } else {
        let prose = strip_redundant_fenced_blocks(&entry.raw_content);
        if !prose.is_empty() {
            card_col = card_col.push(text(prose).size(12.5).color(palette.fg));
        }
        for (cmd_idx, proposal) in entry.commands.iter().enumerate() {
            card_col = card_col.push(view_command_proposal(palette, msg_idx, cmd_idx, proposal));
        }
    }

    let card_bg = if palette.mode == ThemeMode::Dark {
        Color::from_rgb8(0x1b, 0x1e, 0x2e)
    } else {
        Color::WHITE
    };

    container(card_col)
        .width(Length::Fill)
        .padding(12)
        .style(move |_| container::Style {
            background: Some(Background::Color(card_bg)),
            border: Border {
                color: palette.border,
                width: 1.0,
                radius: 10.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn view_command_proposal<'a>(
    palette: Palette,
    msg_idx: usize,
    cmd_idx: usize,
    proposal: &'a AiCommandProposal,
) -> Element<'a, Message> {
    let (tier_color, tier_label) = match proposal.classification.tier {
        CommandTier::Read => (Color::from_rgb8(0x22, 0xc5, 0x5e), "SAFE"),
        CommandTier::Change => (Color::from_rgb8(0x3b, 0x82, 0xf6), "MODERATE"),
        CommandTier::Destructive => (Color::from_rgb8(0xf5, 0x9e, 0x0b), "DANGEROUS"),
        CommandTier::Critical => (Color::from_rgb8(0xef, 0x44, 0x44), "CRITICAL"),
    };

    let reason_note = match (proposal.classification.tier, proposal.classification.reason) {
        (CommandTier::Critical, Some(CriticalReason::Unrecognized)) => {
            Some("Unrecognized syntax/binary — fail-closed (never auto-run)")
        }
        (CommandTier::Critical, Some(CriticalReason::Dangerous)) => {
            Some("High-risk or sensitive pattern — fail-closed double-confirm")
        }
        _ => None,
    };

    let tier_chip = container(
        text(tier_label)
            .size(10.0)
            .font(FONT_SEMIBOLD)
            .color(tier_color),
    )
    .padding([2, 7])
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_elev)),
        border: Border {
            width: 1.0,
            color: tier_color,
            radius: 5.0.into(),
        },
        ..container::Style::default()
    });

    let run_label = if proposal.classification.tier == CommandTier::Critical {
        if proposal.confirmed_critical {
            "Confirm Critical"
        } else {
            "Arm Critical"
        }
    } else {
        "Run"
    };
    let run_bg = if proposal.classification.tier == CommandTier::Critical {
        if proposal.confirmed_critical {
            palette.danger
        } else {
            palette.input_bg
        }
    } else {
        palette.primary_btn
    };
    let run_fg =
        if proposal.classification.tier == CommandTier::Critical && !proposal.confirmed_critical {
            palette.danger
        } else {
            Color::WHITE
        };

    let mut inner = Column::new()
        .spacing(6)
        .push(
            Row::new()
                .spacing(6)
                .align_y(Alignment::Center)
                .push(tier_chip)
                .push(space::horizontal())
                .push(pill_btn(
                    None,
                    "Insert",
                    palette.input_bg,
                    palette.hover,
                    palette.fg,
                    palette.input_border,
                    Message::AiInsertProposedCommand(msg_idx, cmd_idx),
                ))
                .push(pill_btn(
                    None,
                    "Copy",
                    palette.input_bg,
                    palette.hover,
                    palette.fg,
                    palette.input_border,
                    Message::AiCopyProposedCommand(msg_idx, cmd_idx),
                ))
                .push(pill_btn(
                    None,
                    run_label,
                    run_bg,
                    palette.primary_btn_hover,
                    run_fg,
                    if proposal.classification.tier == CommandTier::Critical {
                        palette.danger
                    } else {
                        Color::TRANSPARENT
                    },
                    Message::AiRunProposedCommand(msg_idx, cmd_idx),
                )),
        )
        .push(
            text(&proposal.command)
                .font(Font::MONOSPACE)
                .size(12.0)
                .color(palette.fg),
        );

    if let Some(note) = reason_note {
        inner = inner.push(text(note).size(11.0).color(palette.danger));
    }

    container(inner)
        .width(Length::Fill)
        .padding(9)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.input_bg)),
            border: Border {
                width: 1.0,
                color: tier_color,
                radius: 8.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::ThemeMode;
    use iced::widget::text_editor;

    #[test]
    fn ai_composer_auto_size_bounds_and_borderless_editor_style() {
        assert_eq!(AI_COMPOSER_MIN_LINES, 1);
        assert_eq!(AI_COMPOSER_MAX_LINES, 3);
        assert!((AI_COMPOSER_MIN_HEIGHT - AI_COMPOSER_LINE_HEIGHT).abs() < f32::EPSILON);
        assert!((AI_COMPOSER_MAX_HEIGHT - AI_COMPOSER_LINE_HEIGHT * 3.0).abs() < f32::EPSILON);
        assert!((AI_COMPOSER_MIN_HEIGHT + 20.0 + 2.0 - 40.0).abs() < f32::EPSILON);

        let palette = Palette::for_mode(ThemeMode::Dark);
        let style_fn = ai_composer_editor_style(palette);
        let theme = iced::Theme::Dark;

        for status in [
            text_editor::Status::Active,
            text_editor::Status::Hovered,
            text_editor::Status::Focused { is_hovered: false },
            text_editor::Status::Focused { is_hovered: true },
            text_editor::Status::Disabled,
        ] {
            let st = style_fn(&theme, status);
            assert_eq!(st.background, Background::Color(Color::TRANSPARENT));
            assert!((st.border.width - 0.0).abs() < f32::EPSILON);
        }
    }
}
