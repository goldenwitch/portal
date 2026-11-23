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

- Each side MUST send its `Hello` first on every tunnel, and MUST NOT send or
  accept any of the conversation on a tunnel until it carries the session.
- A failed `check` MUST fail with `PeerNotAuthorized`.
- Once any of the conversation has passed, the session's peer MUST NOT
  change.

## Finding the peer

- While no tunnel carries its session, an end MUST keep a publication active
  (Step 4) and MUST poll (Step 7).
- While a tunnel carries its session, an end MAY retire its publication and
  MAY stop polling.

## Consumes

- Each ready tunnel and its two pins, from Step 11.
- A publication and a poll, from Steps 4 and 7.
- Secure entropy, from the portal's platform.

## Produces

- For each side, the tunnels that carry its session.
