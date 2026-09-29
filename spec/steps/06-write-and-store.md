# Step 6: Write and store

The pitcher writes each pitch to its Dropspot, and the Dropspot stores it in a
slot of its own choosing.

## Who

A pitcher, as writer, and each Dropspot.

## Settings

| Setting | Used for |
| --- | --- |
| `slots_per_dropspot` | Storage size and slot choice |
| `slot_size_bytes` | Exact write size |
| `dropspots_written_per_round` | Writes launched for a round |
| Dropspot paths and well-known port | Addressing a write to an index |
| Dropspot request deadline (5 s) | One logical request |
| TLS 1.3 and ALPN `h3` | Dropspot transport |

## Requirements

**Storage**

A Dropspot holds exactly `slots_per_dropspot` slots of exactly
`slot_size_bytes` bytes each and offers two operations, write and read, and
nothing else.

- Every slot starts as bytes drawn from secure entropy, so a never-written slot
  cannot be told apart from a written one.
- A write carries exactly `slot_size_bytes` bytes and replaces one slot. The
  Dropspot chooses the slot uniformly at random from all its slots, including
  one written a moment ago. The write names no slot, the caller cannot
  influence the choice, and the response carries nothing about which slot was
  replaced.
- Uniform choice holds for every `slots_per_dropspot`. A selector that reduces
  entropy modulo `slots_per_dropspot` rejects samples that would bias the
  result. Deterministic selectors are test
  fixtures only.
- Neither operation requires the caller to identify itself.
- A Dropspot never decrypts or validates slot contents, and it emits no logs,
  telemetry, or diagnostics of any kind.

**Why random slots matter**

A write cannot target a slot, so a flooder who wants to displace a pitch must
overwrite broadly, while a pitcher needs one write per chosen Dropspot per
round. If slot choice were deterministic, caller-supplied, or predictable, one
adversarial write per honest write would suffice. The
[discovery formalism](../formalism.md) quantifies the survival of a pitch and
the cost of flooding. A pitcher may overwrite its own earlier pitch; the next
round serves as the retry.

**Writing**

- The pitcher writes each pitch once, to the index it was sealed for, from one
  source address.
- All writes of a round are launched in parallel. Writes are fire and
  forget: no write is retried, and outcomes are telemetry only.

**Transport**

Each Dropspot is carried over QUIC/HTTP/3 with TLS 1.3 and ALPN `h3`. Callers do not verify its certificate:
the Dropspot is hostile storage by contract. It requests no client
certificate, and resumption and 0-RTT are disabled.

```text
POST /dropspot/{index}/write
POST /dropspot/{index}/read
```

Write responses are `204 No Content` on success, `413 Payload Too Large` above
the slot size, and `400 Bad Request` below it. An index outside the community,
or one the process does not serve, returns `400 Bad Request`; an unsupported
method or operation returns `405 Method Not Allowed`.

One logical request has a single deadline shared by every sequential QUIC
connect attempt, HTTP/3 request setup, and response collection. A deadline
error names the phase in which it expired. A target is the Dropspot's host, a
dotted IPv4 literal or a bracketed IPv6 literal, at the well-known port,
connected to directly without SNI.

Network metadata (caller addresses, timing, request sizes) is visible to the
Dropspot and to the path. The Dropspot learns no identity, channel, or pitch
content.

## Hands on

Each pitch sits in a random slot of its Dropspot until overwritten, for
[step 7](07-poll.md) to read.
