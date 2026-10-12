//! Step 2: Mint a portal key

use std::{ffi::OsStr, fs, path::Path, process::Output};

use portal::{Portal, PortalOpenError};

use super::assert_no_links;
use crate::support::{Scratch, from_hex, mint_example, portal_cli, stderr, to_hex};

const LABEL: &str = "team-雪";

fn mint_key(community: &Path, group_label: &str, directory: &Path) -> Output {
    portal_cli([
        OsStr::new("mint-key"),
        community.as_os_str(),
        OsStr::new("--group-label"),
        OsStr::new(group_label),
        OsStr::new("--output-dir"),
        directory.as_os_str(),
    ])
}

/// Mints the example community and a `portal.key` for `LABEL` in `scratch`.
fn minted(scratch: &Scratch) -> Vec<u8> {
    let community = mint_example(scratch);
    let minted = mint_key(&community, LABEL, &scratch.0);
    assert!(minted.status.success(), "{}", stderr(&minted));
    fs::read(scratch.path("portal.key")).unwrap()
}

/// `Text(bytes)`, which is also `Prefixed(bytes)`.
fn text(bytes: &[u8]) -> Vec<u8> {
    let length = u32::try_from(bytes.len()).unwrap().to_be_bytes();
    [&length[..], bytes].concat()
}

/// `group_secret_bytes`, as the Protocol block states it.
fn group_secret_bytes() -> usize {
    include_str!("../../../spec/manifest.md")
        .lines()
        .find_map(|line| line.strip_prefix("group_secret_bytes = "))
        .and_then(|value| value.trim().parse().ok())
        .expect("the Protocol block states group_secret_bytes")
}

#[test]
fn the_step_carries_no_links() {
    assert_no_links(include_str!("../../../spec/steps/02-mint-portal.md"));
}

#[test]
fn portal_key_holds_hex_of_the_manifest_hash_label_and_secret() {
    let scratch = Scratch::new("key-file");
    let key = from_hex(&minted(&scratch));

    let community = scratch.path("manifest.community");
    let manifest = from_hex(&fs::read(&community).unwrap());
    let hash = from_hex(&fs::read(community.with_extension("hash")).unwrap());
    let fields = [text(&manifest), hash, text(LABEL.as_bytes())].concat();
    assert!(key.starts_with(&fields));
    assert_eq!(key.len(), fields.len() + group_secret_bytes());

    let portal = Portal::open(scratch.path("portal.key")).unwrap();
    assert_eq!(portal.key().group_label(), LABEL);
}

#[test]
fn minting_accepts_only_a_verified_community() {
    let scratch = Scratch::new("verified");
    let community = mint_example(&scratch);
    fs::write(community.with_extension("hash"), "00".repeat(32)).unwrap();

    assert!(!mint_key(&community, LABEL, &scratch.0).status.success());
    assert!(!scratch.path("portal.key").exists());
}

#[test]
fn minting_takes_a_nonempty_group_label() {
    let scratch = Scratch::new("label");
    let community = mint_example(&scratch);

    assert!(!mint_key(&community, "", &scratch.0).status.success());
    assert!(!scratch.path("portal.key").exists());
}

#[test]
fn each_minting_draws_a_fresh_group_secret() {
    let scratch = Scratch::new("fresh");
    let community = mint_example(&scratch);
    let keys: Vec<Vec<u8>> = ["first", "second"]
        .into_iter()
        .map(|name| {
            let directory = scratch.path(name);
            fs::create_dir(&directory).unwrap();
            assert!(mint_key(&community, LABEL, &directory).status.success());
            fs::read(directory.join("portal.key")).unwrap()
        })
        .collect();
    assert_ne!(keys[0], keys[1]);
}

#[test]
fn portal_key_never_changes_after_minting() {
    let scratch = Scratch::new("immutable");
    let key = minted(&scratch);
    let community = scratch.path("manifest.community");

    Portal::open(scratch.path("portal.key")).unwrap();
    assert!(!mint_key(&community, LABEL, &scratch.0).status.success());
    assert_eq!(fs::read(scratch.path("portal.key")).unwrap(), key);
}

#[test]
fn a_reader_rejects_anything_but_the_exact_layout() {
    let scratch = Scratch::new("reader");
    let key = minted(&scratch);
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

#[test]
fn a_portal_key_redacts_its_diagnostics() {
    let scratch = Scratch::new("redact");
    let key = from_hex(&minted(&scratch));
    let secret = &key[key.len() - group_secret_bytes()..];

    let shown = format!("{:?}", Portal::open(scratch.path("portal.key")).unwrap());
    let listed = format!("{secret:?}");
    assert!(!shown.contains(&to_hex(secret)));
    assert!(!shown.contains(&listed[1..listed.len() - 1]));
}
