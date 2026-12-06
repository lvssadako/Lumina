use std::fmt;

use serde_json::json;

use super::intents::Intents;
use crate::Token;

/// A message ready to be sent to the gateway.
///
/// It may contain the credential (identify and resume do), so its [`Debug`]
/// shows only the opcode and the length, and the text is reachable only through
/// [`Outbound::as_str`], to be handed to the socket and nothing else.
#[derive(Clone, PartialEq, Eq)]
pub struct Outbound {
    op: u8,
    text: String,
}

impl Outbound {
    /// The opcode of the message.
    #[must_use]
    pub fn op(&self) -> u8 {
        self.op
    }

    /// The JSON text to put on the socket. Never log it: identify and resume
    /// contain the credential.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }
}

impl fmt::Debug for Outbound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Outbound(op {}, {} bytes)", self.op, self.text.len())
    }
}

/// A heartbeat: the sequence number of the last event received, or none yet.
pub(crate) fn heartbeat(sequence: Option<u64>) -> Outbound {
    Outbound {
        op: 1,
        text: json!({"op": 1, "d": sequence}).to_string(),
    }
}

/// Starts a new session. The credential goes into the message here, because
/// this is the point where it is sent to Discord.
pub(crate) fn identify(token: &Token, intents: Intents) -> Outbound {
    Outbound {
        op: 2,
        text: json!({
            "op": 2,
            "d": {
                "token": token.expose(),
                "intents": intents.bits(),
                "properties": {
                    "os": std::env::consts::OS,
                    "browser": "lumina",
                    "device": "lumina",
                },
            },
        })
        .to_string(),
    }
}

/// Picks up a session after a dropped connection.
pub(crate) fn resume(token: &Token, session_id: &str, sequence: u64) -> Outbound {
    Outbound {
        op: 6,
        text: json!({
            "op": 6,
            "d": {
                "token": token.expose(),
                "session_id": session_id,
                "seq": sequence,
            },
        })
        .to_string(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn value(message: &Outbound) -> Value {
        serde_json::from_str(message.as_str()).unwrap()
    }

    #[test]
    fn a_heartbeat_carries_the_last_sequence_or_null() {
        assert_eq!(value(&heartbeat(Some(251))), json!({"op": 1, "d": 251}));
        assert_eq!(value(&heartbeat(None)), json!({"op": 1, "d": null}));
        assert_eq!(heartbeat(None).op(), 1);
    }

    #[test]
    fn identify_names_the_token_the_intents_and_lumina() {
        let message = identify(
            &Token::new("tok\"en"),
            Intents::GUILDS | Intents::GUILD_MESSAGES,
        );
        let sent = value(&message);
        assert_eq!(message.op(), 2);
        assert_eq!(sent["op"], 2);
        assert_eq!(sent["d"]["token"], "tok\"en");
        assert_eq!(sent["d"]["intents"], 513);
        assert_eq!(sent["d"]["properties"]["browser"], "lumina");
        assert_eq!(sent["d"]["properties"]["device"], "lumina");
        assert_eq!(sent["d"]["properties"]["os"], std::env::consts::OS);
    }

    #[test]
    fn resume_names_the_token_the_session_and_the_sequence() {
        let message = resume(&Token::new("secret"), "abc123", 42);
        assert_eq!(message.op(), 6);
        assert_eq!(
            value(&message),
            json!({"op": 6, "d": {"token": "secret", "session_id": "abc123", "seq": 42}})
        );
    }

    #[test]
    fn debug_never_shows_the_text() {
        for message in [
            identify(&Token::new("hunter2-secret"), Intents::none()),
            resume(&Token::new("hunter2-secret"), "abc123", 1),
        ] {
            assert!(message.as_str().contains("hunter2-secret"));
            let shown = format!("{message:?} {message:#?}");
            assert!(!shown.contains("hunter2-secret"), "{shown}");
            assert!(!shown.contains("abc123"), "{shown}");
            assert!(shown.contains("op "), "{shown}");
        }
    }
}
