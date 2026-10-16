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
    shamir::Polynomial,
    window::WindowKey,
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

/// A window the pitcher keeps: its shares, key, and addresses.
pub(crate) struct Window {
    w: u64,
    first: u64,
    width: Polynomial,
    length: Polynomial,
    #[cfg_attr(not(test), expect(dead_code))]
    pub(crate) key: WindowKey,
    knock_key: KnockKey,
    sealed_addresses: Vec<u8>,
    /// Live from its first round until this, `knock_lifetime_ms` after the witnessed time of its
    /// last; `None` until that round is emitted.
    ends_ms: Option<i64>,
    answered: bool,
}

impl Publication {
    /// `publish`: a publication with a fresh id whose windows seal `addresses`. Fails when a
    /// round of `window_rounds` shares at these addresses would not fit in one pitch.
    pub fn new(
        parameters: Parameters,
        addresses: Vec<SocketAddr>,
        entropy: &mut dyn Entropy,
    ) -> Result<Self, Failure> {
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

    /// Window `w`, while it is live.
    #[cfg(test)]
    pub(crate) fn window(&self, w: u64) -> Option<&Window> {
        self.windows.iter().find(|window| window.w == w)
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
        self.forget(witnessed_ms);
        // Opened before the round is taken, so the windows have no gaps.
        let window = Window::open(r, &parameters, &self.addresses, entropy)?;
        self.next_round = r + 1;
        self.last_witnessed_ms = Some(witnessed_ms);
        self.windows.push_back(window);
        // Round r is window r's last.
        if let Some(window) = self.windows.iter_mut().find(|window| window.w == r) {
            let lifetime = i64::try_from(parameters.knock_lifetime_ms).unwrap_or(i64::MAX);
            window.ends_ms = Some(witnessed_ms.saturating_add(lifetime));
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
                // Every window kept begins by round r, so those ending at or after it cover it.
                shares: self
                    .windows
                    .iter()
                    .filter(|window| window.w >= r)
                    .map(|window| window.share(y, r))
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
        self.windows
            .iter()
            .filter_map(|window| window.ends_ms)
            .min()
    }

    /// Forgets every window no longer live at `now_ms`, with its key.
    pub fn forget(&mut self, now_ms: i64) {
        self.windows
            .retain(|window| window.ends_ms.is_none_or(|ends| now_ms < ends));
    }

    /// Step 10's `answer` over this publication's live windows: `None` when no live window's key
    /// made `datagram`.
    pub fn answer(&mut self, datagram: &[u8], now_ms: i64) -> Option<Result<Answer, Failure>> {
        self.forget(now_ms);
        self.windows
            .iter_mut()
            .find_map(|window| window.answer(datagram))
    }
}

impl Window {
    /// `open_window(w, addresses)` for the window whose first round is `first`: draws the width
    /// and length polynomials and seals `addresses`.
    fn open(
        first: u64,
        parameters: &Parameters,
        addresses: &[SocketAddr],
        entropy: &mut dyn Entropy,
    ) -> Result<Self, Failure> {
        let width = Polynomial::random(parameters.quorum_dropspot_count - 1, entropy)?;
        let length = Polynomial::random(parameters.round_quorum_count - 1, entropy)?;
        let key = WindowKey::from_scalar(width.at(0) + length.at(0));
        let sealed_addresses = key.seal_addresses(addresses, parameters.dial_address_limit)?;
        Ok(Self {
            w: first + parameters.window_rounds - 1,
            first,
            width,
            length,
            knock_key: KnockKey::new(&key),
            key,
            sealed_addresses,
            ends_ms: None,
            answered: false,
        })
    }

    /// The window's share in a pitch of round `r` for Dropspot index `y`: `width(y + 1)`,
    /// `length(r - first + 1)`, and its sealed addresses.
    pub(crate) fn share(&self, y: u16, r: u64) -> WindowShare {
        WindowShare {
            w: self.w,
            width: self.width.at(u64::from(y) + 1),
            length: self.length.at(r - self.first + 1),
            sealed_addresses: self.sealed_addresses.clone(),
        }
    }

    /// Step 10's `answer` for this window: `None` when `datagram` is not a knock under its key,
    /// and otherwise the catcher's pin, unless the window has already answered a knock.
    fn answer(&mut self, datagram: &[u8]) -> Option<Result<Answer, Failure>> {
        let pin_c = self.knock_key.open_knock(datagram)?;
        if self.answered {
            return Some(Err(Failure::KnockRejected));
        }
        self.answered = true;
        Some(Ok(Answer {
            w: self.w,
            pin_c,
            knock_key: self.knock_key.clone(),
        }))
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

impl fmt::Debug for Window {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Window")
            .field("w", &self.w)
            .field("first", &self.first)
            .field("answered", &self.answered)
            .finish_non_exhaustive()
    }
}
