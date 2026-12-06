//! The message box of the session tier: what the user types, what it is for (a
//! new message, a reply, the edit of one of their own), which message they picked
//! to act on, and the one request that is under way.
//!
//! The rules ADR 0003 sets for writing are kept here and nowhere else decides
//! them: nothing is sent unless the user pressed for it ([`Composer::submit`] and
//! the others are only called from what the user did), one request is under way
//! at a time, nothing is retried or queued, and a wait that Discord asked for is
//! honoured before the next press does anything. What the user typed is never
//! logged or printed, not even by `Debug`.
//!
//! No window and no network are here: the state machine says which request to
//! make ([`Go`]) and takes in what came of it ([`Composer::finished`]).

use std::collections::HashMap;
use std::fmt;
use std::time::{Duration, Instant};

use lumina_discord::write::{Draft, DraftError, MAX_MESSAGE_CHARS, Nonce, Write};
use lumina_discord::{Message as Chat, ReactionEmoji, Snowflake};

/// The name of the field of the box, to give it the keyboard.
pub(crate) const FIELD: &str = "composer";

/// The most characters the box holds. Past what Discord takes there is room to
/// see how much has to go, but not to paste a book.
pub(crate) const MAX_TYPED: usize = 10_000;

/// The longest a wait that Discord asked for is honoured.
const MAX_WAIT: Duration = Duration::from_secs(600);

/// How many unsent texts are kept for channels the user left.
const MAX_DRAFTS: usize = 20;

/// What the text in the box is for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Purpose {
    /// A new message.
    #[default]
    Write,
    /// A new message that answers this one.
    Reply(Snowflake),
    /// The new text of this message, which is the user's own.
    Edit(Snowflake),
}

/// A request the user asked for, to tell its answer from any other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Act {
    /// A message was sent to the channel.
    Send { channel: Snowflake },
    /// A message was edited.
    Edit {
        channel: Snowflake,
        message: Snowflake,
    },
    /// A message was deleted.
    Delete {
        channel: Snowflake,
        message: Snowflake,
    },
    /// A reaction was added to a message or taken back.
    React {
        channel: Snowflake,
        message: Snowflake,
    },
}

impl Act {
    /// The channel the request is about.
    const fn channel(self) -> Snowflake {
        match self {
            Self::Send { channel }
            | Self::Edit { channel, .. }
            | Self::Delete { channel, .. }
            | Self::React { channel, .. } => channel,
        }
    }

    /// The channel's number, for a test to say which channel a request is for.
    #[cfg(test)]
    pub(crate) fn channel_number(self) -> u64 {
        self.channel().get()
    }

    /// Whether the request carries what the user typed.
    const fn has_text(self) -> bool {
        matches!(self, Self::Send { .. } | Self::Edit { .. })
    }
}

/// A request to make now, and what it is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Go {
    pub(crate) act: Act,
    pub(crate) change: Write,
}

/// Why a request did not work, in words for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Failure {
    /// What to tell the user. It holds nothing Discord said and no credential.
    pub(crate) words: String,
    /// How long Discord asked to wait before the next request, if it did.
    pub(crate) wait: Option<Duration>,
}

/// A message that was sent, or tried, with the number that tells Discord it is
/// the same one if it is sent again.
struct Attempt {
    channel: Snowflake,
    text: String,
    reply: Option<Snowflake>,
    nonce: Nonce,
}

/// The message box.
#[derive(Default)]
pub(crate) struct Composer {
    /// The channel the box is for.
    channel: Option<Snowflake>,
    text: String,
    purpose: Purpose,
    /// What the message being edited said when the edit began.
    original: String,
    /// The text and purpose that were in the box when an edit began, to put
    /// back when it ends.
    kept: Option<(String, Purpose)>,
    /// What was typed for the channels the user went away from.
    drafts: HashMap<Snowflake, String>,
    /// The message whose actions are shown.
    selected: Option<Snowflake>,
    /// The message the user is being asked to confirm deleting.
    deleting: Option<Snowflake>,
    /// The request under way.
    under_way: Option<Act>,
    /// Why the last request did not work.
    problem: Option<String>,
    /// Until when Discord asked to wait.
    waiting_until: Option<Instant>,
    /// The last message that was sent and not known to have arrived.
    attempt: Option<Attempt>,
    /// The last number used to tell Discord a message is one and the same.
    last_unique: u64,
}

impl fmt::Debug for Composer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // What was typed is the user's: only how much of it there is.
        f.debug_struct("Composer")
            .field("channel", &self.channel)
            .field("typed", &self.text.chars().count())
            .field("purpose", &self.purpose)
            .field("drafts", &self.drafts.len())
            .field("selected", &self.selected)
            .field("deleting", &self.deleting)
            .field("under_way", &self.under_way)
            .finish_non_exhaustive()
    }
}

/// The words for a text that cannot be a message.
fn draft_words(error: DraftError) -> String {
    match error {
        DraftError::Empty => "There is nothing to send: write something first.".to_owned(),
        DraftError::TooLong { chars } => format!(
            "The message is {chars} characters long and Discord takes {MAX_MESSAGE_CHARS}: \
             {} must go.",
            chars.saturating_sub(MAX_MESSAGE_CHARS)
        ),
    }
}

/// Whether `message` is one of the user's own that they may edit and delete: a
/// message they wrote (or answered with), not a note the system wrote.
pub(crate) fn is_yours(message: &Chat, me: Option<Snowflake>) -> bool {
    me.is_some_and(|me| me == message.author.id) && matches!(message.kind, 0 | 19)
}

impl Composer {
    /// What is typed.
    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    /// How many characters are typed.
    pub(crate) fn length(&self) -> usize {
        self.text.chars().count()
    }

    /// What the text is for.
    pub(crate) const fn purpose(&self) -> Purpose {
        self.purpose
    }

    /// The message whose actions are shown.
    pub(crate) const fn selected(&self) -> Option<Snowflake> {
        self.selected
    }

    /// The message the user is asked to confirm deleting.
    pub(crate) const fn deleting(&self) -> Option<Snowflake> {
        self.deleting
    }

    /// Why the last request did not work.
    pub(crate) fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// Whether a request is under way.
    pub(crate) const fn is_busy(&self) -> bool {
        self.under_way.is_some()
    }

    /// Whether the box cannot be typed in: what is in it is on its way.
    pub(crate) fn is_locked(&self) -> bool {
        self.under_way
            .is_some_and(|act| act.has_text() && self.channel == Some(act.channel()))
    }

    /// How long is left of a wait that Discord asked for.
    pub(crate) fn waiting(&self, now: Instant) -> Option<Duration> {
        self.waiting_until
            .and_then(|until| until.checked_duration_since(now))
            .filter(|left| !left.is_zero())
    }

    /// Whether a request may not be made now. If the reason is a wait that
    /// Discord asked for, the user is told how much is left.
    fn blocked(&mut self, now: Instant) -> bool {
        if self.channel.is_none() || self.is_busy() {
            return true;
        }
        if let Some(left) = self.waiting(now) {
            self.problem = Some(format!(
                "Discord asked to wait: {} more seconds.",
                left.as_secs() + 1
            ));
            return true;
        }
        false
    }

    /// Makes the box be for `channel` (none: for no channel). What was typed for
    /// the channel left stays for when the user is back; the picks and the
    /// question of a deletion do not.
    pub(crate) fn watch(&mut self, channel: Option<Snowflake>) {
        if self.channel == channel {
            return;
        }
        self.selected = None;
        self.deleting = None;
        self.problem = None;
        self.end_edit();
        if let Some(old) = self.channel {
            // What is on its way is not a draft any more.
            let sending = self
                .under_way
                .is_some_and(|act| act.has_text() && act.channel() == old);
            if !sending && !self.text.trim().is_empty() {
                if self.drafts.len() >= MAX_DRAFTS
                    && !self.drafts.contains_key(&old)
                    && let Some(oldest) = self.drafts.keys().next().copied()
                {
                    self.drafts.remove(&oldest);
                }
                self.drafts.insert(old, std::mem::take(&mut self.text));
            }
        }
        self.text = channel
            .and_then(|channel| self.drafts.remove(&channel))
            .unwrap_or_default();
        self.purpose = Purpose::Write;
        self.channel = channel;
    }

    /// The user typed. Changing the text is how a problem is dealt with, so the
    /// words about it go.
    pub(crate) fn typed(&mut self, text: String) {
        if self.is_locked() || text.chars().count() > MAX_TYPED {
            return;
        }
        self.text = text;
        self.problem = None;
    }

    /// The user pressed on a message: its actions are shown, or hidden if they
    /// were.
    pub(crate) fn select(&mut self, message: Snowflake) {
        self.deleting = None;
        self.selected = if self.selected == Some(message) {
            None
        } else {
            Some(message)
        };
    }

    /// The user asked to answer `message`.
    pub(crate) fn reply(&mut self, message: Snowflake) {
        if self.is_locked() {
            return;
        }
        self.end_edit();
        self.purpose = Purpose::Reply(message);
        self.selected = None;
        self.deleting = None;
        self.problem = None;
    }

    /// The user asked to edit `message`, which said `content`. What was in the
    /// box waits until the edit ends.
    pub(crate) fn edit(&mut self, message: Snowflake, content: &str) {
        if self.is_locked() || content.chars().count() > MAX_TYPED {
            return;
        }
        if self.kept.is_none() {
            self.kept = Some((std::mem::take(&mut self.text), self.purpose));
        }
        content.clone_into(&mut self.text);
        content.clone_into(&mut self.original);
        self.purpose = Purpose::Edit(message);
        self.selected = None;
        self.deleting = None;
        self.problem = None;
    }

    /// The user gave up on the reply or the edit.
    pub(crate) fn cancel(&mut self) {
        if self.is_locked() {
            return;
        }
        match self.purpose {
            Purpose::Edit(_) => self.end_edit(),
            Purpose::Reply(_) => self.purpose = Purpose::Write,
            Purpose::Write => {}
        }
        self.problem = None;
    }

    /// Ends an edit, putting back what was in the box before it.
    fn end_edit(&mut self) {
        if !matches!(self.purpose, Purpose::Edit(_)) {
            return;
        }
        let (text, purpose) = self.kept.take().unwrap_or_default();
        self.text = text;
        self.purpose = purpose;
        self.original.clear();
    }

    /// The user asked to delete `message`: they are asked to say yes.
    pub(crate) fn ask_delete(&mut self, message: Snowflake) {
        self.deleting = Some(message);
        self.problem = None;
    }

    /// The user said no to deleting.
    pub(crate) fn decline_delete(&mut self) {
        self.deleting = None;
    }

    /// A number that has not been used to tell Discord a message is one and the
    /// same: the clock, or one more than the last, whichever is more.
    fn unique(&mut self, clock: u64) -> u64 {
        self.last_unique = clock.max(self.last_unique.saturating_add(1));
        self.last_unique
    }

    /// The number for sending `draft`: the one of the last try if that was the
    /// same message to the same place, so that Discord can tell a second press
    /// after a lost answer from a second message; a new one otherwise.
    fn nonce_for(
        &mut self,
        channel: Snowflake,
        draft: &Draft,
        reply: Option<Snowflake>,
        clock: u64,
    ) -> Nonce {
        if let Some(same) = self.attempt.as_ref().filter(|attempt| {
            attempt.channel == channel && attempt.reply == reply && attempt.text == draft.as_str()
        }) {
            return same.nonce;
        }
        let nonce = Nonce::new(self.unique(clock));
        self.attempt = Some(Attempt {
            channel,
            text: draft.as_str().to_owned(),
            reply,
            nonce,
        });
        nonce
    }

    /// Marks the start of a request.
    fn begin(&mut self, act: Act, change: Write) -> Go {
        self.under_way = Some(act);
        self.problem = None;
        Go { act, change }
    }

    /// The user pressed to send what is in the box: the request to make, or none
    /// (and the reason, in [`Composer::problem`]) if what is in the box cannot be
    /// sent. `clock` is the time in microseconds, to make a number for Discord.
    pub(crate) fn submit(&mut self, clock: u64, now: Instant) -> Option<Go> {
        if self.blocked(now) {
            return None;
        }
        let channel = self.channel?;
        let draft = match Draft::new(&self.text) {
            Ok(draft) => draft,
            Err(error) => {
                self.problem = Some(draft_words(error));
                return None;
            }
        };
        match self.purpose {
            Purpose::Edit(message) => {
                if draft.as_str() == self.original.trim() {
                    // Nothing changed: nothing to ask Discord.
                    self.end_edit();
                    return None;
                }
                let change = Write::edit(channel, message, &draft);
                Some(self.begin(Act::Edit { channel, message }, change))
            }
            Purpose::Write | Purpose::Reply(_) => {
                let reply = match self.purpose {
                    Purpose::Reply(message) => Some(message),
                    Purpose::Write | Purpose::Edit(_) => None,
                };
                let nonce = self.nonce_for(channel, &draft, reply, clock);
                let change = Write::send(channel, &draft, reply, nonce);
                Some(self.begin(Act::Send { channel }, change))
            }
        }
    }

    /// The user said yes to deleting the message they were asked about.
    pub(crate) fn delete(&mut self, now: Instant) -> Option<Go> {
        let message = self.deleting?;
        if self.blocked(now) {
            return None;
        }
        let channel = self.channel?;
        let change = Write::delete(channel, message);
        Some(self.begin(Act::Delete { channel, message }, change))
    }

    /// The user pressed an emoji under `message`, or one of the quick ones:
    /// `add` is whether they are to react with it (`false`: take it back).
    pub(crate) fn react(
        &mut self,
        message: Snowflake,
        emoji: &ReactionEmoji,
        add: bool,
        now: Instant,
    ) -> Option<Go> {
        if self.blocked(now) {
            return None;
        }
        let channel = self.channel?;
        let change = if add {
            Write::react(channel, message, emoji)
        } else {
            Write::unreact(channel, message, emoji)
        };
        match change {
            Ok(change) => Some(self.begin(Act::React { channel, message }, change)),
            Err(error) => {
                self.problem = Some(format!("{error}."));
                None
            }
        }
    }

    /// Takes in what came of a request. Says whether it was the one under way: an
    /// answer that is not (the account signed out meanwhile, say) changes
    /// nothing and is not to be shown.
    pub(crate) fn finished(
        &mut self,
        act: Act,
        outcome: Result<(), &Failure>,
        now: Instant,
    ) -> bool {
        if self.under_way != Some(act) {
            return false;
        }
        self.under_way = None;
        let here = self.channel == Some(act.channel());
        match outcome {
            Ok(()) => self.succeeded(act, here),
            Err(failure) => {
                if let Some(wait) = failure.wait {
                    self.waiting_until = now.checked_add(wait.min(MAX_WAIT));
                }
                if here {
                    self.problem = Some(failure.words.clone());
                }
                if let Act::Send { channel } = act {
                    self.give_back(channel, here);
                }
                if matches!(act, Act::Delete { .. }) {
                    self.deleting = None;
                }
            }
        }
        true
    }

    /// A message that was not sent is in the box again, or waits for the user in
    /// its channel if they went elsewhere while it was on its way.
    fn give_back(&mut self, channel: Snowflake, here: bool) {
        let Some(text) = self
            .attempt
            .as_ref()
            .filter(|attempt| attempt.channel == channel)
            .map(|attempt| attempt.text.clone())
        else {
            return;
        };
        if !here {
            self.drafts.insert(channel, text);
        } else if self.text.trim().is_empty() {
            self.text = text;
        }
    }

    /// What follows a request that worked.
    fn succeeded(&mut self, act: Act, here: bool) {
        match act {
            Act::Send { .. } => {
                self.attempt = None;
                if here {
                    self.text.clear();
                    self.purpose = Purpose::Write;
                    self.selected = None;
                }
            }
            Act::Edit { .. } => {
                if here {
                    self.end_edit();
                }
            }
            Act::Delete { message, .. } => {
                self.deleting = None;
                if self.selected == Some(message) {
                    self.selected = None;
                }
                match self.purpose {
                    Purpose::Edit(edited) if edited == message => self.end_edit(),
                    Purpose::Reply(answered) if answered == message => {
                        self.purpose = Purpose::Write;
                    }
                    Purpose::Write | Purpose::Edit(_) | Purpose::Reply(_) => {}
                }
            }
            Act::React { .. } => {}
        }
        self.problem = None;
    }

    /// Forgets everything: the account signed out.
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(number: u64) -> Snowflake {
        Snowflake::new(number).unwrap()
    }

    fn now() -> Instant {
        Instant::now()
    }

    /// A box for channel 10 with `text` typed in it.
    fn with(text: &str) -> Composer {
        let mut composer = Composer::default();
        composer.watch(Some(id(10)));
        composer.typed(text.to_owned());
        composer
    }

    fn broke(words: &str, wait: Option<Duration>) -> Failure {
        Failure {
            words: words.to_owned(),
            wait,
        }
    }

    #[test]
    fn a_text_is_sent_to_the_channel_and_the_box_empties_when_it_arrives() {
        let mut composer = with("  hello there \n");
        let go = composer.submit(1_000, now()).unwrap();
        assert_eq!(go.act, Act::Send { channel: id(10) });
        assert_eq!(go.change.url().rsplit('/').next(), Some("messages"));
        assert!(composer.is_busy());
        assert!(composer.is_locked());
        // The text stays in the box while it is on its way.
        assert_eq!(composer.text(), "  hello there \n");
        assert!(composer.finished(go.act, Ok(()), now()));
        assert_eq!(composer.text(), "");
        assert!(!composer.is_busy());
    }

    #[test]
    fn nothing_to_send_and_too_long_are_told_and_not_sent() {
        let mut composer = with("   \n ");
        assert!(composer.submit(1, now()).is_none());
        assert!(composer.problem().unwrap().contains("nothing to send"));
        assert!(!composer.is_busy());

        composer.typed("x".repeat(2_005));
        assert!(composer.submit(1, now()).is_none());
        let words = composer.problem().unwrap();
        assert!(
            words.contains("2005") && words.contains("5 must go"),
            "{words}"
        );
        // Typing again takes the words away.
        composer.typed("short".to_owned());
        assert!(composer.problem().is_none());
    }

    #[test]
    fn the_box_does_not_take_more_than_it_holds() {
        let mut composer = with("kept");
        composer.typed("x".repeat(MAX_TYPED + 1));
        assert_eq!(composer.text(), "kept");
        composer.typed("x".repeat(MAX_TYPED));
        assert_eq!(composer.length(), MAX_TYPED);
    }

    #[test]
    fn one_request_at_a_time_and_nothing_queued() {
        let mut composer = with("one");
        let go = composer.submit(1, now()).unwrap();
        assert!(composer.submit(2, now()).is_none(), "no second send");
        assert!(
            composer.react(id(5), &thumbs_up(), true, now()).is_none(),
            "no reaction meanwhile"
        );
        composer.ask_delete(id(5));
        assert!(composer.delete(now()).is_none(), "no deletion meanwhile");
        // Typing is refused while the text is on its way.
        composer.typed("two".to_owned());
        assert_eq!(composer.text(), "one");
        assert!(composer.finished(go.act, Ok(()), now()));
        // Nothing was waiting to be sent.
        assert!(composer.react(id(5), &thumbs_up(), true, now()).is_some());
    }

    fn thumbs_up() -> ReactionEmoji {
        ReactionEmoji {
            id: None,
            name: Some("\u{1f44d}".to_owned()),
        }
    }

    #[test]
    fn a_failed_send_keeps_the_text_and_the_same_message_is_sent_with_the_same_nonce() {
        let mut composer = with("hello");
        let first = composer.submit(1_000, now()).unwrap();
        assert!(composer.finished(first.act, Err(&broke("no network", None)), now()));
        assert_eq!(composer.text(), "hello");
        assert_eq!(composer.problem(), Some("no network"));
        // Again: the same words to the same place are the same message.
        let again = composer.submit(2_000, now()).unwrap();
        assert_eq!(first.change.body(), again.change.body());
        // Other words are another message, with another number.
        assert!(composer.finished(again.act, Err(&broke("no network", None)), now()));
        composer.typed("hello!".to_owned());
        let other = composer.submit(900, now()).unwrap();
        assert_ne!(first.change.body(), other.change.body());
        // Numbers only grow, even if the clock does not.
        let a: serde_json::Value = serde_json::from_str(first.change.body().unwrap()).unwrap();
        let b: serde_json::Value = serde_json::from_str(other.change.body().unwrap()).unwrap();
        assert_eq!(a["nonce"], "1000");
        assert_eq!(b["nonce"], "1001");
    }

    #[test]
    fn a_wait_that_discord_asked_for_is_honoured_and_then_over() {
        let start = now();
        let mut composer = with("hello");
        let go = composer.submit(1, start).unwrap();
        let wait = broke("wait", Some(Duration::from_secs(5)));
        assert!(composer.finished(go.act, Err(&wait), start));
        assert!(composer.waiting(start).is_some());
        assert!(composer.submit(2, start + Duration::from_secs(4)).is_none());
        let words = composer.problem().unwrap();
        assert!(words.contains("more seconds"), "{words}");
        let later = start + Duration::from_secs(6);
        assert!(composer.waiting(later).is_none());
        assert!(composer.submit(3, later).is_some());
    }

    #[test]
    fn a_very_long_wait_is_cut_to_what_is_bearable() {
        let start = now();
        let mut composer = with("hello");
        let go = composer.submit(1, start).unwrap();
        let wait = broke("wait", Some(Duration::from_hours(24)));
        composer.finished(go.act, Err(&wait), start);
        let left = composer.waiting(start).unwrap();
        assert!(left <= MAX_WAIT, "{left:?}");
    }

    #[test]
    fn a_reply_names_the_message_and_ends_with_the_send() {
        let mut composer = with("draft");
        composer.reply(id(77));
        assert_eq!(composer.purpose(), Purpose::Reply(id(77)));
        assert_eq!(composer.text(), "draft");
        let go = composer.submit(1, now()).unwrap();
        let body: serde_json::Value = serde_json::from_str(go.change.body().unwrap()).unwrap();
        assert_eq!(body["message_reference"]["message_id"], "77");
        composer.finished(go.act, Ok(()), now());
        assert_eq!(composer.purpose(), Purpose::Write);
        // A reply that is given up on is a plain message again.
        composer.reply(id(78));
        composer.cancel();
        assert_eq!(composer.purpose(), Purpose::Write);
    }

    #[test]
    fn an_edit_borrows_the_box_and_gives_it_back() {
        let mut composer = with("half written");
        composer.reply(id(3));
        composer.edit(id(40), "what I said");
        assert_eq!(composer.purpose(), Purpose::Edit(id(40)));
        assert_eq!(composer.text(), "what I said");

        // Unchanged: nothing is asked of Discord, and the edit ends.
        assert!(composer.submit(1, now()).is_none());
        assert_eq!(composer.purpose(), Purpose::Reply(id(3)));
        assert_eq!(composer.text(), "half written");

        composer.edit(id(40), "what I said");
        composer.typed("what I meant".to_owned());
        let go = composer.submit(1, now()).unwrap();
        assert_eq!(
            go.act,
            Act::Edit {
                channel: id(10),
                message: id(40)
            }
        );
        assert_eq!(go.change.method().as_str(), "PATCH");
        composer.finished(go.act, Ok(()), now());
        assert_eq!(composer.text(), "half written");
        assert_eq!(composer.purpose(), Purpose::Reply(id(3)));
    }

    #[test]
    fn cancelling_an_edit_gives_the_box_back_too() {
        let mut composer = with("mine");
        composer.edit(id(40), "old");
        composer.cancel();
        assert_eq!(composer.text(), "mine");
        assert_eq!(composer.purpose(), Purpose::Write);
        // Starting a second edit while editing keeps the first box, not the edit.
        composer.edit(id(40), "old");
        composer.edit(id(41), "older");
        composer.cancel();
        assert_eq!(composer.text(), "mine");
    }

    #[test]
    fn an_edit_that_is_emptied_is_not_sent() {
        let mut composer = with("");
        composer.edit(id(40), "old");
        composer.typed("  ".to_owned());
        assert!(composer.submit(1, now()).is_none());
        assert!(composer.problem().is_some());
        assert_eq!(composer.purpose(), Purpose::Edit(id(40)));
    }

    #[test]
    fn deleting_asks_first_and_only_the_one_asked_about_goes() {
        let mut composer = with("");
        composer.select(id(40));
        composer.ask_delete(id(40));
        assert_eq!(composer.deleting(), Some(id(40)));
        composer.decline_delete();
        assert!(composer.delete(now()).is_none(), "nobody said yes");

        composer.ask_delete(id(40));
        let go = composer.delete(now()).unwrap();
        assert_eq!(
            go.act,
            Act::Delete {
                channel: id(10),
                message: id(40)
            }
        );
        assert_eq!(go.change.method().as_str(), "DELETE");
        assert!(composer.finished(go.act, Ok(()), now()));
        assert_eq!(composer.deleting(), None);
        assert_eq!(composer.selected(), None);
    }

    #[test]
    fn a_deletion_that_failed_closes_the_question_and_says_why() {
        let mut composer = with("");
        composer.ask_delete(id(40));
        let go = composer.delete(now()).unwrap();
        composer.finished(go.act, Err(&broke("not yours", None)), now());
        assert_eq!(composer.deleting(), None);
        assert_eq!(composer.problem(), Some("not yours"));
    }

    #[test]
    fn deleting_the_message_being_answered_or_edited_ends_that() {
        let mut composer = with("text");
        composer.reply(id(40));
        composer.ask_delete(id(40));
        let go = composer.delete(now()).unwrap();
        composer.finished(go.act, Ok(()), now());
        assert_eq!(composer.purpose(), Purpose::Write);
        assert_eq!(composer.text(), "text");
    }

    #[test]
    fn a_reaction_is_added_or_taken_back_and_changes_nothing_else() {
        let mut composer = with("typed");
        let add = composer.react(id(40), &thumbs_up(), true, now()).unwrap();
        assert_eq!(add.change.method().as_str(), "PUT");
        assert!(!composer.is_locked(), "the text can still be typed");
        composer.typed("typed more".to_owned());
        assert_eq!(composer.text(), "typed more");
        composer.finished(add.act, Ok(()), now());
        let back = composer.react(id(40), &thumbs_up(), false, now()).unwrap();
        assert_eq!(back.change.method().as_str(), "DELETE");
        assert_eq!(composer.text(), "typed more");
    }

    #[test]
    fn an_emoji_with_no_name_is_not_reacted_with() {
        let mut composer = with("");
        let nameless = ReactionEmoji {
            id: None,
            name: None,
        };
        assert!(composer.react(id(40), &nameless, true, now()).is_none());
        assert!(composer.problem().is_some());
        assert!(!composer.is_busy());
    }

    #[test]
    fn an_answer_that_is_not_the_one_under_way_is_ignored() {
        let mut composer = with("hello");
        let stray = Act::Send { channel: id(10) };
        assert!(!composer.finished(stray, Ok(()), now()));
        assert_eq!(composer.text(), "hello");
        let go = composer.submit(1, now()).unwrap();
        let other = Act::Delete {
            channel: id(10),
            message: id(1),
        };
        assert!(!composer.finished(other, Ok(()), now()));
        assert!(composer.is_busy());
        assert!(composer.finished(go.act, Ok(()), now()));
        // Nor does a second answer to the same one do anything.
        assert!(!composer.finished(go.act, Ok(()), now()));
    }

    #[test]
    fn nothing_is_made_without_a_channel() {
        let mut composer = Composer::default();
        composer.typed("hello".to_owned());
        assert!(composer.submit(1, now()).is_none());
        assert!(composer.react(id(1), &thumbs_up(), true, now()).is_none());
        composer.ask_delete(id(1));
        assert!(composer.delete(now()).is_none());
    }

    #[test]
    fn each_channel_keeps_its_own_unsent_text() {
        let mut composer = with("for ten");
        composer.watch(Some(id(11)));
        assert_eq!(composer.text(), "");
        composer.typed("for eleven".to_owned());
        composer.watch(None);
        assert_eq!(composer.text(), "");
        composer.watch(Some(id(10)));
        assert_eq!(composer.text(), "for ten");
        composer.watch(Some(id(11)));
        assert_eq!(composer.text(), "for eleven");
        // A message to one channel is never sent to the other.
        let go = composer.submit(1, now()).unwrap();
        assert_eq!(go.act, Act::Send { channel: id(11) });
    }

    #[test]
    fn leaving_a_channel_drops_what_was_picked_and_ends_an_edit() {
        let mut composer = with("mine");
        composer.select(id(40));
        composer.edit(id(41), "old");
        composer.watch(Some(id(11)));
        assert_eq!(composer.selected(), None);
        assert_eq!(composer.purpose(), Purpose::Write);
        composer.watch(Some(id(10)));
        assert_eq!(composer.text(), "mine");
    }

    #[test]
    fn a_send_that_fails_after_the_user_left_waits_for_them_in_its_channel() {
        let mut composer = with("on its way");
        let go = composer.submit(1, now()).unwrap();
        composer.watch(Some(id(11)));
        assert_eq!(composer.text(), "");
        composer.finished(go.act, Err(&broke("down", None)), now());
        assert_eq!(composer.problem(), None, "it is not about this channel");
        composer.watch(Some(id(10)));
        assert_eq!(composer.text(), "on its way");
    }

    #[test]
    fn a_send_that_works_after_the_user_left_leaves_nothing_behind() {
        let mut composer = with("on its way");
        let go = composer.submit(1, now()).unwrap();
        composer.watch(Some(id(11)));
        composer.typed("other".to_owned());
        composer.finished(go.act, Ok(()), now());
        assert_eq!(composer.text(), "other");
        composer.watch(Some(id(10)));
        assert_eq!(composer.text(), "");
    }

    #[test]
    fn only_so_many_drafts_are_kept() {
        let mut composer = Composer::default();
        for channel in 1..=(MAX_DRAFTS as u64 + 10) {
            composer.watch(Some(id(channel)));
            composer.typed(format!("text {channel}"));
        }
        composer.watch(None);
        assert!(composer.drafts.len() <= MAX_DRAFTS);
    }

    #[test]
    fn selecting_a_message_twice_hides_its_actions() {
        let mut composer = with("");
        composer.select(id(5));
        assert_eq!(composer.selected(), Some(id(5)));
        composer.select(id(6));
        assert_eq!(composer.selected(), Some(id(6)));
        composer.select(id(6));
        assert_eq!(composer.selected(), None);
    }

    #[test]
    fn what_was_typed_is_never_in_debug_output() {
        let mut composer = with("a secret plan");
        composer.watch(Some(id(11)));
        composer.watch(Some(id(10)));
        composer.edit(id(40), "an old secret");
        let shown = format!("{composer:?}");
        assert!(!shown.contains("secret"), "{shown}");
        let go = composer.submit(1, now());
        assert!(go.is_none());
        composer.typed("a new secret".to_owned());
        let go = composer.submit(1, now()).unwrap();
        let shown = format!("{go:?}");
        assert!(!shown.contains("secret"), "{shown}");
    }

    #[test]
    fn reset_forgets_everything() {
        let mut composer = with("hello");
        composer.select(id(2));
        let go = composer.submit(1, now()).unwrap();
        composer.reset();
        assert!(!composer.is_busy());
        assert_eq!(composer.text(), "");
        // The answer of the request that was under way means nothing now.
        assert!(!composer.finished(go.act, Ok(()), now()));
    }

    #[test]
    fn only_your_own_messages_are_yours_to_edit() {
        let message = |author: u64, kind: u8| -> Chat {
            serde_json::from_str(&format!(
                r#"{{"id":"1","channel_id":"2","author":{{"id":"{author}","username":"u"}},
                    "content":"c","timestamp":"2026-01-01T00:00:00+00:00","type":{kind}}}"#
            ))
            .unwrap()
        };
        assert!(is_yours(&message(9, 0), Some(id(9))));
        assert!(is_yours(&message(9, 19), Some(id(9))));
        assert!(!is_yours(&message(8, 0), Some(id(9))));
        assert!(
            !is_yours(&message(9, 7), Some(id(9))),
            "a note of the system"
        );
        assert!(!is_yours(&message(9, 0), None));
    }
}
