//! `portal-cli` behavior that no step states.

mod support;

use std::{ffi::OsStr, fs};

use portal_cli::EXAMPLE_SOURCE;
use support::{Scratch, from_hex, mint_example, portal_cli, stderr, stdout, to_hex};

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
    let mint_key = || {
        portal_cli([
            OsStr::new("mint-key"),
            community.as_os_str(),
            OsStr::new("--group-label"),
            OsStr::new("team"),
            OsStr::new("--output-dir"),
            scratch.0.as_os_str(),
        ])
    };
    let minted = mint_key();
    assert!(minted.status.success(), "{}", stderr(&minted));
    let key = scratch.path("portal.key");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let mode = fs::metadata(&key).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    let again = mint_key();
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
