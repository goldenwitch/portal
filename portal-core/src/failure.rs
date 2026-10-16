//! The local failure categories of the trust contract.

use core::fmt;

/// A local failure, by the category `spec/trust.md` names for it.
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

impl fmt::Display for Failure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidPortalKey => "InvalidPortalKey",
            Self::ClockUnavailable => "ClockUnavailable",
            Self::InvalidMessage => "InvalidMessage",
            Self::InvalidState => "InvalidState",
            Self::DiscoveryAuthenticationFailed => "DiscoveryAuthenticationFailed",
            Self::PeerNotAuthorized => "PeerNotAuthorized",
            Self::PublicationInactive => "PublicationInactive",
            Self::KnockRejected => "KnockRejected",
            Self::CapacityExceeded => "CapacityExceeded",
            Self::DeadlineExceeded => "DeadlineExceeded",
        })
    }
}
