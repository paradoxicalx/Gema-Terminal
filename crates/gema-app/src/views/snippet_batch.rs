//! The dialog that runs a snippet on several hosts.

use iced::widget::{button, column, container, row, space, text, Column};
use iced::{Alignment, Background, Border, Color, Element, Font, Length};

use crate::fit_text::fit_text;
use crate::icons;
use crate::snippet_batch::{shown_output, BatchMessage, HostResult, HostRun, SnippetBatch};
use crate::state::{GemaApp, Message};
use crate::theme::Palette;
use crate::views::{
    dialog_shell, ghost_btn, modern_checkbox, modern_field, search_input_box, FONT_MEDIUM,
    FONT_SEMIBOLD,
};

const WIDTH: f32 = 620.0;

fn send(message: BatchMessage) -> Message {
    Message::SnippetBatch(message)
}

pub fn view_snippet_batch<'a>(
    app: &'a GemaApp,
    batch: &'a SnippetBatch,
    palette: Palette,
) -> Element<'a, Message> {
    let (body, actions) = if batch.results.is_empty() {
        view_choice(app, batch, palette)
    } else {
        view_results(batch, palette)
    };
    dialog_shell(
        palette,
        "Run on Hosts",
        WIDTH,
        body,
        actions,
        send(BatchMessage::Close),
    )
}

fn view_choice<'a>(
    app: &'a GemaApp,
    batch: &'a SnippetBatch,
    palette: Palette,
) -> (Element<'a, Message>, Element<'a, Message>) {
    let mut body = Column::new().spacing(12).push(
        text(format!("Run \"{}\" on:", batch.form.label))
            .size(13.0)
            .color(palette.fg_muted),
    );
    for (index, variable) in batch.form.vars.iter().enumerate() {
        let placeholder = if variable.default_value.is_empty() {
            "Enter value…"
        } else {
            variable.default_value.as_str()
        };
        body = body.push(modern_field(
            &variable.name,
            variable.default_value.is_empty(),
            placeholder,
            &variable.value,
            palette,
            false,
            move |value| send(BatchMessage::Variable(index, value)),
        ));
    }
    body = body.push(code_box(batch.form.rendered_command(), palette));

    let hosts = app.batch_hosts();
    let all_chosen = !hosts.is_empty() && hosts.iter().all(|h| batch.chosen.contains(&h.id));
    body = body.push(
        row![
            modern_checkbox(all_chosen, "Select all", palette, |on| send(
                BatchMessage::ChooseShown(on)
            )),
            space::horizontal(),
            search_input_box("Filter hosts…", &batch.search, 220.0, palette, |search| {
                send(BatchMessage::Search(search))
            }),
        ]
        .align_y(Alignment::Center),
    );
    if hosts.is_empty() {
        let hint = if batch.search.trim().is_empty() {
            "This vault has no hosts yet."
        } else {
            "No hosts match the filter."
        };
        body = body.push(text(hint).size(13.0).color(palette.fg_muted));
    }
    let mut list = Column::new().spacing(8);
    for host in hosts {
        let id = host.id.clone();
        list = list.push(
            row![
                container(modern_checkbox(
                    batch.chosen.contains(&host.id),
                    &host.label,
                    palette,
                    move |on| send(BatchMessage::Choose(id.clone(), on)),
                ))
                .width(Length::FillPortion(3))
                .clip(true),
                container(fit_text(&host.address).size(12.0).color(palette.fg_muted))
                    .width(Length::FillPortion(2)),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        );
    }

    let count = batch.chosen.len();
    let run = match count {
        0 => "Choose hosts".to_string(),
        1 => "Run on 1 host".to_string(),
        _ => format!("Run on {count} hosts"),
    };
    let actions = row![
        ghost_btn(None, "Cancel", palette, send(BatchMessage::Close)),
        run_btn(run, palette, (count > 0).then(|| send(BatchMessage::Run))),
    ]
    .spacing(12)
    .align_y(Alignment::Center);
    (body.push(list).into(), actions.into())
}

fn view_results<'a>(
    batch: &'a SnippetBatch,
    palette: Palette,
) -> (Element<'a, Message>, Element<'a, Message>) {
    let mut body = Column::new().spacing(8).push(
        text(format!("\"{}\": {}", batch.form.label, batch.summary()))
            .size(13.0)
            .color(palette.fg_muted),
    );
    for result in &batch.results {
        body = body.push(view_result(result, palette));
    }

    let mut actions = row![].spacing(12).align_y(Alignment::Center);
    if batch.is_running() {
        body = body.push(
            text("A command may go on at the server after Stop. Closing this window does not stop the run.")
                .size(12.0)
                .color(palette.fg_muted),
        );
        actions = actions
            .push(ghost_btn(None, "Stop", palette, send(BatchMessage::Stop)))
            .push(ghost_btn(None, "Close", palette, send(BatchMessage::Close)));
    } else {
        actions = actions.push(ghost_btn(
            Some(icons::COPY),
            "Copy results",
            palette,
            send(BatchMessage::Copy),
        ));
        if batch.succeeded() < batch.results.len() {
            actions = actions.push(ghost_btn(
                Some(icons::REFRESH),
                "Run failed again",
                palette,
                send(BatchMessage::RunFailedAgain),
            ));
        }
        actions = actions.push(ghost_btn(None, "Close", palette, send(BatchMessage::Close)));
    }
    (body.into(), actions.into())
}

fn view_result<'a>(result: &'a HostResult, palette: Palette) -> Element<'a, Message> {
    let (icon, color) = match &result.run {
        HostRun::Waiting => (icons::CLOCK, palette.fg_muted),
        HostRun::Running => (icons::ACTIVITY, palette.accent),
        run if run.succeeded() => (icons::CHECK_CIRCLE, palette.ok),
        HostRun::Stopped => (icons::MINUS, palette.warn),
        _ => (icons::X_CIRCLE, palette.danger),
    };
    let chevron = if result.expanded {
        icons::CHEVRON_UP
    } else {
        icons::CHEVRON_DOWN
    };
    let header = button(
        row![
            icons::icon(icon, 15.0, color),
            fit_text(&result.label)
                .size(13.5)
                .font(FONT_SEMIBOLD)
                .color(palette.fg),
            text(result.run.status())
                .size(12.0)
                .font(FONT_MEDIUM)
                .color(color)
                .wrapping(text::Wrapping::None),
            icons::icon(chevron, 14.0, palette.fg_muted),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .padding([9, 12])
    .on_press(send(BatchMessage::Expand(result.host_id.clone())))
    .style(move |_, status| button::Style {
        background: Some(Background::Color(
            if matches!(status, button::Status::Hovered) {
                palette.hover
            } else {
                palette.bg_elev
            },
        )),
        border: Border {
            width: 1.0,
            color: palette.border,
            radius: 8.0.into(),
        },
        ..button::Style::default()
    });
    if !result.expanded {
        return header.into();
    }
    let (shown, cut) = shown_output(&result.text);
    let shown = match (shown.trim_end(), cut) {
        ("", _) if result.run.is_over() => "No output".to_string(),
        ("", _) => "No output yet. It is shown when the command ends.".to_string(),
        (shown, true) => format!("… Copy results to see the beginning\n{shown}"),
        (shown, false) => shown.to_string(),
    };
    column![header, code_box(shown, palette)].spacing(4).into()
}

fn code_box<'a>(content: String, palette: Palette) -> Element<'a, Message> {
    container(
        text(content)
            .size(12.0)
            .font(Font::MONOSPACE)
            .color(palette.fg)
            .wrapping(text::Wrapping::WordOrGlyph),
    )
    .padding([10, 12])
    .width(Length::Fill)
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

fn run_btn<'a>(label: String, palette: Palette, on_press: Option<Message>) -> Element<'a, Message> {
    let enabled = on_press.is_some();
    let color = if enabled {
        Color::WHITE
    } else {
        palette.primary_btn_disabled_fg
    };
    button(
        container(text(label).size(13.0).font(FONT_SEMIBOLD).color(color))
            .height(Length::Fill)
            .align_y(Alignment::Center),
    )
    .height(Length::Fixed(34.0))
    .padding([0, 16])
    .on_press_maybe(on_press)
    .style(move |_, status| button::Style {
        background: Some(Background::Color(match status {
            _ if !enabled => palette.primary_btn_disabled_bg,
            button::Status::Hovered => palette.primary_btn_hover,
            _ => palette.primary_btn,
        })),
        text_color: color,
        border: Border {
            radius: 7.0.into(),
            ..Border::default()
        },
        ..button::Style::default()
    })
    .into()
}
