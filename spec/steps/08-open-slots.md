# Step 8: Open slots

The catcher tries to open every slot it read. Almost all fail, and failure means
nothing.

## Who

A catcher.

## Settings

| Setting | Used for |
| --- | --- |
| `slot_size_bytes` | Exact pitch size |
| Group key ([step 2](02-mint-portal.md#group-key)) | Opening |
| Index encoding (`U16`) | Index binding |

## Requirements

- The catcher opens each slot using the index its read was addressed to, never
  an index taken from the response.
- Opening reads the first 32 bytes as `salt`, derives `sealing_key` from the
  [group key](02-mint-portal.md#group-key) and that index as
  [step 5](05-seal-pitches.md) defines, and opens the rest with
  ChaCha20-Poly1305. It then parses `round_data` exactly, requires every
  filling byte to be zero, and requires `knock_material_share` to be a
  canonical scalar.
- The catcher then validates `bootstrap`.
- Any failure leaves the slot ignored and contributes no candidate. A copied
  pitch, another group's pitch, and a never-written slot all look the same.

## Hands on

For each pitch that opens: its index, publication (the publication nonce in
`bootstrap`), round number, witnessed time, `bootstrap`, and
`knock_material_share`, to
[step 9](09-observe-and-hand-off.md).
