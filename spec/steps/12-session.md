# Step 12: Session

A session is one conversation between two portals that outlives the tunnels
that carry it. Each side holds a session key and an agreement key, and sends a
`Hello` on every tunnel: its two public keys, and its signature of the
tunnel's two pins. The one idea: a tunnel's pins belong to that tunnel alone,
and the two agreement keys give a key no one else holds, so only the two
portals that started a session can continue it or find it again.

## Session key and Hello

```math
\begin{aligned}
\mathtt{Hello} &= \mathtt{session\_public} \parallel
  \mathtt{agreement\_public} \parallel {} \\
  &\qquad \mathrm{Sign}(\mathtt{session\_private},
    \mathrm{Text}(\texttt{"portal.session"}) \parallel
    \mathtt{pin}_c \parallel \mathtt{pin}_p \parallel
    \mathtt{agreement\_public}) \\
\mathtt{rejoin\_key} &= \mathrm{MAC}(\mathtt{group\_key},
  \mathrm{Text}(\texttt{"portal.session.rejoin"}) \parallel {} \\
  &\qquad \mathrm{Agree}(\mathtt{agreement\_private},
    \mathtt{agreement\_public}') \parallel
  \mathtt{session\_public}_{<} \parallel \mathtt{session\_public}_{>})
\end{aligned}
```

- A session key is a fresh key pair of the `session` role's component, and an
  agreement key one of the `session_agreement` role's, both drawn from secure
  entropy. Their private keys MUST stay with the portal that drew them and
  MUST serve only that session.
- $\mathtt{pin}_c$ and $\mathtt{pin}_p$ are the tunnel's two pins, from
  Step 10.
- $`\mathtt{agreement\_public}'`$ is the peer's.
  $`\mathtt{session\_public}_{<}`$ and $`\mathtt{session\_public}_{>}`$ are the
  two sides' `session_public`, the lesser first as byte strings.

## Joining

```text
join(session, tunnel, hello) -> nothing
    hello is session_public ‖ agreement_public ‖ signature
    check session_public is not session's own
    check Verify(session_public,
            Text("portal.session") ‖ tunnel.pin_c ‖ tunnel.pin_p ‖ agreement_public,
            signature)
    check Agree with agreement_public does not fail
    if session has no peer:
        session.peer = the hello's two public keys
    if the hello's two public keys are session.peer:
        tunnel is joined
```

- Each side MUST send one `Hello` on every tunnel, before any other message.
- A failed `check` MUST fail with `PeerNotAuthorized`.

## Conversation

On each tunnel the catcher sends one HTTP/3 request, `POST /`, and the
pitcher answers `200` at once. The request body carries the catcher's
messages and the response body the pitcher's, each
$\mathrm{Prefixed}(\mathrm{U8}(\mathtt{kind}) \parallel
\mathtt{payload})$:

| Kind | Message | Payload |
| --- | --- | --- |
| 0 | `Hello` | `Hello` |
| 1 | `Data` | `U64(offset) ‖ bytes`, with 1 to `data_limit_bytes` bytes of `bytes` |
| 2 | `Ack` | `U64(received) ‖ U8(ended)`, with `ended` 0 or 1 |
| 3 | `End` | `U64(total)` |

Each side's half of the conversation is a stream of bytes numbered from 0.
`Data` carries the sender's stream from `offset`, and `End` gives its length.
`Ack` says the sender holds its peer's stream below `received`, and with
`ended` 1, all of it.

- A side MUST send an `Ack` again whenever what it says changes.
- A side MUST send its stream on a tunnel in order, from an offset its peer
  has acknowledged.
- A side MUST keep its stream's bytes and its `End` until its peer
  acknowledges them, to send again on a later tunnel.
- A message outside this schema MUST fail with `InvalidMessage` and close its
  tunnel, and one that breaks these rules SHOULD.

## States

Each side holds a state for every tunnel and one for its session. They change
as these two tables say, and the side does what its row says.

### A tunnel

A tunnel is ready when Step 11 produces it, joined when `join` has joined it,
and carrying when it carries the session.

| From | When | To | The side |
| --- | --- | --- | --- |
| ready | `join` joins it | joined | MUST send an `Ack`, if it is the tunnel's catcher |
| ready | `join` does not join it | closed | MUST close it |
| joined | an `Ack` arrives | carrying | MUST send an `Ack` before any `Data` or `End`, if it is the tunnel's pitcher |
| ready, joined | `handshake_budget_seconds` have passed since its handshake | closed | MUST close it |
| carrying | each side has acknowledged the other's `End` | closed | ends its body |
| any | the far side closes it, or its connection ends (Step 11) | closed | |

- A side MUST NOT send `Data` or `End` on a tunnel that is not carrying.
- The catcher acknowledges first, so on each tunnel the pitcher's session
  starts first.

### A session

A session has started once it has been linked.

| From | When | To | The side |
| --- | --- | --- | --- |
| seeking | a tunnel is joined | paired | has the peer `join` took |
| paired | its last joined tunnel closes | seeking | MAY make this change, and so take another peer |
| paired | a tunnel is carrying | linked | MUST NOT change its peer from now |
| linked | its last carrying tunnel closes | rejoining | |
| rejoining | a tunnel is carrying | linked | |
| rejoining | `rejoin_budget_seconds` have passed since it was last linked | over | MUST end the session |
| linked | each side has acknowledged the other's `End` | over | |

How a side finds its peer follows from its session's state:

| State | The side |
| --- | --- |
| seeking, paired, rejoining | MUST keep a publication active (Step 4), poll (Step 7), or both |
| linked | MAY retire its publication and MAY stop polling |

- Two sides meet when one pitches and the other catches.
- Once its session has started, a side MUST seal and open pitches under
  `rejoin_key` in place of `group_key` (Steps 5 and 8).
- Before that, a side SHOULD also open pitches under the `rejoin_key` of each
  peer it has sent an `Ack`, until `rejoin_budget_seconds` after their last
  joined tunnel closed: that peer's session may have started.

## Consumes

- Each ready tunnel and its two pins, from Step 11.
- `group_key`, from Step 3.
- A publication, a poll, or both, from Steps 4 and 7.
- Secure entropy and a monotonic clock, from the portal's platform.

## Produces

- For each side, the tunnels that carry its session.
