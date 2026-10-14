# Step 6: Write and store

Writing is where a pitch leaves its pitcher and enters the commons. Each
Dropspot keeps every pitch it receives in a slot it picks at random, where a
reader can find it until a later write lands on the same slot.

The pitcher writes each pitch from Step 5 to the Dropspot index it was sealed
for. The Dropspot replaces one of its slots, chosen at random, with the pitch,
and answers without saying which slot it replaced. The one idea: nobody
chooses where a pitch lands, so displacing a pitch takes writing broadly.

## Dropspot

```text
store(body) -> status                           # a POST to write_path
    if |body| > slot_size_bytes: return 413 Payload Too Large
    if |body| < slot_size_bytes: return 400 Bad Request
    slot = an integer in 0 .. slots_per_dropspot - 1
    slots[slot] = body
    return 204 No Content
```

- A Dropspot MUST hold exactly `slots_per_dropspot` slots of `slot_size_bytes`
  bytes, and every slot MUST start as bytes drawn from secure entropy.
- Each write's `slot` MUST be drawn uniformly from secure entropy,
  independently of every other choice and of anything a caller sends.
- A write MUST NOT reveal which slot it replaced, in its response or its
  timing.
- A Dropspot MUST NOT require a caller to identify itself, MUST NOT decrypt or
  validate slot contents, and MUST NOT emit logs, telemetry, or diagnostics.
- Any request other than a write or a read of all its slots MUST return
  `405 Method Not Allowed`.

## Writing

```text
write(pitches)
    for each pitch, all launched at once:
        POST pitch to the host of its Dropspot index y, at write_path
            with {index} = y in decimal, without leading zeros
```

- The pitcher MUST write each pitch to the index it was sealed for, because a
  pitch counts toward a window's quorum only there.
- The pitcher MUST write each pitch exactly once and MUST NOT retry a write;
  a write's outcome is telemetry only.
- The pitcher MUST write a round from one source address per address family.

## Transport

- Callers MUST reach a Dropspot over HTTP/3 on QUIC, at its `host` and
  `well_known_port`, connecting directly without SNI, with TLS 1.3, ALPN `h3`,
  and the Protocol block's cipher suites and key exchange.
- Callers MUST NOT verify a Dropspot's certificate. A Dropspot MUST NOT
  request a client certificate, and both sides MUST disable resumption and
  0-RTT.
- One request MUST have one deadline, `request_deadline_ms`, shared by every
  QUIC connection attempt, the HTTP/3 request, and its response. A deadline
  error MUST name the phase in which it expired.

## Consumes

- One round's pitches, from Step 5.
- The `PortalKey`, from Step 3.
- Secure entropy, from each Dropspot's platform.

## Produces

- Each pitch, held in a random slot of its Dropspot until a later write
  replaces it.
