# Portal Specifications

Spec documents name what they rely on, such as Step 2 or the manifest grammar,
and this index says where each name lives.

## Steps

1. [Mint a community](steps/01-mint-community.md)
2. [Mint a portal key](steps/02-mint-portal.md)
3. [Turn a portal key](steps/03-turn-portal-key.md)
4. [Publish](steps/04-publish.md)
5. [Seal pitches](steps/05-seal-pitches.md)
6. [Write and store](steps/06-write-and-store.md): the source of truth for the
   Dropspot write contract.
7. [Poll](steps/07-poll.md): the source of truth for the Dropspot read
   contract.
8. [Open slots](steps/08-open-slots.md)
9. [Observe and hand off](steps/09-observe-and-hand-off.md)
10. [Knock](steps/10-knock.md)
11. [Handshake](steps/11-handshake.md)
12. [Authorize and agree time](steps/12-authorize-and-agree-time.md)
13. [Carry actions](steps/13-carry-actions.md)
14. [Retire and close](steps/14-retire-and-close.md)

## Reference

- [Vocabulary](vocabulary.md): roles, objects, terms, and the BCP 14 key words.
- [Settings](settings.md): every setting, its reference value, and the steps
  that use it.
- [Manifest](manifest.md): the manifest grammar and constraints, the Protocol
  block, the community hash, a community's files, and the test vector.
- [Encoding](encoding.md): `Prefixed`, `Text`, `Hex`, `Addresses`, `Scalar`, and
  the byte formats that more than one document uses.
- [Discovery formalism](formalism.md): what discovery costs.
- [Trust contract](trust.md): security that holds across steps, including
  community separation, secure entropy, and the failure categories such as
  `InvalidPortalKey`.
- [Style](style.md): how spec documents and step tests are written.

## Code

- [`portal-cli`](../portal-cli/README.md) mints communities from a TOML source
  and mints portal keys.
- [The example source](../portal-cli/examples/manifest.toml) mints the
  community of the test vector.
- [The step tests](../portal-cli/tests/steps/main.rs).
- [`portal.vine`](../portal.vine) holds open work and the decisions behind the
  specification.
