//! How long the devices that take time take: each one's stated latency,
//! or the next round (platform.md, Rounds and parallel mode, Options).

use std::str::FromStr;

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
    /// The rounds a command takes, given what the device states for it.
    /// The one place that decision is made.
    pub fn rounds(self, realistic: i64) -> i64 {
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
        assert_eq!(DeviceLatency::Realistic.rounds(1100), 1100);
        assert_eq!(DeviceLatency::Dropped.rounds(1100), 1);
    }
}
