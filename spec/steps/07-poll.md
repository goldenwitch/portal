# Step 7: Poll

Polling is the reading half of discovery: how a catcher gathers what pitchers
have written, without telling any Dropspot what it looks for. The portal that
polls is the catcher of the rendezvous: it reads Dropspots and never writes to
them.

The catcher launches one poll every `round_period_ms`:
`dropspots_read_per_poll` reads, each of a Dropspot chosen at random, all at
once and waiting on none. A read returns every slot of one Dropspot as a
single blob, and when it arrives the catcher appends the blob, with the index
it chose to read, to its journal. Nothing is opened while polling; the journal
is read on its own schedule. The one idea: reading never waits on anything, so
the catcher keeps up with the pitchers.

## Dropspot read contract

```text
read(y) -> blob or error
    GET read_path from the host of Dropspot index y
    check the status is 200 and the body is slots_per_dropspot x slot_size_bytes bytes
    return the body

snapshot() -> status and body
    return 200 OK with slots[0] ‖ slots[1] ‖ … ‖ slots[slots_per_dropspot - 1]
```

- A Dropspot MUST answer each GET to `read_path` with `snapshot`.
- A read MUST use Step 6's Dropspot transport.

## Polling

```text
poll(journal) -> never returns
    every round_period_ms:
        for each of dropspots_read_per_poll reads, all launched at once, waiting on none:
            y = a Dropspot index, uniformly at random from secure entropy
            blob = read(y), abandoned after request_deadline_ms
            unless the read failed: append (y, blob) to journal
```

- The catcher MUST launch each poll when it falls due, whatever its earlier
  reads have returned: no read waits on another, so a Dropspot that does not
  answer delays nothing but its own blob.
- A read lasts at most `request_deadline_ms`, so a catcher has at most
  `dropspots_read_per_poll x ceil(request_deadline_ms / round_period_ms)`
  reads in flight.
- Each journal entry MUST hold the index the catcher chose to read, never one
  taken from a response, because a pitch opens only under the index it was
  sealed for.
- The journal is append-only: an entry MUST NOT change once appended. It
  MUST hold at most `journal_entries` entries, and an append to a full
  journal MUST drop the oldest.

## Consumes

- Each Dropspot's slots, from Step 6.
- The catcher's `PortalKey`, from Step 3.
- Secure entropy and a clock, from the catcher's platform.

## Produces

- The journal: for each of the newest `journal_entries` reads that
  succeeded, the index read and that Dropspot's slots as one blob.
