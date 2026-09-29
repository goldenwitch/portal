//! `spec/steps/01-mint-community.md`, run through the `portal-community` binary.

use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use portal::manifest::Manifest;
use portal_community_cli::EXAMPLE_SOURCE;

const SPECIFICATION: &str = include_str!("../../../spec/manifest.md");

fn stated_hash() -> String {
    SPECIFICATION
        .replace("\r\n", "\n")
        .split("## Test vector")
        .nth(1)
        .and_then(|rest| rest.split("```text\n").nth(1))
        .and_then(|rest| rest.lines().next())
        .map(str::to_owned)
        .expect("the specification states the example's hash")
}

fn mint(source: &Path, community: &Path) -> Output {
    portal_community([
        OsStr::new("mint"),
        source.as_os_str(),
        community.as_os_str(),
    ])
}

/// The canonical form a `.community` file encodes.
fn canonical(community: &Path) -> String {
    let file = fs::read(community).unwrap();
    let manifest = Manifest::from_community_file(&file).expect("the file is a community");
    String::from_utf8(manifest.as_bytes().to_vec()).unwrap()
}

fn portal_community(arguments: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Output {
    Command::new(env!("CARGO_BIN_EXE_portal-community"))
        .args(arguments)
        .output()
        .expect("the binary runs")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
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

#[test]
fn init_writes_the_example_source_once() {
    let scratch = Scratch::new("init");
    let source = scratch.path("manifest.toml");

    assert!(
        portal_community([OsStr::new("init"), source.as_os_str()])
            .status
            .success()
    );
    assert_eq!(fs::read_to_string(&source).unwrap(), EXAMPLE_SOURCE);

    let again = portal_community([OsStr::new("init"), source.as_os_str()]);
    assert!(!again.status.success());
    assert!(stderr(&again).contains("already exists"));
    assert!(
        portal_community([
            OsStr::new("init"),
            source.as_os_str(),
            OsStr::new("--force")
        ])
        .status
        .success()
    );
}

#[test]
fn minting_writes_the_community_and_hash_files_beside_the_source() {
    let scratch = Scratch::new("mint");
    let source = scratch.file("manifest.toml", EXAMPLE_SOURCE);

    let minted = portal_community([OsStr::new("mint"), source.as_os_str()]);
    assert!(minted.status.success(), "{}", stderr(&minted));
    assert!(stdout(&minted).contains(&stated_hash()));
    assert_eq!(
        fs::read_to_string(scratch.path("manifest.hash")).unwrap(),
        stated_hash()
    );

    let community = scratch.path("manifest.community");
    let file = fs::read_to_string(&community).unwrap();
    assert!(
        file.bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    );
    assert!(canonical(&community).contains("\n[protocol]\n"));
    let validated = portal_community([OsStr::new("validate"), community.as_os_str()]);
    assert!(validated.status.success(), "{}", stderr(&validated));
    assert!(stdout(&validated).contains(&stated_hash()));
}

#[test]
fn validate_rejects_a_mangled_community_file() {
    let scratch = Scratch::new("mangled");
    let source = scratch.file("manifest.toml", EXAMPLE_SOURCE);
    let community = scratch.path("manifest.community");
    assert!(mint(&source, &community).status.success());

    let file = fs::read_to_string(&community).unwrap();
    let mangled = scratch.file("mangled.community", format!("{file}\r\n"));
    scratch.file("mangled.hash", stated_hash());
    let validated = portal_community([OsStr::new("validate"), mangled.as_os_str()]);
    assert!(!validated.status.success());
    assert!(stderr(&validated).contains("expected lowercase hexadecimal"));
}

#[test]
fn validate_requires_the_matching_hash_file() {
    let scratch = Scratch::new("hash");
    let source = scratch.file("manifest.toml", EXAMPLE_SOURCE);
    let community = scratch.path("manifest.community");
    assert!(mint(&source, &community).status.success());

    let hash = scratch.path("manifest.hash");
    fs::write(&hash, stated_hash().replace('b', "c")).unwrap();
    let validated = portal_community([OsStr::new("validate"), community.as_os_str()]);
    assert!(!validated.status.success());
    assert!(stderr(&validated).contains("must hold this community's hash"));

    fs::remove_file(&hash).unwrap();
    let validated = portal_community([OsStr::new("validate"), community.as_os_str()]);
    assert!(!validated.status.success());
    assert!(stderr(&validated).contains("manifest.hash"));
}

#[test]
fn validate_reports_the_line_that_leaves_the_grammar() {
    let scratch = Scratch::new("grammar");
    let source = scratch.file("manifest.toml", EXAMPLE_SOURCE);
    let community = scratch.path("manifest.community");
    assert!(mint(&source, &community).status.success());

    let canonical = canonical(&community);
    let line = 1 + canonical
        .lines()
        .position(|line| line.starts_with("slots_per_dropspot = "))
        .unwrap();
    let broken: String = canonical
        .replace("slots_per_dropspot = 16", "slots_per_dropspot = 016")
        .bytes()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let broken = scratch.file("broken.community", broken);
    scratch.file("broken.hash", stated_hash());

    let validated = portal_community([OsStr::new("validate"), broken.as_os_str()]);
    assert!(!validated.status.success());
    assert!(
        stderr(&validated).contains(&format!("line {line}: expected `slots_per_dropspot = `")),
        "{}",
        stderr(&validated)
    );
}

#[test]
fn validate_recognizes_a_complete_source() {
    let scratch = Scratch::new("source");
    let source = scratch.file("manifest.toml", EXAMPLE_SOURCE);

    let validated = portal_community([OsStr::new("validate"), source.as_os_str()]);
    assert!(validated.status.success(), "{}", stderr(&validated));
    assert!(stdout(&validated).contains("is a complete manifest source"));
}
