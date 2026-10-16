//! Step 4's publication: rounds on one axis, each carrying shares of every window that covers
//! it, sealed by Step 5 for the Dropspots the round writes.

use alloc::{collections::VecDeque, vec::Vec};
use core::{fmt, net::SocketAddr};

use crate::{
    crypto, encoding,
    entropy::{self, Entropy},
    failure::Failure,
    knock::{KnockKey, Pin},
    parameters::Parameters,
    pitch::{self, RoundData, SALT_BYTES, WindowShare},
    window::Window,
};

/// One round: its number, witnessed time, and one pitch for each chosen Dropspot index.
pub struct Round {
    pub r: u64,
    pub witnessed_ms: i64,
    pub pitches: Vec<(u16, Vec<u8>)>,
}

/// A knock a live window answered: the window, the catcher's pin, and the window's knock key,
/// which vouches for the reply.
pub struct Answer {
    pub w: u64,
    pub pin_c: Pin,
    pub knock_key: KnockKey,
}

/// The pitcher's publication: its id, its next round, and its live windows.
pub struct Publication {
    id: [u8; 32],
    parameters: Parameters,
    addresses: Vec<SocketAddr>,
    next_round: u64,
    last_witnessed_ms: Option<i64>,
    /// Live windows in order of `w`.
    windows: VecDeque<Window>,
}

impl Publication {
    /// `publish`: a publication with a fresh id whose windows seal `addresses`. Fails when a
    /// round of `window_rounds` shares at these addresses would not fit in one pitch.
    pub fn new(
        parameters: Parameters,
        addresses: Vec<SocketAddr>,
        entropy: &mut dyn Entropy,
    ) -> Result<Self, Failure> {
        encoding::check_addresses(&addresses, parameters.dial_address_limit)?;
        let sealed = encoding::addresses(&addresses, parameters.dial_address_limit)?.len()
            + crypto::TAG_BYTES;
        let share = 32 + 32 + 4 + sealed;
        let fits = u128::from(parameters.window_rounds) * share as u128 + 48
            <= parameters.round_data_capacity() as u128;
        if !fits {
            return Err(Failure::CapacityExceeded);
        }
        Ok(Self {
            id: entropy::bytes(entropy)?,
            parameters,
            addresses,
            next_round: 0,
            last_witnessed_ms: None,
            windows: VecDeque::new(),
        })
    }

    pub fn id(&self) -> &[u8; 32] {
        &self.id
    }

    pub fn next_round(&self) -> u64 {
        self.next_round
    }

    /// The live windows, in order of `w`.
    pub fn windows(&self) -> impl Iterator<Item = &Window> {
        self.windows.iter()
    }

    /// `emit`: opens the window this round begins and seals one pitch for each of
    /// `dropspots_written_per_round` Dropspot indices chosen uniformly at random.
    pub fn emit(
        &mut self,
        group_key: &[u8; 32],
        witnessed_ms: i64,
        entropy: &mut dyn Entropy,
    ) -> Result<Round, Failure> {
        let parameters = self.parameters;
        let r = self.next_round;
        // A publication ends before round 2^64 - window_rounds.
        if r > u64::MAX - parameters.window_rounds {
            return Err(Failure::PublicationInactive);
        }
        if self
            .last_witnessed_ms
            .is_some_and(|last| witnessed_ms <= last)
        {
            return Err(Failure::ClockUnavailable);
        }
        self.next_round = r + 1;
        self.last_witnessed_ms = Some(witnessed_ms);

        let w = r + parameters.window_rounds - 1;
        let window = Window::open(w, &parameters, &self.addresses, entropy)?;
        self.windows.push_back(window);
        for window in &mut self.windows {
            window.witness(r, witnessed_ms);
        }

        let covering: Vec<&Window> = self
            .windows
            .iter()
            .filter(|window| window.covers(r))
            .collect();
        let expected = pitch::covering_windows(r, parameters.window_rounds)
            .expect("r is below the publication's last round");
        if !covering.iter().map(|window| window.number()).eq(expected) {
            return Err(Failure::InvalidState);
        }

        let indices = entropy::distinct_below(
            entropy,
            parameters.dropspot_count,
            parameters.dropspots_written_per_round,
        )?;
        let mut pitches = Vec::with_capacity(indices.len());
        for index in indices {
            let y = u16::try_from(index).expect("Dropspot indices fit in U16");
            let data = RoundData {
                publication_id: self.id,
                r,
                witnessed_ms,
                shares: covering
                    .iter()
                    .map(|window| WindowShare {
                        w: window.number(),
                        width: window.width_share(y),
                        length: window.length_share(r),
                        sealed_addresses: window.sealed_addresses().to_vec(),
                    })
                    .collect(),
            };
            let salt = entropy::bytes::<SALT_BYTES>(entropy)?;
            pitches.push((y, pitch::seal(group_key, y, salt, &data, &parameters)?));
        }
        Ok(Round {
            r,
            witnessed_ms,
            pitches,
        })
    }

    /// When the next of its windows stops being live, if any has emitted its last round.
    pub fn next_window_end_ms(&self) -> Option<i64> {
        let lifetime = self.parameters.knock_lifetime_ms;
        self.windows
            .iter()
            .filter_map(|window| window.ends_ms(lifetime))
            .min()
    }

    /// Forgets every window no longer live at `now_ms`, with its key.
    pub fn forget(&mut self, now_ms: i64) {
        let lifetime = self.parameters.knock_lifetime_ms;
        self.windows
            .retain(|window| window.is_live(now_ms, lifetime));
    }

    /// Step 10's `answer` over this publication's live windows: `None` when no live window's key
    /// made `datagram`.
    pub fn answer(&mut self, datagram: &[u8], now_ms: i64) -> Option<Result<Answer, Failure>> {
        let lifetime = self.parameters.knock_lifetime_ms;
        self.windows
            .iter_mut()
            .filter(|window| window.is_live(now_ms, lifetime))
            .find_map(|window| {
                let w = window.number();
                window.answer(datagram).map(|answered| {
                    answered.map(|(pin_c, knock_key)| Answer {
                        w,
                        pin_c,
                        knock_key,
                    })
                })
            })
    }
}

impl fmt::Debug for Publication {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Publication")
            .field("next_round", &self.next_round)
            .field("windows", &self.windows)
            .finish_non_exhaustive()
    }
}
