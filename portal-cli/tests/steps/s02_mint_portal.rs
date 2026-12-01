// SPDX-License-Identifier: BUSL-1.1
//! Step 2: Mint a portal key

use std::{ffi::OsStr, fs};

use portal::Member;

use crate::support::{
    Scratch, from_hex, mint_example, mint_key, mint_key_with, minted_key, stderr, to_hex,
};

const LABEL: &str = "team-雪";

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
fn portal_key_holds_hex_of_the_manifest_hash_label_and_secret() {
    let scratch = Scratch::new("key-file");
    let key = from_hex(&minted_key(&scratch, LABEL));

    let community = scratch.path("manifest.community");
    let manifest = from_hex(&fs::read(&community).unwrap());
    let hash = from_hex(&fs::read(community.with_extension("hash")).unwrap());
    let fields = [text(&manifest), hash, text(LABEL.as_bytes())].concat();
    assert!(key.starts_with(&fields));
    assert_eq!(key.len(), fields.len() + group_secret_bytes());
}

#[test]
fn group_extensions_follow_the_secret_and_enter_the_group_key() {
    let scratch = Scratch::new("key-extensions");
    let community = mint_example(&scratch);
    let extensions = scratch.file(
        "extensions.toml",
        "[extensions]\nlayer-b = { hex = \"00ff\", secret = true }\nlayer-a = \"hi\"\n",
    );
    let minted = mint_key_with(
        &community,
        LABEL,
        &scratch.0,
        &[OsStr::new("--extensions"), extensions.as_os_str()],
    );
    assert!(minted.status.success(), "{}", stderr(&minted));
    let key = from_hex(&fs::read(scratch.path("portal.key")).unwrap());

    // Extensions(group_extensions), in ascending order of name, each name followed by its
    // secret flag.
    let encoded = [
        &2u32.to_be_bytes()[..],
        &text(b"layer-a"),
        &[0],
        &text(b"hi"),
        &text(b"layer-b"),
        &[1],
        &text(&[0x00, 0xff]),
    ]
    .concat();
    assert!(key.ends_with(&encoded));
    let manifest = from_hex(&fs::read(&community).unwrap());
    let fields = [text(&manifest), vec![0; 32], text(LABEL.as_bytes())].concat();
    assert_eq!(
        key.len(),
        fields.len() + group_secret_bytes() + encoded.len()
    );

    let member = Member::turn(scratch.path("portal.key")).unwrap();
    let extensions = member.key().group_extensions();
    let (layer_a, layer_b) = (
        extensions.get("layer-a").unwrap(),
        extensions.get("layer-b").unwrap(),
    );
    assert_eq!((layer_a.value(), layer_a.is_secret()), (&b"hi"[..], false));
    assert_eq!(
        (layer_b.value(), layer_b.is_secret()),
        (&[0x00, 0xff][..], true)
    );
}

#[test]
fn minting_accepts_only_valid_group_extensions() {
    let scratch = Scratch::new("bad-extensions");
    let community = mint_example(&scratch);
    for (name, source) in [
        ("upper", "[extensions]\nLayer = \"x\"\n"),
        ("number", "[extensions]\nlayer = 7\n"),
        ("hex", "[extensions]\nlayer = { hex = \"ABCD\" }\n"),
        ("table", "[other]\nlayer = \"x\"\n"),
    ] {
        let extensions = scratch.file(&format!("{name}.toml"), source);
        let refused = mint_key_with(
            &community,
            LABEL,
            &scratch.0,
            &[OsStr::new("--extensions"), extensions.as_os_str()],
        );
        assert!(!refused.status.success(), "{name}");
        assert!(stderr(&refused).contains("InvalidPortalKey"), "{name}");
        assert!(!scratch.path("portal.key").exists(), "{name}");
    }
}

#[test]
fn minting_accepts_only_a_verified_community() {
    let scratch = Scratch::new("verified");
    let community = mint_example(&scratch);
    fs::write(community.with_extension("hash"), "00".repeat(32)).unwrap();

    let refused = mint_key(&community, LABEL, &scratch.0);
    assert!(!refused.status.success());
    assert!(stderr(&refused).contains("InvalidPortalKey"));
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
    let key = minted_key(&scratch, LABEL);
    let community = scratch.path("manifest.community");

    assert!(!mint_key(&community, LABEL, &scratch.0).status.success());
    assert_eq!(fs::read(scratch.path("portal.key")).unwrap(), key);
}

#[test]
fn a_portal_key_redacts_its_diagnostics() {
    let scratch = Scratch::new("redact");
    let key = from_hex(&minted_key(&scratch, LABEL));
    let secret = &key[key.len() - group_secret_bytes()..];

    let shown = format!("{:?}", Member::turn(scratch.path("portal.key")).unwrap());
    let listed = format!("{secret:?}");
    assert!(!shown.contains(&to_hex(secret)));
    assert!(!shown.contains(&listed[1..listed.len() - 1]));
}
