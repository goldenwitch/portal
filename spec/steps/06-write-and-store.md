# Step 6: Write and store

Writing is where a pitch leaves its pitcher and enters the commons. Each
Dropspot keeps every pitch it receives in a slot it picks at random, where a
reader can find it until a later write lands on the same slot. This step is
the source of truth for the Dropspot write contract, which every Dropspot and
every writer follow: the slots, the write request and its responses, and the
transport.

The pitcher writes each pitch from Step 5 to the Dropspot it was sealed for.
The Dropspot replaces one of its slots, chosen at random, with the pitch, and
answers without saying which slot it replaced. The one idea: nobody chooses
where a pitch lands, so displacing a pitch takes writing broadly.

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
  bytes, and every slot SHOULD start as bytes drawn from secure entropy, so
  a written slot looks like an unwritten one. A Dropspot is trusted for
  nothing, so nothing depends on it.
- Each write's `slot` MUST be drawn uniformly from secure entropy,
  independently of every other choice and of anything a caller sends.
- A write MUST NOT reveal which slot it replaced, in its response or its
  timing.
- A Dropspot MUST NOT require a caller to identify itself, MUST NOT decrypt or
  validate slot contents, and MUST NOT emit logs, telemetry, or diagnostics.

### Transport

- A Dropspot MUST serve, and callers MUST reach it, over HTTP/3 on QUIC at
  its `host` and `well_known_port`, without SNI, using TLS 1.3 and ALPN `h3`.
  TLS 1.3's mandatory cipher suite and key exchange let any two sides connect,
  so the contract names no others.
- A Dropspot presents a certificate of its own, such as a self-signed one, and
  callers MUST NOT verify it: a Dropspot is listed only by address and trusted
  for nothing, so there is nothing to verify it against.
- A caller's request SHOULD carry no header or trailer fields and no query,
  only the pseudo-header fields HTTP/3 requires. Any field could tell one
  caller from another or link its requests, as `User-Agent`, `Accept-Language`,
  and cookies can. None is needed: `slot_size_bytes` fixes a body's length and
  HTTP/3 frames it, so a caller need send neither `content-length` nor
  `user-agent`, though RFC 9110 recommends both.
- A caller MUST give up on a request `request_deadline_ms` after starting it,
  counting connecting, sending, and receiving together, so a slow Dropspot
  cannot hold the caller.

## Writing

```text
write_round(pitches) -> outcomes
    for each pitch, all launched at once:
        write(y, pitch) for its Dropspot index y
    return each write's status or error
```

- The pitcher MUST write each pitch to the Dropspot it was sealed for, because a
  pitch counts toward a window's quorum only there.
- The pitcher MUST write each pitch exactly once and MUST NOT retry a write;
  a write's status or error is telemetry only.

## Consumes

- Each round's pitches, from Step 5.
- Any other body, from any writer.
- The pitcher's `PortalKey`, from Step 3.
- Each Dropspot's settings, from its operator.
- Secure entropy, from each Dropspot's platform.

## Produces

- Each pitch, held in a random slot of the Dropspot it was sealed for until a
  later write replaces it.
- Each write's status or error.
