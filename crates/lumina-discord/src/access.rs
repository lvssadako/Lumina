//! The two ways Lumina can reach Discord, and the consent the riskier one
//! needs ([ADR 0003](../../../docs/adr/0003-discord-access-model.md)).
//!
//! Nothing here talks to Discord. It only says which kind of access is in
//! force, holds the text the user must read first, and records that they
//! accepted that text. Code that signs in as the user's own account has to be
//! handed a [`Consent`], which cannot be made except by accepting the current
//! [`NOTICE`] or by restoring a record of having done so.

use thiserror::Error;

/// Which version of [`NOTICE`] this build shows.
///
/// Raise it whenever the notice changes in meaning: every stored [`Consent`]
/// for an older version stops counting and the user is asked again.
pub const NOTICE_VERSION: u32 = 2;

/// How Lumina reaches Discord.
///
/// The default is [`Access::Official`]; nothing else is ever chosen for the
/// user.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Access {
    /// Only what Discord's documented `OAuth2` and bot APIs allow.
    #[default]
    Official,
    /// Signing in as the user's own account, the way Discord's own apps do.
    /// Outside what the official APIs are meant for: it needs a [`Consent`].
    Session,
}

impl Access {
    /// A short name for the window to show wherever the tier is visible.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Official => "Official APIs",
            Self::Session => "Your own account (session)",
        }
    }

    /// Whether this tier is only available after the user accepted the notice.
    #[must_use]
    pub fn needs_consent(self) -> bool {
        match self {
            Self::Official => false,
            Self::Session => true,
        }
    }

    /// Checks that this tier may be used, given the consent on record.
    ///
    /// # Errors
    ///
    /// [`ConsentError::Required`] for [`Access::Session`] without a consent.
    ///
    /// ```
    /// use lumina_discord::{Access, Consent, ConsentError};
    ///
    /// assert_eq!(Access::default().require(None), Ok(()));
    /// assert_eq!(Access::Session.require(None), Err(ConsentError::Required));
    /// assert_eq!(Access::Session.require(Some(&Consent::accept(1_700_000_000))), Ok(()));
    /// ```
    pub fn require(self, consent: Option<&Consent>) -> Result<(), ConsentError> {
        if self.needs_consent() && consent.is_none() {
            Err(ConsentError::Required)
        } else {
            Ok(())
        }
    }
}

/// Why the session tier may not be used.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum ConsentError {
    /// The user has not accepted the notice.
    #[error("the user has not accepted the notice for signing in with their own account")]
    Required,
    /// The record is for another version of the notice than this build shows.
    #[error("the accepted notice is version {stored}, this build shows version {current}")]
    Stale {
        /// The version in the record.
        stored: u32,
        /// The version this build shows.
        current: u32,
    },
}

/// The user's acceptance of the current [`NOTICE`].
///
/// A value of this type is the proof that the session tier may be used. It is
/// always for [`NOTICE_VERSION`]: [`Consent::accept`] is for the moment the
/// user presses the accept button, and [`Consent::restore`] refuses a record
/// for any other version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Consent {
    accepted_at: u64,
}

impl Consent {
    /// Records that the user accepted the current notice, `accepted_at` being
    /// Unix time in seconds. Call this only from the accept button.
    #[must_use]
    pub fn accept(accepted_at: u64) -> Self {
        Self { accepted_at }
    }

    /// Rebuilds a consent from what [`Consent::notice_version`] and
    /// [`Consent::accepted_at`] returned in an earlier run.
    ///
    /// # Errors
    ///
    /// [`ConsentError::Stale`] unless `notice_version` is [`NOTICE_VERSION`]:
    /// a record for an older notice, or for one this build has never heard of,
    /// does not count and the user is asked again.
    ///
    /// ```
    /// use lumina_discord::{Consent, ConsentError, NOTICE_VERSION};
    ///
    /// let saved = Consent::accept(1_700_000_000);
    /// let again = Consent::restore(saved.notice_version(), saved.accepted_at());
    /// assert_eq!(again, Ok(saved));
    ///
    /// let old = Consent::restore(NOTICE_VERSION + 1, 1_700_000_000);
    /// assert!(matches!(old, Err(ConsentError::Stale { .. })));
    /// ```
    pub fn restore(notice_version: u32, accepted_at: u64) -> Result<Self, ConsentError> {
        if notice_version == NOTICE_VERSION {
            Ok(Self { accepted_at })
        } else {
            Err(ConsentError::Stale {
                stored: notice_version,
                current: NOTICE_VERSION,
            })
        }
    }

    /// The version of the notice that was accepted: always [`NOTICE_VERSION`].
    #[must_use]
    pub fn notice_version(&self) -> u32 {
        NOTICE_VERSION
    }

    /// When it was accepted, as Unix time in seconds.
    #[must_use]
    pub fn accepted_at(&self) -> u64 {
        self.accepted_at
    }
}

/// The text the user must see, in full, before the session tier is used.
///
/// It is data, not a widget, so the window can lay it out and tests can check
/// it. The same words are in `docs/DISCORD-ACCESS.md`; a test keeps the two
/// equal.
#[derive(Clone, Copy, Debug)]
pub struct Notice {
    /// The heading.
    pub title: &'static str,
    /// The paragraphs before the list.
    pub paragraphs: &'static [&'static str],
    /// The line that introduces the list.
    pub lead_in: &'static str,
    /// What happens if the user goes on.
    pub points: &'static [&'static str],
    /// The last paragraph.
    pub closing: &'static str,
    /// The label of the button that accepts. It names the risk.
    pub accept: &'static str,
    /// The label of the button that declines.
    pub cancel: &'static str,
}

/// The notice for [`NOTICE_VERSION`]. A draft until a maintainer has checked it
/// against Discord's current terms.
pub const NOTICE: Notice = Notice {
    title: "Before you sign in with your own account",
    paragraphs: &[
        "Lumina is an unofficial program. Discord did not make it and does not support it.",
        "Signing in to your regular Discord account from a program that is not Discord's \
         own app is not something Discord's official bot and OAuth2 APIs are designed \
         for, and it may break Discord's Terms of Service (https://discord.com/terms). \
         Discord can respond by limiting or permanently closing your account. Lumina \
         cannot prevent that and cannot undo it.",
    ],
    lead_in: "If you continue:",
    points: &[
        "Lumina signs in as you. Everything it sends is sent from your account.",
        "You type your email, password and, if your account has one, your second-factor \
         code into Lumina itself, or scan a QR code with Discord's mobile app. Lumina \
         sends them to Discord and nowhere else, and never stores them. Only what \
         Discord gives back to keep you signed in is kept, in your operating system's \
         credential store; Lumina never shows it or writes it to a file.",
        "Lumina only does what you do in its window. It does not automate your account.",
        "You can turn this off in Settings at any time. That signs you out and deletes \
         the stored login.",
    ],
    closing: "The rules change, so read the current terms yourself before you decide. If \
              you are not willing to risk this account, use the official tier or a \
              different account.",
    accept: "I understand this can get my account restricted or banned",
    cancel: "Cancel",
};

#[cfg(test)]
mod tests {
    use super::*;

    /// Every piece of text of the notice, in the order it is shown.
    fn pieces(notice: &Notice) -> Vec<&'static str> {
        let mut all = vec![notice.title];
        all.extend(notice.paragraphs);
        all.push(notice.lead_in);
        all.extend(notice.points);
        all.push(notice.closing);
        all.push(notice.accept);
        all
    }

    /// Words only: drops the `>` that quotes a line and the line breaks.
    fn words(text: &str) -> String {
        text.split_whitespace()
            .filter(|word| *word != ">")
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn a_fresh_install_uses_the_official_tier() {
        assert_eq!(Access::default(), Access::Official);
        assert!(!Access::default().needs_consent());
    }

    #[test]
    fn the_official_tier_needs_no_consent() {
        assert_eq!(Access::Official.require(None), Ok(()));
    }

    #[test]
    fn the_session_tier_is_refused_without_a_consent() {
        assert!(Access::Session.needs_consent());
        assert_eq!(Access::Session.require(None), Err(ConsentError::Required));
    }

    #[test]
    fn the_session_tier_is_allowed_with_a_consent() {
        assert_eq!(Access::Session.require(Some(&Consent::accept(5))), Ok(()));
    }

    #[test]
    fn the_tiers_have_different_names() {
        assert_ne!(Access::Official.name(), Access::Session.name());
        assert_ne!(Access::Official.name(), "");
    }

    #[test]
    fn a_consent_remembers_when_and_which_notice() {
        let consent = Consent::accept(1_700_000_000);
        assert_eq!(consent.accepted_at(), 1_700_000_000);
        assert_eq!(consent.notice_version(), NOTICE_VERSION);
    }

    #[test]
    fn a_saved_consent_comes_back_unchanged() {
        let consent = Consent::accept(42);
        let restored = Consent::restore(consent.notice_version(), consent.accepted_at());
        assert_eq!(restored, Ok(consent));
    }

    #[test]
    fn a_consent_for_another_notice_does_not_count() {
        for version in [0, NOTICE_VERSION + 1, u32::MAX] {
            assert_eq!(
                Consent::restore(version, 42),
                Err(ConsentError::Stale {
                    stored: version,
                    current: NOTICE_VERSION
                }),
                "version {version}"
            );
        }
    }

    #[test]
    fn the_notice_version_is_not_zero() {
        // Zero is what a missing or zeroed field reads as.
        assert_ne!(NOTICE_VERSION, 0);
    }

    #[test]
    fn the_accept_button_names_the_risk() {
        assert!(NOTICE.accept.contains("restricted or banned"));
    }

    #[test]
    fn the_notice_says_who_made_it_and_where_the_terms_are() {
        let all = pieces(&NOTICE).join("\n");
        assert!(all.contains("unofficial"));
        assert!(all.contains("https://discord.com/terms"));
        assert!(all.contains("not willing to risk"));
    }

    #[test]
    fn no_piece_of_the_notice_is_empty_or_ragged() {
        for piece in pieces(&NOTICE).into_iter().chain([NOTICE.cancel]) {
            assert_eq!(piece, piece.trim());
            assert_ne!(piece, "");
            assert!(!piece.contains("  "), "stray spaces in {piece:?}");
        }
    }

    #[test]
    fn the_documentation_shows_the_same_notice() {
        let doc = words(include_str!("../../../docs/DISCORD-ACCESS.md"));
        for piece in pieces(&NOTICE) {
            assert!(
                doc.contains(&words(piece)),
                "docs/DISCORD-ACCESS.md does not contain: {piece}"
            );
        }
    }
}
