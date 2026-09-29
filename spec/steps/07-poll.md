# Step 7: Poll

The catcher reads every slot of `dropspots_read_per_poll` randomly chosen
Dropspots on a schedule that depends on nothing it reads.

## Who

A catcher, through its discovery provider.

## Settings

| Setting | Used for |
| --- | --- |
| `mean_poll_interval_ms` | Poll schedule |
| Poll noise | Poll schedule |
| `dropspots_read_per_poll` and the Dropspot list | Which Dropspots a poll reads |
| `slots_per_dropspot` and `slot_size_bytes` | Expected read size |
| `read_path`, `well_known_port`, and `request_deadline_ms` | Read requests |

## Requirements

- A poll reads `dropspots_read_per_poll` Dropspots chosen uniformly at random
  from the list, fresh for every poll. The reads of a poll are launched in
  parallel.
- Polls follow the community's schedule: a mean interval of
  `mean_poll_interval_ms` with the community's noise applied, so every catcher
  looks the same to a Dropspot.
- Poll timing does not depend on the content of any slot, on any pitcher's
  timing, or on whether the catcher has found what it wants.
- The poller belongs to the discovery provider, not to one `discover` call.
  It continues unchanged after a handoff, a knock, or a tunnel, and stops only
  when the provider is dropped.
- A failed read is not retried outside the schedule; the next poll serves as
  the retry.
- A read returns `200 OK` with a body of exactly
  `slots_per_dropspot x slot_size_bytes` bytes, the slots in slot order, with
  no framing or per-slot metadata. The catcher rejects any other length.
- The catcher never writes to a Dropspot.

One poll costs `dropspots_read_per_poll x slots_per_dropspot x slot_size_bytes`
bytes.

## Hands on

The slots of each Dropspot read, each tagged with the index the read was
addressed to, to [step 8](08-open-slots.md).

## Pending

- The poll-noise distributions a manifest can name, and their parameters.
  Exponentially distributed gaps remove any persistent phase, at the cost of
  longer worst-case waits than a fixed interval with jitter.
