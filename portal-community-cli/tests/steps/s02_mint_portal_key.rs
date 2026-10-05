//! `spec/steps/02-mint-portal.md`, run through the `portal-community` binary.

use std::{
    ffi::OsStr,
    fs,
    path::PathBuf,
    process::{Command, Output},
};

use portal::Portal;
use portal_community_cli::EXAMPLE_SOURCE;

fn portal_community(arguments: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Output {
    Command::new(env!("CARGO_BIN_EXE_portal-community"))
        .args(arguments)
        .output()
        .expect("the binary runs")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(test: &str) -> Self {
        let directory =
            std::env::temp_dir().join(format!("portal-community-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).expect("the scratch directory is created");
        Self(directory)
    }

    fn file(&self, name: &str, contents: impl AsRef<[u8]>) -> PathBuf {
        let path = self.path(name);
        fs::write(&path, contents).expect("the scratch file is written");
        path
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn mint_community(scratch: &Scratch) -> PathBuf {
    let source = scratch.file("manifest.toml", EXAMPLE_SOURCE);
    let community = scratch.path("community.community");
    let minted = portal_community([
        OsStr::new("mint"),
        source.as_os_str(),
        community.as_os_str(),
    ]);
    assert!(minted.status.success(), "{}", stderr(&minted));
    community
}

#[test]
fn mint_key_opens_and_validates_the_secret_portal_file() {
    let scratch = Scratch::new("mint-key");
    let community = mint_community(&scratch);
    let output_directory = scratch.0.as_os_str();

    let minted = portal_community([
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

    let validated = portal_community([OsStr::new("validate"), portal_key_path.as_os_str()]);
    assert!(validated.status.success(), "{}", stderr(&validated));
    assert!(stdout(&validated).contains("Validated PortalKey"));

    let again = portal_community([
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
    let rejected = portal_community([OsStr::new("validate"), mangled_path.as_os_str()]);
    assert!(!rejected.status.success());
    assert!(stderr(&rejected).contains("lowercase hexadecimal"));
}
