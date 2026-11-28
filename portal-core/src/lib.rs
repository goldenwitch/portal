// SPDX-License-Identifier: BUSL-1.1
//! Portal's own constructions as pure functions over values and bytes, with no I/O.
#![no_std]

extern crate alloc;

pub mod crypto;
pub mod encoding;
pub mod entropy;
pub mod extensions;
pub mod failure;
pub mod knock;
pub mod manifest;
pub mod observe;
pub mod parameters;
pub mod pitch;
pub mod portal_key;
pub mod publication;
pub mod session;
pub mod shamir;
pub mod window;

#[cfg(test)]
mod discovery_tests;
