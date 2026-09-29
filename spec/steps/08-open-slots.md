# Step 8: Open slots

The catcher tries to open every slot it read. Almost all fail, and failure means
nothing.

## Who

A catcher.

## Settings

| Setting | Used for |
| --- | --- |
| `slot_size_bytes` | Exact pitch size |
| Index encoding (`U16`) | Rebuilding `index_context` |
| Discovery labels, HPKE suite, Ed25519 | Opening and verifying |

## Requirements

- Before opening any slot, the catcher selects the channel grant and the
  expected pitcher policy for its rendezvous.
- The catcher opens each slot using the index its read was addressed to, never
  an index taken from the response.
- Opening decodes `Uniform(encapsulated_key)`, opens HPKE with the `info`
  computed for that index, parses `plaintext` and `round_data` exactly,
  requires every byte of `padding` to be zero, and verifies `signature` with
  strict canonical encoding and small-order-key rejection,
  as [step 5](05-seal-pitches.md) defines them.
- The catcher then validates `bootstrap` and checks that its `server_name`
  equals the
  selected pitcher policy's name.
- Any failure leaves the slot ignored and contributes no candidate. A copied
  pitch, another portal's pitch, and a never-written slot all look the same.

## Hands on

For each pitch that opens: the exact `slot_size_bytes`-byte sealed pitch, its
index, publication (the publication nonce in `bootstrap`), round number,
witnessed time, `bootstrap`, `knock_material_share`, `signature`, and the
verified pitcher policy, to
[step 9](09-observe-and-hand-off.md).
