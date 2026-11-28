// SPDX-License-Identifier: BUSL-1.1
use core::fmt;

/// A local failure, by the category `spec/trust.md` names for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Failure {
    InvalidPortalKey,
    ClockUnavailable,
    InvalidMessage,
    InvalidState,
    PeerNotAuthorized,
    PublicationInactive,
    KnockRejected,
    CapacityExceeded,
    DeadlineExceeded,
}

/// The category's name, as `spec/trust.md` spells it.
impl fmt::Display for Failure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, formatter)
    }
}
