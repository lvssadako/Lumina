//! What a message shows besides its author and time: its text, the files and
//! cards on it, or the note it is when the system wrote it.
//!
//! This is only words. A file is named here (the window draws the pictures
//! among them, see `pictures`), and a card Discord made from a link is turned
//! into the words of its parts (its pictures are not fetched). What Discord
//! writes into the text as
//! `<@123>` or `<#456>` is turned into the name it stands for. The rules are
//! plain functions so that tests can check them without a window.

use lumina_discord::{Embed, Message, ReactionEmoji, Snowflake, User, cdn::ImageUrl};

use crate::markdown;

/// What the text of a message needs to know that the message does not say.
pub(crate) struct Lookup<'a> {
    /// The name of a channel, if it is known.
    pub(crate) channel: &'a dyn Fn(Snowflake) -> Option<String>,
    /// A moment, in Unix seconds, written for the reader.
    pub(crate) time: &'a dyn Fn(i64) -> String,
}

/// The most characters between `<` and `>` that are looked at, so that a text
/// full of `<` is not read over and over.
const MAX_TOKEN: usize = 120;

/// What the window draws under the author and the time of a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Body {
    /// What the author wrote, or what the system says they did. May be empty.
    pub(crate) text: String,
    /// Whether `text` is a note the system wrote, to be drawn apart from what
    /// people say.
    pub(crate) note: bool,
    /// Whether the author edited the message after sending it.
    pub(crate) edited: bool,
    /// One line for each file on the message and each card with nothing to
    /// read on it, then, if there is nothing else to show at all, a line that
    /// says so.
    pub(crate) extras: Vec<String>,
    /// The cards Discord made from links, with what they say.
    pub(crate) cards: Vec<Card>,
    /// What people reacted with, in the order Discord gives it.
    pub(crate) reactions: Vec<Chip>,
    /// A line for a reply, to be drawn above it: whom it replies to and what
    /// that said, or that the message is not available.
    pub(crate) reply: Option<String>,
}

/// One emoji under a message, with how many people reacted with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Chip {
    /// The emoji and the count, as written: `👍 3`, `:party: 12`.
    pub(crate) label: String,
    /// Whether the signed-in account is one of those who reacted.
    pub(crate) mine: bool,
    /// The emoji, to react with it or take the reaction back.
    pub(crate) emoji: ReactionEmoji,
}

/// The most characters of the message replied to that are shown.
const MAX_REPLY_CHARS: usize = 90;

/// The line above a reply, if `message` is one.
fn reply_line(message: &Message, lookup: &Lookup<'_>) -> Option<String> {
    let Some(reply) = &message.reply else {
        // A reply to a message that was deleted, or that Discord did not send.
        return (message.kind == 19)
            .then(|| "Replying to a message that is not available".to_owned());
    };
    let name = reply.author.display_name();
    let said = readable(&reply.content, &message.mentions, lookup);
    // What a reply shows is the first line that says something, short.
    let first = said.lines().map(str::trim).find(|line| !line.is_empty());
    Some(match first {
        Some(line) if line.chars().count() > MAX_REPLY_CHARS => {
            let kept: String = line.chars().take(MAX_REPLY_CHARS - 1).collect();
            format!("Replying to {name}: {kept}\u{2026}")
        }
        Some(line) => format!("Replying to {name}: {line}"),
        None if reply.has_files => format!("Replying to {name}: (a file)"),
        None => format!("Replying to {name}"),
    })
}

/// A card Discord made from a link, ready to draw: its texts written as words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Card {
    /// The site or application it comes from.
    pub(crate) provider: Option<String>,
    /// Who made it.
    pub(crate) author: Option<String>,
    /// Its title.
    pub(crate) title: Option<String>,
    /// Where the title leads, if that is a web address that may be opened (after
    /// the user says yes).
    pub(crate) link: Option<String>,
    /// What it says, still with its markup.
    pub(crate) description: Option<String>,
    /// Its fields: name and value, the value still with its markup.
    pub(crate) fields: Vec<(String, String)>,
    /// The small print at its foot.
    pub(crate) footer: Option<String>,
    /// The colour of its edge, as `0xRRGGBB`.
    pub(crate) color: Option<u32>,
    /// Its small picture, to draw beside the words if it has come.
    pub(crate) thumbnail: Option<ImageUrl>,
    /// Its large picture, to draw under the words if it has come.
    pub(crate) image: Option<ImageUrl>,
    /// What to write instead if it has no words and its picture is not drawn
    /// (pictures are off, or it has not come, or it could not be read): its
    /// title or its address.
    pub(crate) fallback: Option<String>,
}

impl Card {
    /// Whether it says anything in words.
    pub(crate) fn has_words(&self) -> bool {
        self.provider.is_some()
            || self.author.is_some()
            || self.title.is_some()
            || self.description.is_some()
            || !self.fields.is_empty()
            || self.footer.is_some()
    }
}

/// What a card says, with the markup Discord puts in a text written as words.
fn card(embed: &Embed, message: &Message, lookup: &Lookup<'_>) -> Card {
    let words = |text: &str| readable(text, &message.mentions, lookup);
    let part = |text: &Option<String>| text.as_deref().filter(|text| !text.is_empty()).map(&words);
    Card {
        provider: part(&embed.provider),
        author: part(&embed.author),
        title: part(&embed.title),
        link: embed
            .url
            .as_deref()
            .filter(|address| markdown::is_web_address(address))
            .map(str::to_owned),
        description: part(&embed.description),
        fields: embed
            .fields
            .iter()
            .map(|field| (words(&field.name), words(&field.value)))
            .collect(),
        footer: part(&embed.footer),
        color: embed.color,
        thumbnail: embed.thumbnail.clone(),
        image: embed.image.clone(),
        fallback: embed.label(),
    }
}

/// Works out what to show for `message`.
pub(crate) fn body(message: &Message, lookup: &Lookup<'_>) -> Body {
    if let Some(says) = message.system_text() {
        return Body {
            text: format!("{} {says}", message.author.display_name()),
            note: true,
            edited: false,
            extras: Vec::new(),
            cards: Vec::new(),
            reactions: Vec::new(),
            reply: None,
        };
    }
    let mut extras: Vec<String> = message
        .attachments
        .iter()
        .map(|file| {
            if file.size == 0 {
                format!("Attachment: {}", file.filename)
            } else {
                format!("Attachment: {} ({})", file.filename, size(file.size))
            }
        })
        .collect();
    // A card with words or a picture of its own is drawn; one with only an
    // address (a video, which Lumina does not play) is named.
    let drawn =
        |embed: &&Embed| embed.has_text() || embed.thumbnail.is_some() || embed.image.is_some();
    extras.extend(
        message
            .embeds
            .iter()
            .filter(|embed| !drawn(embed))
            .filter_map(Embed::label)
            .map(|label| format!("Link preview: {label}")),
    );
    let cards: Vec<Card> = message
        .embeds
        .iter()
        .filter(drawn)
        .map(|embed| card(embed, message, lookup))
        .collect();
    if message.content.is_empty() && extras.is_empty() && cards.is_empty() {
        extras.push("This message has nothing Lumina can show yet.".to_owned());
    }
    Body {
        text: readable(&message.content, &message.mentions, lookup),
        note: false,
        edited: message.edited.is_some(),
        extras,
        cards,
        reactions: message
            .reactions
            .iter()
            .map(|reaction| Chip {
                label: format!("{} {}", reaction.emoji.label(), reaction.count),
                mine: reaction.me,
                emoji: reaction.emoji.clone(),
            })
            .collect(),
        reply: reply_line(message, lookup),
    }
}

/// `text` with the markup Discord puts in it written as words: a mention as
/// `@name`, a role as `@role`, a channel as `#name`, a custom emoji as `:name:`,
/// a moment as its time, and a link with its angle brackets (which only keep
/// Discord from making a card of it) without them. Anything else is left as
/// it is.
fn readable(text: &str, mentions: &[User], lookup: &Lookup<'_>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let inner = after
            .char_indices()
            .take(MAX_TOKEN)
            .find(|(_, c)| matches!(c, '>' | '<') || c.is_whitespace())
            .filter(|(_, c)| *c == '>')
            .map(|(end, _)| &after[..end]);
        let known = inner
            .and_then(|inner| token(inner, mentions, lookup).map(|words| (inner.len(), words)));
        if let Some((length, words)) = known {
            out.push_str(&words);
            // Past the `>` that closed it.
            rest = &after[length + 1..];
        } else {
            out.push('<');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// What one `<...>` stands for, if it is something Discord writes.
fn token(inner: &str, mentions: &[User], lookup: &Lookup<'_>) -> Option<String> {
    let id = |digits: &str| -> Option<Snowflake> {
        digits
            .bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| digits.parse().ok())
            .flatten()
    };
    if let Some(role) = inner.strip_prefix("@&") {
        return id(role).map(|_| "@role".to_owned());
    }
    if let Some(user) = inner.strip_prefix('@') {
        let user = id(user.strip_prefix('!').unwrap_or(user))?;
        let name = mentions
            .iter()
            .find(|candidate| candidate.id == user)
            .map_or("unknown user", User::display_name);
        return Some(format!("@{name}"));
    }
    if let Some(channel) = inner.strip_prefix('#') {
        let channel = id(channel)?;
        let name = (lookup.channel)(channel).unwrap_or_else(|| "unknown-channel".to_owned());
        return Some(format!("#{name}"));
    }
    if let Some(emoji) = inner.strip_prefix("a:").or_else(|| inner.strip_prefix(':')) {
        let (name, number) = emoji.split_once(':')?;
        let named = !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_');
        return (named && id(number).is_some()).then(|| format!(":{name}:"));
    }
    if let Some(moment) = inner.strip_prefix("t:") {
        // `<t:seconds>` or `<t:seconds:style>`; the style (how Discord would
        // write it) is not followed: the time is shown the way messages are.
        let (seconds, style) = moment.split_once(':').unwrap_or((moment, ""));
        let numeric = seconds.strip_prefix('-').unwrap_or(seconds);
        let styled = style.len() <= 1 && style.chars().all(|c| c.is_ascii_alphabetic());
        return (!numeric.is_empty() && numeric.bytes().all(|b| b.is_ascii_digit()) && styled)
            .then(|| seconds.parse().ok())
            .flatten()
            .map(|seconds| (lookup.time)(seconds));
    }
    if inner.starts_with("https://") || inner.starts_with("http://") {
        return Some(inner.to_owned());
    }
    None
}

/// A size in bytes, in the units a person reads (powers of a thousand).
fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["kB", "MB", "GB", "TB"];
    if bytes < 1_000 {
        return format!("{bytes} B");
    }
    // Tenths of the unit, rounded down, in integers: no float casts to excuse.
    let mut tenths = bytes / 100;
    let mut unit = 0;
    while tenths >= 10_000 && unit + 1 < UNITS.len() {
        tenths /= 1_000;
        unit += 1;
    }
    // `tenths` is the value times ten, in kB for `unit` 0.
    format!("{}.{} {}", tenths / 10, tenths % 10, UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = r#"{
        "id":"100","channel_id":"12","type":0,
        "author":{"id":"2","username":"bo","global_name":"Bo"},
        "content":"hello","timestamp":"2021-03-04T05:06:07+00:00",
        "attachments":[],"embeds":[]
    }"#;

    fn message(edit: impl FnOnce(String) -> String) -> Message {
        serde_json::from_str(&edit(BASE.to_owned())).unwrap()
    }

    fn body_of(message: &Message) -> Body {
        body(message, &LOOKUP)
    }

    fn channel_name(id: Snowflake) -> Option<String> {
        (id.get() == 77).then(|| "general".to_owned())
    }

    fn time_words(seconds: i64) -> String {
        format!("at {seconds}")
    }

    const LOOKUP: Lookup<'static> = Lookup {
        channel: &channel_name,
        time: &time_words,
    };

    #[test]
    fn an_ordinary_message_shows_its_text_and_nothing_else() {
        let shown = body_of(&message(|text| text));
        assert_eq!(
            shown,
            Body {
                text: "hello".to_owned(),
                note: false,
                edited: false,
                extras: Vec::new(),
                cards: Vec::new(),
                reactions: Vec::new(),
                reply: None,
            }
        );
    }

    #[test]
    fn an_edited_message_says_so() {
        let shown = body_of(&message(|text| {
            text.replace(
                r#""attachments""#,
                r#""edited_timestamp":"2021-03-04T06:00:00+00:00","attachments""#,
            )
        }));
        assert!(shown.edited);
        assert_eq!(shown.text, "hello");
    }

    #[test]
    fn files_are_named_and_cards_with_words_are_kept_for_drawing() {
        let shown = body_of(&message(|text| {
            text.replace(
                r#""attachments":[],"embeds":[]"#,
                r#""attachments":[{"filename":"cat.png","size":2500000},{"filename":"x.txt","size":0}],
                   "embeds":[{"title":"A page","url":"https://x.test/a"},{"description":"no name"},
                             {"url":"https://y.test/b.png"},{}]"#,
            )
        }));
        assert_eq!(
            shown.extras,
            [
                "Attachment: cat.png (2.5 MB)",
                "Attachment: x.txt",
                "Link preview: https://y.test/b.png",
            ]
        );
        assert_eq!(shown.cards.len(), 2);
        assert_eq!(shown.cards[0].title.as_deref(), Some("A page"));
        assert_eq!(shown.cards[0].link.as_deref(), Some("https://x.test/a"));
        assert_eq!(shown.cards[1].description.as_deref(), Some("no name"));
        assert_eq!(shown.cards[1].title, None);
    }

    #[test]
    fn a_card_is_written_as_words_and_only_web_addresses_lead_anywhere() {
        let shown = body_of(&message(|text| {
            text.replace(
                r#""attachments":[],"embeds":[]"#,
                r#"
                "mentions":[{"id":"3","username":"cy","global_name":"Cy"}],
                "attachments":[],
                "embeds":[
                  {"provider":{"name":"Site"},"author":{"name":"Ann"},"title":"Hi <@3>",
                   "url":"https://x.test/a","description":"see <#77> at <t:60:t>",
                   "fields":[{"name":"In <#77>","value":"**bold**"}],
                   "footer":{"text":"bye"},"color":255},
                  {"title":"Not a web page","url":"javascript:alert(1)"},
                  {"title":"File","url":"file:///etc/passwd"},
                  {"title":"Near","url":"https://x.test/a b"}
                ]"#,
            )
        }));
        assert_eq!(shown.cards.len(), 4);
        assert_eq!(
            shown.cards[0],
            Card {
                provider: Some("Site".to_owned()),
                author: Some("Ann".to_owned()),
                title: Some("Hi @Cy".to_owned()),
                link: Some("https://x.test/a".to_owned()),
                description: Some("see #general at at 60".to_owned()),
                fields: vec![("In #general".to_owned(), "**bold**".to_owned())],
                footer: Some("bye".to_owned()),
                color: Some(255),
                thumbnail: None,
                image: None,
                fallback: Some("Hi <@3>".to_owned()),
            }
        );
        for card in &shown.cards[1..] {
            assert_eq!(card.link, None, "{card:?}");
        }
        assert_eq!(shown.extras, Vec::<String>::new());
    }

    #[test]
    fn a_reply_says_whom_it_replies_to_and_what_that_said() {
        let reply_to = |kind: u8, original: &str| {
            body_of(&message(|text| {
                text.replace(r#""type":0"#, &format!(r#""type":{kind}"#))
                    .replace(
                        r#""embeds":[]"#,
                        &format!(r#""embeds":[],"referenced_message":{original}"#),
                    )
            }))
            .reply
        };
        let by = |content: &str, files: &str| {
            format!(
                r#"{{"author":{{"id":"5","username":"cy","global_name":"Cy"}},
                    "content":{content:?},"attachments":{files}}}"#
            )
        };
        assert_eq!(
            reply_to(19, &by("the original", "[]")).as_deref(),
            Some("Replying to Cy: the original")
        );
        // Mentions are words; only the first line that says something is used.
        assert_eq!(
            reply_to(19, &by("\n\n  <#77> first \nsecond", "[]")).as_deref(),
            Some("Replying to Cy: #general first")
        );
        let long = "w".repeat(MAX_REPLY_CHARS * 2);
        let shown = reply_to(19, &by(&long, "[]")).unwrap();
        assert_eq!(
            shown.chars().count(),
            "Replying to Cy: ".len() + MAX_REPLY_CHARS
        );
        assert!(shown.ends_with('\u{2026}'));
        assert_eq!(
            reply_to(19, &by("", r#"[{"filename":"a"}]"#)).as_deref(),
            Some("Replying to Cy: (a file)")
        );
        assert_eq!(
            reply_to(19, &by("  ", "[]")).as_deref(),
            Some("Replying to Cy")
        );
        // Gone: said for a reply, nothing for anything else.
        assert_eq!(
            reply_to(19, "null").as_deref(),
            Some("Replying to a message that is not available")
        );
        assert_eq!(reply_to(0, "null"), None);
        // Not a reply, and no line.
        assert_eq!(body_of(&message(|text| text)).reply, None);
    }

    #[test]
    fn reactions_are_an_emoji_and_a_count() {
        let shown = body_of(&message(|text| {
            text.replace(
                r#""embeds":[]"#,
                r#""embeds":[],"reactions":[
                    {"emoji":{"name":"\ud83d\udc4d"},"count":3,"me":true},
                    {"emoji":{"id":"5","name":"party"},"count":12}]"#,
            )
        }));
        assert_eq!(
            shown.reactions,
            [
                Chip {
                    label: "\u{1f44d} 3".to_owned(),
                    mine: true,
                    emoji: ReactionEmoji {
                        id: None,
                        name: Some("\u{1f44d}".to_owned())
                    },
                },
                Chip {
                    label: ":party: 12".to_owned(),
                    mine: false,
                    emoji: ReactionEmoji {
                        id: Snowflake::new(5),
                        name: Some("party".to_owned())
                    },
                },
            ]
        );
        assert_eq!(body_of(&message(|text| text)).reactions, []);
    }

    #[test]
    fn a_card_with_only_a_picture_is_kept_for_drawing_and_one_with_none_is_named() {
        let shown = body_of(&message(|text| {
            text.replace(
                r#""embeds":[]"#,
                r#""embeds":[
                    {"type":"image","url":"https://x.test/p","thumbnail":{"url":"https://x.test/a.png",
                     "proxy_url":"https://images-ext-1.discordapp.net/external/k/a.png"}},
                    {"type":"video","url":"https://x.test/v","thumbnail":{"url":"https://x.test/a.png"}},
                    {"title":"Words","image":{"url":"https://cdn.discordapp.com/attachments/1/2/b.png"}}
                ]"#,
            )
        }));
        // The second has no picture Lumina may fetch and no words: it is named.
        assert_eq!(shown.extras, ["Link preview: https://x.test/v"]);
        assert_eq!(shown.cards.len(), 2);
        let (only_picture, with_words) = (&shown.cards[0], &shown.cards[1]);
        assert!(!only_picture.has_words());
        assert_eq!(
            only_picture.thumbnail.as_ref().map(ImageUrl::host),
            Some("images-ext-1.discordapp.net")
        );
        assert_eq!(only_picture.image, None);
        assert_eq!(only_picture.fallback.as_deref(), Some("https://x.test/p"));
        assert!(with_words.has_words());
        assert_eq!(
            with_words.image.as_ref().map(ImageUrl::host),
            Some("cdn.discordapp.com")
        );
    }

    #[test]
    fn a_message_with_only_a_card_needs_no_apology() {
        let shown = body_of(&message(|text| {
            text.replace(r#""content":"hello","#, "")
                .replace(r#""embeds":[]"#, r#""embeds":[{"title":"T"}]"#)
        }));
        assert_eq!(shown.extras, Vec::<String>::new());
        assert_eq!(shown.cards.len(), 1);
    }

    #[test]
    fn a_message_with_a_file_and_no_text_needs_no_apology() {
        let shown = body_of(&message(|text| {
            text.replace(r#""content":"hello","#, "").replace(
                r#""attachments":[]"#,
                r#""attachments":[{"filename":"a","size":1}]"#,
            )
        }));
        assert_eq!(shown.text, "");
        assert_eq!(shown.extras, ["Attachment: a (1 B)"]);
    }

    #[test]
    fn a_message_with_nothing_to_show_says_so() {
        let shown = body_of(&message(|text| text.replace(r#""content":"hello","#, "")));
        assert_eq!(shown.text, "");
        assert_eq!(shown.extras.len(), 1);
        assert!(shown.extras[0].contains("nothing Lumina can show"));
    }

    #[test]
    fn a_note_of_the_system_is_told_as_what_its_author_did() {
        let shown = body_of(&message(|text| {
            text.replace(r#""type":0"#, r#""type":7"#)
                .replace(r#""content":"hello","#, "")
        }));
        assert!(shown.note);
        assert_eq!(shown.text, "Bo joined the server");
        assert_eq!(shown.extras, Vec::<String>::new());
        assert!(!shown.edited);
    }

    #[test]
    fn a_reply_is_what_its_author_wrote() {
        let shown = body_of(&message(|text| text.replace(r#""type":0"#, r#""type":19"#)));
        assert!(!shown.note);
        assert_eq!(shown.text, "hello");
    }

    #[test]
    fn sizes_are_written_in_units_a_person_reads() {
        for (bytes, words) in [
            (0, "0 B"),
            (999, "999 B"),
            (1_000, "1.0 kB"),
            (1_536, "1.5 kB"),
            (999_999, "999.9 kB"),
            (1_000_000, "1.0 MB"),
            (2_500_000, "2.5 MB"),
            (25_000_000, "25.0 MB"),
            (3_000_000_000, "3.0 GB"),
            (7_000_000_000_000, "7.0 TB"),
            // Past the last unit it stays in it rather than invent another.
            (u64::MAX, "18446744.0 TB"),
        ] {
            assert_eq!(size(bytes), words, "{bytes}");
        }
    }

    fn mentions() -> Vec<User> {
        vec![
            serde_json::from_str(r#"{"id":"3","username":"cy","global_name":"Cy"}"#).unwrap(),
            serde_json::from_str(r#"{"id":"4","username":"dee"}"#).unwrap(),
        ]
    }

    fn read(text: &str) -> String {
        readable(text, &mentions(), &LOOKUP)
    }

    #[test]
    fn mentions_channels_roles_and_emoji_are_written_as_words() {
        assert_eq!(read("hi <@3>!"), "hi @Cy!");
        assert_eq!(read("hi <@!4>"), "hi @dee");
        assert_eq!(read("<@3> and <@4>"), "@Cy and @dee");
        assert_eq!(read("see <#77>"), "see #general");
        assert_eq!(read("see <#78>"), "see #unknown-channel");
        assert_eq!(read("<@&99> meeting"), "@role meeting");
        assert_eq!(
            read("nice <:party_blob:1234> <a:dance:5678>"),
            "nice :party_blob: :dance:"
        );
        // Nobody Lumina has been told about.
        assert_eq!(read("<@999>"), "@unknown user");
    }

    #[test]
    fn moments_are_written_the_way_messages_are() {
        assert_eq!(read("at <t:1618953630>"), "at at 1618953630");
        assert_eq!(read("<t:1618953630:R>"), "at 1618953630");
        assert_eq!(read("<t:-5>"), "at -5");
        // Not a moment: left as it is.
        for text in ["<t:>", "<t:abc>", "<t:12:RR>", "<t:12:1>", "<t:1.5>"] {
            assert_eq!(read(text), text, "{text}");
        }
    }

    #[test]
    fn a_link_loses_the_brackets_that_only_hide_its_card() {
        assert_eq!(
            read("<https://example.com/a?b=c>"),
            "https://example.com/a?b=c"
        );
        assert_eq!(read("<http://example.com>"), "http://example.com");
        assert_eq!(read("<ftp://example.com>"), "<ftp://example.com>");
    }

    #[test]
    fn what_is_not_markup_is_left_alone() {
        for text in [
            "",
            "plain",
            "a < b and c > d",
            "<>",
            "<",
            ">",
            "<@>",
            "<@abc>",
            "<@3",
            "<#x>",
            "<:name>",
            "<:na me:1>",
            "<::1>",
            "<b>bold</b>",
            "<<@3>>x",
            "😀 <3 ünï",
        ] {
            let expected = text.replace("<@3>", "@Cy");
            assert_eq!(read(text), expected, "{text}");
        }
    }

    #[test]
    fn markup_inside_a_long_text_and_a_hostile_one_is_read_in_bounded_time() {
        let many = "<".repeat(100_000);
        assert_eq!(read(&many), many);
        let unclosed = format!("<@{}", "1".repeat(100_000));
        assert_eq!(read(&unclosed), unclosed);
        let spread = "x <@3> ".repeat(5000);
        assert_eq!(read(&spread), "x @Cy ".repeat(5000));
    }

    #[test]
    fn a_message_is_shown_with_its_mentions_read() {
        let shown = body_of(&message(|text| {
            text.replace(
                r#""content":"hello","#,
                r#""content":"hi <@3> see <#77>","mentions":[{"id":"3","username":"cy"}],"#,
            )
        }));
        assert_eq!(shown.text, "hi @cy see #general");
    }
}
