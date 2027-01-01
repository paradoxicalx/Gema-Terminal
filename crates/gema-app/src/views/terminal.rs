//! Split-pane terminal view: 1:1 Lintas multi-pane TitleBar, 4-step ConnectionProgressView,
//! split target picker popover, translucent orange BroadcastBar, floating top-right Find overlay,
//! 1-bar icon-only 5-tab TerminalDrawer, dialog_shell PromptDialog modals, and flip-above Autocomplete.

use std::time::Instant;

use gema_ssh::ConnectionStep;
use gema_sync::share::ShareAccessMode;
use iced::widget::pane_grid::{self, Axis, PaneGrid};
use iced::widget::{
    button, canvas, column, container, mouse_area, row, space, stack, text, text_input, Column, Row,
};
use iced::{Alignment, Background, Border, Color, Element, Font, Length, Padding, Shadow, Vector};

use crate::fit_text::fit_text;
use crate::icons;
use crate::input::{shortcut_hint, ShortcutHint};
use crate::session_bridge::PromptKind;
use crate::state::{
    ActiveShareState, BroadcastScope, GemaApp, Message, PaneSession, PaneStatus, PromptModalState,
    SessionTab, SessionTarget, ShareModalState, SplitDropZone, TerminalDrawerTab,
};
use crate::terminal_view::{
    terminal_cell_metrics, TerminalCanvas, TERMINAL_PADDING_X, TERMINAL_PADDING_Y,
};
use crate::theme::{Palette, ThemeMode, TERMINAL_THEMES};
use crate::views::{
    centered_icon, dialog_shell, field_card_style, h_divider, modern_checkbox, modern_field,
    modern_input, modern_scrollable, pill_btn, primary_action_btn, search_input_box,
    transparent_btn, truncate_ellipsis, v_divider, FONT_BOLD, FONT_MEDIUM, FONT_SEMIBOLD,
    TERMINAL_DRAWER_WIDTH,
};

pub fn view_session_tab<'a>(
    app: &'a GemaApp,
    palette: Palette,
    tab_id: u64,
) -> Element<'a, Message> {
    let Some(tab) = app.sessions.iter().find(|t| t.id == tab_id) else {
        return container(text("Session closed").color(palette.fg_muted))
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .into();
    };

    let multi_pane = tab.panes.len() > 1;
    let pane_grid = PaneGrid::new(&tab.panes, |pane, session, _is_maximized| {
        let is_focused = pane == tab.focused_pane;
        let is_broadcast_target = app.is_pane_broadcast_target(tab.id, session.id);
        let term_theme = app.resolve_pane_theme(session);
        let pane_bg = if matches!(
            session.status,
            PaneStatus::Connecting(_) | PaneStatus::Failed(_)
        ) && !session.ever_ready
        {
            palette.bg
        } else {
            term_theme.background
        };

        let mut content =
            pane_grid::Content::new(view_pane_body(app, palette, tab, pane, session, is_focused))
                .style(move |_| container::Style {
                    background: Some(Background::Color(pane_bg)),
                    border: Border {
                        width: if is_broadcast_target {
                            1.5
                        } else if is_focused && multi_pane {
                            1.0
                        } else {
                            0.0
                        },
                        color: if is_broadcast_target {
                            palette.warn
                        } else if is_focused {
                            palette.accent
                        } else {
                            palette.border
                        },
                        radius: 0.0.into(),
                    },
                    ..container::Style::default()
                });

        if multi_pane {
            let dot_color = match &session.status {
                PaneStatus::Connected => palette.ok,
                PaneStatus::Connecting(_) => palette.warn,
                PaneStatus::Failed(_) => palette.danger,
                PaneStatus::Exited(_) | PaneStatus::Waiting => palette.fg_muted,
            };
            let title_row = container(
                row![
                    container(space::horizontal().width(Length::Fixed(7.0)))
                        .width(Length::Fixed(7.0))
                        .height(Length::Fixed(7.0))
                        .style(move |_| container::Style {
                            background: Some(Background::Color(dot_color)),
                            border: Border {
                                radius: 4.0.into(),
                                ..Border::default()
                            },
                            ..container::Style::default()
                        }),
                    text(&session.title)
                        .size(12.0)
                        .font(if is_focused {
                            FONT_SEMIBOLD
                        } else {
                            FONT_MEDIUM
                        })
                        .color(if is_focused {
                            palette.fg
                        } else {
                            palette.fg_muted
                        })
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(7)
                .align_y(Alignment::Center),
            )
            .height(Length::Fixed(24.0))
            .align_y(Alignment::Center);

            let controls = row![
                button(icons::icon(icons::EXTERNAL_LINK, 12.0, palette.fg_muted))
                    .padding([3, 5])
                    .on_press(Message::DetachPaneToNewTab(tab.id, pane))
                    .style(transparent_btn(palette)),
                button(icons::icon(icons::COLUMNS, 13.0, palette.fg_muted))
                    .padding([3, 5])
                    .on_press(Message::OpenSplitTargetMenu(tab.id, pane, Axis::Vertical))
                    .style(transparent_btn(palette)),
                button(icons::icon(icons::ROWS, 13.0, palette.fg_muted))
                    .padding([3, 5])
                    .on_press(Message::OpenSplitTargetMenu(tab.id, pane, Axis::Horizontal))
                    .style(transparent_btn(palette)),
                button(icons::icon(icons::CLOSE, 13.0, palette.fg_muted))
                    .padding([3, 5])
                    .on_press(Message::PaneCloseTarget(tab.id, pane))
                    .style(transparent_btn(palette)),
            ]
            .spacing(2)
            .align_y(Alignment::Center);

            let title_bar = pane_grid::TitleBar::new(title_row)
                .controls(Element::from(controls))
                .always_show_controls()
                .padding([3, 8])
                .style(move |_| container::Style {
                    background: Some(Background::Color(if is_focused {
                        palette.bg_elev
                    } else {
                        palette.bg_sidebar
                    })),
                    border: Border {
                        width: 1.0,
                        color: palette.border,
                        radius: 0.0.into(),
                    },
                    ..container::Style::default()
                });
            content = content.title_bar(title_bar);
        }

        content
    })
    .width(Length::Fill)
    .height(Length::Fill)
    .spacing(2)
    .on_click(move |pane| Message::PaneClicked(tab_id, pane))
    .on_drag(move |drag| Message::PaneDragged(tab_id, drag))
    .on_resize(6, move |resize| Message::PaneResized(tab_id, resize));

    let mut main_col = Column::new().width(Length::Fill).height(Length::Fill);
    if app.broadcast.enabled {
        main_col = main_col.push(view_broadcast_banner(app, palette, tab_id));
    }
    if let Some(focused) = tab.panes.get(tab.focused_pane) {
        if let Some(share) = app.active_shares.get(&focused.id) {
            main_col = main_col.push(view_share_banner(focused.id, share, palette));
        }
    }
    main_col = main_col.push(pane_grid);

    let main_area: Element<'a, Message> = if app
        .split_menu
        .is_some_and(|(menu_tab, _, _)| menu_tab == tab_id)
    {
        stack![main_col, view_split_target_menu(app, palette)]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    } else {
        main_col.into()
    };

    let mut row_layout = row![container(main_area)
        .width(Length::Fill)
        .height(Length::Fill)]
    .width(Length::Fill)
    .height(Length::Fill);
    if app.terminal_drawer_open {
        row_layout = row_layout
            .push(v_divider(palette.drawer_border))
            .push(view_terminal_drawer(app, palette, tab));
    }
    row_layout.into()
}

fn view_split_target_menu<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let q = app.split_menu_search.trim().to_ascii_lowercase();
    let heading = match app.split_menu.map(|(_, _, axis)| axis) {
        Some(Axis::Vertical) => "Split Right",
        Some(Axis::Horizontal) => "Split Down",
        None => "Split Terminal",
    };
    let mut host_list = Column::new().spacing(2).width(Length::Fill);
    for host in &app.hosts {
        if !q.is_empty()
            && !host.label.to_ascii_lowercase().contains(&q)
            && !host.address.to_ascii_lowercase().contains(&q)
        {
            continue;
        }
        let hid = host.id.clone();
        let addr_meta = match host.username.as_deref().filter(|u| !u.trim().is_empty()) {
            Some(u) => format!("{u}@{}", host.address),
            None => host.address.clone(),
        };
        host_list = host_list.push(
            button(
                row![
                    icons::icon(icons::SERVER, 13.0, palette.accent),
                    column![
                        fit_text(&host.label)
                            .size(12.0)
                            .font(FONT_MEDIUM)
                            .color(palette.fg),
                        fit_text(&addr_meta).size(10.5).color(palette.fg_muted),
                    ]
                    .spacing(1),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([6, 8])
            .on_press(Message::SplitWithHost(hid))
            .style(transparent_btn(palette)),
        );
    }

    let menu_bg = if palette.mode == ThemeMode::Dark {
        Color::from_rgb8(0x1b, 0x20, 0x2c)
    } else {
        palette.bg_elev
    };

    let header_row = row![
        text(heading)
            .size(12.5)
            .font(FONT_SEMIBOLD)
            .color(palette.fg),
        space::horizontal(),
        button(icons::icon(icons::CLOSE, 13.0, palette.fg_muted))
            .padding([2, 4])
            .on_press(Message::CloseSplitTargetMenu)
            .style(transparent_btn(palette)),
    ]
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let popover = container(
        column![
            header_row,
            h_divider(palette.border),
            button(
                row![
                    icons::icon(icons::TERMINAL_PROMPT, 14.0, palette.accent),
                    text("Local terminal")
                        .size(12.5)
                        .font(FONT_MEDIUM)
                        .color(palette.fg),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([7, 8])
            .on_press(Message::SplitWithLocal)
            .style(transparent_btn(palette)),
            button(
                row![
                    icons::icon(icons::COPY, 14.0, palette.accent),
                    text("Duplicate session")
                        .size(12.5)
                        .font(FONT_MEDIUM)
                        .color(palette.fg),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([7, 8])
            .on_press(Message::SplitWithDuplicate)
            .style(transparent_btn(palette)),
            h_divider(palette.border),
            text("FROM VAULT HOSTS")
                .size(10.5)
                .font(FONT_SEMIBOLD)
                .color(palette.fg_muted),
            search_input_box(
                "Filter hosts…",
                &app.split_menu_search,
                260.0,
                palette,
                Message::SplitTargetSearchChanged,
            ),
            container(
                modern_scrollable(host_list, palette)
                    .width(Length::Fill)
                    .height(Length::Shrink),
            )
            .max_height(140.0)
            .width(Length::Fill),
        ]
        .spacing(6),
    )
    .width(Length::Fixed(290.0))
    .padding(12)
    .style(move |_| container::Style {
        background: Some(Background::Color(menu_bg)),
        border: Border {
            color: palette.border,
            width: 1.0,
            radius: 10.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.40),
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
    .on_press(Message::CloseSplitTargetMenu);

    let overlay = container(
        row![
            space::horizontal(),
            container(popover).padding(Padding {
                top: 38.0,
                right: 14.0,
                bottom: 0.0,
                left: 0.0,
            }),
        ]
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill);

    stack![backdrop, overlay]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

pub(crate) fn compute_split_drop_zone(
    bounds: iced::Rectangle,
    cursor_pos: iced::Point,
) -> SplitDropZone {
    let w = bounds.width.max(1.0);
    let h = bounds.height.max(1.0);
    let x_ratio = ((cursor_pos.x - bounds.x) / w).clamp(0.0, 1.0);
    let y_ratio = ((cursor_pos.y - bounds.y) / h).clamp(0.0, 1.0);
    let dist_left = x_ratio;
    let dist_right = 1.0 - x_ratio;
    let dist_top = y_ratio;
    let dist_bottom = 1.0 - y_ratio;
    let min_dist = dist_left.min(dist_right).min(dist_top).min(dist_bottom);
    if min_dist == dist_left {
        SplitDropZone::Left
    } else if min_dist == dist_right {
        SplitDropZone::Right
    } else if min_dist == dist_top {
        SplitDropZone::Top
    } else {
        SplitDropZone::Bottom
    }
}

struct SplitDropOverlayCanvas {
    tab_id: u64,
    pane: pane_grid::Pane,
    hovered_zone: Option<SplitDropZone>,
    accent: Color,
}

impl canvas::Program<Message> for SplitDropOverlayCanvas {
    type State = ();

    fn update(
        &self,
        _state: &mut Self::State,
        event: &canvas::Event,
        bounds: iced::Rectangle,
        cursor: iced::mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        if let canvas::Event::Mouse(iced::mouse::Event::CursorMoved { .. }) = event {
            if let Some(pos) = cursor.position_in(bounds) {
                let abs_pos = iced::Point::new(bounds.x + pos.x, bounds.y + pos.y);
                let zone = compute_split_drop_zone(bounds, abs_pos);
                if self.hovered_zone != Some(zone) {
                    return Some(canvas::Action::publish(Message::TabDragHoverPane {
                        tab_id: self.tab_id,
                        pane: self.pane,
                        zone,
                    }));
                }
            } else if self.hovered_zone.is_some() {
                return Some(canvas::Action::publish(Message::TabDragLeavePane(
                    self.tab_id,
                    self.pane,
                )));
            }
        }
        None
    }

    fn mouse_interaction(
        &self,
        _state: &Self::State,
        _bounds: iced::Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> iced::mouse::Interaction {
        iced::mouse::Interaction::Grabbing
    }

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &iced::Theme,
        bounds: iced::Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let guide_pad = 8.0;
        let guide_path = canvas::Path::rounded_rectangle(
            iced::Point::new(guide_pad, guide_pad),
            iced::Size::new(
                (bounds.width - guide_pad * 2.0).max(1.0),
                (bounds.height - guide_pad * 2.0).max(1.0),
            ),
            iced::border::Radius::from(8.0),
        );
        frame.fill(
            &guide_path,
            Color {
                a: 0.04,
                ..self.accent
            },
        );
        frame.stroke(
            &guide_path,
            canvas::Stroke::default()
                .with_color(Color {
                    a: 0.35,
                    ..self.accent
                })
                .with_width(1.5),
        );

        let Some(zone) = self.hovered_zone else {
            return vec![frame.into_geometry()];
        };
        let (rx, ry, rw, rh) = match zone {
            SplitDropZone::Left => (0.0, 0.0, bounds.width * 0.5, bounds.height),
            SplitDropZone::Right => (bounds.width * 0.5, 0.0, bounds.width * 0.5, bounds.height),
            SplitDropZone::Top => (0.0, 0.0, bounds.width, bounds.height * 0.5),
            SplitDropZone::Bottom => (0.0, bounds.height * 0.5, bounds.width, bounds.height * 0.5),
        };
        let inset = 6.0;
        let zone_path = canvas::Path::rounded_rectangle(
            iced::Point::new(rx + inset, ry + inset),
            iced::Size::new((rw - inset * 2.0).max(1.0), (rh - inset * 2.0).max(1.0)),
            iced::border::Radius::from(8.0),
        );
        frame.fill(
            &zone_path,
            Color {
                a: 0.24,
                ..self.accent
            },
        );
        frame.stroke(
            &zone_path,
            canvas::Stroke::default()
                .with_color(self.accent)
                .with_width(2.5),
        );

        let pill_w = 118.0_f32.min((rw - 16.0).max(60.0));
        let pill_h = 30.0_f32.min((rh - 16.0).max(20.0));
        let pill_x = rx + (rw - pill_w) * 0.5;
        let pill_y = ry + (rh - pill_h) * 0.5;
        let pill_shadow = canvas::Path::rounded_rectangle(
            iced::Point::new(pill_x, pill_y + 3.0),
            iced::Size::new(pill_w, pill_h),
            iced::border::Radius::from(15.0),
        );
        frame.fill(&pill_shadow, Color::from_rgba(0.0, 0.0, 0.0, 0.35));
        let pill_path = canvas::Path::rounded_rectangle(
            iced::Point::new(pill_x, pill_y),
            iced::Size::new(pill_w, pill_h),
            iced::border::Radius::from(15.0),
        );
        frame.fill(&pill_path, self.accent);
        frame.fill_text(canvas::Text {
            content: zone.label().to_string(),
            position: iced::Point::new(rx + rw * 0.5, ry + rh * 0.5),
            color: Color::WHITE,
            size: iced::Pixels(13.0),
            font: FONT_SEMIBOLD,
            align_x: iced::alignment::Horizontal::Center.into(),
            align_y: iced::alignment::Vertical::Center,
            ..canvas::Text::default()
        });
        vec![frame.into_geometry()]
    }
}

fn view_connection_logs_box<'a>(
    logs: &'a [String],
    palette: Palette,
    width: f32,
) -> Element<'a, Message> {
    let mut log_col = Column::new().spacing(4).width(Length::Fill);
    if logs.is_empty() {
        log_col = log_col.push(
            text("Waiting for connection events…")
                .size(11.5)
                .font(Font::MONOSPACE)
                .color(palette.fg_muted),
        );
    } else {
        for line in logs {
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
    }

    container(
        modern_scrollable(log_col, palette)
            .width(Length::Fill)
            .height(Length::Shrink),
    )
    .width(Length::Fixed(width))
    .max_height(180.0)
    .padding([12, 14])
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_elev)),
        border: Border {
            color: palette.border,
            width: 1.0,
            radius: 10.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

fn view_pane_body<'a>(
    app: &'a GemaApp,
    palette: Palette,
    tab: &'a SessionTab,
    pane: pane_grid::Pane,
    session: &'a PaneSession,
    is_focused: bool,
) -> Element<'a, Message> {
    let tab_id = tab.id;
    let body: Element<'a, Message> =
        view_pane_body_inner(app, palette, tab, pane, session, is_focused);
    if let Some(drag) = &app.tab_drag {
        if drag.active && drag.source_tab_id != tab_id {
            let hovered_zone = match drag.hovered_pane {
                Some((t, p, z)) if t == tab_id && p == pane => Some(z),
                _ => None,
            };
            return stack![
                body,
                canvas(SplitDropOverlayCanvas {
                    tab_id,
                    pane,
                    hovered_zone,
                    accent: palette.accent,
                })
                .width(Length::Fill)
                .height(Length::Fill)
            ]
            .width(Length::Fill)
            .height(Length::Fill)
            .into();
        }
    }
    body
}

fn view_pane_body_inner<'a>(
    app: &'a GemaApp,
    palette: Palette,
    tab: &'a SessionTab,
    pane: pane_grid::Pane,
    session: &'a PaneSession,
    is_focused: bool,
) -> Element<'a, Message> {
    let term_theme = app.resolve_pane_theme(session);
    match &session.status {
        PaneStatus::Connecting(progress) => {
            let steps = ["Connecting", "Host Key", "Auth", "Shell"];
            let active_idx = match progress.step {
                ConnectionStep::Connecting => 0,
                ConnectionStep::Handshake => 1,
                ConnectionStep::Authenticating => 2,
                ConnectionStep::OpeningShell | ConnectionStep::Ready => 3,
            };

            let mut stepper = Row::new().spacing(0).align_y(Alignment::Center);
            for (idx, label) in steps.iter().enumerate() {
                let done = idx < active_idx;
                let active = idx == active_idx;
                let node_bg = if done {
                    Color::from_rgb8(0x10, 0xb9, 0x81)
                } else if active {
                    Color::from_rgb8(0x1d, 0x72, 0xfe)
                } else {
                    palette.bg_input
                };
                let inner_el: Element<'a, Message> = if done {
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

                let circle = container(inner_el)
                    .width(Length::Fixed(24.0))
                    .height(Length::Fixed(24.0))
                    .center_x(Length::Fixed(24.0))
                    .center_y(Length::Fixed(24.0))
                    .style(move |_| container::Style {
                        background: Some(Background::Color(node_bg)),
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
                if idx + 1 < steps.len() {
                    let line_col = if done {
                        Color::from_rgb8(0x10, 0xb9, 0x81)
                    } else {
                        palette.border
                    };
                    stepper = stepper.push(
                        container(space::horizontal())
                            .width(Length::Fixed(46.0))
                            .height(Length::Fixed(2.0))
                            .style(move |_| container::Style {
                                background: Some(Background::Color(line_col)),
                                ..container::Style::default()
                            }),
                    );
                }
            }

            let center_box = column![
                text(format!("Connecting to {}", session.title))
                    .size(16.0)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg),
                text(&progress.message).size(12.5).color(palette.fg_muted),
                stepper,
                view_connection_logs_box(&session.connection_logs, palette, 460.0),
                container(pill_btn(
                    None,
                    "Cancel",
                    palette.bg_input,
                    palette.hover,
                    palette.fg,
                    palette.border,
                    Message::PaneCloseTarget(tab.id, pane),
                ))
                .padding(Padding {
                    top: 6.0,
                    right: 0.0,
                    bottom: 0.0,
                    left: 0.0,
                }),
            ]
            .spacing(14)
            .align_x(Alignment::Center);

            container(center_box)
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(palette.bg)),
                    ..container::Style::default()
                })
                .into()
        }
        PaneStatus::Failed(err_msg) => {
            let tab_id = tab.id;
            let pane_id = session.id;
            let mut action_btns = Row::new()
                .spacing(10)
                .align_y(Alignment::Center)
                .push(pill_btn(
                    Some(icons::REFRESH),
                    "Reconnect",
                    palette.primary_btn,
                    palette.primary_btn_hover,
                    Color::WHITE,
                    Color::TRANSPARENT,
                    Message::ReconnectPane(tab_id, pane_id),
                ));
            if let SessionTarget::SavedHost(host_id) = &session.target {
                action_btns = action_btns.push(pill_btn(
                    Some(icons::PENCIL),
                    "Edit host",
                    palette.bg_input,
                    palette.hover,
                    palette.fg,
                    palette.border,
                    Message::EditFailedHost(host_id.clone()),
                ));
            }
            action_btns = action_btns.push(pill_btn(
                Some(icons::CLOSE),
                "Close",
                palette.bg_input,
                palette.hover,
                palette.fg,
                palette.border,
                Message::PaneCloseTarget(tab_id, pane),
            ));

            let unboxed = container(
                column![
                    icons::icon(icons::ALERT_TRIANGLE, 36.0, palette.danger),
                    text(format!("Failed to connect to {}", session.title))
                        .size(16.5)
                        .font(FONT_SEMIBOLD)
                        .color(palette.fg),
                    text(err_msg)
                        .size(12.5)
                        .font(Font::MONOSPACE)
                        .color(palette.danger),
                    view_connection_logs_box(&session.connection_logs, palette, 540.0),
                    action_btns,
                ]
                .spacing(12)
                .align_x(Alignment::Center),
            )
            .width(Length::Fixed(560.0));

            container(unboxed)
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(palette.bg)),
                    ..container::Style::default()
                })
                .into()
        }
        PaneStatus::Connected | PaneStatus::Exited(_) | PaneStatus::Waiting => {
            let tab_id = tab.id;
            let term_kbd_focused = app.terminal_receives_keyboard(is_focused, session.find.open);
            let show_autocomplete = term_kbd_focused
                && app.settings.terminal_autocomplete
                && !session.snapshot.is_alt_screen
                && !session.autocomplete.suggestions.is_empty();

            let term_canvas: Element<'_, crate::terminal_view::TerminalMessage> =
                canvas(TerminalCanvas {
                    pane,
                    is_focused: term_kbd_focused,
                    autocomplete_open: show_autocomplete,
                    autocomplete_navigating: show_autocomplete && session.autocomplete.navigating,
                    font: &app.terminal_font,
                    font_size: f32::from(app.settings.terminal_font_size),
                    line_height: app.settings.terminal_line_height,
                    cursor_style: app.settings.cursor_style,
                    cursor_blink_visible: app.cursor_blink_on || !app.settings.cursor_blink,
                    backspace: session.backspace,
                    terminal_theme: term_theme,
                    search_matches: &session.find.matches,
                    active_search_match: session.find.current_index,
                    snapshot: &session.snapshot,
                    cache: &session.cache,
                })
                .width(Length::Fill)
                .height(Length::Fill)
                .into();

            let term_mapped = term_canvas.map(move |m| Message::Terminal(tab_id, m));
            let mut layers: Vec<Element<'a, Message>> = vec![term_mapped];

            if show_autocomplete {
                layers.push(view_autocomplete_popup(app, palette, tab_id, pane, session));
            }
            if session.find.open {
                let find_overlay = container(view_find_bar(palette, tab_id, pane, session))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .padding([10, 18])
                    .align_x(Alignment::End)
                    .align_y(Alignment::Start);
                layers.push(find_overlay.into());
            }

            let term_layer: Element<'a, Message> = if layers.len() == 1 {
                layers.pop().unwrap()
            } else {
                stack(layers)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .into()
            };

            let mut col = Column::new()
                .width(Length::Fill)
                .height(Length::Fill)
                .push(term_layer);

            if let Some(at) = session.retry.and_then(|retry| retry.at) {
                let seconds = at.saturating_duration_since(Instant::now()).as_secs() + 1;
                let banner = container(
                    row![
                        icons::icon(icons::ALERT_TRIANGLE, 14.0, palette.warn),
                        text(format!("Connection lost. Trying again in {seconds} s"))
                            .size(12.5)
                            .font(FONT_MEDIUM)
                            .color(palette.fg)
                            .width(Length::Fill),
                        pill_btn(
                            Some(icons::REFRESH),
                            "Try now",
                            palette.primary_btn,
                            palette.primary_btn_hover,
                            Color::WHITE,
                            Color::TRANSPARENT,
                            Message::ReconnectPane(tab_id, session.id),
                        ),
                        pill_btn(
                            None,
                            "Stop",
                            palette.bg_input,
                            palette.hover,
                            palette.fg,
                            palette.border,
                            Message::StopRetrying(tab_id, session.id),
                        ),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([8, 14])
                .style(move |_| container::Style {
                    background: Some(Background::Color(palette.bg_elev)),
                    border: Border {
                        width: 1.0,
                        color: palette.border,
                        radius: 0.0.into(),
                    },
                    ..container::Style::default()
                });
                col = col.push(banner);
            } else if session.reconnecting {
                let recon_banner = container(
                    row![
                        icons::icon(icons::REFRESH, 13.5, palette.accent),
                        text(format!("Reconnecting to {}…", session.title))
                            .size(12.5)
                            .font(FONT_MEDIUM)
                            .color(palette.fg),
                        space::horizontal(),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([8, 14])
                .style(move |_| container::Style {
                    background: Some(Background::Color(palette.bg_elev)),
                    border: Border {
                        width: 1.0,
                        color: palette.border,
                        radius: 0.0.into(),
                    },
                    ..container::Style::default()
                });
                col = col.push(recon_banner);
            } else if let PaneStatus::Exited(code) = session.status {
                let banner = container(
                    row![
                        icons::icon(icons::ALERT_TRIANGLE, 14.0, palette.danger),
                        text(format!("Session ended (exit status {:?})", code))
                            .size(12.5)
                            .font(FONT_MEDIUM)
                            .color(palette.fg),
                        space::horizontal(),
                        pill_btn(
                            Some(icons::REFRESH),
                            "Reconnect",
                            palette.primary_btn,
                            palette.primary_btn_hover,
                            Color::WHITE,
                            Color::TRANSPARENT,
                            Message::ReconnectPane(tab_id, session.id),
                        ),
                        pill_btn(
                            None,
                            "Close",
                            palette.bg_input,
                            palette.hover,
                            palette.fg,
                            palette.border,
                            Message::PaneCloseTarget(tab_id, pane),
                        ),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([8, 14])
                .style(move |_| container::Style {
                    background: Some(Background::Color(palette.danger_bg)),
                    border: Border {
                        width: 1.0,
                        color: Color::from_rgba(0.94, 0.27, 0.27, 0.35),
                        radius: 0.0.into(),
                    },
                    ..container::Style::default()
                });
                col = col.push(banner);
            }

            col.into()
        }
    }
}

fn view_terminal_drawer<'a>(
    app: &'a GemaApp,
    palette: Palette,
    tab: &'a SessionTab,
) -> Element<'a, Message> {
    let focused = tab.panes.get(tab.focused_pane);
    let pane_id = focused.map(|p| p.id).unwrap_or(0);

    let drawer_bg = if palette.mode == ThemeMode::Dark {
        Color::from_rgb8(0x19, 0x1c, 0x26)
    } else {
        Color::from_rgb8(0xf1, 0xf3, 0xf7)
    };
    let active_tab_bg = if palette.mode == ThemeMode::Dark {
        Color::from_rgba(1.0, 1.0, 1.0, 0.16)
    } else {
        Color::from_rgb8(0xe2, 0xe8, 0xf0)
    };

    let icon_tab = |kind: TerminalDrawerTab, icon_bytes: &'static [u8]| -> Element<'a, Message> {
        let active = app.terminal_drawer_tab == kind;
        button(centered_icon(
            icon_bytes,
            16.0,
            if active { palette.fg } else { palette.fg_muted },
        ))
        .width(Length::Fixed(34.0))
        .height(Length::Fixed(34.0))
        .padding(0)
        .on_press(Message::SelectTerminalDrawerTab(kind))
        .style(move |_, status| button::Style {
            background: Some(Background::Color(if active {
                active_tab_bg
            } else if matches!(status, button::Status::Hovered) {
                palette.hover
            } else {
                Color::TRANSPARENT
            })),
            border: Border {
                radius: 8.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        })
        .into()
    };

    let single_header = container(
        row![
            icon_tab(TerminalDrawerTab::Actions, icons::ROCKET),
            icon_tab(TerminalDrawerTab::Snippets, icons::BRACES),
            icon_tab(TerminalDrawerTab::History, icons::CLOCK),
            icon_tab(TerminalDrawerTab::Metrics, icons::ACTIVITY),
            icon_tab(TerminalDrawerTab::Themes, icons::PALETTE),
            space::horizontal(),
            button(centered_icon(icons::CLOSE, 15.0, palette.fg_muted))
                .width(Length::Fixed(32.0))
                .height(Length::Fixed(32.0))
                .padding(0)
                .on_press(Message::ToggleTerminalDrawer)
                .style(transparent_btn(palette)),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .height(Length::Fixed(48.0))
    .padding([8, 12])
    .width(Length::Fill)
    .align_y(Alignment::Center);

    let tab_content: Element<'a, Message> = match app.terminal_drawer_tab {
        TerminalDrawerTab::Actions => {
            let cyan_icon = Color::from_rgb8(0x38, 0xbd, 0xf8);
            let split_tile = |icon_bytes: &'static [u8],
                              title: &'static str,
                              shortcut: &'static str,
                              axis: Axis|
             -> Element<'a, Message> {
                button(
                    column![
                        icons::icon(icon_bytes, 16.0, cyan_icon),
                        text(title).size(12.5).font(FONT_SEMIBOLD).color(palette.fg),
                        text(shortcut).size(10.5).color(palette.fg_muted),
                    ]
                    .spacing(4),
                )
                .padding([10, 12])
                .width(Length::FillPortion(1))
                .on_press(Message::OpenSplitTargetMenu(tab.id, tab.focused_pane, axis))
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
            };

            let is_macos = cfg!(target_os = "macos");
            let split_grid = row![
                split_tile(
                    icons::COLUMNS,
                    "Split right",
                    shortcut_hint(ShortcutHint::SplitRight, is_macos),
                    Axis::Vertical
                ),
                split_tile(
                    icons::ROWS,
                    "Split down",
                    shortcut_hint(ShortcutHint::SplitDown, is_macos),
                    Axis::Horizontal
                ),
            ]
            .spacing(8)
            .width(Length::Fill);

            let action_row = |icon_bytes: &'static [u8],
                              label: &'static str,
                              danger: bool,
                              msg: Message|
             -> Element<'a, Message> {
                let col_fg = if danger { palette.danger } else { palette.fg };
                let ic_col = if danger {
                    palette.danger
                } else {
                    palette.fg_muted
                };
                button(
                    row![
                        icons::icon(icon_bytes, 15.0, ic_col),
                        text(label).size(13.0).font(FONT_MEDIUM).color(col_fg),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([9, 10])
                .on_press(msg)
                .style(move |_, status| button::Style {
                    background: Some(Background::Color(
                        if matches!(status, button::Status::Hovered) {
                            if danger {
                                palette.danger_bg
                            } else {
                                palette.hover
                            }
                        } else {
                            Color::TRANSPARENT
                        },
                    )),
                    border: Border {
                        radius: 8.0.into(),
                        ..Border::default()
                    },
                    ..button::Style::default()
                })
                .into()
            };

            let is_quick = focused.is_some_and(|p| {
                matches!(
                    p.target,
                    SessionTarget::QuickSsh { .. }
                        | SessionTarget::QuickMosh { .. }
                        | SessionTarget::QuickTelnet { .. }
                )
            });

            let mut list_col = Column::new()
                .spacing(2)
                .push(action_row(
                    icons::RADIO,
                    if app.broadcast.enabled {
                        "Turn off broadcast input"
                    } else {
                        "Broadcast input"
                    },
                    false,
                    Message::ToggleBroadcast,
                ))
                .push(action_row(
                    icons::COPY,
                    "Duplicate session",
                    false,
                    Message::DuplicateFocusedSession,
                ));
            if is_quick {
                list_col = list_col.push(action_row(
                    icons::STAR,
                    "Save host to Vault",
                    false,
                    Message::SaveQuickConnectHost,
                ));
            }
            list_col = list_col
                .push(action_row(
                    icons::SEARCH,
                    "Find in terminal",
                    false,
                    Message::TogglePaneFind(tab.id, tab.focused_pane),
                ))
                .push(action_row(
                    icons::REFRESH,
                    "Reconnect session",
                    false,
                    Message::ReconnectPane(tab.id, pane_id),
                ))
                .push(h_divider(palette.border))
                .push(action_row(
                    icons::CLOSE,
                    "Close pane",
                    true,
                    Message::CloseActivePane,
                ));

            column![split_grid, h_divider(palette.border), list_col]
                .spacing(12)
                .into()
        }
        TerminalDrawerTab::Snippets => {
            let sq = app.drawer_snippet_search.trim().to_ascii_lowercase();
            let search = search_input_box(
                "Search snippets…",
                &app.drawer_snippet_search,
                296.0,
                palette,
                Message::DrawerSnippetSearchChanged,
            );
            let mut col = Column::new().spacing(8).push(search);
            let filtered: Vec<_> = app
                .snippets
                .iter()
                .filter(|s| {
                    sq.is_empty()
                        || s.label.to_ascii_lowercase().contains(&sq)
                        || s.text.to_ascii_lowercase().contains(&sq)
                        || s.tags.iter().any(|t| t.to_ascii_lowercase().contains(&sq))
                })
                .collect();

            if filtered.is_empty() {
                col = col.push(
                    container(
                        column![
                            text("No matching snippets.")
                                .size(12.5)
                                .color(palette.fg_muted),
                            pill_btn(
                                Some(icons::BRACES),
                                "Manage snippets in Vault",
                                palette.bg_input,
                                palette.hover,
                                palette.accent,
                                palette.border,
                                Message::OpenVaultSnippets,
                            ),
                        ]
                        .spacing(8)
                        .align_x(Alignment::Center),
                    )
                    .padding(16)
                    .width(Length::Fill)
                    .center_x(Length::Fill),
                );
            } else {
                for s in filtered {
                    let preview = s.text.lines().next().unwrap_or("").trim();
                    let mut top_row = row![text(&s.label)
                        .size(12.5)
                        .font(FONT_SEMIBOLD)
                        .color(palette.fg)
                        .width(Length::Fill),]
                    .spacing(6)
                    .align_y(Alignment::Center);
                    if let Some(tag) = s.tags.first() {
                        top_row = top_row.push(
                            container(text(tag).size(10.0).color(palette.accent))
                                .padding([1, 6])
                                .style(move |_| container::Style {
                                    background: Some(Background::Color(palette.selected)),
                                    border: Border {
                                        radius: 4.0.into(),
                                        ..Border::default()
                                    },
                                    ..container::Style::default()
                                }),
                        );
                    }
                    let card_btn = button(
                        row![
                            column![
                                top_row,
                                fit_text(preview)
                                    .size(11.0)
                                    .font(Font::MONOSPACE)
                                    .color(palette.fg_muted),
                            ]
                            .spacing(3)
                            .width(Length::Fill),
                            button(centered_icon(icons::COPY, 13.0, palette.fg_muted))
                                .width(Length::Fixed(26.0))
                                .height(Length::Fixed(26.0))
                                .padding(0)
                                .on_press(Message::CopySnippet(s.id.clone()))
                                .style(transparent_btn(palette)),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([8, 10])
                    .on_press(Message::RunSnippetInActivePane(s.id.clone()))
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
                    });
                    col = col.push(card_btn);
                }
            }
            col.into()
        }
        TerminalDrawerTab::History => {
            let (sess_title, sess_type, status_label, status_color) = match focused {
                Some(p) => {
                    let kind = match p.target {
                        SessionTarget::Local => "Local PTY",
                        SessionTarget::SavedHost(_) | SessionTarget::QuickSsh { .. } => "SSH",
                        SessionTarget::QuickMosh { .. } => "Mosh",
                        SessionTarget::QuickTelnet { .. } => "Telnet",
                        SessionTarget::Serial(_) => "Serial",
                    };
                    let (st, col) = match &p.status {
                        PaneStatus::Connected => ("Connected", palette.ok),
                        PaneStatus::Connecting(_) => ("Connecting", palette.warn),
                        PaneStatus::Failed(_) => ("Failed", palette.danger),
                        PaneStatus::Exited(_) => ("Exited", palette.fg_muted),
                        PaneStatus::Waiting => ("Not connected", palette.fg_muted),
                    };
                    (p.title.as_str(), kind, st, col)
                }
                None => ("None", "—", "Idle", palette.fg_muted),
            };

            let info_card = container(
                column![
                    text("Session Info")
                        .size(12.0)
                        .font(FONT_SEMIBOLD)
                        .color(palette.fg_muted),
                    row![
                        text("Title")
                            .size(12.0)
                            .color(palette.fg_muted)
                            .width(Length::Fixed(64.0)),
                        fit_text(sess_title)
                            .size(12.0)
                            .font(FONT_MEDIUM)
                            .color(palette.fg),
                    ],
                    row![
                        text("Type")
                            .size(12.0)
                            .color(palette.fg_muted)
                            .width(Length::Fixed(64.0)),
                        text(sess_type).size(12.0).color(palette.fg),
                    ],
                    row![
                        text("Status")
                            .size(12.0)
                            .color(palette.fg_muted)
                            .width(Length::Fixed(64.0)),
                        text(status_label)
                            .size(12.0)
                            .font(FONT_SEMIBOLD)
                            .color(status_color),
                    ],
                ]
                .spacing(5),
            )
            .padding(10)
            .width(Length::Fill)
            .style(field_card_style(palette));

            let logs_box: Element<'a, Message> = {
                let mut lcol = Column::new().spacing(3).width(Length::Fill);
                if let Some(p) = focused {
                    for line in &p.connection_logs {
                        lcol = lcol.push(
                            text(line)
                                .size(11.0)
                                .font(Font::MONOSPACE)
                                .color(palette.fg_muted),
                        );
                    }
                }
                if focused.is_none_or(|p| p.connection_logs.is_empty()) {
                    lcol = lcol.push(
                        text("No connection events recorded.")
                            .size(11.0)
                            .color(palette.fg_muted),
                    );
                }
                container(
                    modern_scrollable(lcol, palette)
                        .width(Length::Fill)
                        .height(Length::Shrink),
                )
                .max_height(140.0)
                .padding(8)
                .width(Length::Fill)
                .style(field_card_style(palette))
                .into()
            };

            let hist_enabled = app.settings.save_command_history;
            let mut col = Column::new()
                .spacing(8)
                .push(info_card)
                .push(
                    text("Session Logs")
                        .size(12.0)
                        .font(FONT_SEMIBOLD)
                        .color(palette.fg_muted),
                )
                .push(logs_box)
                .push(
                    row![
                        text(format!("History ({})", app.settings.command_history.len()))
                            .size(12.0)
                            .font(FONT_SEMIBOLD)
                            .color(palette.fg),
                        space::horizontal(),
                        pill_btn(
                            None,
                            if hist_enabled { "Enabled" } else { "Disabled" },
                            if hist_enabled {
                                palette.selected
                            } else {
                                palette.bg_input
                            },
                            palette.hover,
                            if hist_enabled {
                                palette.accent
                            } else {
                                palette.fg_muted
                            },
                            palette.border,
                            Message::SetSaveCommandHistory(!hist_enabled),
                        ),
                        pill_btn(
                            None,
                            "Clear",
                            palette.bg_input,
                            palette.hover,
                            palette.danger,
                            palette.border,
                            Message::ClearCommandHistory,
                        ),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                );
            if app.settings.command_history.is_empty() {
                col = col.push(
                    text("No recorded commands yet.")
                        .size(12.0)
                        .color(palette.fg_muted),
                );
            } else {
                for cmd in app.settings.command_history.iter().rev().take(40) {
                    col = col.push(
                        button(text(cmd).size(11.5).font(Font::MONOSPACE).color(palette.fg))
                            .width(Length::Fill)
                            .padding([6, 10])
                            .on_press(Message::InsertCommandInActivePane(cmd.clone()))
                            .style(move |_, status| button::Style {
                                background: Some(Background::Color(match status {
                                    button::Status::Hovered => palette.hover,
                                    _ => palette.input_bg,
                                })),
                                border: Border {
                                    color: palette.input_border,
                                    width: 1.0,
                                    radius: 7.0.into(),
                                },
                                ..button::Style::default()
                            }),
                    );
                }
            }
            col.into()
        }
        TerminalDrawerTab::Metrics => view_health_card(app, palette, tab.id, focused),
        TerminalDrawerTab::Themes => {
            let font_row = container(
                row![
                    column![
                        text("Font")
                            .size(11.0)
                            .font(FONT_SEMIBOLD)
                            .color(palette.fg_muted),
                        text(format!(
                            "{} · {}px",
                            truncate_ellipsis(app.terminal_font.name(), 16),
                            app.settings.terminal_font_size
                        ))
                        .size(12.5)
                        .font(FONT_MEDIUM)
                        .color(palette.fg),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                    pill_btn(
                        None,
                        "-",
                        palette.bg_input,
                        palette.hover,
                        palette.fg,
                        palette.border,
                        Message::AdjustFontSize(-1),
                    ),
                    pill_btn(
                        None,
                        "+",
                        palette.bg_input,
                        palette.hover,
                        palette.fg,
                        palette.border,
                        Message::AdjustFontSize(1),
                    ),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding(10)
            .width(Length::Fill)
            .style(field_card_style(palette));

            let active_pane = tab.panes.get(tab.focused_pane);
            let raw_theme = active_pane
                .and_then(|p| app.resolve_pane_raw_theme(p))
                .unwrap_or(app.settings.terminal_theme.as_str());
            let auto_active = raw_theme.eq_ignore_ascii_case("auto");
            let effective_theme = active_pane
                .map(|p| app.resolve_pane_theme(p))
                .unwrap_or_else(|| {
                    crate::theme::resolve_terminal_theme(
                        Some(&app.settings.terminal_theme),
                        app.theme_mode,
                    )
                });
            let mut col = Column::new().spacing(8).push(font_row).push(pill_btn(
                None,
                "Auto (Follow UI Theme)",
                if auto_active {
                    palette.primary_btn
                } else {
                    palette.bg_input
                },
                if auto_active {
                    palette.primary_btn_hover
                } else {
                    palette.hover
                },
                if auto_active {
                    Color::WHITE
                } else {
                    palette.fg
                },
                palette.border,
                Message::SetActiveTerminalTheme(tab.id, "auto".to_string()),
            ));

            let cyan = Color::from_rgb8(0x38, 0xbd, 0xf8);
            for t in TERMINAL_THEMES {
                let active = !auto_active && effective_theme.id == t.id;
                let mini_preview = container(
                    column![
                        text("$ ls -la")
                            .size(8.5)
                            .font(Font::MONOSPACE)
                            .color(t.ansi[2]),
                        text("src/ lib")
                            .size(8.5)
                            .wrapping(text::Wrapping::None)
                            .font(Font::MONOSPACE)
                            .color(t.ansi[4]),
                    ]
                    .spacing(2),
                )
                .width(Length::Fixed(54.0))
                .height(Length::Fixed(36.0))
                .padding([5, 6])
                .clip(true)
                .style(move |_| container::Style {
                    background: Some(Background::Color(t.background)),
                    border: Border {
                        color: palette.border,
                        width: 1.0,
                        radius: 6.0.into(),
                    },
                    ..container::Style::default()
                });

                let mut card_row = row![
                    mini_preview,
                    column![
                        text(t.name)
                            .size(12.5)
                            .font(FONT_SEMIBOLD)
                            .color(palette.fg)
                            .wrapping(text::Wrapping::None),
                        text(if t.is_dark { "Dark" } else { "Light" })
                            .size(10.5)
                            .color(palette.fg_muted),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                ]
                .spacing(10)
                .align_y(Alignment::Center);

                if active {
                    card_row = card_row.push(icons::icon(icons::CHECK, 15.0, cyan));
                }

                col = col.push(
                    button(card_row)
                        .padding([8, 10])
                        .width(Length::Fill)
                        .on_press(Message::SetActiveTerminalTheme(tab.id, t.id.to_string()))
                        .style(move |_, status| button::Style {
                            background: Some(Background::Color(if active {
                                palette.selected
                            } else if matches!(status, button::Status::Hovered) {
                                palette.hover
                            } else {
                                palette.bg_elev
                            })),
                            border: Border {
                                color: if active { cyan } else { palette.border },
                                width: if active { 1.5 } else { 1.0 },
                                radius: 8.0.into(),
                            },
                            ..button::Style::default()
                        }),
                );
            }

            col = col.push(pill_btn(
                Some(icons::SETTINGS),
                "Customize colors in Settings",
                palette.bg_input,
                palette.hover,
                palette.fg,
                palette.border,
                Message::OpenSettings,
            ));
            col.into()
        }
    };

    let body = modern_scrollable(
        container(tab_content).padding(12).width(Length::Fill),
        palette,
    )
    .height(Length::Fill);

    mouse_area(
        container(column![
            single_header,
            h_divider(palette.drawer_border),
            body,
        ])
        .width(Length::Fixed(TERMINAL_DRAWER_WIDTH))
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(drawer_bg)),
            ..container::Style::default()
        }),
    )
    .on_press(Message::UnfocusTerminal)
    .into()
}

fn view_health_card<'a>(
    app: &'a GemaApp,
    palette: Palette,
    tab_id: u64,
    focused: Option<&'a PaneSession>,
) -> Element<'a, Message> {
    let pane_id = focused.map(|p| p.id).unwrap_or(0);
    let loading = focused.is_some_and(|p| p.metrics_loading);

    let header_row = row![
        icons::icon(icons::ACTIVITY, 14.0, palette.accent),
        text("Server Health")
            .size(12.5)
            .font(FONT_SEMIBOLD)
            .color(palette.fg),
        space::horizontal(),
        pill_btn(
            Some(icons::REFRESH),
            if loading { "Probing…" } else { "Refresh" },
            palette.bg_input,
            palette.hover,
            palette.fg,
            palette.border,
            Message::FetchPaneMetrics(tab_id, pane_id),
        ),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    let auto_toggle = modern_checkbox(
        app.metrics_auto_refresh,
        "Auto-refresh (5s)",
        palette,
        Message::ToggleMetricsAutoRefresh,
    );

    let mut col = Column::new().spacing(10).push(header_row).push(auto_toggle);

    if let Some(err) = focused.and_then(|p| p.metrics_error.as_deref()) {
        col = col.push(text(err).size(12.0).color(palette.danger));
    }

    if let Some(m) = focused.and_then(|p| p.metrics.as_ref()) {
        col = col
            .push(
                row![
                    icons::icon(icons::CPU, 13.0, palette.fg_muted),
                    text(&m.hostname)
                        .size(13.0)
                        .font(FONT_SEMIBOLD)
                        .color(palette.fg),
                    space::horizontal(),
                    text(format!("up {}", m.uptime))
                        .size(11.5)
                        .color(palette.fg_muted),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .push(
                text(format!(
                    "Load: {:.2} / {:.2} / {:.2}",
                    m.load_avg[0], m.load_avg[1], m.load_avg[2]
                ))
                .size(11.5)
                .font(Font::MONOSPACE)
                .color(palette.fg_muted),
            )
            .push(view_metric_bar(
                "CPU",
                format!("{}%", m.cpu_percent),
                m.cpu_percent,
                palette,
            ))
            .push(view_metric_bar(
                "RAM",
                format!(
                    "{}/{} MB ({}%)",
                    m.mem_used_mb, m.mem_total_mb, m.mem_percent
                ),
                m.mem_percent,
                palette,
            ))
            .push(
                row![
                    icons::icon(icons::HARD_DRIVE, 12.0, palette.fg_muted),
                    view_metric_bar(
                        "Disk",
                        format!(
                            "{:.1}/{:.1} GB ({}%)",
                            m.disk_used_gb, m.disk_total_gb, m.disk_percent
                        ),
                        m.disk_percent,
                        palette,
                    ),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );

        if !m.processes.is_empty() {
            let mut procs = Column::new().spacing(4).push(
                text("Top Processes")
                    .size(11.5)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg),
            );
            for p in m.processes.iter().take(5) {
                procs = procs.push(
                    row![
                        text(&p.command)
                            .size(11.5)
                            .font(Font::MONOSPACE)
                            .color(palette.fg)
                            .width(Length::Fill),
                        text(format!("{:.1}% CPU", p.cpu_percent))
                            .size(11.0)
                            .color(palette.fg_muted),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                );
            }
            col = col.push(procs);
        }
    } else if loading {
        col = col.push(
            text("Collecting agentless server health probe…")
                .size(12.0)
                .color(palette.fg_muted),
        );
    } else if focused.is_none_or(|p| p.metrics_error.is_none()) {
        col = col.push(
            text("Click Refresh to sample CPU, RAM, disk, and processes.")
                .size(12.0)
                .color(palette.fg_muted),
        );
    }

    container(col)
        .padding(12)
        .width(Length::Fill)
        .style(field_card_style(palette))
        .into()
}

fn view_metric_bar<'a>(
    label: &'a str,
    detail: String,
    percent: u8,
    palette: Palette,
) -> Element<'a, Message> {
    let pct = percent.min(100);
    let fill_color = if pct >= 85 {
        palette.danger
    } else if pct >= 65 {
        palette.warn
    } else {
        palette.ok
    };

    let mut track = Row::new().width(Length::Fill).height(Length::Fixed(6.0));
    if pct > 0 {
        track = track.push(
            container(space::horizontal())
                .width(Length::FillPortion(u16::from(pct)))
                .height(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(fill_color)),
                    border: Border {
                        radius: 4.0.into(),
                        ..Border::default()
                    },
                    ..container::Style::default()
                }),
        );
    }
    let rem = 100u8.saturating_sub(pct);
    if rem > 0 {
        track = track.push(space::horizontal().width(Length::FillPortion(u16::from(rem))));
    }

    let bar = container(track)
        .width(Length::Fill)
        .height(Length::Fixed(6.0))
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg_input)),
            border: Border {
                radius: 4.0.into(),
                ..Border::default()
            },
            ..container::Style::default()
        });

    column![
        row![
            text(label).size(11.5).font(FONT_MEDIUM).color(palette.fg),
            space::horizontal(),
            text(detail).size(11.0).color(palette.fg_muted),
        ]
        .align_y(Alignment::Center),
        bar,
    ]
    .spacing(4)
    .width(Length::Fill)
    .into()
}

fn view_find_bar<'a>(
    palette: Palette,
    tab_id: u64,
    pane: pane_grid::Pane,
    session: &'a PaneSession,
) -> Element<'a, Message> {
    let input = text_input("Find in terminal…", &session.find.query)
        .on_input(move |q| Message::PaneFindQueryChanged(tab_id, pane, q))
        .on_submit(Message::PaneFindNext(tab_id, pane))
        .size(12.0)
        .padding([4, 6])
        .width(Length::Fill)
        .style(move |_, _| text_input::Style {
            background: Background::Color(Color::TRANSPARENT),
            border: Border::default(),
            icon: palette.fg_muted,
            placeholder: palette.fg_muted,
            value: palette.fg,
            selection: palette.selection_bg,
        });

    let count_label = if session.find.error.is_some() {
        "Regex!".to_string()
    } else if session.find.query.is_empty() {
        String::new()
    } else if session.find.matches.is_empty() {
        "0/0".to_string()
    } else {
        let cur = session.find.current_index.unwrap_or(0) + 1;
        format!("{}/{}", cur, session.find.matches.len())
    };
    let count_color = if session.find.error.is_some() {
        palette.danger
    } else {
        palette.fg_muted
    };

    let framed_input = container(
        row![
            input,
            text(count_label)
                .size(11.0)
                .font(Font::MONOSPACE)
                .color(count_color),
        ]
        .spacing(4)
        .align_y(Alignment::Center),
    )
    .width(Length::Fixed(180.0))
    .height(Length::Fixed(28.0))
    .padding([0, 6])
    .align_y(Alignment::Center)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_input)),
        border: Border {
            color: palette.border,
            width: 1.0,
            radius: 6.0.into(),
        },
        ..container::Style::default()
    });

    let opts_group = container(
        row![
            find_opt_chip(
                "Aa",
                session.find.case_sensitive,
                palette,
                Message::PaneFindToggleCase(tab_id, pane),
            ),
            find_opt_chip(
                "W",
                session.find.whole_word,
                palette,
                Message::PaneFindToggleWholeWord(tab_id, pane),
            ),
            find_opt_chip(
                ".*",
                session.find.regex,
                palette,
                Message::PaneFindToggleRegex(tab_id, pane),
            ),
        ]
        .spacing(2),
    )
    .padding(2)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_input)),
        border: Border {
            color: palette.border,
            width: 1.0,
            radius: 6.0.into(),
        },
        ..container::Style::default()
    });

    let bar = Row::new()
        .spacing(4)
        .align_y(Alignment::Center)
        .push(framed_input)
        .push(opts_group)
        .push(
            button(centered_icon(icons::CHEVRON_UP, 13.0, palette.fg))
                .width(Length::Fixed(26.0))
                .height(Length::Fixed(26.0))
                .padding(0)
                .on_press(Message::PaneFindPrev(tab_id, pane))
                .style(transparent_btn(palette)),
        )
        .push(
            button(centered_icon(icons::CHEVRON_DOWN, 13.0, palette.fg))
                .width(Length::Fixed(26.0))
                .height(Length::Fixed(26.0))
                .padding(0)
                .on_press(Message::PaneFindNext(tab_id, pane))
                .style(transparent_btn(palette)),
        )
        .push(
            button(centered_icon(icons::CLOSE, 13.0, palette.fg_muted))
                .width(Length::Fixed(26.0))
                .height(Length::Fixed(26.0))
                .padding(0)
                .on_press(Message::ClosePaneFind(tab_id, pane))
                .style(transparent_btn(palette)),
        );

    container(bar)
        .padding([4, 6])
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg_elev)),
            border: Border {
                width: 1.0,
                color: palette.border,
                radius: 8.0.into(),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.36),
                offset: Vector::new(0.0, 6.0),
                blur_radius: 16.0,
            },
            ..container::Style::default()
        })
        .into()
}

fn find_opt_chip<'a>(
    label: &'a str,
    active: bool,
    palette: Palette,
    on_press: Message,
) -> Element<'a, Message> {
    let active_blue = Color::from_rgb8(0x25, 0x63, 0xeb);
    button(
        container(text(label).size(10.5).font(FONT_SEMIBOLD).color(if active {
            Color::WHITE
        } else {
            palette.fg_muted
        }))
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill),
    )
    .width(Length::Fixed(24.0))
    .height(Length::Fixed(24.0))
    .padding(0)
    .on_press(on_press)
    .style(move |_, status| button::Style {
        background: Some(Background::Color(if active {
            active_blue
        } else if matches!(status, button::Status::Hovered) {
            palette.hover
        } else {
            Color::TRANSPARENT
        })),
        border: Border {
            radius: 4.0.into(),
            ..Border::default()
        },
        ..button::Style::default()
    })
    .into()
}

pub fn view_prompt_modal<'a>(
    palette: Palette,
    modal: &'a PromptModalState,
) -> Element<'a, Message> {
    const MODAL_W: f32 = 460.0;

    let dialog_box: Element<'a, Message> = match &modal.prompt.kind {
        PromptKind::HostKeyNew {
            host,
            port,
            key_type,
            fingerprint,
        } => {
            let target = format_host_port(host, *port);
            let body = column![
                text(format!(
                    "The authenticity of {target} cannot be established yet. Verify this SHA-256 fingerprint before continuing."
                ))
                .size(13.0)
                .color(palette.fg_muted),
                container(
                    column![
                        text(key_type).size(11.5).color(palette.fg_muted),
                        text(fingerprint)
                            .wrapping(iced::widget::text::Wrapping::Glyph)
                            .size(12.0)
                            .font(Font::MONOSPACE)
                            .color(palette.fg),
                    ]
                    .spacing(4),
                )
                .padding(12)
                .width(Length::Fill)
                .style(field_card_style(palette)),
            ]
            .spacing(12)
            .into();
            dialog_shell(
                palette,
                "Verify Host Fingerprint",
                MODAL_W,
                body,
                prompt_footer_buttons(palette, "Add and Continue"),
                Message::CancelPrompt,
            )
        }
        PromptKind::HostKeyChanged {
            host,
            port,
            key_type,
            fingerprint,
            old_fingerprint,
        } => {
            let target = format_host_port(host, *port);
            let body = column![
                container(
                    row![
                        icons::icon(icons::SHIELD_ALERT, 18.0, palette.danger),
                        text(format!(
                            "The server host key for {target} differs from the previously trusted entry. Someone could be intercepting your connection, or the host was reinstalled."
                        ))
                        .size(12.5)
                        .color(palette.danger),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Start),
                )
                .padding(12)
                .width(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(palette.danger_bg)),
                    border: Border {
                        color: palette.danger,
                        width: 1.0,
                        radius: 8.0.into(),
                    },
                    ..container::Style::default()
                }),
                container(
                    column![
                        text("Previously trusted fingerprint:")
                            .size(11.5)
                            .color(palette.fg_muted),
                        text(old_fingerprint)
                            .wrapping(iced::widget::text::Wrapping::Glyph)
                            .size(12.0)
                            .font(Font::MONOSPACE)
                            .color(palette.ok),
                        text(format!("Presented now ({key_type}):"))
                            .size(11.5)
                            .color(palette.fg_muted),
                        text(fingerprint)
                            .wrapping(iced::widget::text::Wrapping::Glyph)
                            .size(12.0)
                            .font(Font::MONOSPACE)
                            .color(palette.danger),
                    ]
                    .spacing(5),
                )
                .padding(12)
                .width(Length::Fill)
                .style(field_card_style(palette)),
            ]
            .spacing(12)
            .into();
            let actions = row![
                pill_btn(
                    None,
                    "Replace and Continue",
                    palette.bg_input,
                    palette.danger_bg,
                    palette.danger,
                    palette.danger,
                    Message::SubmitPrompt,
                ),
                container(primary_action_btn(
                    "Cancel (Recommended)",
                    palette,
                    Message::CancelPrompt,
                ))
                .width(Length::Fixed(186.0)),
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .into();
            dialog_shell(
                palette,
                "WARNING: Host Key Has Changed",
                MODAL_W,
                body,
                actions,
                Message::CancelPrompt,
            )
        }
        PromptKind::Username { host } => {
            let val = modal.inputs.first().map(String::as_str).unwrap_or("");
            let body = column![
                text(format!("Enter the SSH username for {host}"))
                    .size(13.0)
                    .color(palette.fg_muted),
                modern_field("SSH username", true, "root", val, palette, false, |v| {
                    Message::PromptInputChanged(0, v)
                }),
            ]
            .spacing(12)
            .into();
            dialog_shell(
                palette,
                "Authentication",
                MODAL_W,
                body,
                prompt_footer_buttons(palette, "Connect"),
                Message::CancelPrompt,
            )
        }
        PromptKind::Password {
            host,
            username,
            retry,
        } => {
            let val = modal.inputs.first().map(String::as_str).unwrap_or("");
            let mut body = Column::new().spacing(12).push(
                text(format!("Password for {username}@{host}"))
                    .size(13.0)
                    .color(palette.fg_muted),
            );
            if *retry {
                body = body.push(
                    text("Previous credentials were rejected; try again.")
                        .size(12.5)
                        .color(palette.danger),
                );
            }
            body = body
                .push(modern_field(
                    "Password",
                    true,
                    "Enter password",
                    val,
                    palette,
                    true,
                    |v| Message::PromptInputChanged(0, v),
                ))
                .push(modern_checkbox(
                    modal.save_to_keychain,
                    "Save to OS keychain",
                    palette,
                    Message::PromptSaveToggled,
                ));
            dialog_shell(
                palette,
                "SSH Password",
                MODAL_W,
                body.into(),
                prompt_footer_buttons(palette, "Authenticate"),
                Message::CancelPrompt,
            )
        }
        PromptKind::VncPassword { host, retry } => {
            let val = modal.inputs.first().map(String::as_str).unwrap_or("");
            let mut body = Column::new().spacing(12).push(
                text(format!("VNC password for {host}"))
                    .size(13.0)
                    .color(palette.fg_muted),
            );
            if *retry {
                body = body.push(
                    text("The password was rejected; try again.")
                        .size(12.5)
                        .color(palette.danger),
                );
            }
            body = body
                .push(modern_field(
                    "Password",
                    true,
                    "Enter VNC password",
                    val,
                    palette,
                    true,
                    |v| Message::PromptInputChanged(0, v),
                ))
                .push(modern_checkbox(
                    modal.save_to_keychain,
                    "Save to OS keychain",
                    palette,
                    Message::PromptSaveToggled,
                ));
            dialog_shell(
                palette,
                "VNC Password",
                MODAL_W,
                body.into(),
                prompt_footer_buttons(palette, "Connect"),
                Message::CancelPrompt,
            )
        }
        PromptKind::RdpPassword {
            host,
            username,
            retry,
        } => {
            let val = modal.inputs.first().map(String::as_str).unwrap_or("");
            let mut body = Column::new().spacing(12).push(
                text(format!("Remote Desktop password for {username}@{host}"))
                    .size(13.0)
                    .color(palette.fg_muted),
            );
            if *retry {
                body = body.push(
                    text("The login was refused; try again.")
                        .size(12.5)
                        .color(palette.danger),
                );
            }
            body = body
                .push(modern_field(
                    "Password",
                    true,
                    "Enter Windows password",
                    val,
                    palette,
                    true,
                    |v| Message::PromptInputChanged(0, v),
                ))
                .push(modern_checkbox(
                    modal.save_to_keychain,
                    "Save to OS keychain",
                    palette,
                    Message::PromptSaveToggled,
                ));
            dialog_shell(
                palette,
                "Remote Desktop Password",
                MODAL_W,
                body.into(),
                prompt_footer_buttons(palette, "Connect"),
                Message::CancelPrompt,
            )
        }
        PromptKind::Passphrase { key_label, retry } => {
            let val = modal.inputs.first().map(String::as_str).unwrap_or("");
            let mut body = Column::new().spacing(12).push(
                text(format!("Unlock SSH key: {key_label}"))
                    .size(13.0)
                    .color(palette.fg_muted),
            );
            if *retry {
                body = body.push(
                    text("Incorrect passphrase; please retry.")
                        .size(12.5)
                        .color(palette.danger),
                );
            }
            body = body
                .push(modern_field(
                    "Passphrase",
                    true,
                    "Enter key passphrase",
                    val,
                    palette,
                    true,
                    |v| Message::PromptInputChanged(0, v),
                ))
                .push(modern_checkbox(
                    modal.save_to_keychain,
                    "Save passphrase to OS keychain",
                    palette,
                    Message::PromptSaveToggled,
                ));
            dialog_shell(
                palette,
                "Unlock SSH Key",
                MODAL_W,
                body.into(),
                prompt_footer_buttons(palette, "Unlock"),
                Message::CancelPrompt,
            )
        }
        PromptKind::KeyboardInteractive {
            server,
            name,
            instructions,
            prompts,
        } => {
            let mut body = Column::new().spacing(12).push(
                text(format!("{server} asks:"))
                    .size(13.5)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg),
            );
            if !name.trim().is_empty() || !instructions.trim().is_empty() {
                body = body.push(
                    text("Message from this server:")
                        .size(11.5)
                        .color(palette.fg_muted),
                );
            }
            if !name.trim().is_empty() {
                body = body.push(text(name).size(12.5).color(palette.fg_muted));
            }
            if !instructions.trim().is_empty() {
                body = body.push(text(instructions).size(12.5).color(palette.fg_muted));
            }
            for (idx, p) in prompts.iter().enumerate() {
                let val = modal.inputs.get(idx).map(String::as_str).unwrap_or("");
                body = body.push(modern_field(
                    &p.prompt,
                    true,
                    "",
                    val,
                    palette,
                    !p.echo,
                    move |v| Message::PromptInputChanged(idx, v),
                ));
            }
            dialog_shell(
                palette,
                "Authentication Required",
                MODAL_W,
                body.into(),
                prompt_footer_buttons(palette, "Submit"),
                Message::CancelPrompt,
            )
        }
    };

    container(dialog_box)
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .style(|_| container::Style {
            background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.60))),
            ..container::Style::default()
        })
        .into()
}

fn prompt_footer_buttons<'a>(palette: Palette, submit_label: &'a str) -> Element<'a, Message> {
    row![
        pill_btn(
            None,
            "Cancel",
            palette.bg_input,
            palette.hover,
            palette.fg,
            palette.border,
            Message::CancelPrompt,
        ),
        pill_btn(
            None,
            submit_label,
            palette.primary_btn,
            palette.primary_btn_hover,
            Color::WHITE,
            Color::TRANSPARENT,
            Message::SubmitPrompt,
        ),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .into()
}

fn format_host_port(host: &str, port: u16) -> String {
    if port == 22 {
        host.to_string()
    } else {
        format!("{host}:{port}")
    }
}

fn view_broadcast_banner<'a>(
    app: &'a GemaApp,
    palette: Palette,
    tab_id: u64,
) -> Element<'a, Message> {
    let tab_count = app
        .sessions
        .iter()
        .find(|t| t.id == tab_id)
        .map(|t| t.panes.len())
        .unwrap_or(0);
    let all_count: usize = app.sessions.iter().map(|t| t.panes.len()).sum();
    let orange_fg = Color::from_rgb8(0xfb, 0x92, 0x3c);
    let orange_active = Color::from_rgb8(0xea, 0x58, 0x0c);

    let scope_pill = |label: String, scope: BroadcastScope| -> Element<'a, Message> {
        let active = app.broadcast.scope == scope;
        button(
            text(label)
                .size(11.5)
                .font(if active { FONT_SEMIBOLD } else { FONT_MEDIUM })
                .color(if active {
                    Color::WHITE
                } else {
                    palette.fg_muted
                }),
        )
        .padding([3, 8])
        .on_press(Message::SetBroadcastScope(scope))
        .style(move |_, _| button::Style {
            background: Some(Background::Color(if active {
                orange_active
            } else {
                Color::TRANSPARENT
            })),
            border: Border {
                radius: 4.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        })
        .into()
    };

    let scope_tray = container(
        row![
            scope_pill(
                format!("Current Tab ({tab_count})"),
                BroadcastScope::CurrentTab
            ),
            scope_pill(format!("All Tabs ({all_count})"), BroadcastScope::AllTabs),
        ]
        .spacing(2),
    )
    .padding(2)
    .style(|_| container::Style {
        background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.22))),
        border: Border {
            radius: 6.0.into(),
            ..Border::default()
        },
        ..container::Style::default()
    });

    let turn_off_btn = button(
        text("Turn off")
            .size(11.5)
            .font(FONT_MEDIUM)
            .color(orange_fg),
    )
    .padding([3, 8])
    .on_press(Message::SetBroadcastEnabled(false))
    .style(move |_, status| button::Style {
        background: Some(Background::Color(
            if matches!(status, button::Status::Hovered) {
                Color::from_rgba(0.92, 0.35, 0.05, 0.25)
            } else {
                Color::TRANSPARENT
            },
        )),
        border: Border {
            color: Color::from_rgba(0.98, 0.57, 0.24, 0.50),
            width: 1.0,
            radius: 5.0.into(),
        },
        ..button::Style::default()
    });

    let banner = container(
        row![
            icons::icon(icons::RADIO, 14.0, orange_fg),
            text("BROADCAST ACTIVE:")
                .size(12.0)
                .font(FONT_BOLD)
                .color(orange_fg),
            text("Keystrokes mirror across selected panes.")
                .size(12.0)
                .color(palette.fg)
                .width(Length::Fill),
            scope_tray,
            turn_off_btn,
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([6, 14])
    .style(|_| container::Style {
        background: Some(Background::Color(Color::from_rgba(0.92, 0.35, 0.05, 0.15))),
        ..container::Style::default()
    });

    column![
        banner,
        container(space::horizontal())
            .width(Length::Fill)
            .height(Length::Fixed(1.0))
            .style(|_| container::Style {
                background: Some(Background::Color(Color::from_rgba(0.92, 0.35, 0.05, 0.40))),
                ..container::Style::default()
            }),
    ]
    .width(Length::Fill)
    .into()
}

const AUTOCOMPLETE_MIN_WIDTH: f32 = 380.0;
const AUTOCOMPLETE_MAX_WIDTH: f32 = 680.0;
const AUTOCOMPLETE_MAX_DESC_CHARS: usize = 32;
const AUTOCOMPLETE_SCROLL_THRESHOLD: usize = 5;
const AUTOCOMPLETE_SCROLL_GUTTER: f32 = 14.0;
const AUTOCOMPLETE_ROW_CHROME_PX: f32 = 136.0;
const AUTOCOMPLETE_CMD_CHAR_PX: f32 = 7.8;
const AUTOCOMPLETE_DESC_CHAR_PX: f32 = 6.4;

#[derive(Debug, Clone, Copy, PartialEq)]
struct AutocompletePopupLayout {
    pub width: f32,
    pub scroll_gutter: f32,
    pub pane_width: f32,
}

fn sanitize_single_line(s: &str) -> String {
    s.replace("\r\n", " ")
        .replace(['\r', '\n'], " ")
        .trim()
        .to_string()
}

fn compute_autocomplete_popup_layout(
    suggestions: &[gema_core::autocomplete::AutocompleteSuggestion],
    cols: u16,
    cell_w: f32,
) -> AutocompletePopupLayout {
    let pane_width = (f32::from(cols) * cell_w + TERMINAL_PADDING_X * 2.0).max(320.0);
    let max_width = (pane_width - 16.0).clamp(320.0, AUTOCOMPLETE_MAX_WIDTH);
    let min_width = AUTOCOMPLETE_MIN_WIDTH.min(max_width);
    let scroll_gutter = if suggestions.len() > AUTOCOMPLETE_SCROLL_THRESHOLD {
        AUTOCOMPLETE_SCROLL_GUTTER
    } else {
        0.0
    };

    let ideal_width = suggestions
        .iter()
        .map(|item| {
            let cmd_chars = sanitize_single_line(&item.text).chars().count() as f32;
            let desc_chars = sanitize_single_line(&item.description)
                .chars()
                .count()
                .min(AUTOCOMPLETE_MAX_DESC_CHARS) as f32;
            AUTOCOMPLETE_ROW_CHROME_PX
                + scroll_gutter
                + cmd_chars * AUTOCOMPLETE_CMD_CHAR_PX
                + desc_chars * AUTOCOMPLETE_DESC_CHAR_PX
        })
        .fold(min_width, f32::max);

    AutocompletePopupLayout {
        width: ideal_width.clamp(min_width, max_width).ceil(),
        scroll_gutter,
        pane_width,
    }
}

fn format_autocomplete_row_text(
    item: &gema_core::autocomplete::AutocompleteSuggestion,
    layout: AutocompletePopupLayout,
) -> (String, String) {
    let desc_single = sanitize_single_line(&item.description);
    let desc_display = truncate_ellipsis(&desc_single, AUTOCOMPLETE_MAX_DESC_CHARS);
    let desc_px = (desc_display.chars().count() as f32) * AUTOCOMPLETE_DESC_CHAR_PX;
    let avail_cmd_px =
        (layout.width - AUTOCOMPLETE_ROW_CHROME_PX - layout.scroll_gutter - desc_px).max(78.0);
    let max_cmd_chars = ((avail_cmd_px / AUTOCOMPLETE_CMD_CHAR_PX).floor() as usize).max(10);
    let cmd_single = sanitize_single_line(&item.text);
    let cmd_display = truncate_ellipsis(&cmd_single, max_cmd_chars);
    (cmd_display, desc_display)
}

fn view_autocomplete_popup<'a>(
    app: &'a GemaApp,
    palette: Palette,
    tab_id: u64,
    pane: pane_grid::Pane,
    session: &'a PaneSession,
) -> Element<'a, Message> {
    let suggestions = &session.autocomplete.suggestions;
    let is_navigating = session.autocomplete.navigating;
    let active_idx = session
        .autocomplete
        .selected_index
        .min(suggestions.len().saturating_sub(1));

    let (cell_w, cell_h) = terminal_cell_metrics(
        &app.terminal_font,
        f32::from(app.settings.terminal_font_size),
        app.settings.terminal_line_height,
    );
    let layout = compute_autocomplete_popup_layout(suggestions, session.last_size.cols, cell_w);
    let max_left = (layout.pane_width - layout.width - 8.0).max(8.0);
    let total_rows = session.last_size.rows.max(1) as usize;
    let left =
        (TERMINAL_PADDING_X + session.snapshot.cursor.col as f32 * cell_w).clamp(8.0, max_left);

    let est_height = ((suggestions.len().min(6) as f32) * 30.0 + 44.0).min(240.0);
    let flip_above = session.snapshot.cursor.row + 7 >= total_rows;
    let top = if flip_above {
        (TERMINAL_PADDING_Y + (session.snapshot.cursor.row as f32) * cell_h - est_height - 4.0)
            .max(8.0)
    } else {
        let max_top = (f32::from(session.last_size.rows) * cell_h - est_height).max(8.0);
        (TERMINAL_PADDING_Y + (session.snapshot.cursor.row + 1) as f32 * cell_h).clamp(8.0, max_top)
    };

    let mut rows_col = Column::new().spacing(2).width(Length::Fill);
    for (idx, item) in suggestions.iter().enumerate() {
        let is_selected = idx == active_idx;
        let badge = item.category.badge();
        let (badge_ic, badge_fg, badge_bg) = match item.category {
            gema_core::autocomplete::AutocompleteCategory::Command => (
                icons::TERMINAL_PROMPT,
                Color::from_rgb8(0x60, 0xa5, 0xfa),
                Color::from_rgba(0.38, 0.65, 0.98, 0.16),
            ),
            gema_core::autocomplete::AutocompleteCategory::Subcommand => (
                icons::CHEVRON_RIGHT,
                Color::from_rgb8(0x34, 0xd3, 0x99),
                Color::from_rgba(0.20, 0.83, 0.60, 0.16),
            ),
            gema_core::autocomplete::AutocompleteCategory::Snippet => (
                icons::BRACES,
                Color::from_rgb8(0xc0, 0x84, 0xfc),
                Color::from_rgba(0.75, 0.52, 0.99, 0.16),
            ),
            gema_core::autocomplete::AutocompleteCategory::History => (
                icons::HISTORY,
                Color::from_rgb8(0xfb, 0xbf, 0x24),
                Color::from_rgba(0.98, 0.75, 0.14, 0.16),
            ),
        };

        let chip = container(
            row![
                icons::icon(badge_ic, 11.0, badge_fg),
                text(badge)
                    .size(10.0)
                    .font(FONT_SEMIBOLD)
                    .color(badge_fg)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(4)
            .align_y(Alignment::Center),
        )
        .padding([2, 6])
        .style(move |_| container::Style {
            background: Some(Background::Color(badge_bg)),
            border: Border {
                radius: 4.0.into(),
                ..Border::default()
            },
            ..container::Style::default()
        });

        let accent_bar = container(space::horizontal())
            .width(Length::Fixed(3.0))
            .height(Length::Fixed(18.0))
            .style(move |_| container::Style {
                background: Some(Background::Color(if is_selected && is_navigating {
                    palette.primary_blue
                } else {
                    Color::TRANSPARENT
                })),
                ..container::Style::default()
            });

        let row_bg = if is_selected && is_navigating {
            palette.selected
        } else if is_selected {
            palette.hover
        } else {
            Color::TRANSPARENT
        };

        let (cmd_display, desc_display) = format_autocomplete_row_text(item, layout);

        let btn = button(
            row![
                accent_bar,
                chip,
                container(
                    text(cmd_display)
                        .font(Font::MONOSPACE)
                        .size(12.5)
                        .color(palette.fg)
                        .wrapping(text::Wrapping::None),
                )
                .width(Length::Fill)
                .clip(true),
                text(desc_display)
                    .size(11.0)
                    .color(palette.fg_muted)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .width(Length::Fill),
        )
        .width(Length::Fill)
        .padding([5, 6])
        .style(move |_, status| button::Style {
            background: Some(Background::Color(if is_selected {
                row_bg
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
        })
        .on_press(Message::TerminalAutocompletePick(tab_id, pane, idx));

        rows_col = rows_col.push(btn);
    }

    let list_body = container(rows_col).width(Length::Fill).padding(Padding {
        top: 0.0,
        right: layout.scroll_gutter,
        bottom: 0.0,
        left: 0.0,
    });

    let footer_content: Element<'a, Message> = if is_navigating {
        row![
            text("● History Active")
                .size(10.5)
                .font(FONT_SEMIBOLD)
                .color(palette.accent)
                .wrapping(text::Wrapping::None),
            space::horizontal(),
            text("↑↓ Navigate · Enter Select · Esc Dismiss")
                .size(10.5)
                .font(FONT_MEDIUM)
                .color(palette.fg_muted)
                .wrapping(text::Wrapping::None),
        ]
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .into()
    } else {
        text("Shift+Tab History · Tab Shell complete · Esc Dismiss")
            .size(10.5)
            .font(FONT_MEDIUM)
            .color(palette.fg_muted)
            .wrapping(text::Wrapping::None)
            .into()
    };

    let footer = container(footer_content)
        .width(Length::Fill)
        .padding([6, 10])
        .style(|_| container::Style {
            background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.22))),
            ..container::Style::default()
        });

    let card = container(
        column![
            container(modern_scrollable(list_body, palette).height(Length::Shrink)).padding(6),
            footer,
        ]
        .spacing(0),
    )
    .width(Length::Fixed(layout.width))
    .max_height(240.0)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_elev)),
        border: Border {
            width: if is_navigating { 1.5 } else { 1.0 },
            color: if is_navigating {
                palette.primary_blue
            } else {
                palette.border
            },
            radius: 10.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.42),
            offset: Vector::new(0.0, 6.0),
            blur_radius: 18.0,
        },
        ..container::Style::default()
    });

    container(card)
        .padding(Padding {
            top,
            right: 8.0,
            bottom: 8.0,
            left,
        })
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn view_share_banner<'a>(
    pane_id: u64,
    share: &'a ActiveShareState,
    palette: Palette,
) -> Element<'a, Message> {
    let interactive = share.mode == ShareAccessMode::Interactive;
    let accent = if interactive {
        palette.warn
    } else {
        Color::from_rgb8(0x38, 0xbd, 0xf8)
    };
    let tint = if interactive {
        Color::from_rgba(0.96, 0.62, 0.04, 0.14)
    } else {
        Color::from_rgba(0.22, 0.74, 0.97, 0.12)
    };
    let border_col = if interactive {
        Color::from_rgba(0.96, 0.62, 0.04, 0.42)
    } else {
        Color::from_rgba(0.22, 0.74, 0.97, 0.35)
    };

    let status_label = if interactive {
        format!(
            "Live Share · Interactive (Viewers can type!) · exp {}",
            share.expires_at
        )
    } else {
        format!("Live Share · View-Only · exp {}", share.expires_at)
    };
    let toggle_label = if interactive {
        "Lock View-Only"
    } else {
        "Allow Typing"
    };
    let viewers_label = format!(
        "{} viewer{}",
        share.viewer_count,
        if share.viewer_count == 1 { "" } else { "s" }
    );

    let bar = container(
        row![
            icons::icon(icons::SHARE, 14.0, accent),
            container(
                text(status_label)
                    .size(12.0)
                    .font(FONT_SEMIBOLD)
                    .color(accent)
                    .wrapping(text::Wrapping::None),
            )
            .width(Length::Fill)
            .clip(true),
            container(
                text(viewers_label)
                    .size(11.0)
                    .font(FONT_MEDIUM)
                    .color(palette.fg),
            )
            .padding([2, 8])
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.bg_elev)),
                border: Border {
                    color: palette.border,
                    width: 1.0,
                    radius: 999.0.into(),
                },
                ..container::Style::default()
            }),
            pill_btn(
                Some(icons::COPY),
                "Copy Link",
                palette.bg_elev,
                palette.hover,
                palette.fg,
                palette.border,
                Message::CopyShareLink(pane_id),
            ),
            pill_btn(
                None,
                toggle_label,
                palette.bg_elev,
                palette.hover,
                accent,
                border_col,
                Message::ToggleActiveShareMode(pane_id),
            ),
            pill_btn(
                None,
                "Stop Share",
                palette.danger_bg,
                palette.hover,
                palette.danger,
                palette.danger,
                Message::StopTerminalShare(pane_id),
            ),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding([6, 12])
    .width(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(tint)),
        ..container::Style::default()
    });

    column![
        bar,
        container(space::horizontal())
            .width(Length::Fill)
            .height(Length::Fixed(1.0))
            .style(move |_| container::Style {
                background: Some(Background::Color(border_col)),
                ..container::Style::default()
            }),
    ]
    .width(Length::Fill)
    .into()
}

pub fn view_share_modal<'a>(modal: &'a ShareModalState, palette: Palette) -> Element<'a, Message> {
    let sky = Color::from_rgb8(0x38, 0xbd, 0xf8);
    let has_server = modal.server_url.is_some();

    let server_card = if let Some(ref srv) = modal.server_url {
        container(
            row![
                icons::icon(icons::GLOBE, 14.0, palette.ok),
                column![
                    text("Relay Server Connected")
                        .size(11.5)
                        .font(FONT_SEMIBOLD)
                        .color(palette.fg),
                    text(srv.as_str()).size(11.0).color(palette.fg_muted),
                ]
                .spacing(2)
                .width(Length::Fill),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding(10)
        .width(Length::Fill)
        .style(field_card_style(palette))
    } else {
        container(
            column![
                row![
                    icons::icon(icons::ALERT_TRIANGLE, 14.0, palette.warn),
                    text("Gema Team Server not connected")
                        .size(12.5)
                        .font(FONT_SEMIBOLD)
                        .color(palette.warn),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                text("Sign in to your self-hosted Gema Server under Settings -> Team & Sync to generate public browser share links.")
                    .size(11.5)
                    .color(palette.fg_muted),
                pill_btn(
                    Some(icons::SETTINGS),
                    "Open Team & Sync Settings",
                    palette.bg_elev,
                    palette.hover,
                    sky,
                    palette.border,
                    Message::OpenShareSyncSettings,
                ),
            ]
            .spacing(8),
        )
        .padding(12)
        .width(Length::Fill)
        .style(field_card_style(palette))
    };

    let mode_card = |target_mode: ShareAccessMode,
                     title: &'static str,
                     desc: &'static str,
                     accent: Color|
     -> Element<'a, Message> {
        let active = modal.mode == target_mode;
        button(
            column![
                row![
                    icons::icon(
                        if target_mode == ShareAccessMode::ViewOnly {
                            icons::EYE
                        } else {
                            icons::KEYBOARD
                        },
                        14.0,
                        accent,
                    ),
                    text(title).size(12.5).font(FONT_SEMIBOLD).color(if active {
                        accent
                    } else {
                        palette.fg
                    }),
                ]
                .spacing(7)
                .align_y(Alignment::Center),
                text(desc).size(11.5).color(palette.fg_muted),
            ]
            .spacing(4),
        )
        .width(Length::Fill)
        .padding(10)
        .on_press(Message::ShareDraftMode(target_mode))
        .style(move |_, status| button::Style {
            background: Some(Background::Color(if active {
                palette.selected
            } else if matches!(status, button::Status::Hovered) {
                palette.hover
            } else {
                palette.input_bg
            })),
            border: Border {
                color: if active { accent } else { palette.border },
                width: if active { 1.5 } else { 1.0 },
                radius: 8.0.into(),
            },
            ..button::Style::default()
        })
        .into()
    };

    let ttl_choices: [(u64, &'static str); 4] = [
        (15, "15 min"),
        (30, "30 min"),
        (60, "1 hour"),
        (240, "4 hours"),
    ];
    let mut ttl_row = Row::new().spacing(6).align_y(Alignment::Center);
    for (mins, lbl) in ttl_choices {
        let selected = modal.ttl_minutes == mins;
        ttl_row = ttl_row.push(pill_btn(
            None,
            lbl,
            if selected {
                palette.selected
            } else {
                palette.bg_input
            },
            palette.hover,
            if selected { sky } else { palette.fg },
            if selected { sky } else { palette.border },
            Message::ShareDraftTtl(mins),
        ));
    }

    let mut body = Column::new()
        .spacing(12)
        .push(
            text(format!("Session: {}", modal.title))
                .size(12.5)
                .font(FONT_SEMIBOLD)
                .color(palette.fg),
        )
        .push(server_card)
        .push(
            column![
                text("Viewer Permission")
                    .size(12.0)
                    .font(FONT_MEDIUM)
                    .color(palette.fg_muted),
                row![
                    mode_card(
                        ShareAccessMode::ViewOnly,
                        "View-Only",
                        "Browser viewers see output live; all keyboard input is blocked.",
                        sky,
                    ),
                    mode_card(
                        ShareAccessMode::Interactive,
                        "Interactive",
                        "Viewers can type and paste directly into this terminal.",
                        palette.warn,
                    ),
                ]
                .spacing(8)
                .width(Length::Fill),
            ]
            .spacing(6),
        )
        .push(
            column![
                text("Link Expiration")
                    .size(12.0)
                    .font(FONT_MEDIUM)
                    .color(palette.fg_muted),
                ttl_row,
            ]
            .spacing(6),
        )
        .push(
            column![
                text("Optional Passcode")
                    .size(12.0)
                    .font(FONT_MEDIUM)
                    .color(palette.fg_muted),
                modern_input(
                    "Leave blank for open link",
                    &modal.passcode,
                    palette,
                    true,
                    Message::ShareDraftPasscode,
                ),
            ]
            .spacing(6),
        );

    if let Some(ref err) = modal.error {
        body = body.push(text(err.as_str()).size(12.0).color(palette.danger));
    }

    let can_start = has_server && !modal.creating;
    let mut start_btn = primary_action_btn(
        if modal.creating {
            "Starting…"
        } else {
            "Start Live Share"
        },
        palette,
        if can_start {
            Message::StartTerminalShare
        } else {
            Message::CloseShareModal
        },
    );
    if !can_start {
        start_btn = button(
            text(if modal.creating {
                "Starting…"
            } else {
                "Start Live Share"
            })
            .size(13.0)
            .font(FONT_SEMIBOLD)
            .color(palette.fg_muted),
        )
        .padding([8, 16])
        .style(move |_, _| button::Style {
            background: Some(Background::Color(palette.border)),
            border: Border {
                radius: 8.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        })
        .into();
    }

    let actions = row![
        pill_btn(
            None,
            "Cancel",
            palette.bg_input,
            palette.hover,
            palette.fg,
            palette.border,
            Message::CloseShareModal,
        ),
        start_btn,
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .into();

    let box_el = dialog_shell(
        palette,
        "Share Live Terminal",
        460.0,
        body.into(),
        actions,
        Message::CloseShareModal,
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

#[cfg(test)]
mod tests {
    use super::*;
    use gema_core::autocomplete::{AutocompleteCategory, AutocompleteSuggestion};

    fn make_suggestion(text: &str, description: &str) -> AutocompleteSuggestion {
        AutocompleteSuggestion {
            id: "id".to_string(),
            text: text.to_string(),
            insert_text: text.to_string(),
            description: description.to_string(),
            category: AutocompleteCategory::History,
            replace_len: 0,
        }
    }

    #[test]
    fn short_suggestions_keep_min_width_without_scroll_gutter() {
        let items = vec![
            make_suggestion("agy", "Recent command"),
            make_suggestion("apt install nmap", "Recent command"),
        ];
        let layout = compute_autocomplete_popup_layout(&items, 120, 8.4);
        assert_eq!(layout.width, AUTOCOMPLETE_MIN_WIDTH);
        assert_eq!(layout.scroll_gutter, 0.0);

        let (cmd, desc) = format_autocomplete_row_text(&items[1], layout);
        assert_eq!(cmd, "apt install nmap");
        assert_eq!(desc, "Recent command");
    }

    #[test]
    fn medium_long_suggestion_expands_auto_width_without_truncating_command_or_desc() {
        let cmd = "accept-edits · Gemini 3.8 Flash · medium";
        let items = vec![make_suggestion(cmd, "Recent command")];
        let layout = compute_autocomplete_popup_layout(&items, 120, 8.4);
        assert!(layout.width > 420.0);
        assert!(layout.width <= AUTOCOMPLETE_MAX_WIDTH);

        let (cmd_disp, desc_disp) = format_autocomplete_row_text(&items[0], layout);
        assert_eq!(cmd_disp, cmd);
        assert_eq!(desc_disp, "Recent command");
    }

    #[test]
    fn very_long_suggestion_clamps_to_max_and_pane_width_and_keeps_desc_intact() {
        let long_cmd = "a".repeat(120);
        let items = vec![make_suggestion(&long_cmd, "Recent command")];

        let wide = compute_autocomplete_popup_layout(&items, 140, 8.4);
        assert_eq!(wide.width, AUTOCOMPLETE_MAX_WIDTH);
        let (cmd_wide, desc_wide) = format_autocomplete_row_text(&items[0], wide);
        assert!(cmd_wide.ends_with('…'));
        assert!(cmd_wide.chars().count() < long_cmd.chars().count());
        assert_eq!(desc_wide, "Recent command");

        let narrow = compute_autocomplete_popup_layout(&items, 50, 8.4);
        assert_eq!(narrow.width, (narrow.pane_width - 16.0).ceil());
        assert!(narrow.width < AUTOCOMPLETE_MAX_WIDTH);
        let (cmd_narrow, desc_narrow) = format_autocomplete_row_text(&items[0], narrow);
        assert!(cmd_narrow.ends_with('…'));
        assert_eq!(desc_narrow, "Recent command");
    }

    #[test]
    fn more_than_five_suggestions_reserve_scroll_gutter() {
        let items: Vec<_> = (0..6)
            .map(|i| make_suggestion(&format!("cmd-{i}"), "Recent command"))
            .collect();
        let layout = compute_autocomplete_popup_layout(&items, 120, 8.4);
        assert_eq!(layout.scroll_gutter, AUTOCOMPLETE_SCROLL_GUTTER);
    }

    #[test]
    fn newlines_in_suggestion_are_flattened_to_single_line() {
        let item = make_suggestion("echo line1\nline2\r\nline3", "Recent\ncommand");
        let layout = compute_autocomplete_popup_layout(std::slice::from_ref(&item), 120, 8.4);
        let (cmd, desc) = format_autocomplete_row_text(&item, layout);
        assert!(!cmd.contains('\n') && !cmd.contains('\r'));
        assert!(!desc.contains('\n') && !desc.contains('\r'));
        assert_eq!(cmd, "echo line1 line2 line3");
        assert_eq!(desc, "Recent command");
    }

    #[test]
    fn split_drop_zone_resolves_nearest_edge_matching_lintas() {
        let bounds =
            iced::Rectangle::new(iced::Point::new(0.0, 0.0), iced::Size::new(400.0, 200.0));
        assert_eq!(
            compute_split_drop_zone(bounds, iced::Point::new(20.0, 100.0)),
            SplitDropZone::Left
        );
        assert_eq!(
            compute_split_drop_zone(bounds, iced::Point::new(380.0, 100.0)),
            SplitDropZone::Right
        );
        assert_eq!(
            compute_split_drop_zone(bounds, iced::Point::new(200.0, 10.0)),
            SplitDropZone::Top
        );
        assert_eq!(
            compute_split_drop_zone(bounds, iced::Point::new(200.0, 190.0)),
            SplitDropZone::Bottom
        );
    }
}
