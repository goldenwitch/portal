# Step 12: Agree time

Agreeing time gives the tunnel a clock both ends share. The two portals'
clocks were never compared before this step, so nothing earlier can set a
deadline across them; from here on, any time the application exchanges over
the tunnel is read on the shared clock.

On the connection from Step 11, the catcher asks the pitcher for the time and
then confirms what it saw. The four timestamps fix one offset between the two
clocks, and each side computes the same agreement from them. The one idea:
the offset is negotiated once and holds for the tunnel's whole life,
however long keep-alive makes it.

## Exchange

Let $t_1$ and $t_4$ be readings of the catcher's clock and $t_2$ and $t_3$ of
the pitcher's, in Unix milliseconds.

```text
exchange_catcher(connection) -> Agreement
    t1 = now
    POST time_path with header portal-time-catcher-sent-ms: t1
    check the response is 200 with headers
        portal-time-pitcher-received-ms: t2, portal-time-pitcher-sent-ms: t3
    t4 = now
    POST confirm_path with headers
        portal-time-catcher-sent-ms: t1, portal-time-pitcher-received-ms: t2,
        portal-time-pitcher-sent-ms: t3, portal-time-catcher-received-ms: t4
    check the response is 200
    return agree(t1, t2, t3, t4)

exchange_pitcher(connection) -> Agreement
    check the first request is a POST to time_path
    t2 = now
    t3 = now
    respond 200 with headers
        portal-time-pitcher-received-ms: t2, portal-time-pitcher-sent-ms: t3
    check the second request is a POST to confirm_path whose t1, t2, and t3
        are the ones already exchanged
    agreement = agree(t1, t2, t3, t4)
    respond 200
    return agreement
```

- `time_path` and `confirm_path` are the Protocol block's opening paths.
  Timestamps are decimal integers in their shortest base-10 form.
- Each request and response MUST carry exactly the headers shown, each once,
  no query, and an empty body. The pitcher MUST process the two requests in
  order, MUST reject any other stream before the exchange completes, and
  MUST expose no request to the application before it does.
- A message that breaks these rules MUST fail with `InvalidMessage`, any other
  `check` with `InvalidNegotiation`, and an unavailable clock with
  `ClockUnavailable`. A failure on either side MUST close the connection with
  the Protocol block's negotiation close code and reason.

## Agreement

Let `clock_uncertainty_ms` be the Protocol block's clock uncertainty.

```text
agree(t1, t2, t3, t4) -> Agreement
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
    }
```

- `offset` estimates the pitcher's clock minus the catcher's, with error at
  most `delay / 2` plus the half millisecond its halving drops. A side's
  shared time is its own clock plus its own offset, so both sides read one
  shared clock, within `uncertainty` of each other.
- Both sides compute the agreement from the same four timestamps, so they
  hold identical agreements without sending one.
- The agreement MUST NOT be renegotiated, and it has no expiry: it holds for
  the tunnel's whole life, which only idleness or a close ends.
- `uncertainty` bounds the error at `established`. Each side's clock drifts
  from then on, so a reader of the shared clock on a long tunnel MUST allow
  for drift beyond `uncertainty`; nothing in Portal can measure it.
- Each side SHOULD read a clock that does not step while the tunnel lives,
  since its shared time follows that clock.
- Arithmetic is on signed 64-bit integers; overflow MUST fail with
  `InvalidNegotiation`.

## Readiness

- The pitcher MUST make the connection ready only if its `Portal` and the
  window's publication are still active once the exchange completes.
  Retirement of the publication and this check MUST be serialized:
  retirement first fails the exchange, and readiness first leaves the
  connection to its agreement.
- The catcher MUST make the connection ready only if its `Portal` is still
  active once the exchange completes.

## Consumes

- An authenticated connection and its window, from Step 11.
- A clock, from each portal's platform.

## Produces

- A ready tunnel: the HTTP/3 connection, which the application uses
  directly, and its agreement: the catcher and pitcher offsets, the
  uncertainty, and the shared `established` time.
