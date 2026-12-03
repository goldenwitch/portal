# Minting a safe community

This folder helps a community minter choose values for a
[community manifest](../spec/manifest.md). The [specification](../spec/index.md)
is authoritative; this guidance explains what each choice costs and protects
against, using the [discovery formalism](../spec/formalism.md) and the
[Dropspot threats](../spec/trust.md#dropspot-threats).

1. [Choosing Dropspots](choosing-dropspots.md): who can capture, withhold, or
   observe the community.
2. [Choosing the quorum](choosing-quorum.md): the quorum and the floors it
   sets.
3. [Sizing slots, rounds, and polls](sizing.md): the slot, round, and poll
   settings, and what they cost each party.
4. [Choosing the lifecycle budgets](lifecycle.md): how long a portal waits,
   and how the budgets depend on each other.
5. [Choosing the stream limits](streams.md): how many streams a session holds,
   and how much it keeps unacknowledged.
6. [Versions and publishing](versions-and-publishing.md): the community's
   identity, its name, and how to publish it.
