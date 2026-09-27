//! Runs the `portal-community` binary against the specification's test vector.

use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use portal::manifest::PROTOCOL_BLOCK;
use portal_community_cli::DRAFT_TEMPLATE;

const SPECIFICATION: &str = include_str!("../../spec/manifest.md");
const VECTOR: &str = include_str!("../../spec/vectors/manifest.toml");

fn stated_hash() -> String {
    SPECIFICATION
        .replace("\r\n", "\n")
        .split("## Test vector")
        .nth(1)
        .and_then(|rest| rest.split("```text\n").nth(1))
        .and_then(|rest| rest.lines().next())
        .map(str::to_owned)
        .expect("the specification states the vector's hash")
}

fn canonical_vector() -> String {
    VECTOR.replace("\r\n", "\n")
}

/// The vector without its Protocol block, which is a complete draft.
fn vector_draft() -> String {
    canonical_vector().replace(&format!("{PROTOCOL_BLOCK}\n"), "")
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
fn init_writes_the_template_once() {
    let scratch = Scratch::new("init");
    let draft = scratch.path("community.toml");

    assert!(portal_community([OsStr::new("init"), draft.as_os_str()])
        .status
        .success());
    assert_eq!(fs::read_to_string(&draft).unwrap(), DRAFT_TEMPLATE);

    let again = portal_community([OsStr::new("init"), draft.as_os_str()]);
    assert!(!again.status.success());
    assert!(stderr(&again).contains("already exists"));
    assert!(
        portal_community([OsStr::new("init"), draft.as_os_str(), OsStr::new("--force")])
            .status
            .success()
    );
}

#[test]
fn minting_the_vector_draft_writes_the_vector() {
    let scratch = Scratch::new("mint");
    let draft = scratch.file("draft.toml", vector_draft());
    let manifest = scratch.path("manifest.toml");

    let minted = portal_community([
        OsStr::new("mint"),
        draft.as_os_str(),
        manifest.as_os_str(),
        OsStr::new("--assumed-active-pitchers"),
        OsStr::new("1"),
    ]);
    assert!(minted.status.success(), "{}", stderr(&minted));
    assert!(stdout(&minted).contains(&stated_hash()));
    assert_eq!(
        fs::read(&manifest).unwrap(),
        canonical_vector().into_bytes()
    );
}

#[test]
fn minting_checks_relation_two() {
    let scratch = Scratch::new("relation");
    let draft = scratch.file("draft.toml", vector_draft());
    let manifest = scratch.path("manifest.toml");

    let minted = portal_community([
        OsStr::new("mint"),
        draft.as_os_str(),
        manifest.as_os_str(),
        OsStr::new("--assumed-active-pitchers"),
        OsStr::new("1000"),
    ]);
    assert!(!minted.status.success());
    assert!(stderr(&minted).contains("relation 2 fails"));
    assert!(!manifest.exists());
}

#[test]
fn host_artifacts_keep_the_community_hash() {
    let scratch = Scratch::new("artifacts");
    let checked_out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../spec/vectors/manifest.toml");
    let converted = canonical_vector().replace('\n', "\r\n");
    let converted = scratch.file(
        "converted.toml",
        [b"\xEF\xBB\xBF", converted.trim_end().as_bytes()].concat(),
    );

    for manifest in [checked_out, converted] {
        let validated = portal_community([OsStr::new("validate"), manifest.as_os_str()]);
        assert!(validated.status.success(), "{}", stderr(&validated));
        assert!(stdout(&validated).contains(&stated_hash()));
    }
}

#[test]
fn validate_reports_the_line_that_leaves_the_grammar() {
    let scratch = Scratch::new("grammar");
    let vector = canonical_vector();
    let line = 1 + vector
        .lines()
        .position(|line| line.starts_with("slots_per_dropspot = "))
        .unwrap();
    let manifest = scratch.file(
        "manifest.toml",
        vector.replace("[community]\n", "[community]\n# note\n"),
    );

    let validated = portal_community([OsStr::new("validate"), manifest.as_os_str()]);
    assert!(!validated.status.success());
    assert!(
        stderr(&validated).contains(&format!("line {line}: expected `slots_per_dropspot = `")),
        "{}",
        stderr(&validated)
    );
}

#[test]
fn validate_recognizes_a_complete_draft() {
    let scratch = Scratch::new("draft");
    let draft = scratch.file("draft.toml", vector_draft());

    let validated = portal_community([OsStr::new("validate"), draft.as_os_str()]);
    assert!(validated.status.success(), "{}", stderr(&validated));
    assert!(stdout(&validated).contains("is a complete draft"));
}
