# Proposal: contracts

Status: first version implemented in [`portal-contract`](../portal-contract).
This is an optional layer over the Portal specification. It changes no step,
and a portal that does not use it is unaffected.

## Summary

A portal carries a byte stream. A contract turns that stream into typed
messages that both sides agreed on before they ever met. The agreement lives
in what Portal already makes members agree on, through
[extensions](../spec/extensions.md):

- The **community contract** is the ceiling: what any group in the community
  may do. It is the community extension `contract-community`, so the
  community hash covers it.
- The **group contract** is the choice: the messages this group speaks. It is
  the group extension `contract-group`, so the `group_key` covers it, and
  members holding different group contracts never find each other.

A portal opened under a group contract delivers whole, validated messages to
typed handlers, and never a partial or malformed one.

## Goals

- Typed handlers: a Rust type binds to a message the contract declares, and a
  mismatch fails when the handler is registered, before any byte moves.
- Reliable sizes: every message has an upper bound on its encoded size that is
  computed from the contract, so no message exceeds what the community allows.
- Extensibility at the right scope: the community bounds what groups may do;
  each group chooses within that bound.
- No hook in Portal: the layer uses only a `PortalKey` and a `Portal` stream.

## Non-goals for the first version

- Running code from a contract. The first version's contracts are data: types
  and behaviors, no evaluation. [Later](#later) keeps the door open.
- Negotiating at runtime. Members agreed when the group was minted; a change is
  a new group.
- Multiplexing or flow control per message. The pipe is one ordered stream;
  a large message holds back the ones behind it.

## Contract documents

Each contract is a UTF-8 TOML document, the extension's value byte for byte.
Its bytes are its identity, so two groups whose contracts differ only in
spacing are still different groups. A reader MUST reject an unknown key, a
missing required key, and a value outside its form.

### Community contract

```toml
max_message_bytes = 1048576
max_depth = 8
behaviors = ["notify", "request"]
```

- `max_message_bytes`: the largest encoded message any group may declare, in
  1..16777216.
- `max_depth`: the deepest nesting of types any group may declare, in 1..32.
- `behaviors`: the behaviors any group may use, a nonempty subset of
  [behaviors](#behaviors), with no repeats.

A community without `contract-community` has the default ceiling: the values
above.

### Group contract

```toml
max_message_bytes = 65536

[[messages]]
name = "sum"
tag = 1
behavior = "request"
request = { struct = [{ name = "a", type = "u64" }, { name = "b", type = "u64" }] }
response = "u64"

[[messages]]
name = "log"
tag = 2
behavior = "notify"
body = { string = 1024 }
```

- `max_message_bytes`: the largest encoded message this group sends, at most
  the community's.
- `messages`: 1..1024 messages, each with a `name` matching
  `extension-name`, a `tag` in 1..65535, and a `behavior`. Names and tags are
  each distinct.
- A `notify` message has a `body` type; a `request` message has a `request`
  type and a `response` type.

### Types

| Type | Form | Encoding |
| --- | --- | --- |
| Boolean | `"bool"` | `U8`, 0 or 1 |
| Unsigned integer | `"u8"`, `"u16"`, `"u32"`, `"u64"` | Fixed-width big-endian |
| Signed integer | `"i64"` | Two's complement, big-endian |
| Bytes | `{ bytes = MAX }` | `Prefixed`, at most `MAX` bytes |
| Text | `{ string = MAX }` | `Prefixed` UTF-8, at most `MAX` bytes |
| Optional | `{ optional = TYPE }` | `U8(0)`, or `U8(1)` and the value |
| List | `{ list = TYPE, max = MAX }` | `U32(count)`, count at most `MAX`, then each item |
| Struct | `{ struct = [{ name, type }, ...] }` | Each field in order |
| Enum | `{ enum = [{ name, type? }, ...] }` | `U16(variant index)`, then its value if it has a type |

- Field and variant names match `extension-name` and are distinct within
  their struct or enum. A struct has 1..256 fields; an enum, 1..256 variants.
- A type's depth is 1 for a scalar, bytes, or text, and 1 more than its
  deepest part otherwise. No type is deeper than the community's `max_depth`.
- Types are written inline, so no type refers to itself, and every type has a
  largest encoding. Each message's largest encoding, its frame included, MUST
  be at most the group's `max_message_bytes`.
- A decoder MUST accept only the one encoding each value has, and MUST reject
  trailing bytes.

### Behaviors

- `notify`: one message, no answer.
- `request`: a message that the receiver answers with exactly one response
  frame, carrying the same request id.

## Fitting inside

A group contract fits its community contract when its `max_message_bytes` is
at most the community's, every type's depth is at most `max_depth`, and every
behavior it uses is in `behaviors`. A portal MUST NOT open a contract that does
not fit, and a minter SHOULD check the fit before minting the group.

## On the pipe

Each side writes a preamble, then frames, and reads the same from its peer.

```math
\begin{aligned}
\mathtt{preamble} &= \mathrm{Hash}(\mathrm{Text}(\texttt{"portal.contract"})
  \parallel \mathtt{community\_hash} \parallel {} \\
  &\qquad \mathrm{Prefixed}(\mathtt{community\_contract})
  \parallel \mathrm{Prefixed}(\mathtt{group\_contract}))
\end{aligned}
```

`community_contract` is empty when the community has none. A side whose peer's
preamble differs closes the portal: the peer is not speaking this contract,
which only a misconfigured member of the group can cause.

```math
\mathtt{frame} = \mathrm{U32}(|\mathtt{body}|) \parallel \mathtt{body}, \quad
\mathtt{body} = \mathrm{U8}(\mathtt{kind}) \parallel \mathrm{U16}(\mathtt{tag})
  \parallel \mathrm{U64}(\mathtt{id}) \parallel \mathtt{value}
```

| Kind | Meaning | `value` |
| --- | --- | --- |
| 0 `notify` | A `notify` message | Its `body` |
| 1 `request` | A `request` message | Its `request` |
| 2 `response` | The answer to request `id` | Its `response` |
| 3 `unhandled` | The receiver has no handler for request `id`, or its handler's response does not fit the response type | Empty |

- `id` is 0 for `notify`. A side numbers its requests from 1 and never reuses
  an id while the request is open.
- A frame longer than `max_message_bytes`, of an unknown kind or tag, of a kind
  its message's behavior does not allow, answering no open request, or whose
  value does not decode, breaks the contract: the receiver closes the portal.
- A receiver hands a message to its handler only once the whole frame has
  arrived and decoded. It handles notifies one after another in the order they
  arrive, and requests concurrently.
- A side closes by ending its stream once every frame it sent, and every
  response it is making, has been written. It goes on reading and handling
  the peer's frames until the peer's stream ends. A request still open when
  the peer's stream ends fails.

## Rust interface

A separate crate, `portal-contract`. It depends on `portal`; `portal` never
depends on it.

```rust
let member = Member::turn("portal.key")?;
let contract = Contract::of(member.key())?;   // reads both extensions, checks the fit

let mut handlers = contract.handlers();
handlers.on_request::<Sum, u64, _>(|sum| async move { sum.a + sum.b })?;
handlers.on_notify::<Log, _>(|log| async move { eprintln!("{}", log.0) })?;

let peer = handlers.run(member.connect(find)?);
let total: u64 = peer.request(&Sum { a: 1, b: 2 }).await?;
peer.notify(&Log("hello".into())).await?;
```

- A message type implements `Message`: its contract name, its `Type`, and its
  conversion to and from a `Value`. Registering a handler, or sending,
  checks the Rust type's `Type` against the contract's and fails with a
  `Mismatch` if they differ.
- `Value` and `Type` are also public, so a generic tool can decode any message
  of a contract without Rust types for it.

## Later

- **A derive macro** for `Message`, so a type's `Type` comes from its
  definition.
- **A shared vocabulary** in the community contract: types every group may
  name instead of writing inline.
- **Executable behaviors.** A behavior written as a terminating program over
  the contract's types, whose cost bounds are computed from it, and which
  reaches the world only through capabilities the community contract grants.
  The ceiling would bound its capabilities and costs as it bounds sizes now.
- **Streams** for values larger than one message, as a behavior.
