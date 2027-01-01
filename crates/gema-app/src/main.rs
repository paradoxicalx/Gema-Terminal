//! Gema Terminal desktop entrypoint (Iced 0.14 + wgpu + alacritty_terminal).

// Without this Windows opens a console next to Gema. Debug builds keep it for logs.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod ai_files;
mod app_lock;
mod code_editor;
mod command_watch;
mod editor_commands;
mod fit_text;
mod fonts;
mod frames;
mod icons;
mod input;
mod open_tabs;
mod os_badge;
mod paths;
mod reconnect;
mod remote;
mod session_bridge;
mod session_logger;
mod sftp_editor;
mod shortcuts;
#[cfg(feature = "smoke-test")]
mod smoke;
mod snippet_batch;
mod state;
mod tab_strip;
mod terminal_font;
mod terminal_links;
mod terminal_view;
mod theme;
mod updates;
mod vault_backup;
mod views;

#[cfg(feature = "smoke-test")]
use crate::smoke::Smoke as App;
#[cfg(not(feature = "smoke-test"))]
use crate::state::GemaApp as App;

fn main() -> iced::Result {
    iced::daemon(App::new, App::update, App::view_window)
        .title(App::title_for_window)
        .subscription(App::subscription)
        .theme(App::theme_for_window)
        .settings(iced::Settings {
            id: Some(icons::APP_ID.to_string()),
            default_text_size: iced::Pixels(14.0),
            fonts: fonts::bundled(),
            ..iced::Settings::default()
        })
        .run()
}
