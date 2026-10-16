//! What holds in every snapshot of a component's state, whatever the interleaving. The watchdog
//! asserts it on every state a wait returns.

use std::fmt::Debug;

use portal::{
    CatchTelemetry, CatcherState, ConnectionState, PitchTelemetry, PitcherState, PublicationPhase,
    PublicationState, WriteTelemetry,
};

/// A state whose snapshots each satisfy a fixed set of relations.
pub trait Invariants {
    /// The relations this snapshot breaks, as written; none for a sound snapshot.
    fn broken(&self) -> Vec<&'static str>;
}

/// Panics, naming `what` was awaited, if `state` breaks an invariant.
pub fn assert_invariants<S: Invariants + Debug>(what: &str, state: &S) {
    let broken = state.broken();
    assert!(
        broken.is_empty(),
        "{what}: the state breaks {}: {state:?}",
        broken.join("; ")
    );
}

/// Each `(holds, relation)` that does not hold.
fn failing(checks: &[(bool, &'static str)]) -> Vec<&'static str> {
    checks
        .iter()
        .filter(|(holds, _)| !holds)
        .map(|(_, relation)| *relation)
        .collect()
}

/// A snapshot does not carry W, the community's `dropspots_written_per_round`, so
/// `launched == W·rounds` is checked as: `launched` is the same whole number of writes for every
/// round, and none without a round.
fn writes(writes: &WriteTelemetry) -> Vec<(bool, &'static str)> {
    let per_round = writes.launched.checked_div(writes.rounds).unwrap_or(0);
    vec![
        (
            writes.launched == per_round * writes.rounds,
            "launched == W·rounds",
        ),
        (writes.settled() <= writes.launched, "settled() <= launched"),
    ]
}

fn pitch(pitch: &PitchTelemetry) -> Vec<(bool, &'static str)> {
    vec![
        (
            pitch.datagrams == pitch.dropped + pitch.rejected() + pitch.answered,
            "datagrams == dropped + rejected() + answered",
        ),
        (
            pitch.unauthorized_handshakes <= pitch.failed_handshakes,
            "unauthorized_handshakes <= failed_handshakes",
        ),
        (
            pitch.tunnels + pitch.failed_handshakes <= pitch.answered,
            "tunnels + failed_handshakes <= answered",
        ),
    ]
}

fn catch(catch: &CatchTelemetry) -> Vec<(bool, &'static str)> {
    vec![
        (catch.examined <= catch.reads, "examined <= reads"),
        (
            catch.own + catch.stale <= catch.discoveries,
            "own + stale <= discoveries",
        ),
        (catch.answered <= catch.knocks, "answered <= knocks"),
        (
            catch.failed_dials <= catch.answered,
            "failed_dials <= answered",
        ),
    ]
}

impl Invariants for PublicationState {
    fn broken(&self) -> Vec<&'static str> {
        let mut checks = writes(&self.writes);
        checks.push((
            self.phase == PublicationPhase::Active || self.next_due_ms.is_none(),
            "phase != Active ⇒ next_due_ms == None",
        ));
        failing(&checks)
    }
}

impl Invariants for PitcherState {
    fn broken(&self) -> Vec<&'static str> {
        failing(&pitch(&self.pitch))
    }
}

impl Invariants for CatcherState {
    fn broken(&self) -> Vec<&'static str> {
        failing(&catch(&self.catch))
    }
}

/// The connection's own relations, and its components': each component transition reaches the
/// connection whole, in order, so its sums keep every relation the components keep.
impl Invariants for ConnectionState {
    fn broken(&self) -> Vec<&'static str> {
        let progress = &self.progress;
        let mut checks = vec![
            (
                progress.established <= progress.tunnels,
                "established <= tunnels",
            ),
            (progress.lost <= progress.established, "lost <= established"),
            (progress.acked <= progress.written, "acked <= written"),
            (
                !progress.end_acked || (progress.local_ended && progress.acked == progress.written),
                "end_acked ⇒ local_ended && acked == written",
            ),
            (
                self.ended.is_none() || self.stopping == self.ended,
                "ended.is_some() ⇒ stopping == ended",
            ),
        ];
        checks.extend(writes(&self.writes));
        checks.extend(pitch(&self.pitch));
        checks.extend(catch(&self.catch));
        failing(&checks)
    }
}
