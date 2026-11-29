// SPDX-License-Identifier: BUSL-1.1
//! Contracts (`proposals/contracts.md`): typed messages over a portal, agreed through the
//! community's and the group's extensions. Optional: Portal knows nothing of this crate.
//!
//! ```no_run
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! use portal::{Find, Member};
//! use portal_contracts::{Contract, bridge};
//!
//! bridge! {
//!     #[message = "sum"]
//!     pub struct Sum { pub a: u64, pub b: u64 }
//! }
//!
//! let member = Member::turn("portal.key")?;
//! let mut handlers = Contract::of(member.key())?.handlers();
//! handlers.on_request(|sum: Sum| async move { sum.a + sum.b })?;
//! let peer = handlers.run(member.connect(Find::catch())?);
//! let total: u64 = peer.request(&Sum { a: 1, b: 2 }).await?;
//! # Ok(()) }
//! ```
#![forbid(unsafe_code)]

mod bridge;
mod contract;
mod runtime;
mod types;

use std::{error::Error as StdError, fmt};

pub use bridge::{Bridge, Bytes, Message};
pub use contract::{
    Behavior, COMMUNITY_EXTENSION, CommunityContract, Contract, GROUP_EXTENSION, GroupContract,
    MessageType,
};
pub use runtime::{Handlers, Peer, Stream};
pub use types::{CodecError, Field, Type, Value, Variant};

/// Why a contract cannot be read, opened, or bound to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContractError {
    /// The group has no `contract-group` extension.
    NoGroupContract,
    /// A contract document is outside its form.
    Document(String),
    /// The group contract does not fit inside the community's.
    Misfit(String),
    /// A Rust type does not fit the contract.
    Mismatch(String),
}

impl fmt::Display for ContractError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoGroupContract => write!(formatter, "the group has no {GROUP_EXTENSION}"),
            Self::Document(detail) => formatter.write_str(detail),
            Self::Misfit(detail) => write!(formatter, "the group contract does not fit: {detail}"),
            Self::Mismatch(detail) => formatter.write_str(detail),
        }
    }
}

impl StdError for ContractError {}

/// Why sending to, or running with, a peer failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// A Rust type does not fit the contract.
    Mismatch(String),
    /// A value does not encode as its type, such as text past its bound.
    Codec(CodecError),
    /// This side closed, or the peer can no longer answer.
    Closed,
    /// The peer has no handler for the request.
    Unhandled,
    /// The peer broke the contract, and the portal was abandoned.
    Broken(String),
    /// The stream failed.
    Io(String),
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Mismatch(detail) | Self::Broken(detail) | Self::Io(detail) => {
                formatter.write_str(detail)
            }
            Self::Codec(error) => write!(formatter, "{error}"),
            Self::Closed => formatter.write_str("the contract is closed"),
            Self::Unhandled => formatter.write_str("the peer has no handler for the request"),
        }
    }
}

impl StdError for Error {}
