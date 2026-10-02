# Step 3: Open a session

A session serves one rendezvous and fixes which role the portal plays in it.

## Who

A portal, holding its `MintedPortal` from [step 2](02-mint-portal.md).

## Settings

None beyond the `MintedPortal` and the community parameters.

## Requirements

**Construction**

```text
PortalSession::new<D: PeerDiscovery>(discovery: D, portal: Arc<MintedPortal>,
    role: Role)
  -> Result<PortalSession<D>, PortalSessionError<D::Error>>
```

`new` rejects a provider whose `MintedPortal` is not the same `Arc` as
`portal` (`Arc::ptr_eq`). A provider whose `PeerDiscovery::portal` returns
`None` skips the pointer check and is responsible for the same-portal
invariant itself; only test doubles do this.

`PeerDiscovery` is the injected discovery boundary. The Dropspot community,
through `DropspotRendezvousProvider::from_config(&DropspotCommunityConfig,
Arc<MintedPortal>)`, is the only production provider. The tunnel is a
separate transport.

**Roles**

- A portal may carry the capabilities of both roles.
- A session serves one rendezvous between two members of the portal's group,
  and acts as the role it was opened with: as pitcher it announces and
  accepts, as catcher it discovers and connects.
- An operation of the other role for the same rendezvous fails with
  `InvalidState` before touching the network. The same portal may meanwhile
  act in the other role for a different rendezvous.

**Lifecycle**

```text
announce(&mut self, RendezvousContext)
  -> Result<PublicationHandle, PortalSessionError<D::Error>>        (pitcher, step 4)
discover(&mut self)
  -> Result<AuthenticatedDiscovery, PortalSessionError<D::Error>>   (catcher, step 9)
connect(&mut self, AuthenticatedDiscovery)
  -> Result<(), PortalSessionError<D::Error>>                       (catcher, steps 10-12)
accept(&mut self, IncomingPortalConnection)
  -> Result<(), PortalSessionError<D::Error>>                       (pitcher, steps 10-12)
retire(&mut self)                                                   (pitcher, step 14)
agreement() / publication_nonce()                                   (step 12, connected)
send_request / next_request / action_proof_hex                      (step 13)
close(&mut self)                                                    (step 14)
```

A pitcher session may announce again before accepting, replacing its
publication. A catcher session may discover again before connecting, taking the
next handoff. The connected phase offers request operations and `close`; the
closed phase offers idempotent `close`.

`PortalSessionState` is a compatibility summary with the variants `Ready`,
`Announced`, `Discovered`, `Connected(Catcher | Pitcher)`, and `Closed`. The
handoffs, not the summary, carry operational authority.

**Public boundaries**

| Boundary | Inputs | Output and ownership |
| --- | --- | --- |
| Minting | Minted community files and fresh group entropy, or a stored `NAME.portal` | `Arc<MintedPortal>` or `InvalidMintedPortal` |
| Provider construction | `DropspotCommunityConfig`, `Arc<MintedPortal>` | `DropspotRendezvousProvider` retaining that exact `MintedPortal` |
| Session construction | Provider, role, same `MintedPortal` | Session whose role and handoff checks use that role |
| Publication | Local bootstrap | `PublicationHandle`; the session retains its owner while emission runs |
| Discovery | The group key | One `AuthenticatedDiscovery` carrying the `run_block` for the qualifying run |
| Listener construction | Same `MintedPortal` | Listener owning knock verification, per-handshake issuance, and admission limits |
| Outbound connection | `AuthenticatedDiscovery`, same `MintedPortal` | `PortalClientSession::connect` consuming the handle for one knock and connection attempt |
| Accepted connection | Listener-issued incoming handle, admitted only after a valid knock, plus the selected publication | `PortalServerSession` after the opening exchange |

## Hands on

A session with a fixed role for one rendezvous: a pitcher continues at
[step 4](04-publish.md), a catcher at [step 7](07-poll.md).
