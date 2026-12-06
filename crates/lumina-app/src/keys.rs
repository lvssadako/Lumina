//! Keyboard shortcuts.
//!
//! Every button in the window has a key that does the same, so the application
//! can be used without a mouse. This module only decides what a key press
//! *means*; what happens is up to [`App`](crate::app::App). `Command` below is
//! the platform's usual modifier: Ctrl on Windows and Linux, ⌘ on macOS.

use iced::keyboard::{Key, Modifiers, key::Named};

/// Which way to move in a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Previous,
    Next,
}

/// Something the keyboard can ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shortcut {
    /// The back button.
    Back,
    /// The forward button.
    Forward,
    /// Open Home.
    Home,
    /// Open Settings.
    Settings,
    /// Open the server in this place of the rail, counting from zero.
    Server(usize),
    /// Open the server before or after the current one, going round.
    AdjacentServer(Step),
    /// Open the channel before or after the current one, going round.
    AdjacentChannel(Step),
    /// Switch to the theme before or after the current one, going round.
    Theme(Step),
    /// Move the keyboard focus to the next or previous text field.
    Focus(Step),
}

/// What the key `key`, pressed with `modifiers`, asks for, if anything.
///
/// | Keys | Does |
/// | --- | --- |
/// | Alt+←, Alt+→, Command+[, Command+] | back, forward |
/// | Command+0 | Home |
/// | Command+1 to 9 | the first to ninth server |
/// | Command+Alt+↑, Command+Alt+↓ | the previous, next server |
/// | Alt+↑, Alt+↓ | the previous, next channel |
/// | Command+, | Settings |
/// | Command+T, Command+Shift+T | the next, previous theme |
/// | Tab, Shift+Tab | the next, previous text field |
pub(crate) fn shortcut(key: &Key, modifiers: Modifiers) -> Option<Shortcut> {
    let command = modifiers.command();
    let alt = modifiers.alt();
    let shift = modifiers.shift();

    match key.as_ref() {
        // Both pairs are what browsers use, on the systems that use them.
        Key::Named(Named::ArrowLeft) if alt && !command => Some(Shortcut::Back),
        Key::Named(Named::ArrowRight) if alt && !command => Some(Shortcut::Forward),
        Key::Named(Named::ArrowUp) if command && alt => {
            Some(Shortcut::AdjacentServer(Step::Previous))
        }
        Key::Named(Named::ArrowDown) if command && alt => {
            Some(Shortcut::AdjacentServer(Step::Next))
        }
        Key::Named(Named::ArrowUp) if alt && !command => {
            Some(Shortcut::AdjacentChannel(Step::Previous))
        }
        Key::Named(Named::ArrowDown) if alt && !command => {
            Some(Shortcut::AdjacentChannel(Step::Next))
        }
        Key::Named(Named::Tab) if !command && !alt => Some(Shortcut::Focus(if shift {
            Step::Previous
        } else {
            Step::Next
        })),
        Key::Character(text) if command && !alt => match text {
            "[" => Some(Shortcut::Back),
            "]" => Some(Shortcut::Forward),
            "," => Some(Shortcut::Settings),
            "0" => Some(Shortcut::Home),
            "t" | "T" => Some(Shortcut::Theme(if shift {
                Step::Previous
            } else {
                Step::Next
            })),
            digit => digit
                .parse::<usize>()
                .ok()
                .filter(|n| (1..=9).contains(n) && digit.len() == 1)
                .map(|n| Shortcut::Server(n - 1)),
        },
        _ => None,
    }
}

/// How the platform's command key is written, for the list of shortcuts.
pub(crate) const fn command_key() -> &'static str {
    if cfg!(target_os = "macos") {
        "⌘"
    } else {
        "Ctrl+"
    }
}

/// The shortcuts as `(keys, what it does)` rows, for Settings.
pub(crate) fn help() -> Vec<(String, &'static str)> {
    let command = command_key();
    vec![
        ("Alt+← / Alt+→".to_owned(), "Back / forward"),
        (format!("{command}1 … {command}9"), "Open a server"),
        (
            format!("{command}Alt+↑ / {command}Alt+↓"),
            "Previous / next server",
        ),
        ("Alt+↑ / Alt+↓".to_owned(), "Previous / next channel"),
        (format!("{command}0"), "Home"),
        (format!("{command},"), "Settings"),
        (
            format!("{command}T / {command}Shift+T"),
            "Next / previous theme",
        ),
        ("Tab / Shift+Tab".to_owned(), "Move between text fields"),
    ]
}

#[cfg(test)]
mod tests {
    use iced::keyboard::Modifiers;

    use super::*;

    fn character(text: &str) -> Key {
        Key::Character(text.into())
    }

    fn named(key: Named) -> Key {
        Key::Named(key)
    }

    const NONE: Modifiers = Modifiers::empty();
    const CMD: Modifiers = Modifiers::COMMAND;
    const ALT: Modifiers = Modifiers::ALT;
    const SHIFT: Modifiers = Modifiers::SHIFT;

    #[test]
    fn navigation_keys() {
        assert_eq!(
            shortcut(&named(Named::ArrowLeft), ALT),
            Some(Shortcut::Back)
        );
        assert_eq!(
            shortcut(&named(Named::ArrowRight), ALT),
            Some(Shortcut::Forward)
        );
        assert_eq!(shortcut(&character("["), CMD), Some(Shortcut::Back));
        assert_eq!(shortcut(&character("]"), CMD), Some(Shortcut::Forward));
        assert_eq!(shortcut(&character(","), CMD), Some(Shortcut::Settings));
        assert_eq!(shortcut(&character("0"), CMD), Some(Shortcut::Home));
        assert_eq!(
            shortcut(&named(Named::ArrowUp), CMD | ALT),
            Some(Shortcut::AdjacentServer(Step::Previous))
        );
        assert_eq!(
            shortcut(&named(Named::ArrowDown), CMD | ALT),
            Some(Shortcut::AdjacentServer(Step::Next))
        );
        assert_eq!(
            shortcut(&named(Named::ArrowUp), ALT),
            Some(Shortcut::AdjacentChannel(Step::Previous))
        );
        assert_eq!(
            shortcut(&named(Named::ArrowDown), ALT),
            Some(Shortcut::AdjacentChannel(Step::Next))
        );
    }

    #[test]
    fn digits_open_the_first_nine_servers() {
        for n in 1..=9 {
            assert_eq!(
                shortcut(&character(&n.to_string()), CMD),
                Some(Shortcut::Server(n - 1)),
                "{n}"
            );
        }
        // Not ten, not a number with more digits, not other text.
        for text in ["10", "00", "01", "a", "٣", ""] {
            assert_eq!(shortcut(&character(text), CMD), None, "{text:?}");
        }
    }

    #[test]
    fn themes_and_focus() {
        assert_eq!(
            shortcut(&character("t"), CMD),
            Some(Shortcut::Theme(Step::Next))
        );
        // With Shift the same key arrives as a capital letter.
        assert_eq!(
            shortcut(&character("T"), CMD | SHIFT),
            Some(Shortcut::Theme(Step::Previous))
        );
        assert_eq!(
            shortcut(&named(Named::Tab), NONE),
            Some(Shortcut::Focus(Step::Next))
        );
        assert_eq!(
            shortcut(&named(Named::Tab), SHIFT),
            Some(Shortcut::Focus(Step::Previous))
        );
    }

    #[test]
    fn keys_that_are_not_shortcuts_are_left_alone() {
        // Typing is not a shortcut, with or without Shift.
        for key in ["a", "1", "t", "[", ","] {
            assert_eq!(shortcut(&character(key), NONE), None, "{key}");
            assert_eq!(shortcut(&character(key), SHIFT), None, "{key}");
        }
        // Plain arrows move the caret or scroll; Alt alone is not Command.
        assert_eq!(shortcut(&named(Named::ArrowLeft), NONE), None);
        assert_eq!(shortcut(&named(Named::ArrowUp), CMD), None);
        assert_eq!(shortcut(&named(Named::ArrowUp), NONE), None);
        assert_eq!(shortcut(&named(Named::ArrowDown), SHIFT), None);
        assert_eq!(shortcut(&named(Named::Enter), NONE), None);
        assert_eq!(shortcut(&named(Named::Escape), NONE), None);
        // Command+Alt+letter is for other things, like system shortcuts.
        assert_eq!(shortcut(&character("t"), CMD | ALT), None);
        assert_eq!(shortcut(&character("1"), CMD | ALT), None);
        // Alt+Tab belongs to the window manager.
        assert_eq!(shortcut(&named(Named::Tab), ALT), None);
        assert_eq!(shortcut(&named(Named::Tab), CMD), None);
        // Alt+Command+arrows are server keys, not back and forward.
        assert_eq!(shortcut(&named(Named::ArrowLeft), CMD | ALT), None);
    }

    #[test]
    fn every_shortcut_is_listed_in_the_help() {
        let help = help();
        assert_eq!(help.len(), 8);
        let all = help
            .iter()
            .map(|(keys, what)| format!("{keys} {what}"))
            .collect::<Vec<_>>()
            .join("\n");
        for needle in [
            "Back",
            "Open a server",
            "channel",
            "Home",
            "Settings",
            "theme",
            "Tab",
        ] {
            assert!(all.contains(needle), "{needle} is missing from {all}");
        }
        assert!(help.iter().all(|(keys, _)| !keys.is_empty()));
    }
}
