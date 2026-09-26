# Step 10: Knock

The catcher makes first direct contact with a knock that proves the preshared
trust. The pitcher stays silent to anything else.

## Who

A catcher, as knocker, and the pitcher.

## Settings

| Setting | Scope | Used for |
| --- | --- | --- |
| G, gap limit | Community | Knock nonce lifetime |
| T, round period | Community | At most ceil(G / T) live nonces |

## Requirements

The pitcher stays silent to everyone who cannot prove the preshared trust, and
the catcher trusts a key, never an address.

- The catcher dials only literal IP addresses taken from the handoff's `B`, and
  performs no name lookup.
- The first packet the catcher sends to a pitcher is the knock. The QUIC
  handshake is never the first packet, because a standard handshake names its
  target in a form an on-path observer can read.
- The knock is authenticated under keys derived from the preshared trust,
  bound to the knock nonce carried in `KM` of an observed round, and bound to
  the destination address it is sent to.
- The pitcher remembers each knock nonce it has issued until it is older than G
  by the pitcher's own clock, and accepts each nonce at most once.
- The pitcher checks the knock's authentication, the nonce's age and prior use,
  and that the bound destination is the address the knock arrived at. If any
  check fails, the pitcher sends nothing in response and records
  `KnockRejected` only locally.
- The pitcher's tunnel listener answers only a source whose knock it accepted.
- The reply proves possession of the round key carried in `KM` and is bound to a
  fresh value carried in the knock. The catcher abandons the dial unless a
  valid reply arrives, whatever else the address sends.

## Hands on

A valid reply, after which the catcher may start the QUIC handshake to that
address in [step 11](11-handshake.md).

## Source

[Portal knock proposal](../../proposals/Portal%20knock%20proposal.md): The dial,
Nonce lifetime.

## Pending

- The knock and reply construction, including the encoding of `KM`.
- How destination binding applies when the pitcher is behind address
  translation.
