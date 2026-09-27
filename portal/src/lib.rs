#![forbid(unsafe_code)]

mod community;
mod manifest;

pub use community::{CommunityManifestError, CommunityManifestIdentity, COMMUNITY_HASH_STRATEGY};
pub use manifest::{
    validate_manifest, CommunityManifest, DropspotEntry, InvalidCommunityManifest, LocalBound,
    ValidationReport,
};
