/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Hybrid logical time for the operation log. Wall time is always supplied by the caller.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports
use crate::NodeId;

/* === Constants === */

const TICKS_PER_MS: i64 = 1 << 16;
pub const FUTURE_ALLOWANCE_MS: i64 = 5 * 60 * 1000;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// A nonnegative SQLite integer with 16 low bits of logical time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Hlc(i64);

/// NodeId stores the UUID as a big-endian u128, so Ord compares the device's UUID bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub hlc: Hlc,
    pub device: NodeId,
    pub counter: i64,
}

/* === Enums === */

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ClockError {
    #[error("negative clock value {0}")]
    Negative(i64),

    #[error("hybrid logical clock exhausted")]
    Overflow,

    #[error("cannot issue an operation after device counter {0}")]
    Counter(i64),

    #[error("clock is {offset_ms} ms ahead of wall time")]
    Future { offset_ms: i64 },
}

/* === Traits === */

/* === Implementations === */

impl Version {
    /// Reserve both high-water marks, leaving both unchanged on exhaustion.
    pub fn issue(device: NodeId, counter: &mut i64, clock: &mut Hlc, now_ms: i64) -> Result<Self, ClockError> {
        let next = counter.checked_add(1).filter(|n| *n > 0).ok_or(ClockError::Counter(*counter))?;
        let hlc = clock.issue(now_ms)?;
        *counter = next;
        Ok(Self { hlc, device, counter: next })
    }
}

impl Hlc {
    pub fn pack(ms: i64, logical: u16) -> Result<Self, ClockError> {
        if ms < 0 {
            return Err(ClockError::Negative(ms));
        }
        ms.checked_mul(TICKS_PER_MS).and_then(|base| base.checked_add(i64::from(logical))).map(Self).ok_or(ClockError::Overflow)
    }

    pub fn from_packed(value: i64) -> Result<Self, ClockError> {
        if value < 0 { Err(ClockError::Negative(value)) } else { Ok(Self(value)) }
    }

    pub const fn packed(self) -> i64 {
        self.0
    }

    pub const fn physical_ms(self) -> i64 {
        self.0 / TICKS_PER_MS
    }

    pub const fn logical(self) -> u16 {
        (self.0 % TICKS_PER_MS) as u16
    }

    /// Check a received stamp or restored high-water mark before using it.
    pub fn check(self, now_ms: i64) -> Result<(), ClockError> {
        if now_ms < 0 {
            return Err(ClockError::Negative(now_ms));
        }
        let offset_ms = self.physical_ms() - now_ms;
        if offset_ms > FUTURE_ALLOWANCE_MS {
            return Err(ClockError::Future { offset_ms });
        }
        Ok(())
    }

    pub fn observe(&mut self, received: Self, now_ms: i64) -> Result<(), ClockError> {
        received.check(now_ms)?;
        *self = (*self).max(received);
        Ok(())
    }

    pub fn issue(&mut self, now_ms: i64) -> Result<Self, ClockError> {
        let wall = Self::pack(now_ms, 0)?;
        let next = Self(self.0.checked_add(1).ok_or(ClockError::Overflow)?);
        *self = wall.max(next);
        Ok(*self)
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rollback_and_carry() {
        let mut clock = Hlc::default();
        assert_eq!(clock.issue(90).unwrap().packed(), 90 << 16);
        assert_eq!(clock.issue(80).unwrap().logical(), 1);
        clock.observe(Hlc::pack(100, u16::MAX).unwrap(), 90).unwrap();
        clock.observe(Hlc::default(), 90).unwrap();
        assert_eq!(clock.issue(90), Hlc::pack(101, 0));
        assert_eq!(clock.issue(102), Hlc::pack(102, 0));
    }

    #[test]
    fn checked_range() {
        let mut clock = Hlc::from_packed(i64::MAX).unwrap();
        assert_eq!(Hlc::pack(clock.physical_ms(), u16::MAX), Ok(clock));
        assert_eq!(Hlc::from_packed(-1), Err(ClockError::Negative(-1)));
        assert_eq!(clock.issue(-1), Err(ClockError::Negative(-1)));
        assert_eq!(clock.issue(clock.physical_ms() + 1), Err(ClockError::Overflow));
        assert_eq!(clock.issue(0), Err(ClockError::Overflow));
        assert_eq!(clock.packed(), i64::MAX);
    }

    #[test]
    fn atomic_issuance() {
        let mut clock = Hlc::default();
        let mut counter = i64::MAX - 1;
        let version = Version::issue(NodeId(1), &mut counter, &mut clock, 1).unwrap();
        assert_eq!(version.counter, i64::MAX);
        assert_eq!(Version::issue(NodeId(1), &mut counter, &mut clock, 2), Err(ClockError::Counter(i64::MAX)));
        assert_eq!(clock, version.hlc);
        counter = 0;
        assert_eq!(Version::issue(NodeId(1), &mut counter, &mut clock, i64::MAX), Err(ClockError::Overflow));
        assert_eq!(counter, 0);
    }

    #[test]
    fn version_order() {
        let first = Version {
            hlc: Hlc::default(),
            device: NodeId(255),
            counter: 9,
        };
        let second = Version { device: NodeId(256), counter: 1, ..first };
        assert!(second > first);
        assert!(Version { counter: 10, ..first } > first);
        assert!(Version { hlc: Hlc::pack(0, 1).unwrap(), ..first } > second);
    }
}
