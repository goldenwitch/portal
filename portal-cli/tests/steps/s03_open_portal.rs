//! Step 3: Open a portal

use std::fs;

use portal::Portal;

use super::assert_no_links;
use crate::support::{Scratch, mint_example, mint_key, stderr};

#[test]
fn the_step_carries_no_links() {
    assert_no_links(include_str!("../../../spec/steps/03-open-portal.md"));
}

#[test]
fn an_opened_portal_owns_its_portal_key() {
    let scratch = Scratch::new("open");
    let community = mint_example(&scratch);
    let minted = mint_key(&community, "team", &scratch.0);
    assert!(minted.status.success(), "{}", stderr(&minted));

    let portal = Portal::open(scratch.path("portal.key")).unwrap();
    assert_eq!(portal.key().group_label(), "team");
    assert_eq!(
        portal.key().manifest().hash_file(),
        fs::read_to_string(community.with_extension("hash")).unwrap()
    );
}
