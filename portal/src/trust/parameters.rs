use std::fmt;

use crate::dropspot::MAX_QUORUM_WIDTH as DROPSPOT_MAX_QUORUM_WIDTH;

// authentication.md §Provisioned profile and §Lifecycle policy define the quorum bound and local duration/resource limits.
pub const MAX_QUORUM_WIDTH: u8 = DROPSPOT_MAX_QUORUM_WIDTH as u8;
pub const MAX_PROFILE_DURATION_SECONDS: u64 = 31_536_000;
pub const MAX_RESOURCE_CAP: u32 = 1_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParameterError {
    Zero { field: &'static str },
    OutOfRange { field: &'static str, maximum: u64 },
}

impl fmt::Display for ParameterError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Zero { field } => write!(formatter, "{field} must be positive"),
            Self::OutOfRange { field, maximum } => {
                write!(formatter, "{field} exceeds local limit {maximum}")
            }
        }
    }
}

impl std::error::Error for ParameterError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LifecycleParameters {
    leaf_lifetime_seconds: u64,
    max_peer_leaf_span_seconds: u64,
    publication_lifetime_seconds: u64,
    handshake_budget_seconds: u64,
    max_connection_seconds: u64,
    clock_skew_seconds: u64,
    max_concurrent_handshakes: u32,
    max_active_publications: u32,
    max_buffered_discovery_candidates: u32,
    max_pending_verifications: u32,
}

impl LifecycleParameters {
    #[expect(
        clippy::too_many_arguments,
        reason = "constructor mirrors the fixed lifecycle parameter set"
    )]
    pub fn new(
        leaf_lifetime_seconds: u64,
        max_peer_leaf_span_seconds: u64,
        publication_lifetime_seconds: u64,
        handshake_budget_seconds: u64,
        max_connection_seconds: u64,
        clock_skew_seconds: u64,
        max_concurrent_handshakes: u32,
        max_active_publications: u32,
        max_buffered_discovery_candidates: u32,
        max_pending_verifications: u32,
    ) -> Result<Self, ParameterError> {
        let parameters = Self {
            leaf_lifetime_seconds,
            max_peer_leaf_span_seconds,
            publication_lifetime_seconds,
            handshake_budget_seconds,
            max_connection_seconds,
            clock_skew_seconds,
            max_concurrent_handshakes,
            max_active_publications,
            max_buffered_discovery_candidates,
            max_pending_verifications,
        };
        parameters.validate()?;
        Ok(parameters)
    }

    pub fn validate(&self) -> Result<(), ParameterError> {
        for (field, value) in [
            ("leaf_lifetime_seconds", self.leaf_lifetime_seconds),
            (
                "max_peer_leaf_span_seconds",
                self.max_peer_leaf_span_seconds,
            ),
            (
                "publication_lifetime_seconds",
                self.publication_lifetime_seconds,
            ),
            ("handshake_budget_seconds", self.handshake_budget_seconds),
            ("max_connection_seconds", self.max_connection_seconds),
        ] {
            if value == 0 {
                return Err(ParameterError::Zero { field });
            }
            if value > MAX_PROFILE_DURATION_SECONDS {
                return Err(ParameterError::OutOfRange {
                    field,
                    maximum: MAX_PROFILE_DURATION_SECONDS,
                });
            }
        }
        if self.clock_skew_seconds > MAX_PROFILE_DURATION_SECONDS {
            return Err(ParameterError::OutOfRange {
                field: "clock_skew_seconds",
                maximum: MAX_PROFILE_DURATION_SECONDS,
            });
        }
        for (field, value) in [
            ("max_concurrent_handshakes", self.max_concurrent_handshakes),
            ("max_active_publications", self.max_active_publications),
            (
                "max_buffered_discovery_candidates",
                self.max_buffered_discovery_candidates,
            ),
            ("max_pending_verifications", self.max_pending_verifications),
        ] {
            if value == 0 {
                return Err(ParameterError::Zero { field });
            }
            if value > MAX_RESOURCE_CAP {
                return Err(ParameterError::OutOfRange {
                    field,
                    maximum: u64::from(MAX_RESOURCE_CAP),
                });
            }
        }
        Ok(())
    }

    pub const fn leaf_lifetime_seconds(&self) -> u64 {
        self.leaf_lifetime_seconds
    }

    pub const fn max_peer_leaf_span_seconds(&self) -> u64 {
        self.max_peer_leaf_span_seconds
    }

    pub const fn publication_lifetime_seconds(&self) -> u64 {
        self.publication_lifetime_seconds
    }

    pub const fn handshake_budget_seconds(&self) -> u64 {
        self.handshake_budget_seconds
    }

    pub const fn max_connection_seconds(&self) -> u64 {
        self.max_connection_seconds
    }

    pub const fn clock_skew_seconds(&self) -> u64 {
        self.clock_skew_seconds
    }

    pub const fn max_concurrent_handshakes(&self) -> u32 {
        self.max_concurrent_handshakes
    }

    pub const fn max_active_publications(&self) -> u32 {
        self.max_active_publications
    }

    pub const fn max_buffered_discovery_candidates(&self) -> u32 {
        self.max_buffered_discovery_candidates
    }

    pub const fn max_pending_verifications(&self) -> u32 {
        self.max_pending_verifications
    }
}

impl Default for LifecycleParameters {
    fn default() -> Self {
        Self::new(3_600, 86_400, 3_600, 30, 3_600, 30, 64, 64, 4_096, 256)
            .expect("default lifecycle parameters are valid")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trust::{ChannelGrant, ChannelGrantError};

    #[test]
    fn grant_and_lifecycle_boundaries_reject_invalid_values() {
        assert!(ChannelGrant::new("audit", "portal.test", [0x11; 32], 1, [0; 32], [1; 32]).is_ok());
        assert!(ChannelGrant::new("audit", "portal.test", [0x11; 32], 4, [0; 32], [1; 32]).is_ok());
        assert_eq!(
            ChannelGrant::new("audit", "portal.test", [0x11; 32], 0, [0; 32], [1; 32]),
            Err(ChannelGrantError::InvalidQuorumWidth { actual: 0 })
        );
        assert_eq!(
            ChannelGrant::new("audit", "portal.test", [0x11; 32], 5, [0; 32], [1; 32]),
            Err(ChannelGrantError::InvalidQuorumWidth { actual: 5 })
        );
        assert_eq!(
            LifecycleParameters::new(0, 1, 1, 1, 1, 0, 1, 1, 1, 1),
            Err(ParameterError::Zero {
                field: "leaf_lifetime_seconds"
            })
        );
        assert_eq!(
            LifecycleParameters::new(1, 1, 1, 1, 1, 0, 0, 1, 1, 1),
            Err(ParameterError::Zero {
                field: "max_concurrent_handshakes"
            })
        );
    }
}
