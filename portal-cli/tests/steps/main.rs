// SPDX-License-Identifier: BUSL-1.1
//! Step tests: each module is named after its step's file.

#[path = "../support/mod.rs"]
mod support;

mod s01_mint_community;
mod s02_mint_portal;
mod s03_turn_portal_key;
mod s04_publish;
mod s05_seal_pitches;
mod s06_write_and_store;
mod s07_poll;
mod s08_open_slots;
mod s09_observe_and_hand_off;
mod s10_knock;
mod s11_handshake;
mod s12_session;
