# Choosing Dropspots

The Dropspot list is the community's attack surface, drawn from the
[commons](../spec/trust.md#dropspot-threats).

## Independence

The [capture and withholding floors](choosing-quorum.md) count the indices one
party holds. A party is anyone who can act on several indices at once: one
operator, one hosting provider, one network, or one jurisdiction that can
compel them. Keep the largest group of indices under one party below the
smaller of the two floors.

A Dropspot that disappears withholds everything, and it stays in the list for
the community's whole life ([Step 1](../spec/steps/01-mint-community.md)), so
choose operators you expect to stay up that long.

## Hosts

An address follows whoever routes it, so an index ends if its address is
renumbered.

## Observation

The manifest is public, so the community's Dropspot set is too, and a portal
that touches that set is visible to each operator in it
([capture and Sybil](../spec/trust.md#capture-and-sybil)).

## `dropspot_count`

More Dropspots raise both floors together. A pitcher's cost scales with
`dropspots_written_per_round` and a catcher's with `dropspots_read_per_poll`
([costs](../spec/formalism.md#costs)), so the list can grow while those costs
stay fixed.
