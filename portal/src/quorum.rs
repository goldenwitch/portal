use std::{collections::HashSet, fmt};

use super::{
    AuthenticatedDiscovery, DiscoveryError, DropspotEndpoint, DropspotPacket, PortalChannel,
    PortalChannelCodec, ProtocolPayload,
};

#[derive(Clone, PartialEq, Eq)]
pub struct RoundCandidate {
    pub endpoint: DropspotEndpoint,
    pub generation: u64,
    pub round: u64,
    pub payload: ProtocolPayload,
    pub endpoint_identity_digest: [u8; 32],
}

impl fmt::Debug for RoundCandidate {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RoundCandidate")
            .field("endpoint", &self.endpoint)
            .field("generation", &self.generation)
            .field("round", &self.round)
            .field("payload", &self.payload)
            .field("endpoint_identity_digest", &"<redacted>")
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoundAssignment {
    pub round: u64,
    pub endpoint: DropspotEndpoint,
}

#[derive(Clone, PartialEq, Eq)]
pub struct ContiguousBlock {
    generation: u64,
    start_round: u64,
    payload: ProtocolPayload,
    endpoint_identity_digest: [u8; 32],
    assignments: Vec<RoundAssignment>,
}

impl fmt::Debug for ContiguousBlock {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ContiguousBlock")
            .field("generation", &self.generation)
            .field("start_round", &self.start_round)
            .field("payload", &self.payload)
            .field("endpoint_identity_digest", &"<redacted>")
            .field("assignments", &self.assignments)
            .finish()
    }
}

impl ContiguousBlock {
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    pub const fn start_round(&self) -> u64 {
        self.start_round
    }

    pub fn payload(&self) -> &ProtocolPayload {
        &self.payload
    }

    pub fn assignments(&self) -> &[RoundAssignment] {
        &self.assignments
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct QuorumObservation {
    authenticated_candidates: usize,
    block: Option<ContiguousBlock>,
}

impl fmt::Debug for QuorumObservation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("QuorumObservation")
            .field("authenticated_candidates", &self.authenticated_candidates)
            .field("block", &self.block)
            .finish()
    }
}

impl QuorumObservation {
    pub const fn authenticated_candidates(&self) -> usize {
        self.authenticated_candidates
    }

    pub fn block(&self) -> Option<&ContiguousBlock> {
        self.block.as_ref()
    }

    pub fn into_block(self) -> Option<ContiguousBlock> {
        self.block
    }
}

#[derive(Debug, Clone)]
pub struct QuorumAccumulator {
    codec: PortalChannelCodec,
    decryption: super::ContinuousDecryption,
    candidates: Vec<RoundCandidate>,
}

impl QuorumAccumulator {
    pub fn new(
        channel: PortalChannel,
        codec: PortalChannelCodec,
    ) -> Result<Self, super::ChannelError> {
        let decryption = super::ContinuousDecryption::new(channel.required_rounds())?;
        Ok(Self {
            codec,
            decryption,
            candidates: Vec::new(),
        })
    }

    pub fn decryption(&self) -> &super::ContinuousDecryption {
        &self.decryption
    }

    pub fn inspect_snapshot<I>(
        &mut self,
        endpoint: DropspotEndpoint,
        packets: I,
    ) -> Result<QuorumObservation, DiscoveryError>
    where
        I: IntoIterator<Item = DropspotPacket>,
    {
        let mut authenticated_candidates = 0;
        for packet in packets {
            let Ok(Some(decoded)) = self.codec.decode_with_generation(endpoint, &packet) else {
                continue;
            };
            if self.candidates.iter().any(|candidate| {
                candidate.endpoint == endpoint
                    && candidate.generation == decoded.generation
                    && candidate.round == decoded.round
                    && candidate.payload == decoded.payload
            }) {
                continue;
            }
            if self.candidates.len() >= self.codec.max_buffered_candidates() as usize {
                return Err(DiscoveryError::CapacityExceeded);
            }
            authenticated_candidates += 1;
            self.candidates.push(round_candidate(decoded, endpoint));
        }
        Ok(QuorumObservation {
            authenticated_candidates,
            block: self.take_continuity_block(),
        })
    }

    pub fn commit(&mut self, block: &ContiguousBlock) -> bool {
        for assignment in block.assignments() {
            self.decryption
                .accept_generation_round(block.generation, assignment.round, true);
        }
        self.decryption.complete()
    }

    pub fn reject(&mut self) {
        self.decryption.accept(false);
        self.candidates.clear();
    }

    #[cfg(test)]
    pub(crate) fn buffered_candidate_count(&self) -> usize {
        self.candidates.len()
    }

    fn take_continuity_block(&mut self) -> Option<ContiguousBlock> {
        let block = select_contiguous_block(
            &self.candidates,
            self.decryption.required_rounds(),
            self.decryption.last_generation_round(),
        )?;
        self.candidates.retain(|current| {
            !block.assignments.iter().any(|assignment| {
                current.generation == block.generation
                    && current.round == assignment.round
                    && current.payload == block.payload
                    && current.endpoint == assignment.endpoint
                    && current.endpoint_identity_digest == block.endpoint_identity_digest
            })
        });
        Some(block)
    }
}

fn round_candidate(decoded: AuthenticatedDiscovery, endpoint: DropspotEndpoint) -> RoundCandidate {
    RoundCandidate {
        endpoint,
        generation: decoded.generation,
        round: decoded.round,
        payload: decoded.payload,
        endpoint_identity_digest: *decoded.peer_policy.endpoint_identity_digest(),
    }
}

pub fn select_contiguous_block(
    candidates: &[RoundCandidate],
    width: usize,
    after: Option<(u64, u64)>,
) -> Option<ContiguousBlock> {
    if width == 0 || candidates.is_empty() {
        return None;
    }
    let width_delta = u64::try_from(width - 1).ok()?;

    let mut groups: Vec<(u64, ProtocolPayload, [u8; 32], Vec<&RoundCandidate>)> = Vec::new();
    for candidate in candidates {
        let Some((_, _, _, group)) = groups.iter_mut().find(|(generation, payload, policy, _)| {
            *generation == candidate.generation
                && *payload == candidate.payload
                && *policy == candidate.endpoint_identity_digest
        }) else {
            groups.push((
                candidate.generation,
                candidate.payload.clone(),
                candidate.endpoint_identity_digest,
                vec![candidate],
            ));
            continue;
        };
        group.push(candidate);
    }

    let mut blocks = Vec::new();
    for (generation, payload, endpoint_identity_digest, group) in groups {
        let mut starts = group
            .iter()
            .map(|candidate| candidate.round)
            .collect::<Vec<_>>();
        starts.sort_unstable();
        starts.dedup();
        for start_round in starts {
            if !allowed_start(after, generation, start_round) {
                continue;
            }
            let Some(end_round) = start_round.checked_add(width_delta) else {
                continue;
            };
            let rounds = (0..width)
                .map(|offset| start_round.saturating_add(offset as u64))
                .collect::<Vec<_>>();
            if rounds.last().copied() != Some(end_round) {
                continue;
            }
            let options = rounds
                .iter()
                .map(|round| {
                    let mut endpoints = group
                        .iter()
                        .filter(|candidate| candidate.round == *round)
                        .map(|candidate| candidate.endpoint)
                        .collect::<Vec<_>>();
                    endpoints.sort_by_key(|endpoint| endpoint.index());
                    endpoints.dedup();
                    endpoints
                })
                .collect::<Vec<_>>();
            if options.iter().any(Vec::is_empty) {
                continue;
            }
            let Some(assignments) = match_endpoints(&rounds, &options) else {
                continue;
            };
            blocks.push(ContiguousBlock {
                generation,
                start_round,
                payload: payload.clone(),
                endpoint_identity_digest,
                assignments,
            });
        }
    }

    // dropspot.md §Authenticated rendezvous: among buffered blocks, choose highest generation then start round; generation is a random tiebreak.
    let best_generation = blocks.iter().map(|block| block.generation).max()?;
    let best_start = blocks
        .iter()
        .filter(|block| block.generation == best_generation)
        .map(|block| block.start_round)
        .max()?;
    let best = blocks
        .into_iter()
        .filter(|block| block.generation == best_generation && block.start_round == best_start)
        .collect::<Vec<_>>();
    let first = best.first()?.clone();
    best.iter()
        .all(|block| {
            block.payload == first.payload
                && block.endpoint_identity_digest == first.endpoint_identity_digest
        })
        .then_some(first)
}

fn allowed_start(after: Option<(u64, u64)>, generation: u64, start_round: u64) -> bool {
    match after {
        None => true,
        Some((last_generation, last_round)) => {
            generation > last_generation
                || (generation == last_generation && start_round == last_round.saturating_add(1))
        }
    }
}

fn match_endpoints(
    rounds: &[u64],
    options: &[Vec<DropspotEndpoint>],
) -> Option<Vec<RoundAssignment>> {
    let mut order = (0..rounds.len()).collect::<Vec<_>>();
    order.sort_by_key(|index| options[*index].len());
    let mut used = HashSet::new();
    let mut assigned = vec![None; rounds.len()];
    if !match_endpoint_order(&order, options, 0, &mut used, &mut assigned) {
        return None;
    }
    Some(
        assigned
            .into_iter()
            .enumerate()
            .map(|(index, endpoint)| RoundAssignment {
                round: rounds[index],
                endpoint: endpoint.expect("matching filled every round"),
            })
            .collect(),
    )
}

fn match_endpoint_order(
    order: &[usize],
    options: &[Vec<DropspotEndpoint>],
    position: usize,
    used: &mut HashSet<DropspotEndpoint>,
    assigned: &mut [Option<DropspotEndpoint>],
) -> bool {
    let Some(&round_index) = order.get(position) else {
        return true;
    };
    for endpoint in &options[round_index] {
        if !used.insert(*endpoint) {
            continue;
        }
        assigned[round_index] = Some(*endpoint);
        if match_endpoint_order(order, options, position + 1, used, assigned) {
            return true;
        }
        assigned[round_index] = None;
        used.remove(endpoint);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(endpoint: usize, round: u64, payload: &[u8]) -> RoundCandidate {
        candidate_with_generation(1, endpoint, round, payload)
    }

    fn candidate_with_generation(
        generation: u64,
        endpoint: usize,
        round: u64,
        payload: &[u8],
    ) -> RoundCandidate {
        RoundCandidate {
            endpoint: DropspotEndpoint::from_index(endpoint).unwrap(),
            generation,
            round,
            payload: ProtocolPayload::new(payload.to_vec()),
            endpoint_identity_digest: [0x11; 32],
        }
    }

    #[test]
    fn matches_contiguous_rounds_in_arrival_independent_order() {
        let candidates = vec![
            candidate(7, 12, b"wake"),
            candidate(2, 10, b"wake"),
            candidate(9, 11, b"wake"),
        ];
        let block = select_contiguous_block(&candidates, 3, None).unwrap();

        assert_eq!(block.start_round(), 10);
        assert_eq!(
            block.assignments(),
            &[
                RoundAssignment {
                    round: 10,
                    endpoint: DropspotEndpoint::from_index(2).unwrap(),
                },
                RoundAssignment {
                    round: 11,
                    endpoint: DropspotEndpoint::from_index(9).unwrap(),
                },
                RoundAssignment {
                    round: 12,
                    endpoint: DropspotEndpoint::from_index(7).unwrap(),
                },
            ]
        );
    }

    #[test]
    fn matching_backtracks_when_one_endpoint_can_cover_two_rounds() {
        let candidates = vec![
            candidate(0, 10, b"wake"),
            candidate(0, 11, b"wake"),
            candidate(1, 10, b"wake"),
            candidate(2, 12, b"wake"),
        ];
        let block = select_contiguous_block(&candidates, 3, None).unwrap();

        assert_eq!(
            block.assignments(),
            &[
                RoundAssignment {
                    round: 10,
                    endpoint: DropspotEndpoint::from_index(1).unwrap(),
                },
                RoundAssignment {
                    round: 11,
                    endpoint: DropspotEndpoint::from_index(0).unwrap(),
                },
                RoundAssignment {
                    round: 12,
                    endpoint: DropspotEndpoint::from_index(2).unwrap(),
                },
            ]
        );
    }

    #[test]
    fn rejects_noncontiguous_or_repeated_endpoint_blocks() {
        let candidates = vec![
            candidate(0, 10, b"wake"),
            candidate(1, 12, b"wake"),
            candidate(0, 11, b"wake"),
        ];
        assert!(select_contiguous_block(&candidates, 3, None).is_none());
    }

    #[test]
    fn different_peer_policies_do_not_group() {
        let mut candidates = vec![candidate(0, 10, b"wake"), candidate(1, 11, b"wake")];
        candidates[1].endpoint_identity_digest = [0x22; 32];
        assert!(select_contiguous_block(&candidates, 2, None).is_none());
    }

    #[test]
    fn competing_buffered_generations_choose_the_highest_generation() {
        let candidates = vec![
            candidate_with_generation(3, 0, 10, b"older"),
            candidate_with_generation(3, 1, 11, b"older"),
            candidate_with_generation(99, 2, 40, b"newer"),
            candidate_with_generation(99, 3, 41, b"newer"),
        ];

        let block = select_contiguous_block(&candidates, 2, None).unwrap();

        assert_eq!(block.generation(), 99);
        assert_eq!(block.start_round(), 40);
        assert_eq!(block.payload(), &ProtocolPayload::new(b"newer".to_vec()));
    }

    #[test]
    fn competing_starts_in_one_generation_choose_the_highest_start_round() {
        let candidates = vec![
            candidate_with_generation(7, 0, 10, b"same"),
            candidate_with_generation(7, 1, 11, b"same"),
            candidate_with_generation(7, 2, 20, b"same"),
            candidate_with_generation(7, 3, 21, b"same"),
        ];

        let block = select_contiguous_block(&candidates, 2, None).unwrap();

        assert_eq!(block.generation(), 7);
        assert_eq!(block.start_round(), 20);
    }

    #[test]
    fn quorum_debug_redacts_payload_and_identity_bytes() {
        let candidate = RoundCandidate {
            endpoint: DropspotEndpoint::from_index(0).expect("endpoint"),
            generation: 1,
            round: 1,
            payload: ProtocolPayload::new(vec![0x44; 32]),
            endpoint_identity_digest: [0x11; 32],
        };
        let block = select_contiguous_block(std::slice::from_ref(&candidate), 1, None)
            .expect("contiguous block");
        let observation = QuorumObservation {
            authenticated_candidates: 1,
            block: Some(block),
        };

        for debug in [
            format!("{candidate:?}"),
            format!("{:?}", observation.block()),
            format!("{observation:?}"),
        ] {
            assert!(!debug.contains("44".repeat(32).as_str()));
            assert!(!debug.contains("11".repeat(32).as_str()));
        }
    }
}
