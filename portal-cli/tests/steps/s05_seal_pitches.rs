//! Step 5: Seal pitches

use super::assert_no_links;

#[test]
fn the_step_carries_no_links() {
    assert_no_links(include_str!("../../../spec/steps/05-seal-pitches.md"));
}
