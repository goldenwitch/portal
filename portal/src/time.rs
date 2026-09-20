use crate::trust;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClockRole {
    Operator,
    Endpoint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeWindow {
    earliest_millis: i64,
    latest_millis: i64,
}

impl TimeWindow {
    pub const fn earliest_millis(self) -> i64 {
        self.earliest_millis
    }

    pub const fn latest_millis(self) -> i64 {
        self.latest_millis
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeAgreementError {
    InvalidSessionNonce,
    InvalidExchangeOrder,
    NegativeNetworkDelay,
    Overflow,
    InvalidLifetime,
    InvalidClockUncertainty,
    InvalidActionId,
    InvalidActionWindow,
    ActionBasisMismatch,
    ActionOutsideWindow,
    ActionOutsideAgreement,
}

impl std::fmt::Display for TimeAgreementError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            Self::InvalidSessionNonce => "time agreement session nonce must be 32 bytes",
            Self::InvalidExchangeOrder => "time exchange timestamps are out of order",
            Self::NegativeNetworkDelay => "time exchange calculated a negative network delay",
            Self::Overflow => "time agreement arithmetic overflowed",
            Self::InvalidLifetime => "time agreement lifetime must be non-zero",
            Self::InvalidClockUncertainty => "clock uncertainty is too large",
            Self::InvalidActionId => {
                "action id must be 1..=255 bytes of visible ASCII, space, or tab"
            }
            Self::InvalidActionWindow => "action validity window is invalid",
            Self::ActionBasisMismatch => "action belongs to a different time basis",
            Self::ActionOutsideWindow => "action is outside its validity window",
            Self::ActionOutsideAgreement => "action extends beyond the time agreement",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for TimeAgreementError {}

#[derive(Clone, PartialEq, Eq)]
pub struct WakeTimeAgreement {
    session_nonce: [u8; 32],
    operator_offset_millis: i64,
    endpoint_offset_millis: i64,
    uncertainty_millis: u64,
    established_at_shared_millis: i64,
    valid_until_shared_millis: i64,
}

impl std::fmt::Debug for WakeTimeAgreement {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("WakeTimeAgreement")
            .field("session_nonce", &"<redacted>")
            .field("operator_offset_millis", &self.operator_offset_millis)
            .field("endpoint_offset_millis", &self.endpoint_offset_millis)
            .field("uncertainty_millis", &self.uncertainty_millis)
            .field(
                "established_at_shared_millis",
                &self.established_at_shared_millis,
            )
            .field("valid_until_shared_millis", &self.valid_until_shared_millis)
            .finish()
    }
}

impl WakeTimeAgreement {
    pub fn negotiate(
        session_nonce: impl AsRef<[u8]>,
        operator_sent_millis: i64,
        endpoint_received_millis: i64,
        endpoint_sent_millis: i64,
        operator_received_millis: i64,
        clock_uncertainty_millis: u64,
        lifetime_millis: u64,
    ) -> Result<Self, TimeAgreementError> {
        let nonce = session_nonce.as_ref();
        if nonce.len() != 32 {
            return Err(TimeAgreementError::InvalidSessionNonce);
        }
        if lifetime_millis == 0 {
            return Err(TimeAgreementError::InvalidLifetime);
        }
        if operator_received_millis < operator_sent_millis
            || endpoint_sent_millis < endpoint_received_millis
        {
            return Err(TimeAgreementError::InvalidExchangeOrder);
        }

        let round_trip = i128::from(operator_received_millis) - i128::from(operator_sent_millis);
        let endpoint_processing =
            i128::from(endpoint_sent_millis) - i128::from(endpoint_received_millis);
        let network_delay = round_trip - endpoint_processing;
        if network_delay < 0 {
            return Err(TimeAgreementError::NegativeNetworkDelay);
        }
        // tunnel.md §Time negotiation: count odd offset numerator, odd endpoint-minus-operator halving, and odd operator midpoint; network delay already rounds up.
        let network_uncertainty = (network_delay + 1) / 2;

        // The offset is endpoint clock minus operator clock. The shared basis
        // is the midpoint, so each side applies half of that offset.
        let offset_numerator = (i128::from(endpoint_received_millis)
            - i128::from(operator_sent_millis))
            + (i128::from(endpoint_sent_millis) - i128::from(operator_received_millis));
        let endpoint_minus_operator = offset_numerator / 2;
        let operator_offset = endpoint_minus_operator.div_euclid(2);
        let endpoint_offset = -operator_offset;
        let midpoint_sum = i128::from(operator_sent_millis) + i128::from(operator_received_millis);
        let midpoint_operator = midpoint_sum / 2;
        let rounding_millis = [offset_numerator, endpoint_minus_operator, midpoint_sum]
            .into_iter()
            .filter(|value| value % 2 != 0)
            .count() as i128;
        let uncertainty =
            i128::from(clock_uncertainty_millis) + network_uncertainty + rounding_millis;
        if uncertainty > i128::from(u64::MAX) {
            return Err(TimeAgreementError::InvalidClockUncertainty);
        }
        let established = midpoint_operator + operator_offset;
        let valid_until = established + i128::from(lifetime_millis);
        if established < i128::from(i64::MIN)
            || established > i128::from(i64::MAX)
            || valid_until < i128::from(i64::MIN)
            || valid_until > i128::from(i64::MAX)
            || operator_offset < i128::from(i64::MIN)
            || operator_offset > i128::from(i64::MAX)
            || endpoint_offset < i128::from(i64::MIN)
            || endpoint_offset > i128::from(i64::MAX)
        {
            return Err(TimeAgreementError::Overflow);
        }

        let mut session_nonce_bytes = [0u8; 32];
        session_nonce_bytes.copy_from_slice(nonce);
        Ok(Self {
            session_nonce: session_nonce_bytes,
            operator_offset_millis: operator_offset as i64,
            endpoint_offset_millis: endpoint_offset as i64,
            uncertainty_millis: uncertainty as u64,
            established_at_shared_millis: established as i64,
            valid_until_shared_millis: valid_until as i64,
        })
    }

    pub fn session_nonce(&self) -> &[u8; 32] {
        &self.session_nonce
    }

    pub const fn operator_offset_millis(&self) -> i64 {
        self.operator_offset_millis
    }

    pub const fn endpoint_offset_millis(&self) -> i64 {
        self.endpoint_offset_millis
    }

    pub const fn uncertainty_millis(&self) -> u64 {
        self.uncertainty_millis
    }

    pub const fn established_at_shared_millis(&self) -> i64 {
        self.established_at_shared_millis
    }

    pub const fn valid_until_shared_millis(&self) -> i64 {
        self.valid_until_shared_millis
    }

    pub fn shared_window(
        &self,
        role: ClockRole,
        local_millis: i64,
    ) -> Result<TimeWindow, TimeAgreementError> {
        let offset = match role {
            ClockRole::Operator => self.operator_offset_millis,
            ClockRole::Endpoint => self.endpoint_offset_millis,
        };
        let shared = i128::from(local_millis) + i128::from(offset);
        let uncertainty = i128::from(self.uncertainty_millis);
        let earliest = shared - uncertainty;
        let latest = shared + uncertainty;
        if earliest < i128::from(i64::MIN)
            || earliest > i128::from(i64::MAX)
            || latest < i128::from(i64::MIN)
            || latest > i128::from(i64::MAX)
        {
            return Err(TimeAgreementError::Overflow);
        }
        Ok(TimeWindow {
            earliest_millis: earliest as i64,
            latest_millis: latest as i64,
        })
    }

    pub fn action_window(&self) -> Result<TimeWindow, TimeAgreementError> {
        let earliest =
            i128::from(self.established_at_shared_millis) - i128::from(self.uncertainty_millis);
        if earliest < i128::from(i64::MIN) || earliest > i128::from(i64::MAX) {
            return Err(TimeAgreementError::Overflow);
        }
        Ok(TimeWindow {
            earliest_millis: earliest as i64,
            latest_millis: self.valid_until_shared_millis,
        })
    }

    pub fn accepts_action(
        &self,
        action: &ActionValidity,
        role: ClockRole,
        local_millis: i64,
    ) -> Result<(), TimeAgreementError> {
        if action.session_nonce != self.session_nonce {
            return Err(TimeAgreementError::ActionBasisMismatch);
        }
        if action.expires_at_millis > self.valid_until_shared_millis {
            return Err(TimeAgreementError::ActionOutsideAgreement);
        }
        let window = self.shared_window(role, local_millis)?;
        if window.earliest_millis < action.not_before_millis
            || window.latest_millis > action.expires_at_millis
        {
            return Err(TimeAgreementError::ActionOutsideWindow);
        }
        Ok(())
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct ActionValidity {
    action_id: String,
    sequence: u64,
    session_nonce: [u8; 32],
    not_before_millis: i64,
    expires_at_millis: i64,
}

impl std::fmt::Debug for ActionValidity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ActionValidity")
            .field("action_id", &self.action_id)
            .field("sequence", &self.sequence)
            .field("session_nonce", &"<redacted>")
            .field("not_before_millis", &self.not_before_millis)
            .field("expires_at_millis", &self.expires_at_millis)
            .finish()
    }
}

impl ActionValidity {
    pub fn new(
        action_id: impl Into<String>,
        sequence: u64,
        session_nonce: impl AsRef<[u8]>,
        not_before_millis: i64,
        expires_at_millis: i64,
    ) -> Result<Self, TimeAgreementError> {
        let action_id = action_id.into();
        let nonce = session_nonce.as_ref();
        if !trust::is_valid_action_id(&action_id) {
            return Err(TimeAgreementError::InvalidActionId);
        }
        if nonce.len() != 32 {
            return Err(TimeAgreementError::InvalidSessionNonce);
        }
        if expires_at_millis < not_before_millis {
            return Err(TimeAgreementError::InvalidActionWindow);
        }
        let mut session_nonce_bytes = [0u8; 32];
        session_nonce_bytes.copy_from_slice(nonce);
        Ok(Self {
            action_id,
            sequence,
            session_nonce: session_nonce_bytes,
            not_before_millis,
            expires_at_millis,
        })
    }

    pub fn action_id(&self) -> &str {
        &self.action_id
    }

    pub const fn sequence(&self) -> u64 {
        self.sequence
    }

    pub const fn session_nonce(&self) -> &[u8; 32] {
        &self.session_nonce
    }

    pub const fn not_before_millis(&self) -> i64 {
        self.not_before_millis
    }

    pub const fn expires_at_millis(&self) -> i64 {
        self.expires_at_millis
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wake_time_agreement_uses_symmetric_offset_and_uncertainty() {
        let nonce = [0x66; 32];
        let agreement =
            WakeTimeAgreement::negotiate(nonce, 1_000, 1_100, 1_110, 1_010, 5, 1_000).unwrap();

        assert_eq!(agreement.operator_offset_millis(), 50);
        assert_eq!(agreement.endpoint_offset_millis(), -50);
        assert_eq!(agreement.uncertainty_millis(), 5);

        let operator_window = agreement.shared_window(ClockRole::Operator, 1_005).unwrap();
        let endpoint_window = agreement.shared_window(ClockRole::Endpoint, 1_105).unwrap();
        assert_eq!(operator_window, endpoint_window);
        assert_eq!(operator_window.earliest_millis(), 1_050);
        assert_eq!(operator_window.latest_millis(), 1_060);
    }

    #[test]
    fn wake_time_agreement_rounding_windows_contain_the_true_shared_instant() {
        let nonce = [0x68; 32];
        for offset in -3..=3 {
            for network_delay in 0..=4 {
                let operator_sent = 10_000;
                let first_leg = network_delay / 2;
                let second_leg = network_delay - first_leg;
                let endpoint_received = operator_sent + first_leg + offset;
                let endpoint_sent = endpoint_received + 2;
                let operator_received = operator_sent + first_leg + 2 + second_leg;
                let agreement = WakeTimeAgreement::negotiate(
                    nonce,
                    operator_sent,
                    endpoint_received,
                    endpoint_sent,
                    operator_received,
                    0,
                    1_000,
                )
                .expect("agreement");

                let operator_local = operator_sent + first_leg + 1;
                let endpoint_local = operator_local + offset;
                let true_shared_twice = 2 * i128::from(operator_local) + i128::from(offset);
                for (role, local) in [
                    (ClockRole::Operator, operator_local),
                    (ClockRole::Endpoint, endpoint_local),
                ] {
                    let window = agreement.shared_window(role, local).unwrap();
                    assert!(
                        2 * i128::from(window.earliest_millis()) <= true_shared_twice
                            && true_shared_twice <= 2 * i128::from(window.latest_millis()),
                        "offset={offset}, network_delay={network_delay}, role={role:?}, window={window:?}, true_shared_twice={true_shared_twice}"
                    );
                }
            }
        }
    }

    #[test]
    fn wake_time_agreement_rounding_preserves_audit_overlap() {
        let agreement =
            WakeTimeAgreement::negotiate([1; 32], 1_000, 1_001, 1_001, 1_000, 0, 1_000).unwrap();

        assert_eq!(agreement.uncertainty_millis(), 1);
        let operator_window = agreement.shared_window(ClockRole::Operator, 1_000).unwrap();
        let endpoint_window = agreement.shared_window(ClockRole::Endpoint, 1_001).unwrap();
        assert!(
            operator_window.earliest_millis() <= endpoint_window.latest_millis()
                && endpoint_window.earliest_millis() <= operator_window.latest_millis()
        );
    }

    #[test]
    fn action_validity_requires_the_agreed_basis_and_full_uncertainty_window() {
        let nonce = [0x77; 32];
        let agreement =
            WakeTimeAgreement::negotiate(nonce, 1_000, 1_100, 1_110, 1_010, 5, 1_000).unwrap();
        let action = ActionValidity::new("diagnose", 1, nonce, 1_050, 1_060).unwrap();
        agreement
            .accepts_action(&action, ClockRole::Operator, 1_005)
            .unwrap();

        let narrow = ActionValidity::new("diagnose", 1, nonce, 1_051, 1_059).unwrap();
        assert_eq!(
            agreement.accepts_action(&narrow, ClockRole::Operator, 1_005),
            Err(TimeAgreementError::ActionOutsideWindow)
        );
        let wrong_basis = ActionValidity::new("diagnose", 1, [0x78; 32], 1_050, 1_060).unwrap();
        assert_eq!(
            agreement.accepts_action(&wrong_basis, ClockRole::Operator, 1_005),
            Err(TimeAgreementError::ActionBasisMismatch)
        );

        let session_window = agreement.action_window().unwrap();
        assert_eq!(session_window.earliest_millis(), 1_050);
        assert_eq!(session_window.latest_millis(), 2_055);
    }

    #[test]
    fn action_validity_rejects_non_header_safe_ids() {
        let nonce = [0x78; 32];
        let valid = format!("{} \t", "a".repeat(253));
        assert_eq!(valid.len(), 255);
        assert!(ActionValidity::new(valid, 1, nonce, 1, 2).is_ok());

        for action_id in ["", "\0", "\n", "\r", "\x7f", "\u{80}"] {
            assert_eq!(
                ActionValidity::new(action_id, 1, nonce, 1, 2),
                Err(TimeAgreementError::InvalidActionId)
            );
        }
        assert_eq!(
            ActionValidity::new("a".repeat(256), 1, nonce, 1, 2),
            Err(TimeAgreementError::InvalidActionId)
        );
    }
}
