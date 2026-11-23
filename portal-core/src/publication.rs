//! Step 4's publication.

use alloc::{collections::VecDeque, vec::Vec};
use core::{fmt, net::SocketAddr};

use zeroize::Zeroizing;

use crate::{
    encoding,
    entropy::{self, Entropy},
    failure::Failure,
    knock::{KnockKey, Pin},
    parameters::Parameters,
    pitch::{self, PUBLICATION_ID_BYTES, RoundData, SALT_BYTES, WindowShare},
    shamir::Sharing,
    window::WindowKey,
};

/// Step 4's `Round`, with each pitch sealed for its index.
pub struct Round {
    pub r: u64,
    pub witnessed_ms: i64,
    pub pitches: Vec<(u16, Vec<u8>)>,
}

/// A knock a live window answered, with the knock key that vouches for the reply.
pub struct Answer {
    pub w: u64,
    pub pin_c: Pin,
    pub knock_key: KnockKey,
}

pub struct Publication {
    id: [u8; PUBLICATION_ID_BYTES],
    parameters: Parameters,
    addresses: Vec<SocketAddr>,
    next_round: u64,
    last_witnessed_ms: Option<i64>,
    /// Live windows in order of `w`.
    windows: VecDeque<Window>,
}

/// A window the pitcher keeps.
pub(crate) struct Window {
    w: u64,
    first: u64,
    width: Sharing,
    length: Sharing,
    knock_key: KnockKey,
    sealed_addresses: Vec<u8>,
    /// When the window stops being live; `None` until its last round is emitted.
    ends_ms: Option<i64>,
    answered: bool,
}

impl Publication {
    /// Step 4's `publish` for `addresses`. It also fails, before any round, when a round of
    /// `window_rounds` shares at these addresses would not fit in one pitch: every round from
    /// `window_rounds - 1` on carries that many, so `emit` would fail each of them.
    pub fn new(
        parameters: Parameters,
        addresses: Vec<SocketAddr>,
        entropy: &mut dyn Entropy,
    ) -> Result<Self, Failure> {
        let sealed = encoding::addresses(&addresses, parameters.dial_address_limit)?.len()
            + parameters.protocol.addresses.tag_bytes();
        // Step 5's `window_share`: two scalars and `Prefixed(sealed_addresses)`.
        let share = 32 + 32 + 4 + sealed;
        // `round_data` also leads with the publication id, `U64(r)`, and `I64(witnessed_ms)`.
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

    pub fn id(&self) -> &[u8; PUBLICATION_ID_BYTES] {
        &self.id
    }

    /// Window `w`, while it is live.
    #[cfg(test)]
    pub(crate) fn window(&self, w: u64) -> Option<&Window> {
        self.windows.iter().find(|window| window.w == w)
    }

    /// Step 4's `emit`.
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
        // Step 4 has each round's witnessed time later than the previous round's.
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
    /// Step 4's `open_window` for the window whose first round is `first`.
    fn open(
        first: u64,
        parameters: &Parameters,
        addresses: &[SocketAddr],
        entropy: &mut dyn Entropy,
    ) -> Result<Self, Failure> {
        let shamir = &parameters.protocol.window_key;
        let width_secret = Zeroizing::new(shamir.field.random(entropy)?);
        let width = shamir.split(&width_secret, parameters.quorum_dropspot_count, entropy)?;
        let length_secret = Zeroizing::new(shamir.field.random(entropy)?);
        let length = shamir.split(&length_secret, parameters.round_quorum_count, entropy)?;
        let key = WindowKey::from_scalar(*width_secret + *length_secret);
        let sealed_addresses = key.seal_addresses(addresses, parameters)?;
        Ok(Self {
            w: first + parameters.window_rounds - 1,
            first,
            width,
            length,
            knock_key: KnockKey::new(&key, &parameters.protocol),
            sealed_addresses,
            ends_ms: None,
            answered: false,
        })
    }

    /// The window's share in a pitch of round `r` for Dropspot index `y`.
    pub(crate) fn share(&self, y: u16, r: u64) -> WindowShare {
        WindowShare {
            w: self.w,
            width: self.width.share(u64::from(y) + 1),
            length: self.length.share(r - self.first + 1),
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
