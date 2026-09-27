# Step 8: Open slots

The catcher tries to open every slot it read. Almost all fail, and failure means
nothing.

## Who

A catcher.

## Settings

| Setting | Scope | Used for |
| --- | --- | --- |
| S, slot size | Community | Exact pitch size |
| Index encoding (`U16`) | Protocol | Rebuilding `X` |
| Discovery labels, HPKE suite, Ed25519 | Protocol | Opening and verifying |

## Requirements

- Before opening any slot, the catcher selects the channel grant and the
  expected pitcher policy for its rendezvous.
- The catcher opens each slot using the index its read was addressed to, never
  an index taken from the response.
- Opening decodes `U(enc)`, opens HPKE with the `info` computed for that index,
  parses `PT` and `R` exactly, requires every byte of `Z` to be zero, and
  verifies `SIG` with strict canonical encoding and small-order-key rejection,
  as [step 5](05-seal-pitches.md) defines them.
- The catcher then validates `B` and checks that its `server_name` equals the
  selected pitcher policy's name.
- Any failure leaves the slot ignored and contributes no candidate. A copied
  pitch, another portal's pitch, and a never-written slot all look the same.
- A host that routes one index's reads or writes to another costs
  availability only: those pitches fail to open and count toward no index.

## Hands on

For each pitch that opens: the exact S-byte sealed pitch, its index,
publication (the publication nonce in `B`), round number, witnessed time, `B`,
`KM_share_i`, `SIG`, and the verified pitcher policy, to
[step 9](09-observe-and-hand-off.md).

## Source

[Dropspot core specification](../../proposals/Dropspot%20core%20specification.md):
The pitch.
