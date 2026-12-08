//! Picture adjustments: brightness, contrast and the thermal palettes.
//!
//! They change what the window shows and what the stream sends. Recordings
//! are made from the camera's own frames and stay untouched.
//!
//! A thermal palette turns the picture into grey levels and colours them the
//! way thermal cameras do. The palettes are drawn from colour stops between
//! the coldest (0) and the hottest (1) level.

use egui::Color32;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Palette {
    #[default]
    Off,
    WhiteHot,
    BlackHot,
    Ironbow,
    Rainbow,
    RainbowHc,
    Lava,
    Arctic,
    Sepia,
}

impl Palette {
    pub const ALL: [Palette; 9] = [
        Palette::Off,
        Palette::WhiteHot,
        Palette::BlackHot,
        Palette::Ironbow,
        Palette::Rainbow,
        Palette::RainbowHc,
        Palette::Lava,
        Palette::Arctic,
        Palette::Sepia,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Palette::Off => "Off",
            Palette::WhiteHot => "White hot",
            Palette::BlackHot => "Black hot",
            Palette::Ironbow => "Ironbow",
            Palette::Rainbow => "Rainbow",
            Palette::RainbowHc => "Rainbow HC",
            Palette::Lava => "Lava",
            Palette::Arctic => "Arctic",
            Palette::Sepia => "Sepia",
        }
    }

    /// The next palette, for the keyboard shortcut; after the last comes Off.
    pub fn next(self) -> Palette {
        let i = Palette::ALL.iter().position(|&p| p == self).unwrap_or(0);
        Palette::ALL[(i + 1) % Palette::ALL.len()]
    }

    /// Colour stops from cold (0.0) to hot (1.0).
    pub(crate) fn stops(self) -> &'static [(f32, [u8; 3])] {
        match self {
            Palette::Off | Palette::WhiteHot => &[(0.0, [0, 0, 0]), (1.0, [255, 255, 255])],
            Palette::BlackHot => &[(0.0, [255, 255, 255]), (1.0, [0, 0, 0])],
            Palette::Ironbow => &[
                (0.00, [0, 0, 0]),
                (0.12, [32, 0, 108]),
                (0.30, [138, 0, 158]),
                (0.48, [212, 32, 92]),
                (0.62, [242, 96, 8]),
                (0.80, [255, 184, 0]),
                (0.92, [255, 236, 96]),
                (1.00, [255, 255, 255]),
            ],
            Palette::Rainbow => &[
                (0.00, [0, 0, 0]),
                (0.10, [48, 0, 128]),
                (0.24, [0, 0, 255]),
                (0.40, [0, 200, 255]),
                (0.54, [0, 220, 64]),
                (0.70, [255, 255, 0]),
                (0.85, [255, 96, 0]),
                (1.00, [255, 0, 0]),
            ],
            // The rainbow twice over: twice the colour changes for the same
            // temperature step, so small differences stand out.
            Palette::RainbowHc => &[
                (0.00, [0, 0, 0]),
                (0.06, [64, 0, 160]),
                (0.14, [0, 0, 255]),
                (0.22, [0, 220, 255]),
                (0.30, [0, 220, 64]),
                (0.38, [255, 255, 0]),
                (0.46, [255, 0, 0]),
                (0.54, [160, 0, 160]),
                (0.62, [0, 64, 255]),
                (0.70, [0, 255, 255]),
                (0.78, [64, 255, 64]),
                (0.86, [255, 255, 0]),
                (0.94, [255, 64, 0]),
                (1.00, [255, 255, 255]),
            ],
            Palette::Lava => &[
                (0.00, [0, 0, 0]),
                (0.16, [16, 48, 96]),
                (0.32, [24, 112, 128]),
                (0.46, [112, 48, 136]),
                (0.60, [208, 24, 40]),
                (0.74, [248, 112, 0]),
                (0.88, [255, 216, 32]),
                (1.00, [255, 255, 255]),
            ],
            Palette::Arctic => &[
                (0.00, [0, 0, 32]),
                (0.22, [0, 32, 160]),
                (0.42, [32, 136, 224]),
                (0.54, [176, 216, 240]),
                (0.66, [232, 160, 48]),
                (0.84, [255, 204, 0]),
                (1.00, [255, 255, 192]),
            ],
            Palette::Sepia => &[(0.0, [0, 0, 0]), (0.5, [140, 96, 52]), (1.0, [255, 242, 214])],
        }
    }

    fn table(self) -> [[u8; 3]; 256] {
        let stops = self.stops();
        let mut table = [[0u8; 3]; 256];
        for (level, entry) in table.iter_mut().enumerate() {
            let t = level as f32 / 255.0;
            let upper = stops.iter().position(|s| s.0 >= t).unwrap_or(stops.len() - 1).max(1);
            let (t0, c0) = stops[upper - 1];
            let (t1, c1) = stops[upper];
            let f = if t1 > t0 { ((t - t0) / (t1 - t0)).clamp(0.0, 1.0) } else { 0.0 };
            for ch in 0..3 {
                entry[ch] = (c0[ch] as f32 + (c1[ch] as f32 - c0[ch] as f32) * f).round() as u8;
            }
        }
        table
    }
}

/// The adjustments as the settings file keeps them.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    /// -100 (black) to 100 (white); 0 leaves the picture as it is.
    pub brightness: f32,
    /// -100 (flat grey) to 100 (three times the contrast); 0 leaves it.
    pub contrast: f32,
    pub palette: Palette,
}

impl Default for Look {
    fn default() -> Self {
        Look { brightness: 0.0, contrast: 0.0, palette: Palette::Off }
    }
}

impl Look {
    pub fn is_neutral(&self) -> bool {
        self.brightness == 0.0 && self.contrast == 0.0 && self.palette == Palette::Off
    }

    fn levels(&self) -> [u8; 256] {
        let c = self.contrast.clamp(-100.0, 100.0) / 100.0;
        let gain = if c >= 0.0 { 1.0 + 2.0 * c } else { 1.0 + c };
        let offset = self.brightness.clamp(-100.0, 100.0) / 100.0 * 255.0;
        let mut table = [0u8; 256];
        for (v, out) in table.iter_mut().enumerate() {
            *out = ((v as f32 - 127.5) * gain + 127.5 + offset).round().clamp(0.0, 255.0) as u8;
        }
        table
    }
}

/// A look ready to be applied: lookup tables built once per change.
pub struct Tables {
    look: Look,
    levels: [u8; 256],
    /// Colour for each grey level after brightness and contrast.
    thermal: Option<[[u8; 3]; 256]>,
}

impl Tables {
    pub fn new(look: Look) -> Tables {
        let levels = look.levels();
        let thermal = (look.palette != Palette::Off).then(|| {
            let colours = look.palette.table();
            let mut combined = [[0u8; 3]; 256];
            for (v, out) in combined.iter_mut().enumerate() {
                *out = colours[levels[v] as usize];
            }
            combined
        });
        Tables { look, levels, thermal }
    }

    pub fn look(&self) -> Look {
        self.look
    }

    /// Applies the look to opaque pixels in place. Large pictures are split
    /// across a few threads, so the live picture waits only a moment.
    pub fn apply(&self, pixels: &mut [Color32]) {
        if self.look.is_neutral() {
            return;
        }
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(4);
        if threads < 2 || pixels.len() < 300_000 {
            self.apply_part(pixels);
            return;
        }
        let part = pixels.len().div_ceil(threads);
        std::thread::scope(|scope| {
            for chunk in pixels.chunks_mut(part) {
                scope.spawn(move || self.apply_part(chunk));
            }
        });
    }

    fn apply_part(&self, pixels: &mut [Color32]) {
        let px: &mut [[u8; 4]] = bytemuck::cast_slice_mut(pixels);
        match &self.thermal {
            Some(colours) => {
                for p in px {
                    // BT.601 luma, as thermal cameras' grey video carries it.
                    let y = (77 * p[0] as u32 + 150 * p[1] as u32 + 29 * p[2] as u32 + 128) >> 8;
                    let [r, g, b] = colours[y as usize];
                    *p = [r, g, b, 255];
                }
            }
            None => {
                let l = &self.levels;
                for p in px {
                    *p = [l[p[0] as usize], l[p[1] as usize], l[p[2] as usize], p[3]];
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neutral_look_changes_nothing() {
        let tables = Tables::new(Look::default());
        let mut px = vec![Color32::from_rgb(10, 200, 77); 4];
        tables.apply(&mut px);
        assert_eq!(px[0], Color32::from_rgb(10, 200, 77));
        assert!(Look::default().is_neutral());
    }

    #[test]
    fn brightness_and_contrast_move_levels_the_expected_way() {
        let brighter = Look { brightness: 20.0, ..Look::default() }.levels();
        assert_eq!(brighter[100], 151);
        assert_eq!(brighter[250], 255);
        let flat = Look { contrast: -100.0, ..Look::default() }.levels();
        assert_eq!(flat[0], 128);
        assert_eq!(flat[255], 128);
        let steep = Look { contrast: 50.0, ..Look::default() }.levels();
        assert_eq!(steep[128], 129);
        assert_eq!(steep[60], 0);
        assert_eq!(steep[200], 255);
    }

    #[test]
    fn every_palette_runs_from_its_cold_to_its_hot_end() {
        for palette in Palette::ALL {
            let table = palette.table();
            let stops = palette.stops();
            assert_eq!(table[0], stops[0].1, "{palette:?}");
            assert_eq!(table[255], stops[stops.len() - 1].1, "{palette:?}");
        }
        assert_eq!(Palette::WhiteHot.table()[128], [128, 128, 128]);
        assert_eq!(Palette::BlackHot.table()[255], [0, 0, 0]);
    }

    #[test]
    fn thermal_turns_colour_into_palette_colours_by_brightness() {
        let tables = Tables::new(Look { palette: Palette::BlackHot, ..Look::default() });
        let mut px = vec![Color32::from_rgb(255, 255, 255), Color32::from_rgb(0, 0, 0)];
        tables.apply(&mut px);
        assert_eq!(px, vec![Color32::from_rgb(0, 0, 0), Color32::from_rgb(255, 255, 255)]);
        // Green looks brighter than blue of the same strength.
        let tables = Tables::new(Look { palette: Palette::WhiteHot, ..Look::default() });
        let mut px = vec![Color32::from_rgb(0, 200, 0), Color32::from_rgb(0, 0, 200)];
        tables.apply(&mut px);
        assert!(px[0].r() > px[1].r());
    }

    #[test]
    fn palettes_cycle_back_to_off() {
        let mut p = Palette::Off;
        for _ in 0..Palette::ALL.len() {
            p = p.next();
        }
        assert_eq!(p, Palette::Off);
    }
}
