//! The session tier as far as the window is concerned: the notice and the
//! consent ([ADR 0003](../../../docs/adr/0003-discord-access-model.md)).
//!
//! The session tier signs in as the user's own account, which Discord's
//! official APIs are not meant for. So nothing about it is ever on by itself:
//! the notice has to be on screen, and the user has to press the button that
//! names the risk. [`Session`] is that rule as state. The consent it holds is
//! what later code has to be handed before it may sign in.

use lumina_discord::Consent;

/// What the window knows about the user's consent to the session tier.
#[derive(Debug, Default)]
pub(crate) struct Session {
    /// The consent on record, if the user accepted the notice this build shows.
    consent: Option<Consent>,
    /// Whether the notice is on screen, waiting for a choice.
    reading: bool,
}

impl Session {
    /// The state at the start: whatever consent the saved settings hold.
    pub(crate) fn new(consent: Option<Consent>) -> Self {
        Self {
            consent,
            reading: false,
        }
    }

    /// The consent on record.
    pub(crate) fn consent(&self) -> Option<&Consent> {
        self.consent.as_ref()
    }

    /// Whether the notice is on screen.
    pub(crate) fn is_reading(&self) -> bool {
        self.reading
    }

    /// Puts the notice on screen. Nothing to read if the user already accepted
    /// it. Returns whether the notice is now on screen.
    pub(crate) fn read_notice(&mut self) -> bool {
        self.reading = self.consent.is_none();
        self.reading
    }

    /// The user pressed the button that accepts. It counts only while the
    /// notice is on screen: there is no way to accept what was not shown.
    /// `now` is Unix time in seconds.
    pub(crate) fn accept(&mut self, now: u64) -> Option<Consent> {
        if !self.reading {
            return None;
        }
        self.reading = false;
        let consent = Consent::accept(now);
        self.consent = Some(consent);
        Some(consent)
    }

    /// The user pressed Cancel, or left the page: the notice goes away and the
    /// session tier stays off.
    pub(crate) fn decline(&mut self) {
        self.reading = false;
    }

    /// The user turned the session tier off. Returns whether there was a
    /// consent to take back.
    pub(crate) fn revoke(&mut self) -> bool {
        self.reading = false;
        self.consent.take().is_some()
    }
}

/// The time now as Unix seconds, for the record of when the notice was
/// accepted.
pub(crate) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_accepted_at_first() {
        let session = Session::default();
        assert!(session.consent().is_none());
        assert!(!session.is_reading());
    }

    #[test]
    fn the_notice_has_to_be_on_screen_to_be_accepted() {
        let mut session = Session::default();
        assert_eq!(session.accept(5), None, "never shown, never accepted");
        assert!(session.consent().is_none());

        assert!(session.read_notice());
        assert!(session.is_reading());
        assert!(session.consent().is_none(), "reading is not accepting");

        let consent = session.accept(1_700_000_000).expect("accepted");
        assert_eq!(consent.accepted_at(), 1_700_000_000);
        assert_eq!(session.consent(), Some(&consent));
        assert!(!session.is_reading(), "the notice goes away");
    }

    #[test]
    fn cancelling_leaves_the_session_tier_off() {
        let mut session = Session::default();
        session.read_notice();
        session.decline();
        assert!(!session.is_reading());
        assert_eq!(
            session.accept(5),
            None,
            "the button is gone with the notice"
        );
        assert!(session.consent().is_none());
    }

    #[test]
    fn a_second_accept_does_nothing() {
        let mut session = Session::default();
        session.read_notice();
        let first = session.accept(1).unwrap();
        assert_eq!(session.accept(2), None);
        assert_eq!(session.consent(), Some(&first), "the first is kept");
    }

    #[test]
    fn there_is_nothing_to_read_once_accepted() {
        let mut session = Session::new(Some(Consent::accept(9)));
        assert!(!session.read_notice());
        assert!(!session.is_reading());
    }

    #[test]
    fn turning_it_off_takes_the_consent_back_and_closes_the_notice() {
        let mut session = Session::new(Some(Consent::accept(9)));
        assert!(session.revoke());
        assert!(session.consent().is_none());
        assert!(!session.revoke(), "nothing left to take back");

        let mut reading = Session::default();
        reading.read_notice();
        assert!(!reading.revoke());
        assert!(!reading.is_reading());
    }

    #[test]
    fn the_clock_is_after_the_year_2020() {
        assert!(unix_now() > 1_577_836_800);
    }
}
