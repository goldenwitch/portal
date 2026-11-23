//! Step 12's session key and `Hello`.

use core::fmt;

use crate::{
    crypto::{KeyPair, PUBLIC_KEY_BYTES, SIGNATURE_BYTES},
    entropy::Entropy,
    failure::Failure,
    knock::Pins,
    manifest::{Protocol, SignRole},
};

/// A session key's public key, which names one end of a session.
pub type SessionPublic = [u8; PUBLIC_KEY_BYTES];

/// The length of a `Hello`.
pub const HELLO_BYTES: usize = PUBLIC_KEY_BYTES + SIGNATURE_BYTES;

/// The Protocol block's `data_limit_bytes`: the most bytes of a stream one `Data` carries.
pub const DATA_LIMIT_BYTES: usize = 16_384;

/// One end's session key, with the `session` role it signs by.
pub struct SessionKey {
    key: KeyPair,
    public: SessionPublic,
    role: SignRole,
}

impl SessionKey {
    /// Draws a fresh session key from secure entropy.
    pub fn generate(protocol: &Protocol, entropy: &mut dyn Entropy) -> Result<Self, Failure> {
        let role = protocol.session;
        let key = role.key_pair(entropy)?;
        Ok(Self {
            public: key.public(),
            key,
            role,
        })
    }

    /// `session_public`.
    pub fn public(&self) -> &SessionPublic {
        &self.public
    }

    /// Step 12's `Hello` for the tunnel with `pins`.
    pub fn hello(&self, pins: &Pins) -> [u8; HELLO_BYTES] {
        let signature = self.role.sign(&self.key, &[&pins.catcher, &pins.pitcher]);
        let mut hello = [0; HELLO_BYTES];
        hello[..PUBLIC_KEY_BYTES].copy_from_slice(&self.public);
        hello[PUBLIC_KEY_BYTES..].copy_from_slice(&signature);
        hello
    }

    /// The key `hello` names, when it is a `Hello` of another key that verifies on the tunnel
    /// with `pins`: `join`, up to the session's peer.
    pub fn open_hello(&self, pins: &Pins, hello: &[u8]) -> Option<SessionPublic> {
        let (public, signature) = hello.split_at_checked(PUBLIC_KEY_BYTES)?;
        let public: SessionPublic = public.try_into().ok()?;
        let signature: &[u8; SIGNATURE_BYTES] = signature.try_into().ok()?;
        // A side's own `Hello`, sent back to it, verifies; it joins nothing.
        if public == self.public {
            return None;
        }
        self.role
            .verifies(&public, &[&pins.catcher, &pins.pitcher], signature)
            .then_some(public)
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

    fn key(seed: u64) -> SessionKey {
        SessionKey::generate(&protocol(), &mut Seeded(seed)).unwrap()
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
        assert_eq!(here.open_hello(&pins(7), &hello), Some(*there.public()));

        // Another tunnel, or the same pins the other way around.
        assert_eq!(here.open_hello(&pins(8), &hello), None);
        let swapped = Pins {
            catcher: pins(7).pitcher,
            pitcher: pins(7).catcher,
        };
        assert_eq!(here.open_hello(&swapped, &hello), None);
    }

    #[test]
    fn a_hello_names_only_the_key_that_signed_it() {
        let (here, there, other) = (key(1), key(2), key(3));
        let hello = there.hello(&pins(7));

        // The peer's key over another key's signature.
        let mut renamed = other.hello(&pins(7));
        renamed[..PUBLIC_KEY_BYTES].copy_from_slice(there.public());
        assert_eq!(here.open_hello(&pins(7), &renamed), None);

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
    }
}
