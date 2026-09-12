use portal::{BoardProfile, Phase, Portal};

fn main() {
    let portal = Portal::new();
    assert_eq!(portal.phase(), Phase::Ready);
    assert_eq!(BoardProfile::standard().endpoints().len(), 16);
}
