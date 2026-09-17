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
            | (RescueState::SessionComplete, RescueState::Retrying)
            | (RescueState::Retrying, RescueState::AcquiringNetwork)
    )
}
