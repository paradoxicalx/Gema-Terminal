//! Known Hosts screen matching Lintas Terminal (`KnownHostsScreen.tsx`).

use gema_core::domain::HostsViewPref;
use iced::widget::{button, column, container, row, space, text, Column};
use iced::{Alignment, Background, Border, Color, Element, Length};

use crate::icons;
use crate::state::{GemaApp, Message};
use crate::theme::Palette;
use crate::views::{
    clipped_col, ghost_btn, modern_scrollable, responsive_grid, screen_toolbar, search_input_box,
    section_heading, toolbar_icon_btn, truncate_visual_width, FONT_SEMIBOLD, SIDEBAR_WIDTH,
};

pub fn view_known_hosts_screen<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let q = app.search_query.trim().to_ascii_lowercase();
    let rows: Vec<_> = app
        .known_hosts
        .iter()
        .filter(|k| {
            if q.is_empty() {
                return true;
            }
            let legacy = if k.port == 22 {
                k.host.to_ascii_lowercase()
            } else {
                format!("{}:{}", k.host.to_ascii_lowercase(), k.port)
            };
            let bracketed = if k.port == 22 {
                k.host.to_ascii_lowercase()
            } else {
                format!("[{}]:{}", k.host.to_ascii_lowercase(), k.port)
            };
            legacy.contains(&q) || bracketed.contains(&q)
        })
        .collect();

    let import_btn = ghost_btn(
        Some(icons::DOWNLOAD),
        "Import ~/.ssh/known_hosts",
        palette,
        Message::ImportSshKnownHosts,
    );
    let view_icon = match app.settings.hosts_view {
        HostsViewPref::Grid => icons::GRID,
        HostsViewPref::List => icons::LIST,
    };

    let toolbar = screen_toolbar(
        palette,
        row![
            import_btn,
            space::horizontal(),
            search_input_box(
                "Filter known hosts",
                &app.search_query,
                220.0,
                palette,
                Message::SearchChanged,
            ),
            toolbar_icon_btn(view_icon, false, palette, Message::ToggleHostsView),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    );

    let is_list = app.settings.hosts_view == HostsViewPref::List;
    let avail_w = (app.window_width - SIDEBAR_WIDTH - 42.0).max(260.0);

    let mut content = Column::new()
        .spacing(12)
        .width(Length::Fill)
        .push(section_heading(palette, "Known Hosts"));

    if rows.is_empty() {
        content = content.push(
            text("No known hosts yet. A server is added here when you trust its fingerprint.")
                .size(13.0)
                .color(palette.fg_muted),
        );
    } else {
        let cards: Vec<Element<'a, Message>> = rows
            .iter()
            .map(|kh| {
                let host_label = if kh.port == 22 {
                    kh.host.clone()
                } else {
                    format!("{}:{}", kh.host, kh.port)
                };
                let title_units = if is_list { 90 } else { 36 };
                let sub_units = if is_list { 120 } else { 36 };
                let host_text = truncate_visual_width(&host_label, title_units);
                let sub_text = truncate_visual_width(
                    &format!("{} · {}", kh.key_type, kh.fingerprint),
                    sub_units,
                );

                let icon_badge = container(icons::icon(icons::FINGERPRINT, 18.0, Color::WHITE))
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

                let remove_btn = button(
                    container(icons::icon(icons::TRASH, 15.0, palette.fg_muted))
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .center_x(Length::Fill)
                        .center_y(Length::Fill),
                )
                .width(Length::Fixed(28.0))
                .height(Length::Fixed(28.0))
                .padding(0)
                .on_press(Message::DeleteKnownHost(kh.id.clone()))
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
                });

                let height = if is_list { 50.0 } else { 62.0 };
                container(
                    row![
                        icon_badge,
                        clipped_col(
                            column![
                                text(host_text)
                                    .size(13.5)
                                    .font(FONT_SEMIBOLD)
                                    .color(palette.fg)
                                    .width(Length::Fill)
                                    .wrapping(text::Wrapping::None),
                                text(sub_text)
                                    .size(11.5)
                                    .color(palette.fg_muted)
                                    .width(Length::Fill)
                                    .wrapping(text::Wrapping::None),
                            ]
                            .spacing(2)
                            .width(Length::Fill),
                        ),
                        remove_btn,
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center)
                    .width(Length::Fill),
                )
                .width(Length::Fill)
                .height(Length::Fixed(height))
                .padding([0, 12])
                .align_y(Alignment::Center)
                .clip(true)
                .style(move |_| container::Style {
                    background: Some(Background::Color(palette.bg_elev)),
                    border: Border {
                        width: 1.0,
                        color: palette.border,
                        radius: 10.0.into(),
                    },
                    shadow: palette.shadow_card(),
                    ..container::Style::default()
                })
                .into()
            })
            .collect();

        if is_list {
            let mut list_col = Column::new().spacing(8).width(Length::Fill);
            for card in cards {
                list_col = list_col.push(card);
            }
            content = content.push(list_col);
        } else {
            content = content.push(responsive_grid(avail_w, 250.0, 12.0, cards));
        }
    }

    column![
        toolbar,
        modern_scrollable(
            container(content).padding([16, 20]).width(Length::Fill),
            palette
        )
        .width(Length::Fill)
        .height(Length::Fill),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}
