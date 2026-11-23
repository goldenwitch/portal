# Step 12: Session

A session is one conversation between two portals that outlives the tunnels
that carry it. A tunnel stays with the source its knock admitted (Step 11), so
when a path is lost the two portals rendezvous again, and the session goes on
over the new tunnel. This step is how a tunnel shows which session it
continues.

Each end of a session holds a session key. On every tunnel it sends a `Hello`:
its public key, and its signature of that tunnel's two pins. A tunnel carries
a session only once the `Hello` of the session's peer has verified on it. The
one idea: a tunnel's pins belong to that tunnel alone, so a signature of them
shows that the holder of the session key is at the far end of this tunnel,
and only the two portals that started a session can continue it.

## Session key and Hello

```math
\mathtt{Hello} = \mathtt{session\_public} \Vert
  \operatorname{Sign}(\mathtt{session\_private},
    \operatorname{Text}(\mathtt{"portal.session"}) \Vert
    \mathtt{pin}_c \Vert \mathtt{pin}_p)
```

- A session key is a fresh key pair of the `session` role's component, drawn
  from secure entropy when a portal opens a session. `session_private` MUST
  stay with the portal that drew it, MUST serve only that session, and MUST
  be dropped when the session ends.
- `session_public` names one end of a session. It is not secret: a portal
  sends it on every tunnel, to whichever member is at the far end.
- $\mathtt{pin}_c$ and $\mathtt{pin}_p$ are the pins of the tunnel's two
  tunnel keys, from Step 10. Each portal draws a fresh tunnel key for every
  tunnel, and the handshake proves that the far end holds the other
  (Step 11), so a `Hello` verifies on no tunnel but the one it was made for:
  it cannot be replayed on a later tunnel or relayed through another member.
- A session key is never a tunnel key. A knock and a reply each carry a
  tunnel key's pin unsealed, so a key that served two tunnels would show an
  observer the same pin twice.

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
  accept any of the conversation on a tunnel until `join` has let that tunnel
  carry the session.
- A `Hello` that fails a `check` MUST fail with `PeerNotAuthorized`: nothing
  at the far end proved the key it names. A side's own `Hello` verifies on
  the tunnel it was sent on, which is why `join` refuses the side's own key.
- A `Hello` of any key but the peer's belongs to another session, and its
  tunnel carries nothing of this one.
- A session's peer is the key of the first `Hello` that joins it. Once any of
  the conversation has passed between the two, the peer MUST NOT change until
  the session ends.
- A group has no member identities (Step 2), so any member can start a
  session with any other. Joining proves which session a tunnel continues,
  not which member its peer is.

## Finding the peer

A session's two ends find each other by rendezvous, as any two members do,
and neither knows which of them will be found. So each end takes both roles
while no tunnel carries its session, and is free to leave both while one
does.

- While no tunnel carries its session, an end MUST keep a publication active
  (Step 4), replacing it when it ends, and MUST poll (Step 7), both at once.
  It answers knocks for its own windows, knocks every other window it
  observes, and gives each ready tunnel that either role yields to `join`.
- Once a tunnel carries the session, the end MAY retire its publication and
  MAY stop polling. An end that does both writes nothing to the Dropspots and
  reads nothing from them, so they see it only while it looks for its peer.
  An end that keeps a role can gain another tunnel through it, and that
  tunnel carries the session too once it joins.
- A handshake still running when a publication retires fails, as Step 11
  requires. A tunnel whose handshake completed first is kept.
- An end learns that a tunnel is lost when its connection closes or times out
  (Step 11). A lost path closes nothing, so `idle_timeout_seconds` sets how
  soon it is noticed. When no tunnel carries the session any longer, the
  first rule holds again.

## Consumes

- Each ready tunnel and its two pins, from Step 11.
- A publication of its own and a poll, from Steps 4 and 7.
- Secure entropy, from the portal's platform.

## Produces

- For each side, the tunnels that carry its session, each joined by the
  `Hello` of the session's peer.
