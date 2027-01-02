//! Per-profile OpenSSH destination keepalive policy. No automatic reconnect.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Keepalive {
    Off,
    #[default]
    Standard,
    Relaxed,
}

impl Keepalive {
    pub const ALL: [Self; 3] = [Self::Standard, Self::Relaxed, Self::Off];

    pub const fn interval_seconds(self) -> u16 {
        match self {
            Self::Off => 0,
            Self::Standard => 15,
            Self::Relaxed => 60,
        }
    }

    pub const fn from_interval_seconds(seconds: u16) -> Option<Self> {
        match seconds {
            0 => Some(Self::Off),
            15 => Some(Self::Standard),
            60 => Some(Self::Relaxed),
            _ => None,
        }
    }

    /// OpenSSH's application-layer probe; zero explicitly disables it.
    /// The miss count remains two for both enabled presets.
    #[cfg(any(test, target_os = "macos", target_os = "linux"))]
    pub(crate) const fn openssh_interval(self) -> &'static str {
        match self {
            Self::Off => "ServerAliveInterval=0",
            Self::Standard => "ServerAliveInterval=15",
            Self::Relaxed => "ServerAliveInterval=60",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Keepalive;

    #[test]
    fn presets_round_trip_and_unknown_values_are_rejected() {
        assert_eq!(Keepalive::default(), Keepalive::Standard);
        for (preset, seconds, option) in [
            (Keepalive::Off, 0, "ServerAliveInterval=0"),
            (Keepalive::Standard, 15, "ServerAliveInterval=15"),
            (Keepalive::Relaxed, 60, "ServerAliveInterval=60"),
        ] {
            assert_eq!(preset.interval_seconds(), seconds);
            assert_eq!(Keepalive::from_interval_seconds(seconds), Some(preset));
            assert_eq!(preset.openssh_interval(), option);
        }
        for invalid in [1, 14, 16, 59, 61, u16::MAX] {
            assert_eq!(Keepalive::from_interval_seconds(invalid), None);
        }
    }
}
