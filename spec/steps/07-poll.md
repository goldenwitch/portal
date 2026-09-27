# Step 7: Poll

The catcher reads every slot of every Dropspot on a schedule that depends on
nothing it reads.

## Who

A catcher, through its discovery provider.

## Settings

| Setting | Scope | Used for |
| --- | --- | --- |
| L, mean poll interval | Community | Poll schedule |
| Poll noise | Community | Poll schedule |
| N and the Dropspot list | Community | Which Dropspots a poll reads |
| M and S | Community | Expected read size |
| Dropspot paths, request deadline, SNI for IP literals | Community | Read requests |

## Requirements

- A poll reads every Dropspot in the community. The N reads of a poll are
  launched in parallel.
- Polls follow the community's schedule: a mean interval of L with the
  community's noise applied, so every catcher looks the same to a Dropspot.
- Poll timing does not depend on the content of any slot, on any pitcher's
  timing, or on whether the catcher has found what it wants.
- The poller belongs to the discovery provider, not to one `discover` call.
  It continues unchanged after a handoff, a knock, or a tunnel, and stops only
  when the provider is dropped.
- A failed read is not retried outside the schedule; the next poll serves as
  the retry.
- A read returns `200 OK` with a body of exactly M x S bytes, the slots in slot
  order, with no framing or per-slot metadata. The catcher rejects any other
  length.
- The catcher never writes to a Dropspot.

One poll costs N x M x S bytes.

## Hands on

The M slots of each Dropspot, each tagged with the index the read was addressed
to, to [step 8](08-open-slots.md).

## Pending

- The poll-noise distributions a manifest can name, and their parameters.
  Exponentially distributed gaps remove any persistent phase, at the cost of
  longer worst-case waits than a fixed interval with jitter.
