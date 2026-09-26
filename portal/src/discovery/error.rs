use std::{error::Error, fmt};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DiscoveryError {
    UnsupportedVersion,
    InvalidMessage,
    DiscoveryAuthenticationFailed,
    PeerNotAuthorized,
    PublicationInactive,
    CapacityExceeded,
    EntropyUnavailable,
    InvalidConfiguration,
}

impl fmt::Debug for DiscoveryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::UnsupportedVersion => "UnsupportedVersion",
            Self::InvalidMessage => "InvalidMessage",
            Self::DiscoveryAuthenticationFailed => "DiscoveryAuthenticationFailed",
            Self::PeerNotAuthorized => "PeerNotAuthorized",
            Self::PublicationInactive => "PublicationInactive",
            Self::CapacityExceeded => "CapacityExceeded",
            Self::EntropyUnavailable => "EntropyUnavailable",
            Self::InvalidConfiguration => "InvalidConfiguration",
        })
    }
}

impl fmt::Display for DiscoveryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::UnsupportedVersion => "discovery message version is unsupported",
            Self::InvalidMessage => "discovery message is invalid",
            Self::DiscoveryAuthenticationFailed => "discovery authentication failed",
            Self::PeerNotAuthorized => "discovery peer is not authorized",
            Self::PublicationInactive => "discovery publication is inactive",
            Self::CapacityExceeded => "discovery resource capacity was exceeded",
            Self::EntropyUnavailable => "discovery entropy is unavailable",
            Self::InvalidConfiguration => "discovery configuration is invalid",
        })
    }
}

impl Error for DiscoveryError {}
