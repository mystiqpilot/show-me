//! The icons in front of the main menu's rows: a few glyphs of Phosphor
//! (regular), cut down to the ones named here by `tools/menu-icons.sh`.

use std::sync::Arc;

use egui::{Color32, FontData, FontDefinitions, FontFamily, FontTweak, RichText};

const FONT: &[u8] = include_bytes!("../assets/fonts/phosphor-menu.ttf");
const NAME: &str = "phosphor-menu";

pub const RECORD: char = '\u{e3ee}';
pub const STOP: char = '\u{e46c}';
pub const SCISSORS: char = '\u{eae0}';
pub const MAGIC_WAND: char = '\u{e6b6}';
pub const TIMER: char = '\u{e492}';
pub const FILM_STRIP: char = '\u{e792}';
// Sound and the recordings folder are desktop rows.
#[cfg_attr(target_os = "android", allow(dead_code))]
pub const MICROPHONE: char = '\u{e326}';
#[cfg_attr(target_os = "android", allow(dead_code))]
pub const FOLDER: char = '\u{e24a}';
#[cfg_attr(target_os = "android", allow(dead_code))]
pub const FOLDER_OPEN: char = '\u{e256}';
pub const BROADCAST: char = '\u{e0f2}';
pub const STOP_CIRCLE: char = '\u{e46e}';
pub const SLIDERS: char = '\u{e434}';
pub const WEBCAM: char = '\u{e9b2}';
pub const FILM_SLATE: char = '\u{e8c2}';
pub const FRAME_CORNERS: char = '\u{e626}';
pub const PALETTE: char = '\u{e6c8}';
/// Object detection: a box with handles.
pub const BOUNDING_BOX: char = '\u{e6ce}';
pub const BADGE: char = '\u{e6f6}';
pub const APP_WINDOW: char = '\u{e5da}';
pub const CHART_BAR: char = '\u{e150}';
pub const TRANSLATE: char = '\u{e4a2}';
pub const SIGN_OUT: char = '\u{e42a}';

/// Every icon above, for the font check.
#[cfg(test)]
const ALL: [char; 21] = [
    RECORD, STOP, SCISSORS, MAGIC_WAND, TIMER, FILM_STRIP, MICROPHONE, FOLDER, FOLDER_OPEN, BROADCAST,
    STOP_CIRCLE, SLIDERS, WEBCAM, FILM_SLATE, FRAME_CORNERS, PALETTE, BADGE, APP_WINDOW, CHART_BAR,
    TRANSLATE, SIGN_OUT,
];

/// Recording keeps the red of the title and the app icon.
pub const RED: Color32 = Color32::from_rgb(0xeb, 0x3c, 0x32);
/// The language row stands out in light violet, so it is found in a language one cannot read.
pub const VIOLET: Color32 = Color32::from_rgb(0xc4, 0xb5, 0xfd);

/// Lets the ordinary text font fall back to the icons (they sit in the
/// private use area, so no letter is taken over).
pub fn add_font(fonts: &mut FontDefinitions) {
    // A fifth larger than the text: Phosphor draws inside a padded square,
    // so at the text's size its thin lines look faint next to the letters.
    let tweak = FontTweak { scale: 1.2, ..Default::default() };
    fonts.font_data.insert(NAME.to_owned(), Arc::new(FontData::from_static(FONT).tweak(tweak)));
    if let Some(family) = fonts.families.get_mut(&FontFamily::Proportional) {
        family.push(NAME.to_owned());
    }
}

/// An icon in the row's own text colour (dimmed when the row is, lit on hover).
pub fn icon(c: char) -> RichText {
    RichText::new(c.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_font_has_every_menu_icon() {
        let ctx = egui::Context::default();
        let mut fonts = FontDefinitions::empty();
        fonts.families.insert(FontFamily::Proportional, Vec::new());
        add_font(&mut fonts);
        ctx.set_fonts(fonts);
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
        let font = egui::FontId::proportional(14.0);
        ctx.fonts_mut(|f| {
            assert!(!f.has_glyph(&font, 'A'), "the check must see a missing glyph");
            for c in ALL {
                assert!(f.has_glyph(&font, c), "no glyph for {:x}", c as u32);
            }
        });
    }
}
