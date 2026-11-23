# Step 12: Session

A session is one conversation between two portals that outlives the tunnels
that carry it. Each end holds a session key and sends a `Hello` on every
tunnel: its public key, and its signature of the tunnel's two pins. The one
idea: a tunnel's pins belong to that tunnel alone, so only the two portals
that started a session can continue it.

## Session key and Hello

```math
\mathtt{Hello} = \mathtt{session\_public} \Vert
  \operatorname{Sign}(\mathtt{session\_private},
    \operatorname{Text}(\mathtt{"portal.session"}) \Vert
    \mathtt{pin}_c \Vert \mathtt{pin}_p)
```

- A session key is a fresh key pair of the `session` role's component, drawn
  from secure entropy. `session_private` MUST stay with the portal that drew
  it and MUST serve only that session.
- $\mathtt{pin}_c$ and $\mathtt{pin}_p$ are the tunnel's two pins, from
  Step 10.

## Joining

```text
join(session, tunnel, hello) -> nothing
    check hello is session_public ‖ signature, a public key and a signature
    check session_public is not session's own public key
    check Verify(session_public,
            Text("portal.session") ‖ tunnel.pin_c ‖ tunnel.pin_p, signature)
    if session has no peer:
        session.peer = session_public
    if session_public is session.peer:
        tunnel carries session
```

- Each side MUST send one `Hello` on every tunnel, before any other message,
  and MUST NOT send or accept any of the conversation on a tunnel until it
  carries the session.
- A failed `check` MUST fail with `PeerNotAuthorized`.
- A side MUST close a tunnel whose `Hello` does not let it carry the session.
- Once any of the conversation has passed, the session's peer MUST NOT
  change.

## Conversation

On each tunnel the catcher sends one HTTP/3 request, `POST /`, and the
pitcher answers `200`. The request body carries the catcher's messages and
the response body the pitcher's, each
$\operatorname{Prefixed}(\operatorname{U8}(\mathtt{kind}) \Vert
\mathtt{payload})$:

| Kind | Message | Payload |
| --- | --- | --- |
| 0 | `Hello` | `Hello` |
| 1 | `Data` | `U64(offset) ‖ bytes`, of 1 to `data_limit_bytes` bytes |
| 2 | `Ack` | `U64(received) ‖ U8(ended)`, with `ended` 0 or 1 |
| 3 | `End` | `U64(total)` |

Each end's half of the conversation is a stream of bytes numbered from 0.
`Data` carries the sender's stream from `offset`, and `End` gives its length.
`Ack` says the sender holds its peer's stream below `received`, and with
`ended` 1, all of it.

- The pitcher MUST close a tunnel whose request has not come within
  `handshake_budget_seconds` of its handshake.
- A side MUST send an `Ack` when a tunnel comes to carry its session, and
  again whenever what it says changes.
- A side MUST NOT send `Data` or `End` on a tunnel before an `Ack` arrives
  there, and MUST send its stream there in order, from an offset its peer has
  acknowledged.
- A side MUST keep its stream's bytes and its `End` until its peer
  acknowledges them, to send again on a later tunnel.
- A message outside this schema or these rules MUST fail with
  `InvalidMessage` and close its tunnel.
- When each side has acknowledged the other's `End`, each ends its body, and
  the session is over.

## Finding the peer

- While no tunnel carries its session, an end MUST keep a publication active
  (Step 4) and MUST poll (Step 7).
- While a tunnel carries its session, an end MAY retire its publication and
  MAY stop polling.
- A session that has lost every tunnel MUST end, failing with
  `DeadlineExceeded`, once none has carried it for `rejoin_budget_seconds`.

## Consumes

- Each ready tunnel and its two pins, from Step 11.
- A publication and a poll, from Steps 4 and 7.
- Secure entropy, from the portal's platform.

## Produces

- For each side, the tunnels that carry its session.
