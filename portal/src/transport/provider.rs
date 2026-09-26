use std::{future::Future, panic::AssertUnwindSafe, sync::Arc};

use super::h3::{DropspotRequestError, DropspotRequestResponse, HttpDropspotTransport};
use super::{
    DropspotCommunityConfig, DropspotDiscoveryError, DropspotError, DropspotReadState,
    DROPSPOT_COMMUNITY_SIZE, DROPSPOT_ROUND_INTERVAL,
};
use crate::{
    quorum::{ContiguousBlock, QuorumAccumulator},
    AuthenticatedDiscovery, ChannelGrant, DropspotCommunityProfile, DropspotEndpoint,
    DropspotPacket, PortalChannel, PortalChannelCodec, PortalTrustProfile, ProtocolPayload,
    RendezvousContext,
};
use futures::{
    future::{BoxFuture, FutureExt},
    stream::FuturesUnordered,
    StreamExt,
};
#[cfg(test)]
use tokio::task::JoinSet;

pub trait PortalTelemetry: Send + Sync {
    fn publication_outcome(&self, _round: u64, _endpoint: DropspotEndpoint, _posted: bool) {}

    fn read_outcome(&self, _endpoint: DropspotEndpoint, _outcome: &DropspotReadState) {}

    fn resolve_committed(&self, _generation: u64, _start_round: u64, _width: usize) {}
}

#[derive(Debug, Default)]
pub struct NoTelemetry;

impl PortalTelemetry for NoTelemetry {}

pub struct DropspotRendezvousProvider {
    transport: HttpDropspotTransport,
    profile: DropspotCommunityProfile,
    pub(super) trust_profile: Arc<PortalTrustProfile>,
    publications: PublicationTaskSet,
    pub(super) read_delay: ReadDelay,
    telemetry: Arc<dyn PortalTelemetry>,
}

pub(super) struct MultiFrontQueue<T> {
    fronts: FuturesUnordered<BoxFuture<'static, T>>,
}

pub(super) type ReadDelay = Arc<dyn Fn() -> BoxFuture<'static, ()> + Send + Sync>;

fn default_read_delay() -> ReadDelay {
    Arc::new(|| -> BoxFuture<'static, ()> { Box::pin(tokio::time::sleep(DROPSPOT_ROUND_INTERVAL)) })
}

impl<T> MultiFrontQueue<T> {
    pub(super) fn new() -> Self {
        Self {
            fronts: FuturesUnordered::new(),
        }
    }

    pub(super) fn push<F>(&mut self, front: F)
    where
        F: Future<Output = T> + Send + 'static,
    {
        self.fronts.push(Box::pin(front));
    }

    pub(super) async fn next(&mut self) -> Option<T> {
        self.fronts.next().await
    }
}

#[derive(Debug)]
pub(super) struct PublicationOutcome {
    pub(super) round: u64,
    pub(super) endpoint: DropspotEndpoint,
    pub(super) posted: bool,
}

pub(super) struct PublicationTaskSet {
    telemetry: Arc<dyn PortalTelemetry>,
}

impl PublicationTaskSet {
    pub(super) fn new() -> Self {
        Self {
            telemetry: Arc::new(NoTelemetry),
        }
    }

    fn with_telemetry(telemetry: Arc<dyn PortalTelemetry>) -> Self {
        Self { telemetry }
    }

    pub(super) fn dispatch<I, F>(&mut self, tasks: I)
    where
        I: IntoIterator<Item = F>,
        F: Future<Output = PublicationOutcome> + Send + 'static,
    {
        let telemetry = self.telemetry.clone();
        for task in tasks {
            let telemetry = telemetry.clone();
            tokio::spawn(async move {
                if let Ok(outcome) = AssertUnwindSafe(task).catch_unwind().await {
                    telemetry.publication_outcome(outcome.round, outcome.endpoint, outcome.posted);
                }
            });
        }
    }
}

struct EndpointReadQueue {
    transport: HttpDropspotTransport,
    endpoints: [DropspotEndpoint; DROPSPOT_COMMUNITY_SIZE],
    read_delay: ReadDelay,
    fronts: MultiFrontQueue<(
        DropspotEndpoint,
        Result<DropspotRequestResponse, DropspotRequestError>,
    )>,
}

impl EndpointReadQueue {
    fn new(
        transport: HttpDropspotTransport,
        endpoints: [DropspotEndpoint; DROPSPOT_COMMUNITY_SIZE],
        read_delay: ReadDelay,
    ) -> Self {
        let mut queue = Self {
            transport,
            endpoints,
            read_delay,
            fronts: MultiFrontQueue::new(),
        };
        queue.enqueue_all(false);
        queue
    }

    fn enqueue_all(&mut self, delayed: bool) {
        for endpoint in self.endpoints {
            self.enqueue(endpoint, delayed);
        }
    }

    fn enqueue(&mut self, endpoint: DropspotEndpoint, delayed: bool) {
        let transport = self.transport.clone();
        let read_delay = self.read_delay.clone();
        self.fronts.push(async move {
            if delayed {
                read_delay().await;
            }
            let result = transport.request_detailed(endpoint, None).await;
            (endpoint, result)
        });
    }

    async fn next(
        &mut self,
    ) -> Option<(
        DropspotEndpoint,
        Result<DropspotRequestResponse, DropspotRequestError>,
    )> {
        self.fronts.next().await
    }
}

impl DropspotRendezvousProvider {
    pub fn from_config(
        config: &DropspotCommunityConfig,
        trust_profile: Arc<PortalTrustProfile>,
    ) -> Result<Self, DropspotError> {
        Ok(Self {
            transport: transport_for_config(config)?,
            profile: DropspotCommunityProfile::standard(),
            trust_profile,
            publications: PublicationTaskSet::new(),
            read_delay: default_read_delay(),
            telemetry: Arc::new(NoTelemetry),
        })
    }

    pub fn with_telemetry(
        config: &DropspotCommunityConfig,
        trust_profile: Arc<PortalTrustProfile>,
        telemetry: Arc<dyn PortalTelemetry>,
    ) -> Result<Self, DropspotError> {
        Ok(Self {
            transport: transport_for_config(config)?,
            profile: DropspotCommunityProfile::standard(),
            trust_profile,
            publications: PublicationTaskSet::with_telemetry(telemetry.clone()),
            read_delay: default_read_delay(),
            telemetry,
        })
    }

    pub async fn publish_forever(
        &mut self,
        profile: Arc<PortalTrustProfile>,
        grant: ChannelGrant,
        channel: &PortalChannel,
        rendezvous: &RendezvousContext,
    ) -> Result<(), DropspotError> {
        let redundant_payload = ProtocolPayload::new(rendezvous.encode_dropspot_payload());
        let endpoints = *self.profile.endpoints();
        let publication_channel = channel
            .clone()
            .with_random_generation()
            .map_err(|error| format!("dropspot publish generation failed: {error}"))?;
        let window = channel.required_rounds() as u64;
        let mut first_round = 0u64;
        loop {
            self.publish_window(
                &profile,
                &grant,
                &publication_channel,
                &redundant_payload,
                endpoints,
                first_round,
            )
            .await?;
            first_round = first_round.saturating_add(window);
            tokio::time::sleep(DROPSPOT_ROUND_INTERVAL).await;
        }
    }

    pub async fn publish_once(
        &mut self,
        profile: Arc<PortalTrustProfile>,
        grant: ChannelGrant,
        channel: &PortalChannel,
        rendezvous: &RendezvousContext,
    ) -> Result<(), DropspotError> {
        let redundant_payload = ProtocolPayload::new(rendezvous.encode_dropspot_payload());
        let publication_channel = channel
            .clone()
            .with_random_generation()
            .map_err(|error| format!("dropspot publish generation failed: {error}"))?;
        self.publish_window(
            &profile,
            &grant,
            &publication_channel,
            &redundant_payload,
            *self.profile.endpoints(),
            0,
        )
        .await
    }

    async fn publish_window(
        &mut self,
        profile: &Arc<PortalTrustProfile>,
        grant: &ChannelGrant,
        channel: &PortalChannel,
        payload: &ProtocolPayload,
        endpoints: [DropspotEndpoint; DROPSPOT_COMMUNITY_SIZE],
        first_round: u64,
    ) -> Result<(), DropspotError> {
        let window = channel.required_rounds() as u64;
        let mut posts = Vec::with_capacity(window as usize * endpoints.len());
        for round in first_round..first_round.saturating_add(window) {
            for endpoint in endpoints {
                let rendezvous = RendezvousContext::decode_dropspot_payload(payload.as_bytes())
                    .map_err(|_| "dropspot publish bootstrap is invalid")?;
                let codec = PortalChannelCodec::for_endpoint(profile.clone(), grant.clone())
                    .map_err(|error| format!("dropspot publish codec failed: {error}"))?;
                let packet = codec
                    .seal(endpoint, channel.generation(), round, &rendezvous)
                    .map_err(|error| format!("dropspot publish encode failed: {error}"))?;
                let transport = self.transport.clone();
                posts.push(async move {
                    let mut posted = false;
                    for source_address in transport.source_bindings() {
                        if transport
                            .post_from_source(endpoint, packet.clone(), source_address)
                            .await
                            .is_ok()
                        {
                            posted = true;
                        }
                    }
                    PublicationOutcome {
                        round,
                        endpoint,
                        posted,
                    }
                });
            }
        }
        self.publications.dispatch(posts);
        Ok(())
    }

    pub async fn resolve(
        &mut self,
        profile: Arc<PortalTrustProfile>,
        grant: ChannelGrant,
        channel: &PortalChannel,
    ) -> Result<AuthenticatedDiscovery, DropspotError> {
        let peer_policy = profile
            .peer_policy_by_identity_digest(grant.endpoint_identity_digest())
            .map_err(|error| format!("dropspot discovery peer policy failed: {error}"))?
            .clone();
        let codec = PortalChannelCodec::for_operator(profile, grant, peer_policy.clone())
            .map_err(|error| format!("dropspot discovery codec failed: {error}"))?;
        let mut quorum = QuorumAccumulator::new(channel.clone(), codec)?;
        loop {
            if let Some(block) = self.read_round(&mut quorum).await? {
                match RendezvousContext::decode_dropspot_payload(block.payload().as_bytes()) {
                    Ok(rendezvous) => {
                        let accepted = quorum.commit(&block);
                        if accepted {
                            self.telemetry.resolve_committed(
                                block.generation(),
                                block.start_round(),
                                block.assignments().len(),
                            );
                            return Ok(AuthenticatedDiscovery::from_rendezvous(
                                rendezvous,
                                block.generation(),
                                block.start_round(),
                                peer_policy.clone(),
                            ));
                        }
                    }
                    Err(_) => {
                        quorum.reject();
                    }
                }
            }
            tokio::time::sleep(DROPSPOT_ROUND_INTERVAL).await;
        }
    }

    async fn read_round(
        &mut self,
        quorum: &mut QuorumAccumulator,
    ) -> Result<Option<ContiguousBlock>, DropspotError> {
        let mut reads = EndpointReadQueue::new(
            self.transport.clone(),
            *self.profile.endpoints(),
            self.read_delay.clone(),
        );

        while let Some((endpoint, result)) = reads.next().await {
            let response = match result {
                Ok(response) => response,
                Err(error) => {
                    let outcome = DropspotReadState::Failed {
                        restriction: error.restriction,
                        error: error.detail.clone(),
                    };
                    self.telemetry.read_outcome(endpoint, &outcome);
                    reads.enqueue(endpoint, true);
                    continue;
                }
            };
            let outcome = match response.body.as_ref() {
                Some(body) => DropspotReadState::Present { bytes: body.len() },
                None => DropspotReadState::Empty,
            };
            self.telemetry.read_outcome(endpoint, &outcome);
            let snapshot = response.snapshot;
            let Some(snapshot) = snapshot else {
                reads.enqueue(endpoint, true);
                continue;
            };
            let observation = quorum.inspect_snapshot(
                endpoint,
                snapshot
                    .slots()
                    .iter()
                    .map(|slot| DropspotPacket::new(slot.packet().as_bytes().to_vec())),
            );
            let observation = observation.map_err(|error| -> DropspotError { Box::new(error) })?;
            if let Some(block) = observation.into_block() {
                return Ok(Some(block));
            }
            reads.enqueue(endpoint, true);
        }
        Ok(None)
    }
}

impl crate::PeerDiscovery for DropspotRendezvousProvider {
    type Error = DropspotDiscoveryError;

    fn profile(&self) -> Option<&Arc<PortalTrustProfile>> {
        Some(&self.trust_profile)
    }

    fn announce<'a>(
        &'a mut self,
        _profile: Arc<PortalTrustProfile>,
        grant: &'a ChannelGrant,
        channel: &'a PortalChannel,
        rendezvous: &'a RendezvousContext,
    ) -> BoxFuture<'a, Result<(), Self::Error>> {
        Box::pin(async move {
            self.publish_once(
                self.trust_profile.clone(),
                grant.clone(),
                channel,
                rendezvous,
            )
            .await
            .map_err(Into::into)
        })
    }

    fn discover<'a>(
        &'a mut self,
        _profile: Arc<PortalTrustProfile>,
        grant: &'a ChannelGrant,
        channel: &'a PortalChannel,
    ) -> BoxFuture<'a, Result<AuthenticatedDiscovery, Self::Error>> {
        Box::pin(async move {
            self.resolve(self.trust_profile.clone(), grant.clone(), channel)
                .await
                .map_err(Into::into)
        })
    }
}

#[cfg(test)]
pub(super) async fn cancel_pending_reads<T: 'static>(tasks: &mut JoinSet<T>) {
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
}

pub(super) fn transport_for_config(
    config: &DropspotCommunityConfig,
) -> Result<HttpDropspotTransport, DropspotError> {
    Ok(HttpDropspotTransport::new(config.servers.clone()))
}
