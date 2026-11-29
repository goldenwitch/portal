# portal-contracts

Typed messages over a portal, as [the contracts proposal](../proposals/contracts.md)
describes. It is optional: it depends on `portal`, and nothing in Portal
depends on it.

A group's contract is its `contract-group` extension, and its community's
ceiling is the `contract-community` extension
([extensions](../spec/extensions.md)). Each is a TOML document, minted with
`portal-cli`:

```toml
# group.toml, for `portal-cli mint-key COMMUNITY --group-label team --extensions group.toml`
[extensions]
contract-group = '''
max_message_bytes = 8192

[[messages]]
name = "sum"
tag = 1
behavior = "request"
request = { struct = [{ name = "a", type = "u64" }, { name = "b", type = "u64" }] }
response = "u64"
'''
```

```rust
use portal_contracts::{Contract, bridge};

bridge! {
    #[message = "sum"]
    pub struct Sum { pub a: u64, pub b: u64 }
}

let member = portal::Member::turn("portal.key")?;
let mut handlers = Contract::of(member.key())?.handlers();
handlers.on_request(|sum: Sum| async move { sum.a + sum.b })?;
let peer = handlers.run(member.connect(find)?);
let total: u64 = peer.request(&Sum { a: 1, b: 2 }).await?;
```

- `Contract::of` reads both extensions and refuses a group contract that does
  not fit its community's.
- Registering a handler, and sending, check the Rust type against the
  contract and fail with a mismatch before any byte moves.
- A message reaches its handler only once its whole frame has arrived and
  decoded. A peer that breaks the contract has its portal abandoned.
