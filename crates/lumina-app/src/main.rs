//! Lumina desktop application entry point.
//!
//! The UI framework has not been chosen yet (see
//! `docs/adr/0001-ui-framework.md`), so for now this binary only sets up
//! logging and reports its version. The window, the theme engine wiring and
//! the Discord session will be added here, or in a dedicated UI crate, once the
//! framework decision is made.

use tracing_subscriber::EnvFilter;

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        "{} is not usable yet: the user interface has not been built",
        lumina_core::APP_NAME
    );
}
