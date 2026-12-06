//! The `lumina` application.
//!
//! Lumina is a themeable desktop client for Discord. Today it opens a window
//! with the layout (server rail, navigation, user bar) over **made-up data**, and
//! lets you switch between the built-in themes and your own. It cannot connect to
//! Discord yet: the layer that does that is not built (see ADR 0003).

mod app;
mod import;
mod keys;
mod look;
mod paths;
mod preview;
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
        "{} is starting; the Discord connection is not built yet",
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
