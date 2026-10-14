//! Step tests: each module is named after its step's file.

#[path = "../support/mod.rs"]
mod support;

mod s01_mint_community;
mod s02_mint_portal;
mod s03_turn_portal_key;
mod s04_publish;
mod s05_seal_pitches;
mod s06_write_and_store;

use std::{fs, path::Path};

/// Only the index links: outside code, a step holds no link or URL.
fn assert_no_links(step: &str) {
    let mut fenced = false;
    for line in step.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        let prose: String = line.split('`').step_by(2).collect();
        let link = prose.contains("](") || prose.contains("://") || prose.contains("]:");
        assert!(fenced || !link, "a link: {line}");
    }
}

#[test]
fn every_index_link_reaches_a_file() {
    let spec = Path::new(env!("CARGO_MANIFEST_DIR")).join("../spec");
    let index = fs::read_to_string(spec.join("index.md")).unwrap();
    let targets: Vec<&str> = index
        .split("](")
        .skip(1)
        .filter_map(|rest| rest.split(')').next())
        .collect();
    assert!(!targets.is_empty());
    for target in targets {
        assert!(spec.join(target).is_file(), "{target}");
    }
}
