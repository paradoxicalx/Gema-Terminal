//! What every window shows while Gema is locked, and the settings of the lock.

use iced::widget::{column, container, mouse_area, row, space, text, Row};
use iced::{window, Alignment, Background, Border, Color, Element, Length};

use crate::app_lock::{LockMessage, INPUT, MINUTES};
use crate::icons;
use crate::input::{shortcut_hint, ShortcutHint};
use crate::state::{GemaApp, Message};
use crate::theme::Palette;
use crate::views::settings::{card_heading, section_card};
use crate::views::{
    ghost_btn, modern_field, pill_btn, primary_action_btn_opt, resting_text_input,
    segmented_control, titlebar_padding, window_buttons, FONT_MEDIUM, FONT_SEMIBOLD,
    TITLEBAR_HEIGHT,
};

fn send(message: LockMessage) -> Message {
    Message::Lock(message)
}

pub fn view_locked<'a>(
    app: &'a GemaApp,
    window: window::Id,
    palette: Palette,
) -> Element<'a, Message> {
    let is_macos = cfg!(target_os = "macos");
    let drag = mouse_area(
        container(space::horizontal())
            .width(Length::Fill)
            .height(Length::Fixed(TITLEBAR_HEIGHT)),
    )
    .on_press(Message::DragWindowFor(window))
    .on_double_click(Message::MaximizeWindowFor(window));
    let bar = Row::new()
        .push(drag)
        .push((!is_macos).then(|| window_buttons(window, palette)))
        .align_y(Alignment::Center);
    let bar = container(bar)
        .width(Length::Fill)
        .height(Length::Fixed(TITLEBAR_HEIGHT))
        .padding(titlebar_padding(is_macos))
        .align_y(Alignment::Center)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.titlebar_bg)),
            ..container::Style::default()
        });

    let input = resting_text_input("Password", &app.lock.input, palette, true, |input| {
        send(LockMessage::Input(input))
    })
    .id(INPUT)
    .on_submit(send(LockMessage::Submit));
    let can_try = !app.lock.busy && !app.lock.input.is_empty();
    let card = column![
        icons::icon(icons::LOCK, 30.0, palette.accent),
        text("Gema is locked")
            .size(18.0)
            .font(FONT_SEMIBOLD)
            .color(palette.fg),
        text("Your sessions go on in the background.")
            .size(12.5)
            .color(palette.fg_muted),
        input,
        primary_action_btn_opt(
            if app.lock.busy {
                "Checking…"
            } else {
                "Unlock"
            },
            palette,
            can_try.then(|| send(LockMessage::Submit)),
        ),
    ]
    .push(view_error(app, palette))
    .spacing(12)
    .align_x(Alignment::Center);
    let card = container(card)
        .padding(24)
        .max_width(340.0)
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg_elev)),
            border: Border {
                width: 1.0,
                color: palette.border,
                radius: 14.0.into(),
            },
            shadow: palette.shadow_card(),
            ..container::Style::default()
        });
    // Editor windows have the bar of the system.
    let has_own_bar = !app.sftp_editors.iter().any(|ed| ed.window_id == window);
    let base = column![
        has_own_bar.then_some(bar),
        container(card)
            .padding(16)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
    ];
    container(base)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg)),
            text_color: Some(palette.fg),
            ..container::Style::default()
        })
        .into()
}

fn view_error<'a>(app: &'a GemaApp, palette: Palette) -> Option<Element<'a, Message>> {
    app.lock
        .error
        .as_deref()
        .map(|error| text(error).size(12.5).color(palette.danger).into())
}

pub fn view_lock_settings<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let is_on = app.settings.app_lock;
    let mut card = column![
        card_heading("App lock", palette),
        text("Asks for a password when Gema starts or was not used for a while. Sessions go on behind the lock. It keeps others away from an open Gema, but it does not encrypt anything.")
            .size(12.5)
            .color(palette.fg_muted),
    ]
    .spacing(14);
    if is_on {
        let choices = MINUTES
            .iter()
            .map(|minutes| {
                let label = match minutes {
                    0 => "Never".to_string(),
                    60 => "1 hour".to_string(),
                    minutes => format!("{minutes} min"),
                };
                let active = app.settings.lock_after_minutes == *minutes;
                (label, None, active, send(LockMessage::Minutes(*minutes)))
            })
            .collect();
        let keys = shortcut_hint(ShortcutHint::Lock, cfg!(target_os = "macos"));
        card = card
            .push(
                column![
                    text("Lock when not used for")
                        .size(12.0)
                        .font(FONT_MEDIUM)
                        .color(palette.fg_muted),
                    segmented_control(palette, choices),
                ]
                .spacing(6),
            )
            .push(
                row![
                    ghost_btn(
                        Some(icons::LOCK),
                        "Lock now",
                        palette,
                        send(LockMessage::Now)
                    ),
                    text(keys).size(12.0).color(palette.fg_muted),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
            .push(modern_field(
                "Current password",
                false,
                "Needed to turn the lock off",
                &app.lock.password,
                palette,
                true,
                |text| send(LockMessage::Password(text)),
            ));
    } else {
        card = card
            .push(modern_field(
                "Password",
                false,
                "At least 6 characters",
                &app.lock.password,
                palette,
                true,
                |text| send(LockMessage::Password(text)),
            ))
            .push(modern_field(
                "Repeat the password",
                false,
                "",
                &app.lock.repeat,
                palette,
                true,
                |text| send(LockMessage::Repeat(text)),
            ));
    }
    let (label, message) = match (app.lock.busy, is_on) {
        (true, _) => ("One moment…", Message::NoOp),
        (false, true) => ("Turn off", send(LockMessage::TurnOff)),
        (false, false) => ("Turn on", send(LockMessage::TurnOn)),
    };
    card = card.push(view_error(app, palette)).push(row![
        space::horizontal(),
        pill_btn(
            None,
            label,
            palette.primary_blue,
            palette.primary_btn_hover,
            Color::WHITE,
            Color::TRANSPARENT,
            message,
        ),
    ]);
    section_card(palette, card)
}
