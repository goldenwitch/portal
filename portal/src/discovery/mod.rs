mod codec;
mod error;
mod packet;
mod publication;

pub use codec::{AuthenticatedDiscovery, PortalChannelCodec};
pub use error::DiscoveryError;
pub use packet::{DISCOVERY_PACKET_BYTES, MAX_BOOTSTRAP_BYTES, MAX_MESSAGE_BYTES, PDP_MAGIC};
pub use publication::{Publication, PublicationHandle, PublicationRegistry};
