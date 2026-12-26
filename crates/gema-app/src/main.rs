//! Gema Terminal desktop entrypoint (Iced 0.14 + wgpu + alacritty_terminal).

mod ai_files;
mod fonts;
mod icons;
mod input;
mod os_badge;
mod paths;
mod remote;
mod session_bridge;
mod session_logger;
mod state;
mod terminal_view;
mod theme;
mod updates;
mod views;

use crate::state::GemaApp;

fn main() -> iced::Result {
    iced::daemon(GemaApp::new, GemaApp::update, GemaApp::view_window)
        .title(GemaApp::title_for_window)
        .subscription(GemaApp::subscription)
        .theme(GemaApp::theme_for_window)
        .settings(iced::Settings {
            id: Some(icons::APP_ID.to_string()),
            default_text_size: iced::Pixels(14.0),
            fonts: fonts::bundled(),
            ..iced::Settings::default()
        })
        .run()
}
