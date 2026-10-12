//! Step 2: Mint a portal key

use std::{ffi::OsStr, fs, path::PathBuf};

use portal::Portal;
use portal_cli::EXAMPLE_SOURCE;

use super::{Scratch, assert_no_links, portal_cli, stderr, stdout};

fn mint_community(scratch: &Scratch) -> PathBuf {
    let source = scratch.file("manifest.toml", EXAMPLE_SOURCE);
    let community = scratch.path("community.community");
    let minted = portal_cli([
        OsStr::new("mint"),
        source.as_os_str(),
        community.as_os_str(),
    ]);
    assert!(minted.status.success(), "{}", stderr(&minted));
    community
}

#[test]
fn the_step_carries_no_links() {
    assert_no_links(include_str!("../../../spec/steps/02-mint-portal.md"));
}

#[test]
fn mint_key_opens_and_validates_the_secret_portal_file() {
    let scratch = Scratch::new("mint-key");
    let community = mint_community(&scratch);
    let output_directory = scratch.0.as_os_str();

    let minted = portal_cli([
        OsStr::new("mint-key"),
        community.as_os_str(),
        OsStr::new("--group-label"),
        OsStr::new("team-雪"),
        OsStr::new("--output-dir"),
        output_directory,
    ]);
    assert!(minted.status.success(), "{}", stderr(&minted));
    assert!(!stdout(&minted).contains("group_secret"));

    let portal_key_path = scratch.path("portal.key");
    let encoded = fs::read(&portal_key_path).unwrap();
    assert!(
        encoded
            .iter()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let mode = fs::metadata(&portal_key_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    let portal = Portal::open(&portal_key_path).unwrap();
    assert_eq!(portal.key().group_label(), "team-雪");

    let validated = portal_cli([OsStr::new("validate"), portal_key_path.as_os_str()]);
    assert!(validated.status.success(), "{}", stderr(&validated));
    assert!(stdout(&validated).contains("Validated PortalKey"));

    let again = portal_cli([
        OsStr::new("mint-key"),
        community.as_os_str(),
        OsStr::new("--group-label"),
        OsStr::new("team-雪"),
        OsStr::new("--output-dir"),
        output_directory,
    ]);
    assert!(!again.status.success());
    assert!(stderr(&again).contains("already exists"));
    assert_eq!(fs::read(&portal_key_path).unwrap(), encoded);

    let mut mangled = encoded;
    mangled[0] = b'G';
    let mangled_path = scratch.file("mangled.key", mangled);
    let rejected = portal_cli([OsStr::new("validate"), mangled_path.as_os_str()]);
    assert!(!rejected.status.success());
    assert!(stderr(&rejected).contains("lowercase hexadecimal"));
}
