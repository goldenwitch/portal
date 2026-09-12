use portal::{Config, Phase, Portal, Role};

fn main() {
    let portal = Portal::new(Config::operator());
    assert_eq!(portal.role(), Role::Operator);
    assert_eq!(portal.phase(), Phase::Ready);
}
