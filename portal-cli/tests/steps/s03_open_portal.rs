//! Step 3: Open a portal

use std::fs;

use portal::{Portal, PortalOpenError};

use super::assert_no_links;
use crate::support::{Scratch, from_hex, minted_key, to_hex};

#[test]
fn the_step_carries_no_links() {
    assert_no_links(include_str!("../../../spec/steps/03-open-portal.md"));
}

#[test]
fn an_opened_portal_owns_its_portal_key() {
    let scratch = Scratch::new("open");
    minted_key(&scratch, "team");

    let portal = Portal::open(scratch.path("portal.key")).unwrap();
    assert_eq!(portal.key().group_label(), "team");
    assert_eq!(
        portal.key().manifest().hash_file(),
        fs::read_to_string(scratch.path("manifest.hash")).unwrap()
    );
}

#[test]
fn opening_does_not_modify_portal_key() {
    let scratch = Scratch::new("unmodified");
    let key = minted_key(&scratch, "team");

    Portal::open(scratch.path("portal.key")).unwrap();
    assert_eq!(fs::read(scratch.path("portal.key")).unwrap(), key);
}

#[test]
fn opening_rejects_anything_but_the_exact_key_file() {
    let scratch = Scratch::new("reader");
    let key = minted_key(&scratch, "team");
    let manifest = from_hex(&fs::read(scratch.path("manifest.community")).unwrap());

    let mut wrong_hash = from_hex(&key);
    wrong_hash[4 + manifest.len()] ^= 1;
    let mut trailing = key.clone();
    trailing.extend_from_slice(b"00");
    for (name, variant) in [
        ("uppercase", key.to_ascii_uppercase()),
        ("trailing", trailing),
        ("short", key[..key.len() - 2].to_vec()),
        ("hash", to_hex(&wrong_hash).into_bytes()),
    ] {
        let path = scratch.file(&format!("{name}.key"), variant);
        assert!(
            matches!(
                Portal::open(&path),
                Err(PortalOpenError::InvalidPortalKey(_))
            ),
            "{name}"
        );
    }
}
