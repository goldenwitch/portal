use portal::{BoardProfile, Config, Phase, Portal, Role};

fn main() {
    let portal = Portal::new(Config::endpoint());
    assert_eq!(portal.role(), Role::Endpoint);
    assert_eq!(portal.phase(), Phase::Ready);
    assert_eq!(BoardProfile::standard().endpoints().len(), 16);
}
