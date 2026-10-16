# Step 12: Authorize and agree time

Authorizing is where the tunnel becomes the group's: on the connection from
Step 11, each side proves it holds the window's key, and the two agree how
their clocks differ for the rest of the tunnel's life. Nothing reaches the
application before both are done.

The catcher and the pitcher run a four-message opening exchange over HTTP/3:
the catcher asks for the time, the pitcher answers, the catcher confirms, and
the pitcher acknowledges. Every message carries a proof keyed by the window's
key and bound to this TLS connection, and the four timestamps they carry fix
one clock offset. The one idea: the window's key, which only the pitcher and a
catcher that observed the window hold, authorizes the connection, and the TLS
exporter pins every proof to it.

## Proof

Let `key`, `publication_id`, and `w` be the connection's window, and `fresh`
the knock that admitted it.

```math
\begin{aligned}
\mathtt{tunnel\_key} &=
  \operatorname{HMAC\text{-}SHA256}(\operatorname{Scalar}(\mathtt{key}),
    \operatorname{Text}(\mathtt{"portal.tunnel.key"})) \\
\mathtt{tunnel\_context} &=
  \operatorname{Text}(\mathtt{"portal.tunnel.context"}) \Vert
  \mathtt{community\_hash} \Vert \mathtt{publication\_id} \Vert
  \operatorname{U64}(\mathtt{w}) \Vert \mathtt{fresh} \Vert
  \operatorname{Text}(\mathtt{"catcher"}) \Vert
  \operatorname{Text}(\mathtt{"pitcher"}) \\
\mathtt{exporter\_value} &=
  \operatorname{TLS\text{-}Exporter}(\mathtt{"EXPORTER-Portal-Authorization"},
    \operatorname{SHA256}(\mathtt{tunnel\_context}), 32) \\
\operatorname{Proof}(\mathtt{stage},\mathtt{fields}) &=
  \operatorname{HMAC\text{-}SHA256}(\mathtt{tunnel\_key},
    \operatorname{Text}(\mathtt{"portal.tunnel.proof"}) \Vert
    \mathtt{exporter\_value} \Vert
    \operatorname{SHA256}(\mathtt{tunnel\_context}) \Vert
    \operatorname{U8}(\mathtt{stage}) \Vert
    \operatorname{Prefixed}(\mathtt{fields}))
\end{aligned}
```

| Stage | Sender and meaning | `fields` |
| --- | --- | --- |
| 1 | Catcher time request | $\operatorname{I64}(t_1)$ |
| 2 | Pitcher time response | $\operatorname{I64}(t_1) \Vert \operatorname{I64}(t_2) \Vert \operatorname{I64}(t_3) \Vert \operatorname{I64}(\mathtt{offered\_ms})$ |
| 3 | Catcher confirmation | $\operatorname{I64}(t_1) \Vert \operatorname{I64}(t_2) \Vert \operatorname{I64}(t_3) \Vert \operatorname{I64}(t_4) \Vert \operatorname{I64}(\mathtt{lifetime\_ms})$ |
| 4 | Pitcher acknowledgement | The same fields as stage 3 |
| 5 | Catcher action, in Step 13 | $\operatorname{Text}(\mathtt{action\_id}) \Vert \operatorname{U64}(\mathtt{sequence}) \Vert \operatorname{I64}(\mathtt{not\_before\_ms}) \Vert \operatorname{I64}(\mathtt{expires\_ms})$ |

- `TLS-Exporter` is the TLS 1.3 exporter of RFC 8446 section 7.5, with the
  label as its exact ASCII bytes. Its value depends on this connection's
  handshake, so a proof cannot move to another connection, and the stage
  fixes its direction.
- Only the pitcher and a catcher that rebuilt the window hold `key`, so a
  valid stage-1 proof is the pitcher's evidence, on this connection, that
  the catcher observed the window.
- `community_hash` is the raw 32 bytes of the community hash, so every tunnel
  context binds its community. The context names the window and its knock,
  never an address, so address translation and QUIC migration change nothing.
- `exporter_value` and `tunnel_key` MUST NOT appear in any header, log, or
  diagnostic.

## Opening exchange

Let $t_1$ and $t_4$ be the catcher's clock and $t_2$ and $t_3$ the pitcher's,
in trusted Unix milliseconds.

```text
open_catcher(connection) -> Agreement
    t1 = now
    POST time_path, with headers
        portal-time-catcher-sent-ms: t1
        portal-session-proof: Proof(1, t1)
    check the response is 200 and its proof is Proof(2, t1, t2, t3, offered_ms)
    t4 = now
    lifetime_ms = min(offered_ms, milliseconds to the connection's deadline)
    POST confirm_path, with headers
        portal-time-catcher-sent-ms: t1, portal-time-pitcher-received-ms: t2,
        portal-time-pitcher-sent-ms: t3, portal-time-catcher-received-ms: t4,
        portal-time-lifetime-ms: lifetime_ms,
        portal-session-proof: Proof(3, t1, t2, t3, t4, lifetime_ms)
    check the response is 200, its lifetime is lifetime_ms, and its proof is
        Proof(4, t1, t2, t3, t4, lifetime_ms)
    return agree(t1, t2, t3, t4, lifetime_ms)

open_pitcher(connection) -> Agreement
    check the first request is a POST to time_path
    t2 = now
    check its proof is Proof(1, t1)
    offered_ms = milliseconds to the connection's deadline
    t3 = now
    respond 200, with headers
        portal-time-pitcher-received-ms: t2, portal-time-pitcher-sent-ms: t3,
        portal-time-lifetime-ms: offered_ms,
        portal-session-proof: Proof(2, t1, t2, t3, offered_ms)
    check the second request is a POST to confirm_path, whose t1, t2, and t3
        are the ones already exchanged, with 0 < lifetime_ms <= offered_ms
    check the publication of the connection's window is active
    check its proof is Proof(3, t1, t2, t3, t4, lifetime_ms)
    agreement = agree(t1, t2, t3, t4, lifetime_ms)
    respond 200, with headers
        portal-time-lifetime-ms: lifetime_ms,
        portal-session-proof: Proof(4, t1, t2, t3, t4, lifetime_ms)
    return agreement
```

- `time_path` and `confirm_path` are the Protocol block's opening paths.
  Timestamps and lifetimes are decimal integers in their shortest base-10
  form, and each proof is `Hex` of its 32 bytes, compared in constant time.
- Each request and response MUST carry exactly the headers shown, each once,
  no query, and an empty body. The pitcher MUST process the two requests in
  order, MUST reject any other stream before the exchange completes, and
  MUST expose no request to the application before it does.
- A proof that fails MUST fail with `ConnectionBindingFailed`, a message that
  fails the rules above with `InvalidMessage`, any other `check` with
  `InvalidNegotiation`, and an untrusted clock with `ClockUnavailable`. A
  failure on either side MUST close the connection with the Protocol block's
  negotiation close code and reason.
- The exchange MUST complete within `handshake_budget_seconds` of the
  handshake's start.

## Time agreement

A tunnel agrees its clocks once, as an offset that holds for the tunnel's
life. Let `clock_uncertainty_ms` be the Protocol block's clock uncertainty.

```text
agree(t1, t2, t3, t4, lifetime_ms) -> Agreement
    check t1 <= t4 and t2 <= t3
    delay = (t4 - t1) - (t3 - t2)
    check delay >= 0
    offset = floor(((t2 - t1) + (t3 - t4)) / 2)
    catcher_offset = floor(offset / 2)
    pitcher_offset = catcher_offset - offset
    established = floor((t1 + t4) / 2) + catcher_offset
    return Agreement {
        catcher_offset, pitcher_offset,
        uncertainty: clock_uncertainty_ms + ceil(delay / 2) + 1,
        established,
        valid_until: established + lifetime_ms,
    }
```

- `offset` estimates the pitcher's clock minus the catcher's, with error at
  most `delay / 2` plus the half millisecond its halving drops. A side's
  shared time is its local clock plus its own offset, so both sides read one
  shared clock, and a local sample `t` places the shared instant within
  `uncertainty` of `t` plus that side's offset.
- Both sides compute the agreement from the same four timestamps and
  lifetime, so they hold identical agreements without sending one.
- The agreement MUST hold until `valid_until` and MUST NOT be renegotiated: it
  lasts exactly as long as the connection may.
- Arithmetic is on signed 64-bit integers; overflow MUST fail with
  `InvalidNegotiation`.

## Readiness

- The pitcher MUST send the stage-4 acknowledgement, then atomically check
  that its `Portal` is active, that the window's publication is active, and
  that the connection's deadline has not passed, before making the connection
  ready. Retirement of the publication and this check MUST be serialized:
  retirement first fails the exchange, and readiness first leaves the
  connection under its own deadline.
- The catcher MUST make the connection ready only after it checks the
  stage-4 acknowledgement, that its `Portal` is active, and that the
  connection's deadline has not passed.

## Consumes

- A connection, from Step 11: its window, the knock's `fresh`, its leaves,
  and its deadline.
- The window's `key` and publication id: the catcher's from Step 9, and the
  pitcher's from Step 4.
- The `PortalKey`'s community hash, from Step 3.
- A clock, from each portal's platform.

## Produces

- A ready tunnel: the connection, its window, and its deadline.
- Its agreement: the catcher and pitcher offsets, the uncertainty, and the
  shared `established` and `valid_until` times.
- `tunnel_key` and `exporter_value`, for the stage-5 proofs.
