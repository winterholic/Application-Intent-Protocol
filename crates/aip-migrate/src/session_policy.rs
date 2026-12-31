//! Adapter-independent refresh lifetime policy. Does not open a session store.
pub const SECONDS_PER_DAY: u32 = 86_400;
pub const DEFAULT_IDLE_DAYS: u32 = 7;
pub const DEFAULT_ABSOLUTE_DAYS: u32 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionPolicy {
    pub idle_secs: u32,
    pub absolute_secs: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolicyError {
    InvalidWindow,
    Overflow,
}

impl Default for SessionPolicy {
    fn default() -> Self {
        Self { idle_secs: DEFAULT_IDLE_DAYS * SECONDS_PER_DAY, absolute_secs: DEFAULT_ABSOLUTE_DAYS * SECONDS_PER_DAY }
    }
}

impl SessionPolicy {
    pub fn validate(self) -> Result<Self, PolicyError> {
        if self.idle_secs == 0 || self.absolute_secs < self.idle_secs {
            return Err(PolicyError::InvalidWindow);
        }
        Ok(self)
    }

    pub fn from_days(idle_days: u32, absolute_days: u32) -> Result<Self, PolicyError> {
        if idle_days == 0 || absolute_days < idle_days {
            return Err(PolicyError::InvalidWindow);
        }
        Self {
            idle_secs: idle_days.checked_mul(SECONDS_PER_DAY).ok_or(PolicyError::Overflow)?,
            absolute_secs: absolute_days.checked_mul(SECONDS_PER_DAY).ok_or(PolicyError::Overflow)?,
        }
        .validate()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_overrides_share_one_policy() {
        let expected = SessionPolicy::default();
        assert_eq!(SessionPolicy::from_days(DEFAULT_IDLE_DAYS, DEFAULT_ABSOLUTE_DAYS), Ok(expected));
        assert_eq!(SessionPolicy::from_days(2, 30), Ok(SessionPolicy { idle_secs: 172_800, ..expected }));
        assert_eq!(SessionPolicy::from_days(1, 1), Ok(SessionPolicy { idle_secs: 86_400, absolute_secs: 86_400 }));
    }

    #[test]
    fn zero_inverted_and_overflowing_windows_are_rejected() {
        for (idle, absolute) in [(0, 0), (0, 1), (2, 1)] {
            assert_eq!(SessionPolicy::from_days(idle, absolute), Err(PolicyError::InvalidWindow));
        }
        let largest = u32::MAX / SECONDS_PER_DAY;
        assert!(SessionPolicy::from_days(largest, largest).is_ok());
        assert_eq!(SessionPolicy::from_days(1, largest + 1), Err(PolicyError::Overflow));
        assert_eq!(SessionPolicy { idle_secs: 2, absolute_secs: 1 }.validate(), Err(PolicyError::InvalidWindow));
        assert_eq!(SessionPolicy { idle_secs: 0, absolute_secs: 1 }.validate(), Err(PolicyError::InvalidWindow));
    }
}
