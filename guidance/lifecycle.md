# Choosing the lifecycle budgets

The lifecycle settings bound how long a portal waits. The
[manifest](../spec/manifest.md#constraints) accepts any values for them, so
keeping them in proportion is the minter's part.

## `rejoin_budget_seconds`

A session that has lost every tunnel ends once none has carried it for
`rejoin_budget_seconds`
([step 12](../spec/steps/12-session.md#finding-the-peer)). In that time its
two sides have to notice the loss, find each other, and build a tunnel, so the
budget should exceed the sum of:

- **Noticing.** A side that hears nothing notices a lost path within about
  one and a half times `idle_timeout_seconds`
  ([step 11](../spec/steps/11-handshake.md#connection)), while the other side
  may have noticed at once and begun to count.
- **A handshake that never completes.** A catcher waits up to
  `handshake_budget_seconds` on a handshake whose pitcher retired its
  publication, and knocks nothing else meanwhile.
- **Discovery.** A window takes its
  [latency](../spec/formalism.md#latency) to be observed.

At the reference values that is 45 seconds, 30 seconds, and the latency,
inside a budget of 120 seconds. A budget no longer than the handshake budget
leaves a session that hits that wait no time to recover.

## `idle_timeout_seconds`

Zero means a tunnel is never timed out, so a path that fails silently is
never noticed and its session waits forever.

## `handshake_budget_seconds`

It bounds the handshake ([step 11](../spec/steps/11-handshake.md#connection))
and how long a tunnel may take, from its handshake, to carry its session
([step 12](../spec/steps/12-session.md#conversation)). It should cover a few
round trips between the slowest pair of members.
