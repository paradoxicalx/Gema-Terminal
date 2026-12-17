//! Gema Terminal desktop entrypoint (Iced 0.14 + wgpu + alacritty_terminal).

mod icons;
mod input;
mod os_badge;
mod paths;
mod session_bridge;
mod session_logger;
mod state;
mod terminal_view;
mod theme;
mod views;

use iced::window;
use iced::Size;

use crate::state::GemaApp;

fn main() -> iced::Result {
    iced::application(GemaApp::new, GemaApp::update, GemaApp::view)
        .title(GemaApp::title)
        .subscription(GemaApp::subscription)
        .theme(GemaApp::theme)
        .settings(iced::Settings {
            default_text_size: iced::Pixels(14.0),
            ..iced::Settings::default()
        })
        .window(window::Settings {
            size: Size::new(1280.0, 820.0),
            min_size: Some(Size::new(760.0, 480.0)),
            decorations: cfg!(target_os = "macos"),
            ..window::Settings::default()
        })
        .run()
}
