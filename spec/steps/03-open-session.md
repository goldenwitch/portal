# Step 3: Open a session

A session serves one rendezvous and fixes which role the portal plays in it.

## Who

A portal, holding its profile from [step 2](02-mint-portal.md) and a selected
channel grant.

## Settings

None beyond the profile and the community parameters.

## Requirements

**Construction**

```text
PortalSession::new<D: PeerDiscovery>(discovery: D, channel: PortalChannel,
    profile: Arc<PortalTrustProfile>, grant: GrantSelector)
  -> Result<PortalSession<D>, PortalSessionError<D::Error>>
```

`new` resolves the selected grant. It rejects an unknown selector, a channel
whose id, domain, or secret does not match the grant, and a provider whose
profile is not the same `Arc` as `profile` (`Arc::ptr_eq`). A provider whose
`PeerDiscovery::profile` returns `None` skips the pointer check and is
responsible for the same-profile invariant itself; only test doubles do this.

`PeerDiscovery` is the injected discovery boundary. The Dropspot community,
through `DropspotRendezvousProvider::from_config(&DropspotCommunityConfig,
Arc<PortalTrustProfile>)`, is the only production provider. The tunnel is a
separate transport.

`PortalChannel` holds a nonempty channel id and domain of at most 255 UTF-8
bytes each and a 32-byte key. `new` accepts a caller-supplied 32-byte key and
does not derive it; `from_grant` wraps the provisioned grant's id, domain, and
secret without deriving anything.

**Roles**

- A portal may carry the capabilities of both roles.
- A session serves one rendezvous: one channel grant between two portals.
  Within it the session acts as the role the grant assigns: as pitcher it
  announces and accepts, as catcher it discovers and connects.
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
| Profile construction | Provisioned material, validated parameters, local clock | `Arc<PortalTrustProfile>` or a construction error |
| Provider construction | `DropspotCommunityConfig`, `Arc<PortalTrustProfile>` | `DropspotRendezvousProvider` retaining the exact profile snapshot |
| Session construction | Provider, selected grant, same profile snapshot | Session whose role and handoff checks use that grant |
| Publication | Local bootstrap and intended catcher grant | `PublicationHandle`; the session retains its owner while emission runs |
| Discovery | Selected pitcher and channel policy | One `AuthenticatedDiscovery` carrying the `km_share_block` for the qualifying P-round run |
| Listener construction | Profile snapshot and local canonical service name | Listener owning knock verification, per-handshake issuance, certificate validation, and admission limits |
| Outbound connection | `AuthenticatedDiscovery`, grant, profile snapshot | `PortalClientSession::connect` consuming the handle for one knock and connection attempt |
| Accepted connection | Listener-issued incoming handle, admitted only after a valid knock, plus the selected publication and grant | `PortalServerSession` after peer and grant checks and the opening exchange |

## Hands on

A session with a fixed role for one rendezvous: a pitcher continues at
[step 4](04-publish.md), a catcher at [step 7](07-poll.md).

## Source

[Dropspot core specification](../../proposals/Dropspot%20core%20specification.md):
Terms (Portal, Pitcher, Catcher).
