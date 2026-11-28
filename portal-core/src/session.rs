// SPDX-License-Identifier: BUSL-1.1
//! Step 12's session key, agreement key, `Hello`, and `rejoin_key`.

use core::fmt;

use zeroize::Zeroizing;

use crate::{
    crypto::{AgreementKey, KeyPair, PUBLIC_KEY_BYTES, SIGNATURE_BYTES, X25519},
    entropy::Entropy,
    failure::Failure,
    knock::Pins,
    manifest::{MacRole, Protocol, SignRole},
};

/// A session key's public key, which names one side of a session.
pub type SessionPublic = [u8; PUBLIC_KEY_BYTES];

/// The length of a `Hello`: two public keys and a signature.
pub const HELLO_BYTES: usize = 2 * PUBLIC_KEY_BYTES + SIGNATURE_BYTES;

/// The Protocol block's `data_limit_bytes`: the most bytes of a stream one `Data` carries.
pub const DATA_LIMIT_BYTES: usize = 16_384;

/// The two public keys a `Hello` carries: the far side of a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Peer {
    /// `session_public`.
    pub session: SessionPublic,
    /// `agreement_public`.
    pub agreement: [u8; PUBLIC_KEY_BYTES],
}

/// One side's session key and agreement key, with the roles they serve.
pub struct SessionKey {
    key: KeyPair,
    public: SessionPublic,
    agreement: AgreementKey,
    session: SignRole,
    session_agreement: X25519,
    rejoin_key: MacRole,
}

impl SessionKey {
    /// Draws a fresh session key and agreement key from secure entropy.
    pub fn generate(protocol: &Protocol, entropy: &mut dyn Entropy) -> Result<Self, Failure> {
        let key = protocol.session.key_pair(entropy)?;
        Ok(Self {
            public: key.public(),
            key,
            agreement: protocol.session_agreement.key_pair(entropy)?,
            session: protocol.session,
            session_agreement: protocol.session_agreement,
            rejoin_key: protocol.rejoin_key,
        })
    }

    /// `session_public`.
    pub fn public(&self) -> &SessionPublic {
        &self.public
    }

    /// The two public keys this side's `Hello` carries: what it is to its peer.
    pub fn public_keys(&self) -> Peer {
        Peer {
            session: self.public,
            agreement: *self.agreement.public(),
        }
    }

    /// Step 12's `Hello` for the tunnel with `pins`.
    pub fn hello(&self, pins: &Pins) -> [u8; HELLO_BYTES] {
        let agreement = self.agreement.public();
        let signature = self
            .session
            .sign(&self.key, &[&pins.catcher, &pins.pitcher, agreement]);
        let mut hello = [0; HELLO_BYTES];
        let (public, rest) = hello.split_at_mut(PUBLIC_KEY_BYTES);
        let (agreed, signed) = rest.split_at_mut(PUBLIC_KEY_BYTES);
        public.copy_from_slice(&self.public);
        agreed.copy_from_slice(agreement);
        signed.copy_from_slice(&signature);
        hello
    }

    /// The far side `hello` names, when it is a `Hello` of another session key that verifies on
    /// the tunnel with `pins`: `join`, up to the session's peer.
    pub fn open_hello(&self, pins: &Pins, hello: &[u8]) -> Option<Peer> {
        let (session, rest) = hello.split_at_checked(PUBLIC_KEY_BYTES)?;
        let (agreement, signature) = rest.split_at_checked(PUBLIC_KEY_BYTES)?;
        let peer = Peer {
            session: session.try_into().ok()?,
            agreement: agreement.try_into().ok()?,
        };
        let signature: &[u8; SIGNATURE_BYTES] = signature.try_into().ok()?;
        // A side's own `Hello`, sent back to it, verifies; it joins nothing.
        if peer.session == self.public {
            return None;
        }
        self.session
            .verifies(
                &peer.session,
                &[&pins.catcher, &pins.pitcher, &peer.agreement],
                signature,
            )
            .then_some(peer)
    }

    /// Step 12's `rejoin_key` with `peer`, under `group_key`: the key that takes `group_key`'s
    /// place once the session has started. `None` when `peer`'s agreement key agrees on
    /// nothing.
    pub fn rejoin_key(&self, peer: &Peer, group_key: &[u8; 32]) -> Option<Zeroizing<[u8; 32]>> {
        let agreed = self
            .session_agreement
            .agree(&self.agreement, &peer.agreement)?;
        // Both sides write the two session keys in one order.
        let (lesser, greater) = if self.public <= peer.session {
            (&self.public, &peer.session)
        } else {
            (&peer.session, &self.public)
        };
        Some(self.rejoin_key.mac(group_key, &[&*agreed, lesser, greater]))
    }
}

impl fmt::Debug for SessionKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SessionKey([REDACTED])")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{entropy::testing::Seeded, manifest::tests::protocol};

    const GROUP_KEY: [u8; 32] = [5; 32];

    fn key(seed: u64) -> SessionKey {
        SessionKey::generate(&protocol(), &mut Seeded(seed)).unwrap()
    }

    fn peer(key: &SessionKey) -> Peer {
        key.public_keys()
    }

    fn pins(tunnel: u8) -> Pins {
        Pins {
            catcher: [tunnel; 32],
            pitcher: [!tunnel; 32],
        }
    }

    #[test]
    fn a_hello_opens_only_on_the_tunnel_it_was_made_for() {
        let (here, there) = (key(1), key(2));
        let hello = there.hello(&pins(7));
        assert_eq!(here.open_hello(&pins(7), &hello), Some(peer(&there)));

        // Another tunnel, or the same pins the other way around.
        assert_eq!(here.open_hello(&pins(8), &hello), None);
        let swapped = Pins {
            catcher: pins(7).pitcher,
            pitcher: pins(7).catcher,
        };
        assert_eq!(here.open_hello(&swapped, &hello), None);
    }

    #[test]
    fn a_hello_names_only_the_keys_its_signature_covers() {
        let (here, there, other) = (key(1), key(2), key(3));
        let hello = there.hello(&pins(7));

        // The peer's session key over another key's signature.
        let mut renamed = other.hello(&pins(7));
        renamed[..PUBLIC_KEY_BYTES].copy_from_slice(there.public());
        assert_eq!(here.open_hello(&pins(7), &renamed), None);
        // The peer's `Hello` with another agreement key in it.
        let mut regrafted = hello;
        regrafted[PUBLIC_KEY_BYTES..2 * PUBLIC_KEY_BYTES].copy_from_slice(other.agreement.public());
        assert_eq!(here.open_hello(&pins(7), &regrafted), None);

        let mut tampered = hello;
        tampered[HELLO_BYTES - 1] ^= 1;
        assert_eq!(here.open_hello(&pins(7), &tampered), None);
        assert_eq!(here.open_hello(&pins(7), &hello[..HELLO_BYTES - 1]), None);
        let mut longer = hello.to_vec();
        longer.push(0);
        assert_eq!(here.open_hello(&pins(7), &longer), None);
    }

    #[test]
    fn a_side_never_joins_on_its_own_hello() {
        let here = key(1);
        assert_eq!(here.open_hello(&pins(7), &here.hello(&pins(7))), None);
    }

    #[test]
    fn only_a_sessions_two_ends_derive_its_rejoin_key() {
        let (here, there, other) = (key(1), key(2), key(3));
        let shared = here.rejoin_key(&peer(&there), &GROUP_KEY).unwrap();
        assert_eq!(
            there.rejoin_key(&peer(&here), &GROUP_KEY),
            Some(shared.clone())
        );

        // Another member, which holds the group key and has heard both sides' `Hello`s.
        assert_ne!(
            other.rejoin_key(&peer(&here), &GROUP_KEY),
            Some(shared.clone())
        );
        assert_ne!(
            other.rejoin_key(&peer(&there), &GROUP_KEY),
            Some(shared.clone())
        );
        // The same two sides in another group.
        assert_ne!(
            here.rejoin_key(&peer(&there), &[6; 32]),
            Some(shared.clone())
        );
        // It is never the group key.
        assert_ne!(*shared, GROUP_KEY);

        // An agreement key that agrees on nothing.
        let hollow = Peer {
            agreement: [0; PUBLIC_KEY_BYTES],
            ..peer(&there)
        };
        assert_eq!(here.rejoin_key(&hollow, &GROUP_KEY), None);
    }

    #[test]
    fn the_data_limit_matches_the_community_protocol() {
        assert!(crate::manifest::PROTOCOL_BLOCK.contains(&alloc::format!(
            "\n[protocol.session]\ndata_limit_bytes = {DATA_LIMIT_BYTES}\n"
        )));
    }

    #[test]
    fn each_session_key_is_fresh() {
        let mut entropy = Seeded(4);
        let protocol = protocol();
        let first = SessionKey::generate(&protocol, &mut entropy).unwrap();
        let second = SessionKey::generate(&protocol, &mut entropy).unwrap();
        assert_ne!(first.public(), second.public());
        assert_ne!(first.agreement.public(), second.agreement.public());
    }
}
