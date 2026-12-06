//! What a message shows besides its author and time: its text, the files and
//! cards on it, or the note it is when the system wrote it.
//!
//! This is only words. Lumina does not fetch files or cards, so an attachment
//! or a link preview is named, not drawn. The rules are plain functions so
//! that tests can check them without a window.

use lumina_discord::Message;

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
    /// One line for each file and card on the message, then, if there is
    /// nothing else to show at all, a line that says so.
    pub(crate) extras: Vec<String>,
}

/// Works out what to show for `message`.
pub(crate) fn body(message: &Message) -> Body {
    if let Some(says) = message.system_text() {
        return Body {
            text: format!("{} {says}", message.author.display_name()),
            note: true,
            edited: false,
            extras: Vec::new(),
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
    extras.extend(
        message
            .embeds
            .iter()
            .filter_map(lumina_discord::Embed::label)
            .map(|label| format!("Link preview: {label}")),
    );
    if message.content.is_empty() && extras.is_empty() {
        extras.push("This message has nothing Lumina can show yet.".to_owned());
    }
    Body {
        text: message.content.clone(),
        note: false,
        edited: message.edited.is_some(),
        extras,
    }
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

    #[test]
    fn an_ordinary_message_shows_its_text_and_nothing_else() {
        let shown = body(&message(|text| text));
        assert_eq!(
            shown,
            Body {
                text: "hello".to_owned(),
                note: false,
                edited: false,
                extras: Vec::new(),
            }
        );
    }

    #[test]
    fn an_edited_message_says_so() {
        let shown = body(&message(|text| {
            text.replace(
                r#""attachments""#,
                r#""edited_timestamp":"2021-03-04T06:00:00+00:00","attachments""#,
            )
        }));
        assert!(shown.edited);
        assert_eq!(shown.text, "hello");
    }

    #[test]
    fn files_and_cards_are_named() {
        let shown = body(&message(|text| {
            text.replace(
                r#""attachments":[],"embeds":[]"#,
                r#""attachments":[{"filename":"cat.png","size":2500000},{"filename":"x.txt","size":0}],
                   "embeds":[{"title":"A page","url":"https://x"},{"description":"no name"},{"url":"https://y"}]"#,
            )
        }));
        assert_eq!(
            shown.extras,
            [
                "Attachment: cat.png (2.5 MB)",
                "Attachment: x.txt",
                "Link preview: A page",
                "Link preview: https://y",
            ]
        );
    }

    #[test]
    fn a_message_with_a_file_and_no_text_needs_no_apology() {
        let shown = body(&message(|text| {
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
        let shown = body(&message(|text| text.replace(r#""content":"hello","#, "")));
        assert_eq!(shown.text, "");
        assert_eq!(shown.extras.len(), 1);
        assert!(shown.extras[0].contains("nothing Lumina can show"));
    }

    #[test]
    fn a_note_of_the_system_is_told_as_what_its_author_did() {
        let shown = body(&message(|text| {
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
        let shown = body(&message(|text| text.replace(r#""type":0"#, r#""type":19"#)));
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
}
