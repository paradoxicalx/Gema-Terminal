//! Vault Markdown Notes master-detail workspace matching Lintas Terminal (`NotesScreen.tsx`).

use std::time::{Duration, Instant};

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{self, Tree, Widget};
use iced::advanced::{Clipboard, Shell};
use iced::mouse;
use iced::widget::{
    button, column, container, markdown, mouse_area, row, scrollable, space, text, text_editor,
    text_input, Column, Row,
};
use iced::window;
use iced::{
    Alignment, Background, Border, Color, Element, Event, Font, Length, Padding, Point, Rectangle,
    Size, Vector,
};

use crate::icons;
use crate::state::{ContextMenuItem, GemaApp, Message, NotesViewMode};
use crate::theme::Palette;
use crate::views::{
    ghost_btn, h_divider, modern_scrollable, search_input_box, segmented_control, toolbar_icon_btn,
    truncate_ellipsis, truncate_visual_width, v_divider, FONT_MEDIUM, FONT_SEMIBOLD,
};

pub fn view_notes_screen<'a>(app: &'a GemaApp, palette: Palette) -> Element<'a, Message> {
    let filtered = app.filtered_notes();
    let all_tags = app.note_tags();

    // Master pane header: [ Search notes... ] [ + New note ]
    let new_btn = ghost_btn(Some(icons::PLUS), "New note", palette, Message::NotesNew);
    let mut master_header = Column::new().spacing(8).padding(12).push(
        row![
            search_input_box(
                "Search notes...",
                &app.notes_ui.search,
                182.0,
                palette,
                Message::NotesSearchChanged,
            ),
            new_btn,
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    );

    if !all_tags.is_empty() {
        let mut chip_row = Row::new().spacing(5).align_y(Alignment::Center);
        chip_row = chip_row.push(tag_chip(
            "All",
            app.notes_ui.tag_filter.is_none(),
            palette,
            Message::NotesTagFilterChanged(None),
        ));
        for tag in &all_tags {
            let active = app.notes_ui.tag_filter.as_deref() == Some(tag.as_str());
            let next_tag = if active { None } else { Some(tag.clone()) };
            chip_row = chip_row.push(tag_chip(
                format!("#{tag}"),
                active,
                palette,
                Message::NotesTagFilterChanged(next_tag),
            ));
        }
        master_header = master_header.push(
            scrollable(chip_row)
                .direction(scrollable::Direction::Horizontal(
                    scrollable::Scrollbar::new().width(0).scroller_width(0),
                ))
                .width(Length::Fill),
        );
    }

    let mut list_col = Column::new()
        .spacing(6)
        .padding(Padding {
            top: 8.0,
            right: 12.0,
            bottom: 10.0,
            left: 10.0,
        })
        .width(Length::Fill);
    if filtered.is_empty() {
        list_col = list_col.push(
            container(
                text(if app.notes.is_empty() {
                    "No notes yet"
                } else {
                    "No notes found"
                })
                .size(13.0)
                .color(palette.fg_muted),
            )
            .padding([18, 12]),
        );
    } else {
        for note in filtered {
            let is_active = app.notes_ui.selected_id.as_deref() == Some(note.id.as_str());
            let title_text = format_note_title(&note.title);
            let preview_str = format_note_preview(&note.content);
            let short_date = format_short_date(&note.updated_at);

            let mut meta_row = Row::new()
                .spacing(8)
                .width(Length::Fill)
                .align_y(Alignment::Center)
                .push(
                    text(short_date)
                        .size(11.0)
                        .color(palette.fg_muted)
                        .wrapping(text::Wrapping::None),
                );
            if !note.tags.is_empty() {
                let mut t_row = Row::new().spacing(4).align_y(Alignment::Center);
                for tag in note.tags.iter().take(2) {
                    let tag_label = format!("#{}", truncate_ellipsis(tag, 14));
                    t_row = t_row.push(
                        container(
                            text(tag_label)
                                .size(10.5)
                                .font(FONT_MEDIUM)
                                .color(palette.accent)
                                .wrapping(text::Wrapping::None),
                        )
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
                meta_row = meta_row.push(space::horizontal()).push(t_row);
            }

            let card_body = container(
                column![
                    text(title_text)
                        .size(13.5)
                        .font(FONT_SEMIBOLD)
                        .color(palette.fg)
                        .width(Length::Fill)
                        .wrapping(text::Wrapping::None),
                    text(preview_str)
                        .size(12.0)
                        .color(palette.fg_muted)
                        .width(Length::Fill)
                        .wrapping(text::Wrapping::None),
                    meta_row,
                ]
                .spacing(4)
                .width(Length::Fill),
            )
            .width(Length::Fill)
            .clip(true);

            let card = button(
                container(card_body)
                    .padding([10, 12])
                    .width(Length::Fill)
                    .clip(true),
            )
            .width(Length::Fill)
            .padding(0)
            .on_press(Message::NotesSelect(note.id.clone()))
            .style(move |_, status| {
                let hovered = matches!(status, button::Status::Hovered);
                button::Style {
                    background: Some(Background::Color(if is_active {
                        palette.selected
                    } else if hovered {
                        palette.hover
                    } else {
                        palette.bg_input
                    })),
                    border: Border {
                        width: 1.0,
                        color: if is_active {
                            palette.accent
                        } else {
                            palette.border
                        },
                        radius: 8.0.into(),
                    },
                    ..button::Style::default()
                }
            });

            let card_ctx_items = vec![
                ContextMenuItem {
                    label: "Open".to_string(),
                    icon: Some(icons::FILE_TEXT),
                    danger: false,
                    divider_before: false,
                    action: Box::new(Message::NotesSelect(note.id.clone())),
                },
                ContextMenuItem {
                    label: "Copy Content".to_string(),
                    icon: Some(icons::COPY),
                    danger: false,
                    divider_before: false,
                    action: Box::new(Message::NotesCopyById(note.id.clone())),
                },
                ContextMenuItem {
                    label: "Delete".to_string(),
                    icon: Some(icons::TRASH),
                    danger: true,
                    divider_before: true,
                    action: Box::new(Message::NotesDelete(note.id.clone())),
                },
            ];

            let wrapped_card =
                mouse_area(card).on_right_press(Message::OpenContextMenu(card_ctx_items));
            list_col = list_col.push(wrapped_card);
        }
    }

    let master_pane = container(
        column![
            master_header,
            h_divider(palette.border),
            modern_scrollable(list_col, palette)
                .width(Length::Fill)
                .height(Length::Fill),
        ]
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .width(Length::Fixed(320.0))
    .height(Length::Fill)
    .clip(true)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_elev)),
        ..container::Style::default()
    });

    // Right detail pane
    let detail_pane: Element<'a, Message> = if !app.notes_ui.is_editing {
        container(
            column![
                container(icons::icon(icons::FILE_TEXT, 28.0, palette.fg_muted))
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
                        ..container::Style::default()
                    }),
                text("Select a note to edit or create a new one")
                    .size(14.5)
                    .align_x(Alignment::Center)
                    .font(FONT_SEMIBOLD)
                    .color(palette.fg),
                text("Keep runbooks, incident notes, and server Markdown snippets alongside your vault.")
                    .size(12.5)
                    .align_x(Alignment::Center)
                    .color(palette.fg_muted),
                container(ghost_btn(
                    Some(icons::PLUS),
                    "New note",
                    palette,
                    Message::NotesNew,
                ))
                .padding([6, 0]),
            ]
            .spacing(10)
            .align_x(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .padding(24)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg)),
            ..container::Style::default()
        })
        .into()
    } else {
        let title_input = text_input("Note title", &app.notes_ui.title)
            .on_input(Message::NotesTitleChanged)
            .size(16.0)
            .font(FONT_SEMIBOLD)
            .padding([4, 6])
            .width(Length::Fill)
            .style(move |_, _| text_input::Style {
                background: Background::Color(Color::TRANSPARENT),
                border: Border::default(),
                icon: palette.fg_muted,
                placeholder: palette.placeholder,
                value: palette.fg,
                selection: palette.selection_bg,
            });

        let mode_seg = segmented_control(
            palette,
            vec![
                (
                    "Write",
                    None,
                    app.notes_ui.view_mode == NotesViewMode::Edit,
                    Message::NotesViewModeChanged(NotesViewMode::Edit),
                ),
                (
                    "Preview",
                    None,
                    app.notes_ui.view_mode == NotesViewMode::Preview,
                    Message::NotesViewModeChanged(NotesViewMode::Preview),
                ),
                (
                    "Split",
                    None,
                    app.notes_ui.view_mode == NotesViewMode::Split,
                    Message::NotesViewModeChanged(NotesViewMode::Split),
                ),
            ],
        );

        let save_btn = button(
            container(
                text(if app.notes_ui.dirty { "Save*" } else { "Saved" })
                    .size(12.5)
                    .font(FONT_SEMIBOLD)
                    .color(if app.notes_ui.dirty {
                        Color::WHITE
                    } else {
                        palette.fg_muted
                    }),
            )
            .height(Length::Fill)
            .align_y(Alignment::Center),
        )
        .height(Length::Fixed(30.0))
        .padding([0, 12])
        .on_press(Message::NotesSave)
        .style(move |_, status| button::Style {
            background: Some(Background::Color(if app.notes_ui.dirty {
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
                radius: 7.0.into(),
                ..Border::default()
            },
            ..button::Style::default()
        });

        let mut toolbar_actions = Row::new()
            .spacing(8)
            .align_y(Alignment::Center)
            .push(mode_seg)
            .push(toolbar_icon_btn(
                icons::COPY,
                false,
                palette,
                Message::NotesCopyContent,
            ))
            .push(save_btn);

        if let Some(ref note_id) = app.notes_ui.selected_id {
            let delete_btn: Element<'a, Message> = if app.notes_ui.confirm_delete {
                button(
                    container(
                        text("Confirm Delete")
                            .size(12.0)
                            .font(FONT_SEMIBOLD)
                            .color(Color::WHITE),
                    )
                    .height(Length::Fill)
                    .align_y(Alignment::Center),
                )
                .height(Length::Fixed(30.0))
                .padding([0, 10])
                .on_press(Message::NotesDelete(note_id.clone()))
                .style(move |_, _| button::Style {
                    background: Some(Background::Color(palette.danger)),
                    text_color: Color::WHITE,
                    border: Border {
                        radius: 6.0.into(),
                        ..Border::default()
                    },
                    ..button::Style::default()
                })
                .into()
            } else {
                toolbar_icon_btn(icons::TRASH, false, palette, Message::NotesArmDelete)
            };
            toolbar_actions = toolbar_actions.push(delete_btn);
        }

        let top_bar = container(
            row![title_input, toolbar_actions]
                .spacing(12)
                .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fixed(52.0))
        .padding([0, 16])
        .align_y(Alignment::Center)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg_elev)),
            ..container::Style::default()
        });

        let tags_input = text_input(
            "Tags (comma separated: ops, runbook)",
            &app.notes_ui.tags_input,
        )
        .on_input(Message::NotesTagsChanged)
        .size(12.0)
        .padding([4, 8])
        .width(Length::Fill)
        .style(move |_, _| text_input::Style {
            background: Background::Color(palette.bg_input),
            border: Border {
                width: 1.0,
                color: palette.border,
                radius: 6.0.into(),
            },
            icon: palette.fg_muted,
            placeholder: palette.placeholder,
            value: palette.fg,
            selection: palette.selection_bg,
        });
        let meta_bar = container(
            row![icons::icon(icons::TAG, 13.0, palette.fg_muted), tags_input,]
                .spacing(8)
                .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([8, 16])
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.bg)),
            ..container::Style::default()
        });

        let editor_ctx_items = vec![
            ContextMenuItem {
                label: "Copy".to_string(),
                icon: Some(icons::COPY),
                danger: false,
                divider_before: false,
                action: Box::new(Message::NotesEditorCopy),
            },
            ContextMenuItem {
                label: "Cut".to_string(),
                icon: Some(icons::PENCIL),
                danger: false,
                divider_before: false,
                action: Box::new(Message::NotesEditorCut),
            },
            ContextMenuItem {
                label: "Paste".to_string(),
                icon: Some(icons::DOWNLOAD),
                danger: false,
                divider_before: false,
                action: Box::new(Message::NotesEditorPaste),
            },
            ContextMenuItem {
                label: "Select All".to_string(),
                icon: Some(icons::FILE_TEXT),
                danger: false,
                divider_before: false,
                action: Box::new(Message::NotesEditorSelectAll),
            },
            ContextMenuItem {
                label: "Copy Full Note".to_string(),
                icon: Some(icons::COPY),
                danger: false,
                divider_before: true,
                action: Box::new(Message::NotesCopyContent),
            },
            ContextMenuItem {
                label: "Save Note".to_string(),
                icon: Some(icons::CHECK),
                danger: false,
                divider_before: false,
                action: Box::new(Message::NotesSave),
            },
        ];

        let editor_padding = Padding {
            top: 16.0,
            right: 20.0,
            bottom: 16.0,
            left: 20.0,
        };
        let raw_editor = text_editor(&app.notes_ui.editor)
            .placeholder("Write Markdown notes here…")
            .on_action(Message::NotesEditorAction)
            .font(Font::MONOSPACE)
            .size(13.5)
            .padding(editor_padding)
            .height(Length::Fill)
            .style(notes_editor_style(palette));
        let editor_widget: Element<'a, Message> = mouse_area(
            container(DragAutoScrollEditor {
                child: raw_editor.into(),
                padding: editor_padding,
                on_autoscroll: |lines, drag_point| Message::NotesEditorDragAutoScroll {
                    lines,
                    drag_point,
                },
            })
            .width(Length::Fill)
            .height(Length::Fill),
        )
        .on_right_press(Message::OpenContextMenu(editor_ctx_items))
        .into();

        let preview_content: Element<'a, Message> = if app.notes_ui.preview_items.is_empty() {
            container(
                text("Markdown preview will appear here.")
                    .size(13.5)
                    .color(palette.fg_muted),
            )
            .padding(24)
            .into()
        } else {
            let md = markdown::view(
                &app.notes_ui.preview_items,
                markdown::Settings::with_text_size(14, app.theme()),
            )
            .map(Message::NotesLinkClicked);
            modern_scrollable(container(md).padding([18, 24]).width(Length::Fill), palette)
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        };

        let body: Element<'a, Message> = match app.notes_ui.view_mode {
            NotesViewMode::Edit => editor_widget,
            NotesViewMode::Preview => preview_content,
            NotesViewMode::Split => row![
                container(editor_widget).width(Length::FillPortion(1)),
                v_divider(palette.border),
                container(preview_content).width(Length::FillPortion(1)),
            ]
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
        };

        column![
            top_bar,
            h_divider(palette.border),
            meta_bar,
            h_divider(palette.border),
            container(body)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(palette.bg)),
                    ..container::Style::default()
                }),
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    };

    row![master_pane, v_divider(palette.border), detail_pane]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

const DRAG_AUTOSCROLL_EDGE_PX: f32 = 10.0;
const DRAG_AUTOSCROLL_INTERVAL: Duration = Duration::from_millis(35);

pub(crate) fn compute_drag_autoscroll(
    bounds: Rectangle,
    padding: Padding,
    cursor_pos: Point,
) -> Option<(i32, Point)> {
    let text_w = (bounds.width - padding.left - padding.right).max(1.0);
    let text_h = (bounds.height - padding.top - padding.bottom).max(4.0);
    let local_x = (cursor_pos.x - (bounds.x + padding.left)).clamp(0.0, text_w);
    let top_edge = bounds.y + padding.top + DRAG_AUTOSCROLL_EDGE_PX;
    let bottom_edge = bounds.y + bounds.height - padding.bottom - DRAG_AUTOSCROLL_EDGE_PX;

    if cursor_pos.y < top_edge {
        let overshoot = top_edge - cursor_pos.y;
        let lines = -((1 + (overshoot / 32.0).floor() as i32).clamp(1, 5));
        Some((lines, Point::new(local_x, 2.0)))
    } else if cursor_pos.y > bottom_edge {
        let overshoot = cursor_pos.y - bottom_edge;
        let lines = (1 + (overshoot / 32.0).floor() as i32).clamp(1, 5);
        Some((lines, Point::new(local_x, (text_h - 2.0).max(2.0))))
    } else {
        None
    }
}

#[derive(Default)]
struct DragScrollState {
    dragging: bool,
    last_scroll: Option<Instant>,
}

struct DragAutoScrollEditor<'a, Message> {
    child: Element<'a, Message>,
    padding: Padding,
    on_autoscroll: fn(i32, Point) -> Message,
}

impl<'a, Message: 'a> Widget<Message, iced::Theme, iced::Renderer>
    for DragAutoScrollEditor<'a, Message>
{
    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<DragScrollState>()
    }

    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(DragScrollState::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.child)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.child));
    }

    fn size(&self) -> Size<Length> {
        self.child.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.child.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.child
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.child.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        self.child
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        self.child.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );

        let state = tree.state.downcast_mut::<DragScrollState>();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if cursor.is_over(bounds) {
                    state.dragging = true;
                    state.last_scroll = None;
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Window(window::Event::Unfocused) => {
                state.dragging = false;
                state.last_scroll = None;
            }
            _ => {}
        }

        if !state.dragging {
            return;
        }
        let Some(pos) = cursor.position() else {
            return;
        };

        if let Some((lines, drag_point)) = compute_drag_autoscroll(bounds, self.padding, pos) {
            match event {
                Event::Window(window::Event::RedrawRequested(now)) => {
                    let due = state.last_scroll.is_none_or(|t| {
                        now.saturating_duration_since(t) >= DRAG_AUTOSCROLL_INTERVAL
                    });
                    if due {
                        shell.publish((self.on_autoscroll)(lines, drag_point));
                        state.last_scroll = Some(*now);
                    }
                    shell.request_redraw_at(*now + DRAG_AUTOSCROLL_INTERVAL);
                }
                Event::Mouse(mouse::Event::CursorMoved { .. }) if state.last_scroll.is_none() => {
                    shell.publish((self.on_autoscroll)(lines, drag_point));
                    state.last_scroll = Some(Instant::now());
                    shell.request_redraw();
                }
                _ => {}
            }
        } else if matches!(event, Event::Mouse(mouse::Event::CursorMoved { .. })) {
            state.last_scroll = None;
            if !cursor.is_over(bounds) {
                let text_w = (bounds.width - self.padding.left - self.padding.right).max(1.0);
                let text_h = (bounds.height - self.padding.top - self.padding.bottom).max(4.0);
                let clamped = Point::new(
                    (pos.x - (bounds.x + self.padding.left)).clamp(0.0, text_w),
                    (pos.y - (bounds.y + self.padding.top)).clamp(0.0, text_h),
                );
                shell.publish((self.on_autoscroll)(0, clamped));
            }
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.child.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.child.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<DragAutoScrollEditor<'a, Message>> for Element<'a, Message> {
    fn from(widget: DragAutoScrollEditor<'a, Message>) -> Self {
        Self::new(widget)
    }
}

fn notes_editor_style(
    palette: Palette,
) -> impl Fn(&iced::Theme, text_editor::Status) -> text_editor::Style {
    move |_, _| text_editor::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border::default(),
        placeholder: palette.placeholder,
        value: palette.fg,
        selection: palette.selection_bg,
    }
}

fn tag_chip<'a>(
    label: impl Into<String>,
    active: bool,
    palette: Palette,
    on_press: Message,
) -> Element<'a, Message> {
    let text_str: String = label.into();
    let fg = if active {
        Color::WHITE
    } else {
        palette.fg_muted
    };
    button(
        text(text_str)
            .size(11.5)
            .font(FONT_MEDIUM)
            .color(fg)
            .wrapping(text::Wrapping::None),
    )
    .padding([3, 9])
    .on_press(on_press)
    .style(move |_, status| button::Style {
        background: Some(Background::Color(if active {
            palette.primary_blue
        } else if matches!(status, button::Status::Hovered) {
            palette.hover
        } else {
            palette.bg_input
        })),
        border: Border {
            radius: 12.0.into(),
            ..Border::default()
        },
        ..button::Style::default()
    })
    .into()
}

const NOTE_CARD_TITLE_MAX_UNITS: usize = 54;
const NOTE_CARD_PREVIEW_MAX_UNITS: usize = 66;

fn format_note_title(title: &str) -> String {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        "Untitled note".to_string()
    } else {
        truncate_visual_width(trimmed, NOTE_CARD_TITLE_MAX_UNITS)
    }
}

fn format_note_preview(content: &str) -> String {
    let cleaned: String = content
        .chars()
        .map(|c| match c {
            '#' | '*' | '`' | '>' | '\n' | '\r' => ' ',
            other => other,
        })
        .collect();
    let trimmed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if trimmed.is_empty() {
        "Empty note".to_string()
    } else {
        truncate_visual_width(&trimmed, NOTE_CARD_PREVIEW_MAX_UNITS)
    }
}

fn format_short_date(raw: &str) -> String {
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(raw) {
        dt.with_timezone(&chrono::Local)
            .format("%b %d, %Y")
            .to_string()
    } else if raw.len() >= 10 {
        raw[..10].to_string()
    } else {
        raw.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::char_visual_units;

    #[test]
    fn note_card_title_and_preview_truncate_cleanly_for_320px_card() {
        assert_eq!(format_note_title(""), "Untitled note");
        assert_eq!(format_note_title("   "), "Untitled note");
        assert_eq!(format_note_title("Mikrotik Client"), "Mikrotik Client");

        let long_caps_title = format_note_title("CLEAN MALWARE PANTINUGROHO PRODUCTION SERVER");
        assert!(long_caps_title.ends_with('…'));
        let caps_units: usize = long_caps_title.chars().map(char_visual_units).sum();
        assert!(caps_units <= NOTE_CARD_TITLE_MAX_UNITS);

        assert_eq!(format_note_preview(""), "Empty note");
        assert_eq!(format_note_preview("###   \n***"), "Empty note");

        let samples = [
            "103.180.196.68:2277 AAK-Server serversiakad @@KmZ9911223344",
            "## Development :\n`MONGODB_HOST = 103.180.196.244` MONGODB_PORT=27017",
            "Act as a Senior Full-Stack Software Quality Assurance Engineer reviewing code",
        ];
        for sample in samples {
            let preview = format_note_preview(sample);
            assert!(preview.ends_with('…'), "expected ellipsis in {preview:?}");
            assert!(!preview.contains('#') && !preview.contains('`') && !preview.contains('\n'));
            assert!(
                preview.chars().count() <= 42,
                "preview too long ({} chars): {preview:?}",
                preview.chars().count()
            );
            let units: usize = preview.chars().map(char_visual_units).sum();
            assert!(
                units <= NOTE_CARD_PREVIEW_MAX_UNITS,
                "preview visual units {units} exceeded budget: {preview:?}"
            );
        }
    }

    #[test]
    fn notes_editor_style_is_borderless_and_transparent_in_all_states() {
        use iced::widget::text_editor::Status;
        use iced::Theme;

        for palette in [Palette::dark(), Palette::light()] {
            let style_fn = notes_editor_style(palette);
            for status in [
                Status::Active,
                Status::Hovered,
                Status::Focused { is_hovered: false },
                Status::Focused { is_hovered: true },
                Status::Disabled,
            ] {
                let style = style_fn(&Theme::Dark, status);
                assert_eq!(style.background, Background::Color(Color::TRANSPARENT));
                assert_eq!(style.border.width, 0.0);
                assert_eq!(style.border.color, Color::TRANSPARENT);
                assert_eq!(style.value, palette.fg);
            }
        }
    }

    #[test]
    fn drag_autoscroll_computes_upward_and_downward_lines_and_clamped_point() {
        let bounds = Rectangle::new(Point::new(100.0, 100.0), Size::new(500.0, 300.0));
        let padding = Padding {
            top: 16.0,
            right: 20.0,
            bottom: 16.0,
            left: 20.0,
        };

        // Inside safe middle area -> no auto-scroll
        assert_eq!(
            compute_drag_autoscroll(bounds, padding, Point::new(250.0, 220.0)),
            None
        );

        // Above top edge -> negative scroll lines and clamped top point
        let (up_near, up_pt) =
            compute_drag_autoscroll(bounds, padding, Point::new(80.0, 60.0)).expect("up scroll");
        assert!(up_near < 0);
        assert_eq!(up_pt, Point::new(0.0, 2.0));

        // Farther above top edge -> faster negative scroll capped at -5
        let (up_far, _) =
            compute_drag_autoscroll(bounds, padding, Point::new(700.0, -80.0)).expect("fast up");
        assert!(up_far < up_near);
        assert_eq!(up_far, -5);

        // Below bottom edge -> positive scroll lines and clamped bottom point
        let (down_lines, down_pt) =
            compute_drag_autoscroll(bounds, padding, Point::new(700.0, 450.0))
                .expect("down scroll");
        assert!(down_lines > 0 && down_lines <= 5);
        assert_eq!(down_pt.x, 460.0);
        assert_eq!(down_pt.y, 266.0);
    }
}
