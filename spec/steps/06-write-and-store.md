# Step 6: Write and store

The pitcher writes each pitch to its Dropspot, and the Dropspot stores it in a
slot of its own choosing.

## Who

A pitcher, as writer, and each Dropspot.

## Settings

| Setting | Scope | Used for |
| --- | --- | --- |
| M, slots per Dropspot | Community | Storage size and slot choice |
| S, slot size | Community | Exact write size |
| Dropspot paths | Community | Addressing a write to an index |
| Dropspot request deadline (5 s) | Community | One logical request |
| SNI for IP literals (`dropspot.invalid`) | Community | Connecting to an IP-literal Dropspot |
| TLS 1.3 and ALPN `h3` | Protocol | Dropspot transport |

## Requirements

**Storage**

A Dropspot holds exactly M slots of exactly S bytes each and offers two
operations, write and read, and nothing else.

- Every slot starts as bytes drawn from secure entropy, so a never-written slot
  cannot be told apart from a written one.
- A write carries exactly S bytes and replaces one slot. The Dropspot chooses
  the slot uniformly at random from all M slots, including one written a moment
  ago. The write names no slot, the caller cannot influence the choice, and the
  response carries nothing about which slot was replaced.
- Uniform choice holds for every M. A selector that reduces entropy modulo M
  rejects samples that would bias the result. Deterministic selectors are test
  fixtures only.
- Neither operation requires the caller to identify itself.
- A Dropspot never decrypts or validates slot contents, and it emits no logs,
  telemetry, or diagnostics of any kind.

**Why random slots matter**

A write cannot target a slot, so a flooder who wants to displace a pitch must
overwrite broadly, while a pitcher needs one write per Dropspot per round. If
slot choice were deterministic, caller-supplied, or predictable, one
adversarial write per honest write would suffice. The core specification's
relations 1, 7, and 8 quantify the survival of a pitch and the cost of
flooding. A pitcher may overwrite its own earlier pitch; the next round serves
as the retry.

**Writing**

- The pitcher writes each pitch once, to the index it was sealed for, from one
  source address.
- All N writes of a round are launched in parallel. Writes are fire and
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

One logical request has a single deadline shared by DNS resolution, every
sequential QUIC connect attempt, HTTP/3 request setup, and response collection.
A deadline error names the phase in which it expired. A target host is either
a canonical DNS name, dotted IPv4 literal, or bracketed IPv6 literal. The host
contains no scheme, userinfo, port, path, query, or fragment; DNS names are
lowercase and have no trailing dot. DNS names are resolved and used as the QUIC
SNI; IP literals are connected to directly with the fixed unverified SNI.

Network metadata (caller addresses, timing, request sizes) is visible to the
Dropspot and to the path. The Dropspot learns no identity, channel, or pitch
content.

## Hands on

Each pitch sits in a random slot of its Dropspot until overwritten, for
[step 7](07-poll.md) to read.

## Source

[Dropspot core specification](../../proposals/Dropspot%20core%20specification.md):
The dropspot, Pitcher behaviour.
[Dropspot binding proposal](../../proposals/Dropspot%20binding%20proposal.md):
The dropspot index.
