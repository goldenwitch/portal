# Step 8: Open slots

Opening is where the catcher sorts its group's pitches from the noise. It
turns what polling gathered into evidence that the next step can count toward
a window, and it touches nothing on the network.

The catcher reads its journal from Step 7 on its own schedule and tries to
open every slot of every entry under the group key and the index the entry
was read from. Almost every slot fails to open. Each pitch that opens is
appended, parsed, to a second journal; its sealed addresses stay sealed. The
one idea: the index is half of the key, so a pitch opens only from the
Dropspot it was written to, and a failure means nothing.

## Opening

```text
open_journal(journal, opened) -> never returns
    for each entry (y, blob) of journal, as it is appended:
        for each slot of blob, every slot_size_bytes bytes:
            pitch = open(y, slot)
            unless open failed: append pitch to opened

open(y, slot) -> Pitch
    salt = the first salt_bytes bytes of slot
    sealing_key = HMAC-SHA256(group_key, Text("portal.pitch.key") ‖ U16(y) ‖ salt)   # Step 5
    plaintext = ChaCha20-Poly1305 open of the rest of slot under sealing_key,
                with a zero nonce and empty aad
    split plaintext as round_data ‖ zero bytes:                        # Step 5
        publication_id, r, witnessed_ms,
        then one window share for each window w that covers r, in order of w
    return Pitch { y, publication_id, r, witnessed_ms,
                   for each w: w, width share, length share, sealed_addresses }
```

- A slot that fails to open or split MUST add nothing: a copied pitch,
  another group's pitch, and a slot never written look alike.
- The opened journal is append-only: an entry MUST NOT change once
  appended. It MUST hold at most `opened_journal_entries` entries, and an
  append to a full opened journal MUST drop the oldest.

## Consumes

- The journal, from Step 7.
- The catcher's `PortalKey`, including its `group_key`, from Step 3.

## Produces

- The opened journal: for each of the newest `opened_journal_entries` pitches
  that opened, its index, publication id, round number, witnessed time, and
  for each window that covers its round, the window number, width share,
  length share, and sealed addresses.
