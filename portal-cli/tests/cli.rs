// SPDX-License-Identifier: BUSL-1.1
//! `portal-cli` behavior that no step states.

mod support;

use std::{ffi::OsStr, fs};

use portal_cli::EXAMPLE_SOURCE;
use support::{
    Scratch, from_hex, mint_example, mint_key, mint_key_with, portal_cli, stderr, stdout, to_hex,
};

#[test]
fn init_writes_the_example_source_once() {
    let scratch = Scratch::new("init");
    let source = scratch.path("manifest.toml");

    assert!(
        portal_cli([OsStr::new("init"), source.as_os_str()])
            .status
            .success()
    );
    assert_eq!(fs::read_to_string(&source).unwrap(), EXAMPLE_SOURCE);

    let again = portal_cli([OsStr::new("init"), source.as_os_str()]);
    assert!(!again.status.success());
    assert!(stderr(&again).contains("already exists"));
    assert!(
        portal_cli([
            OsStr::new("init"),
            source.as_os_str(),
            OsStr::new("--force")
        ])
        .status
        .success()
    );
}

#[test]
fn validate_recognizes_a_complete_source() {
    let scratch = Scratch::new("source");
    let source = scratch.file("manifest.toml", EXAMPLE_SOURCE);

    let validated = portal_cli([OsStr::new("validate"), source.as_os_str()]);
    assert!(validated.status.success(), "{}", stderr(&validated));
    assert!(stdout(&validated).contains("is a complete manifest source"));
}

#[test]
fn mint_and_validate_report_the_community_hash() {
    let scratch = Scratch::new("report");
    let source = scratch.file("manifest.toml", EXAMPLE_SOURCE);
    let minted = portal_cli([OsStr::new("mint"), source.as_os_str()]);
    let hash = fs::read_to_string(scratch.path("manifest.hash")).unwrap();
    assert!(stdout(&minted).contains(&hash));

    let community = scratch.path("manifest.community");
    let validated = portal_cli([OsStr::new("validate"), community.as_os_str()]);
    assert!(stdout(&validated).contains(&hash));

    fs::remove_file(scratch.path("manifest.hash")).unwrap();
    let validated = portal_cli([OsStr::new("validate"), community.as_os_str()]);
    assert!(!validated.status.success());
    assert!(stderr(&validated).contains("manifest.hash"));
}

#[test]
fn validate_reports_the_line_that_leaves_the_grammar() {
    let scratch = Scratch::new("grammar");
    let community = mint_example(&scratch);
    let manifest = String::from_utf8(from_hex(&fs::read(&community).unwrap())).unwrap();
    let line = 1 + manifest
        .lines()
        .position(|line| line.starts_with("slots_per_dropspot = "))
        .unwrap();

    let broken = manifest.replace("slots_per_dropspot = 16", "slots_per_dropspot = 016");
    let broken = scratch.file("broken.community", to_hex(broken.as_bytes()));
    scratch.file("broken.hash", "00".repeat(32));
    let validated = portal_cli([OsStr::new("validate"), broken.as_os_str()]);
    assert!(!validated.status.success());
    assert!(
        stderr(&validated).contains(&format!("line {line}: expected `slots_per_dropspot = `")),
        "{}",
        stderr(&validated)
    );
}

#[test]
fn mint_key_writes_an_owner_only_key_once_and_validate_checks_it() {
    let scratch = Scratch::new("mint-key");
    let community = mint_example(&scratch);
    let minted = mint_key(&community, "team", &scratch.0);
    assert!(minted.status.success(), "{}", stderr(&minted));
    let key = scratch.path("portal.key");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let mode = fs::metadata(&key).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    let again = mint_key(&community, "team", &scratch.0);
    assert!(!again.status.success());
    assert!(stderr(&again).contains("already exists"));

    let validated = portal_cli([OsStr::new("validate"), key.as_os_str()]);
    assert!(validated.status.success(), "{}", stderr(&validated));
    assert!(stdout(&validated).contains("Validated PortalKey"));

    let mut mangled = fs::read(&key).unwrap();
    mangled[0] = b'G';
    let mangled = scratch.file("mangled.key", mangled);
    let rejected = portal_cli([OsStr::new("validate"), mangled.as_os_str()]);
    assert!(!rejected.status.success());
    assert!(stderr(&rejected).contains("lowercase hexadecimal"));
}

#[test]
fn extensions_are_minted_and_validated_by_name_size_and_secrecy() {
    let scratch = Scratch::new("extensions");
    let source = format!(
        "{EXAMPLE_SOURCE}\n[extensions]\nlayer = \"community-value\"\n\
         private = {{ text = \"quiet\", secret = true }}\n"
    );
    let source = scratch.file("manifest.toml", source);
    let minted = portal_cli([OsStr::new("mint"), source.as_os_str()]);
    assert!(minted.status.success(), "{}", stderr(&minted));
    assert!(stdout(&minted).contains("Community extension layer: 15 bytes\n"));
    assert!(stdout(&minted).contains("Community extension private: 5 bytes, secret"));
    let community = scratch.path("manifest.community");
    let manifest = String::from_utf8(from_hex(&fs::read(&community).unwrap())).unwrap();
    assert!(manifest.ends_with(&format!(
        "\n[extensions]\nlayer = \"{}\"\nprivate = {{ secret = \"{}\" }}\n",
        to_hex(b"community-value"),
        to_hex(b"quiet")
    )));

    let extensions = scratch.file(
        "group.toml",
        "[extensions]\nlayer = \"group-value\"\nsealed = { text = \"hush\", secret = true }\n",
    );
    let minted = mint_key_with(
        &community,
        "team",
        &scratch.0,
        &[OsStr::new("--extensions"), extensions.as_os_str()],
    );
    assert!(minted.status.success(), "{}", stderr(&minted));
    let key = scratch.path("portal.key");
    let validated = portal_cli([OsStr::new("validate"), key.as_os_str()]);
    let shown = stdout(&validated);
    assert!(validated.status.success(), "{}", stderr(&validated));
    assert!(
        shown.contains("Community extension layer: 15 bytes"),
        "{shown}"
    );
    assert!(
        shown.contains("Community extension private: 5 bytes, secret"),
        "{shown}"
    );
    assert!(
        shown.contains("Group extension layer: 11 bytes\n"),
        "{shown}"
    );
    assert!(
        shown.contains("Group extension sealed: 4 bytes, secret"),
        "{shown}"
    );
    assert!(!shown.contains("hush"), "{shown}");
}

#[test]
fn each_reference_community_is_minted_from_its_source() {
    let communities = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../communities");
    let mut minted = 0;
    for entry in fs::read_dir(&communities).unwrap() {
        let source = entry.unwrap().path();
        if source.extension() != Some(OsStr::new("toml")) {
            continue;
        }
        let parsed = toml::from_str(&fs::read_to_string(&source).unwrap()).unwrap();
        let manifest = portal_cli::mint(&parsed).unwrap();
        let community = fs::read_to_string(source.with_extension("community")).unwrap();
        let hash = fs::read_to_string(source.with_extension("hash")).unwrap();
        assert_eq!(community, manifest.community_file(), "{}", source.display());
        assert_eq!(hash, manifest.hash_file(), "{}", source.display());
        minted += 1;
    }
    assert!(minted >= 2);
}
