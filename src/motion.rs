//! Motion for a still camera, in two modes: what moves is marked in a
//! colour, or small movements (swaying, breathing) are magnified. Both run
//! on the GPU (`chain/motion.wgsl`) and keep a state from frame to frame.

use serde::{Deserialize, Serialize};

use crate::focus::Colour;
use crate::i18n::tr;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Off,
    Highlight,
    Magnify,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Off, Mode::Highlight, Mode::Magnify];

    pub fn label(self) -> &'static str {
        match self {
            Mode::Off => tr("Off"),
            Mode::Highlight => tr("Highlight what moves"),
            Mode::Magnify => tr("Magnify small movements"),
        }
    }

    /// For the keyboard shortcut: off, highlight, magnify, off.
    pub fn next(self) -> Mode {
        match self {
            Mode::Off => Mode::Highlight,
            Mode::Highlight => Mode::Magnify,
            Mode::Magnify => Mode::Off,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub mode: Mode,
    /// 0 to 100: sensitivity when highlighting, gain when magnifying.
    pub strength: f32,
    /// What moves is marked in this colour.
    pub colour: Colour,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { mode: Mode::Off, strength: 50.0, colour: Colour::Yellow }
    }
}

impl Settings {
    /// 0.0 to 1.0.
    pub fn amount(&self) -> f32 {
        (self.strength / 100.0).clamp(0.0, 1.0)
    }
}

/// Seconds over which the background follows the picture, how much each
/// point wavers is learnt, and a mark fades.
pub const BACKGROUND: f32 = 4.0;
pub const WAVER: f32 = 2.0;
pub const MARK: f32 = 0.25;
/// Seconds in which what differs but holds still joins the background.
pub const SETTLE: f32 = 0.6;
/// The band that is magnified, in changes per second.
pub const BAND: (f32, f32) = (0.5, 4.0);

/// The share a running average moves towards the new value after `dt`
/// seconds, for a time constant of `tau` seconds.
pub fn rate(dt: f32, tau: f32) -> f32 {
    1.0 - (-dt / tau).exp()
}

/// The magnifying gain for a strength from 0 to 1.
pub fn gain(amount: f32) -> f32 {
    4.0 + 26.0 * amount
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_cycle_back_to_off() {
        assert_eq!(Mode::Off.next().next().next(), Mode::Off);
    }

    #[test]
    fn rates_follow_the_time_between_frames() {
        assert!((rate(BACKGROUND, BACKGROUND) - 0.632).abs() < 0.01);
        assert!(rate(1.0 / 60.0, WAVER) < rate(1.0 / 30.0, WAVER));
        assert_eq!(rate(0.0, MARK), 0.0);
    }

    #[test]
    fn settings_read_from_the_file() {
        let s: Settings = toml::from_str("mode = \"magnify\"\nstrength = 80").unwrap();
        assert_eq!((s.mode, s.amount(), s.colour), (Mode::Magnify, 0.8, Colour::Yellow));
    }
}
