use std::collections::HashSet;

use super::{BoardEndpoint, ProtocolPayload};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoundCandidate {
    pub endpoint: BoardEndpoint,
    pub generation: u64,
    pub round: u64,
    pub payload: ProtocolPayload,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoundAssignment {
    pub round: u64,
    pub endpoint: BoardEndpoint,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContiguousBlock {
    generation: u64,
    start_round: u64,
    payload: ProtocolPayload,
    assignments: Vec<RoundAssignment>,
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

pub fn select_contiguous_block(
    candidates: &[RoundCandidate],
    width: usize,
    after: Option<(u64, u64)>,
) -> Option<ContiguousBlock> {
    if width == 0 || candidates.is_empty() {
        return None;
    }
    let width_delta = u64::try_from(width - 1).ok()?;

    let mut groups: Vec<(u64, ProtocolPayload, Vec<&RoundCandidate>)> = Vec::new();
    for candidate in candidates {
        let Some((_, _, group)) = groups.iter_mut().find(|(generation, payload, _)| {
            *generation == candidate.generation && *payload == candidate.payload
        }) else {
            groups.push((
                candidate.generation,
                candidate.payload.clone(),
                vec![candidate],
            ));
            continue;
        };
        group.push(candidate);
    }

    let mut blocks = Vec::new();
    for (generation, payload, group) in groups {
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
                assignments,
            });
        }
    }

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
        .all(|block| block.payload == first.payload)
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

fn match_endpoints(rounds: &[u64], options: &[Vec<BoardEndpoint>]) -> Option<Vec<RoundAssignment>> {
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
    options: &[Vec<BoardEndpoint>],
    position: usize,
    used: &mut HashSet<BoardEndpoint>,
    assigned: &mut [Option<BoardEndpoint>],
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
        RoundCandidate {
            endpoint: BoardEndpoint::from_index(endpoint).unwrap(),
            generation: 1,
            round,
            payload: ProtocolPayload::new(payload.to_vec()),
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
                    endpoint: BoardEndpoint::from_index(2).unwrap(),
                },
                RoundAssignment {
                    round: 11,
                    endpoint: BoardEndpoint::from_index(9).unwrap(),
                },
                RoundAssignment {
                    round: 12,
                    endpoint: BoardEndpoint::from_index(7).unwrap(),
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
                    endpoint: BoardEndpoint::from_index(1).unwrap(),
                },
                RoundAssignment {
                    round: 11,
                    endpoint: BoardEndpoint::from_index(0).unwrap(),
                },
                RoundAssignment {
                    round: 12,
                    endpoint: BoardEndpoint::from_index(2).unwrap(),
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
}
