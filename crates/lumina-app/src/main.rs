//! The `lumina` application.
//!
//! Lumina is a themeable desktop client for Discord. Today it opens a window
//! with the layout (server rail, navigation, user bar) over **made-up data**, and
//! lets you switch between the built-in themes and your own. Settings can sign
//! in with Discord's official APIs once the application is registered (see ADR
//! 0003), which swaps the made-up data for your name and your servers; channels
//! and messages are not available with that sign-in.

mod account;
mod app;
mod blocking;
mod body;
mod compose;
mod import;
mod keep;
mod keys;
mod live;
mod look;
mod markdown;
mod os_store;
mod own_account;
mod paths;
mod pictures;
mod plugin_run;
mod plugins;
mod preview;
mod session;
mod settings;
mod shell;
#[cfg(test)]
mod test_util;
mod themes;
mod view;
mod watch;
mod when;

use iced::{Size, window};
use tracing_subscriber::EnvFilter;

use app::App;

fn main() -> iced::Result {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        "{} is starting on made-up preview data; sign in from Settings",
        lumina_core::APP_NAME
    );

    iced::application(App::boot, App::update, view::view)
        .title("Lumina")
        .subscription(App::subscription)
        .theme(|app: &App| app.look().theme())
        .style(|app: &App, _theme| app.look().window_style())
        .window(window::Settings {
            size: Size::new(1100.0, 720.0),
            min_size: Some(Size::new(760.0, 480.0)),
            ..window::Settings::default()
        })
        .run()
}
