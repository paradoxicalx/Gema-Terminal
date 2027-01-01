//! Root layout, frameless titlebar, 212px left sidebar, shared card/button/input
//! styles, and modal/toast overlays matching Lintas Terminal.

pub mod ai_panel;
pub mod app_lock;
pub mod browser;
pub mod code_highlight;
pub mod command_palette;
pub mod drawers;
pub mod file_row;
pub mod hermes;
pub mod hosts;
pub mod keychain;
pub mod known_hosts;
pub mod logs;
pub mod notes;
pub mod port_forwarding;
pub mod remote_desktop;
pub mod settings;
pub mod sftp;
pub mod snippet_batch;
pub mod snippets;
pub mod terminal;

use iced::overlay::menu;
use iced::widget::pane_grid::Axis;
use iced::widget::{
    button, canvas, checkbox, column, container, mouse_area, pick_list, row, scrollable, space,
    stack, text, text_input, toggler, tooltip, Column, Row,
};
use iced::{
    border, font, mouse, window, Alignment, Background, Border, Color, Element, Font, Length,
    Padding, Point, Rectangle, Shadow, Size, Vector,
};

use crate::fit_text::{fit_text, TIP_BACKGROUND, TIP_BORDER, TIP_DELAY, TIP_TEXT};
use crate::frames::dialog_frame;
use crate::icons;
use crate::snippet_batch::BatchMessage;
use crate::state::{
    ActiveTab, BrowserState, ContextMenuItem, ContextMenuState, DetachedTerminalWindow,
    DrawerState, GemaApp, Message, NewTeamVaultModal, SessionTab, TabDragState, TabDropKind, Toast,
    ToastTone, VaultSection, VaultSwitcherAnchor, TAB_MENU_WIDTH,
};
use crate::tab_strip::TabStrip;
use crate::theme::{Palette, ThemeMode};

pub(crate) const TITLEBAR_HEIGHT: f32 = 42.0;
const TAB_STRIP: iced::widget::Id = iced::widget::Id::new("titlebar-tabs");
const ADD_TAB_BUTTON: iced::widget::Id = iced::widget::Id::new("titlebar-add-tab");
const CONTEXT_MENU: iced::widget::Id = iced::widget::Id::new("context-menu");
const HIDDEN_TABS_BUTTON: iced::widget::Id = iced::widget::Id::new("titlebar-hidden-tabs");
const SETTINGS_BUTTON: iced::widget::Id = iced::widget::Id::new("titlebar-settings");
pub const SIDEBAR_WIDTH: f32 = 211.0;
pub const DRAWER_WIDTH: f32 = 396.0;
pub const PF_DRAWER_WIDTH: f32 = 440.0;
pub const TERMINAL_DRAWER_WIDTH: f32 = 320.0;
pub const MODERN_SCROLLBAR_WIDTH: f32 = 5.0;
pub const MODERN_SCROLLBAR_MARGIN: f32 = 2.0;

pub fn modern_scrollbar() -> scrollable::Scrollbar {
    scrollable::Scrollbar::new()
        .width(MODERN_SCROLLBAR_WIDTH)
        .scroller_width(MODERN_SCROLLBAR_WIDTH)
        .margin(MODERN_SCROLLBAR_MARGIN)
}

pub fn modern_scrollable_style(
    palette: Palette,
) -> impl Fn(&iced::Theme, scrollable::Status) -> scrollable::Style {
    let is_dark = palette.mode == ThemeMode::Dark;
    move |theme, status| {
        let base = scrollable::default(theme, status);
        let thumb_color = |alpha: f32| {
            if is_dark {
                Color::from_rgba(1.0, 1.0, 1.0, alpha)
            } else {
                Color::from_rgba(0.11, 0.13, 0.19, alpha)
            }
        };
        let rail_hover_bg = if is_dark {
            Color::from_rgba(1.0, 1.0, 1.0, 0.05)
        } else {
            Color::from_rgba(0.11, 0.13, 0.19, 0.05)
        };
        let make_rail =
            |disabled: bool, scroller_active: bool, dragged: bool, area_hovered: bool| {
                let alpha = if disabled {
                    0.0
                } else if dragged {
                    if is_dark {
                        0.52
                    } else {
                        0.56
                    }
                } else if scroller_active {
                    if is_dark {
                        0.38
                    } else {
                        0.42
                    }
                } else if area_hovered {
                    if is_dark {
                        0.24
                    } else {
                        0.26
                    }
                } else {
                    0.16
                };
                let bg = if !disabled && (scroller_active || dragged) {
                    Some(Background::Color(rail_hover_bg))
                } else {
                    None
                };
                scrollable::Rail {
                    background: bg,
                    border: Border {
                        radius: 999.0.into(),
                        width: 0.0,
                        color: Color::TRANSPARENT,
                    },
                    scroller: scrollable::Scroller {
                        background: Background::Color(if disabled {
                            Color::TRANSPARENT
                        } else {
                            thumb_color(alpha)
                        }),
                        border: Border {
                            radius: 999.0.into(),
                            width: 0.0,
                            color: Color::TRANSPARENT,
                        },
                    },
                }
            };

        let (vertical_rail, horizontal_rail) = match status {
            scrollable::Status::Active {
                is_horizontal_scrollbar_disabled,
                is_vertical_scrollbar_disabled,
            } => (
                make_rail(is_vertical_scrollbar_disabled, false, false, false),
                make_rail(is_horizontal_scrollbar_disabled, false, false, false),
            ),
            scrollable::Status::Hovered {
                is_horizontal_scrollbar_hovered,
                is_vertical_scrollbar_hovered,
                is_horizontal_scrollbar_disabled,
                is_vertical_scrollbar_disabled,
            } => (
                make_rail(
                    is_vertical_scrollbar_disabled,
                    is_vertical_scrollbar_hovered,
                    false,
                    true,
                ),
                make_rail(
                    is_horizontal_scrollbar_disabled,
                    is_horizontal_scrollbar_hovered,
                    false,
                    true,
                ),
            ),
            scrollable::Status::Dragged {
                is_horizontal_scrollbar_dragged,
                is_vertical_scrollbar_dragged,
                is_horizontal_scrollbar_disabled,
                is_vertical_scrollbar_disabled,
            } => (
                make_rail(
                    is_vertical_scrollbar_disabled,
                    false,
                    is_vertical_scrollbar_dragged,
                    true,
                ),
                make_rail(
                    is_horizontal_scrollbar_disabled,
                    false,
                    is_horizontal_scrollbar_dragged,
                    true,
                ),
            ),
        };

        scrollable::Style {
            container: container::Style::default(),
            vertical_rail,
            horizontal_rail,
            gap: None,
            auto_scroll: base.auto_scroll,
        }
    }
}

pub fn modern_scrollable<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    palette: Palette,
) -> scrollable::Scrollable<'a, M> {
    scrollable(content)
        .direction(scrollable::Direction::Vertical(modern_scrollbar()))
        .style(modern_scrollable_style(palette))
}

pub fn modern_scrollable_horizontal<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    palette: Palette,
) -> scrollable::Scrollable<'a, M> {
    scrollable(content)
        .direction(scrollable::Direction::Horizontal(modern_scrollbar()))
        .style(modern_scrollable_style(palette))
}

pub const FONT_BOLD: Font = Font {
    weight: font::Weight::Bold,
    ..Font::DEFAULT
};

pub const FONT_SEMIBOLD: Font = Font {
    weight: font::Weight::Semibold,
    ..Font::DEFAULT
};

pub const FONT_MEDIUM: Font = Font {
    weight: font::Weight::Medium,
    ..Font::DEFAULT
};

pub fn view_app(app: &GemaApp) -> Element<'_, Message> {
    let palette = Palette::for_mode(app.theme_mode);
    let titlebar = view_titlebar(app, palette, cfg!(target_os = "macos"));

    let body: Element<'_, Message> = match app.active_tab {
        ActiveTab::Vaults => view_vaults(app, palette),
        ActiveTab::Sftp => sftp::view_sftp_screen(app, palette),
        ActiveTab::Settings => settings::view_settings_screen(app, palette),
        ActiveTab::Session(tab_id) => terminal::view_session_tab(app, palette, tab_id),
        ActiveTab::Browser(tab_id) => browser::view_browser_tab(app, palette, tab_id),
        ActiveTab::Log(tab_id) => logs::view_log_viewer_tab(app, tab_id, palette),
        ActiveTab::Remote(tab_id) => crate::remote::view_remote_tab(app, palette, tab_id),
    };

    let workspace_body: Element<'_, Message> = if app.ai_panel.open {
        row![
            body,
            v_divider(palette.drawer_border),
            ai_panel::view_ai_panel(app, palette),
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    } else {
        body
    };

    let base = container(
        column![titlebar, workspace_body]
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg)),
        text_color: Some(palette.fg),
        ..container::Style::default()
    });

    let is_dragging_tab = app.tab_drag.as_ref().is_some_and(|d| d.active);
    let base_el: Element<'_, Message> = if is_dragging_tab {
        mouse_area(base)
            .interaction(mouse::Interaction::Grabbing)
            .into()
    } else {
        base.into()
    };

    let mut layers: Vec<Element<'_, Message>> = vec![base_el];

    if !app.toasts.is_empty() {
        layers.push(view_toast_overlay(palette, &app.toasts));
    }

    if app.vault_switcher_open {
        layers.push(view_vault_switcher_popover(app, palette));
    }

    if let Some(modal) = &app.new_team_vault_modal {
        layers.push(view_new_team_vault_modal(modal, palette));
    }

    if let Some(menu_state) = &app.context_menu {
        if menu_state.window_id.is_none() {
            layers.push(context_menu_overlay(app, palette, menu_state));
        }
    }

    if let Some(drag) = &app.tab_drag {
        if drag.active && drag.cursor_outside_window && drag.source_window.is_none() {
            layers.push(view_tab_detach_hint(palette));
        } else if drag.active && !drag.cursor_outside_window && drag.current_window.is_none() {
            layers.push(view_tab_drag_ghost_overlay(app, drag, palette));
        }
    }

    if let Some(drag) = app.sftp.drag.as_ref().filter(|drag| drag.active) {
        layers.push(sftp::view_drag_label(app, drag, palette));
    }

    if let Some(modal) = &app.active_snippet_run {
        layers.push(snippets::view_snippet_run_modal(modal, palette));
    }

    if let Some(batch) = app.snippet_batch.as_ref().filter(|batch| batch.shown) {
        layers.push(snippet_batch::view_snippet_batch(app, batch, palette));
    }

    if let Some(modal) = &app.sftp.modal {
        layers.push(sftp::view_sftp_modal(palette, modal));
    }

    if let Some(modal) = &app.active_prompt {
        layers.push(terminal::view_prompt_modal(palette, modal));
    }

    if let Some(dialog) = &app.autopilot_dialog {
        layers.push(ai_panel::view_autopilot_dialog(dialog, palette));
    }

    if let Some(modal) = &app.share_modal {
        layers.push(terminal::view_share_modal(modal, palette));
    }

    if let Some(modal) = &app.remove_confirm_modal {
        layers.push(hosts::view_remove_confirm_modal(app, modal, palette));
    }

    if let Some(modal) = &app.import_modal {
        layers.push(hosts::view_import_modal(modal, palette));
    }

    if app.command_palette.open {
        layers.push(command_palette::view_command_palette(app, palette));
    }

    stack(layers)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// Leaves room for the window buttons that macOS draws over the bar.
pub(crate) fn titlebar_padding(is_macos: bool) -> Padding {
    Padding::from([0.0, 8.0]).left(if is_macos { 78.0 } else { 8.0 })
}

fn view_titlebar(app: &GemaApp, palette: Palette, is_macos: bool) -> Element<'_, Message> {
    let settings_active = app.active_tab == ActiveTab::Settings;
    let settings_fg = if settings_active {
        Color::WHITE
    } else {
        palette.titlebar_fg
    };
    let settings_btn = button(centered_icon(icons::SETTINGS, 16.0, settings_fg))
        .width(Length::Fixed(32.0))
        .height(Length::Fixed(32.0))
        .padding(0)
        .on_press(Message::ActivateTab(ActiveTab::Settings))
        .style(move |_, status| button::Style {
            background: Some(Background::Color(if settings_active {
                Color::from_rgba(1.0, 1.0, 1.0, 0.16)
            } else if matches!(status, button::Status::Hovered) {
                Color::from_rgba(1.0, 1.0, 1.0, 0.1)
            } else {
                Color::TRANSPARENT
            })),
            text_color: settings_fg,
            border: Border {
                radius: 6.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        });

    // Without their names, Workspace and SFTP leave room for one more tab.
    let has_tabs = app.sessions.iter().any(|s| s.owner_window.is_none())
        || !app.open_log_tabs.is_empty()
        || !app.remote_tabs.is_empty()
        || !app.browser.tabs.is_empty();
    let names_fit = !has_tabs || app.window_width >= 1000.0;

    let vaults_active = app.active_tab == ActiveTab::Vaults;
    let vaults_chip = title_tab_chip(
        icons::SERVER,
        names_fit.then_some("Workspace"),
        vaults_active,
        false,
        palette,
        Message::ActivateTab(ActiveTab::Vaults),
    );

    let sftp_active = app.active_tab == ActiveTab::Sftp;
    let sftp_chip = title_tab_chip(
        icons::FOLDER,
        names_fit.then_some("SFTP"),
        sftp_active,
        true,
        palette,
        Message::ActivateTab(ActiveTab::Sftp),
    );

    let pinned = |name: &'static str, chip| {
        if names_fit {
            chip
        } else {
            with_tip(chip, name)
        }
    };
    let mut pinned_row = Row::new()
        .spacing(6)
        .align_y(Alignment::Center)
        .push(pinned("Workspace", vaults_chip))
        .push(pinned("SFTP", sftp_chip))
        .push(v_divider_fixed(Color::from_rgba(1.0, 1.0, 1.0, 0.12), 18.0));

    if app.active_tab == ActiveTab::Settings {
        let close_settings = button(centered_icon(
            icons::CLOSE,
            12.0,
            Color::from_rgba(1.0, 1.0, 1.0, 0.78),
        ))
        .width(Length::Fixed(18.0))
        .height(Length::Fixed(18.0))
        .padding(0)
        .on_press(Message::ActivateTab(ActiveTab::Vaults))
        .style(move |_, status| button::Style {
            background: Some(Background::Color(
                if matches!(status, button::Status::Hovered) {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.14)
                } else {
                    Color::TRANSPARENT
                },
            )),
            text_color: Color::WHITE,
            border: Border {
                radius: 4.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        });
        let settings_chip = button(
            container(
                row![
                    icons::icon(icons::SETTINGS, 14.0, palette.titlebar_fg),
                    text("Settings")
                        .size(13.0)
                        .font(FONT_MEDIUM)
                        .color(palette.titlebar_fg)
                        .wrapping(text::Wrapping::None),
                    close_settings,
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .height(Length::Fill)
            .align_y(Alignment::Center),
        )
        .height(Length::Fixed(30.0))
        .padding([0, 10])
        .on_press(Message::ActivateTab(ActiveTab::Settings))
        .style(move |_, _| button::Style {
            background: Some(Background::Color(palette.titlebar_tab_active)),
            text_color: palette.titlebar_fg,
            border: Border {
                radius: 7.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        });
        pinned_row = pinned_row.push(settings_chip);
    }

    let mut tabs = Vec::new();
    let mut active_index = None;

    for session in app.sessions.iter().filter(|s| s.owner_window.is_none()) {
        let is_active = app.active_tab == ActiveTab::Session(session.id);
        if is_active {
            active_index = Some(tabs.len());
        }
        let chip = view_session_tab_chip(app, session, is_active, None, palette);
        tabs.push(
            container(chip)
                .id(tab_chip_id(ActiveTab::Session(session.id)))
                .into(),
        );
    }

    for log_tab in &app.open_log_tabs {
        let is_active = app.active_tab == ActiveTab::Log(log_tab.id);
        let close_chip = button(centered_icon(
            icons::CLOSE,
            13.0,
            Color::from_rgba(1.0, 1.0, 1.0, 0.82),
        ))
        .width(Length::Fixed(20.0))
        .height(Length::Fixed(20.0))
        .padding(0)
        .on_press(Message::CloseLogTab(log_tab.id))
        .style(move |_, status| button::Style {
            background: Some(Background::Color(
                if matches!(status, button::Status::Hovered) {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.16)
                } else {
                    Color::TRANSPARENT
                },
            )),
            text_color: Color::WHITE,
            border: Border {
                radius: 4.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        });

        let label = tab_label(log_tab.title.clone(), palette.titlebar_fg);

        let kind_icon = icons::icon(icons::FILE_TEXT, 14.0, Color::from_rgba(1.0, 1.0, 1.0, 0.7));

        let log_ctx = build_common_tab_context_menu(
            app,
            ActiveTab::Log(log_tab.id),
            None,
            Message::CloseLogTab(log_tab.id),
        );
        let chip = mouse_area(
            button(
                container(
                    row![close_chip, label, kind_icon]
                        .spacing(7)
                        .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .height(Length::Fill)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .height(Length::Fixed(30.0))
            .padding(Padding {
                top: 0.0,
                right: 8.0,
                bottom: 0.0,
                left: 6.0,
            })
            .on_press(Message::ActivateTab(ActiveTab::Log(log_tab.id)))
            .style(move |_, status| {
                let bg = if is_active {
                    palette.titlebar_tab_active
                } else if matches!(status, button::Status::Hovered) {
                    Color::from_rgb8(0x28, 0x2d, 0x3b)
                } else {
                    palette.titlebar_tab
                };
                button::Style {
                    background: Some(Background::Color(bg)),
                    text_color: palette.titlebar_fg,
                    border: Border {
                        radius: 7.0.into(),
                        ..Border::default()
                    },
                    ..button::Style::default()
                }
            }),
        )
        .on_middle_press(Message::CloseLogTab(log_tab.id))
        .on_right_press(Message::OpenContextMenuFor(None, log_ctx));

        if is_active {
            active_index = Some(tabs.len());
        }
        tabs.push(chip.into());
    }

    for remote_tab in &app.remote_tabs {
        let is_active = app.active_tab == ActiveTab::Remote(remote_tab.id);
        let close_chip = button(centered_icon(
            icons::CLOSE,
            13.0,
            Color::from_rgba(1.0, 1.0, 1.0, 0.82),
        ))
        .width(Length::Fixed(20.0))
        .height(Length::Fixed(20.0))
        .padding(0)
        .on_press(Message::CloseRemoteTab(remote_tab.id))
        .style(move |_, status| button::Style {
            background: Some(Background::Color(
                if matches!(status, button::Status::Hovered) {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.16)
                } else {
                    Color::TRANSPARENT
                },
            )),
            text_color: Color::WHITE,
            border: Border {
                radius: 4.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        });

        let label = tab_label(remote_tab.title.clone(), palette.titlebar_fg);

        let kind_icon = icons::icon(icons::MONITOR, 14.0, Color::from_rgba(1.0, 1.0, 1.0, 0.7));

        let remote_ctx = build_common_tab_context_menu(
            app,
            ActiveTab::Remote(remote_tab.id),
            None,
            Message::CloseRemoteTab(remote_tab.id),
        );
        let chip = mouse_area(
            button(
                container(
                    row![close_chip, label, kind_icon]
                        .spacing(7)
                        .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .height(Length::Fill)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .height(Length::Fixed(30.0))
            .padding(Padding {
                top: 0.0,
                right: 8.0,
                bottom: 0.0,
                left: 6.0,
            })
            .on_press(Message::ActivateTab(ActiveTab::Remote(remote_tab.id)))
            .style(move |_, status| {
                let bg = if is_active {
                    palette.titlebar_tab_active
                } else if matches!(status, button::Status::Hovered) {
                    Color::from_rgb8(0x28, 0x2d, 0x3b)
                } else {
                    palette.titlebar_tab
                };
                button::Style {
                    background: Some(Background::Color(bg)),
                    text_color: palette.titlebar_fg,
                    border: Border {
                        radius: 7.0.into(),
                        ..Border::default()
                    },
                    ..button::Style::default()
                }
            }),
        )
        .on_middle_press(Message::CloseRemoteTab(remote_tab.id))
        .on_right_press(Message::OpenContextMenuFor(None, remote_ctx));

        if is_active {
            active_index = Some(tabs.len());
        }
        tabs.push(chip.into());
    }

    for btab in &app.browser.tabs {
        let is_active = app.active_tab == ActiveTab::Browser(btab.id);
        let status_color = if btab.error.is_some() {
            palette.danger
        } else if btab.loading {
            palette.warn
        } else {
            palette.ok
        };
        let dot = container(space::horizontal().width(Length::Fixed(7.0)))
            .width(Length::Fixed(7.0))
            .height(Length::Fixed(7.0))
            .style(move |_| container::Style {
                background: Some(Background::Color(status_color)),
                border: Border {
                    radius: 3.5.into(),
                    ..Border::default()
                },
                ..container::Style::default()
            });

        let kind_icon = icons::icon(icons::GLOBE, 14.0, Color::from_rgba(1.0, 1.0, 1.0, 0.78));

        let close_chip = button(centered_icon(
            icons::CLOSE,
            13.0,
            Color::from_rgba(1.0, 1.0, 1.0, 0.82),
        ))
        .width(Length::Fixed(20.0))
        .height(Length::Fixed(20.0))
        .padding(0)
        .on_press(Message::BrowserCloseTab(btab.id))
        .style(move |_, status| button::Style {
            background: Some(Background::Color(
                if matches!(status, button::Status::Hovered) {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.16)
                } else {
                    Color::TRANSPARENT
                },
            )),
            text_color: Color::WHITE,
            border: Border {
                radius: 4.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        });

        let label = tab_label(BrowserState::tab_display_title(btab), palette.titlebar_fg);

        let right_meta = row![dot, kind_icon].spacing(5).align_y(Alignment::Center);

        let browser_ctx = build_common_tab_context_menu(
            app,
            ActiveTab::Browser(btab.id),
            None,
            Message::BrowserCloseTab(btab.id),
        );
        let chip = mouse_area(
            button(
                container(
                    row![close_chip, label, right_meta]
                        .spacing(7)
                        .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .height(Length::Fill)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .height(Length::Fixed(30.0))
            .padding(Padding {
                top: 0.0,
                right: 8.0,
                bottom: 0.0,
                left: 6.0,
            })
            .on_press(Message::ActivateTab(ActiveTab::Browser(btab.id)))
            .style(move |_, status| {
                let bg = if is_active {
                    palette.titlebar_tab_active
                } else if matches!(status, button::Status::Hovered) {
                    Color::from_rgb8(0x28, 0x2d, 0x3b)
                } else {
                    palette.titlebar_tab
                };
                button::Style {
                    background: Some(Background::Color(bg)),
                    text_color: palette.titlebar_fg,
                    border: Border {
                        radius: 7.0.into(),
                        ..Border::default()
                    },
                    ..button::Style::default()
                }
            }),
        )
        .on_middle_press(Message::BrowserCloseTab(btab.id))
        .on_right_press(Message::OpenContextMenuFor(None, browser_ctx));

        if is_active {
            active_index = Some(tabs.len());
        }
        tabs.push(chip.into());
    }

    let add_tab_btn = button(centered_icon(icons::PLUS, 18.0, palette.titlebar_fg))
        .width(Length::Fixed(32.0))
        .height(Length::Fixed(32.0))
        .padding(0)
        .on_press(Message::OpenNewLocalTab)
        .style(move |_, status| button::Style {
            background: Some(Background::Color(
                if matches!(status, button::Status::Hovered) {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.1)
                } else {
                    Color::TRANSPARENT
                },
            )),
            text_color: palette.titlebar_fg,
            border: Border {
                radius: 6.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        });

    let drag_region = mouse_area(
        container(space::horizontal())
            .width(Length::Fill)
            .height(Length::Fixed(TITLEBAR_HEIGHT)),
    )
    .on_press(Message::DragWindow)
    .on_double_click(Message::MaximizeWindow);

    let tabs_and_drag = view_tabs_and_drag(
        app,
        palette,
        None,
        tabs,
        active_index,
        add_tab_btn,
        drag_region,
    );

    let is_session = matches!(app.active_tab, ActiveTab::Session(_));
    let ai_btn = titlebar_action_btn(
        icons::SPARKLES,
        15.0,
        app.ai_panel.open,
        true,
        palette,
        Some(Message::ToggleAiPanel),
    );

    let mut bar = Row::new().spacing(6).align_y(Alignment::Center);
    bar = bar
        .push(container(settings_btn).id(SETTINGS_BUTTON))
        .push(pinned_row)
        .push(tabs_and_drag);
    if let ActiveTab::Session(tab_id) = app.active_tab {
        if let Some(focused_pane) = app
            .sessions
            .iter()
            .find(|t| t.id == tab_id)
            .map(|t| t.focused_pane)
        {
            let split_v_active = app
                .split_menu
                .is_some_and(|(t, _, a)| t == tab_id && a == Axis::Vertical);
            let split_h_active = app
                .split_menu
                .is_some_and(|(t, _, a)| t == tab_id && a == Axis::Horizontal);
            bar = bar
                .push(titlebar_action_btn(
                    icons::COLUMNS,
                    15.0,
                    split_v_active,
                    true,
                    palette,
                    Some(Message::OpenSplitTargetMenu(
                        tab_id,
                        focused_pane,
                        Axis::Vertical,
                    )),
                ))
                .push(titlebar_action_btn(
                    icons::ROWS,
                    15.0,
                    split_h_active,
                    true,
                    palette,
                    Some(Message::OpenSplitTargetMenu(
                        tab_id,
                        focused_pane,
                        Axis::Horizontal,
                    )),
                ));
        }
        let share_active = app.focused_active_share().is_some();
        let share_btn = titlebar_action_btn(
            icons::SHARE,
            15.0,
            share_active,
            true,
            palette,
            Some(Message::OpenShareModal),
        );
        bar = bar.push(share_btn);
    }
    bar = bar.push(ai_btn);
    if is_session {
        let drawer_btn = titlebar_action_btn(
            icons::PANEL_RIGHT,
            15.0,
            app.terminal_drawer_open,
            true,
            palette,
            Some(Message::ToggleTerminalDrawer),
        );
        bar = bar.push(drawer_btn);
    }

    if !is_macos {
        let win_min = icon_btn(
            icons::MINUS,
            16.0,
            palette.titlebar_fg,
            Color::from_rgba(1.0, 1.0, 1.0, 0.1),
            Message::MinimizeWindow,
        );
        let win_max = icon_btn(
            icons::SQUARE,
            13.0,
            palette.titlebar_fg,
            Color::from_rgba(1.0, 1.0, 1.0, 0.1),
            Message::MaximizeWindow,
        );
        let win_close = button(centered_icon(icons::CLOSE, 16.0, Color::WHITE))
            .width(Length::Fixed(32.0))
            .height(Length::Fixed(32.0))
            .padding(0)
            .on_press(Message::CloseWindow)
            .style(move |_, status| button::Style {
                background: Some(Background::Color(
                    if matches!(status, button::Status::Hovered) {
                        Color::from_rgb8(0xe5, 0x48, 0x4d)
                    } else {
                        Color::TRANSPARENT
                    },
                )),
                text_color: Color::WHITE,
                border: Border {
                    radius: 6.0.into(),
                    ..Border::default()
                },
                ..button::Style::default()
            });
        bar = bar.push(
            row![win_min, win_max, win_close]
                .spacing(2)
                .align_y(Alignment::Center),
        );
    }

    container(bar)
        .width(Length::Fill)
        .height(Length::Fixed(TITLEBAR_HEIGHT))
        .padding(titlebar_padding(is_macos))
        .align_y(Alignment::Center)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.titlebar_bg)),
            text_color: Some(palette.titlebar_fg),
            ..container::Style::default()
        })
        .into()
}

/// Explains a button that only shows an icon, once the mouse rests on it.
pub fn with_tip<'a>(
    content: impl Into<Element<'a, Message>>,
    tip: &'a str,
) -> Element<'a, Message> {
    tooltip(
        content,
        container(text(tip).size(12.0).color(TIP_TEXT))
            .padding([5, 8])
            .style(|_| container::Style {
                background: Some(Background::Color(TIP_BACKGROUND)),
                border: Border {
                    color: TIP_BORDER,
                    width: 1.0,
                    radius: 6.0.into(),
                },
                ..container::Style::default()
            }),
        tooltip::Position::Bottom,
    )
    .gap(4)
    .padding(0)
    .delay(TIP_DELAY)
    .into()
}

/// What an icon button does, told by the message that it sends.
fn icon_tip(message: &Message) -> Option<&'static str> {
    Some(match message {
        Message::ToggleAiPanel => "AI assistant",
        Message::OpenSplitTargetMenu(_, _, Axis::Vertical) => "Split right",
        Message::OpenSplitTargetMenu(_, _, Axis::Horizontal) => "Split down",
        Message::OpenShareModal => "Share this terminal",
        Message::ToggleTerminalDrawer => "Snippets, history and session info",
        Message::ToggleHostsView => "Switch between grid and list",
        Message::ToggleTagPopover => "Filter by tag",
        Message::ToggleHostsSort => "Sort by name or last use",
        Message::TogglePfSortMenu => "Sort",
        Message::ToggleKeychainSearch => "Search",
        Message::OpenEditGroupDrawer(_)
        | Message::OpenEditHostDrawer(_)
        | Message::OpenEditBrowserProfileDrawer(_) => "Edit",
        Message::CopyPublicKey(_) => "Copy public key",
        Message::RunSnippet(_) => "Run in terminal",
        Message::SnippetBatch(BatchMessage::Open(_)) => "Run on hosts",
        Message::CopySnippet(_) => "Copy command",
        Message::NotesCopyContent => "Copy note",
        Message::NotesArmDelete => "Delete note",
        Message::LogsDelete(_) => "Delete log",
        Message::HermesRefresh | Message::RefreshSerialPorts => "Refresh",
        Message::SftpCancelTransfer(_) => "Cancel transfer",
        Message::SftpEditorZoom(_, step) if *step < 0.0 => "Smaller text",
        Message::SftpEditorZoom(..) => "Larger text",
        Message::SftpEditorFindStep(_, step) if *step < 0 => "Previous match",
        Message::SftpEditorFindStep(..) => "Next match",
        Message::BrowserBack => "Back",
        Message::BrowserForward => "Forward",
        Message::BrowserReload => "Reload",
        Message::BrowserToggleInspector | Message::CloseLogTab(_) => "Close",
        Message::OpenContextMenu(_) => "More actions",
        _ => return None,
    })
}

fn titlebar_action_btn<'a>(
    bytes: &'static [u8],
    size: f32,
    active: bool,
    enabled: bool,
    palette: Palette,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    let fg = if !enabled {
        Color::from_rgba(
            palette.titlebar_fg.r,
            palette.titlebar_fg.g,
            palette.titlebar_fg.b,
            0.35,
        )
    } else if active {
        Color::WHITE
    } else {
        palette.titlebar_fg
    };
    let tip = on_press.as_ref().and_then(icon_tip);
    let mut btn = button(centered_icon(bytes, size, fg))
        .width(Length::Fixed(32.0))
        .height(Length::Fixed(32.0))
        .padding(0)
        .style(move |_, status| {
            let bg = if active {
                Color::from_rgba(1.0, 1.0, 1.0, 0.16)
            } else if enabled && matches!(status, button::Status::Hovered) {
                Color::from_rgba(1.0, 1.0, 1.0, 0.1)
            } else {
                Color::TRANSPARENT
            };
            button::Style {
                background: Some(Background::Color(bg)),
                text_color: fg,
                border: Border {
                    radius: 6.0.into(),
                    ..Border::default()
                },
                ..button::Style::default()
            }
        });
    if let Some(msg) = on_press {
        btn = btn.on_press(msg);
    }
    match tip {
        Some(tip) => with_tip(btn, tip),
        None => btn.into(),
    }
}

fn tab_chip_id(tab: ActiveTab) -> iced::widget::Id {
    format!("tab-{tab:?}").into()
}

/// The name of a tab, shortened to the width that the tab has.
fn tab_label<'a>(title: String, color: Color) -> Element<'a, Message> {
    container(fit_text(title).size(13.0).font(FONT_MEDIUM).color(color))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_y(Alignment::Center)
        .into()
}

/// The tabs in the bar of a window, in the order in which they are shown.
fn tabs_of_window(app: &GemaApp, window: Option<iced::window::Id>) -> Vec<ActiveTab> {
    let sessions = app.sessions.iter().filter(|t| t.owner_window == window);
    let mut tabs: Vec<ActiveTab> = sessions.map(|t| ActiveTab::Session(t.id)).collect();
    if window.is_none() {
        tabs.extend(app.open_log_tabs.iter().map(|t| ActiveTab::Log(t.id)));
        tabs.extend(app.remote_tabs.iter().map(|t| ActiveTab::Remote(t.id)));
        tabs.extend(app.browser.tabs.iter().map(|t| ActiveTab::Browser(t.id)));
    }
    tabs
}

fn session_icon(session: &SessionTab) -> &'static [u8] {
    if session.is_split() {
        icons::COLUMNS
    } else if session.is_local_only() {
        icons::TERMINAL_PROMPT
    } else {
        icons::SERVER
    }
}

/// The entry that goes to a tab.
fn tab_menu_item(
    app: &GemaApp,
    window: Option<iced::window::Id>,
    tab: ActiveTab,
) -> Option<ContextMenuItem> {
    let (label, icon) = match tab {
        ActiveTab::Session(id) => {
            let session = app.sessions.iter().find(|t| t.id == id)?;
            (session.title.clone(), session_icon(session))
        }
        ActiveTab::Log(id) => {
            let log = app.open_log_tabs.iter().find(|t| t.id == id)?;
            (log.title.clone(), icons::FILE_TEXT)
        }
        ActiveTab::Remote(id) => {
            let remote = app.remote_tabs.iter().find(|t| t.id == id)?;
            (remote.title.clone(), icons::MONITOR)
        }
        ActiveTab::Browser(id) => {
            let title = BrowserState::tab_display_title(app.browser.tab(id)?);
            (title, icons::GLOBE)
        }
        ActiveTab::Vaults | ActiveTab::Sftp | ActiveTab::Settings => return None,
    };
    let action = match (window, tab) {
        (Some(_), ActiveTab::Session(id)) => Message::ActivateTabInWindow(window, id),
        _ => Message::ActivateTab(tab),
    };
    Some(ContextMenuItem {
        label,
        icon: Some(icon),
        danger: false,
        divider_before: false,
        action: Box::new(action),
    })
}

/// The tabs, the button for a new one, and the empty part that moves the window.
fn view_tabs_and_drag<'a>(
    app: &'a GemaApp,
    palette: Palette,
    window: Option<iced::window::Id>,
    tabs: Vec<Element<'a, Message>>,
    active: Option<usize>,
    add_tab_btn: impl Into<Element<'a, Message>>,
    drag_region: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    const SPACING: f32 = 6.0;
    const ADD_TAB_WIDTH: f32 = 32.0;
    /// There is always something to move the window with.
    const MIN_DRAG_WIDTH: f32 = 24.0;

    let reserved = ADD_TAB_WIDTH + MIN_DRAG_WIDTH + 2.0 * SPACING;
    let more = button(centered_icon(
        icons::CHEVRON_DOWN,
        16.0,
        palette.titlebar_fg,
    ))
    .width(Length::Fixed(28.0))
    .height(Length::Fixed(28.0))
    .padding(0)
    .on_press(Message::NoOp)
    .style(move |_, status| button::Style {
        background: Some(Background::Color(
            if matches!(status, button::Status::Hovered) {
                Color::from_rgba(1.0, 1.0, 1.0, 0.1)
            } else {
                Color::TRANSPARENT
            },
        )),
        text_color: palette.titlebar_fg,
        border: Border {
            radius: 6.0.into(),
            ..Border::default()
        },
        ..button::Style::default()
    });
    let more = container(with_tip(more, "Hidden tabs")).id(HIDDEN_TABS_BUTTON);
    let on_more = move |hidden: Vec<usize>, place: Rectangle| {
        let all = tabs_of_window(app, window);
        let items = hidden
            .into_iter()
            .filter_map(|index| tab_menu_item(app, window, *all.get(index)?))
            .collect();
        let right = place.x + place.width;
        let position = Point::new(right - TAB_MENU_WIDTH, place.y + place.height + 4.0);
        Message::OpenTabMenu(window, position, items)
    };
    let strip = TabStrip::new(
        TAB_STRIP,
        tabs,
        more.into(),
        on_more,
        active,
        30.0,
        reserved,
    );
    row![
        strip,
        container(add_tab_btn).id(ADD_TAB_BUTTON),
        drag_region.into()
    ]
    .spacing(SPACING)
    .width(Length::Fill)
    .align_y(Alignment::Center)
    .into()
}

fn title_tab_chip<'a>(
    icon_bytes: &'static [u8],
    label: Option<&'a str>,
    active: bool,
    highlight_on_hover: bool,
    palette: Palette,
    on_press: Message,
) -> Element<'a, Message> {
    button(
        container(
            row![icons::icon(icon_bytes, 14.0, palette.titlebar_fg)]
                .push(label.map(|label| {
                    text(label)
                        .size(13.0)
                        .font(FONT_MEDIUM)
                        .color(palette.titlebar_fg)
                        .wrapping(text::Wrapping::None)
                }))
                .spacing(7)
                .align_y(Alignment::Center),
        )
        .height(Length::Fill)
        .align_y(Alignment::Center),
    )
    .height(Length::Fixed(30.0))
    .padding([0, 10])
    .on_press(on_press)
    .style(move |_, status| {
        let bg = if active || (highlight_on_hover && matches!(status, button::Status::Hovered)) {
            palette.titlebar_tab_active
        } else if matches!(status, button::Status::Hovered) {
            Color::from_rgb8(0x28, 0x2d, 0x3b)
        } else {
            palette.titlebar_tab
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: palette.titlebar_fg,
            border: Border {
                radius: 7.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        }
    })
    .into()
}

fn view_vaults<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let sidebar = view_sidebar(app, palette);
    let main_content: Element<'a, Message> = match app.active_section {
        VaultSection::Hosts => hosts::view_hosts_screen(app, palette),
        VaultSection::RemoteDesktop => remote_desktop::view_remote_desktop_screen(app, palette),
        VaultSection::Keychain => keychain::view_keychain_screen(app, palette),
        VaultSection::KnownHosts => known_hosts::view_known_hosts_screen(app, palette),
        VaultSection::PortForwarding => port_forwarding::view_port_forwarding_screen(app, palette),
        VaultSection::Snippets => snippets::view_snippets_screen(app, palette),
        VaultSection::Notes => notes::view_notes_screen(app, palette),
        VaultSection::Logs => logs::view_logs_screen(app, palette),
        VaultSection::Browser => browser::view_browser_profiles_screen(app, palette),
        VaultSection::Hermes => hermes::view_hermes_screen(app, palette),
    };

    let base_layout = row![sidebar, v_divider(palette.border), main_content]
        .width(Length::Fill)
        .height(Length::Fill);

    if let Some(drawer) = &app.drawer {
        let drawer_el = match drawer {
            DrawerState::Host(d) => drawers::view_host_drawer(app, palette, d),
            DrawerState::Group(d) => drawers::view_group_drawer(app, palette, d),
            DrawerState::Identity(d) => drawers::view_identity_drawer(app, palette, d),
            DrawerState::Key(d) => drawers::view_key_drawer(app, palette, d),
            DrawerState::Snippet(d) => drawers::view_snippet_drawer(app, palette, d),
            DrawerState::PortForward(d) => drawers::view_port_forward_drawer(app, palette, d),
            DrawerState::RemoteDesktop(d) => {
                remote_desktop::view_remote_desktop_drawer(app, palette, d)
            }
            DrawerState::Serial(d) => drawers::view_serial_drawer(palette, d),
            DrawerState::BrowserProfile(d) => drawers::view_browser_profile_drawer(palette, d),
        };
        let drawer_overlay = container(drawer_el)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::End);
        stack![base_layout, drawer_overlay]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    } else {
        base_layout.into()
    }
}

pub fn view_vault_switcher_chip<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let is_team = app.active_vault_id.is_some();
    let is_open =
        app.vault_switcher_open && app.vault_switcher_anchor == VaultSwitcherAnchor::HostsToolbar;
    let icon_bytes = if is_team { icons::USERS } else { icons::SERVER };
    let icon_color = if is_team {
        Color::from_rgb8(0x10, 0xb9, 0x81)
    } else {
        Color::from_rgb8(0x3b, 0x82, 0xf6)
    };
    let chevron = if is_open {
        icons::CHEVRON_UP
    } else {
        icons::CHEVRON_DOWN
    };
    let label = app.active_vault_label();
    button(
        container(
            row![
                icons::icon(icon_bytes, 15.0, icon_color),
                text(label)
                    .size(13.0)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg)
                    .wrapping(text::Wrapping::None),
                icons::icon(
                    chevron,
                    14.0,
                    Color::from_rgba(
                        palette.fg_muted.r,
                        palette.fg_muted.g,
                        palette.fg_muted.b,
                        0.75
                    )
                ),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .height(Length::Fill)
        .align_y(Alignment::Center),
    )
    .height(Length::Fixed(32.0))
    .padding([0, 12])
    .on_press(Message::ToggleVaultSwitcherFrom(
        VaultSwitcherAnchor::HostsToolbar,
    ))
    .style(move |_, status| button::Style {
        background: Some(Background::Color(
            if is_open || matches!(status, button::Status::Hovered) {
                palette.hover
            } else {
                palette.bg_input
            },
        )),
        text_color: palette.fg,
        border: Border {
            width: 1.0,
            color: if is_open {
                palette.primary_blue
            } else {
                palette.border
            },
            radius: 7.0.into(),
        },
        ..button::Style::default()
    })
    .into()
}

pub fn view_vault_switcher_panel<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let is_team = app.active_vault_id.is_some();
    let is_open =
        app.vault_switcher_open && app.vault_switcher_anchor == VaultSwitcherAnchor::DrawerHeader;
    let icon_bytes = if is_team { icons::USERS } else { icons::SERVER };
    let icon_color = if is_team {
        Color::from_rgb8(0x10, 0xb9, 0x81)
    } else {
        Color::from_rgb8(0x3b, 0x82, 0xf6)
    };
    let chevron = if is_open {
        icons::CHEVRON_UP
    } else {
        icons::CHEVRON_DOWN
    };
    button(
        row![
            icons::icon(icon_bytes, 13.0, icon_color),
            text(app.active_vault_label())
                .size(12.5)
                .font(FONT_MEDIUM)
                .color(palette.fg_muted)
                .wrapping(text::Wrapping::None),
            icons::icon(
                chevron,
                11.0,
                Color::from_rgba(
                    palette.fg_muted.r,
                    palette.fg_muted.g,
                    palette.fg_muted.b,
                    0.75
                )
            ),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .padding([3, 6])
    .on_press(Message::ToggleVaultSwitcherFrom(
        VaultSwitcherAnchor::DrawerHeader,
    ))
    .style(move |_, status| button::Style {
        background: Some(Background::Color(
            if is_open || matches!(status, button::Status::Hovered) {
                palette.hover
            } else {
                Color::TRANSPARENT
            },
        )),
        text_color: palette.fg_muted,
        border: Border {
            radius: 6.0.into(),
            ..Border::default()
        },
        ..button::Style::default()
    })
    .into()
}

fn view_vault_switcher_popover<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let mut menu_col = Column::new().spacing(2).width(Length::Fixed(248.0));
    menu_col = menu_col.push(
        container(
            text("SELECT VAULT")
                .size(11.0)
                .font(FONT_SEMIBOLD)
                .color(palette.fg_muted),
        )
        .padding([6, 10]),
    );

    menu_col = menu_col.push(vault_menu_row(
        icons::SERVER,
        "Personal vault",
        "Local storage on this device",
        app.active_vault_id.is_none(),
        palette,
        Message::SelectActiveVault(None),
    ));

    if !app.team_vaults.is_empty() {
        menu_col = menu_col.push(
            container(
                text("Team Vaults")
                    .size(11.5)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg_muted),
            )
            .padding([8, 10]),
        );
        for v in &app.team_vaults {
            let active = app.active_vault_id.as_deref() == Some(v.id.as_str());
            menu_col = menu_col.push(vault_menu_row(
                icons::USERS,
                &v.name,
                "End-to-end encrypted",
                active,
                palette,
                Message::SelectActiveVault(Some(v.id.clone())),
            ));
        }
    }

    menu_col = menu_col.push(container(h_divider(palette.border)).padding([4, 0]));
    if app.team_config.is_some() {
        menu_col = menu_col.push(vault_action_row(
            icons::PLUS,
            "New Team Vault...",
            palette,
            Message::OpenNewTeamVaultModal,
        ));
    }
    if app.team_config.is_some() && !app.team_vaults.is_empty() {
        menu_col = menu_col.push(vault_action_row(
            icons::REFRESH,
            if app.sync_ui.busy {
                "Syncing Vaults…"
            } else {
                "Sync Current Vault"
            },
            palette,
            Message::SyncNowAll,
        ));
    }
    menu_col = menu_col.push(vault_action_row(
        icons::SETTINGS,
        "Manage Team Server...",
        palette,
        Message::OpenTeamSyncSettings,
    ));

    let menu_bg = if palette.mode == ThemeMode::Dark {
        Color::from_rgb8(0x1b, 0x1e, 0x2e)
    } else {
        palette.bg_elev
    };
    let menu_border = if palette.mode == ThemeMode::Dark {
        Color::from_rgb8(0x2c, 0x31, 0x49)
    } else {
        Color::from_rgb8(0xcb, 0xd5, 0xe1)
    };

    let popover = mouse_area(
        container(menu_col)
            .padding(6)
            .style(move |_| container::Style {
                background: Some(Background::Color(menu_bg)),
                border: Border {
                    width: 1.0,
                    color: menu_border,
                    radius: 10.0.into(),
                },
                shadow: palette.shadow_popover(),
                ..container::Style::default()
            }),
    )
    .on_press(Message::NoOp);

    let (align_x, pad) = match app.vault_switcher_anchor {
        VaultSwitcherAnchor::HostsToolbar => (
            Alignment::Start,
            Padding {
                top: TITLEBAR_HEIGHT + 104.0,
                left: SIDEBAR_WIDTH + 15.0,
                right: 16.0,
                bottom: 16.0,
            },
        ),
        VaultSwitcherAnchor::DrawerHeader => {
            let right_offset = if app.ai_panel.open {
                app.ai_panel_shown_width() + 16.0
            } else {
                16.0
            };
            (
                Alignment::End,
                Padding {
                    top: TITLEBAR_HEIGHT + 58.0,
                    left: 16.0,
                    right: right_offset + 128.0,
                    bottom: 16.0,
                },
            )
        }
    };

    mouse_area(
        container(popover)
            .padding(pad)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(align_x),
    )
    .on_press(Message::CloseVaultSwitcher)
    .into()
}

fn view_new_team_vault_modal<'a>(
    modal: &'a NewTeamVaultModal,
    palette: Palette,
) -> Element<'a, Message> {
    let mut body = Column::new()
        .spacing(12)
        .push(
            text("Create an end-to-end encrypted shared vault on your connected Team Server.")
                .size(13.0)
                .color(palette.fg_muted),
        )
        .push(modern_field(
            "Vault name",
            true,
            "e.g. Production Infrastructure",
            &modal.name,
            palette,
            false,
            Message::NewTeamVaultNameChanged,
        ));
    if let Some(err) = &modal.error {
        body = body.push(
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

    let submit_btn = if modal.busy || modal.name.trim().is_empty() {
        pill_btn(
            None,
            if modal.busy {
                "Creating..."
            } else {
                "Create Vault"
            },
            palette.primary_btn_disabled_bg,
            palette.primary_btn_disabled_bg,
            palette.primary_btn_disabled_fg,
            Color::TRANSPARENT,
            Message::NoOp,
        )
    } else {
        pill_btn(
            None,
            "Create Vault",
            palette.primary_blue,
            palette.primary_btn_hover,
            Color::WHITE,
            Color::TRANSPARENT,
            Message::SubmitNewTeamVaultModal,
        )
    };

    let actions = row![
        ghost_btn(None, "Cancel", palette, Message::CloseNewTeamVaultModal),
        submit_btn,
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .into();

    dialog_shell(
        palette,
        "New Team Vault",
        460.0,
        body.into(),
        actions,
        Message::CloseNewTeamVaultModal,
    )
}

fn vault_menu_row<'a>(
    icon_bytes: &'static [u8],
    title: &'a str,
    subtitle: &'a str,
    active: bool,
    palette: Palette,
    on_press: Message,
) -> Element<'a, Message> {
    let icon_color = if active {
        palette.primary_blue
    } else {
        palette.fg_muted
    };
    let mut inner = row![
        icons::icon(icon_bytes, 14.0, icon_color),
        column![
            text(title).size(13.0).font(FONT_MEDIUM).color(palette.fg),
            text(subtitle).size(11.0).color(palette.fg_muted),
        ]
        .spacing(1)
        .width(Length::Fill),
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    if active {
        inner = inner.push(icons::icon(icons::CHECK, 14.0, palette.primary_blue));
    }
    button(container(inner).padding([7, 10]).width(Length::Fill))
        .width(Length::Fill)
        .padding(0)
        .on_press(on_press)
        .style(move |_, status| {
            let bg = if active {
                Color::from_rgba(0.11, 0.41, 1.0, 0.15)
            } else if matches!(status, button::Status::Hovered) {
                palette.hover
            } else {
                Color::TRANSPARENT
            };
            button::Style {
                background: Some(Background::Color(bg)),
                border: Border {
                    radius: 6.0.into(),
                    ..Border::default()
                },
                ..button::Style::default()
            }
        })
        .into()
}

fn vault_action_row<'a>(
    icon_bytes: &'static [u8],
    label: &'a str,
    palette: Palette,
    on_press: Message,
) -> Element<'a, Message> {
    button(
        container(
            row![
                icons::icon(icon_bytes, 14.0, palette.fg_muted),
                text(label).size(12.5).color(palette.fg),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding([7, 10])
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding(0)
    .on_press(on_press)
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
    })
    .into()
}

fn view_sidebar(app: &GemaApp, palette: Palette) -> Element<'_, Message> {
    let mut items = Column::new().spacing(4).padding([12, 10]);

    for section in VaultSection::ALL {
        if section == VaultSection::Hermes
            && !app.hermes.is_installed()
            && app.active_section != VaultSection::Hermes
        {
            continue;
        }
        let active = app.active_section == section;
        let icon_color = if active {
            palette.fg
        } else {
            Color::from_rgba(palette.fg.r, palette.fg.g, palette.fg.b, 0.85)
        };
        let item = button(centered_y(
            row![
                icons::icon(section.icon_bytes(), 17.0, icon_color),
                text(section.label())
                    .size(13.5)
                    .font(if active { FONT_SEMIBOLD } else { FONT_MEDIUM })
                    .color(palette.fg)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        ))
        .width(Length::Fill)
        .height(Length::Fixed(38.0))
        .padding([0, 12])
        .on_press(Message::SelectSection(section))
        .style(move |_, status| {
            let bg = if active {
                palette.selected
            } else if matches!(status, button::Status::Hovered) {
                palette.hover
            } else {
                Color::TRANSPARENT
            };
            button::Style {
                background: Some(Background::Color(bg)),
                text_color: palette.fg,
                border: Border {
                    radius: 9.0.into(),
                    ..Border::default()
                },
                ..button::Style::default()
            }
        });
        items = items.push(item);
    }

    container(modern_scrollable(items, palette).height(Length::Fill))
        .width(Length::Fixed(SIDEBAR_WIDTH))
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg_sidebar)),
            ..container::Style::default()
        })
        .into()
}

fn build_common_tab_context_menu(
    app: &GemaApp,
    target: ActiveTab,
    owner_win: Option<iced::window::Id>,
    close_msg: Message,
) -> Vec<ContextMenuItem> {
    let all_tabs = tabs_of_window(app, owner_win);
    let has_others = all_tabs.iter().any(|t| *t != target);
    let has_right = all_tabs
        .iter()
        .position(|t| *t == target)
        .is_some_and(|i| i + 1 < all_tabs.len());

    let mut items = vec![ContextMenuItem {
        label: "Close".to_string(),
        icon: Some(icons::CLOSE),
        danger: false,
        divider_before: true,
        action: Box::new(close_msg),
    }];
    if has_others {
        items.push(ContextMenuItem {
            label: "Close other tabs".to_string(),
            icon: None,
            danger: false,
            divider_before: false,
            action: Box::new(Message::CloseOtherTabs(target, owner_win)),
        });
    }
    if has_right {
        items.push(ContextMenuItem {
            label: "Close tabs to the right".to_string(),
            icon: None,
            danger: false,
            divider_before: false,
            action: Box::new(Message::CloseTabsToRight(target, owner_win)),
        });
    }
    items
}

fn view_session_tab_chip<'a>(
    app: &'a GemaApp,
    session: &'a SessionTab,
    is_active: bool,
    owner_win: Option<iced::window::Id>,
    palette: Palette,
) -> Element<'a, Message> {
    let tab_id = session.id;
    let status_color = session.status_color(palette);
    let dot = container(space::horizontal().width(Length::Fixed(7.0)))
        .width(Length::Fixed(7.0))
        .height(Length::Fixed(7.0))
        .style(move |_| container::Style {
            background: Some(Background::Color(status_color)),
            border: Border {
                radius: 3.5.into(),
                ..Border::default()
            },
            ..container::Style::default()
        });

    let kind_icon = icons::icon(
        session_icon(session),
        if session.is_split() { 13.0 } else { 14.0 },
        Color::from_rgba(1.0, 1.0, 1.0, 0.7),
    );

    let close_chip = button(centered_icon(
        icons::CLOSE,
        13.0,
        Color::from_rgba(1.0, 1.0, 1.0, 0.82),
    ))
    .width(Length::Fixed(20.0))
    .height(Length::Fixed(20.0))
    .padding(0)
    .on_press(Message::CloseSessionTab(tab_id))
    .style(move |_, status| button::Style {
        background: Some(Background::Color(
            if matches!(status, button::Status::Hovered) {
                Color::from_rgba(1.0, 1.0, 1.0, 0.16)
            } else {
                Color::TRANSPARENT
            },
        )),
        text_color: Color::WHITE,
        border: Border {
            radius: 4.0.into(),
            ..Border::default()
        },
        ..button::Style::default()
    });

    let is_renaming = app
        .renaming_tab
        .as_ref()
        .is_some_and(|(id, _)| *id == tab_id);
    let is_drag_source = app
        .tab_drag
        .as_ref()
        .is_some_and(|d| d.active && d.source_tab_id == tab_id);
    let is_dragging_other = app
        .tab_drag
        .as_ref()
        .is_some_and(|d| d.active && d.source_tab_id != tab_id);
    let hover_kind = app.tab_drag.as_ref().and_then(|d| {
        if d.active && d.source_tab_id != tab_id {
            d.hovered_tab
                .and_then(|(id, k)| (id == tab_id).then_some(k))
        } else {
            None
        }
    });
    let is_drop_merge = hover_kind == Some(TabDropKind::MergeSplit);
    let is_drop_before = hover_kind == Some(TabDropKind::ReorderBefore);
    let is_drop_after = hover_kind == Some(TabDropKind::ReorderAfter);

    let same_win_count = app
        .sessions
        .iter()
        .filter(|s| s.owner_window == owner_win)
        .count();

    let mut ctx_items = vec![
        ContextMenuItem {
            label: "Rename".to_string(),
            icon: Some(icons::PENCIL),
            danger: false,
            divider_before: false,
            action: Box::new(Message::StartRenameSessionTab(tab_id)),
        },
        ContextMenuItem {
            label: "Duplicate".to_string(),
            icon: Some(icons::COPY),
            danger: false,
            divider_before: false,
            action: Box::new(Message::DuplicateSessionTab(tab_id)),
        },
        ContextMenuItem {
            label: "Reconnect".to_string(),
            icon: Some(icons::REFRESH),
            danger: false,
            divider_before: false,
            action: Box::new(Message::ReconnectSessionTab(tab_id)),
        },
        ContextMenuItem {
            label: "Split right…".to_string(),
            icon: Some(icons::COLUMNS),
            danger: false,
            divider_before: true,
            action: Box::new(Message::OpenSplitTargetMenu(
                tab_id,
                session.focused_pane,
                Axis::Vertical,
            )),
        },
        ContextMenuItem {
            label: "Split down…".to_string(),
            icon: Some(icons::ROWS),
            danger: false,
            divider_before: false,
            action: Box::new(Message::OpenSplitTargetMenu(
                tab_id,
                session.focused_pane,
                Axis::Horizontal,
            )),
        },
    ];
    if owner_win.is_none() || same_win_count > 1 {
        ctx_items.push(ContextMenuItem {
            label: "Move to New Window".to_string(),
            icon: Some(icons::EXTERNAL_LINK),
            danger: false,
            divider_before: true,
            action: Box::new(Message::DetachSessionTabToNewWindow(tab_id)),
        });
    }
    if owner_win.is_some() {
        ctx_items.push(ContextMenuItem {
            label: "Move to Main Window".to_string(),
            icon: Some(icons::ARROW_LEFT),
            danger: false,
            divider_before: same_win_count <= 1,
            action: Box::new(Message::MoveSessionTabToWindow {
                tab_id,
                target_window: None,
            }),
        });
    }
    for (idx, dw) in app.detached_windows.iter().enumerate() {
        if owner_win != Some(dw.window_id) {
            ctx_items.push(ContextMenuItem {
                label: format!("Move to Window #{}", idx + 1),
                icon: Some(icons::EXTERNAL_LINK),
                danger: false,
                divider_before: false,
                action: Box::new(Message::MoveSessionTabToWindow {
                    tab_id,
                    target_window: Some(dw.window_id),
                }),
            });
        }
    }
    ctx_items.extend(build_common_tab_context_menu(
        app,
        ActiveTab::Session(tab_id),
        owner_win,
        Message::CloseSessionTab(tab_id),
    ));

    let right_meta = row![dot, kind_icon].spacing(5).align_y(Alignment::Center);

    let bg = if is_active {
        palette.titlebar_tab_active
    } else {
        palette.titlebar_tab
    };
    let effective_bg = if is_drag_source {
        Color { a: 0.32, ..bg }
    } else {
        bg
    };
    let border = if is_drop_merge {
        Border {
            width: 2.0,
            color: palette.accent,
            radius: 7.0.into(),
        }
    } else if is_drag_source {
        Border {
            width: 1.0,
            color: Color {
                a: 0.5,
                ..palette.accent
            },
            radius: 7.0.into(),
        }
    } else {
        Border {
            width: 0.0,
            color: Color::TRANSPARENT,
            radius: 7.0.into(),
        }
    };

    if is_renaming {
        let draft = app
            .renaming_tab
            .as_ref()
            .map(|(_, d)| d.as_str())
            .unwrap_or("");
        let input = text_input("Tab name", draft)
            .id(iced::widget::Id::new(crate::state::RENAME_TAB_INPUT_ID))
            .on_input(Message::RenameSessionTabChanged)
            .on_submit(Message::CommitRenameSessionTab)
            .size(12.5)
            .padding([2, 6])
            .width(Length::Fill)
            .style(move |_, _| text_input::Style {
                background: Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.28)),
                border: Border {
                    width: 1.0,
                    color: palette.accent,
                    radius: 4.0.into(),
                },
                icon: palette.titlebar_fg,
                placeholder: Color::from_rgba(1.0, 1.0, 1.0, 0.5),
                value: palette.titlebar_fg,
                selection: palette.selection_bg,
            });
        return container(
            row![close_chip, input, right_meta]
                .spacing(6)
                .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fixed(30.0))
        .padding(Padding {
            top: 0.0,
            right: 8.0,
            bottom: 0.0,
            left: 6.0,
        })
        .align_y(Alignment::Center)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.titlebar_tab_active)),
            border,
            ..container::Style::default()
        })
        .into();
    }

    let label_color = if is_drag_source {
        Color {
            a: 0.55,
            ..palette.titlebar_fg
        }
    } else {
        palette.titlebar_fg
    };
    let label_content = container(
        row![tab_label(session.title.clone(), label_color), right_meta,]
            .spacing(6)
            .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .align_y(Alignment::Center);

    let chip_body: Element<'a, Message> = if is_dragging_other {
        let base_row = row![close_chip, label_content]
            .spacing(6)
            .align_y(Alignment::Center);
        let left_zone = mouse_area(
            container(space::horizontal())
                .width(Length::Fixed(22.0))
                .height(Length::Fill)
                .style(move |_| container::Style {
                    border: Border {
                        width: 0.0,
                        color: Color::TRANSPARENT,
                        radius: 0.0.into(),
                    },
                    background: is_drop_before.then_some(Background::Color(Color {
                        a: 0.25,
                        ..palette.accent
                    })),
                    ..container::Style::default()
                }),
        )
        .on_enter(Message::TabDragHoverTab(tab_id, TabDropKind::ReorderBefore))
        .on_exit(Message::TabDragLeaveTab(tab_id));

        let center_zone = mouse_area(
            container(if is_drop_merge {
                Element::from(
                    container(
                        text("Split")
                            .size(10.5)
                            .font(FONT_SEMIBOLD)
                            .color(Color::WHITE),
                    )
                    .padding([1, 6])
                    .style(move |_| container::Style {
                        background: Some(Background::Color(palette.accent)),
                        border: Border {
                            radius: 4.0.into(),
                            ..Border::default()
                        },
                        ..container::Style::default()
                    }),
                )
            } else {
                Element::from(space::horizontal())
            })
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center),
        )
        .on_enter(Message::TabDragHoverTab(tab_id, TabDropKind::MergeSplit))
        .on_exit(Message::TabDragLeaveTab(tab_id));

        let right_zone = mouse_area(
            container(space::horizontal())
                .width(Length::Fixed(22.0))
                .height(Length::Fill)
                .style(move |_| container::Style {
                    background: is_drop_after.then_some(Background::Color(Color {
                        a: 0.25,
                        ..palette.accent
                    })),
                    ..container::Style::default()
                }),
        )
        .on_enter(Message::TabDragHoverTab(tab_id, TabDropKind::ReorderAfter))
        .on_exit(Message::TabDragLeaveTab(tab_id));

        let zones_overlay = row![left_zone, center_zone, right_zone]
            .width(Length::Fill)
            .height(Length::Fill);

        let mut overlay_layers: Vec<Element<'a, Message>> = vec![
            container(base_row)
                .width(Length::Fill)
                .height(Length::Fill)
                .padding(Padding {
                    top: 0.0,
                    right: 8.0,
                    bottom: 0.0,
                    left: 6.0,
                })
                .align_y(Alignment::Center)
                .into(),
            zones_overlay.into(),
        ];
        if is_drop_before {
            overlay_layers.push(
                container(
                    container(space::horizontal())
                        .width(Length::Fixed(3.0))
                        .height(Length::Fill)
                        .style(move |_| container::Style {
                            background: Some(Background::Color(palette.accent)),
                            ..container::Style::default()
                        }),
                )
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Start)
                .into(),
            );
        } else if is_drop_after {
            overlay_layers.push(
                container(
                    container(space::horizontal())
                        .width(Length::Fixed(3.0))
                        .height(Length::Fill)
                        .style(move |_| container::Style {
                            background: Some(Background::Color(palette.accent)),
                            ..container::Style::default()
                        }),
                )
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::End)
                .into(),
            );
        }

        container(
            stack(overlay_layers)
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fixed(30.0))
        .style(move |_| container::Style {
            background: Some(Background::Color(effective_bg)),
            border,
            ..container::Style::default()
        })
        .into()
    } else {
        let label_area = mouse_area(label_content)
            .on_press(Message::TabDragStart {
                tab_id,
                window_id: owner_win,
            })
            .on_release(Message::ActivateTabInWindow(owner_win, tab_id))
            .on_double_click(Message::StartRenameSessionTab(tab_id))
            .on_middle_press(Message::CloseSessionTab(tab_id))
            .on_right_press(Message::OpenContextMenuFor(owner_win, ctx_items));

        container(
            row![close_chip, label_area]
                .spacing(6)
                .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fixed(30.0))
        .padding(Padding {
            top: 0.0,
            right: 8.0,
            bottom: 0.0,
            left: 6.0,
        })
        .align_y(Alignment::Center)
        .style(move |_| container::Style {
            background: Some(Background::Color(effective_bg)),
            border,
            ..container::Style::default()
        })
        .into()
    };

    chip_body
}

pub(crate) fn compute_drag_ghost_rect(cursor: Point, bounds: Size, card_size: Size) -> Rectangle {
    let margin = 8.0;
    let raw_x = cursor.x - card_size.width * 0.42;
    let raw_y = cursor.y + 16.0;
    let max_x = (bounds.width - card_size.width - margin).max(margin);
    let max_y = (bounds.height - card_size.height - margin).max(margin);
    Rectangle::new(
        Point::new(raw_x.clamp(margin, max_x), raw_y.clamp(margin, max_y)),
        card_size,
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TabDragActionBadge {
    pub label: String,
    pub highlight: bool,
}

pub(crate) fn describe_tab_drag_action(
    drag: &TabDragState,
    sessions: &[SessionTab],
) -> TabDragActionBadge {
    if let Some((_, _, zone)) = drag.hovered_pane {
        return TabDragActionBadge {
            label: zone.label().to_string(),
            highlight: true,
        };
    }
    if let Some((target_id, kind)) = drag.hovered_tab {
        return match kind {
            TabDropKind::MergeSplit => {
                let target_title = sessions
                    .iter()
                    .find(|t| t.id == target_id)
                    .map(|t| truncate_ellipsis(&t.title, 18))
                    .unwrap_or_else(|| "tab".to_string());
                TabDragActionBadge {
                    label: format!("Split with {target_title}"),
                    highlight: true,
                }
            }
            TabDropKind::ReorderBefore | TabDropKind::ReorderAfter => TabDragActionBadge {
                label: "Move tab here".to_string(),
                highlight: true,
            },
        };
    }
    if drag.cursor_outside_window {
        return TabDragActionBadge {
            label: "Release to open in new window".to_string(),
            highlight: true,
        };
    }
    if sessions.len() > 1 {
        TabDragActionBadge {
            label: "Drop on a tab to split · Outside for new window".to_string(),
            highlight: false,
        }
    } else {
        TabDragActionBadge {
            label: "Drag outside to open in new window".to_string(),
            highlight: false,
        }
    }
}

struct TabDragGhostCanvas {
    title: String,
    status_color: Color,
    is_split: bool,
    cursor_pos: Point,
    badge: TabDragActionBadge,
    spring_load_progress: f32,
    card_bg: Color,
    card_fg: Color,
    accent: Color,
    muted_bg: Color,
    muted_border: Color,
}

impl canvas::Program<Message> for TabDragGhostCanvas {
    type State = ();

    fn update(
        &self,
        _state: &mut Self::State,
        _event: &canvas::Event,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        None
    }

    fn mouse_interaction(
        &self,
        _state: &Self::State,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        // Must remain None so iced_widget::Stack never levitates the cursor over drop targets.
        mouse::Interaction::None
    }

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &iced::Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let card = compute_drag_ghost_rect(self.cursor_pos, bounds.size(), Size::new(204.0, 34.0));

        // Soft drop shadow beneath lifted tab card.
        let shadow_path = canvas::Path::rounded_rectangle(
            Point::new(card.x, card.y + 4.0),
            card.size(),
            border::Radius::from(8.0),
        );
        frame.fill(&shadow_path, Color::from_rgba(0.0, 0.0, 0.0, 0.34));

        // Ghost tab card surface + glowing accent border.
        let card_path = canvas::Path::rounded_rectangle(
            card.position(),
            card.size(),
            border::Radius::from(8.0),
        );
        frame.fill(
            &card_path,
            Color {
                a: 0.94,
                ..self.card_bg
            },
        );
        frame.stroke(
            &card_path,
            canvas::Stroke::default()
                .with_color(self.accent)
                .with_width(1.5),
        );

        // Status indicator dot on the left.
        let dot_center = Point::new(card.x + 14.0, card.y + card.height * 0.5);
        frame.fill(&canvas::Path::circle(dot_center, 4.0), self.status_color);

        // Truncated tab title.
        frame.fill_text(canvas::Text {
            content: truncate_ellipsis(&self.title, 20),
            position: Point::new(card.x + 26.0, card.y + card.height * 0.5),
            color: self.card_fg,
            size: iced::Pixels(12.5),
            font: FONT_SEMIBOLD,
            align_x: iced::alignment::Horizontal::Left.into(),
            align_y: iced::alignment::Vertical::Center,
            ..canvas::Text::default()
        });

        // Right-side split / grip glyph.
        let grip_x = card.x + card.width - 18.0;
        let grip_y = card.y + card.height * 0.5;
        let grip_color = Color {
            a: 0.72,
            ..self.card_fg
        };
        if self.is_split {
            let rect_path = canvas::Path::rounded_rectangle(
                Point::new(grip_x - 4.0, grip_y - 5.0),
                Size::new(11.0, 10.0),
                border::Radius::from(2.0),
            );
            frame.stroke(
                &rect_path,
                canvas::Stroke::default()
                    .with_color(grip_color)
                    .with_width(1.2),
            );
            frame.stroke(
                &canvas::Path::line(
                    Point::new(grip_x + 1.5, grip_y - 5.0),
                    Point::new(grip_x + 1.5, grip_y + 5.0),
                ),
                canvas::Stroke::default()
                    .with_color(grip_color)
                    .with_width(1.2),
            );
        } else {
            for dy in [-3.5_f32, 0.0, 3.5] {
                for dx in [-2.0_f32, 2.5] {
                    frame.fill(
                        &canvas::Path::circle(Point::new(grip_x + dx, grip_y + dy), 1.0),
                        grip_color,
                    );
                }
            }
        }

        // Smooth spring-load progress bar when hovering over another tab.
        let progress = self.spring_load_progress.clamp(0.0, 1.0);
        if progress > 0.0 {
            let bar_w = (card.width - 12.0) * progress;
            let bar_path = canvas::Path::rounded_rectangle(
                Point::new(card.x + 6.0, card.y + card.height - 4.5),
                Size::new(bar_w.max(2.0), 2.5),
                border::Radius::from(1.25),
            );
            frame.fill(&bar_path, self.accent);
        }

        // Live action pill right below the ghost card.
        let badge_w = ((self.badge.label.chars().count() as f32) * 6.7 + 22.0)
            .clamp(92.0, (bounds.width - 16.0).max(92.0));
        let badge_h = 24.0;
        let badge_x = (card.x + (card.width - badge_w) * 0.5)
            .clamp(8.0, (bounds.width - badge_w - 8.0).max(8.0));
        let badge_y =
            (card.y + card.height + 6.0).clamp(8.0, (bounds.height - badge_h - 8.0).max(8.0));
        let badge_path = canvas::Path::rounded_rectangle(
            Point::new(badge_x, badge_y),
            Size::new(badge_w, badge_h),
            border::Radius::from(12.0),
        );
        let badge_shadow = canvas::Path::rounded_rectangle(
            Point::new(badge_x, badge_y + 2.0),
            Size::new(badge_w, badge_h),
            border::Radius::from(12.0),
        );
        frame.fill(&badge_shadow, Color::from_rgba(0.0, 0.0, 0.0, 0.25));
        if self.badge.highlight {
            frame.fill(&badge_path, self.accent);
        } else {
            frame.fill(&badge_path, self.muted_bg);
            frame.stroke(
                &badge_path,
                canvas::Stroke::default()
                    .with_color(self.muted_border)
                    .with_width(1.0),
            );
        }
        frame.fill_text(canvas::Text {
            content: self.badge.label.clone(),
            position: Point::new(badge_x + badge_w * 0.5, badge_y + badge_h * 0.5),
            color: Color::WHITE,
            size: iced::Pixels(11.0),
            font: if self.badge.highlight {
                FONT_SEMIBOLD
            } else {
                FONT_MEDIUM
            },
            align_x: iced::alignment::Horizontal::Center.into(),
            align_y: iced::alignment::Vertical::Center,
            ..canvas::Text::default()
        });

        vec![frame.into_geometry()]
    }
}

fn view_tab_drag_ghost_overlay<'a>(
    app: &'a GemaApp,
    drag: &'a TabDragState,
    palette: Palette,
) -> Element<'a, Message> {
    let source = app.sessions.iter().find(|s| s.id == drag.source_tab_id);
    let (title, status_color, is_split) = if let Some(session) = source {
        (
            session.title.clone(),
            session.status_color(palette),
            session.is_split(),
        )
    } else {
        ("Terminal".to_string(), palette.ok, false)
    };
    let badge = describe_tab_drag_action(drag, &app.sessions);
    let spring_load_progress = drag
        .hover_started_at
        .map(|(_, started)| (started.elapsed().as_secs_f32() / 0.15).clamp(0.0, 1.0))
        .unwrap_or(0.0);

    canvas(TabDragGhostCanvas {
        title,
        status_color,
        is_split,
        cursor_pos: drag.current_pos,
        badge,
        spring_load_progress,
        card_bg: palette.titlebar_tab_active,
        card_fg: palette.titlebar_fg,
        accent: palette.accent,
        muted_bg: Color::from_rgba(0.09, 0.11, 0.16, 0.92),
        muted_border: Color::from_rgba(1.0, 1.0, 1.0, 0.16),
    })
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

fn view_tab_detach_hint<'a>(palette: Palette) -> Element<'a, Message> {
    container(
        container(
            row![
                icons::icon(icons::EXTERNAL_LINK, 13.0, Color::WHITE),
                text("Release to open in new window")
                    .size(12.5)
                    .font(FONT_SEMIBOLD)
                    .color(Color::WHITE),
            ]
            .spacing(7)
            .align_y(Alignment::Center),
        )
        .padding([8, 14])
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.accent)),
            border: Border {
                radius: 8.0.into(),
                ..Border::default()
            },
            shadow: palette.shadow_popover(),
            ..container::Style::default()
        }),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .align_x(Alignment::Center)
    .align_y(Alignment::Start)
    .padding(Padding {
        top: TITLEBAR_HEIGHT + 14.0,
        right: 0.0,
        bottom: 0.0,
        left: 0.0,
    })
    .into()
}

/// Minimize, maximize and close for a window without a bar of the system.
pub(crate) fn window_buttons<'a>(win_id: window::Id, palette: Palette) -> Element<'a, Message> {
    let win_min = icon_btn(
        icons::MINUS,
        16.0,
        palette.titlebar_fg,
        Color::from_rgba(1.0, 1.0, 1.0, 0.1),
        Message::MinimizeWindowFor(win_id),
    );
    let win_max = icon_btn(
        icons::SQUARE,
        13.0,
        palette.titlebar_fg,
        Color::from_rgba(1.0, 1.0, 1.0, 0.1),
        Message::MaximizeWindowFor(win_id),
    );
    let win_close = button(centered_icon(icons::CLOSE, 16.0, Color::WHITE))
        .width(Length::Fixed(32.0))
        .height(Length::Fixed(32.0))
        .padding(0)
        .on_press(Message::CloseWindowFor(win_id))
        .style(move |_, status| button::Style {
            background: Some(Background::Color(
                if matches!(status, button::Status::Hovered) {
                    Color::from_rgb8(0xe5, 0x48, 0x4d)
                } else {
                    Color::TRANSPARENT
                },
            )),
            text_color: Color::WHITE,
            border: Border {
                radius: 6.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        });
    row![win_min, win_max, win_close]
        .spacing(2)
        .align_y(Alignment::Center)
        .into()
}

pub fn view_detached_terminal_window<'a>(
    app: &'a GemaApp,
    palette: Palette,
    win: &'a DetachedTerminalWindow,
) -> Element<'a, Message> {
    let win_id = win.window_id;
    let is_macos = cfg!(target_os = "macos");

    let mut tabs = Vec::new();
    let mut active_index = None;
    for session in app
        .sessions
        .iter()
        .filter(|s| s.owner_window == Some(win_id))
    {
        let is_active = win.active_session_id == session.id;
        if is_active {
            active_index = Some(tabs.len());
        }
        let chip = view_session_tab_chip(app, session, is_active, Some(win_id), palette);
        tabs.push(
            container(chip)
                .id(tab_chip_id(ActiveTab::Session(session.id)))
                .into(),
        );
    }

    let add_tab_btn = button(centered_icon(icons::PLUS, 18.0, palette.titlebar_fg))
        .width(Length::Fixed(32.0))
        .height(Length::Fixed(32.0))
        .padding(0)
        .on_press(Message::OpenNewLocalTabInWindow(Some(win_id)))
        .style(move |_, status| button::Style {
            background: Some(Background::Color(
                if matches!(status, button::Status::Hovered) {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.1)
                } else {
                    Color::TRANSPARENT
                },
            )),
            text_color: palette.titlebar_fg,
            border: Border {
                radius: 6.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        });

    let drag_region = mouse_area(
        container(space::horizontal())
            .width(Length::Fill)
            .height(Length::Fixed(TITLEBAR_HEIGHT)),
    )
    .on_press(Message::DragWindowFor(win_id))
    .on_double_click(Message::MaximizeWindowFor(win_id));

    let tabs_and_drag = view_tabs_and_drag(
        app,
        palette,
        Some(win_id),
        tabs,
        active_index,
        add_tab_btn,
        drag_region,
    );

    let mut bar = Row::new()
        .spacing(6)
        .align_y(Alignment::Center)
        .push(tabs_and_drag);

    if let Some(focused_pane) = app
        .sessions
        .iter()
        .find(|t| t.id == win.active_session_id)
        .map(|t| t.focused_pane)
    {
        let active_tab_id = win.active_session_id;
        let split_v_active = app
            .split_menu
            .is_some_and(|(t, _, a)| t == active_tab_id && a == Axis::Vertical);
        let split_h_active = app
            .split_menu
            .is_some_and(|(t, _, a)| t == active_tab_id && a == Axis::Horizontal);
        bar = bar
            .push(titlebar_action_btn(
                icons::COLUMNS,
                15.0,
                split_v_active,
                true,
                palette,
                Some(Message::OpenSplitTargetMenu(
                    active_tab_id,
                    focused_pane,
                    Axis::Vertical,
                )),
            ))
            .push(titlebar_action_btn(
                icons::ROWS,
                15.0,
                split_h_active,
                true,
                palette,
                Some(Message::OpenSplitTargetMenu(
                    active_tab_id,
                    focused_pane,
                    Axis::Horizontal,
                )),
            ))
            .push(titlebar_action_btn(
                icons::PANEL_RIGHT,
                15.0,
                app.terminal_drawer_open,
                true,
                palette,
                Some(Message::ToggleTerminalDrawer),
            ));
    }

    if !is_macos {
        bar = bar.push(window_buttons(win_id, palette));
    }

    let titlebar = container(bar)
        .width(Length::Fill)
        .height(Length::Fixed(TITLEBAR_HEIGHT))
        .padding(titlebar_padding(is_macos))
        .align_y(Alignment::Center)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.titlebar_bg)),
            text_color: Some(palette.titlebar_fg),
            ..container::Style::default()
        });

    let body = terminal::view_session_tab(app, palette, win.active_session_id);
    let base = container(
        column![titlebar, body]
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg)),
        text_color: Some(palette.fg),
        ..container::Style::default()
    });

    let is_dragging_tab = app.tab_drag.as_ref().is_some_and(|d| d.active);
    let base_el: Element<'_, Message> = if is_dragging_tab {
        mouse_area(base)
            .interaction(mouse::Interaction::Grabbing)
            .into()
    } else {
        base.into()
    };

    let mut layers: Vec<Element<'_, Message>> = vec![base_el];
    if let Some(menu_state) = &app.context_menu {
        if menu_state.window_id == Some(win_id) {
            layers.push(context_menu_overlay(app, palette, menu_state));
        }
    }
    if let Some(drag) = &app.tab_drag {
        if drag.active && drag.cursor_outside_window && drag.source_window == Some(win_id) {
            layers.push(view_tab_detach_hint(palette));
        } else if drag.active && !drag.cursor_outside_window && drag.current_window == Some(win_id)
        {
            layers.push(view_tab_drag_ghost_overlay(app, drag, palette));
        }
    }
    stack(layers)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn view_toast_overlay<'a>(palette: Palette, toasts: &'a [Toast]) -> Element<'a, Message> {
    let mut stack_col = Column::new().spacing(6).align_x(Alignment::End);
    for toast in toasts {
        let accent = match toast.tone {
            ToastTone::Success => palette.ok,
            ToastTone::Info => palette.accent,
            ToastTone::Warning => palette.warn,
            ToastTone::Danger => palette.danger,
        };

        let card_bg = palette.bg_elev;
        let banner = mouse_area(
            container(
                row![
                    container(space::horizontal().width(Length::Fixed(3.0)))
                        .width(Length::Fixed(3.0))
                        .height(Length::Fill)
                        .style(move |_| container::Style {
                            background: Some(Background::Color(accent)),
                            ..container::Style::default()
                        }),
                    container(
                        row![
                            text(&toast.text)
                                .size(12.5)
                                .color(palette.fg)
                                .width(Length::Shrink),
                            icons::icon(icons::CLOSE, 12.0, palette.fg_muted),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    )
                    .padding([8, 12]),
                ]
                .align_y(Alignment::Center)
                .height(Length::Shrink),
            )
            .max_width(340.0)
            .clip(true)
            .style(move |_| container::Style {
                background: Some(Background::Color(card_bg)),
                border: Border {
                    width: 1.0,
                    color: palette.border,
                    radius: 7.0.into(),
                },
                shadow: palette.shadow_popover(),
                ..container::Style::default()
            }),
        )
        .on_press(Message::DismissToastAt(toast.id));
        stack_col = stack_col.push(banner);
    }

    container(stack_col)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::End)
        .align_y(Alignment::End)
        .padding(16)
        .into()
}

pub fn centered_icon<'a>(bytes: &'static [u8], size: f32, color: Color) -> Element<'a, Message> {
    container(icons::icon(bytes, size, color))
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .into()
}

pub fn centered_y<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_y(Alignment::Center)
        .into()
}

pub fn icon_btn<'a>(
    bytes: &'static [u8],
    size: f32,
    fg: Color,
    hover_bg: Color,
    on_press: Message,
) -> Element<'a, Message> {
    button(centered_icon(bytes, size, fg))
        .width(Length::Fixed(32.0))
        .height(Length::Fixed(32.0))
        .padding(0)
        .on_press(on_press)
        .style(move |_, status| button::Style {
            background: Some(Background::Color(
                if matches!(status, button::Status::Hovered) {
                    hover_bg
                } else {
                    Color::TRANSPARENT
                },
            )),
            text_color: fg,
            border: Border {
                radius: 6.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        })
        .into()
}

pub fn pill_btn<'a>(
    icon_bytes: Option<&'static [u8]>,
    label: &'a str,
    bg: Color,
    hover_bg: Color,
    fg: Color,
    border_color: Color,
    on_press: Message,
) -> Element<'a, Message> {
    let mut inner = Row::new().spacing(6).align_y(Alignment::Center);
    if let Some(bytes) = icon_bytes {
        inner = inner.push(icons::icon(bytes, 14.0, fg));
    }
    inner = inner.push(
        text(label)
            .size(13.0)
            .font(FONT_MEDIUM)
            .color(fg)
            .wrapping(text::Wrapping::None),
    );

    button(
        container(inner)
            .height(Length::Fill)
            .align_y(Alignment::Center),
    )
    .height(Length::Fixed(32.0))
    .padding([0, 12])
    .on_press(on_press)
    .style(move |_, status| button::Style {
        background: Some(Background::Color(
            if matches!(status, button::Status::Hovered) {
                hover_bg
            } else {
                bg
            },
        )),
        text_color: fg,
        border: Border {
            width: if border_color == Color::TRANSPARENT {
                0.0
            } else {
                1.0
            },
            color: border_color,
            radius: 6.0.into(),
        },
        ..button::Style::default()
    })
    .into()
}

pub fn toolbar_icon_btn<'a>(
    bytes: &'static [u8],
    active: bool,
    palette: Palette,
    on_press: Message,
) -> Element<'a, Message> {
    let icon_color = if active { palette.accent } else { palette.fg };
    let tip = icon_tip(&on_press);
    let button = button(centered_icon(bytes, 16.0, icon_color))
        .width(Length::Fixed(32.0))
        .height(Length::Fixed(32.0))
        .padding(0)
        .on_press(on_press)
        .style(move |_, status| {
            let bg = if active {
                palette.selected
            } else if matches!(status, button::Status::Hovered) {
                palette.hover
            } else {
                Color::TRANSPARENT
            };
            button::Style {
                background: Some(Background::Color(bg)),
                text_color: icon_color,
                border: Border {
                    radius: 6.0.into(),
                    ..Border::default()
                },
                ..button::Style::default()
            }
        });
    match tip {
        Some(tip) => with_tip(button, tip),
        None => button.into(),
    }
}

pub fn split_action_btn<'a>(
    label: &'a str,
    menu_open: bool,
    palette: Palette,
    on_primary: Message,
    on_toggle_menu: Message,
) -> Element<'a, Message> {
    let split_main = button(
        container(
            row![
                icons::icon(icons::PLUS, 16.0, palette.fg),
                text(label)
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
    .on_press(on_primary)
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
            if menu_open {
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
    .on_press(on_toggle_menu)
    .style(move |_, status| button::Style {
        background: Some(Background::Color(
            if menu_open || matches!(status, button::Status::Hovered) {
                palette.hover
            } else {
                Color::TRANSPARENT
            },
        )),
        ..button::Style::default()
    });

    container(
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
    })
    .into()
}

pub fn search_input_box<'a>(
    placeholder: &'a str,
    value: &'a str,
    width: f32,
    palette: Palette,
    on_input: impl Fn(String) -> Message + 'a,
) -> Element<'a, Message> {
    let input = text_input(placeholder, value)
        .on_input(on_input)
        .size(13.0)
        .padding([0, 2])
        .width(Length::Fill)
        .style(move |_, _| text_input::Style {
            background: Background::Color(Color::TRANSPARENT),
            border: Border::default(),
            icon: palette.fg_muted,
            placeholder: palette.placeholder,
            value: palette.fg,
            selection: palette.selection_bg,
        });

    container(
        row![icons::icon(icons::SEARCH, 14.0, palette.fg_muted), input]
            .spacing(8)
            .align_y(Alignment::Center),
    )
    .width(Length::Fixed(width))
    .height(Length::Fixed(34.0))
    .padding([0, 10])
    .align_y(Alignment::Center)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_input)),
        border: Border {
            width: 1.0,
            color: palette.border,
            radius: 8.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

pub fn dropdown_menu_card<'a, L: text::IntoFragment<'a>>(
    width: f32,
    palette: Palette,
    items: Vec<(Option<&'static [u8]>, L, bool, Message)>,
) -> Element<'a, Message> {
    let mut col = Column::new().spacing(2);
    for (icon_bytes, label, active, on_press) in items {
        let fg = if active { palette.accent } else { palette.fg };
        let mut r = Row::new().spacing(10).align_y(Alignment::Center);
        if let Some(bytes) = icon_bytes {
            r = r.push(icons::icon(bytes, 15.0, fg));
        }
        r = r.push(
            text(label)
                .size(13.0)
                .font(if active { FONT_SEMIBOLD } else { FONT_MEDIUM })
                .color(fg),
        );
        if active && icon_bytes.is_none() {
            r = r.push(space::horizontal());
            r = r.push(icons::icon(icons::CHECK, 14.0, palette.accent));
        }
        let btn = button(container(r).width(Length::Fill).align_y(Alignment::Center))
            .width(Length::Fill)
            .padding([8, 12])
            .on_press(on_press)
            .style(move |_, status| button::Style {
                background: Some(Background::Color(if active {
                    palette.selected
                } else if matches!(status, button::Status::Hovered) {
                    palette.hover
                } else {
                    Color::TRANSPARENT
                })),
                text_color: fg,
                border: Border {
                    radius: 6.0.into(),
                    ..Border::default()
                },
                ..button::Style::default()
            });
        col = col.push(btn);
    }

    mouse_area(
        container(col)
            .width(Length::Fixed(width))
            .padding(5)
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.bg_elev)),
                border: Border {
                    width: 1.0,
                    color: palette.border,
                    radius: 10.0.into(),
                },
                shadow: palette.shadow_popover(),
                ..container::Style::default()
            }),
    )
    .on_press(Message::NoOp)
    .into()
}

pub fn primary_action_btn<'a>(
    label: &'a str,
    palette: Palette,
    on_press: Message,
) -> Element<'a, Message> {
    primary_action_btn_opt(label, palette, Some(on_press))
}

pub fn primary_action_btn_opt<'a>(
    label: &'a str,
    palette: Palette,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    let enabled = on_press.is_some();
    let txt_color = if enabled {
        Color::WHITE
    } else {
        palette.primary_btn_disabled_fg
    };
    let mut btn = button(
        container(text(label).size(15.0).font(FONT_SEMIBOLD).color(txt_color))
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fixed(48.0))
    .padding([0, 14])
    .style(move |_, status| {
        if !enabled {
            return button::Style {
                background: Some(Background::Color(palette.primary_btn_disabled_bg)),
                text_color: palette.primary_btn_disabled_fg,
                border: Border {
                    radius: 10.0.into(),
                    ..Border::default()
                },
                ..button::Style::default()
            };
        }
        let hovered = matches!(status, button::Status::Hovered);
        button::Style {
            background: Some(Background::Color(if hovered {
                palette.primary_btn_hover
            } else {
                palette.primary_btn
            })),
            text_color: Color::WHITE,
            border: Border {
                radius: 10.0.into(),
                ..Border::default()
            },
            shadow: Shadow {
                color: Color::from_rgba(0.11, 0.45, 1.0, if hovered { 0.4 } else { 0.3 }),
                offset: Vector::new(0.0, if hovered { 6.0 } else { 4.0 }),
                blur_radius: if hovered { 18.0 } else { 14.0 },
            },
            ..button::Style::default()
        }
    });
    if let Some(msg) = on_press {
        btn = btn.on_press(msg);
    }
    btn.into()
}

pub fn ghost_btn<'a>(
    icon_bytes: Option<&'static [u8]>,
    label: &'a str,
    palette: Palette,
    on_press: Message,
) -> Element<'a, Message> {
    let fg = palette.fg;
    let mut content = Row::new().spacing(6).align_y(Alignment::Center);
    if let Some(svg_bytes) = icon_bytes {
        content = content.push(icons::icon(svg_bytes, 16.0, fg));
    }
    content = content.push(
        text(label)
            .size(13.0)
            .font(FONT_MEDIUM)
            .color(fg)
            .wrapping(text::Wrapping::None),
    );
    button(
        container(content)
            .height(Length::Fill)
            .align_y(Alignment::Center),
    )
    .height(Length::Fixed(32.0))
    .padding([0, 12])
    .on_press(on_press)
    .style(move |_, status| button::Style {
        background: Some(Background::Color(match status {
            button::Status::Hovered | button::Status::Pressed => palette.hover,
            _ => Color::TRANSPARENT,
        })),
        text_color: fg,
        border: Border {
            radius: 6.0.into(),
            ..Border::default()
        },
        ..button::Style::default()
    })
    .into()
}

pub fn card_style(palette: Palette) -> impl Fn(&iced::Theme) -> container::Style {
    card_with_radius_style(palette, 12.0)
}

pub fn card_with_radius_style(
    palette: Palette,
    radius: f32,
) -> impl Fn(&iced::Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(palette.bg_elev)),
        border: Border {
            width: 1.0,
            color: palette.border,
            radius: radius.into(),
        },
        shadow: palette.shadow_card(),
        ..container::Style::default()
    }
}

pub fn dropdown_style(
    palette: Palette,
) -> impl Fn(&iced::Theme, pick_list::Status) -> pick_list::Style {
    move |_, status| {
        let (border_color, handle_color) = match status {
            pick_list::Status::Opened { .. } => {
                (palette.input_border_focus, palette.input_border_focus)
            }
            pick_list::Status::Hovered => (palette.input_border_hover, palette.fg),
            pick_list::Status::Active => (palette.input_border, palette.fg_muted),
        };
        pick_list::Style {
            text_color: palette.fg,
            placeholder_color: palette.fg_muted,
            handle_color,
            background: Background::Color(palette.input_bg),
            border: Border {
                width: 1.0,
                color: border_color,
                radius: 8.0.into(),
            },
        }
    }
}

pub fn dropdown_menu_style(palette: Palette) -> impl Fn(&iced::Theme) -> menu::Style {
    move |_| menu::Style {
        background: Background::Color(palette.dropdown_menu_bg),
        border: Border {
            width: 1.0,
            color: palette.input_border,
            radius: 10.0.into(),
        },
        text_color: palette.fg,
        selected_text_color: palette.dropdown_selected_text,
        selected_background: Background::Color(palette.dropdown_selected_bg),
        shadow: palette.shadow_popover(),
    }
}

pub fn field_card_style(palette: Palette) -> impl Fn(&iced::Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(palette.drawer_card_bg)),
        border: Border {
            width: 1.0,
            color: palette.drawer_card_border,
            radius: 12.0.into(),
        },
        shadow: palette.shadow_field_card(),
        ..container::Style::default()
    }
}

pub fn transparent_btn(palette: Palette) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_, status| button::Style {
        background: Some(Background::Color(
            if matches!(status, button::Status::Hovered) {
                palette.hover
            } else {
                Color::TRANSPARENT
            },
        )),
        text_color: palette.fg,
        border: Border {
            radius: 6.0.into(),
            ..Border::default()
        },
        ..button::Style::default()
    }
}

pub fn modern_input<'a>(
    placeholder: &'a str,
    value: &'a str,
    palette: Palette,
    secure: bool,
    on_input: impl Fn(String) -> Message + 'a,
) -> Element<'a, Message> {
    text_input(placeholder, value)
        .secure(secure)
        .on_input(on_input)
        .size(13.5)
        .padding([9, 12])
        .width(Length::Fill)
        .style(move |_, status| {
            let (bg, border_color) = match status {
                text_input::Status::Focused { .. } => {
                    (palette.input_focus_bg, palette.input_border_focus)
                }
                text_input::Status::Hovered => (palette.input_bg, palette.input_border_hover),
                text_input::Status::Active | text_input::Status::Disabled => {
                    (palette.input_bg, palette.input_border)
                }
            };
            text_input::Style {
                background: Background::Color(bg),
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
        })
        .into()
}

pub fn modern_field<'a>(
    label: &'a str,
    required: bool,
    placeholder: &'a str,
    value: &'a str,
    palette: Palette,
    secure: bool,
    on_input: impl Fn(String) -> Message + 'a,
) -> Element<'a, Message> {
    let mut label_row = Row::new().spacing(3).align_y(Alignment::Center).push(
        text(label)
            .size(12.0)
            .font(FONT_MEDIUM)
            .color(palette.fg_muted),
    );
    if required {
        label_row = label_row.push(
            text("*")
                .size(12.0)
                .font(FONT_SEMIBOLD)
                .color(palette.accent),
        );
    }
    column![
        label_row,
        modern_input(placeholder, value, palette, secure, on_input),
    ]
    .spacing(5)
    .width(Length::Fill)
    .into()
}

pub fn modern_dropdown<'a, T>(
    label: &'a str,
    options: Vec<T>,
    selected: Option<T>,
    palette: Palette,
    on_selected: impl Fn(T) -> Message + 'a,
) -> Element<'a, Message>
where
    T: ToString + PartialEq + Clone + 'a,
{
    let picker = pick_list(options, selected, on_selected)
        .width(Length::Fill)
        .padding([9, 12])
        .text_size(13.5)
        .style(move |_, status| {
            let (border_color, handle_color) = match status {
                pick_list::Status::Opened { .. } => {
                    (palette.input_border_focus, palette.input_border_focus)
                }
                pick_list::Status::Hovered => (palette.input_border_hover, palette.fg),
                pick_list::Status::Active => (palette.input_border, palette.fg_muted),
            };
            pick_list::Style {
                text_color: palette.fg,
                placeholder_color: palette.fg_muted,
                handle_color,
                background: Background::Color(palette.input_bg),
                border: Border {
                    width: 1.0,
                    color: border_color,
                    radius: 8.0.into(),
                },
            }
        })
        .menu_style(move |_| menu::Style {
            background: Background::Color(palette.dropdown_menu_bg),
            border: Border {
                width: 1.0,
                color: palette.input_border,
                radius: 10.0.into(),
            },
            text_color: palette.fg,
            selected_text_color: palette.dropdown_selected_text,
            selected_background: Background::Color(palette.dropdown_selected_bg),
            shadow: palette.shadow_popover(),
        });

    column![
        text(label)
            .size(12.0)
            .font(FONT_MEDIUM)
            .color(palette.fg_muted),
        picker,
    ]
    .spacing(5)
    .width(Length::Fill)
    .into()
}

pub fn modern_checkbox<'a>(
    checked: bool,
    label: &'a str,
    palette: Palette,
    on_toggle: impl Fn(bool) -> Message + 'a,
) -> Element<'a, Message> {
    checkbox(checked)
        .label(label)
        .on_toggle(on_toggle)
        .size(18.0)
        .spacing(8)
        .text_size(13.0)
        .style(move |_, status| {
            let is_checked = matches!(
                status,
                checkbox::Status::Active { is_checked: true }
                    | checkbox::Status::Hovered { is_checked: true }
                    | checkbox::Status::Disabled { is_checked: true }
            );
            let hovered = matches!(status, checkbox::Status::Hovered { .. });
            checkbox::Style {
                background: Background::Color(if is_checked {
                    palette.primary_btn
                } else {
                    palette.input_bg
                }),
                icon_color: Color::WHITE,
                border: Border {
                    width: 1.0,
                    color: if is_checked {
                        palette.primary_btn
                    } else if hovered {
                        palette.input_border_hover
                    } else {
                        palette.input_border
                    },
                    radius: 5.0.into(),
                },
                text_color: Some(palette.fg),
            }
        })
        .into()
}

pub fn modern_toggler<'a>(
    checked: bool,
    label: &'a str,
    palette: Palette,
    on_toggle: impl Fn(bool) -> Message + 'a,
) -> Element<'a, Message> {
    toggler(checked)
        .label(label)
        .on_toggle(on_toggle)
        .size(20.0)
        .spacing(10)
        .text_size(13.0)
        .style(move |_, status| {
            let is_toggled = matches!(
                status,
                toggler::Status::Active { is_toggled: true }
                    | toggler::Status::Hovered { is_toggled: true }
                    | toggler::Status::Disabled { is_toggled: true }
            );
            toggler::Style {
                background: Background::Color(if is_toggled {
                    palette.primary_btn
                } else {
                    palette.input_border
                }),
                background_border_width: 0.0,
                background_border_color: Color::TRANSPARENT,
                foreground: Background::Color(Color::WHITE),
                foreground_border_width: 0.0,
                foreground_border_color: Color::TRANSPARENT,
                text_color: Some(palette.fg),
                border_radius: Some(12.0.into()),
                padding_ratio: 0.14,
            }
        })
        .into()
}

pub fn v_divider<'a>(color: Color) -> Element<'a, Message> {
    container(space::horizontal().width(Length::Fixed(1.0)))
        .width(Length::Fixed(1.0))
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(color)),
            ..container::Style::default()
        })
        .into()
}

pub fn v_divider_fixed<'a>(color: Color, height: f32) -> Element<'a, Message> {
    container(space::horizontal().width(Length::Fixed(1.0)))
        .width(Length::Fixed(1.0))
        .height(Length::Fixed(height))
        .style(move |_| container::Style {
            background: Some(Background::Color(color)),
            ..container::Style::default()
        })
        .into()
}

pub fn h_divider<'a>(color: Color) -> Element<'a, Message> {
    container(space::vertical().height(Length::Fixed(1.0)))
        .width(Length::Fill)
        .height(Length::Fixed(1.0))
        .style(move |_| container::Style {
            background: Some(Background::Color(color)),
            ..container::Style::default()
        })
        .into()
}

pub fn drawer_shell_ex<'a>(
    title: &'a str,
    subtitle_node: Option<Element<'a, Message>>,
    header_actions: Option<Element<'a, Message>>,
    width: f32,
    palette: Palette,
    body: Element<'a, Message>,
    footer: Element<'a, Message>,
) -> Element<'a, Message> {
    let mut header_titles = Column::new()
        .spacing(2)
        .push(text(title).size(15.0).font(FONT_BOLD).color(palette.fg));
    if let Some(sub) = subtitle_node {
        header_titles = header_titles.push(sub);
    }

    let mut right_actions = Row::new().spacing(4).align_y(Alignment::Center);
    if let Some(extra) = header_actions {
        right_actions = right_actions.push(extra);
    }
    right_actions = right_actions.push(icon_btn(
        icons::PANEL_RIGHT_CLOSE,
        18.0,
        palette.fg,
        palette.hover,
        Message::CloseDrawer,
    ));

    let header = container(
        row![header_titles, space::horizontal(), right_actions].align_y(Alignment::Center),
    )
    .padding([12, 16])
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.drawer_header)),
        ..container::Style::default()
    });

    let panel_col = container(
        column![
            header,
            h_divider(palette.drawer_border),
            modern_scrollable(body, palette).height(Length::Fill),
            container(footer).padding(Padding::from([14, 16])),
        ]
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.drawer_bg)),
        shadow: palette.shadow_drawer(),
        ..container::Style::default()
    });

    row![v_divider(palette.drawer_border), panel_col]
        .width(Length::Fixed(width))
        .height(Length::Fill)
        .into()
}

pub fn modern_input_resting<'a>(
    placeholder: &'a str,
    value: &'a str,
    palette: Palette,
    secure: bool,
    on_input: impl Fn(String) -> Message + 'a,
) -> Element<'a, Message> {
    resting_text_input(placeholder, value, palette, secure, on_input).into()
}

/// `modern_input_resting` for inputs that need more, such as an ID.
pub fn resting_text_input<'a>(
    placeholder: &'a str,
    value: &'a str,
    palette: Palette,
    secure: bool,
    on_input: impl Fn(String) -> Message + 'a,
) -> text_input::TextInput<'a, Message> {
    text_input(placeholder, value)
        .secure(secure)
        .on_input(on_input)
        .size(13.5)
        .padding([9, 12])
        .width(Length::Fill)
        .style(move |_, status| {
            let (bg, border_color) = match status {
                text_input::Status::Focused { .. } => {
                    (palette.input_focus_bg, palette.input_border_focus)
                }
                text_input::Status::Hovered => {
                    (palette.input_resting_bg, palette.input_border_hover)
                }
                text_input::Status::Active | text_input::Status::Disabled => {
                    (palette.input_resting_bg, palette.input_border)
                }
            };
            text_input::Style {
                background: Background::Color(bg),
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
        })
}

pub fn truncate_ellipsis(s: &str, max_chars: usize) -> String {
    if max_chars <= 1 {
        return "…".to_string();
    }
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else {
        let prefix: String = s.chars().take(max_chars - 1).collect();
        format!("{prefix}…")
    }
}

pub fn char_visual_units(ch: char) -> usize {
    match ch {
        'i' | 'l' | 'I' | 'j' | 't' | 'f' | 'r' | '1' | '.' | ',' | ':' | ';' | '!' | '|'
        | '\'' | '"' | '(' | ')' | '[' | ']' | '/' | '-' | ' ' => 1,
        'W' | 'M' | '@' | '%' | '&' | 'm' | 'w' => 3,
        c if c.is_ascii_uppercase() => 3,
        _ => 2,
    }
}

pub fn truncate_visual_width(s: &str, max_units: usize) -> String {
    let total_units: usize = s.chars().map(char_visual_units).sum();
    if total_units <= max_units {
        return s.to_string();
    }
    let budget = max_units.saturating_sub(2);
    let mut used = 0usize;
    let mut prefix = String::new();
    for ch in s.chars() {
        let w = char_visual_units(ch);
        if used + w > budget {
            break;
        }
        used += w;
        prefix.push(ch);
    }
    format!("{}…", prefix.trim_end())
}

pub fn clipped_col<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content).width(Length::Fill).clip(true).into()
}

pub fn screen_toolbar<'a>(
    palette: Palette,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    column![
        container(content)
            .width(Length::Fill)
            .padding([10, 14])
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.bg_elev)),
                ..container::Style::default()
            }),
        h_divider(palette.border),
    ]
    .width(Length::Fill)
    .into()
}

pub fn section_heading<'a>(palette: Palette, label: &'a str) -> Element<'a, Message> {
    text(label)
        .size(15.0)
        .font(FONT_SEMIBOLD)
        .color(palette.fg)
        .into()
}

pub fn segmented_control<'a, S: Into<std::borrow::Cow<'a, str>>>(
    palette: Palette,
    items: Vec<(S, Option<&'static [u8]>, bool, Message)>,
) -> Element<'a, Message> {
    let mut row_items = Row::new().spacing(2).align_y(Alignment::Center);
    for (label, icon_bytes, active, on_press) in items {
        let fg = if active { palette.fg } else { palette.fg_muted };
        let mut inner = Row::new().spacing(5).align_y(Alignment::Center);
        if let Some(bytes) = icon_bytes {
            inner = inner.push(icons::icon(bytes, 13.0, fg));
        }
        inner = inner.push(
            text(label.into())
                .size(12.5)
                .font(if active { FONT_SEMIBOLD } else { FONT_MEDIUM })
                .color(fg)
                .wrapping(text::Wrapping::None),
        );
        let seg = button(
            container(inner)
                .height(Length::Fill)
                .align_y(Alignment::Center),
        )
        .height(Length::Fixed(28.0))
        .padding([0, 11])
        .on_press(on_press)
        .style(move |_, status| {
            let bg = if active {
                palette.bg_elev
            } else if matches!(status, button::Status::Hovered) {
                palette.hover
            } else {
                Color::TRANSPARENT
            };
            button::Style {
                background: Some(Background::Color(bg)),
                text_color: fg,
                border: Border {
                    radius: 6.0.into(),
                    ..Border::default()
                },
                shadow: if active {
                    palette.shadow_card()
                } else {
                    Shadow::default()
                },
                ..button::Style::default()
            }
        });
        row_items = row_items.push(seg);
    }

    container(row_items)
        .padding(3)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg_input)),
            border: Border {
                width: 1.0,
                color: palette.border,
                radius: 8.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

pub fn toggle_row<'a>(
    palette: Palette,
    label: &'a str,
    hint: Option<&'a str>,
    checked: bool,
    on_toggle: impl Fn(bool) -> Message + 'a,
) -> Element<'a, Message> {
    let mut left_col = Column::new()
        .spacing(2)
        .width(Length::Fill)
        .push(text(label).size(13.5).font(FONT_MEDIUM).color(palette.fg));
    if let Some(hint_str) = hint {
        left_col = left_col.push(text(hint_str).size(12.0).color(palette.fg_muted));
    }

    let sw = toggler(checked)
        .on_toggle(on_toggle)
        .size(22.0)
        .style(move |_, status| {
            let is_toggled = matches!(
                status,
                toggler::Status::Active { is_toggled: true }
                    | toggler::Status::Hovered { is_toggled: true }
                    | toggler::Status::Disabled { is_toggled: true }
            );
            toggler::Style {
                background: Background::Color(if is_toggled {
                    palette.primary_blue
                } else {
                    palette.toggle_off_bg
                }),
                background_border_width: 0.0,
                background_border_color: Color::TRANSPARENT,
                foreground: Background::Color(Color::WHITE),
                foreground_border_width: 0.0,
                foreground_border_color: Color::TRANSPARENT,
                text_color: Some(palette.fg),
                border_radius: Some(12.0.into()),
                padding_ratio: 0.14,
            }
        });

    row![left_col, sw]
        .spacing(16)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .into()
}

pub fn grid_column_count(available_width: f32, min_col_w: f32, gap: f32) -> usize {
    if min_col_w <= 0.0 {
        1
    } else {
        (((available_width + gap) / (min_col_w + gap)).floor() as usize).max(1)
    }
}

pub fn responsive_grid<'a>(
    available_width: f32,
    min_col_w: f32,
    gap: f32,
    items: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    let cols = grid_column_count(available_width, min_col_w, gap);
    let mut grid = Column::new().spacing(gap).width(Length::Fill);
    let mut iter = items.into_iter().peekable();
    while iter.peek().is_some() {
        let mut r = Row::new().spacing(gap).width(Length::Fill);
        for _ in 0..cols {
            if let Some(item) = iter.next() {
                r = r.push(container(item).width(Length::FillPortion(1)));
            } else {
                r = r.push(container(space::horizontal()).width(Length::FillPortion(1)));
            }
        }
        grid = grid.push(r);
    }
    grid.into()
}

pub fn dialog_shell<'a>(
    palette: Palette,
    title: &'a str,
    width: f32,
    body: Element<'a, Message>,
    actions: Element<'a, Message>,
    on_close: Message,
) -> Element<'a, Message> {
    let close_btn = button(centered_icon(
        icons::CLOSE,
        18.0,
        Color::from_rgba(1.0, 1.0, 1.0, 0.8),
    ))
    .width(Length::Fixed(30.0))
    .height(Length::Fixed(30.0))
    .padding(0)
    .on_press(on_close.clone())
    .style(move |_, status| button::Style {
        background: Some(Background::Color(
            if matches!(status, button::Status::Hovered) {
                Color::from_rgba(1.0, 1.0, 1.0, 0.12)
            } else {
                Color::TRANSPARENT
            },
        )),
        text_color: Color::WHITE,
        border: Border {
            radius: 6.0.into(),
            ..Border::default()
        },
        ..button::Style::default()
    });

    let header = container(
        row![
            text(title)
                .size(17.0)
                .font(FONT_BOLD)
                .color(Color::WHITE)
                .width(Length::Fill),
            close_btn,
        ]
        .align_y(Alignment::Center),
    )
    .padding([16, 24])
    .width(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.dialog_header_bg)),
        border: Border {
            width: 0.0,
            color: Color::TRANSPARENT,
            radius: iced::border::Radius {
                top_left: 16.0,
                top_right: 16.0,
                bottom_left: 0.0,
                bottom_right: 0.0,
            },
        },
        ..container::Style::default()
    });

    let body_wrap = modern_scrollable(
        container(body)
            .padding(Padding {
                top: 20.0,
                right: 24.0,
                bottom: 8.0,
                left: 24.0,
            })
            .width(Length::Fill),
        palette,
    )
    .width(Length::Fill);
    let footer_wrap = container(
        row![space::horizontal(), actions]
            .spacing(12)
            .align_y(Alignment::Center),
    )
    .padding(Padding {
        top: 12.0,
        right: 24.0,
        bottom: 20.0,
        left: 24.0,
    })
    .width(Length::Fill);

    let ring_color = if palette.mode == ThemeMode::Dark {
        Color::from_rgba(1.0, 1.0, 1.0, 0.12)
    } else {
        palette.border
    };

    let card = mouse_area(
        container(dialog_frame(
            column![header, h_divider(Color::from_rgba(1.0, 1.0, 1.0, 0.1))],
            body_wrap,
            footer_wrap,
        ))
        .max_width(width)
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.dialog_bg)),
            border: Border {
                width: 1.0,
                color: ring_color,
                radius: 16.0.into(),
            },
            shadow: palette.shadow_dialog(),
            ..container::Style::default()
        }),
    )
    .on_press(Message::NoOp);

    mouse_area(
        container(card)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .padding(16)
            .style(|_| container::Style {
                background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.65))),
                ..container::Style::default()
            }),
    )
    .on_press(on_close)
    .into()
}

pub fn context_menu_overlay<'a>(
    app: &'a GemaApp,
    palette: Palette,
    menu_state: &'a ContextMenuState,
) -> Element<'a, Message> {
    let menu_w = menu_state.width;
    let est_h = (menu_state.items.len() as f32) * 32.0 + 16.0;
    let window = menu_state
        .window_id
        .and_then(|id| app.detached_windows.iter().find(|w| w.window_id == id))
        .map_or(Size::new(app.window_width, app.window_height), |w| {
            Size::new(w.width, w.height)
        });
    let left = menu_state
        .position
        .x
        .clamp(8.0, (window.width - menu_w - 12.0).max(8.0));
    let top = menu_state.position.y.clamp(
        TITLEBAR_HEIGHT + 4.0,
        (window.height - est_h - 8.0).max(TITLEBAR_HEIGHT + 4.0),
    );

    let mut col = Column::new().spacing(2).width(Length::Fixed(menu_w));
    for item in &menu_state.items {
        if item.divider_before {
            col = col.push(container(h_divider(palette.border)).padding([4, 6]));
        }
        let fg = if item.danger {
            palette.danger
        } else {
            palette.fg
        };
        let mut r = Row::new().spacing(10).align_y(Alignment::Center);
        if let Some(bytes) = item.icon {
            r = r.push(icons::icon(bytes, 14.0, fg));
        }
        r = r.push(fit_text(&item.label).size(13.0).font(FONT_MEDIUM).color(fg));
        let danger = item.danger;
        let row_btn = button(container(r).padding([6, 10]).width(Length::Fill))
            .width(Length::Fill)
            .padding(0)
            .on_press(Message::RunContextMenuItem(item.action.clone()))
            .style(move |_, status| {
                let bg = if matches!(status, button::Status::Hovered) {
                    if danger {
                        palette.danger_bg
                    } else {
                        palette.hover
                    }
                } else {
                    Color::TRANSPARENT
                };
                button::Style {
                    background: Some(Background::Color(bg)),
                    text_color: fg,
                    border: Border {
                        radius: 6.0.into(),
                        ..Border::default()
                    },
                    ..button::Style::default()
                }
            });
        col = col.push(row_btn);
    }

    let menu_box = mouse_area(
        container(modern_scrollable(col, palette))
            .id(CONTEXT_MENU)
            .padding(6)
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.dropdown_menu_bg)),
                border: Border {
                    width: 1.0,
                    color: palette.input_border,
                    radius: 10.0.into(),
                },
                shadow: palette.shadow_popover(),
                ..container::Style::default()
            }),
    )
    .on_press(Message::NoOp);

    mouse_area(
        container(menu_box)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding {
                top,
                left,
                right: 8.0,
                bottom: 8.0,
            }),
    )
    .on_press(Message::CloseContextMenu)
    .into()
}

pub fn modern_input_with_icon<'a>(
    icon_bytes: &'static [u8],
    placeholder: &'a str,
    value: &'a str,
    palette: Palette,
    secure: bool,
    on_input: impl Fn(String) -> Message + 'a,
) -> Element<'a, Message> {
    let input = text_input(placeholder, value)
        .secure(secure)
        .on_input(on_input)
        .size(13.5)
        .padding([8, 4])
        .width(Length::Fill)
        .style(move |_, _| text_input::Style {
            background: Background::Color(Color::TRANSPARENT),
            border: Border::default(),
            icon: palette.fg_muted,
            placeholder: palette.placeholder,
            value: palette.fg,
            selection: palette.selection_bg,
        });

    container(
        row![icons::icon(icon_bytes, 15.0, palette.fg_muted), input,]
            .spacing(8)
            .align_y(Alignment::Center),
    )
    .height(Length::Fixed(38.0))
    .padding([0, 12])
    .width(Length::Fill)
    .align_y(Alignment::Center)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.input_resting_bg)),
        border: Border {
            width: 1.0,
            color: palette.input_border,
            radius: 8.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

pub fn password_field_with_toggle<'a>(
    label: &'a str,
    placeholder: &'a str,
    value: &'a str,
    revealed: bool,
    palette: Palette,
    on_input: impl Fn(String) -> Message + 'a,
    on_toggle_reveal: Message,
) -> Element<'a, Message> {
    let input = text_input(placeholder, value)
        .secure(!revealed)
        .on_input(on_input)
        .size(13.5)
        .padding([8, 4])
        .width(Length::Fill)
        .style(move |_, _| text_input::Style {
            background: Background::Color(Color::TRANSPARENT),
            border: Border::default(),
            icon: palette.fg_muted,
            placeholder: palette.placeholder,
            value: palette.fg,
            selection: palette.selection_bg,
        });

    let eye_btn = button(centered_icon(
        if revealed { icons::EYE_OFF } else { icons::EYE },
        15.0,
        palette.fg_muted,
    ))
    .width(Length::Fixed(28.0))
    .height(Length::Fixed(28.0))
    .padding(0)
    .on_press(on_toggle_reveal)
    .style(transparent_btn(palette));

    let box_el = container(
        row![
            icons::icon(icons::KEY, 15.0, palette.fg_muted),
            input,
            eye_btn,
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .height(Length::Fixed(38.0))
    .padding([0, 10])
    .width(Length::Fill)
    .align_y(Alignment::Center)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.input_resting_bg)),
        border: Border {
            width: 1.0,
            color: palette.input_border,
            radius: 8.0.into(),
        },
        ..container::Style::default()
    });

    column![
        text(label)
            .size(12.0)
            .font(FONT_MEDIUM)
            .color(palette.fg_muted),
        box_el,
    ]
    .spacing(5)
    .width(Length::Fill)
    .into()
}

pub fn view_theme_preview_card<'a>(
    selected_theme: Option<&'a str>,
    inherited_theme: &'a str,
    picker_open: bool,
    palette: Palette,
    on_toggle_picker: Message,
    on_select: impl Fn(Option<String>) -> Message + 'a,
) -> Element<'a, Message> {
    let custom_raw = selected_theme.map(str::trim).filter(|s| !s.is_empty());
    let effective_raw = custom_raw.unwrap_or(inherited_theme);
    let resolved = crate::theme::resolve_terminal_theme(Some(effective_raw), palette.mode);
    let primary_label = if custom_raw.is_some() {
        resolved.name
    } else {
        "Inherit / Auto"
    };
    let secondary_label = if custom_raw.is_some() {
        if resolved.is_dark {
            "Dark"
        } else {
            "Light"
        }
    } else {
        resolved.name
    };

    let mini_swatch = |bg: Color, c1: Color, c2: Color, c3: Color| {
        container(
            column![
                container(space::horizontal().width(Length::Fixed(28.0)))
                    .height(Length::Fixed(3.0))
                    .style(move |_| container::Style {
                        background: Some(Background::Color(c1)),
                        border: Border {
                            radius: 1.5.into(),
                            ..Border::default()
                        },
                        ..container::Style::default()
                    }),
                container(space::horizontal().width(Length::Fixed(20.0)))
                    .height(Length::Fixed(3.0))
                    .style(move |_| container::Style {
                        background: Some(Background::Color(c2)),
                        border: Border {
                            radius: 1.5.into(),
                            ..Border::default()
                        },
                        ..container::Style::default()
                    }),
                container(space::horizontal().width(Length::Fixed(34.0)))
                    .height(Length::Fixed(3.0))
                    .style(move |_| container::Style {
                        background: Some(Background::Color(c3)),
                        border: Border {
                            radius: 1.5.into(),
                            ..Border::default()
                        },
                        ..container::Style::default()
                    }),
            ]
            .spacing(4),
        )
        .width(Length::Fixed(52.0))
        .height(Length::Fixed(32.0))
        .padding([6, 8])
        .style(move |_| container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                width: 1.0,
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.14),
                radius: 6.0.into(),
            },
            ..container::Style::default()
        })
    };

    let trigger = button(
        container(
            row![
                mini_swatch(
                    resolved.background,
                    resolved.ansi[4],
                    resolved.ansi[2],
                    resolved.foreground,
                ),
                column![
                    text(primary_label)
                        .size(13.0)
                        .font(FONT_SEMIBOLD)
                        .color(palette.fg),
                    text(secondary_label).size(11.5).color(palette.fg_muted),
                ]
                .spacing(1)
                .width(Length::Fill),
                icons::icon(
                    if picker_open {
                        icons::CHEVRON_UP
                    } else {
                        icons::CHEVRON_DOWN
                    },
                    14.0,
                    palette.fg_muted,
                ),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding([8, 10])
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding(0)
    .on_press(on_toggle_picker)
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
            color: if picker_open {
                palette.accent
            } else {
                palette.input_border
            },
            radius: 10.0.into(),
        },
        ..button::Style::default()
    });

    if !picker_open {
        return trigger.into();
    }

    let mut list_col = Column::new().spacing(4).width(Length::Fill);
    let auto_active = custom_raw.is_none();
    list_col = list_col.push(
        button(
            container(
                row![
                    text("Auto / Inherit")
                        .size(12.5)
                        .font(if auto_active {
                            FONT_SEMIBOLD
                        } else {
                            FONT_MEDIUM
                        })
                        .color(palette.fg)
                        .width(Length::Fill),
                    if auto_active {
                        Element::from(icons::icon(icons::CHECK, 13.0, palette.accent))
                    } else {
                        Element::from(space::horizontal())
                    }
                ]
                .align_y(Alignment::Center),
            )
            .padding([6, 8])
            .width(Length::Fill),
        )
        .width(Length::Fill)
        .padding(0)
        .on_press(on_select(None))
        .style(move |_, status| button::Style {
            background: Some(Background::Color(if auto_active {
                palette.selected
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
        }),
    );

    for t in crate::theme::TERMINAL_THEMES {
        let active = custom_raw
            .is_some_and(|s| s.eq_ignore_ascii_case(t.id) || s.eq_ignore_ascii_case(t.name));
        let msg = on_select(Some(t.id.to_string()));
        list_col = list_col.push(
            button(
                container(
                    row![
                        container(space::horizontal())
                            .width(Length::Fixed(18.0))
                            .height(Length::Fixed(18.0))
                            .style(move |_| container::Style {
                                background: Some(Background::Color(t.background)),
                                border: Border {
                                    width: 1.0,
                                    color: t.ansi[4],
                                    radius: 4.0.into(),
                                },
                                ..container::Style::default()
                            }),
                        text(t.name)
                            .size(12.5)
                            .font(if active { FONT_SEMIBOLD } else { FONT_MEDIUM })
                            .color(palette.fg)
                            .width(Length::Fill),
                        if active {
                            Element::from(icons::icon(icons::CHECK, 13.0, palette.accent))
                        } else {
                            Element::from(space::horizontal())
                        }
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding([5, 8])
                .width(Length::Fill),
            )
            .width(Length::Fill)
            .padding(0)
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
                    radius: 6.0.into(),
                    ..Border::default()
                },
                ..button::Style::default()
            }),
        );
    }

    column![
        trigger,
        container(modern_scrollable(list_col, palette).width(Length::Fill))
            .max_height(180.0)
            .padding(6)
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.dropdown_menu_bg)),
                border: Border {
                    width: 1.0,
                    color: palette.input_border,
                    radius: 10.0.into(),
                },
                shadow: palette.shadow_popover(),
                ..container::Style::default()
            }),
    ]
    .spacing(6)
    .width(Length::Fill)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;
    use std::sync::Arc;

    use gema_storage::{InMemorySecretStore, VaultStore};
    use iced_test::Simulator;

    use crate::theme::ThemeMode;

    #[test]
    fn responsive_grid_calculates_columns_like_css_auto_fill() {
        assert_eq!(grid_column_count(1020.0, 230.0, 12.0), 4);
        assert_eq!(grid_column_count(760.0, 230.0, 12.0), 3);
        assert_eq!(grid_column_count(500.0, 230.0, 12.0), 2);
        assert_eq!(grid_column_count(220.0, 230.0, 12.0), 1);
    }

    /// Scans characters starting right after an opening `(` at byte offset `open_paren + 1`
    /// and returns the byte index of the matching `)`, skipping comments and string literals.
    fn find_matching_paren(bytes: &[u8], open_paren: usize) -> Option<usize> {
        let mut depth = 0usize;
        let mut i = open_paren;
        let n = bytes.len();
        while i < n {
            let b = bytes[i];
            if b == b'/' && i + 1 < n && bytes[i + 1] == b'/' {
                while i < n && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            if b == b'"' {
                i += 1;
                while i < n {
                    if bytes[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == b'"' {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                continue;
            }
            match b {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
            i += 1;
        }
        None
    }

    fn find_chain_end(bytes: &[u8], after_paren: usize) -> usize {
        let mut depth = 0usize;
        let mut i = after_paren;
        let n = bytes.len();
        while i < n {
            let b = bytes[i];
            if b == b'/' && i + 1 < n && bytes[i + 1] == b'/' {
                while i < n && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            if b == b'"' {
                i += 1;
                while i < n {
                    if bytes[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == b'"' {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                continue;
            }
            match b {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => {
                    if depth == 0 {
                        return i;
                    }
                    depth -= 1;
                }
                b';' | b',' if depth == 0 => return i,
                _ => {}
            }
            i += 1;
        }
        n
    }

    #[test]
    fn fixed_height_buttons_always_vertically_center_content() {
        let views_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/views");
        let mut violations = Vec::new();
        let mut entries: Vec<_> = fs::read_dir(&views_dir)
            .expect("read src/views")
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("rs"))
            .collect();
        entries.sort();

        for path in entries {
            let full_src = fs::read_to_string(&path).expect("read view file");
            let code = match full_src.find("#[cfg(test)]") {
                Some(idx) => &full_src[..idx],
                None => full_src.as_str(),
            };
            let bytes = code.as_bytes();
            let mut i = 0usize;
            while i < bytes.len() {
                if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                    while i < bytes.len() && bytes[i] != b'\n' {
                        i += 1;
                    }
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == b'\\' {
                            i += 2;
                            continue;
                        }
                        if bytes[i] == b'"' {
                            i += 1;
                            break;
                        }
                        i += 1;
                    }
                    continue;
                }
                if bytes[i..].starts_with(b"button(") {
                    let prev_ok = i == 0 || {
                        let p = bytes[i - 1];
                        !(p.is_ascii_alphanumeric() || p == b'_' || p == b'.')
                    };
                    if prev_ok {
                        let open = i + "button".len();
                        if let Some(close) = find_matching_paren(bytes, open) {
                            let arg = code[open + 1..close].trim();
                            let chain_end = find_chain_end(bytes, close + 1);
                            let chain = &code[close + 1..chain_end];
                            let line = code[..i].bytes().filter(|&b| b == b'\n').count() + 1;
                            let fname = path
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("unknown");

                            if chain.contains(".height(") {
                                let outer_container_centered = if arg.starts_with("container(") {
                                    let c_open = "container".len();
                                    find_matching_paren(arg.as_bytes(), c_open).is_some_and(
                                        |c_close| {
                                            let outer = &arg[c_close + 1..];
                                            outer.contains(".center_y(Length::Fill)")
                                                || outer.contains(".center(Length::Fill)")
                                                || (outer.contains(".height(Length::Fill)")
                                                    && outer
                                                        .contains(".align_y(Alignment::Center)"))
                                        },
                                    )
                                } else {
                                    false
                                };
                                let ok = arg.starts_with("centered_icon(")
                                    || arg.starts_with("centered_y(")
                                    || outer_container_centered;
                                if !ok {
                                    violations.push(format!(
                                        "{fname}:{line}: button with .height(...) does not vertically center child"
                                    ));
                                }
                            }

                            if chain.contains(".width(Length::Fixed(")
                                && (arg.starts_with("icons::icon(") || arg.starts_with("text("))
                            {
                                violations.push(format!(
                                    "{fname}:{line}: fixed-width button places bare icon/text without centering wrapper"
                                ));
                            }
                        }
                    }
                }
                i += 1;
            }
        }

        assert!(
            violations.is_empty(),
            "Misaligned button layout(s) found:\n{}",
            violations.join("\n")
        );
    }

    #[test]
    fn modern_scrollable_style_uses_slim_pill_thumb_and_transparent_rest_track() {
        use iced::widget::scrollable::Status;
        use iced::{Background, Color, Theme};

        const {
            assert!(super::MODERN_SCROLLBAR_WIDTH >= 4.0 && super::MODERN_SCROLLBAR_WIDTH <= 5.0);
        }

        for palette in [
            crate::theme::Palette::dark(),
            crate::theme::Palette::light(),
        ] {
            let style_fn = super::modern_scrollable_style(palette);

            let active = style_fn(
                &Theme::Dark,
                Status::Active {
                    is_horizontal_scrollbar_disabled: true,
                    is_vertical_scrollbar_disabled: false,
                },
            );
            assert!(active.vertical_rail.background.is_none());
            assert!(active.vertical_rail.scroller.border.radius.top_left >= 99.0);
            let active_alpha = match active.vertical_rail.scroller.background {
                Background::Color(c) => c.a,
                _ => panic!("expected solid color thumb"),
            };
            assert!(active_alpha > 0.0 && active_alpha < 0.30);

            let disabled = style_fn(
                &Theme::Dark,
                Status::Active {
                    is_horizontal_scrollbar_disabled: true,
                    is_vertical_scrollbar_disabled: true,
                },
            );
            assert_eq!(
                disabled.vertical_rail.scroller.background,
                Background::Color(Color::TRANSPARENT)
            );

            let hovered = style_fn(
                &Theme::Dark,
                Status::Hovered {
                    is_horizontal_scrollbar_hovered: false,
                    is_vertical_scrollbar_hovered: true,
                    is_horizontal_scrollbar_disabled: true,
                    is_vertical_scrollbar_disabled: false,
                },
            );
            let hovered_alpha = match hovered.vertical_rail.scroller.background {
                Background::Color(c) => c.a,
                _ => panic!("expected solid color thumb"),
            };
            assert!(hovered_alpha > active_alpha);

            let dragged = style_fn(
                &Theme::Dark,
                Status::Dragged {
                    is_horizontal_scrollbar_dragged: false,
                    is_vertical_scrollbar_dragged: true,
                    is_horizontal_scrollbar_disabled: true,
                    is_vertical_scrollbar_disabled: false,
                },
            );
            let dragged_alpha = match dragged.vertical_rail.scroller.background {
                Background::Color(c) => c.a,
                _ => panic!("expected solid color thumb"),
            };
            assert!(dragged_alpha > hovered_alpha);
        }
    }

    #[test]
    fn all_visible_scrollables_use_modern_scrollable() {
        let views_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/views");
        let mut violations = Vec::new();
        let mut entries: Vec<_> = fs::read_dir(&views_dir)
            .expect("read src/views")
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("rs"))
            .collect();
        entries.sort();

        for path in entries {
            let full_src = fs::read_to_string(&path).expect("read view file");
            let code = match full_src.find("#[cfg(test)]") {
                Some(idx) => &full_src[..idx],
                None => full_src.as_str(),
            };
            let bytes = code.as_bytes();
            let mut i = 0usize;
            while i < bytes.len() {
                if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                    while i < bytes.len() && bytes[i] != b'\n' {
                        i += 1;
                    }
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == b'\\' {
                            i += 2;
                            continue;
                        }
                        if bytes[i] == b'"' {
                            i += 1;
                            break;
                        }
                        i += 1;
                    }
                    continue;
                }
                if bytes[i..].starts_with(b"scrollable(") {
                    let prev_ok = i == 0 || {
                        let p = bytes[i - 1];
                        !(p.is_ascii_alphanumeric() || p == b'_')
                    };
                    if prev_ok {
                        let fname = path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("unknown");
                        let is_helper_def = fname == "mod.rs"
                            && code[..i]
                                .rfind("\npub fn ")
                                .or_else(|| code[..i].rfind("\nfn "))
                                .is_some_and(|p| code[p..i].contains("fn modern_scrollable"));
                        let open = i + "scrollable".len();
                        if !is_helper_def {
                            if let Some(close) = find_matching_paren(bytes, open) {
                                let chain_end = find_chain_end(bytes, close + 1);
                                let chain = &code[close + 1..chain_end];
                                let hidden = chain.contains("Scrollbar::hidden()")
                                    || chain.contains(".width(0)");
                                if !hidden {
                                    let line =
                                        code[..i].bytes().filter(|&b| b == b'\n').count() + 1;
                                    violations.push(format!(
                                        "{fname}:{line}: raw scrollable() call should use modern_scrollable"
                                    ));
                                }
                            }
                        }
                    }
                }
                i += 1;
            }
        }

        assert!(
            violations.is_empty(),
            "Non-modern scrollable(s) found:\n{}",
            violations.join("\n")
        );
    }

    #[test]
    fn drag_ghost_rect_offsets_from_cursor_and_clamps_to_window_bounds() {
        use super::{compute_drag_ghost_rect, Point, Size};
        let card = Size::new(204.0, 34.0);
        let bounds = Size::new(1000.0, 700.0);

        let mid = compute_drag_ghost_rect(Point::new(500.0, 200.0), bounds, card);
        assert!((mid.x - (500.0 - 204.0 * 0.42)).abs() < 0.01);
        assert!((mid.y - 216.0).abs() < 0.01);

        let top_left = compute_drag_ghost_rect(Point::new(0.0, 0.0), bounds, card);
        assert_eq!(top_left.x, 8.0);
        assert_eq!(top_left.y, 16.0);

        let bottom_right = compute_drag_ghost_rect(Point::new(995.0, 695.0), bounds, card);
        assert_eq!(bottom_right.x, bounds.width - card.width - 8.0);
        assert_eq!(bottom_right.y, bounds.height - card.height - 8.0);
    }

    #[test]
    fn describe_tab_drag_action_reflects_pane_merge_reorder_detach_and_idle_states() {
        use super::{describe_tab_drag_action, Point, SessionTab, TabDragState, TabDropKind};
        use crate::state::{PaneSession, PaneStatus, SessionTarget, SplitDropZone};
        use iced::widget::pane_grid;

        let make_tab = |id: u64, title: &str| {
            let pane = PaneSession::new(
                id,
                title.to_string(),
                SessionTarget::Local,
                PaneStatus::Connected,
            );
            let (panes, focused_pane) = pane_grid::State::new(pane);
            SessionTab {
                id,
                title: title.to_string(),
                custom_title: None,
                owner_window: None,
                panes,
                focused_pane,
            }
        };

        let one_tab = vec![make_tab(1, "web")];
        let two_tabs = vec![make_tab(1, "web"), make_tab(2, "db-prod")];

        let mut drag = TabDragState {
            source_tab_id: 1,
            source_window: None,
            press_pos: Point::ORIGIN,
            current_pos: Point::new(100.0, 100.0),
            current_window: None,
            active: true,
            hovered_tab: None,
            hover_started_at: None,
            hovered_pane: None,
            cursor_outside_window: false,
        };

        let idle_single = describe_tab_drag_action(&drag, &one_tab);
        assert!(!idle_single.highlight);
        assert_eq!(idle_single.label, "Drag outside to open in new window");

        let idle_multi = describe_tab_drag_action(&drag, &two_tabs);
        assert!(!idle_multi.highlight);
        assert!(idle_multi.label.contains("Drop on a tab to split"));

        drag.cursor_outside_window = true;
        let detach = describe_tab_drag_action(&drag, &two_tabs);
        assert!(detach.highlight);
        assert_eq!(detach.label, "Release to open in new window");
        drag.cursor_outside_window = false;

        drag.hovered_tab = Some((2, TabDropKind::ReorderBefore));
        let reorder = describe_tab_drag_action(&drag, &two_tabs);
        assert!(reorder.highlight);
        assert_eq!(reorder.label, "Move tab here");

        drag.hovered_tab = Some((2, TabDropKind::MergeSplit));
        let merge = describe_tab_drag_action(&drag, &two_tabs);
        assert!(merge.highlight);
        assert_eq!(merge.label, "Split with db-prod");

        drag.hovered_pane = Some((2, two_tabs[1].focused_pane, SplitDropZone::Left));
        let pane_split = describe_tab_drag_action(&drag, &two_tabs);
        assert!(pane_split.highlight);
        assert_eq!(pane_split.label, "Split Left");
    }

    #[test]
    fn settings_button_is_visible_and_works_on_every_system() {
        let secrets = Arc::new(InMemorySecretStore::new());
        let store = VaultStore::open_in_memory(secrets).expect("in-memory vault");
        let (app, _) = GemaApp::new_with_store(Arc::new(store));
        for is_macos in [true, false] {
            let bar = view_titlebar(&app, Palette::for_mode(ThemeMode::Dark), is_macos);
            let mut ui = Simulator::with_size(iced::Settings::default(), [760.0, 480.0], bar);
            let button = ui.click(SETTINGS_BUTTON).expect("a visible button");
            let bounds = button.bounds();
            // The window buttons of macOS cover the first 68 pixels.
            assert_eq!(bounds.x, if is_macos { 78.0 } else { 8.0 });
            assert!(bounds.y >= 0.0 && bounds.y + bounds.height <= TITLEBAR_HEIGHT);
            let messages: Vec<_> = ui.into_messages().collect();
            assert!(
                matches!(messages[..], [Message::ActivateTab(ActiveTab::Settings)]),
                "{messages:?}"
            );
        }
    }

    fn app_with_tabs(count: u64) -> GemaApp {
        let secrets = Arc::new(InMemorySecretStore::new());
        let store = VaultStore::open_in_memory(secrets).expect("in-memory vault");
        let (mut app, _) = GemaApp::new_with_store(Arc::new(store));
        for id in 1..=count {
            let title = format!("server number {id}");
            let pane = crate::state::PaneSession::new(
                id,
                title.clone(),
                crate::state::SessionTarget::Local,
                crate::state::PaneStatus::Connected,
            );
            let (panes, focused_pane) = iced::widget::pane_grid::State::new(pane);
            app.sessions.push(super::SessionTab {
                id,
                title,
                custom_title: None,
                owner_window: None,
                panes,
                focused_pane,
            });
        }
        app
    }

    fn titlebar_ui(app: &GemaApp, width: f32) -> Simulator<'_, Message> {
        let bar = view_titlebar(app, Palette::for_mode(ThemeMode::Dark), false);
        Simulator::with_size(iced::Settings::default(), [width, 480.0], bar)
    }

    fn bounds_of(ui: &mut Simulator<'_, Message>, id: iced::widget::Id) -> iced::Rectangle {
        ui.find(id).expect("in the title bar").bounds()
    }

    #[test]
    fn the_active_tab_is_fully_in_view_at_every_size() {
        for width in [760.0, 866.0, 1280.0, 1920.0] {
            for count in [1, 2, 3, 8, 40] {
                let mut app = app_with_tabs(count);
                app.window_width = width;
                for active in [1, count.div_ceil(2), count] {
                    app.active_tab = ActiveTab::Session(active);
                    let mut ui = titlebar_ui(&app, width);
                    let strip = bounds_of(&mut ui, super::TAB_STRIP);
                    let tab = bounds_of(&mut ui, super::tab_chip_id(app.active_tab));
                    let place =
                        format!("{width} px, tab {active} of {count}: {tab:?} in {strip:?}");
                    assert!(tab.x >= strip.x - 0.1, "{place}");
                    assert!(tab.x + tab.width <= strip.x + strip.width + 0.1, "{place}");
                    assert!(tab.width >= 119.9, "{place}");
                    let add = bounds_of(&mut ui, super::ADD_TAB_BUTTON);
                    assert!(add.x >= strip.x + strip.width, "{place}");
                    assert!(add.x + add.width <= width - 250.0, "{place}: {add:?}");
                }
            }
        }
    }

    #[test]
    fn tabs_keep_their_full_width_while_there_is_room() {
        let mut app = app_with_tabs(3);
        app.window_width = 1280.0;
        app.active_tab = ActiveTab::Session(1);
        let mut ui = titlebar_ui(&app, 1280.0);
        for id in 1..=3 {
            let tab = bounds_of(&mut ui, super::tab_chip_id(ActiveTab::Session(id)));
            assert_eq!(tab.width, 185.0);
        }
    }

    #[test]
    fn the_mouse_wheel_scrolls_the_tabs_and_hidden_tabs_take_no_clicks() {
        use iced::mouse::{Event, ScrollDelta};
        let mut app = app_with_tabs(20);
        app.window_width = 1000.0;
        app.active_tab = ActiveTab::Session(1);
        let mut ui = titlebar_ui(&app, 1000.0);
        let last = super::tab_chip_id(ActiveTab::Session(20));
        let strip = bounds_of(&mut ui, super::TAB_STRIP);
        ui.point_at(strip.center());
        let delta = ScrollDelta::Lines { x: 0.0, y: -100.0 };
        ui.simulate([iced::Event::Mouse(Event::WheelScrolled { delta })]);
        let tab = bounds_of(&mut ui, last);
        assert!(
            (tab.x + tab.width - strip.x - strip.width).abs() < 0.1,
            "{tab:?} {strip:?}"
        );

        // The first tab is now far left, below other buttons of the bar.
        let first = bounds_of(&mut ui, super::tab_chip_id(ActiveTab::Session(1)));
        assert!(first.x < strip.x);
        ui.point_at(iced::Point::new(strip.x - 3.0, strip.center_y()));
        ui.simulate(iced_test::simulator::click());
        let messages: Vec<_> = ui.into_messages().collect();
        assert!(messages.is_empty(), "{messages:?}");
    }

    #[test]
    fn no_tab_is_cut_off_at_the_ends_of_the_bar() {
        for width in [760.0, 866.0, 1000.0, 1280.0, 1920.0] {
            let mut app = app_with_tabs(40);
            app.window_width = width;
            for active in [1, 17, 40] {
                app.active_tab = ActiveTab::Session(active);
                let mut ui = titlebar_ui(&app, width);
                let strip = bounds_of(&mut ui, super::TAB_STRIP);
                for id in 1..=40 {
                    let tab = bounds_of(&mut ui, super::tab_chip_id(ActiveTab::Session(id)));
                    let seen = (tab.x + tab.width).min(strip.x + strip.width) - tab.x.max(strip.x);
                    let whole = seen <= 0.5 || seen >= tab.width - 0.5;
                    assert!(whole, "{width} px, tab {id}: {tab:?} in {strip:?}");
                }
            }
        }
    }

    /// The tabs that are not completely inside the strip.
    fn tabs_out_of_view(ui: &mut Simulator<'_, Message>, count: u64) -> Vec<u64> {
        let strip = bounds_of(ui, super::TAB_STRIP);
        (1..=count)
            .filter(|id| {
                let tab = bounds_of(ui, super::tab_chip_id(ActiveTab::Session(*id)));
                tab.x < strip.x - 0.5 || tab.x + tab.width > strip.x + strip.width + 0.5
            })
            .collect()
    }

    fn click_hidden_tabs_button(mut ui: Simulator<'_, Message>) -> Vec<Message> {
        let button = bounds_of(&mut ui, super::HIDDEN_TABS_BUTTON);
        ui.point_at(button.center());
        ui.simulate(iced_test::simulator::click());
        ui.into_messages().collect()
    }

    #[test]
    fn the_button_for_hidden_tabs_is_there_only_when_tabs_are_hidden() {
        for width in [760.0, 866.0, 1280.0, 1920.0] {
            for count in [0, 1, 2, 3, 5, 8, 12, 40] {
                let mut app = app_with_tabs(count);
                app.window_width = width;
                app.active_tab = ActiveTab::Session(1);
                let mut ui = titlebar_ui(&app, width);
                let hidden = tabs_out_of_view(&mut ui, count);
                let button = ui.find(super::HIDDEN_TABS_BUTTON).ok().map(|b| b.bounds());
                let place = format!("{width} px, {count} tabs, hidden {hidden:?}: {button:?}");
                assert_eq!(button.is_some(), !hidden.is_empty(), "{place}");
                if let Some(button) = button {
                    let strip = bounds_of(&mut ui, super::TAB_STRIP);
                    let add = bounds_of(&mut ui, super::ADD_TAB_BUTTON);
                    assert!(button.x >= strip.x + strip.width, "{place}");
                    assert!(button.x + button.width <= add.x, "{place}");
                }
            }
        }
    }

    #[test]
    fn the_menu_of_hidden_tabs_goes_to_the_chosen_tab() {
        let mut app = app_with_tabs(20);
        app.window_width = 866.0;
        app.active_tab = ActiveTab::Session(10);
        let mut ui = titlebar_ui(&app, 866.0);
        let hidden = tabs_out_of_view(&mut ui, 20);
        assert!(hidden.contains(&1) && hidden.contains(&20) && !hidden.contains(&10));
        let messages = click_hidden_tabs_button(ui);
        assert_eq!(messages.len(), 1, "{messages:?}");
        for message in messages {
            let _ = app.update(message);
        }
        let menu = app.context_menu.clone().expect("an open menu");
        let names: Vec<_> = menu.items.iter().map(|item| item.label.clone()).collect();
        let expected: Vec<_> = hidden
            .iter()
            .map(|id| format!("server number {id}"))
            .collect();
        assert_eq!(names, expected);

        let last = menu.items.last().expect("an entry").action.clone();
        let _ = app.update(Message::RunContextMenuItem(last));
        assert!(app.context_menu.is_none());
        assert_eq!(app.active_tab, ActiveTab::Session(20));
        let mut ui = titlebar_ui(&app, 866.0);
        assert!(!tabs_out_of_view(&mut ui, 20).contains(&20));
    }

    #[test]
    fn a_long_menu_stays_inside_a_small_window() {
        let mut app = app_with_tabs(40);
        (app.window_width, app.window_height) = (760.0, 480.0);
        app.active_tab = ActiveTab::Session(1);
        for message in click_hidden_tabs_button(titlebar_ui(&app, 760.0)) {
            let _ = app.update(message);
        }
        let size = [760.0, 480.0];
        let mut ui = Simulator::with_size(iced::Settings::default(), size, super::view_app(&app));
        let menu = bounds_of(&mut ui, super::CONTEXT_MENU);
        assert!(menu.y >= super::TITLEBAR_HEIGHT - 0.1, "{menu:?}");
        assert!(menu.y + menu.height <= 480.0, "{menu:?}");
        assert!(menu.x >= 0.0 && menu.x + menu.width <= 760.0, "{menu:?}");
    }

    #[test]
    fn a_terminal_window_lists_its_own_hidden_tabs() {
        let window_id = iced::window::Id::unique();
        let mut app = app_with_tabs(14);
        for session in app.sessions.iter_mut().skip(2) {
            session.owner_window = Some(window_id);
        }
        app.detached_windows
            .push(crate::state::DetachedTerminalWindow {
                window_id,
                active_session_id: 3,
                width: 640.0,
                height: 420.0,
            });
        let palette = Palette::for_mode(ThemeMode::Dark);
        let content = super::view_detached_terminal_window(&app, palette, &app.detached_windows[0]);
        let ui = Simulator::with_size(iced::Settings::default(), [640.0, 420.0], content);
        for message in click_hidden_tabs_button(ui) {
            let _ = app.update(message);
        }
        let menu = app.context_menu.clone().expect("an open menu");
        assert_eq!(menu.window_id, Some(window_id));
        let last = menu.items.last().expect("an entry");
        assert_eq!(last.label, "server number 14");
        let _ = app.update(Message::RunContextMenuItem(last.action.clone()));
        assert_eq!(app.detached_windows[0].active_session_id, 14);
        assert_ne!(app.active_tab, ActiveTab::Session(14));
    }

    #[test]
    fn a_terminal_window_shows_its_active_tab_when_it_has_many() {
        let window_id = iced::window::Id::unique();
        for active in [1, 6, 12] {
            let mut app = app_with_tabs(12);
            for session in &mut app.sessions {
                session.owner_window = Some(window_id);
            }
            app.detached_windows
                .push(crate::state::DetachedTerminalWindow {
                    window_id,
                    active_session_id: active,
                    width: 640.0,
                    height: 420.0,
                });
            let palette = Palette::for_mode(ThemeMode::Dark);
            let content =
                super::view_detached_terminal_window(&app, palette, &app.detached_windows[0]);
            let mut ui = Simulator::with_size(iced::Settings::default(), [640.0, 420.0], content);
            let strip = bounds_of(&mut ui, super::TAB_STRIP);
            let tab = bounds_of(&mut ui, super::tab_chip_id(ActiveTab::Session(active)));
            assert!(tab.x >= strip.x - 0.1, "{tab:?} in {strip:?}");
            assert!(tab.x + tab.width <= strip.x + strip.width + 0.1);
            let add = bounds_of(&mut ui, super::ADD_TAB_BUTTON);
            assert!(add.x >= strip.x + strip.width && add.x + add.width < 640.0);
        }
    }
}
