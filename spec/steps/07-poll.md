# Step 7: Poll

Polling is the reading half of discovery: how a catcher gathers what pitchers
have written, without telling any Dropspot what it looks for. The portal that
polls is the catcher of the rendezvous: it reads Dropspots and never writes to
them.

The catcher reads `dropspots_read_per_poll` Dropspots chosen at random, all at
once, and starts the next poll as soon as those reads end. Each read returns
every slot of one Dropspot as a single blob, and the catcher appends the blob,
with the index it chose to read, to its journal. Nothing is opened while
polling; the journal is read on its own schedule. The one idea: a catcher
reads everything, as fast as it can, so its reads say nothing about what it
finds.

## Dropspot read contract

```text
read(y) -> blob or error
    GET read_path from the host of Dropspot index y
    check the status is 200 and the body is slots_per_dropspot x slot_size_bytes bytes
    return the body

snapshot() -> status and body
    return 200 OK with slots[0] ‖ slots[1] ‖ … ‖ slots[slots_per_dropspot - 1]
```

- A Dropspot MUST answer each GET to `read_path` with `snapshot`, which
  changes no slot.
- A snapshot MUST hold each slot whole, as it stood before or after any
  write, because a slot torn between two writes opens as neither.
- The body MUST be the slots alone, in slot order: `slot_size_bytes` fixes
  where each slot starts, so a read carries no framing or per-slot metadata.
- A read MUST use Step 6's Dropspot transport.

## Polling

```text
poll(journal) -> never returns
    repeat:
        indices = dropspots_read_per_poll distinct Dropspot indices, uniformly at random
        for each index y in indices, all launched at once:
            blob = read(y), abandoned after request_deadline_ms
            unless the read failed: append (y, blob) to journal
        wait until every read of this poll has ended
```

- Each poll MUST draw its indices from secure entropy, fresh for every poll,
  so no Dropspot can predict which catchers read it.
- Polling MUST NOT depend on the journal, on any slot's contents, or on
  whether the catcher has found anything, because every Dropspot sees when
  each catcher reads it.
- The catcher MUST NOT retry a failed read: a retry reads a Dropspot the
  draw did not choose. The next poll reads afresh.
- Each journal entry MUST hold the index the catcher chose to read, never one
  taken from a response, because a pitch opens only under the index it was
  sealed for.
- The journal is append-only: an entry MUST NOT change or move once
  appended, and polling MUST NOT wait on anything that reads the journal.

## Consumes

- Each Dropspot's slots, from Step 6.
- The catcher's `PortalKey`, from Step 3.
- Secure entropy, from the catcher's platform.

## Produces

- The journal: for each read that succeeded, the index read and that
  Dropspot's slots as one blob, in the order the reads ended.
