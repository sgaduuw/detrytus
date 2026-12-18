//! How long the devices that take time take: each one's stated latency,
//! or the next round (platform.md, Rounds and parallel mode, Options).

use std::str::FromStr;

use crate::block::{ROUNDS_PER_BLOCK, SETUP_ROUNDS};
use crate::net::TX_SETUP_ROUNDS;

/// What a block command or a network send costs in rounds. One setting
/// for the whole machine, so every device means the same by it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DeviceLatency {
    /// Each device's stated latency (`realistic`, the default).
    #[default]
    Realistic,
    /// No latency of the machine's own (`none`): a command finishes in
    /// the next round. Not called `None`, which would shadow `Option::None`.
    Dropped,
}

impl DeviceLatency {
    /// The rounds a block command for `count` blocks takes.
    pub fn block(self, count: i64) -> i64 {
        self.or_next(SETUP_ROUNDS + ROUNDS_PER_BLOCK * count)
    }

    /// The rounds a send of a frame of `len` octets takes.
    pub fn send(self, len: i64) -> i64 {
        self.or_next(TX_SETUP_ROUNDS + len)
    }

    /// What the device states (`realistic`), or the next round (`none`).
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

    #[test]
    fn dropped_takes_one_round_and_realistic_what_the_device_states() {
        assert_eq!(DeviceLatency::default(), DeviceLatency::Realistic);
        assert_eq!(DeviceLatency::Realistic.block(1), 1100);
        assert_eq!(DeviceLatency::Realistic.send(14), 114);
        assert_eq!(DeviceLatency::Dropped.block(1), 1);
        assert_eq!(DeviceLatency::Dropped.send(14), 1);
    }
}
