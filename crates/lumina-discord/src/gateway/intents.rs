use std::ops::BitOr;

/// The groups of events a connection asks Discord to send.
///
/// Asking for fewer keeps the traffic and the memory down, and three of the
/// groups ([`Intents::GUILD_MEMBERS`], [`Intents::GUILD_PRESENCES`] and
/// [`Intents::MESSAGE_CONTENT`]) are *privileged*: Discord refuses the
/// connection (close code 4014) unless the application was allowed to use them
/// in the developer portal.
///
/// ```
/// use lumina_discord::Intents;
///
/// let wanted = Intents::GUILDS | Intents::GUILD_MESSAGES;
/// assert_eq!(wanted.bits(), 1 | 512);
/// assert!(wanted.contains(Intents::GUILDS));
/// assert!(!wanted.is_privileged());
/// assert!((wanted | Intents::MESSAGE_CONTENT).is_privileged());
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Intents(u32);

impl Intents {
    /// Servers, their channels and roles.
    pub const GUILDS: Self = Self(1 << 0);
    /// Members joining, leaving and changing. **Privileged.**
    pub const GUILD_MEMBERS: Self = Self(1 << 1);
    /// Who is in which voice channel.
    pub const GUILD_VOICE_STATES: Self = Self(1 << 7);
    /// What members are doing and whether they are online. **Privileged.**
    pub const GUILD_PRESENCES: Self = Self(1 << 8);
    /// Messages in server channels (without their text, see
    /// [`Intents::MESSAGE_CONTENT`]).
    pub const GUILD_MESSAGES: Self = Self(1 << 9);
    /// Reactions in server channels.
    pub const GUILD_MESSAGE_REACTIONS: Self = Self(1 << 10);
    /// Messages in direct messages.
    pub const DIRECT_MESSAGES: Self = Self(1 << 12);
    /// Reactions in direct messages.
    pub const DIRECT_MESSAGE_REACTIONS: Self = Self(1 << 13);
    /// The text, attachments and embeds of messages. **Privileged.**
    pub const MESSAGE_CONTENT: Self = Self(1 << 15);

    /// Every group that needs Discord's approval.
    const PRIVILEGED: Self =
        Self(Self::GUILD_MEMBERS.0 | Self::GUILD_PRESENCES.0 | Self::MESSAGE_CONTENT.0);

    /// No group at all.
    #[must_use]
    pub const fn none() -> Self {
        Self(0)
    }

    /// The number Discord expects in the identify message.
    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Whether every group in `other` is also in `self`.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Whether any group in `self` needs Discord's approval.
    #[must_use]
    pub const fn is_privileged(self) -> bool {
        self.0 & Self::PRIVILEGED.0 != 0
    }
}

impl BitOr for Intents {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_numbers_are_the_ones_discord_documents() {
        assert_eq!(Intents::GUILDS.bits(), 1);
        assert_eq!(Intents::GUILD_MEMBERS.bits(), 2);
        assert_eq!(Intents::GUILD_VOICE_STATES.bits(), 128);
        assert_eq!(Intents::GUILD_PRESENCES.bits(), 256);
        assert_eq!(Intents::GUILD_MESSAGES.bits(), 512);
        assert_eq!(Intents::GUILD_MESSAGE_REACTIONS.bits(), 1024);
        assert_eq!(Intents::DIRECT_MESSAGES.bits(), 4096);
        assert_eq!(Intents::DIRECT_MESSAGE_REACTIONS.bits(), 8192);
        assert_eq!(Intents::MESSAGE_CONTENT.bits(), 32768);
    }

    #[test]
    fn none_is_empty_and_the_default() {
        assert_eq!(Intents::none(), Intents::default());
        assert_eq!(Intents::none().bits(), 0);
        assert!(!Intents::none().is_privileged());
    }

    #[test]
    fn combining_and_containing() {
        let both = Intents::GUILDS | Intents::DIRECT_MESSAGES;
        assert!(both.contains(Intents::GUILDS));
        assert!(both.contains(Intents::DIRECT_MESSAGES));
        assert!(!both.contains(Intents::GUILD_MESSAGES));
        assert!(both.contains(Intents::none()));
        assert!(!Intents::GUILDS.contains(both));
    }

    #[test]
    fn exactly_three_groups_are_privileged() {
        let all = [
            Intents::GUILDS,
            Intents::GUILD_MEMBERS,
            Intents::GUILD_VOICE_STATES,
            Intents::GUILD_PRESENCES,
            Intents::GUILD_MESSAGES,
            Intents::GUILD_MESSAGE_REACTIONS,
            Intents::DIRECT_MESSAGES,
            Intents::DIRECT_MESSAGE_REACTIONS,
            Intents::MESSAGE_CONTENT,
        ];
        let privileged: Vec<u32> = all
            .into_iter()
            .filter(|intents| intents.is_privileged())
            .map(Intents::bits)
            .collect();
        assert_eq!(privileged, [2, 256, 32768]);
    }
}
