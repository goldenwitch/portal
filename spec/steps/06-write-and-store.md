# Step 6: Write and store

Writing is where a pitch leaves its pitcher and enters the commons. Each
Dropspot keeps every pitch it receives in a slot it picks at random, where a
reader can find it until a later write lands on the same slot. This step is
the source of truth for the Dropspot write contract, which every Dropspot and
every writer follow: the slots, the write request and its responses, and the
transport.

The pitcher writes each pitch from Step 5 to the Dropspot index it was sealed
for. The Dropspot replaces one of its slots, chosen at random, with the pitch,
and answers without saying which slot it replaced. The one idea: nobody
chooses where a pitch lands, so displacing a pitch takes writing broadly.

## Dropspot write contract

```text
write(y, body) -> status or error
    POST body to the host of Dropspot index y, at write_path
    return the POST's status or error

store(body) -> status
    if |body| > slot_size_bytes: return 413 Content Too Large
    if |body| < slot_size_bytes: return 400 Bad Request
    slot = an integer in 0 .. slots_per_dropspot - 1
    slots[slot] = body
    return 204 No Content
```

- A Dropspot MUST answer each POST to `write_path` with `store` of its body,
  and any request that is neither that nor the read Step 7 defines with
  `405 Method Not Allowed`.
- A Dropspot MUST hold exactly `slots_per_dropspot` slots of `slot_size_bytes`
  bytes, and every slot MUST start as bytes drawn from secure entropy.
- Each write's `slot` MUST be drawn uniformly from secure entropy,
  independently of every other choice and of anything a caller sends.
- A write MUST NOT reveal which slot it replaced, in its response or its
  timing.
- A Dropspot MUST NOT require a caller to identify itself, MUST NOT decrypt or
  validate slot contents, and MUST NOT emit logs, telemetry, or diagnostics.

### Transport

- A Dropspot MUST serve, and callers MUST reach it, over HTTP/3 on QUIC at
  its `host` and `well_known_port`, without SNI, using TLS 1.3, ALPN `h3`, and
  every cipher suite and key-exchange group the Protocol block lists.
- A Dropspot MUST present an X.509 v3 certificate with the Protocol block's
  leaf key and leaf signature, callers MUST NOT verify it, and a Dropspot
  MUST NOT request a client certificate.
- A caller MUST open a new connection, from a new local UDP port, for each
  request, close it after the response, and carry no state from one
  connection to the next: both sides MUST disable resumption and 0-RTT, and a
  caller MUST NOT send an address-validation token from an earlier connection.
- A caller's request MUST carry no header or trailer fields and no query, only
  the pseudo-header fields HTTP/3 requires. Any field could tell one caller
  from another or link its requests, as `User-Agent`, `Accept-Language`, and
  cookies can. None is needed: `slot_size_bytes` fixes a body's length and
  HTTP/3 frames it, so a caller sends neither `content-length` nor
  `user-agent`, though RFC 9110 recommends both.
- One request MUST have one deadline, `request_deadline_ms`, shared by every
  QUIC connection attempt, the HTTP/3 request, and its response. A deadline
  error MUST name the phase in which it expired.

## Writing

```text
write_round(pitches) -> outcomes
    for each pitch, all launched at once:
        write(y, pitch) for its Dropspot index y
    return each write's status or error
```

- The pitcher MUST write each pitch to the index it was sealed for, because a
  pitch counts toward a window's quorum only there.
- The pitcher MUST write each pitch exactly once and MUST NOT retry a write;
  a write's status or error is telemetry only.

## Consumes

- One round's pitches, from Step 5.
- The `PortalKey`, from Step 3, at the pitcher.
- Each Dropspot's settings, from its operator.
- Secure entropy, from each Dropspot's platform.

## Produces

- Each Dropspot's slots, each holding its starting bytes or the last body
  written to it.
- Each write's status or error.
