//! Made-up channels and messages, so that a theme can be judged on something
//! that looks like a conversation.
//!
//! **None of this is real.** The people, the places and the words are invented
//! and refer to nobody. It exists until Lumina can connect to Discord
//! (not built yet, see ADR 0003); the window says so wherever it shows it.

/// Identifies a channel. Opaque to the interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ChannelId(pub u64);

/// A text channel, as the sidebar lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Channel {
    pub id: ChannelId,
    pub name: &'static str,
    /// Something new was posted since the user last looked.
    pub unread: bool,
}

/// One made-up message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Line {
    pub author: &'static str,
    /// When it was "posted", as text.
    pub time: &'static str,
    pub text: &'static str,
    /// It mentions the user, so it is highlighted.
    pub mentions_you: bool,
}

const fn channel(id: u64, name: &'static str, unread: bool) -> Channel {
    Channel {
        id: ChannelId(id),
        name,
        unread,
    }
}

const fn line(
    author: &'static str,
    time: &'static str,
    text: &'static str,
    mentions_you: bool,
) -> Line {
    Line {
        author,
        time,
        text,
        mentions_you,
    }
}

/// The channels every preview server has.
const CHANNELS: [Channel; 4] = [
    channel(1, "general", true),
    channel(2, "showcase", true),
    channel(3, "questions", false),
    channel(4, "off-topic", false),
];

const GENERAL: [Line; 9] = [
    line(
        "Mira",
        "Today at 9:02",
        "Good morning, everyone! Coffee first, then the changelog.",
        false,
    ),
    line(
        "Tobias",
        "Today at 9:05",
        "Morning. I tried the new colours last night and the evening one is lovely.",
        false,
    ),
    line(
        "Ana",
        "Today at 9:07",
        "Agreed. The muted text is easy to read on it too, which is not always true.",
        false,
    ),
    line(
        "Kenji",
        "Today at 9:11",
        "Quick reminder that the meetup is on Thursday. Bring a laptop or a notebook, whichever you prefer.",
        false,
    ),
    line(
        "Mira",
        "Today at 9:12",
        "@Preview User you said you could show the wallpaper trick, are you still up for it?",
        true,
    ),
    line(
        "Tobias",
        "Today at 9:14",
        "Yes please! I have a photo of a lake I have been wanting to try.",
        false,
    ),
    line(
        "Ana",
        "Today at 9:20",
        "A long message, to see how lines wrap: the quick brown fox jumps over the lazy dog, then thinks about it for a while, and jumps back again because the first jump was not quite right.",
        false,
    ),
    line("Kenji", "Today at 9:31", "Back in a bit, lunch.", false),
    line(
        "Mira",
        "Today at 9:42",
        "Enjoy! We will save you a seat.",
        false,
    ),
];

const SHOWCASE: [Line; 5] = [
    line(
        "Ana",
        "Yesterday at 18:20",
        "Finished my first theme: deep blues with a warm accent.",
        false,
    ),
    line(
        "Tobias",
        "Yesterday at 18:34",
        "Nice. How did you pick the accent?",
        false,
    ),
    line(
        "Ana",
        "Yesterday at 18:36",
        "Took it from the sunset in the wallpaper. Lumina does that for you.",
        false,
    ),
    line(
        "Kenji",
        "Yesterday at 19:02",
        "@Preview User this would be a good one for the gallery.",
        true,
    ),
    line("Mira", "Yesterday at 19:10", "Seconded.", false),
];

const QUESTIONS: [Line; 3] = [
    line(
        "Tobias",
        "Monday at 14:15",
        "Is there a way to make the panels less see-through?",
        false,
    ),
    line(
        "Kenji",
        "Monday at 14:18",
        "Turn glass off in the theme's effects, or choose a darker wallpaper.",
        false,
    ),
    line(
        "Tobias",
        "Monday at 14:19",
        "That did it, thank you.",
        false,
    ),
];

const OFF_TOPIC: [Line; 2] = [
    line(
        "Mira",
        "Sunday at 11:00",
        "Anyone else watching the clouds today?",
        false,
    ),
    line(
        "Ana",
        "Sunday at 11:04",
        "Yes, they are doing something wonderful over the hills.",
        false,
    ),
];

/// The channels of every preview server, top to bottom.
pub(crate) const fn channels() -> &'static [Channel] {
    &CHANNELS
}

/// The channel with this id, if there is one.
pub(crate) fn channel_by_id(id: ChannelId) -> Option<&'static Channel> {
    CHANNELS.iter().find(|channel| channel.id == id)
}

/// The made-up messages of a channel, oldest first. Empty for an unknown id.
pub(crate) fn lines(id: ChannelId) -> &'static [Line] {
    match id.0 {
        1 => &GENERAL,
        2 => &SHOWCASE,
        3 => &QUESTIONS,
        4 => &OFF_TOPIC,
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn channels_are_unique_and_each_has_a_conversation() {
        let ids: HashSet<_> = channels().iter().map(|c| c.id).collect();
        assert_eq!(ids.len(), channels().len());
        for channel in channels() {
            assert!(!lines(channel.id).is_empty(), "{}", channel.name);
            assert_eq!(channel_by_id(channel.id), Some(channel));
            // Names are what a person would type: lowercase words.
            assert!(
                channel
                    .name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c == '-'),
                "{}",
                channel.name
            );
        }
        assert!(channels().iter().any(|c| c.unread));
        assert!(channels().iter().any(|c| !c.unread));
    }

    #[test]
    fn an_unknown_channel_has_nothing() {
        assert_eq!(lines(ChannelId(0)), []);
        assert_eq!(lines(ChannelId(u64::MAX)), []);
        assert_eq!(channel_by_id(ChannelId(99)), None);
    }

    #[test]
    fn every_line_is_complete_and_the_set_has_something_to_show_off() {
        let all: Vec<&Line> = channels().iter().flat_map(|c| lines(c.id)).collect();
        for line in &all {
            assert_ne!(line.author, "");
            assert_ne!(line.time, "");
            assert_ne!(line.text, "");
        }
        assert!(all.iter().any(|l| l.mentions_you), "a highlighted message");
        assert!(
            all.iter().any(|l| l.text.chars().count() > 120),
            "a long message, to see wrapping"
        );
        // A mention says so in its text, so the highlight is not a surprise.
        for line in all.iter().filter(|l| l.mentions_you) {
            assert!(line.text.contains("@Preview User"), "{}", line.text);
        }
    }
}
