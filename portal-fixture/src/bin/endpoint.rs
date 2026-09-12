use portal::{Config, Phase, Portal, Role};

fn main() {
    let portal = Portal::new(Config::endpoint());
    assert_eq!(portal.role(), Role::Endpoint);
    assert_eq!(portal.phase(), Phase::Ready);
}
