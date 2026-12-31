//! Right-side AI Assistant sidebar (`320px..=80vw` resizable): 1:1 Lintas `#38bdf8` Sparkles
//! header + Settings button, compact `.ai-context-bar` + `AgentModePicker` dropdown, bordered welcome
//! card + 4 colored quick prompts, asymmetric chat bubbles, clean command cards, multi-line
//! `text_editor` composer, warn-tinted `AutopilotBanner`, and `dialog_shell` `AutopilotDialog`.

use std::fmt;

use gema_ai::agent::AUTOPILOT_DURATIONS_MINUTES;
use gema_ai::classifier::{CommandTier, CriticalReason};
use gema_ai::client::AiRole;
use gema_ai::tools::{AgentStepRecord, AgentStepStatus};
use gema_core::domain::AiAgentMode;
use iced::keyboard;
use iced::mouse;
use iced::widget::{
    button, column, container, markdown, mouse_area, pick_list, row, space, stack, text,
    text_editor, text_input, Column, Id as WidgetId, Row,
};
use iced::{
    Alignment, Background, Border, Color, Element, Font, Length, Padding, Pixels, Shadow, Vector,
};

use crate::fit_text::fit_text;
use crate::icons;
use crate::state::{
    ActiveTab, AiChatEntry, AiCommandProposal, AiPendingApprovalUi, AutopilotDialogState,
    BrowserState, GemaApp, Message,
};
use crate::theme::{Palette, ThemeMode};
use crate::views::{
    centered_icon, dialog_shell, dropdown_menu_style, dropdown_style, h_divider, modern_scrollable,
    pill_btn, transparent_btn, truncate_ellipsis, with_tip, FONT_MEDIUM, FONT_SEMIBOLD,
};

pub const AI_CLOSE_ID: &str = "__gema_ai_close__";
pub const AI_TIMELINE_SCROLL_ID: &str = "__gema_ai_timeline_scroll__";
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
        "Fix Last Error",
        "Inspect the recent error in this terminal (use inspect_scrollback if needed), diagnose the root cause, and propose or apply the safest fix.",
        Color::from_rgb(0.22, 0.74, 0.97), // #38bdf8
    ),
    (
        "System Health & Services",
        "Check CPU, memory, disk space, load average, and any failed systemd services or containers on this host.",
        Color::from_rgb(0.96, 0.62, 0.04), // #f59e0b
    ),
    (
        "Inspect Logs & Config",
        "Check recent service logs and validate active web/service configuration syntax cleanly.",
        Color::from_rgb(0.65, 0.55, 0.98), // #a78bfa
    ),
    (
        "Network & Firewall",
        "Inspect network interfaces, routing table, listening ports, DNS resolution, and firewall rules.",
        Color::from_rgb(0.20, 0.83, 0.60), // #34d399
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
    .clip(true)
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

    // A narrow panel has no room for the model name beside its buttons.
    let model_badge = (app.ai_panel_shown_width() >= 360.0).then_some(model_badge);

    let icon_action = |bytes: &'static [u8], tip: &'static str, msg: Message| {
        let action = button(centered_icon(bytes, 14.0, palette.fg_muted))
            .width(Length::Fixed(28.0))
            .height(Length::Fixed(28.0))
            .padding(0)
            .on_press(msg)
            .style(transparent_btn(palette));
        with_tip(action, tip)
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
            icon_action(icons::TRASH, "Clear chat", Message::AiClearChat),
            icon_action(icons::SETTINGS, "AI settings", Message::OpenAiSettings),
            container(icon_action(icons::CLOSE, "Close", Message::ToggleAiPanel)).id(AI_CLOSE_ID),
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

    let active_session_title: Option<String> = match app.active_tab {
        ActiveTab::Session(tab_id) => app
            .sessions
            .iter()
            .find(|t| t.id == tab_id)
            .map(|t| t.title.clone()),
        ActiveTab::Browser(tab_id) => app.browser.tab(tab_id).map(BrowserState::tab_display_title),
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
            fit_text(
                active_session_title
                    .clone()
                    .unwrap_or_else(|| "No active terminal".to_string())
            )
            .size(11.5)
            .font(FONT_MEDIUM)
            .color(palette.fg_muted),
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
                        container(
                            text(title)
                                .size(12.5)
                                .font(FONT_MEDIUM)
                                .color(palette.fg)
                                .wrapping(text::Wrapping::None),
                        )
                        .width(Length::Fill)
                        .clip(true),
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

    if !app.ai_panel.live_steps.is_empty() {
        for (step_idx, step) in app.ai_panel.live_steps.iter().enumerate() {
            let expanded = app.ai_panel.expanded_live_steps.contains(&step_idx);
            feed = feed.push(view_agent_step_card(
                palette,
                step,
                expanded,
                Message::AiToggleLiveStepExpand(step_idx),
            ));
        }
    }

    if let Some(ref pending) = app.ai_pending_approval {
        feed = feed.push(view_approval_card(palette, pending));
    }

    if app.ai_panel.busy && !app.ai_panel.streaming_draft.is_empty() {
        let draft_card = container(
            column![
                row![
                    icons::icon(icons::BOT, 13.0, sky),
                    text("Assistant").size(11.5).font(FONT_SEMIBOLD).color(sky),
                    space::horizontal(),
                    text("Streaming…").size(10.5).color(palette.fg_muted),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
                text(&app.ai_panel.streaming_draft)
                    .size(12.5)
                    .color(palette.fg),
            ]
            .spacing(8),
        )
        .width(Length::Fill)
        .padding(12)
        .style(move |_| container::Style {
            background: Some(Background::Color(panel_bar_bg)),
            border: Border {
                color: Color::from_rgba(0.22, 0.74, 0.97, 0.45),
                width: 1.0,
                radius: 10.0.into(),
            },
            ..container::Style::default()
        });
        feed = feed.push(draft_card);
    } else if app.ai_panel.busy && app.ai_pending_approval.is_none() {
        let status_row = container(
            row![
                icons::icon(icons::SPARKLES, 13.0, sky),
                text(format!(
                    "Thinking & inspecting via {}…",
                    app.settings.ai_model
                ))
                .size(12.0)
                .font(FONT_SEMIBOLD)
                .color(sky)
                .width(Length::Fill),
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
            ]
            .spacing(7)
            .align_y(Alignment::Center),
        )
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
        });
        feed = feed.push(status_row);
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
        .id(WidgetId::new(AI_TIMELINE_SCROLL_ID))
        .on_scroll(|vp| Message::AiTimelineScrolled(vp.relative_offset().y))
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
                .placeholder("Ask AI (Enter to send, Shift+Enter for newline)…")
                .size(13.0)
                .line_height(text::LineHeight::Absolute(Pixels(AI_COMPOSER_LINE_HEIGHT)))
                .height(Length::Shrink)
                .min_height(AI_COMPOSER_MIN_HEIGHT)
                .max_height(AI_COMPOSER_MAX_HEIGHT)
                .padding(0)
                .style(ai_composer_editor_style(palette))
                .key_binding(|key_press| {
                    if !matches!(key_press.status, text_editor::Status::Focused { .. }) {
                        return None;
                    }
                    if let keyboard::Key::Named(keyboard::key::Named::Enter) = key_press.key {
                        if !key_press.modifiers.shift()
                            && !key_press.modifiers.control()
                            && !key_press.modifiers.alt()
                        {
                            return Some(text_editor::Binding::Custom(Message::AiSendPrompt));
                        }
                        if key_press.modifiers.shift() {
                            return Some(text_editor::Binding::Enter);
                        }
                    }
                    text_editor::Binding::from_key_press(key_press)
                })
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

    let mut composer_col = Column::new().spacing(7);
    if active_session_title.is_some() && !app.ai_panel.busy && !app.ai_panel.messages.is_empty() {
        let fix_chip = button(
            row![
                icons::icon(icons::SPARKLES, 11.5, sky),
                text("Fix Last Error")
                    .size(11.0)
                    .font(FONT_MEDIUM)
                    .color(sky),
            ]
            .spacing(5)
            .align_y(Alignment::Center),
        )
        .padding([3, 9])
        .on_press(Message::AiFixLastError)
        .style(move |_, status| button::Style {
            background: Some(Background::Color(
                if matches!(status, button::Status::Hovered) {
                    Color::from_rgba(0.22, 0.74, 0.97, 0.22)
                } else {
                    Color::from_rgba(0.22, 0.74, 0.97, 0.12)
                },
            )),
            border: Border {
                color: Color::from_rgba(0.22, 0.74, 0.97, 0.35),
                width: 1.0,
                radius: 999.0.into(),
            },
            ..button::Style::default()
        });
        composer_col = composer_col.push(row![fix_chip, space::horizontal()]);
    }
    composer_col = composer_col.push(
        row![editor_box, action_btn]
            .spacing(8)
            .align_y(Alignment::End),
    );

    let composer = container(composer_col)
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
        .width(Length::Fixed(app.ai_panel_shown_width()))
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
            container(
                text(format!("Autopilot · {label} · {mins:02}:{secs:02} left"))
                    .size(11.5)
                    .font(FONT_SEMIBOLD)
                    .color(warn)
                    .wrapping(text::Wrapping::None),
            )
            .width(Length::Fill)
            .clip(true),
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

    if !entry.steps.is_empty() {
        let mut steps_col = Column::new().spacing(5).width(Length::Fill);
        for (step_idx, step) in entry.steps.iter().enumerate() {
            let expanded = entry.expanded_steps.contains(&step_idx);
            steps_col = steps_col.push(view_agent_step_card(
                palette,
                step,
                expanded,
                Message::AiToggleStepExpand(msg_idx, step_idx),
            ));
        }
        card_col = card_col.push(steps_col);
    }

    if entry.commands.is_empty() {
        if entry.markdown_items.is_empty() {
            card_col = card_col.push(
                text(&entry.raw_content)
                    .size(12.5)
                    .color(palette.fg)
                    .wrapping(text::Wrapping::WordOrGlyph),
            );
        } else {
            let md_settings = markdown::Settings::with_text_size(12.5, app.theme());
            card_col = card_col.push(
                container(
                    markdown::view(&entry.markdown_items, md_settings)
                        .map(Message::NotesLinkClicked),
                )
                .width(Length::Fill)
                .clip(true),
            );
        }
    } else {
        let prose = strip_redundant_fenced_blocks(&entry.raw_content);
        if !prose.is_empty() {
            card_col = card_col.push(
                text(prose)
                    .size(12.5)
                    .color(palette.fg)
                    .wrapping(text::Wrapping::WordOrGlyph),
            );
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
        .clip(true)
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
                .color(palette.fg)
                .wrapping(text::Wrapping::WordOrGlyph),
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

fn tier_style(tier: CommandTier) -> (Color, &'static str) {
    match tier {
        CommandTier::Read => (Color::from_rgb8(0x22, 0xc5, 0x5e), "SAFE"),
        CommandTier::Change => (Color::from_rgb8(0x3b, 0x82, 0xf6), "MODERATE"),
        CommandTier::Destructive => (Color::from_rgb8(0xf5, 0x9e, 0x0b), "DANGEROUS"),
        CommandTier::Critical => (Color::from_rgb8(0xef, 0x44, 0x44), "CRITICAL"),
    }
}

fn view_diff_box<'a>(palette: Palette, diff: &str) -> Element<'a, Message> {
    let mut lines_col = Column::new().spacing(2).width(Length::Fill);
    for raw in diff.lines().take(180) {
        let color = if raw.starts_with("+++") || raw.starts_with("---") || raw.starts_with("@@") {
            Color::from_rgb8(0x38, 0xbd, 0xf8)
        } else if raw.starts_with('+') {
            Color::from_rgb8(0x22, 0xc5, 0x5e)
        } else if raw.starts_with('-') {
            palette.danger
        } else {
            palette.fg_muted
        };
        lines_col = lines_col.push(
            text(raw.to_string())
                .font(Font::MONOSPACE)
                .size(11.0)
                .color(color)
                .wrapping(text::Wrapping::WordOrGlyph),
        );
    }

    container(
        modern_scrollable(lines_col.padding(6), palette)
            .width(Length::Fill)
            .height(Length::Shrink),
    )
    .max_height(190.0)
    .width(Length::Fill)
    .clip(true)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg)),
        border: Border {
            color: palette.border,
            width: 1.0,
            radius: 6.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

fn view_agent_step_card<'a>(
    palette: Palette,
    step: &'a AgentStepRecord,
    expanded: bool,
    toggle_msg: Message,
) -> Element<'a, Message> {
    let sky = Color::from_rgb8(0x38, 0xbd, 0xf8);
    let (glyph, status_col) = match step.status {
        AgentStepStatus::Running => ("▶", sky),
        AgentStepStatus::WaitingApproval => ("⏸", Color::from_rgb8(0xf5, 0x9e, 0x0b)),
        AgentStepStatus::Completed => ("✓", Color::from_rgb8(0x22, 0xc5, 0x5e)),
        AgentStepStatus::Failed => ("✗", palette.danger),
        AgentStepStatus::Rejected => ("✕", Color::from_rgb8(0xf5, 0x9e, 0x0b)),
        AgentStepStatus::Stopped => ("■", palette.fg_muted),
    };
    let (tier_col, tier_lbl) = tier_style(step.tier);
    let has_details = !step.output_preview.is_empty() || step.diff_preview.is_some();

    let tier_pill = container(text(tier_lbl).size(9.5).font(FONT_SEMIBOLD).color(tier_col))
        .padding([1, 6])
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg_elev)),
            border: Border {
                width: 1.0,
                color: tier_col,
                radius: 4.0.into(),
            },
            ..container::Style::default()
        });

    let top_row = row![
        text(glyph).size(11.0).color(status_col),
        text(&step.tool_name)
            .size(11.0)
            .font(FONT_SEMIBOLD)
            .color(sky),
        space::horizontal(),
        tier_pill,
        icons::icon(
            if expanded {
                icons::CHEVRON_DOWN
            } else {
                icons::CHEVRON_RIGHT
            },
            11.0,
            palette.fg_muted,
        ),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    let target_text = if expanded {
        step.target.clone()
    } else {
        truncate_ellipsis(&step.target, 96)
    };
    let target_row = container(
        text(target_text)
            .size(11.0)
            .font(Font::MONOSPACE)
            .color(if expanded {
                palette.fg
            } else {
                palette.fg_muted
            })
            .wrapping(text::Wrapping::WordOrGlyph),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: 2.0,
        right: 0.0,
        bottom: 0.0,
        left: 16.0,
    })
    .clip(true);

    let header_btn = button(column![top_row, target_row].spacing(2).width(Length::Fill))
        .width(Length::Fill)
        .padding([6, 8])
        .on_press(toggle_msg)
        .style(move |_, status| button::Style {
            background: Some(Background::Color(
                if matches!(status, button::Status::Hovered) {
                    palette.hover
                } else {
                    palette.input_bg
                },
            )),
            border: Border {
                radius: 7.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        });

    let mut card = Column::new().spacing(6).push(header_btn);
    if expanded && has_details {
        if let Some(ref diff) = step.diff_preview {
            card = card.push(view_diff_box(palette, diff));
        }
        if !step.output_preview.is_empty() {
            card = card.push(
                container(
                    modern_scrollable(
                        text(&step.output_preview)
                            .font(Font::MONOSPACE)
                            .size(11.0)
                            .color(palette.fg_muted)
                            .wrapping(text::Wrapping::WordOrGlyph),
                        palette,
                    )
                    .width(Length::Fill)
                    .height(Length::Shrink),
                )
                .max_height(160.0)
                .width(Length::Fill)
                .clip(true)
                .padding(6)
                .style(move |_| container::Style {
                    background: Some(Background::Color(palette.bg)),
                    border: Border {
                        color: palette.border,
                        width: 1.0,
                        radius: 6.0.into(),
                    },
                    ..container::Style::default()
                }),
            );
        }
    }

    container(card)
        .width(Length::Fill)
        .clip(true)
        .padding(3)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.input_bg)),
            border: Border {
                color: palette.border,
                width: 1.0,
                radius: 8.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn view_approval_card<'a>(
    palette: Palette,
    pending: &'a AiPendingApprovalUi,
) -> Element<'a, Message> {
    let info = &pending.approval.info;
    let (tier_col, tier_lbl) = tier_style(info.tier);
    let is_critical = info.tier == CommandTier::Critical;
    let is_write = info.tool_name == "write_file";

    let header = row![
        container(
            text(tier_lbl)
                .size(10.0)
                .font(FONT_SEMIBOLD)
                .color(tier_col),
        )
        .padding([2, 7])
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg_elev)),
            border: Border {
                color: tier_col,
                width: 1.0,
                radius: 5.0.into(),
            },
            ..container::Style::default()
        }),
        text(format!("Approval Required · {}", info.tool_name))
            .size(11.5)
            .font(FONT_SEMIBOLD)
            .color(palette.fg)
            .width(Length::Fill),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let mut body = Column::new().spacing(8).push(header);

    if !info.reason.trim().is_empty() {
        body = body.push(text(&info.reason).size(11.5).color(palette.fg_muted));
    }

    if info.editable_command {
        body = body.push(
            text_input("Edit command before running…", &pending.command_draft)
                .on_input(Message::AiApprovalEditCommand)
                .font(Font::MONOSPACE)
                .size(12.0)
                .padding([7, 9])
                .width(Length::Fill),
        );
    } else {
        body = body.push(
            text(&info.target)
                .font(Font::MONOSPACE)
                .size(12.0)
                .color(palette.fg)
                .wrapping(text::Wrapping::WordOrGlyph),
        );
    }

    if let Some(ref diff) = info.diff_preview {
        body = body.push(view_diff_box(palette, diff));
    }

    if let Some(crit) = info.critical_reason {
        let note = match crit {
            CriticalReason::Unrecognized => {
                "Unrecognized syntax/binary — fail-closed review required"
            }
            CriticalReason::Dangerous => "High-risk or sensitive pattern — double-confirm required",
        };
        body = body.push(text(note).size(11.0).color(palette.danger));
    }

    let approve_label = if is_critical {
        if pending.armed_critical {
            "Confirm Critical"
        } else {
            "Arm Critical"
        }
    } else if is_write {
        "Apply Patch"
    } else {
        "Approve & Run"
    };
    let approve_bg = if is_critical {
        if pending.armed_critical {
            palette.danger
        } else {
            palette.bg_input
        }
    } else {
        palette.primary_btn
    };
    let approve_fg = if is_critical && !pending.armed_critical {
        palette.danger
    } else {
        Color::WHITE
    };

    let actions = row![
        space::horizontal(),
        pill_btn(
            None,
            "Reject",
            palette.bg_input,
            palette.hover,
            palette.fg,
            palette.border,
            Message::AiRejectPending,
        ),
        pill_btn(
            None,
            approve_label,
            approve_bg,
            palette.primary_btn_hover,
            approve_fg,
            if is_critical {
                palette.danger
            } else {
                Color::TRANSPARENT
            },
            Message::AiApprovePending,
        ),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    body = body.push(actions);

    container(body)
        .width(Length::Fill)
        .padding(11)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg_elev)),
            border: Border {
                color: tier_col,
                width: 1.5,
                radius: 9.0.into(),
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

    #[test]
    fn agent_step_card_renders_two_row_layout_without_panicking_on_long_commands() {
        let palette = Palette::for_mode(ThemeMode::Dark);
        let step = AgentStepRecord {
            id: "r1_t0".into(),
            round: 1,
            tool_name: "run_command".into(),
            target:
                "systemctl --no-pager --failed && journalctl -u unifi --no-pager -n 100 2>/dev/null"
                    .into(),
            reason: "Check failed units and recent service logs".into(),
            tier: CommandTier::Read,
            status: AgentStepStatus::Completed,
            exit_code: Some(0),
            output_preview: "0 loaded units listed.\n-- No entries --".into(),
            diff_preview: None,
        };
        let _collapsed =
            view_agent_step_card(palette, &step, false, Message::AiToggleLiveStepExpand(0));
        let _expanded =
            view_agent_step_card(palette, &step, true, Message::AiToggleLiveStepExpand(0));
    }
}
