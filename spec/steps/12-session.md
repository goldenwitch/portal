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
\mathtt{Hello} &= \mathtt{session\_public} \Vert
  \mathtt{agreement\_public} \Vert
  \operatorname{Sign}(\mathtt{session\_private},
    \operatorname{Text}(\mathtt{"portal.session"}) \Vert
    \mathtt{pin}_c \Vert \mathtt{pin}_p \Vert
    \mathtt{agreement\_public}) \\
\mathtt{rejoin\_key} &= \operatorname{MAC}(\mathtt{group\_key},
  \operatorname{Text}(\mathtt{"portal.session.rejoin"}) \Vert
  \operatorname{Agree}(\mathtt{agreement\_private},
    \mathtt{agreement\_public}') \Vert
  \mathtt{session\_public}_{<} \Vert \mathtt{session\_public}_{>})
\end{aligned}
```

- A session key is a fresh key pair of the `session` role's component, and an
  agreement key one of the `session_agreement` role's, both drawn from secure
  entropy. Their private keys MUST stay with the portal that drew them and
  MUST serve only that session.
- $\mathtt{pin}_c$ and $\mathtt{pin}_p$ are the tunnel's two pins, from
  Step 10.
- $\mathtt{agreement\_public}'$ is the peer's.
  $\mathtt{session\_public}_{<}$ and $\mathtt{session\_public}_{>}$ are the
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
- A side MUST close a tunnel that `join` does not join.
- A tunnel carries a session once it is joined and an `Ack` has arrived on
  it. A session starts when a tunnel first carries it.
- Once a session has started, its peer MUST NOT change. Before that, a side
  MAY take another peer once no joined tunnel is left.

## Conversation

On each tunnel the catcher sends one HTTP/3 request, `POST /`, and the
pitcher answers `200` at once. The request body carries the catcher's
messages and the response body the pitcher's, each
$\operatorname{Prefixed}(\operatorname{U8}(\mathtt{kind}) \Vert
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

- A side MUST close a tunnel that does not carry its session within
  `handshake_budget_seconds` of its handshake.
- The catcher MUST send an `Ack` when a tunnel is joined, and the pitcher
  when the tunnel carries its session, before any `Data` or `End`, so on each
  tunnel the pitcher's session starts first. Each MUST send an `Ack` again
  whenever what it says changes.
- A side MUST NOT send `Data` or `End` on a tunnel that does not carry the
  session, and MUST send its stream there in order, from an offset its peer
  has acknowledged.
- A side MUST keep its stream's bytes and its `End` until its peer
  acknowledges them, to send again on a later tunnel.
- A message outside this schema MUST fail with `InvalidMessage` and close its
  tunnel, and one that breaks these rules SHOULD.
- When each side has acknowledged the other's `End`, each ends its body, and
  the session is over.

## Finding the peer

- While no tunnel carries its session, a side MUST keep a publication active
  (Step 4), poll (Step 7), or both. Two sides meet when one pitches and the
  other catches.
- While a tunnel carries its session, a side MAY retire its publication and
  MAY stop polling.
- Once its session has started, a side MUST seal and open pitches under
  `rejoin_key` in place of `group_key` (Steps 5 and 8).
- Before that, a side SHOULD also open pitches under the `rejoin_key` of each
  peer it has sent an `Ack`, until `rejoin_budget_seconds` after their last
  joined tunnel closed: that peer's session may have started.
- A session that has lost every tunnel MUST end once none has carried it for
  `rejoin_budget_seconds`.

## Consumes

- Each ready tunnel and its two pins, from Step 11.
- `group_key`, from Step 3.
- A publication, a poll, or both, from Steps 4 and 7.
- Secure entropy and a monotonic clock, from the portal's platform.

## Produces

- For each side, the tunnels that carry its session.
