# Step 6: Write and store

Writing is where a pitch leaves its pitcher and enters the commons. Each
Dropspot keeps every pitch it receives in a slot it picks at random, where the
pitch waits to be read until a later write lands on the same slot.

The pitcher writes each pitch from Step 5 to the Dropspot it was sealed for.
The Dropspot replaces one of its slots, chosen uniformly at random, with the
pitch, and answers without saying which slot it replaced. The one idea:
nobody chooses where a pitch lands, not even its pitcher, so displacing a
pitch takes writing broadly.

## Dropspot

```text
store(index, body) -> status                    # a POST to write_path
    if this Dropspot does not serve index: return 400 Bad Request
    if |body| > slot_size_bytes: return 413 Payload Too Large
    if |body| < slot_size_bytes: return 400 Bad Request
    slot = an integer in 0 .. slots_per_dropspot - 1, uniformly at random
    slots[slot] = body
    return 204 No Content
```

- A Dropspot MUST hold exactly `slots_per_dropspot` slots of `slot_size_bytes`
  bytes, and every slot MUST start as bytes drawn from secure entropy.
- The slot choice MUST be uniform for every `slots_per_dropspot`, with no
  modulo bias, and MUST NOT depend on anything a caller sends. A write MAY
  replace the slot written a moment ago.
- A response MUST NOT reveal which slot a write replaced.
- A Dropspot MUST NOT require a caller to identify itself, MUST NOT decrypt or
  validate slot contents, and MUST NOT emit logs, telemetry, or diagnostics.
- Any other method or operation MUST return `405 Method Not Allowed`.

## Writing

```text
write(pitches)                                  # one round's pitches, from Step 5
    for each pitch, all launched at once, from one source address:
        POST pitch to write_path, with {index} = the pitch's Dropspot index,
             at that Dropspot's host
```

- The pitcher MUST write each pitch exactly once, to the Dropspot it was
  sealed for, and MUST NOT retry a write. A write's outcome is telemetry only.

## Transport

- A Dropspot is reached over HTTP/3 on QUIC, with TLS 1.3 and ALPN `h3`, at
  its `host` and `well_known_port`, connected to directly without SNI.
- Callers MUST NOT verify a Dropspot's certificate: a Dropspot is hostile
  storage by contract. A Dropspot requests no client certificate, and
  resumption and 0-RTT are disabled.
- One request has one deadline, `request_deadline_ms`, shared by every QUIC
  connection attempt, the HTTP/3 request, and its response. A deadline error
  names the phase in which it expired.

## Consumes

- One round's pitches, each for one Dropspot index, from Step 5.
- The `PortalKey`, whose manifest lists each Dropspot's `host`, from Step 3.
- Secure entropy, from each Dropspot's platform.

## Produces

- Each pitch, held in a random slot of its Dropspot until a later write
  replaces it.
