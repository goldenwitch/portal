# Step 3: Open a portal

Opening a portal is the first runtime step. It turns a member's secret
`portal.key` into a running `Portal`, which finds and reaches the group's
other members. Everything after this runs through a session the portal starts
here, as pitcher from Step 4 or as catcher from Step 7.

A member opens `portal.key` and gets a `Portal` that owns its `PortalKey`.
For each rendezvous, the portal starts a session in one role: a pitcher
session announces and accepts, and a catcher session discovers and connects.
One portal can pitch in one rendezvous while it catches in another.

## Portal

```text
open(path) -> Portal
    key = read portal.key at path        # Step 2's reader
    return Portal { key }

rendezvous(portal) -> Rendezvous         # the portal's community Dropspots
```

- A `Portal` MUST own its `PortalKey` for its whole life and use no other.
- A portal MUST find peers only through its `Rendezvous` (Steps 4 to 9), and
  reaches them over a separate direct tunnel (Steps 10 to 13).

## Sessions

```text
Role  = Pitcher | Catcher
State = Ready | Announced | Discovered | Connected | Closed

start(portal, role, rendezvous) -> Session
    if rendezvous is not rendezvous(portal): fail InvalidState
    return Session { portal, role, rendezvous, state: Ready }

operation               role     from               to          defined in
announce                Pitcher  Ready, Announced   Announced   Step 4
retire                  Pitcher  Announced          Ready       Step 14
accept                  Pitcher  Announced          Connected   Steps 10 to 12
discover                Catcher  Ready, Discovered  Discovered  Step 9
connect                 Catcher  Discovered         Connected   Steps 10 to 12
agreement, publication  either   Connected          Connected   Step 12
send_request            Catcher  Connected          Connected   Step 13
next_request            Pitcher  Connected          Connected   Step 13
close                   either   any                Closed      Step 14

perform(session, operation) -> output
    if operation's role is not session.role and not either,
            or session.state is not in operation's from:
        fail InvalidState                # before any network activity
    output = operation(session)
    session.state = operation's to
    return output
```

- Announcing again replaces the session's publication; discovering again
  takes the next handoff. Closing a closed session does nothing.
- Each operation's handoff, not the session's state, authorizes the next
  operation.

## Hands on

A session in one role: a pitcher session continues at Step 4, a catcher
session at Step 7.
