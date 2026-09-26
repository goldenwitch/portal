use crate::trust::CHANNEL_SECRET_LENGTH;
use crate::{ChannelGrant, MAX_QUORUM_WIDTH};

pub const PORTAL_CHANNEL_KEY_LENGTH: usize = CHANNEL_SECRET_LENGTH;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelError {
    EmptyId,
    EmptyDomain,
    TextTooLong { field: &'static str, actual: usize },
    InvalidKeyLength { actual: usize },
    InvalidRequiredRounds,
    EntropyUnavailable,
}

impl std::fmt::Display for ChannelError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyId => formatter.write_str("portal channel id is empty"),
            Self::EmptyDomain => formatter.write_str("portal channel domain is empty"),
            Self::TextTooLong { field, actual } => write!(
                formatter,
                "portal channel {field} has {actual} bytes; maximum is 255"
            ),
            Self::InvalidKeyLength { actual } => write!(
                formatter,
                "portal channel key has {actual} bytes, expected {PORTAL_CHANNEL_KEY_LENGTH}"
            ),
            Self::InvalidRequiredRounds => {
                write!(
                    formatter,
                    "portal channel requires 1..={MAX_QUORUM_WIDTH} decryption rounds"
                )
            }
            Self::EntropyUnavailable => {
                formatter.write_str("portal channel entropy is unavailable")
            }
        }
    }
}

impl std::error::Error for ChannelError {}

#[derive(Clone, PartialEq, Eq)]
pub struct PortalChannel {
    id: String,
    domain: String,
    key: [u8; PORTAL_CHANNEL_KEY_LENGTH],
    required_rounds: usize,
    generation: u64,
}

impl std::fmt::Debug for PortalChannel {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PortalChannel")
            .field("id", &self.id)
            .field("domain", &self.domain)
            .field("key", &"<redacted>")
            .field("required_rounds", &self.required_rounds)
            .field("generation", &self.generation)
            .finish()
    }
}

impl PortalChannel {
    pub fn new(
        id: impl Into<String>,
        domain: impl Into<String>,
        key: impl AsRef<[u8]>,
        required_rounds: usize,
    ) -> Result<Self, ChannelError> {
        let id = id.into();
        let domain = domain.into();
        if id.is_empty() {
            return Err(ChannelError::EmptyId);
        }
        if domain.is_empty() {
            return Err(ChannelError::EmptyDomain);
        }
        if id.len() > 255 {
            return Err(ChannelError::TextTooLong {
                field: "id",
                actual: id.len(),
            });
        }
        if domain.len() > 255 {
            return Err(ChannelError::TextTooLong {
                field: "domain",
                actual: domain.len(),
            });
        }
        if !(1..=MAX_QUORUM_WIDTH).contains(&required_rounds) {
            return Err(ChannelError::InvalidRequiredRounds);
        }
        let key = key.as_ref();
        if key.len() != PORTAL_CHANNEL_KEY_LENGTH {
            return Err(ChannelError::InvalidKeyLength { actual: key.len() });
        }
        let mut key_bytes = [0u8; PORTAL_CHANNEL_KEY_LENGTH];
        key_bytes.copy_from_slice(key);
        Ok(Self {
            id,
            domain,
            key: key_bytes,
            required_rounds,
            generation: 0,
        })
    }

    pub fn from_grant(grant: &ChannelGrant) -> Self {
        Self {
            id: grant.channel_id().to_owned(),
            domain: grant.domain().to_owned(),
            key: *grant.secret_bytes(),
            required_rounds: grant.quorum_width() as usize,
            generation: 0,
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn domain(&self) -> &str {
        &self.domain
    }

    pub const fn required_rounds(&self) -> usize {
        self.required_rounds
    }

    pub(crate) const fn key_bytes(&self) -> &[u8; PORTAL_CHANNEL_KEY_LENGTH] {
        &self.key
    }

    pub fn with_generation(mut self, generation: u64) -> Self {
        self.generation = generation;
        self
    }

    pub const fn generation(&self) -> u64 {
        self.generation
    }

    pub fn with_random_generation(mut self) -> Result<Self, ChannelError> {
        let mut generation = [0u8; 8];
        getrandom::fill(&mut generation).map_err(|_| ChannelError::EntropyUnavailable)?;
        self.generation = u64::from_le_bytes(generation);
        Ok(self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContinuousDecryption {
    required_rounds: usize,
    streak: usize,
    last_round: Option<u64>,
    last_generation: Option<u64>,
}

impl ContinuousDecryption {
    pub fn new(required_rounds: usize) -> Result<Self, ChannelError> {
        if required_rounds == 0 {
            return Err(ChannelError::InvalidRequiredRounds);
        }
        Ok(Self {
            required_rounds,
            streak: 0,
            last_round: None,
            last_generation: None,
        })
    }

    pub(crate) fn accept(&mut self, authenticated: bool) -> bool {
        if authenticated {
            self.streak = self.streak.saturating_add(1);
        } else {
            self.streak = 0;
            self.last_round = None;
            self.last_generation = None;
        }
        self.complete()
    }

    pub fn accepts_generation_round(&self, generation: u64, round: u64) -> bool {
        match (self.last_generation, self.last_round) {
            (None, None) => true,
            (Some(last_generation), _) if generation > last_generation => true,
            (Some(last_generation), Some(last_round)) if generation == last_generation => {
                last_round
                    .checked_add(1)
                    .is_some_and(|next_round| round == next_round)
            }
            _ => false,
        }
    }

    pub fn next_generation_round(&self) -> Option<(u64, u64)> {
        self.last_generation
            .zip(self.last_round)
            .and_then(|(generation, round)| round.checked_add(1).map(|next| (generation, next)))
    }

    pub fn last_generation_round(&self) -> Option<(u64, u64)> {
        self.last_generation.zip(self.last_round)
    }

    pub fn accept_generation_round(
        &mut self,
        generation: u64,
        round: u64,
        authenticated: bool,
    ) -> bool {
        if !authenticated {
            self.streak = 0;
            self.last_round = None;
            self.last_generation = None;
            return false;
        }
        if !self.accepts_generation_round(generation, round) {
            return self.complete();
        }
        if self.last_generation.is_none()
            || self
                .last_generation
                .is_some_and(|last_generation| generation > last_generation)
        {
            self.streak = 1;
        } else {
            self.streak = self.streak.saturating_add(1);
        }
        self.last_generation = Some(generation);
        self.last_round = Some(round);
        self.complete()
    }

    pub const fn streak(&self) -> usize {
        self.streak
    }

    pub const fn required_rounds(&self) -> usize {
        self.required_rounds
    }

    pub const fn complete(&self) -> bool {
        self.streak >= self.required_rounds
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portal_channel_validates_width_and_text_boundaries() {
        let channel =
            |required_rounds| PortalChannel::new("target", "domain", [0x11; 32], required_rounds);

        assert_eq!(channel(0), Err(ChannelError::InvalidRequiredRounds));
        assert!(channel(1).is_ok());
        assert!(channel(4).is_ok());
        assert_eq!(channel(5), Err(ChannelError::InvalidRequiredRounds));
        assert_eq!(
            PortalChannel::new("a".repeat(256), "domain", [0x11; 32], 1),
            Err(ChannelError::TextTooLong {
                field: "id",
                actual: 256,
            })
        );
        assert_eq!(
            PortalChannel::new("target", "d".repeat(256), [0x11; 32], 1),
            Err(ChannelError::TextTooLong {
                field: "domain",
                actual: 256,
            })
        );
        assert!(PortalChannel::new("é".repeat(127), "domain", [0x11; 32], 1).is_ok());
        assert_eq!(
            PortalChannel::new("target", "é".repeat(128), [0x11; 32], 1),
            Err(ChannelError::TextTooLong {
                field: "domain",
                actual: 256,
            })
        );
    }

    #[test]
    fn continuous_decryption_requires_an_unbroken_streak() {
        let mut decryption = ContinuousDecryption::new(3).unwrap();

        assert!(!decryption.accept(true));
        assert!(!decryption.accept(true));
        assert!(decryption.accept(true));
        assert_eq!(decryption.streak(), 3);
        assert!(!decryption.accept(false));
        assert_eq!(decryption.streak(), 0);
        assert!(!decryption.complete());
    }

    #[test]
    fn continuous_decryption_transition_table_matches_the_predicate() {
        struct Transition {
            generation: u64,
            round: u64,
            authenticated: bool,
            predicate: bool,
            complete: bool,
            streak: usize,
            last: Option<(u64, u64)>,
        }

        let transitions = [
            Transition {
                generation: 10,
                round: 20,
                authenticated: true,
                predicate: true,
                complete: false,
                streak: 1,
                last: Some((10, 20)),
            },
            Transition {
                generation: 10,
                round: 20,
                authenticated: true,
                predicate: false,
                complete: false,
                streak: 1,
                last: Some((10, 20)),
            },
            Transition {
                generation: 10,
                round: 22,
                authenticated: true,
                predicate: false,
                complete: false,
                streak: 1,
                last: Some((10, 20)),
            },
            Transition {
                generation: 10,
                round: 19,
                authenticated: true,
                predicate: false,
                complete: false,
                streak: 1,
                last: Some((10, 20)),
            },
            Transition {
                generation: 10,
                round: 21,
                authenticated: true,
                predicate: true,
                complete: true,
                streak: 2,
                last: Some((10, 21)),
            },
            Transition {
                generation: 9,
                round: 0,
                authenticated: true,
                predicate: false,
                complete: true,
                streak: 2,
                last: Some((10, 21)),
            },
            Transition {
                generation: 11,
                round: 0,
                authenticated: true,
                predicate: true,
                complete: false,
                streak: 1,
                last: Some((11, 0)),
            },
            Transition {
                generation: 11,
                round: 1,
                authenticated: false,
                predicate: true,
                complete: false,
                streak: 0,
                last: None,
            },
            Transition {
                generation: u64::MAX,
                round: u64::MAX,
                authenticated: true,
                predicate: true,
                complete: false,
                streak: 1,
                last: Some((u64::MAX, u64::MAX)),
            },
            Transition {
                generation: u64::MAX,
                round: u64::MAX,
                authenticated: true,
                predicate: false,
                complete: false,
                streak: 1,
                last: Some((u64::MAX, u64::MAX)),
            },
        ];
        let mut decryption = ContinuousDecryption::new(2).unwrap();

        for transition in transitions {
            assert_eq!(
                decryption.accepts_generation_round(transition.generation, transition.round),
                transition.predicate
            );
            let completed = decryption.accept_generation_round(
                transition.generation,
                transition.round,
                transition.authenticated,
            );
            assert_eq!(completed, transition.complete);
            assert_eq!(decryption.streak(), transition.streak);
            assert_eq!(decryption.last_generation_round(), transition.last);
        }
        assert_eq!(decryption.next_generation_round(), None);
    }
}
