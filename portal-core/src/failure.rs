//! The local failure categories of `spec/trust.md`.

use core::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Failure {
    InvalidPortalKey,
    ClockUnavailable,
    InvalidMessage,
    InvalidState,
    DiscoveryAuthenticationFailed,
    PeerNotAuthorized,
    PublicationInactive,
    KnockRejected,
    CapacityExceeded,
    DeadlineExceeded,
}

/// The category's name, as the trust contract spells it.
impl fmt::Display for Failure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, formatter)
    }
}
