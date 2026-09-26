use std::{
    fmt,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClockError {
    Unavailable,
    Untrusted,
    InvalidSample,
}

impl fmt::Display for ClockError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::Unavailable => "trusted local clock is unavailable",
            Self::Untrusted => "local clock sample is not trusted",
            Self::InvalidSample => "local clock sample is invalid",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for ClockError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockSample {
    unix_seconds: i64,
    trusted: bool,
}

impl ClockSample {
    pub const fn trusted(unix_seconds: i64) -> Self {
        Self {
            unix_seconds,
            trusted: true,
        }
    }

    pub const fn untrusted(unix_seconds: i64) -> Self {
        Self {
            unix_seconds,
            trusted: false,
        }
    }

    pub const fn unix_seconds(self) -> i64 {
        self.unix_seconds
    }

    pub const fn is_trusted(self) -> bool {
        self.trusted
    }
}

pub trait LocalClock: Send + Sync {
    fn sample(&self) -> Result<ClockSample, ClockError>;
}

#[derive(Debug, Default)]
pub struct SystemClock;

impl LocalClock for SystemClock {
    fn sample(&self) -> Result<ClockSample, ClockError> {
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| ClockError::InvalidSample)?
            .as_secs();
        let seconds = i64::try_from(seconds).map_err(|_| ClockError::InvalidSample)?;
        Ok(ClockSample::trusted(seconds))
    }
}

#[derive(Debug, Default)]
pub struct UnavailableClock;

impl LocalClock for UnavailableClock {
    fn sample(&self) -> Result<ClockSample, ClockError> {
        Err(ClockError::Unavailable)
    }
}
