//! How long the devices that take time take: each one's stated latency
//! in the figures of the machine's clock, rounds or host microseconds,
//! or the next tick of it (platform.md, Rounds and parallel mode,
//! Options).

use std::str::FromStr;

use crate::block::{ROUNDS_PER_BLOCK, SETUP_ROUNDS, SETUP_US, US_PER_BLOCK};
use crate::net::{FRAME_MAX, FRAME_MIN, OCTETS_PER_US, TX_SETUP_ROUNDS, TX_SETUP_US, WIRE_OCTETS};

/// What a block command or a network send costs. One setting for the
/// whole machine, so every device means the same by it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DeviceLatency {
    /// Each device's stated latency (`realistic`, the default).
    #[default]
    Realistic,
    /// No latency of the machine's own (`none`): a command finishes in
    /// the next round. Not called `None`, which would shadow `Option::None`.
    Dropped,
}

/// What the devices' clock (`Bus::now`) counts, which picks the figures
/// `realistic` means: rounds mode's, in rounds, or parallel mode's, in
/// microseconds of the host's time. The machine sets it, not the
/// command line: `realistic` means "this mode's figures".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TimeBase {
    /// Rounds (rounds mode, the default).
    #[default]
    Rounds,
    /// Host microseconds (parallel mode, detrytus-parallel).
    Microseconds,
}

impl DeviceLatency {
    /// What a block command for `count` blocks takes, counted in `base`.
    pub fn block(self, base: TimeBase, count: i64) -> i64 {
        self.or_next(match base {
            TimeBase::Rounds => SETUP_ROUNDS + ROUNDS_PER_BLOCK * count,
            TimeBase::Microseconds => SETUP_US + US_PER_BLOCK * count,
        })
    }

    /// What a send of a frame of `len` octets takes, counted in `base`.
    pub fn send(self, base: TimeBase, len: i64) -> i64 {
        self.or_next(match base {
            TimeBase::Rounds => TX_SETUP_ROUNDS + len,
            // Whole microseconds, rounded up: adding OCTETS_PER_US - 1
            // before the division gives the ceiling only while the sum is
            // not negative (len >= -148). start_send passes FRAME_MIN to
            // FRAME_MAX only.
            TimeBase::Microseconds => {
                debug_assert!((FRAME_MIN as i64..=FRAME_MAX as i64).contains(&len), "{len}");
                TX_SETUP_US + (len + WIRE_OCTETS + OCTETS_PER_US - 1) / OCTETS_PER_US
            }
        })
    }

    /// What the device states (`realistic`), or the next tick (`none`).
    /// The one place that decision is made.
    fn or_next(self, realistic: i64) -> i64 {
        match self {
            Self::Realistic => realistic,
            Self::Dropped => 1,
        }
    }
}

impl FromStr for DeviceLatency {
    type Err = ();

    /// The command line's words, `realistic` and `none`.
    fn from_str(word: &str) -> Result<Self, ()> {
        match word {
            "realistic" => Ok(Self::Realistic),
            "none" => Ok(Self::Dropped),
            _ => Err(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_line_words_parse_and_nothing_else_does() {
        assert_eq!("realistic".parse(), Ok(DeviceLatency::Realistic));
        assert_eq!("none".parse(), Ok(DeviceLatency::Dropped));
        assert_eq!("".parse::<DeviceLatency>(), Err(()));
        assert_eq!("None".parse::<DeviceLatency>(), Err(()));
        assert_eq!("fast".parse::<DeviceLatency>(), Err(()));
    }

    use DeviceLatency::{Dropped, Realistic};
    use TimeBase::{Microseconds, Rounds};

    #[test]
    fn realistic_in_rounds_is_rounds_mode_s_figures() {
        assert_eq!(DeviceLatency::default(), Realistic);
        assert_eq!(TimeBase::default(), Rounds);
        assert_eq!(Realistic.block(Rounds, 1), 1100);
        assert_eq!(Realistic.block(Rounds, 8), 1800);
        assert_eq!(Realistic.send(Rounds, 14), 114);
        assert_eq!(Realistic.send(Rounds, 1514), 1614);
    }

    /// An NVMe-class drive at queue depth 1: 20 us, then 10 a block.
    #[test]
    fn realistic_in_microseconds_takes_a_fast_drive_s_time_for_a_block_command() {
        assert_eq!(Realistic.block(Microseconds, 1), 30);
        assert_eq!(Realistic.block(Microseconds, 8), 100);
    }

    /// 5 us to set up, then the frame and its 24 octets of wire overhead
    /// at a gigabit, 125 octets a microsecond, rounded up.
    #[test]
    fn realistic_in_microseconds_takes_a_gigabit_link_s_time_for_a_send() {
        assert_eq!(Realistic.send(Microseconds, 14), 6);
        assert_eq!(Realistic.send(Microseconds, 101), 6, "125 octets on the wire: one us");
        assert_eq!(Realistic.send(Microseconds, 102), 7, "126: a second us");
        assert_eq!(Realistic.send(Microseconds, 1514), 18);
        assert_eq!(Realistic.send(Microseconds, 19_683), 163);
    }

    #[test]
    fn dropped_takes_one_tick_in_either_base() {
        for base in [Rounds, Microseconds] {
            assert_eq!(Dropped.block(base, 1), 1, "{base:?}");
            assert_eq!(Dropped.block(base, 8), 1, "{base:?}");
            assert_eq!(Dropped.send(base, 1514), 1, "{base:?}");
        }
    }
}
