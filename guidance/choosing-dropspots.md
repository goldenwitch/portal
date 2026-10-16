# Choosing Dropspots

The Dropspot list is the community's attack surface. Dropspots live in the
commons: anyone can run one, and each index counts once whoever runs it.

## Independence

An operator controls every index it runs. The
[capture](../spec/formalism.md#capture) and
[withholding](../spec/formalism.md#withholding) forms price what control buys,
and these are the fewest indices each takes:

| Goal | Indices needed |
| --- | --- |
| Present a recorded window to a catcher | `quorum_dropspot_count` |
| Withhold every window | `dropspot_count - quorum_dropspot_count + 1` |

Choose Dropspots so that no single party holds either count. A party is anyone
who can act on several indices at once: one operator, one hosting provider,
one network, or one jurisdiction that can compel them. Keep the largest group
of indices under one party below the smaller of the two floors.

A Dropspot that disappears withholds everything. Discovery stops once
`dropspot_count - quorum_dropspot_count + 1` listed Dropspots are
unreachable, so choose operators you expect to stay up for the community's
whole life.

## Hosts

Each entry is one IPv4 or IPv6 address, fixed when the community is minted.
An address follows whoever routes it, and the index ends if the address is
renumbered. Portals connect to it directly by address.

## Observation

Every Dropspot sees the network address and timing of everyone who writes to
or reads from it. The manifest is public, so the community's Dropspot set is
too, and a portal that touches that set is visible to each operator in it.

## `dropspot_count`

More Dropspots raise both floors together. A pitcher's cost scales with
`dropspots_written_per_round` and a catcher's with `dropspots_read_per_poll`
([costs](../spec/formalism.md#costs)), so the list can grow while those costs
stay fixed.
