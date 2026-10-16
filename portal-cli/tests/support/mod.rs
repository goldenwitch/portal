//! Helpers the `portal-cli` integration tests share.
#![allow(dead_code)]

use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use portal_cli::EXAMPLE_SOURCE;

pub mod invariants;
pub mod network;
pub mod watchdog;

pub fn portal_cli(arguments: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Output {
    Command::new(env!("CARGO_BIN_EXE_portal-cli"))
        .args(arguments)
        .output()
        .expect("the binary runs")
}

pub fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

pub fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// `Hex(bytes)`.
pub fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The bytes whose `Hex` is `text`.
pub fn from_hex(text: &[u8]) -> Vec<u8> {
    let (pairs, []) = text.as_chunks::<2>() else {
        panic!("odd-length hex");
    };
    pairs
        .iter()
        .map(|pair| {
            let digits = std::str::from_utf8(pair).unwrap();
            assert!(
                digits
                    .bytes()
                    .all(|digit| matches!(digit, b'0'..=b'9' | b'a'..=b'f'))
            );
            u8::from_str_radix(digits, 16).unwrap()
        })
        .collect()
}

pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(test: &str) -> Self {
        let directory =
            std::env::temp_dir().join(format!("portal-cli-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).expect("the scratch directory is created");
        Self(directory)
    }

    pub fn file(&self, name: &str, contents: impl AsRef<[u8]>) -> PathBuf {
        let path = self.path(name);
        fs::write(&path, contents).expect("the scratch file is written");
        path
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Runs `portal-cli mint-key` for `community` into `directory`.
pub fn mint_key(community: &Path, group_label: &str, directory: &Path) -> Output {
    portal_cli([
        OsStr::new("mint-key"),
        community.as_os_str(),
        OsStr::new("--group-label"),
        OsStr::new(group_label),
        OsStr::new("--output-dir"),
        directory.as_os_str(),
    ])
}

/// Mints the example community and a `portal.key` for `group_label` in
/// `scratch`, returning the key file.
pub fn minted_key(scratch: &Scratch, group_label: &str) -> Vec<u8> {
    let community = mint_example(scratch);
    let minted = mint_key(&community, group_label, &scratch.0);
    assert!(minted.status.success(), "{}", stderr(&minted));
    fs::read(scratch.path("portal.key")).unwrap()
}

/// Mints the example source into `manifest.community` and `manifest.hash`.
pub fn mint_example(scratch: &Scratch) -> PathBuf {
    let source = scratch.file("manifest.toml", EXAMPLE_SOURCE);
    let minted = portal_cli([OsStr::new("mint"), source.as_os_str()]);
    assert!(minted.status.success(), "{}", stderr(&minted));
    scratch.path("manifest.community")
}
