//! Step 6: Write and store

use super::assert_no_links;

#[test]
fn the_step_carries_no_links() {
    assert_no_links(include_str!("../../../spec/steps/06-write-and-store.md"));
}
