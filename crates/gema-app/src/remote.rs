//! Remote-desktop (VNC) tab input mapping and framebuffer canvas.
//!
//! Pure mapping helpers (iced events -> RFB keysyms/pointer state) live at the
//! top so they can be unit-tested; the `canvas::Program` at the bottom wires
//! them to the UI. Nothing here logs keystrokes or pixels.

use std::collections::HashMap;

use gema_remote::RemoteInput;
use iced::advanced::image::Handle;
use iced::keyboard::{self, key::Named, Key};
use iced::mouse;
use iced::widget::canvas::{self, Action, Frame, Geometry, Program};
use iced::{Color, Event, Point, Rectangle, Renderer, Size, Theme};

use crate::state::Message;

const BUTTON_LEFT: u8 = 1;
const BUTTON_MIDDLE: u8 = 2;
const BUTTON_RIGHT: u8 = 4;
const WHEEL_UP: u8 = 8;
const WHEEL_DOWN: u8 = 16;
const WHEEL_LEFT: u8 = 32;
const WHEEL_RIGHT: u8 = 64;

/// X11 keysym for a logical character, or `None` for control characters.
pub fn keysym_for_char(c: char) -> Option<u32> {
    let cp = c as u32;
    match cp {
        0x20..=0x7e | 0xa0..=0xff => Some(cp),
        0x00..=0x1f | 0x7f..=0x9f => None,
        _ => Some(0x0100_0000 + cp),
    }
}

fn keysym_for_named(named: Named) -> Option<u32> {
    use Named::*;
    Some(match named {
        Backspace => 0xff08,
        Tab => 0xff09,
        Enter => 0xff0d,
        Escape => 0xff1b,
        Delete => 0xffff,
        Home => 0xff50,
        ArrowLeft => 0xff51,
        ArrowUp => 0xff52,
        ArrowRight => 0xff53,
        ArrowDown => 0xff54,
        PageUp => 0xff55,
        PageDown => 0xff56,
        End => 0xff57,
        Insert => 0xff63,
        ContextMenu => 0xff67,
        NumLock => 0xff7f,
        Space => 0x20,
        F1 => 0xffbe,
        F2 => 0xffbf,
        F3 => 0xffc0,
        F4 => 0xffc1,
        F5 => 0xffc2,
        F6 => 0xffc3,
        F7 => 0xffc4,
        F8 => 0xffc5,
        F9 => 0xffc6,
        F10 => 0xffc7,
        F11 => 0xffc8,
        F12 => 0xffc9,
        Shift => 0xffe1,
        Control => 0xffe3,
        CapsLock => 0xffe5,
        Alt => 0xffe9,
        AltGraph => 0xfe03,
        Super | Meta => 0xffeb,
        _ => return None,
    })
}

/// Picks the keysym to send for a key press. The modified key (shift/layout
/// applied, Ctrl excluded) wins so `Shift+a` sends `A`; `text` is the fallback.
pub fn keysym_for_press(key: &Key, modified_key: &Key, text: Option<&str>) -> Option<u32> {
    for k in [modified_key, key] {
        match k {
            Key::Named(named) => {
                if let Some(sym) = keysym_for_named(*named) {
                    return Some(sym);
                }
            }
            Key::Character(s) => {
                if let Some(sym) = s.chars().next().and_then(keysym_for_char) {
                    return Some(sym);
                }
            }
            Key::Unidentified => {}
        }
    }
    text.and_then(|t| t.chars().next())
        .and_then(keysym_for_char)
}

/// Remembers which keysym each physical key sent on press so the matching
/// release is always delivered, even if Shift was let go first (no stuck keys).
#[derive(Debug, Default)]
pub struct KeyTracker {
    down: HashMap<keyboard::key::Physical, u32>,
}

impl KeyTracker {
    pub fn press(&mut self, physical: keyboard::key::Physical, keysym: u32) {
        self.down.insert(physical, keysym);
    }

    pub fn release(&mut self, physical: keyboard::key::Physical) -> Option<u32> {
        self.down.remove(&physical)
    }

    /// Keysyms still held; used to release everything when focus is lost.
    pub fn drain(&mut self) -> Vec<u32> {
        self.down.drain().map(|(_, sym)| sym).collect()
    }
}

/// Side of one image tile. iced uploads images over 2 MiB in the background and
/// draws nothing meanwhile, so one big image per update makes the desktop
/// flicker. A 512x512 tile is 1 MiB: it is uploaded in the frame that draws it.
const TILE: u16 = 512;

/// The remote picture as small GPU images, so an update only uploads the tiles
/// it touched.
#[derive(Debug, Default)]
pub struct TiledImage {
    size: (u16, u16),
    tiles: Vec<Tile>,
}

#[derive(Debug)]
struct Tile {
    rect: gema_remote::Rect,
    handle: Option<Handle>,
    dirty: bool,
}

impl TiledImage {
    /// Marks the tiles under `changed` for upload; a new size starts over.
    pub fn mark(&mut self, size: (u16, u16), changed: gema_remote::Rect) {
        if self.size != size {
            self.size = size;
            self.tiles = (0..size.1)
                .step_by(TILE.into())
                .flat_map(|y| (0..size.0).step_by(TILE.into()).map(move |x| (x, y)))
                .map(|(x, y)| Tile {
                    rect: gema_remote::Rect {
                        x,
                        y,
                        width: TILE.min(size.0 - x),
                        height: TILE.min(size.1 - y),
                    },
                    handle: None,
                    dirty: true,
                })
                .collect();
        }
        let overlaps = |a: u16, a_len: u16, b: u16, b_len: u16| {
            u32::from(a) < u32::from(b) + u32::from(b_len)
                && u32::from(b) < u32::from(a) + u32::from(a_len)
        };
        for tile in &mut self.tiles {
            let r = tile.rect;
            tile.dirty |= overlaps(r.x, r.width, changed.x, changed.width)
                && overlaps(r.y, r.height, changed.y, changed.height);
        }
    }

    /// Rebuilds the marked tiles from the framebuffer.
    pub fn refresh(&mut self, framebuffer: &gema_remote::Framebuffer) {
        if self.size != (framebuffer.width(), framebuffer.height()) {
            return;
        }
        let stride = usize::from(self.size.0) * 4;
        for tile in self.tiles.iter_mut().filter(|t| t.dirty) {
            tile.dirty = false;
            let r = tile.rect;
            let row = usize::from(r.width) * 4;
            let mut pixels = Vec::with_capacity(row * usize::from(r.height));
            for y in r.y..r.y + r.height {
                let start = usize::from(y) * stride + usize::from(r.x) * 4;
                pixels.extend_from_slice(&framebuffer.rgba()[start..start + row]);
            }
            tile.handle = Some(Handle::from_rgba(r.width.into(), r.height.into(), pixels));
        }
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.tiles.iter().all(|t| t.handle.is_none())
    }

    /// Uploaded tiles with their position on the remote desktop. Cloning a
    /// handle does not copy pixels.
    pub fn parts(&self) -> Vec<(gema_remote::Rect, Handle)> {
        self.tiles
            .iter()
            .filter_map(|t| Some((t.rect, t.handle.clone()?)))
            .collect()
    }
}

/// Where a tile lands when the whole desktop is drawn at `target`. Both edges
/// are scaled from the desktop's origin so neighbours share them exactly.
fn tile_target(target: Rectangle, size: (u16, u16), tile: gema_remote::Rect) -> Rectangle {
    let x = |v: u32| target.x + target.width * v as f32 / f32::from(size.0);
    let y = |v: u32| target.y + target.height * v as f32 / f32::from(size.1);
    let (left, top) = (x(tile.x.into()), y(tile.y.into()));
    Rectangle {
        x: left,
        y: top,
        width: x(u32::from(tile.x) + u32::from(tile.width)) - left,
        height: y(u32::from(tile.y) + u32::from(tile.height)) - top,
    }
}

/// The remote pointer, ready to be drawn at the local pointer's position.
#[derive(Clone)]
pub struct PointerImage {
    handle: Handle,
    size: Size,
    hotspot: Point,
}

impl PointerImage {
    pub fn new(shape: &gema_remote::CursorShape) -> Self {
        let (width, height) = (shape.width(), shape.height());
        let (hot_x, hot_y) = shape.hotspot();
        Self {
            handle: Handle::from_rgba(width.into(), height.into(), shape.rgba().to_vec()),
            size: Size::new(width.into(), height.into()),
            hotspot: Point::new(hot_x.into(), hot_y.into()),
        }
    }

    /// Where to draw it so that its hotspot is at `at`. It grows with the desktop
    /// but never shrinks with it, so it stays visible on a scaled-down desktop.
    fn target(&self, at: Point, desktop_scale: f32) -> Rectangle {
        let scale = desktop_scale.max(1.0);
        Rectangle {
            x: (at.x - self.hotspot.x * scale).round(),
            y: (at.y - self.hotspot.y * scale).round(),
            width: self.size.width * scale,
            height: self.size.height * scale,
        }
    }
}

/// Rectangle (in widget coordinates) where a `frame`-sized image is drawn,
/// scaled to fit `bounds` while preserving aspect ratio and centered.
pub fn fit_rect(bounds: Size, frame: (u16, u16)) -> Option<Rectangle> {
    let (fw, fh) = (f32::from(frame.0), f32::from(frame.1));
    if fw <= 0.0 || fh <= 0.0 || bounds.width <= 0.0 || bounds.height <= 0.0 {
        return None;
    }
    let scale = (bounds.width / fw).min(bounds.height / fh);
    let (w, h) = (fw * scale, fh * scale);
    Some(Rectangle {
        x: (bounds.width - w) / 2.0,
        y: (bounds.height - h) / 2.0,
        width: w,
        height: h,
    })
}

/// Maps a position inside the widget to remote pixel coordinates, clamping to
/// the framebuffer edges so drags that leave the image keep working.
pub fn map_to_remote(pos: Point, bounds: Size, frame: (u16, u16)) -> Option<(u16, u16)> {
    let rect = fit_rect(bounds, frame)?;
    let fx = ((pos.x - rect.x) / rect.width).clamp(0.0, 1.0);
    let fy = ((pos.y - rect.y) / rect.height).clamp(0.0, 1.0);
    let x = (fx * f32::from(frame.0)) as u16;
    let y = (fy * f32::from(frame.1)) as u16;
    Some((
        x.min(frame.0.saturating_sub(1)),
        y.min(frame.1.saturating_sub(1)),
    ))
}

fn button_bit(button: mouse::Button) -> u8 {
    match button {
        mouse::Button::Left => BUTTON_LEFT,
        mouse::Button::Middle => BUTTON_MIDDLE,
        mouse::Button::Right => BUTTON_RIGHT,
        _ => 0,
    }
}

/// Wheel notches become press+release pairs of the RFB wheel "buttons".
fn wheel_bits(delta: mouse::ScrollDelta) -> Vec<u8> {
    let (x, y) = match delta {
        mouse::ScrollDelta::Lines { x, y } => (x, y),
        mouse::ScrollDelta::Pixels { x, y } => (x / 40.0, y / 40.0),
    };
    let mut bits = Vec::new();
    let notches = |v: f32| (v.abs().round() as usize).clamp(usize::from(v != 0.0), 10);
    if y != 0.0 {
        let bit = if y > 0.0 { WHEEL_UP } else { WHEEL_DOWN };
        bits.extend(std::iter::repeat_n(bit, notches(y)));
    }
    if x != 0.0 {
        let bit = if x > 0.0 { WHEEL_RIGHT } else { WHEEL_LEFT };
        bits.extend(std::iter::repeat_n(bit, notches(x)));
    }
    bits
}

/// Per-widget interaction state.
#[derive(Debug)]
pub struct CanvasState {
    focused: bool,
    buttons: u8,
    last: (u16, u16),
    keys: KeyTracker,
    viewport: (u16, u16),
}

impl Default for CanvasState {
    fn default() -> Self {
        Self {
            focused: true,
            buttons: 0,
            last: (0, 0),
            keys: KeyTracker::default(),
            viewport: (0, 0),
        }
    }
}

/// Smallest and largest desktop size requested when fitting to the window.
const MIN_FIT: f32 = 64.0;
const MAX_FIT: f32 = 8192.0;

/// The remote desktop size matching a canvas area, or `None` when the area is
/// too small to be a real window (e.g. while the tab is being laid out).
pub fn viewport_for_remote(size: Size) -> Option<(u16, u16)> {
    if size.width < MIN_FIT || size.height < MIN_FIT {
        return None;
    }
    Some((
        size.width.round().min(MAX_FIT) as u16,
        size.height.round().min(MAX_FIT) as u16,
    ))
}

/// Draws the remote framebuffer and turns iced events into [`RemoteInput`]s.
pub struct RemoteCanvas {
    pub tab_id: u64,
    pub image: Vec<(gema_remote::Rect, Handle)>,
    pub size: (u16, u16),
    /// Drawn instead of the system pointer. `None` when the server paints the
    /// pointer into the picture itself, or hides it.
    pub pointer: Option<PointerImage>,
    /// False while a dialog or another input has the keyboard.
    pub keyboard_enabled: bool,
}

impl RemoteCanvas {
    fn publish(&self, inputs: Vec<RemoteInput>) -> Option<Action<Message>> {
        if inputs.is_empty() {
            return None;
        }
        Some(Action::publish(Message::RemoteInput(self.tab_id, inputs)).and_capture())
    }
}

impl Program<Message> for RemoteCanvas {
    type State = CanvasState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        let pointer = |state: &CanvasState| RemoteInput::Pointer {
            x: state.last.0,
            y: state.last.1,
            buttons: state.buttons,
        };
        match event {
            // Report the canvas size whenever it changes; the app decides
            // (after a short wait) whether to ask the server to follow it.
            Event::Window(iced::window::Event::RedrawRequested(_)) => {
                let size = viewport_for_remote(bounds.size())?;
                if size == state.viewport {
                    return None;
                }
                state.viewport = size;
                Some(Action::publish(Message::RemoteViewport(
                    self.tab_id,
                    size.0,
                    size.1,
                )))
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let pos = cursor.position_in(bounds)?;
                // Keep following the pointer while a button is held, even outside.
                let (x, y) = map_to_remote(pos, bounds.size(), self.size)?;
                if (x, y) == state.last {
                    // Same remote pixel, but our own pointer still moves.
                    return self.pointer.as_ref().map(|_| Action::request_redraw());
                }
                state.last = (x, y);
                self.publish(vec![pointer(state)])
            }
            Event::Mouse(mouse::Event::ButtonPressed(button)) => {
                let Some(pos) = cursor.position_in(bounds) else {
                    // Click elsewhere in the app: stop capturing the keyboard and
                    // release anything still held so no key stays stuck remotely.
                    state.focused = false;
                    let released = state
                        .keys
                        .drain()
                        .into_iter()
                        .map(|keysym| RemoteInput::Key {
                            keysym,
                            down: false,
                        })
                        .collect();
                    return self.publish(released);
                };
                state.focused = true;
                if let Some(p) = map_to_remote(pos, bounds.size(), self.size) {
                    state.last = p;
                }
                state.buttons |= button_bit(*button);
                self.publish(vec![pointer(state)])
            }
            Event::Mouse(mouse::Event::ButtonReleased(button)) => {
                let bit = button_bit(*button);
                if bit == 0 || state.buttons & bit == 0 {
                    return None;
                }
                state.buttons &= !bit;
                self.publish(vec![pointer(state)])
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                cursor.position_in(bounds)?;
                let mut out = Vec::new();
                for bit in wheel_bits(*delta) {
                    out.push(RemoteInput::Pointer {
                        x: state.last.0,
                        y: state.last.1,
                        buttons: state.buttons | bit,
                    });
                    out.push(pointer(state));
                }
                self.publish(out)
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modified_key,
                physical_key,
                text,
                ..
            }) if state.focused && self.keyboard_enabled => {
                let keysym = keysym_for_press(key, modified_key, text.as_deref())?;
                state.keys.press(*physical_key, keysym);
                self.publish(vec![RemoteInput::Key { keysym, down: true }])
            }
            Event::Keyboard(keyboard::Event::KeyReleased { physical_key, .. }) => {
                // Releases are always forwarded, so focus changes never strand a key.
                let keysym = state.keys.release(*physical_key)?;
                self.publish(vec![RemoteInput::Key {
                    keysym,
                    down: false,
                }])
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        frame.fill_rectangle(
            Point::ORIGIN,
            bounds.size(),
            canvas::Fill::from(Color::from_rgb8(0x0b, 0x0d, 0x14)),
        );
        if let Some(target) = fit_rect(bounds.size(), self.size) {
            for (tile, handle) in &self.image {
                frame.draw_image(tile_target(target, self.size, *tile), handle);
            }
            if let (Some(pointer), Some(at)) = (&self.pointer, cursor.position_in(bounds)) {
                let scale = target.width / f32::from(self.size.0);
                frame.draw_image(pointer.target(at, scale), &pointer.handle);
            }
        }
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        _state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if !cursor.is_over(bounds) {
            mouse::Interaction::default()
        } else if self.pointer.is_some() {
            mouse::Interaction::Hidden
        } else {
            mouse::Interaction::None
        }
    }
}

/// Remote Desktop tab: a slim status bar over the framebuffer canvas.
/// Largest clipboard text synced in either direction.
pub const MAX_CLIPBOARD_BYTES: usize = 256 * 1024;

/// Why local clipboard text was not sent to the remote machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardSkip {
    Empty,
    TooLarge,
    NotLatin1,
}

/// Cleans text that arrived from the remote machine before it reaches the
/// local clipboard. The remote side is untrusted, so escape sequences and other
/// control characters are removed (a later paste into a shell must not execute
/// anything); line endings are normalised to `\n`. Returns `None` when nothing
/// usable is left or the text is over the size cap.
pub fn sanitize_remote_clipboard(text: &str) -> Option<String> {
    if text.len() > MAX_CLIPBOARD_BYTES {
        return None;
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            }
            '\n' | '\t' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Checks that local clipboard text can travel as VNC "cut text", which is
/// Latin-1 only and size limited.
pub fn clipboard_for_remote(text: &str) -> Result<String, ClipboardSkip> {
    if text.is_empty() {
        return Err(ClipboardSkip::Empty);
    }
    if text.len() > MAX_CLIPBOARD_BYTES {
        return Err(ClipboardSkip::TooLarge);
    }
    if text.chars().any(|c| u32::from(c) > 0xff) {
        return Err(ClipboardSkip::NotLatin1);
    }
    Ok(text.to_string())
}

/// Control and Super keys: pressing one is the moment a copy or paste shortcut
/// begins, so the local clipboard is read and sent ahead of the key itself.
pub fn is_clipboard_modifier(keysym: u32) -> bool {
    matches!(keysym, 0xffe3 | 0xffe4 | 0xffeb | 0xffec)
}

pub fn view_remote_tab(
    app: &crate::state::GemaApp,
    palette: crate::theme::Palette,
    tab_id: u64,
) -> iced::Element<'_, Message> {
    use crate::state::RemoteStatus;
    use iced::widget::{button, canvas, column, container, row, space, text};
    use iced::{Alignment, Background, Border, Length};

    let Some(tab) = app.remote_tabs.iter().find(|t| t.id == tab_id) else {
        return space::horizontal().into();
    };

    let (status_text, status_color) = match &tab.status {
        RemoteStatus::Connecting => ("Connecting…".to_string(), palette.warn),
        RemoteStatus::Connected => ("Connected".to_string(), palette.ok),
        RemoteStatus::Failed(err) => (format!("Failed: {err}"), palette.danger),
        RemoteStatus::Disconnected => ("Disconnected".to_string(), palette.fg_muted),
    };
    let can_reconnect = tab.status.can_reconnect();
    let reconnect = button(text("Reconnect").size(12.5).color(palette.accent))
        .padding([4, 10])
        .on_press(Message::ReconnectRemote(tab_id))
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
    let sync_on = tab.clipboard_sync;
    let clipboard = button(
        text(if sync_on {
            "Clipboard: on"
        } else {
            "Clipboard: off"
        })
        .size(12.5)
        .color(if sync_on {
            palette.ok
        } else {
            palette.fg_muted
        }),
    )
    .padding([4, 10])
    .on_press(Message::RemoteClipboardSync(tab_id, !sync_on))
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
    let fit_on = tab.fit_to_window;
    let fit = button(
        text(if fit_on { "Fit: on" } else { "Fit: off" })
            .size(12.5)
            .color(if fit_on { palette.ok } else { palette.fg_muted }),
    )
    .padding([4, 10])
    .on_press(Message::RemoteFitToWindow(tab_id, !fit_on))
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
    let close_label = if can_reconnect { "Close" } else { "Disconnect" };
    let close = button(text(close_label).size(12.5).color(palette.danger))
        .padding([4, 10])
        .on_press(Message::CloseRemoteTab(tab_id))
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
        });
    let mut bar_row = row![
        text(format!("{} · {}", tab.title, tab.protocol.label()))
            .size(13.5)
            .color(palette.fg),
        text(status_text).size(12.5).color(status_color),
        space::horizontal(),
    ]
    .spacing(12)
    .align_y(Alignment::Center);
    if can_reconnect {
        bar_row = bar_row.push(reconnect);
    }
    let bar = container({
        let mut bar_row = bar_row;
        if tab.protocol.supports_fit_to_window() {
            bar_row = bar_row.push(fit);
        }
        if tab.protocol.supports_clipboard_sync() {
            bar_row = bar_row.push(clipboard);
        }
        bar_row.push(close)
    })
    .padding([6, 12])
    .width(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.bg_elev)),
        ..container::Style::default()
    });

    let size = (tab.framebuffer.width(), tab.framebuffer.height());
    let surface = canvas(RemoteCanvas {
        tab_id,
        image: tab.image.parts(),
        size,
        // An ended session shows its last picture under the normal pointer.
        pointer: tab.pointer.clone().filter(|_| !can_reconnect),
        keyboard_enabled: app.remote_receives_keyboard(),
    })
    .width(Length::Fill)
    .height(Length::Fill);

    column![bar, surface].into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::keyboard::key::{NativeCode, Physical};

    fn painted(width: u16, height: u16) -> gema_remote::Framebuffer {
        let mut fb = gema_remote::Framebuffer::new();
        fb.apply(&gema_remote::RemoteEvent::Resize { width, height });
        fb
    }

    fn area(x: u16, y: u16, width: u16, height: u16) -> gema_remote::Rect {
        gema_remote::Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn big_desktops_are_split_into_images_iced_uploads_immediately() {
        let fb = painted(1920, 1080);
        let mut image = TiledImage::default();
        image.mark((1920, 1080), area(0, 0, 1920, 1080));
        image.refresh(&fb);
        let mut pixels = 0;
        for (_, handle) in image.parts() {
            let Handle::Rgba { pixels: data, .. } = handle else {
                panic!("expected raw pixels");
            };
            assert!(data.len() < 2 * 1024 * 1024, "uploaded late: would flicker");
            pixels += data.len();
        }
        assert_eq!(pixels, 1920 * 1080 * 4);
    }

    #[test]
    fn an_update_only_replaces_the_tiles_it_touches() {
        let mut fb = painted(1100, 600);
        let mut image = TiledImage::default();
        image.mark((1100, 600), area(0, 0, 1100, 600));
        image.refresh(&fb);
        let before = image.parts();
        assert_eq!(before.len(), 6);

        // Straddles the first two tiles of the top row.
        let changed = area(510, 5, 4, 1);
        fb.apply(&gema_remote::RemoteEvent::Frame {
            rect: changed,
            rgba: vec![9; 16],
        });
        image.mark((1100, 600), changed);
        image.refresh(&fb);
        let after = image.parts();
        let replaced: Vec<bool> = before
            .iter()
            .zip(&after)
            .map(|(a, b)| a.1.id() != b.1.id())
            .collect();
        assert_eq!(replaced, [true, true, false, false, false, false]);
        let Handle::Rgba { pixels, .. } = &after[1].1 else {
            panic!("expected raw pixels");
        };
        assert_eq!(
            pixels[5 * 512 * 4],
            9,
            "pixel (512, 5) opens row 5 of tile 2"
        );
    }

    #[test]
    fn the_pointer_image_puts_its_hotspot_where_the_mouse_is() {
        let shape = gema_remote::CursorShape::new((10, 20), (4, 8), vec![255; 800]).unwrap();
        let pointer = PointerImage::new(&shape);
        let at = Point::new(100.0, 50.0);
        let same = pointer.target(at, 1.0);
        assert_eq!((same.x, same.y), (96.0, 42.0));
        assert_eq!((same.width, same.height), (10.0, 20.0));
        let doubled = pointer.target(at, 2.0);
        assert_eq!((doubled.x, doubled.y, doubled.width), (92.0, 34.0, 20.0));
        // Shrinking the desktop must not make the pointer too small to see.
        assert_eq!(pointer.target(at, 0.4), same);
    }

    #[test]
    fn the_system_pointer_is_only_hidden_while_ours_is_drawn() {
        let shape = gema_remote::CursorShape::new((1, 1), (0, 0), vec![255; 4]).unwrap();
        let bounds = Rectangle::with_size(Size::new(100.0, 100.0));
        let inside = mouse::Cursor::Available(Point::new(50.0, 50.0));
        let outside = mouse::Cursor::Available(Point::new(150.0, 50.0));
        let mut canvas = RemoteCanvas {
            tab_id: 1,
            image: Vec::new(),
            size: (100, 100),
            pointer: Some(PointerImage::new(&shape)),
            keyboard_enabled: true,
        };
        let state = CanvasState::default();
        let shown = |c: &RemoteCanvas, at| c.mouse_interaction(&state, bounds, at);
        assert_eq!(shown(&canvas, inside), mouse::Interaction::Hidden);
        assert_ne!(shown(&canvas, outside), mouse::Interaction::Hidden);
        canvas.pointer = None;
        assert_ne!(shown(&canvas, inside), mouse::Interaction::Hidden);
    }

    #[test]
    fn neighbouring_tiles_share_their_edges() {
        let target = Rectangle {
            x: 3.3,
            y: 1.7,
            width: 1236.7,
            height: 741.3,
        };
        let left = tile_target(target, (1920, 1150), area(0, 0, 512, 512));
        let right = tile_target(target, (1920, 1150), area(512, 0, 512, 512));
        assert!((left.x + left.width - right.x).abs() < 0.001);
        let last = tile_target(target, (1920, 1150), area(1536, 1024, 384, 126));
        assert!((last.x + last.width - (target.x + target.width)).abs() < 0.01);
    }

    fn ch(s: &str) -> Key {
        Key::Character(s.into())
    }

    #[test]
    fn remote_clipboard_text_is_stripped_of_control_characters() {
        // ESC sequences and other controls must never reach a local shell paste.
        assert_eq!(
            sanitize_remote_clipboard("ls\x1b[31m -la\x07\x00").as_deref(),
            Some("ls[31m -la")
        );
        assert_eq!(
            sanitize_remote_clipboard("a\tb\r\nc\rd").as_deref(),
            Some("a\tb\nc\nd")
        );
        assert_eq!(sanitize_remote_clipboard("\x1b\x07"), None);
        assert_eq!(sanitize_remote_clipboard(""), None);
    }

    #[test]
    fn oversized_remote_clipboard_is_dropped() {
        let big = "x".repeat(MAX_CLIPBOARD_BYTES + 1);
        assert_eq!(sanitize_remote_clipboard(&big), None);
        let ok = "x".repeat(MAX_CLIPBOARD_BYTES);
        assert_eq!(
            sanitize_remote_clipboard(&ok).map(|s| s.len()),
            Some(MAX_CLIPBOARD_BYTES)
        );
    }

    #[test]
    fn local_clipboard_must_fit_the_vnc_cut_text_limits() {
        assert_eq!(clipboard_for_remote("héllo\n"), Ok("héllo\n".to_string()));
        assert_eq!(clipboard_for_remote(""), Err(ClipboardSkip::Empty));
        assert_eq!(
            clipboard_for_remote("日本語"),
            Err(ClipboardSkip::NotLatin1)
        );
        assert_eq!(
            clipboard_for_remote("price €5"),
            Err(ClipboardSkip::NotLatin1)
        );
        let big = "x".repeat(MAX_CLIPBOARD_BYTES + 1);
        assert_eq!(clipboard_for_remote(&big), Err(ClipboardSkip::TooLarge));
    }

    #[test]
    fn only_control_and_super_keys_trigger_a_local_clipboard_push() {
        assert!(is_clipboard_modifier(0xffe3)); // Control_L
        assert!(is_clipboard_modifier(0xffe4)); // Control_R
        assert!(is_clipboard_modifier(0xffeb)); // Super_L
        assert!(is_clipboard_modifier(0xffec)); // Super_R
        assert!(!is_clipboard_modifier(0xffe1)); // Shift_L
        assert!(!is_clipboard_modifier(0x63)); // 'c'
    }

    #[test]
    fn printable_chars_map_to_latin1_or_unicode_keysyms() {
        assert_eq!(keysym_for_char('a'), Some(0x61));
        assert_eq!(keysym_for_char('~'), Some(0x7e));
        assert_eq!(keysym_for_char('é'), Some(0xe9));
        assert_eq!(keysym_for_char('€'), Some(0x0100_20ac));
        assert_eq!(keysym_for_char('\n'), None);
        assert_eq!(keysym_for_char('\u{7f}'), None);
    }

    #[test]
    fn named_keys_map_to_x11_keysyms() {
        let sym = |n| keysym_for_press(&Key::Named(n), &Key::Named(n), None);
        assert_eq!(sym(Named::Enter), Some(0xff0d));
        assert_eq!(sym(Named::Backspace), Some(0xff08));
        assert_eq!(sym(Named::ArrowLeft), Some(0xff51));
        assert_eq!(sym(Named::F5), Some(0xffc2));
        assert_eq!(sym(Named::Control), Some(0xffe3));
        assert_eq!(sym(Named::Shift), Some(0xffe1));
        assert_eq!(sym(Named::Space), Some(0x20));
        assert_eq!(sym(Named::Super), Some(0xffeb));
    }

    #[test]
    fn shifted_character_uses_modified_key() {
        assert_eq!(keysym_for_press(&ch("a"), &ch("A"), Some("A")), Some(0x41));
        // Ctrl+a: iced reports no text; the modified key is still plain "a".
        assert_eq!(keysym_for_press(&ch("a"), &ch("a"), None), Some(0x61));
    }

    #[test]
    fn unknown_keys_without_text_send_nothing() {
        assert_eq!(
            keysym_for_press(&Key::Unidentified, &Key::Unidentified, None),
            None
        );
        assert_eq!(
            keysym_for_press(&Key::Unidentified, &Key::Unidentified, Some("ß")),
            Some(0xdf)
        );
    }

    #[test]
    fn tracker_releases_the_keysym_that_was_pressed() {
        let mut t = KeyTracker::default();
        let phys = Physical::Unidentified(NativeCode::Unidentified);
        t.press(phys, 0x41);
        assert_eq!(t.release(phys), Some(0x41));
        assert_eq!(t.release(phys), None);
        t.press(phys, 0x61);
        assert_eq!(t.drain(), vec![0x61]);
        assert!(t.drain().is_empty());
    }

    #[test]
    fn viewport_size_is_rounded_and_kept_inside_what_a_server_can_take() {
        assert_eq!(
            viewport_for_remote(Size::new(1279.6, 719.2)),
            Some((1280, 719))
        );
        assert_eq!(viewport_for_remote(Size::new(10.0, 10.0)), None);
        assert_eq!(viewport_for_remote(Size::new(0.0, 0.0)), None);
        assert_eq!(
            viewport_for_remote(Size::new(20000.0, 9000.0)),
            Some((8192, 8192))
        );
    }

    #[test]
    fn fit_rect_letterboxes_and_centers() {
        // 200x100 frame in a 400x400 widget: scale 2, 400x200 centered vertically.
        let r = fit_rect(Size::new(400.0, 400.0), (200, 100)).unwrap();
        assert_eq!((r.x, r.y, r.width, r.height), (0.0, 100.0, 400.0, 200.0));
        assert!(fit_rect(Size::new(0.0, 10.0), (10, 10)).is_none());
        assert!(fit_rect(Size::new(10.0, 10.0), (0, 10)).is_none());
    }

    #[test]
    fn pointer_maps_through_letterbox_and_clamps() {
        let bounds = Size::new(400.0, 400.0);
        // Centre of widget is centre of the 200x100 frame.
        assert_eq!(
            map_to_remote(Point::new(200.0, 200.0), bounds, (200, 100)),
            Some((100, 50))
        );
        // Above the letterboxed image clamps to the top edge.
        assert_eq!(
            map_to_remote(Point::new(0.0, 0.0), bounds, (200, 100)),
            Some((0, 0))
        );
        // Far bottom-right clamps to the last pixel.
        assert_eq!(
            map_to_remote(Point::new(999.0, 999.0), bounds, (200, 100)),
            Some((199, 99))
        );
    }

    #[test]
    fn wheel_maps_to_rfb_wheel_buttons() {
        let lines = |x, y| wheel_bits(mouse::ScrollDelta::Lines { x, y });
        assert_eq!(lines(0.0, 1.0), vec![WHEEL_UP]);
        assert_eq!(lines(0.0, -2.0), vec![WHEEL_DOWN, WHEEL_DOWN]);
        assert_eq!(lines(1.0, 0.0), vec![WHEEL_RIGHT]);
        assert_eq!(lines(-1.0, 0.0), vec![WHEEL_LEFT]);
        assert!(lines(0.0, 0.0).is_empty());
        // Tiny trackpad deltas still produce one notch; huge ones are capped.
        assert_eq!(lines(0.0, 0.1).len(), 1);
        assert_eq!(lines(0.0, 500.0).len(), 10);
    }

    #[test]
    fn button_bits_follow_rfb_layout() {
        assert_eq!(button_bit(mouse::Button::Left), 1);
        assert_eq!(button_bit(mouse::Button::Middle), 2);
        assert_eq!(button_bit(mouse::Button::Right), 4);
        assert_eq!(button_bit(mouse::Button::Back), 0);
    }
}
