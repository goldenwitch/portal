use std::{error::Error, fmt};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RescueState {
    Starting,
    AcquiringNetwork,
    NetworkReady,
    LaunchingEndpoint,
    WaitingForOperator,
    Retrying,
    SessionComplete,
    ProofShutdown,
}

impl RescueState {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::AcquiringNetwork => "acquiring-network",
            Self::NetworkReady => "network-ready",
            Self::LaunchingEndpoint => "launching-endpoint",
            Self::WaitingForOperator => "waiting-for-operator",
            Self::Retrying => "retrying",
            Self::SessionComplete => "session-complete",
            Self::ProofShutdown => "proof-shutdown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidTransition {
    from: RescueState,
    to: RescueState,
}

impl fmt::Display for InvalidTransition {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "invalid rescue supervisor transition: {} -> {}",
            self.from.label(),
            self.to.label()
        )
    }
}

impl Error for InvalidTransition {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StateMachine {
    state: RescueState,
}

impl StateMachine {
    pub const fn new() -> Self {
        Self {
            state: RescueState::Starting,
        }
    }

    pub const fn state(self) -> RescueState {
        self.state
    }

    pub fn transition(&mut self, next: RescueState) -> Result<(), InvalidTransition> {
        if self.state == next || valid_transition(self.state, next) {
            self.state = next;
            Ok(())
        } else {
            Err(InvalidTransition {
                from: self.state,
                to: next,
            })
        }
    }
}

const fn valid_transition(from: RescueState, to: RescueState) -> bool {
    matches!(
        (from, to),
        (RescueState::Starting, RescueState::AcquiringNetwork)
            | (RescueState::AcquiringNetwork, RescueState::NetworkReady)
            | (RescueState::AcquiringNetwork, RescueState::Retrying)
            | (RescueState::NetworkReady, RescueState::LaunchingEndpoint)
            | (
                RescueState::LaunchingEndpoint,
                RescueState::WaitingForOperator
            )
            | (
                RescueState::WaitingForOperator,
                RescueState::SessionComplete
            )
            | (RescueState::WaitingForOperator, RescueState::Retrying)
            | (RescueState::SessionComplete, RescueState::ProofShutdown)
            | (RescueState::SessionComplete, RescueState::Retrying)
            | (RescueState::LaunchingEndpoint, RescueState::ProofShutdown)
            | (RescueState::WaitingForOperator, RescueState::ProofShutdown)
            | (RescueState::Retrying, RescueState::AcquiringNetwork)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_network_retries_without_shutdown() {
        let mut machine = StateMachine::new();
        machine
            .transition(RescueState::AcquiringNetwork)
            .expect("start network acquisition");
        machine
            .transition(RescueState::Retrying)
            .expect("network timeout retries");
        machine
            .transition(RescueState::AcquiringNetwork)
            .expect("retry starts a fresh network window");
        assert_eq!(machine.state(), RescueState::AcquiringNetwork);
    }

    #[test]
    fn endpoint_timeout_and_success_have_distinct_paths() {
        let mut timeout = StateMachine::new();
        timeout.transition(RescueState::AcquiringNetwork).unwrap();
        timeout.transition(RescueState::NetworkReady).unwrap();
        timeout.transition(RescueState::LaunchingEndpoint).unwrap();
        timeout.transition(RescueState::WaitingForOperator).unwrap();
        timeout.transition(RescueState::Retrying).unwrap();

        let mut success = StateMachine::new();
        success.transition(RescueState::AcquiringNetwork).unwrap();
        success.transition(RescueState::NetworkReady).unwrap();
        success.transition(RescueState::LaunchingEndpoint).unwrap();
        success.transition(RescueState::WaitingForOperator).unwrap();
        success.transition(RescueState::SessionComplete).unwrap();
        assert_eq!(success.state(), RescueState::SessionComplete);
    }

    #[test]
    fn production_cannot_jump_directly_to_shutdown() {
        let mut machine = StateMachine::new();
        machine.transition(RescueState::AcquiringNetwork).unwrap();
        assert!(machine.transition(RescueState::ProofShutdown).is_err());
    }
}
