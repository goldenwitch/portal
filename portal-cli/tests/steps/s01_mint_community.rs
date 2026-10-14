//! Step 1: Mint a community

use std::{ffi::OsStr, fs, path::Path};

use portal_cli::EXAMPLE_SOURCE;

use super::assert_no_links;
use crate::support::{Scratch, from_hex, mint_example, portal_cli, stderr, to_hex};

/// The example's community hash, as the manifest's test vector states it.
fn stated_hash() -> String {
    include_str!("../../../spec/manifest.md")
        .replace("\r\n", "\n")
        .split("## Test vector")
        .nth(1)
        .and_then(|rest| rest.split("```text\n").nth(1))
        .and_then(|rest| rest.lines().next())
        .map(str::to_owned)
        .expect("the manifest states the example's hash")
}

fn validates(community: &Path) -> bool {
    portal_cli([OsStr::new("validate"), community.as_os_str()])
        .status
        .success()
}

#[test]
fn the_step_carries_no_links() {
    assert_no_links(include_str!("../../../spec/steps/01-mint-community.md"));
}

#[test]
fn minting_writes_the_manifest_and_its_community_hash() {
    let scratch = Scratch::new("mint");
    let community = mint_example(&scratch);

    let manifest = String::from_utf8(from_hex(&fs::read(&community).unwrap())).unwrap();
    assert!(manifest.starts_with("[manifest]\n"));
    assert!(manifest.contains("\n[protocol]\n"));
    assert_eq!(
        fs::read_to_string(community.with_extension("hash")).unwrap(),
        stated_hash()
    );
    assert!(validates(&community));
}

#[test]
fn a_community_is_only_its_canonical_manifest_in_hex() {
    let scratch = Scratch::new("canonical");
    let community = mint_example(&scratch);
    let file = fs::read_to_string(&community).unwrap();
    let manifest = String::from_utf8(from_hex(file.as_bytes())).unwrap();
    let noncanonical = manifest.replace("slots_per_dropspot = 16", "slots_per_dropspot = 016");
    assert_ne!(noncanonical, manifest);

    for (name, variant) in [
        ("crlf", format!("{file}\r\n")),
        ("uppercase", file.to_uppercase()),
        ("noncanonical", to_hex(noncanonical.as_bytes())),
    ] {
        let path = scratch.file(&format!("{name}.community"), variant);
        scratch.file(&format!("{name}.hash"), stated_hash());
        assert!(!validates(&path), "{name}");
    }
}

#[test]
fn the_hash_file_holds_the_community_hash() {
    let scratch = Scratch::new("hash");
    let community = mint_example(&scratch);

    let hash = stated_hash();
    let tampered = if hash.starts_with('0') { "1" } else { "0" };
    fs::write(
        community.with_extension("hash"),
        format!("{tampered}{}", &hash[1..]),
    )
    .unwrap();
    assert!(!validates(&community));
}

#[test]
fn changing_anything_even_the_name_makes_a_different_community() {
    let scratch = Scratch::new("rename");
    let renamed = EXAMPLE_SOURCE.replace("example-community", "another-community");
    assert_ne!(renamed, EXAMPLE_SOURCE);
    let source = scratch.file("renamed.toml", renamed);

    let minted = portal_cli([OsStr::new("mint"), source.as_os_str()]);
    assert!(minted.status.success(), "{}", stderr(&minted));
    assert_ne!(
        fs::read_to_string(scratch.path("renamed.hash")).unwrap(),
        stated_hash()
    );
}
